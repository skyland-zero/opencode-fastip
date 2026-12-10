//! 计划任务的注册、检测与触发。
//!
//! 只做"普通权限能做的事"：`schtasks` 的查询与运行。
//! 注册需要管理员，走 `scripts/bootstrap-task.ps1`（一次 UAC）。

use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

/// CREATE_NO_WINDOW：GUI 应用拉起控制台子进程时不闪黑框。
#[cfg(windows)]
const NO_WINDOW: u32 = 0x0800_0000;

/// 计划任务名。
pub const TASK_NAME: &str = "opencode-fastip\\ApplyHosts";

/// 任务是否已注册。
pub fn task_exists() -> bool {
    let mut cmd = Command::new("schtasks");
    cmd.args(["/Query", "/TN", TASK_NAME]);
    #[cfg(windows)]
    cmd.creation_flags(NO_WINDOW);
    let out = cmd.output();
    matches!(out, Ok(o) if o.status.success())
}

/// 触发任务（普通权限即可，任务本身带 Highest）。
pub fn run_task() -> Result<(), String> {
    let mut cmd = Command::new("schtasks");
    cmd.args(["/Run", "/TN", TASK_NAME]);
    #[cfg(windows)]
    cmd.creation_flags(NO_WINDOW);
    let out = cmd
        .output()
        .map_err(|e| format!("启动 schtasks 失败: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "schtasks /Run 退出码 {:?}: {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// 生成注册命令（给 UI 的"需要授权"提示用，用户可复制粘贴）。
pub fn bootstrap_command(install_dir: &str) -> String {
    format!(
        r#"powershell -NoProfile -ExecutionPolicy Bypass -File "{install_dir}\scripts\bootstrap-task.ps1""#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_name_is_namespaced() {
        assert!(TASK_NAME.contains('\\'));
        assert!(TASK_NAME.starts_with("opencode-fastip"));
    }

    #[test]
    fn bootstrap_command_quotes_path() {
        let c = bootstrap_command(r"C:\Program Files\opencode-fastip");
        assert!(c.contains(r#""C:\Program Files\opencode-fastip\scripts\bootstrap-task.ps1""#));
    }

    #[test]
    fn run_task_fails_gracefully_when_missing() {
        // 本机还没注册任务时应返回 Err 而不是 panic
        if !task_exists() {
            assert!(run_task().is_err());
        }
    }
}
