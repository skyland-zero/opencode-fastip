//! 完整应用链路：写 pending → 触发计划任务 → 轮询结果。

use std::time::{Duration, Instant};

use hosts_core::ApplyResult;

use super::elevate;
use crate::config::Config;

/// 应用失败的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyError {
    /// 计划任务还没注册（需要用户授权一次）。
    TaskMissing,
    /// 计划任务还是旧版，需要重新跑一次 bootstrap。
    TaskOutdated,
    /// 触发失败。
    Trigger(String),
    /// 写 pending 失败。
    Write(String),
    /// 超时没等到结果。
    Timeout(Duration),
    /// helper 明确失败。
    Helper(ApplyResult),
}

impl std::fmt::Display for ApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TaskMissing => write!(f, "提权任务未注册，需要一次性授权"),
            Self::TaskOutdated => write!(
                f,
                "提权任务版本过旧，需要重新运行 bootstrap-task.ps1（一次 UAC）"
            ),
            Self::Trigger(e) => write!(f, "触发计划任务失败: {e}"),
            Self::Write(e) => write!(f, "写 pending 失败: {e}"),
            Self::Timeout(d) => write!(f, "等待结果超时（{} 秒）", d.as_secs()),
            Self::Helper(r) => write!(
                f,
                "helper 失败: {} {}",
                r.code.as_deref().unwrap_or("-"),
                r.message
            ),
        }
    }
}

impl std::error::Error for ApplyError {}

/// 轮询结果的默认超时。
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// 轮询间隔。
pub const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// 把 `ip` 应用到所有 `domains`。
pub fn apply_now(ip: &str, domains: &[String], timeout: Duration) -> Result<ApplyResult, ApplyError> {
    apply_with(timeout, |request_id| {
        let pending = super::build_pending(request_id, ip, domains);
        super::write_pending(&pending).map(|_| ())
    })
}

/// 与 [`apply_now`] 相同，但 pending 的组装交给调用方（便于测试与"钉住某 IP"）。
pub fn apply_with<F>(timeout: Duration, build: F) -> Result<ApplyResult, ApplyError>
where
    F: FnOnce(&str) -> std::io::Result<()>,
{
    match elevate::task_status() {
        elevate::TaskStatus::Ready => {}
        elevate::TaskStatus::Missing => return Err(ApplyError::TaskMissing),
        elevate::TaskStatus::Outdated => return Err(ApplyError::TaskOutdated),
    }

    // request id 用纳秒时间戳，避免与上一轮的结果混淆
    let request_id = format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );

    build(&request_id).map_err(|e| ApplyError::Write(e.to_string()))?;
    elevate::run_task().map_err(ApplyError::Trigger)?;

    wait_for_result(&request_id, timeout)
}

/// 轮询 `result.json` 直到拿到这次请求的结果。
pub fn wait_for_result(request_id: &str, timeout: Duration) -> Result<ApplyResult, ApplyError> {
    let t0 = Instant::now();
    let started_ms = crate::log::now_ms().saturating_sub(1_000);
    loop {
        if let Some(r) = super::read_result(request_id) {
            return if r.ok {
                Ok(r)
            } else {
                Err(ApplyError::Helper(r))
            };
        }
        // apply-hosts 在读不到/解析不了 pending 时可能拿不到 request_id；
        // 这类错误结果用空 request_id 写出，若是本次等待窗口内的新错误则直接返回。
        if let Some(r) = super::read_result_any() {
            if r.request_id.is_empty() && !r.ok && r.finished_at_ms >= started_ms {
                return Err(ApplyError::Helper(r));
            }
        }
        if t0.elapsed() >= timeout {
            return Err(ApplyError::Timeout(timeout));
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// 数据目录是否存在 pending/result（给 UI 显示"上次运行"用）。
pub fn last_result() -> Option<ApplyResult> {
    let text = std::fs::read_to_string(super::result_path()).ok()?;
    serde_json::from_str(&text).ok()
}

/// 配置里的域名列表是否可用（空列表会让 helper 拒绝）。
pub fn domains_from(cfg: &Config) -> Vec<String> {
    cfg.hosts_entries.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_task_is_reported_before_anything_else() {
        // 本机若已注册任务则跳过此断言（避免环境依赖）
        if elevate::task_status() != elevate::TaskStatus::Missing {
            return;
        }
        let e = apply_now("1.2.3.4", &["opencode.ai".to_string()], Duration::from_secs(1));
        assert_eq!(e, Err(ApplyError::TaskMissing));
    }

    #[test]
    fn outdated_task_has_clear_message() {
        let e = ApplyError::TaskOutdated;
        assert!(e.to_string().contains("bootstrap-task.ps1"));
    }

    #[test]
    fn timeout_error_mentions_seconds() {
        let e = ApplyError::Timeout(Duration::from_secs(30));
        assert!(e.to_string().contains("30"));
    }

    #[test]
    fn helper_error_shows_code_and_message() {
        let r = ApplyResult::err("x", "E_PERM", "拒绝访问");
        let e = ApplyError::Helper(r);
        let s = e.to_string();
        assert!(s.contains("E_PERM"));
        assert!(s.contains("拒绝访问"));
    }

    #[test]
    fn domains_come_from_config() {
        let cfg = Config::default();
        let d = domains_from(&cfg);
        assert_eq!(d.len(), 3);
        assert!(d.contains(&"opencode.ai".to_string()));
    }
}
