//! Headless authoritative slice server for the 50-app multiplayer demo.
//!
//! Runs the real slice `SceneRuntime` (patrol/spin/pickup/pulse/mission +
//! `session-state` replication + `SliceInputHandler`) behind a TLS listener
//! with PSK/password auth, optional direct reliable UDP, and graceful
//! shutdown on `--max-ticks`, `--run-ms` or a `--shutdown-file`.
//!
//! Usage:
//!   trit-slice-server [--bind 127.0.0.1:7700] [--udp-bind 127.0.0.1:0]
//!       [--cert dev-cert.pem --key dev-key.pem]
//!       [--psk user:64hex]... [--password user:pass]...
//!       [--lease-ticks N] [--tick-interval-ns N] [--max-clients N]
//!       [--max-ticks N] [--run-ms N] [--shutdown-file PATH]
//!       [--log-file PATH] [--metrics-file PATH] [--help]
//!
//! Without `--psk`/`--password` the dev host users (`pilot`, `alice`, `bob`)
//! with the dev PSK are accepted. Without `--cert`/`--key` the development
//! certificate in `assets/net` is used (demo only, never for production).

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use trit_netsvc::SceneServiceStats;
use trit_window::net::{
    DEFAULT_NET_BIND, DEFAULT_NET_USERS, NetError, SliceServerOptions, bind_slice_server,
    dev_psk_secret, load_dev_pems, parse_psk_hex,
};

const USAGE: &str = "\
trit-slice-server — headless authoritative TRIT Crystal Run slice server

USAGE:
  trit-slice-server [OPTIONS]

AUTH / TLS:
  --bind <addr>                 TLS listen address (default 127.0.0.1:7700).
  --udp-bind <addr>             Optional direct reliable-UDP bind address.
  --cert <path>                 Server certificate PEM (default assets/net/dev-cert.pem).
  --key <path>                  Server private key PEM (default assets/net/dev-key.pem).
  --psk <user:64hex>            PSK user (repeatable).
  --password <user:password>    Password user (repeatable).
                                With neither --psk nor --password, the dev users
                                pilot/alice/bob are accepted with the dev PSK.

SERVICE / LIFECYCLE:
  --lease-ticks <n>             Session lease length in ticks (default 300).
  --tick-interval-ns <n>        Authoritative tick interval (default 60 Hz).
  --max-clients <n>             Maximum joined sessions (default 8).
  --max-ticks <n>               Exit gracefully after n runtime ticks.
  --run-ms <n>                  Exit gracefully after n milliseconds.
  --shutdown-file <path>        Exit gracefully when this file exists.
  --log-file <path>             Append activity logs to this file.
  --metrics-file <path>         Write JSON metrics on shutdown.
  -h, --help                    Show this help.
";

#[derive(Clone, Debug)]
struct Options {
    bind: String,
    udp_bind: Option<String>,
    cert: Option<PathBuf>,
    key: Option<PathBuf>,
    psk: Vec<(String, [u8; 32])>,
    passwords: Vec<(String, String)>,
    lease_ticks: u64,
    tick_interval_ns: u64,
    max_clients: usize,
    max_ticks: Option<u64>,
    run_ms: Option<u64>,
    shutdown_file: Option<PathBuf>,
    log_file: Option<PathBuf>,
    metrics_file: Option<PathBuf>,
    help: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            bind: DEFAULT_NET_BIND.to_owned(),
            udp_bind: None,
            cert: None,
            key: None,
            psk: Vec::new(),
            passwords: Vec::new(),
            lease_ticks: 300,
            tick_interval_ns: trit_window::slice::SLICE_FIXED_STEP_NS,
            max_clients: 8,
            max_ticks: None,
            run_ms: None,
            shutdown_file: None,
            log_file: None,
            metrics_file: None,
            help: false,
        }
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("trit-slice-server: error: {message}");
            ExitCode::from(2)
        }
    }
}

fn take_value(args: &[String], index: &mut usize, flag: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("{flag} requires a value"))
}

fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut index = 0;
    while index < args.len() {
        let flag = args[index].as_str();
        match flag {
            "-h" | "--help" => options.help = true,
            "--bind" => options.bind = take_value(args, &mut index, flag)?,
            "--udp-bind" => options.udp_bind = Some(take_value(args, &mut index, flag)?),
            "--cert" => options.cert = Some(PathBuf::from(take_value(args, &mut index, flag)?)),
            "--key" => options.key = Some(PathBuf::from(take_value(args, &mut index, flag)?)),
            "--psk" => {
                let raw = take_value(args, &mut index, flag)?;
                let (user, secret_hex) = raw
                    .split_once(':')
                    .ok_or_else(|| "--psk expects user:64hex".to_owned())?;
                if user.is_empty() {
                    return Err("--psk user must not be empty".to_owned());
                }
                let secret = parse_psk_hex(secret_hex).map_err(|error| error.to_string())?;
                options.psk.push((user.to_owned(), secret));
            }
            "--password" => {
                let raw = take_value(args, &mut index, flag)?;
                let (user, password) = raw
                    .split_once(':')
                    .ok_or_else(|| "--password expects user:password".to_owned())?;
                if user.is_empty() || password.is_empty() {
                    return Err("--password expects non-empty user and password".to_owned());
                }
                options
                    .passwords
                    .push((user.to_owned(), password.to_owned()));
            }
            "--lease-ticks" => {
                let raw = take_value(args, &mut index, flag)?;
                options.lease_ticks = raw
                    .parse()
                    .map_err(|_| format!("invalid --lease-ticks {raw:?}"))?;
            }
            "--tick-interval-ns" => {
                let raw = take_value(args, &mut index, flag)?;
                options.tick_interval_ns = raw
                    .parse()
                    .map_err(|_| format!("invalid --tick-interval-ns {raw:?}"))?;
            }
            "--max-clients" => {
                let raw = take_value(args, &mut index, flag)?;
                options.max_clients = raw
                    .parse()
                    .map_err(|_| format!("invalid --max-clients {raw:?}"))?;
            }
            "--max-ticks" => {
                let raw = take_value(args, &mut index, flag)?;
                options.max_ticks = Some(
                    raw.parse()
                        .map_err(|_| format!("invalid --max-ticks {raw:?}"))?,
                );
            }
            "--run-ms" => {
                let raw = take_value(args, &mut index, flag)?;
                options.run_ms = Some(
                    raw.parse()
                        .map_err(|_| format!("invalid --run-ms {raw:?}"))?,
                );
            }
            "--shutdown-file" => {
                options.shutdown_file = Some(PathBuf::from(take_value(args, &mut index, flag)?))
            }
            "--log-file" => {
                options.log_file = Some(PathBuf::from(take_value(args, &mut index, flag)?))
            }
            "--metrics-file" => {
                options.metrics_file = Some(PathBuf::from(take_value(args, &mut index, flag)?))
            }
            other => return Err(format!("unknown option {other:?} (try --help)")),
        }
        index += 1;
    }
    Ok(options)
}

fn append_log(path: Option<&PathBuf>, line: &str) {
    let Some(path) = path else {
        return;
    };
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{line}");
    }
}

fn metrics_json(addr: std::net::SocketAddr, reason: &str, stats: &SceneServiceStats) -> String {
    format!(
        "{{\n  \"addr\": \"{addr}\",\n  \"reason\": \"{reason}\",\n  \"ticks\": {},\n  \"joins\": {},\n  \"reconnects\": {},\n  \"inputs\": {},\n  \"command_acks\": {},\n  \"handler_failures\": {},\n  \"rejects\": {},\n  \"snapshots_sent\": {},\n  \"snapshot_full\": {},\n  \"snapshot_delta\": {},\n  \"leases_created\": {},\n  \"leases_expired\": {},\n  \"tick_failures\": {},\n  \"errors\": {},\n  \"closed\": true\n}}\n",
        stats.ticks,
        stats.joins,
        stats.reconnects,
        stats.inputs,
        stats.command_acks,
        stats.handler_failures,
        stats.rejects,
        stats.snapshots_sent,
        stats.snapshot_full,
        stats.snapshot_delta,
        stats.leases_created,
        stats.leases_expired,
        stats.tick_failures,
        stats.errors
    )
}

fn build_server_options(options: &Options) -> Result<SliceServerOptions, NetError> {
    let (default_cert, default_key) = if options.cert.is_none() || options.key.is_none() {
        let (cert, key) = load_dev_pems()?;
        (Some(cert), Some(key))
    } else {
        (None, None)
    };
    let cert_pem = match &options.cert {
        Some(path) => fs::read_to_string(path)
            .map_err(|error| NetError::Config(format!("read cert {}: {error}", path.display())))?,
        None => default_cert.unwrap_or_default(),
    };
    let key_pem = match &options.key {
        Some(path) => fs::read_to_string(path)
            .map_err(|error| NetError::Config(format!("read key {}: {error}", path.display())))?,
        None => default_key.unwrap_or_default(),
    };
    let mut psk = options.psk.clone();
    let passwords = options.passwords.clone();
    if psk.is_empty() && passwords.is_empty() {
        let secret = dev_psk_secret();
        for user in DEFAULT_NET_USERS.split(',') {
            psk.push((user.trim().to_owned(), secret));
        }
    }
    Ok(SliceServerOptions {
        bind: options.bind.clone(),
        udp_bind: options.udp_bind.clone(),
        cert_pem,
        key_pem,
        psk,
        passwords,
        lease_ticks: options.lease_ticks,
        tick_interval_ns: options.tick_interval_ns,
        max_clients: options.max_clients,
    })
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let options = parse_options(&args)?;
    if options.help {
        print!("{USAGE}");
        return Ok(());
    }
    let server_options = build_server_options(&options).map_err(|error| error.to_string())?;
    let mut server = bind_slice_server(&server_options).map_err(|error| error.to_string())?;
    let addr = server.addr;
    let udp = server
        .udp_addr
        .map_or_else(|| "none".to_owned(), |address| address.to_string());
    let start_line = format!(
        "listening addr={addr} udp={udp} lease_ticks={} tick_interval_ns={} max_clients={}",
        options.lease_ticks, options.tick_interval_ns, options.max_clients
    );
    println!("{start_line}");
    let _ = io::stdout().flush();
    append_log(options.log_file.as_ref(), &start_line);

    let start = Instant::now();
    let mut last_log = Instant::now();
    let mut last_activity = server.stats();
    let reason = loop {
        if let Some(path) = &options.shutdown_file
            && path.exists()
        {
            break "shutdown-file";
        }
        if let Some(max_ticks) = options.max_ticks
            && server.service.current_tick() >= max_ticks
        {
            break "max-ticks";
        }
        if let Some(run_ms) = options.run_ms
            && start.elapsed() >= Duration::from_millis(run_ms)
        {
            break "run-ms";
        }
        server
            .pump(Duration::from_millis(5))
            .map_err(|error| format!("server pump failed: {error}"))?;
        if last_log.elapsed() >= Duration::from_millis(250) {
            last_log = Instant::now();
            let stats = server.stats();
            if stats.inputs != last_activity.inputs
                || stats.joins != last_activity.joins
                || stats.reconnects != last_activity.reconnects
                || stats.snapshots_sent != last_activity.snapshots_sent
            {
                last_activity = stats;
                let line = format!(
                    "activity tick={} joins={} reconnects={} inputs={} snapshots={} errors={}",
                    server.service.current_tick(),
                    stats.joins,
                    stats.reconnects,
                    stats.inputs,
                    stats.snapshots_sent,
                    stats.errors
                );
                append_log(options.log_file.as_ref(), &line);
            }
        }
    };
    let stats = server.shutdown().map_err(|error| error.to_string())?;
    if let Some(path) = &options.metrics_file {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(path, metrics_json(addr, reason, &stats));
    }
    let final_line = format!(
        "trit-slice-server addr={addr} reason={reason} ticks={} joins={} reconnects={} inputs={} snapshots={} closed=true",
        stats.ticks, stats.joins, stats.reconnects, stats.inputs, stats.snapshots_sent
    );
    append_log(options.log_file.as_ref(), &final_line);
    println!("{final_line}");
    Ok(())
}
