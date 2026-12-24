//! 游戏进程启动器：编辑器（UI 进程）与游戏进程（`trit-window.exe`）彻底分开。
//!
//! 「▶ 运行」= 用 `std::process::Command` 拉起一个独立的 `trit-window.exe` 进程（自带 winit
//! 窗口 + LSSMJ 渲染），编辑器不内嵌游戏画面、不渲染游戏；「■ 停止」杀掉该子进程。
//! 游戏按自己的 `assets/` 加载同一份 `crystal_slice.scene`。

use std::path::PathBuf;
use std::process::{Child, Command};

pub struct GameProc {
    child: Child,
    pub exe: PathBuf,
    pub pid: u32,
    /// 是否处于暂停（线程挂起）状态。
    pub suspended: bool,
}

/// 50-app 目录（编辑器资源/资产相对它查找）。
pub fn app_root() -> PathBuf {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    strip_verbatim(&p.canonicalize().unwrap_or(p))
}

fn strip_verbatim(p: &std::path::Path) -> PathBuf {
    let s = p.to_string_lossy();
    PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s).to_string())
}

/// 找真实游戏可执行文件：`TRIT_GAME_EXE` → 编辑器同目录 → 常见 cargo 目标目录。
pub fn find_game_exe() -> Option<PathBuf> {
    let mut cands: Vec<PathBuf> = Vec::new();
    if let Ok(p) = std::env::var("TRIT_GAME_EXE") {
        if !p.is_empty() {
            cands.push(PathBuf::from(p));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            cands.push(dir.join("trit-window.exe"));
            cands.push(dir.join("trit-window"));
            if let Some(root) = dir.parent().and_then(|d| d.parent()) {
                cands.push(root.join("trit-window-lite").join("debug").join("trit-window.exe"));
                cands.push(root.join("debug").join("trit-window.exe"));
            }
        }
    }
    let app = app_root();
    cands.push(app.join("target").join("debug").join("trit-window.exe"));
    cands.push(app.join("target").join("release").join("trit-window.exe"));
    cands.push(PathBuf::from("E:/cargo-target/trit-window-lite/debug/trit-window.exe"));
    cands.push(PathBuf::from("E:/cargo-target/trit-window-lite/release/trit-window.exe"));
    cands.into_iter().find(|p| p.is_file())
}

impl GameProc {
    /// 拉起真实游戏进程（独立窗口 / 独立进程号）。
    /// 兼容入口：不带场景裸启动；编辑器现在统一走 [`GameProc::spawn_with_scene`]（带 PIE 临时场景）。
    #[allow(dead_code)]
    pub fn spawn() -> Result<Self, String> {
        Self::spawn_with_scene(None)
    }

    /// 同 [`GameProc::spawn`]，额外把 `TRIT_WINDOW_SCENE` 指到指定 `.scene`
    /// （PIE 用：编辑器把当前内核场景写临时文件，游戏进程照它启动 —— 不需要先把改动保存回工程）。
    pub fn spawn_with_scene(scene: Option<&std::path::Path>) -> Result<Self, String> {
        let exe = find_game_exe().ok_or_else(|| {
            "找不到游戏窗口程序：请先构建游戏，或设置环境变量 TRIT_GAME_EXE 指向它"
                .to_owned()
        })?;
        let mut cmd = Command::new(&exe);
        cmd.current_dir(app_root());
        if let Some(s) = scene {
            cmd.env("TRIT_WINDOW_SCENE", s);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW：独立进程组、不弹控制台黑框。
            cmd.creation_flags(0x0000_0200 | 0x0800_0000);
        }
        let child = cmd
            .spawn()
            .map_err(|e| format!("启动游戏进程失败（{}）：{e}", exe.display()))?;
        let pid = child.id();
        Ok(Self {
            child,
            exe,
            pid,
            suspended: false,
        })
    }

    /// 暂停游戏进程：挂起它的全部线程（Windows：`OpenProcess(PROCESS_SUSPEND_RESUME)` + `ntdll!NtSuspendProcess`）。
    /// 编辑器（UI 进程）不受影响，照常可操作。
    pub fn suspend(&mut self) -> Result<(), String> {
        if self.suspended {
            return Ok(());
        }
        suspend_process(self.pid)?;
        self.suspended = true;
        Ok(())
    }

    /// 继续游戏进程：恢复它的全部线程（`ntdll!NtResumeProcess`）。
    pub fn resume(&mut self) -> Result<(), String> {
        if !self.suspended {
            return Ok(());
        }
        resume_process(self.pid)?;
        self.suspended = false;
        Ok(())
    }

    /// 进程还活着吗？
    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// 停止游戏进程（杀掉整棵进程）。
    pub fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// 调一次 ntdll 的进程挂起 / 恢复函数（`NtSuspendProcess` / `NtResumeProcess`）。
/// 用 kernel32 的 `OpenProcess`（访问权只需 `PROCESS_SUSPEND_RESUME = 0x0800`）+ `GetProcAddress` 拿 ntdll 导出，
/// 不依赖额外的 windows crate。返回 NTSTATUS < 0 视为失败。
#[cfg(windows)]
fn ntdll_proc_call(pid: u32, func: &str) -> Result<(), String> {
    use std::ffi::c_void;
    type NtFn = unsafe extern "system" fn(*mut c_void) -> i32;
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(dw_desired_access: u32, b_inherit_handle: i32, dw_process_id: u32) -> *mut c_void;
        fn CloseHandle(h_object: *mut c_void) -> i32;
        fn GetModuleHandleW(lp_module_name: *const u16) -> *mut c_void;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *mut c_void;
    }
    let wide: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
    let mut fname: Vec<u8> = func.as_bytes().to_vec();
    fname.push(0);
    unsafe {
        let h = OpenProcess(0x0800, 0, pid);
        if h.is_null() {
            return Err(format!("OpenProcess(PROCESS_SUSPEND_RESUME, pid={pid}) 失败"));
        }
        let nt = GetModuleHandleW(wide.as_ptr());
        let f = GetProcAddress(nt, fname.as_ptr());
        if f.is_null() {
            CloseHandle(h);
            return Err(format!("找不到 ntdll!{func}"));
        }
        let f: NtFn = std::mem::transmute(f);
        let status = f(h);
        CloseHandle(h);
        if status < 0 {
            Err(format!("ntdll!{func} 返回 NTSTATUS 0x{:08X}", status as u32))
        } else {
            Ok(())
        }
    }
}

#[cfg(windows)]
fn suspend_process(pid: u32) -> Result<(), String> {
    ntdll_proc_call(pid, "NtSuspendProcess")
}

#[cfg(windows)]
fn resume_process(pid: u32) -> Result<(), String> {
    ntdll_proc_call(pid, "NtResumeProcess")
}

#[cfg(not(windows))]
fn suspend_process(_pid: u32) -> Result<(), String> {
    Err("暂停游戏进程目前只支持 Windows（ntdll!NtSuspendProcess）".to_owned())
}

#[cfg(not(windows))]
fn resume_process(_pid: u32) -> Result<(), String> {
    Err("继续游戏进程目前只支持 Windows（ntdll!NtResumeProcess）".to_owned())
}