//! Per-user "run at login" registration via `HKCU\...\Run` (no admin rights needed).

use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};

const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "DualAudioSync";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn reg(args: &[&str]) -> bool {
    Command::new("reg")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn is_enabled() -> bool {
    reg(&["query", RUN_KEY, "/v", VALUE_NAME])
}

pub fn set_enabled(enabled: bool) -> Result<(), String> {
    let ok = if enabled {
        let exe = std::env::current_exe().map_err(|e| format!("无法获取程序路径：{e}"))?;
        let data = format!("\"{}\" --minimized", exe.display());
        reg(&["add", RUN_KEY, "/v", VALUE_NAME, "/t", "REG_SZ", "/d", &data, "/f"])
    } else {
        reg(&["delete", RUN_KEY, "/v", VALUE_NAME, "/f"])
    };
    if ok {
        Ok(())
    } else {
        Err("修改开机启动设置失败".to_string())
    }
}
