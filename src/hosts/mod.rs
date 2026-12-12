//! 把决策结果交给提权 helper。
//!
//! 主进程（普通权限）只做三件事：写 `pending.json` → 触发计划任务 → 轮询 `result.json`。
//! 真正的 hosts 写入在 `apply-hosts.exe` 里，见 `src/bin/apply-hosts.rs`。

pub mod apply;
pub mod elevate;

use std::path::PathBuf;

/// 编译进 `apply-hosts.exe` 的协议标记。
///
/// 主进程读取计划任务指向的 helper 文件，靠它判断 helper 是否与当前的
/// pending/参数协议匹配。只查任务 XML 不够：XML 可以是新版，指向的 exe 却还是旧版。
pub const HELPER_PROTOCOL_MARKER: &[u8] = b"opencode-fastip-helper-v2";

use hosts_core::{ApplyResult, HostsEntry, Pending};

use crate::config::Config;

/// `pending.json` 路径（普通权限写，helper 只读）。
pub fn pending_path() -> PathBuf {
    Config::data_dir().join("pending.json")
}

/// 提权 helper 的受保护状态目录：备份、锁、结果。
pub fn state_dir() -> PathBuf {
    std::env::var_os("ProgramData")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(Config::data_dir)
        .join("opencode-fastip")
}

/// `result.json` 路径。
///
/// 放在 ProgramData（管理员可写、Users 可读），避免提权 helper 往用户可写目录写结果。
pub fn result_path() -> PathBuf {
    state_dir().join("result.json")
}

/// 用同一个 IP 覆盖所有目标域名，组装出 pending。
///
/// helper 不信任主进程：域名策略在 helper 里固定为 `opencode.ai` 及子域，
/// 请求里没有白名单/路径字段可以改。
pub fn build_pending(request_id: &str, ip: &str, domains: &[String]) -> Pending {
    Pending {
        request_id: request_id.to_string(),
        entries: domains
            .iter()
            .map(|d| HostsEntry::new(ip, d.clone()))
            .collect(),
    }
}

/// 写 pending 到磁盘（原子写）。
pub fn write_pending(pending: &Pending) -> std::io::Result<PathBuf> {
    let path = pending_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let json = serde_json::to_string_pretty(pending)
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json.as_bytes())?;
    std::fs::rename(&tmp, &path)?;
    Ok(path)
}

/// 读 result（不存在或不是这次请求时返回 None）。
pub fn read_result(request_id: &str) -> Option<ApplyResult> {
    let text = std::fs::read_to_string(result_path()).ok()?;
    let r: ApplyResult = serde_json::from_str(&text).ok()?;
    (r.request_id == request_id).then_some(r)
}

/// 读当前 result（不校验 request_id）。
pub fn read_result_any() -> Option<ApplyResult> {
    let text = std::fs::read_to_string(result_path()).ok()?;
    serde_json::from_str(&text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_covers_all_domains_with_same_ip() {
        let domains = vec!["opencode.ai".to_string(), "www.opencode.ai".to_string()];
        let p = build_pending("r1", "104.18.32.1", &domains);
        assert_eq!(p.request_id, "r1");
        assert_eq!(p.entries.len(), 2);
        assert!(p.entries.iter().all(|e| e.ip == "104.18.32.1"));
    }

    #[test]
    fn pending_passes_its_own_validation() {
        let domains = vec!["opencode.ai".to_string()];
        let p = build_pending("r1", "104.18.32.1", &domains);
        assert!(hosts_core::validate_pinned(&p.entries).is_ok());
    }

    #[test]
    fn empty_domain_list_is_rejected_by_validation() {
        let p = build_pending("r1", "104.18.32.1", &[]);
        assert!(hosts_core::validate_pinned(&p.entries).is_err());
    }

    #[test]
    fn request_cannot_widen_domain_policy() {
        let p = build_pending("r1", "104.18.32.1", &["evil.example".to_string()]);
        assert_eq!(
            hosts_core::validate_pinned(&p.entries),
            Err(hosts_core::Error::DomainNotAllowed("evil.example".into()))
        );
    }
}
