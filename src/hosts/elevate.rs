//! 计划任务的注册、检测与触发。
//!
//! 只做"普通权限能做的事"：`schtasks` 的查询与运行。
//! 注册需要管理员，走 `scripts/bootstrap-task.ps1`（一次 UAC）。

use std::path::PathBuf;
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

/// CREATE_NO_WINDOW：GUI 应用拉起控制台子进程时不闪黑框。
#[cfg(windows)]
const NO_WINDOW: u32 = 0x0800_0000;

/// 计划任务名。
pub const TASK_NAME: &str = "opencode-fastip\\ApplyHosts";

fn system_root() -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

fn schtasks_path() -> PathBuf {
    system_root().join("System32").join("schtasks.exe")
}

fn powershell_path() -> PathBuf {
    system_root()
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe")
}

/// 提权任务的可用状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    /// 任务不存在。
    Missing,
    /// 任务存在，但还是旧版（helper 在用户可写目录 / 没有固定 work-dir）。
    Outdated,
    /// 任务已按新的信任边界注册。
    Ready,
}

impl TaskStatus {
    pub fn is_ready(self) -> bool {
        self == Self::Ready
    }
}

fn decode_xml(bytes: &[u8]) -> String {
    // `schtasks /XML` 常输出 UTF-16 LE（带 BOM）；也有环境输出 UTF-8。
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    // 有些环境不带 BOM，但 ASCII XML 里会出现大量 0 字节。
    let zeros = bytes.iter().take(64).filter(|&&b| b == 0).count();
    if zeros > 8 {
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn task_xml_is_ready(xml: &str) -> bool {
    xml.contains("apply-hosts.exe")
        && xml.contains("--work-dir")
        && xml.contains("HighestAvailable")
}

fn xml_unescape(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// 任务 XML 里 `<Command>` 指向的 helper 路径。
fn helper_path(xml: &str) -> Option<String> {
    let start = xml.find("<Command>")? + "<Command>".len();
    let rest = xml.get(start..)?;
    let end = rest.find("</Command>")?;
    Some(xml_unescape(rest.get(..end)?))
}

/// helper 二进制是否带有当前协议标记。
///
/// 任务 XML 是新版不代表指向的 exe 是新版：旧 exe 会因为没有 `--work-dir`
/// 直接以退出码 2 失败，且不写 result.json，主进程只能等到超时。
fn helper_is_current(path: &str) -> bool {
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    let marker = crate::hosts::HELPER_PROTOCOL_MARKER;
    bytes.windows(marker.len()).any(|w| w == marker)
}

/// 查询任务 XML，并按新版动作参数与 helper 二进制版本判断是否就绪。
pub fn task_status() -> TaskStatus {
    let mut cmd = Command::new(schtasks_path());
    cmd.args(["/Query", "/TN", TASK_NAME, "/XML"]);
    #[cfg(windows)]
    cmd.creation_flags(NO_WINDOW);
    let out = match cmd.output() {
        Ok(o) if o.status.success() => o,
        _ => return TaskStatus::Missing,
    };
    let xml = decode_xml(&out.stdout);
    if !task_xml_is_ready(&xml) {
        return TaskStatus::Outdated;
    }
    let Some(path) = helper_path(&xml) else {
        return TaskStatus::Outdated;
    };
    if !helper_is_current(&path) {
        return TaskStatus::Outdated;
    }
    TaskStatus::Ready
}

/// 任务是否存在（不判断是否为新版）。
pub fn task_exists() -> bool {
    task_status() != TaskStatus::Missing
}

/// 触发任务（普通权限即可，任务本身带 Highest）。
pub fn run_task() -> Result<(), String> {
    let mut cmd = Command::new(schtasks_path());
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

/// 找到 bootstrap-task.ps1：打包后在 `{app}\scripts`，开发时在仓库 `scripts`。
pub fn bootstrap_script_path() -> Option<std::path::PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let p = dir.join("scripts").join("bootstrap-task.ps1");
            if p.is_file() {
                return Some(p);
            }
        }
    }
    let dev = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("scripts")
        .join("bootstrap-task.ps1");
    dev.is_file().then_some(dev)
}

/// 通过 UAC 拉起 bootstrap 脚本（用户仍会看到一次 UAC 确认）。
pub fn run_bootstrap() -> Result<(), String> {
    let script =
        bootstrap_script_path().ok_or_else(|| "找不到 scripts\\bootstrap-task.ps1".to_string())?;
    // 路径会嵌进单引号包住的 -ArgumentList，单引号需要按 PowerShell 规则转义。
    let path = script.display().to_string().replace('\'', "''");
    let ps = powershell_path();
    let command = format!(
        "Start-Process -Verb RunAs -FilePath \"{}\" -ArgumentList \
         '-NoProfile -ExecutionPolicy Bypass -File \"{path}\"'",
        ps.display()
    );
    let mut cmd = Command::new(ps);
    cmd.args([
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        &command,
    ]);
    #[cfg(windows)]
    cmd.creation_flags(NO_WINDOW);
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("启动管理员授权失败: {e}"))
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
        if task_status() == TaskStatus::Missing {
            assert!(run_task().is_err());
        }
    }

    #[test]
    fn decodes_utf16_task_xml() {
        let xml = "<Task><Actions><Exec><Arguments>--work-dir \"C:\\ProgramData\\x\"</Arguments></Exec></Actions></Task>";
        let mut bytes = vec![0xFF, 0xFE];
        for unit in xml.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        let decoded = decode_xml(&bytes);
        assert!(decoded.contains("--work-dir"));

        let no_bom: Vec<u8> = xml.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        assert!(decode_xml(&no_bom).contains("--work-dir"));
    }

    #[test]
    fn helper_path_from_task_xml() {
        let xml = r"<Task><Actions><Exec><Command>C:\Program Files\A&amp;B\apply-hosts.exe</Command><Arguments>--work-dir</Arguments></Exec></Actions></Task>";
        assert_eq!(
            helper_path(xml).as_deref(),
            Some(r"C:\Program Files\A&B\apply-hosts.exe")
        );
        assert_eq!(helper_path("<Task/>"), None);
    }

    #[test]
    fn helper_marker_check_distinguishes_versions() {
        let dir = std::env::temp_dir().join(format!("fastip-marker-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let new = dir.join("new.exe");
        let old = dir.join("old.exe");
        let mut content = b"prefix ".to_vec();
        content.extend_from_slice(crate::hosts::HELPER_PROTOCOL_MARKER);
        content.extend_from_slice(b" suffix");
        std::fs::write(&new, content).unwrap();
        std::fs::write(&old, b"prefix --work-dir --result suffix").unwrap();
        assert!(helper_is_current(&new.to_string_lossy()));
        assert!(!helper_is_current(&old.to_string_lossy()));
        assert!(!helper_is_current(&dir.join("missing.exe").to_string_lossy()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_task_xml_is_outdated() {
        let old = "<Task><Actions><Exec><Command>C:\\Users\\x\\apply-hosts.exe</Command>\
                   <Arguments>pending.json --result result.json</Arguments></Exec></Actions></Task>";
        assert!(!task_xml_is_ready(old));

        let new = "<Task><Actions><Exec><Command>C:\\Program Files\\opencode-fastip\\apply-hosts.exe</Command>\
                   <Arguments>pending.json --result result.json --work-dir C:\\ProgramData\\opencode-fastip</Arguments>\
                   </Exec></Actions><RunLevel>HighestAvailable</RunLevel></Task>";
        assert!(task_xml_is_ready(new));
    }
}
