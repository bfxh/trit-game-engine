//! Productization diagnostics for `trit-window`: session file logging, a
//! chained panic hook, a crash marker with stale-marker detection, and atomic
//! autosave. Standard library only; no write path in this module may panic.

use std::ffi::OsString;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::panic::{self, PanicHookInfo};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Sub-directory created under the data directory for session logs.
pub const LOG_DIR_NAME: &str = "logs";
/// How many `session-*.log` files are kept (newest by name); older ones are deleted.
pub const KEEP_SESSION_LOGS: usize = 5;
/// Longest message (in characters) written into the log; the rest is dropped.
pub const MAX_MESSAGE_CHARS: usize = 1024;
/// Size cap for a single session log; once reached the logger stops writing.
pub const MAX_LOG_BYTES: u64 = 4 * 1024 * 1024;
/// File name of the crash marker written while a session is running.
pub const RUNNING_MARKER_NAME: &str = "running.marker";
/// File name of the autosave written by [`AutoSave`].
pub const AUTOSAVE_FILE_NAME: &str = "autosave.txt";

const MAX_TARGET_CHARS: usize = 48;
const SESSION_PREFIX: &str = "session-";
const LOG_SUFFIX: &str = ".log";

/// Severity of a log record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogLevel {
    /// Normal lifecycle information.
    Info,
    /// Recoverable problem worth surfacing.
    Warn,
    /// Failure (render errors, panics, I/O errors).
    Error,
}

impl LogLevel {
    /// Upper-case tag written into the log line.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

impl fmt::Display for LogLevel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Whole seconds since the Unix epoch (0 when the clock is before 1970).
pub fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

/// Formats `time` as UTC RFC 3339 with second precision, e.g. `2026-12-17T03:04:05Z`.
pub fn format_utc(time: SystemTime) -> String {
    let secs = time
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let of_day = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        of_day / 3_600,
        (of_day % 3_600) / 60,
        of_day % 60
    )
}

/// Gregorian date for `days` since 1970-01-01 (Howard Hinnant's civil calendar algorithm).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// Collapses a string to one trimmed line (control characters become spaces).
fn single_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_control() {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out.trim().to_owned()
}

fn sanitize_target(target: &str) -> String {
    let out: String = target
        .chars()
        .map(|ch| {
            if ch.is_whitespace() || ch.is_control() {
                '_'
            } else {
                ch
            }
        })
        .take(MAX_TARGET_CHARS)
        .collect();
    if out.is_empty() {
        "app".to_owned()
    } else {
        out
    }
}

fn escape_newlines(msg: &str) -> String {
    let mut out = String::with_capacity(msg.len());
    for ch in msg.chars() {
        match ch {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(3)).collect();
    out.push_str("...");
    out
}

/// Builds one log record: `time level target msg\n` (UTC time, single line).
fn format_log_line(level: LogLevel, target: &str, msg: &str, now: SystemTime) -> String {
    let target = sanitize_target(target);
    let msg = truncate_chars(&escape_newlines(msg), MAX_MESSAGE_CHARS);
    format!("{} {level} {target} {msg}\n", format_utc(now))
}

/// Append-only session logger that never panics on I/O failure.
///
/// Clones share the same file handle; records are serialised through a mutex.
#[derive(Clone)]
pub struct FileLogger {
    inner: Arc<LoggerInner>,
}

struct LoggerInner {
    session_path: Option<PathBuf>,
    state: Mutex<LogState>,
}

struct LogState {
    file: Option<File>,
    written_bytes: u64,
}

impl FileLogger {
    /// Creates `<dir>/logs/` and opens this session's log file in append mode
    /// (`session-<unix_secs>-<pid>.log`). Older session logs beyond
    /// [`KEEP_SESSION_LOGS`] are deleted. On any I/O error the logger degrades
    /// to a silent no-op instead of panicking.
    pub fn new(dir: impl AsRef<Path>) -> Self {
        let name = format!(
            "{SESSION_PREFIX}{:010}-{}{LOG_SUFFIX}",
            unix_secs(),
            std::process::id()
        );
        Self::open_session(dir.as_ref(), &name)
    }

    fn open_session(dir: &Path, session_file: &str) -> Self {
        let logs_dir = dir.join(LOG_DIR_NAME);
        let mut session_path = None;
        let mut file = None;
        let mut written_bytes = 0;
        if fs::create_dir_all(&logs_dir).is_ok() {
            let path = logs_dir.join(session_file);
            if let Ok(opened) = OpenOptions::new().create(true).append(true).open(&path) {
                written_bytes = opened.metadata().map(|meta| meta.len()).unwrap_or(0);
                session_path = Some(path);
                file = Some(opened);
            }
            prune_session_logs(&logs_dir, session_path.as_deref());
        }
        Self {
            inner: Arc::new(LoggerInner {
                session_path,
                state: Mutex::new(LogState {
                    file,
                    written_bytes,
                }),
            }),
        }
    }

    /// Path of this session's log file, if it could be opened.
    pub fn session_path(&self) -> Option<&Path> {
        self.inner.session_path.as_deref()
    }

    /// Whether records are currently being written to disk.
    pub fn is_active(&self) -> bool {
        let state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.file.is_some()
    }

    /// Appends one `time level target msg` line. Write failures are swallowed
    /// and disable further writes for this session.
    pub fn log(&self, level: LogLevel, target: &str, msg: &str) {
        let line = format_log_line(level, target, msg, SystemTime::now());
        let bytes = line.as_bytes();
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.file.is_none() {
            return;
        }
        if state.written_bytes.saturating_add(bytes.len() as u64) > MAX_LOG_BYTES {
            // Reached the length cap: close the handle and stay silent.
            state.file = None;
            return;
        }
        let Some(file) = state.file.as_mut() else {
            return;
        };
        let written = file.write_all(bytes).is_ok() && file.flush().is_ok();
        if written {
            state.written_bytes += bytes.len() as u64;
        } else {
            state.file = None;
        }
    }

    /// Logs at [`LogLevel::Info`].
    pub fn info(&self, target: &str, msg: &str) {
        self.log(LogLevel::Info, target, msg);
    }

    /// Logs at [`LogLevel::Warn`].
    pub fn warn(&self, target: &str, msg: &str) {
        self.log(LogLevel::Warn, target, msg);
    }

    /// Logs at [`LogLevel::Error`].
    pub fn error(&self, target: &str, msg: &str) {
        self.log(LogLevel::Error, target, msg);
    }
}

/// Deletes old `session-*.log` files so at most [`KEEP_SESSION_LOGS`] remain.
/// `current` (the session being opened) is always kept; other files in the
/// logs directory (archived crash markers, etc.) are never touched.
fn prune_session_logs(logs_dir: &Path, current: Option<&Path>) {
    let Ok(entries) = fs::read_dir(logs_dir) else {
        return;
    };
    let mut sessions: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                return false;
            };
            name.starts_with(SESSION_PREFIX) && name.ends_with(LOG_SUFFIX)
        })
        .filter(|path| Some(path.as_path()) != current)
        .collect();
    // Names embed a zero-padded unix timestamp, so descending name order is newest first.
    sessions.sort_by(|left, right| right.file_name().cmp(&left.file_name()));
    let keep_others = if current.is_some() {
        KEEP_SESSION_LOGS.saturating_sub(1)
    } else {
        KEEP_SESSION_LOGS
    };
    for stale in sessions.into_iter().skip(keep_others) {
        let _ = fs::remove_file(stale);
    }
}

/// Extracts `(location, message)` from panic hook info.
pub fn panic_details(info: &PanicHookInfo<'_>) -> (String, String) {
    let location = info
        .location()
        .map(|location| {
            format!(
                "{}:{}:{}",
                location.file(),
                location.line(),
                location.column()
            )
        })
        .unwrap_or_else(|| "<unknown>".to_owned());
    let message = if let Some(text) = info.payload().downcast_ref::<&str>() {
        (*text).to_owned()
    } else if let Some(text) = info.payload().downcast_ref::<String>() {
        text.clone()
    } else {
        "<non-string panic payload>".to_owned()
    };
    (location, message)
}

/// Installs a panic hook that records the panic (location + message) in the log
/// and mirrors a one-line summary to stderr, then delegates to the previously
/// installed hook so default behaviour (standard message, exit code 101, or
/// `panic=abort` termination) is preserved.
pub fn install_panic_hook(logger: FileLogger) {
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        let (location, message) = panic_details(info);
        logger.error("panic", &format!("panic at {location}: {message}"));
        let _ = writeln!(
            io::stderr(),
            "[trit-window] panic captured at {location}: {message}"
        );
        previous(info);
    }));
}

/// A `running.marker` file that exists for as long as a session is alive.
///
/// Dropping the marker removes the file (normal shutdown). If the process is
/// killed or the marker is leaked (panic unwinding out of `main`), the file
/// stays behind so [`CrashMarker::check_previous`] can report the abnormal exit
/// on the next launch.
#[derive(Debug)]
pub struct CrashMarker {
    path: PathBuf,
    pid: u32,
    session: String,
}

impl CrashMarker {
    /// Writes `running.marker` under `dir` with this process' pid and session id.
    pub fn begin(dir: impl AsRef<Path>) -> io::Result<Self> {
        let dir = dir.as_ref();
        fs::create_dir_all(dir)?;
        let path = dir.join(RUNNING_MARKER_NAME);
        let pid = std::process::id();
        let started_unix = unix_secs();
        let session = format!("s{started_unix}-p{pid}");
        let text = format!(
            "pid={pid}\nsession={session}\nstarted_unix={started_unix}\nstarted_utc={}\n",
            format_utc(SystemTime::now())
        );
        fs::write(&path, text)?;
        Ok(Self { path, pid, session })
    }

    /// Process id recorded in the marker.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Session identifier recorded in the marker.
    pub fn session(&self) -> &str {
        &self.session
    }

    /// Detects a stale `running.marker` left behind by a previous session.
    ///
    /// Returns `true` when one was found. The stale marker is archived under
    /// `logs/crashed-<unix>-<pid>.marker` (or deleted when archiving is not
    /// possible), so a later call returns `false` unless another crash happened.
    pub fn check_previous(dir: impl AsRef<Path>) -> bool {
        take_previous_marker(dir.as_ref()).is_some()
    }
}

impl Drop for CrashMarker {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Removes a stale `running.marker`, archiving its contents under `logs/`.
/// Returns the stale marker's text when one existed.
pub fn take_previous_marker(dir: &Path) -> Option<String> {
    let path = dir.join(RUNNING_MARKER_NAME);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(_) => String::new(),
    };
    let logs_dir = dir.join(LOG_DIR_NAME);
    let archive = logs_dir.join(format!(
        "crashed-{:010}-{}.marker",
        unix_secs(),
        std::process::id()
    ));
    let archived = fs::create_dir_all(&logs_dir).is_ok() && fs::rename(&path, &archive).is_ok();
    if !archived {
        let _ = fs::remove_file(&path);
    }
    Some(text)
}

/// Snapshot persisted in `autosave.txt` as simple `key=value` lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoSaveData {
    /// Player callsign shown in the pause menu.
    pub callsign: String,
    /// Collected crystals.
    pub score: u32,
    /// Crystals needed to win (informational; recovery uses the live rules).
    pub total: u32,
    /// Simulated nanoseconds left on the clock.
    pub remaining_ns: u64,
    /// Simulated nanoseconds elapsed since the run started.
    pub elapsed_ns: u64,
    /// Camera x in millimetres (informational; recovery keeps the start pose).
    pub pos_x_mm: i64,
    /// Camera z in millimetres (informational; recovery keeps the start pose).
    pub pos_z_mm: i64,
    /// Unix seconds at save time; stamped by [`AutoSave::save`].
    pub saved_unix: u64,
}

impl Default for AutoSaveData {
    fn default() -> Self {
        Self {
            callsign: "PILOT".to_owned(),
            score: 0,
            total: 0,
            remaining_ns: 0,
            elapsed_ns: 0,
            pos_x_mm: 0,
            pos_z_mm: 0,
            saved_unix: 0,
        }
    }
}

impl AutoSaveData {
    /// Serialises to `key=value` text (one entry per line, callsign flattened to one line).
    pub fn to_text(&self) -> String {
        format!(
            "version=1\ncallsign={}\nscore={}\ntotal={}\nremaining_ns={}\nelapsed_ns={}\npos_x_mm={}\npos_z_mm={}\nsaved_unix={}\n",
            single_line(&self.callsign),
            self.score,
            self.total,
            self.remaining_ns,
            self.elapsed_ns,
            self.pos_x_mm,
            self.pos_z_mm,
            self.saved_unix
        )
    }

    /// Parses `key=value` text. Unknown keys are ignored; `remaining_ns` is
    /// required, and malformed values are rejected with a reason.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut data = Self::default();
        let mut version = 1u64;
        let mut callsign = String::new();
        let mut has_remaining = false;
        for (index, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let line_no = index + 1;
            let Some((key, value)) = line.split_once('=') else {
                return Err(format!("line {line_no}: expected key=value"));
            };
            let key = key.trim();
            let value = value.trim();
            let bad = |field: &str| format!("line {line_no}: bad {field}");
            match key {
                "version" => {
                    version = value.parse::<u64>().map_err(|_| bad("version"))?;
                }
                "callsign" => callsign = value.to_owned(),
                "score" => data.score = value.parse::<u32>().map_err(|_| bad("score"))?,
                "total" => data.total = value.parse::<u32>().map_err(|_| bad("total"))?,
                "remaining_ns" => {
                    data.remaining_ns = value.parse::<u64>().map_err(|_| bad("remaining_ns"))?;
                    has_remaining = true;
                }
                "elapsed_ns" => {
                    data.elapsed_ns = value.parse::<u64>().map_err(|_| bad("elapsed_ns"))?;
                }
                "pos_x_mm" => data.pos_x_mm = value.parse::<i64>().map_err(|_| bad("pos_x_mm"))?,
                "pos_z_mm" => data.pos_z_mm = value.parse::<i64>().map_err(|_| bad("pos_z_mm"))?,
                "saved_unix" => {
                    data.saved_unix = value.parse::<u64>().map_err(|_| bad("saved_unix"))?;
                }
                _ => {}
            }
        }
        if version != 1 {
            return Err(format!("unsupported autosave version {version}"));
        }
        if !has_remaining {
            return Err("missing remaining_ns".to_owned());
        }
        data.callsign = callsign;
        Ok(data)
    }
}

/// Atomic `autosave.txt` writer/reader with a periodic cadence.
#[derive(Clone, Debug)]
pub struct AutoSave {
    path: PathBuf,
    interval: Duration,
}

impl AutoSave {
    /// Creates a handle for `path`, saving at most once per `interval`.
    pub fn new(path: impl Into<PathBuf>, interval: Duration) -> Self {
        Self {
            path: path.into(),
            interval,
        }
    }

    /// Path of the autosave file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Periodic save interval.
    pub fn interval(&self) -> Duration {
        self.interval
    }

    /// `true` when a periodic save is due (`None` means nothing was saved yet).
    pub fn should_save(&self, last_save: Option<Instant>, now: Instant) -> bool {
        match last_save {
            None => true,
            Some(last) => now.saturating_duration_since(last) >= self.interval,
        }
    }

    /// Writes the snapshot to a temporary sibling file, flushes it to disk, then
    /// renames it over `autosave.txt` so a crash never leaves a half-written
    /// file. `saved_unix` is stamped with the current time.
    pub fn save(&self, data: &AutoSaveData) -> io::Result<()> {
        if let Some(parent) = self.path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let mut tmp_name = self.path.file_name().map_or_else(
            || OsString::from(AUTOSAVE_FILE_NAME),
            |name| name.to_os_string(),
        );
        tmp_name.push(format!(".tmp-{}", std::process::id()));
        let tmp_path = self.path.with_file_name(tmp_name);
        let mut stamped = data.clone();
        stamped.saved_unix = unix_secs();
        let write = || -> io::Result<()> {
            let mut file = File::create(&tmp_path)?;
            file.write_all(stamped.to_text().as_bytes())?;
            file.sync_all()?;
            Ok(())
        };
        if let Err(error) = write() {
            let _ = fs::remove_file(&tmp_path);
            return Err(error);
        }
        if let Err(error) = fs::rename(&tmp_path, &self.path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(error);
        }
        Ok(())
    }

    /// Reads and parses `autosave.txt`. `Ok(None)` when the file does not exist.
    pub fn load(&self) -> io::Result<Option<AutoSaveData>> {
        match fs::read_to_string(&self.path) {
            Ok(text) => AutoSaveData::parse(&text)
                .map(Some)
                .map_err(|message| io::Error::new(io::ErrorKind::InvalidData, message)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Removes `autosave.txt` (called on clean shutdown). A missing file is fine.
    pub fn clear(&self) -> io::Result<()> {
        match fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
}

/// Normalises a recovered callsign for the pause-menu text field: no control
/// characters, at most 16 characters, falling back to `PILOT` when empty.
pub fn sanitize_callsign(raw: &str) -> String {
    let cleaned: String = raw.chars().filter(|ch| !ch.is_control()).take(16).collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "PILOT".to_owned()
    } else {
        trimmed.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    /// Self-cleaning unique directory under the OS temp directory.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let seq = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "trit-diagnostics-test-{}-{tag}-{seq}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn utc_formatter_matches_known_timestamps() {
        assert_eq!(format_utc(UNIX_EPOCH), "1970-01-01T00:00:00Z");
        assert_eq!(
            format_utc(UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
            "2023-11-14T22:13:20Z"
        );
        // Leap day and end-of-year boundaries.
        assert_eq!(
            format_utc(UNIX_EPOCH + Duration::from_secs(1_709_164_800)),
            "2024-02-29T00:00:00Z"
        );
        assert_eq!(
            format_utc(UNIX_EPOCH + Duration::from_secs(1_735_689_599)),
            "2024-12-31T23:59:59Z"
        );
    }

    #[test]
    fn log_line_is_time_level_target_message_on_one_line() {
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let line = format_log_line(LogLevel::Warn, "game loop", "first\nsecond", now);
        assert_eq!(line, "2023-11-14T22:13:20Z WARN game_loop first\\nsecond\n");
        assert_eq!(LogLevel::Info.as_str(), "INFO");
        assert_eq!(LogLevel::Warn.to_string(), "WARN");
        assert_eq!(LogLevel::Error.to_string(), "ERROR");

        let long = "x".repeat(MAX_MESSAGE_CHARS + 50);
        let record = format_log_line(LogLevel::Error, "t", &long, now);
        let message = record.trim_end().rsplit(' ').next().unwrap_or("");
        assert_eq!(message.chars().count(), MAX_MESSAGE_CHARS);
        assert!(message.ends_with("..."));
        assert!(record.ends_with('\n') && record.lines().count() == 1);
    }

    #[test]
    fn logger_creates_logs_dir_and_writes_records() {
        let dir = TempDir::new("lines");
        let logger = FileLogger::new(dir.path());
        let logs_dir = dir.path().join(LOG_DIR_NAME);
        assert!(logs_dir.is_dir());
        assert!(logger.is_active());
        let path = logger
            .session_path()
            .expect("session log opened")
            .to_path_buf();
        assert_eq!(path.parent(), Some(logs_dir.as_path()));
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        assert!(
            file_name.starts_with(SESSION_PREFIX) && file_name.ends_with(LOG_SUFFIX),
            "unexpected session log name: {file_name}"
        );

        logger.info("app", "hello");
        logger.warn("assets", "careful");
        logger.error("render", "line1\nline2");

        let text = fs::read_to_string(&path).expect("read session log");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "log was:\n{text}");
        let first: Vec<&str> = lines[0].splitn(4, ' ').collect();
        assert_eq!(first.len(), 4, "time level target msg");
        assert!(
            first[0].ends_with('Z') && first[0].contains('T'),
            "{}",
            first[0]
        );
        assert_eq!(first[1], "INFO");
        assert_eq!(first[2], "app");
        assert!(lines[0].ends_with(" INFO app hello"), "{text}");
        assert!(lines[1].ends_with(" WARN assets careful"), "{text}");
        assert!(lines[2].ends_with(" ERROR render line1\\nline2"), "{text}");
    }

    #[test]
    fn logger_appends_to_existing_session_file() {
        let dir = TempDir::new("append");
        let name = "session-0000000042-1.log";
        let first = FileLogger::open_session(dir.path(), name);
        first.info("app", "one");
        drop(first);
        let second = FileLogger::open_session(dir.path(), name);
        second.info("app", "two");
        let text =
            fs::read_to_string(dir.path().join(LOG_DIR_NAME).join(name)).expect("read session log");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "append mode keeps earlier records:\n{text}");
        assert!(lines[0].ends_with(" INFO app one"));
        assert!(lines[1].ends_with(" INFO app two"));
    }

    #[test]
    fn logger_prunes_old_sessions_and_keeps_newest_five() {
        let dir = TempDir::new("prune");
        let logs = dir.path().join(LOG_DIR_NAME);
        fs::create_dir_all(&logs).unwrap();
        fs::write(logs.join("notes.txt"), "keep me").unwrap();
        fs::write(logs.join("crashed-0000000001-1.marker"), "pid=1").unwrap();
        for index in 1..=7 {
            let name = format!("session-{index:010}-1.log");
            let logger = FileLogger::open_session(dir.path(), &name);
            logger.info("app", &format!("session {index}"));
        }
        let mut sessions: Vec<String> = fs::read_dir(&logs)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| name.starts_with(SESSION_PREFIX) && name.ends_with(LOG_SUFFIX))
            .collect();
        sessions.sort();
        let expected: Vec<String> = (3..=7)
            .map(|index| format!("session-{index:010}-1.log"))
            .collect();
        assert_eq!(sessions, expected, "only the newest five sessions remain");
        assert!(logs.join("notes.txt").exists(), "non-session files survive");
        assert!(
            logs.join("crashed-0000000001-1.marker").exists(),
            "archived crash markers survive"
        );
    }

    #[test]
    fn logger_is_silent_when_logs_dir_cannot_be_created() {
        let dir = TempDir::new("blocked");
        fs::write(dir.path().join(LOG_DIR_NAME), "not a directory").unwrap();
        let logger = FileLogger::new(dir.path());
        assert!(!logger.is_active());
        assert!(logger.session_path().is_none());
        // Must not panic even though nothing can be written.
        logger.error("app", "this must not panic");
    }

    #[test]
    fn logger_stops_at_size_cap() {
        let dir = TempDir::new("cap");
        let logger = FileLogger::new(dir.path());
        let path = logger
            .session_path()
            .expect("session log opened")
            .to_path_buf();
        let msg = "y".repeat(MAX_MESSAGE_CHARS);
        let mut calls = 0;
        while logger.is_active() && calls < 10_000 {
            logger.info("cap", &msg);
            calls += 1;
        }
        assert!(
            !logger.is_active(),
            "logger closes the file once the cap is hit"
        );
        let len = fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
        assert!(len <= MAX_LOG_BYTES, "len={len}");
        assert!(
            len > MAX_LOG_BYTES - 2048,
            "cap should be reached, len={len}"
        );
        // Further calls are harmless no-ops.
        logger.info("cap", "after cap");
    }

    #[test]
    fn crash_marker_lifecycle_and_stale_detection() {
        let dir = TempDir::new("marker");
        assert!(!CrashMarker::check_previous(dir.path()));
        let marker_path = dir.path().join(RUNNING_MARKER_NAME);
        {
            let marker = CrashMarker::begin(dir.path()).expect("begin marker");
            assert_eq!(marker.pid(), std::process::id());
            assert!(marker_path.is_file());
            let text = fs::read_to_string(&marker_path).unwrap();
            assert!(
                text.contains(&format!("pid={}", std::process::id())),
                "{text}"
            );
            assert!(
                text.contains(&format!("session={}", marker.session())),
                "{text}"
            );
            assert!(text.contains("started_unix="), "{text}");
        }
        assert!(!marker_path.exists(), "Drop removes running.marker");
        assert!(!CrashMarker::check_previous(dir.path()));

        // Simulate a crash: the marker is leaked so Drop never runs.
        let crashed = CrashMarker::begin(dir.path()).expect("begin crashed marker");
        let session = crashed.session().to_owned();
        std::mem::forget(crashed);
        assert!(marker_path.is_file());

        assert!(
            CrashMarker::check_previous(dir.path()),
            "stale marker detected"
        );
        assert!(
            !marker_path.exists(),
            "stale marker archived after detection"
        );
        let logs = dir.path().join(LOG_DIR_NAME);
        let archived: Vec<PathBuf> = fs::read_dir(&logs)
            .unwrap()
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("crashed-") && name.ends_with(".marker"))
            })
            .collect();
        assert_eq!(archived.len(), 1, "stale marker is archived for forensics");
        let archived_text = fs::read_to_string(&archived[0]).unwrap();
        assert!(
            archived_text.contains(&format!("session={session}")),
            "{archived_text}"
        );
        assert!(
            !CrashMarker::check_previous(dir.path()),
            "second check is clean once the stale marker was archived"
        );
    }

    #[test]
    fn autosave_roundtrip_is_atomic_and_clear_removes_file() {
        let dir = TempDir::new("autosave");
        let path = dir.path().join(AUTOSAVE_FILE_NAME);
        let autosave = AutoSave::new(&path, Duration::from_secs(5));
        assert_eq!(autosave.path(), path.as_path());
        assert_eq!(autosave.interval(), Duration::from_secs(5));
        assert_eq!(autosave.load().expect("load missing"), None);

        let first = AutoSaveData {
            callsign: "ACE".to_owned(),
            score: 3,
            total: 8,
            remaining_ns: 42_500_000_000,
            elapsed_ns: 17_500_000_000,
            pos_x_mm: -1_234,
            pos_z_mm: 5_678,
            saved_unix: 0,
        };
        autosave.save(&first).expect("save first");
        let loaded = autosave.load().expect("load first").expect("some snapshot");
        assert_eq!(loaded.callsign, "ACE");
        assert_eq!(loaded.score, 3);
        assert_eq!(loaded.total, 8);
        assert_eq!(loaded.remaining_ns, 42_500_000_000);
        assert_eq!(loaded.elapsed_ns, 17_500_000_000);
        assert_eq!(loaded.pos_x_mm, -1_234);
        assert_eq!(loaded.pos_z_mm, 5_678);
        assert!(loaded.saved_unix > 0, "save stamps saved_unix");

        // Second save replaces the file in place; no temp files may remain.
        let mut second = first.clone();
        second.score = 5;
        second.callsign = "BOB\nNEW".to_owned();
        autosave.save(&second).expect("save second");
        let loaded = autosave
            .load()
            .expect("load second")
            .expect("some snapshot");
        assert_eq!(loaded.score, 5);
        assert_eq!(loaded.callsign, "BOB NEW", "newlines are flattened on save");
        let mut names: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec![AUTOSAVE_FILE_NAME.to_owned()],
            "only autosave.txt remains"
        );
        let text = fs::read_to_string(&path).unwrap();
        for expected in [
            "version=1",
            "callsign=BOB NEW",
            "score=5",
            "total=8",
            "remaining_ns=42500000000",
            "elapsed_ns=17500000000",
            "pos_x_mm=-1234",
            "pos_z_mm=5678",
            "saved_unix=",
        ] {
            assert!(text.contains(expected), "missing `{expected}` in:\n{text}");
        }

        autosave.clear().expect("clear");
        assert!(!path.exists());
        assert_eq!(autosave.load().expect("load after clear"), None);
        autosave.clear().expect("clear is idempotent");
    }

    #[test]
    fn autosave_parse_rejects_corrupt_or_incomplete_files() {
        assert!(
            AutoSaveData::parse("score=2\n").is_err(),
            "remaining_ns required"
        );
        assert!(AutoSaveData::parse("remaining_ns=abc\n").is_err());
        assert!(AutoSaveData::parse("remaining_ns=10\nversion=9\n").is_err());
        assert!(AutoSaveData::parse("remaining_ns=10\nnot-a-pair\n").is_err());
        assert!(AutoSaveData::parse("remaining_ns=-5\n").is_err());

        let parsed = AutoSaveData::parse(
            "# comment\nremaining_ns=1500000000\nscore=2\nunknown_key=ignored\n",
        )
        .expect("lenient parse");
        assert_eq!(parsed.remaining_ns, 1_500_000_000);
        assert_eq!(parsed.score, 2);
        assert_eq!(
            parsed.callsign, "",
            "missing callsign is filled in by recovery"
        );
        let with_equals = AutoSaveData::parse("remaining_ns=1\ncallsign=A=B\n")
            .expect("callsign may contain '='");
        assert_eq!(with_equals.callsign, "A=B");

        let dir = TempDir::new("corrupt");
        let autosave = AutoSave::new(dir.path().join(AUTOSAVE_FILE_NAME), Duration::from_secs(5));
        fs::write(autosave.path(), "garbage without newline").unwrap();
        let error = autosave.load().expect_err("must not parse");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn autosave_schedule_is_immediate_then_interval_based() {
        let autosave = AutoSave::new("autosave.txt", Duration::from_secs(5));
        let start = Instant::now();
        assert!(autosave.should_save(None, start));
        assert!(!autosave.should_save(Some(start), start + Duration::from_millis(4_999)));
        assert!(autosave.should_save(Some(start), start + Duration::from_secs(5)));
        assert!(autosave.should_save(Some(start), start + Duration::from_secs(30)));
    }

    #[test]
    fn callsign_sanitizer_clamps_and_defaults() {
        assert_eq!(sanitize_callsign("  NOVA 7  "), "NOVA 7");
        assert_eq!(sanitize_callsign(""), "PILOT");
        assert_eq!(sanitize_callsign("  \t\n "), "PILOT");
        assert_eq!(sanitize_callsign("AB\nCD\tEF"), "ABCDEF");
        assert_eq!(
            sanitize_callsign("ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
            "ABCDEFGHIJKLMNOP"
        );
        assert_eq!(
            sanitize_callsign("ABCDEFGHIJKLMNOPQRSTUVWXYZ")
                .chars()
                .count(),
            16
        );
    }

    #[test]
    fn panic_hook_logs_panic_and_chains_to_previous_hook() {
        let dir = TempDir::new("panic");
        let logger = FileLogger::new(dir.path());
        let path = logger
            .session_path()
            .expect("session log opened")
            .to_path_buf();
        install_panic_hook(logger);
        let caught = panic::catch_unwind(|| {
            panic!("diagnostics-boom");
        });
        assert!(caught.is_err(), "panic still propagates after the hook ran");
        let text = fs::read_to_string(&path).expect("read session log");
        assert!(text.contains(" ERROR panic panic at "), "log was:\n{text}");
        assert!(text.contains("diagnostics-boom"), "log was:\n{text}");
    }
}
