//! 提权 helper：读 pending.json → 校验 → 原子写 hosts → flushdns → 写结果。
//!
//! 由计划任务以 `RunLevel = Highest` 拉起，主进程永远是普通权限。
//!
//! ```text
//! apply-hosts.exe <pending.json> [--result <result.json>] [--work-dir <dir>]
//!                              [--dry-run] [--hosts <hosts path>] [--no-flush]
//! ```
//!
//! `--work-dir` 由计划任务固定传入（ProgramData 下、只有管理员可写），
//! 请求方不能指定备份/锁目录；`--hosts` / `--no-flush` 只给写入测试和自测用。
//!
//! 退出码：0 成功 · 1 失败（结果仍会写入 result.json）· 2 用法错误

// 由计划任务拉起时不要开控制台窗口；结果一律写 result.json，不靠 stdout。
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{SystemTime, UNIX_EPOCH};

use hosts_core::{ApplyResult, Pending, validate_pinned};

/// 协议标记，必须留在二进制里：主进程据此识别计划任务指向的 helper 是否为新版。
/// 与 `hosts::HELPER_PROTOCOL_MARKER` 保持一致。
const PROTOCOL_MARKER: &str = "opencode-fastip-helper-v2";

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn system_root() -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

/// Windows 的 hosts 路径。
fn hosts_path() -> PathBuf {
    system_root()
        .join("System32")
        .join("drivers")
        .join("etc")
        .join("hosts")
}

/// 默认的备份/锁目录（仅开发自测；计划任务会显式传 `--work-dir`）。
fn data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("opencode-fastip")
}

/// 不可预测的临时文件名后缀，避免被预先放好的重解析点劫持。
fn unique_nonce() -> u64 {
    use std::hash::{BuildHasher, Hasher};

    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(now_ms());
    h.write_u32(std::process::id());
    h.finish()
}

/// 同一时刻只允许一个实例跑：用一个带超时的锁文件。
struct Guard(PathBuf);

impl Guard {
    fn acquire(dir: &Path) -> Option<Self> {
        let _ = fs::create_dir_all(dir);
        let path = dir.join(".apply.lock");
        for _ in 0..2 {
            match fs::OpenOptions::new().create_new(true).write(true).open(&path) {
                Ok(mut f) => {
                    let _ = writeln!(f, "{} {}", std::process::id(), now_ms());
                    return Some(Self(path));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    // 60 秒以上的锁视为残留
                    let stale = fs::metadata(&path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .map(|d| d.as_secs() > 60)
                        .unwrap_or(true);
                    if stale {
                        let _ = fs::remove_file(&path);
                        continue;
                    }
                    return None;
                }
                Err(_) => return None,
            }
        }
        None
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn flush_dns() -> Result<(), String> {
    // 用绝对路径，避免提权 helper 从 PATH 里跑到用户可写的同名程序。
    let mut cmd = Command::new(system_root().join("System32").join("ipconfig.exe"));
    cmd.arg("/flushdns");
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let out = cmd
        .output()
        .map_err(|e| format!("启动 ipconfig 失败: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "ipconfig /flushdns 退出码 {:?}: {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

fn write_result(path: &Path, result: &ApplyResult) -> std::io::Result<()> {
    let json = serde_json::to_string_pretty(result)
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("result.json");
    // 原子写；create_new 避免跟随别人预先放好的符号链接/硬链接
    let mut last_err = None;
    for _ in 0..8 {
        let tmp = path.with_file_name(format!(".{name}.{}.tmp", unique_nonce()));
        match fs::OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(mut f) => {
                f.write_all(json.as_bytes())?;
                f.sync_all()?;
                drop(f);
                return match fs::rename(&tmp, path) {
                    Ok(()) => Ok(()),
                    Err(e) => {
                        let _ = fs::remove_file(&tmp);
                        Err(e)
                    }
                };
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                last_err = Some(e);
            }
            Err(e) => return Err(e),
        }
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::other("无法创建临时结果文件")))
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(pending_path) = args.next() else {
        eprintln!(
            "用法: apply-hosts <pending.json> [--result <result.json>] [--work-dir <dir>] \
             [--dry-run] [--hosts <hosts path>] [--no-flush]  (protocol {PROTOCOL_MARKER})"
        );
        return ExitCode::from(2);
    };
    let pending_path = PathBuf::from(pending_path);

    let mut result_path = pending_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("result.json");
    let mut work_dir_override: Option<PathBuf> = None;
    let mut dry_run = false;
    let mut no_flush = false;
    let mut hosts_override: Option<PathBuf> = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--result" => {
                if let Some(p) = args.next() {
                    result_path = PathBuf::from(p);
                }
            }
            "--work-dir" => {
                if let Some(p) = args.next() {
                    work_dir_override = Some(PathBuf::from(p));
                }
            }
            "--hosts" => {
                if let Some(p) = args.next() {
                    hosts_override = Some(PathBuf::from(p));
                }
            }
            "--dry-run" => dry_run = true,
            "--no-flush" => no_flush = true,
            other => {
                eprintln!("未知参数: {other}");
                return ExitCode::from(2);
            }
        }
    }

    // 读 pending
    let text = match fs::read_to_string(&pending_path) {
        Ok(t) => t,
        Err(e) => {
            let mut r = ApplyResult::err(
                "",
                "E_READ",
                format!("读不到 {}: {e}", pending_path.display()),
            );
            r.finished_at_ms = now_ms();
            let _ = write_result(&result_path, &r);
            return ExitCode::from(1);
        }
    };
    let pending: Pending = match serde_json::from_str(&text) {
        Ok(p) => p,
        Err(e) => {
            let request_id = serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|v| {
                    v.get("request_id")
                        .and_then(|s| s.as_str())
                        .map(ToOwned::to_owned)
                })
                .unwrap_or_default();
            let mut r = ApplyResult::err(request_id, "E_PARSE", format!("pending.json 解析失败: {e}"));
            r.finished_at_ms = now_ms();
            let _ = write_result(&result_path, &r);
            return ExitCode::from(1);
        }
    };

    // 校验（域名策略固定在 helper 侧，不信任主进程）
    if let Err(e) = validate_pinned(&pending.entries) {
        let mut r = ApplyResult::err(pending.request_id.clone(), "E_VALIDATE", e.to_string());
        r.finished_at_ms = now_ms();
        let _ = write_result(&result_path, &r);
        return ExitCode::from(1);
    }

    if dry_run {
        let mut r = ApplyResult::ok(pending.request_id.clone());
        r.message = format!("dry-run: 将写入 {} 条", pending.entries.len());
        r.applied = pending.entries.clone();
        r.finished_at_ms = now_ms();
        let _ = write_result(&result_path, &r);
        return ExitCode::SUCCESS;
    }

    // 单实例：目录由计划任务固定传入，请求方不能改
    let work_dir = work_dir_override.unwrap_or_else(data_dir);
    let Some(_guard) = Guard::acquire(&work_dir) else {
        let mut r = ApplyResult::err(
            pending.request_id.clone(),
            "E_BUSY",
            "另一个 apply-hosts 正在运行",
        );
        r.finished_at_ms = now_ms();
        let _ = write_result(&result_path, &r);
        return ExitCode::from(1);
    };

    // 落盘
    let hosts = hosts_override.unwrap_or_else(hosts_path);
    let applied = hosts_core::apply(&hosts, &pending.entries, Some(&work_dir), 5);
    let (action, removed_foreign) = match applied {
        Ok(v) => v,
        Err(e) => {
            let code = match e.kind() {
                std::io::ErrorKind::PermissionDenied => "E_PERM",
                std::io::ErrorKind::NotFound => "E_NOFILE",
                _ => "E_IO",
            };
            let mut r = ApplyResult::err(
                pending.request_id.clone(),
                code,
                format!("写 {} 失败: {e}", hosts.display()),
            );
            r.finished_at_ms = now_ms();
            let _ = write_result(&result_path, &r);
            return ExitCode::from(1);
        }
    };

    // 刷 DNS 缓存：失败不算整体失败，只记一条警告
    let mut message = String::new();
    if !no_flush {
        if let Err(e) = flush_dns() {
            message = format!("警告: {e}");
        }
    }

    let mut r = ApplyResult::ok(pending.request_id.clone());
    r.applied = pending.entries.clone();
    r.action = match action {
        hosts_core::BlockAction::Inserted => "inserted",
        hosts_core::BlockAction::Replaced => "replaced",
        hosts_core::BlockAction::Unchanged => "unchanged",
    }
    .to_string();
    r.removed_foreign = removed_foreign;
    r.message = message;
    r.finished_at_ms = now_ms();

    if let Err(e) = write_result(&result_path, &r) {
        eprintln!("写结果失败: {e}");
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}
