use serde::{Deserialize, Serialize};

use crate::gateway::upstream::{Upstream, UpstreamError};

/// OpenCode Go 额度/用量（来自 `/v1/usage`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayUsage {
    pub rolling: UsageMeter,
    pub weekly: UsageMeter,
    pub monthly: UsageMeter,
    pub fetched_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageMeter {
    /// `ok` / `rate-limited`（未知值原样保留）。
    pub status: String,
    /// 已用百分比（0..=100）。
    pub percent: u8,
    /// ISO 8601 重置时间；5 小时窗口未开始时可能是“现在起 5 小时后”。
    pub resets_at: String,
}

impl GatewayUsage {
    pub fn parse(body: &serde_json::Value) -> Option<Self> {
        let usage = body.get("usage")?;
        Some(Self {
            rolling: UsageMeter::parse(usage.get("rolling")?)?,
            weekly: UsageMeter::parse(usage.get("weekly")?)?,
            monthly: UsageMeter::parse(usage.get("monthly")?)?,
            fetched_at_ms: crate::log::now_ms(),
        })
    }
}

impl UsageMeter {
    fn parse(v: &serde_json::Value) -> Option<Self> {
        let status = v
            .get("status")
            .and_then(|s| s.as_str())
            .unwrap_or("ok")
            .to_string();
        let percent = v.get("percent").and_then(|n| n.as_u64()).unwrap_or(0);
        let percent = percent.min(100) as u8;
        let resets_at = v
            .get("resetsAt")
            .and_then(|s| s.as_str())
            .unwrap_or_default()
            .to_string();
        Some(Self {
            status,
            percent,
            resets_at,
        })
    }

    pub fn is_rate_limited(&self) -> bool {
        self.status == "rate-limited"
    }
}

impl Upstream {
    /// 拉取 OpenCode Go 额度/用量（直连；与 key 绑定）。
    pub async fn fetch_usage(&self) -> Result<GatewayUsage, UpstreamError> {
        if self.key.is_empty() {
            return Err(UpstreamError::NoKey);
        }
        let url = format!("{}/usage", self.base);
        let resp = self
            .authed(self.direct.get(&url))
            .timeout(self.timeout)
            .send()
            .await?;
        let status = resp.status();
        let bytes = crate::gateway::upstream::read_capped(resp, 1024 * 1024)
            .await
            .unwrap_or_default();
        let body = String::from_utf8_lossy(&bytes).into_owned();
        if !status.is_success() {
            return Err(UpstreamError::Status(
                status.as_u16(),
                super::upstream::truncate(&body, 400),
            ));
        }
        let body: serde_json::Value = serde_json::from_str(&body).map_err(|e| {
            UpstreamError::Status(status.as_u16(), format!("usage JSON 解析失败: {e}"))
        })?;
        GatewayUsage::parse(&body).ok_or_else(|| {
            UpstreamError::Status(status.as_u16(), "usage 响应缺少字段".to_string())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_usage_response() {
        let body = serde_json::json!({
            "usage": {
                "rolling": { "status": "ok", "percent": 30, "resetsAt": "2026-11-21T15:00:00.000Z" },
                "weekly": { "status": "rate-limited", "percent": 100, "resetsAt": "2026-11-23T00:00:00.000Z" },
                "monthly": { "status": "ok", "percent": 50, "resetsAt": "2026-12-01T00:00:00.000Z" }
            }
        });
        let u = GatewayUsage::parse(&body).unwrap();
        assert_eq!(u.rolling.percent, 30);
        assert!(!u.rolling.is_rate_limited());
        assert!(u.weekly.is_rate_limited());
        assert_eq!(u.monthly.resets_at, "2026-12-01T00:00:00.000Z");
    }

    #[test]
    fn parse_tolerates_missing_and_clamps() {
        let body = serde_json::json!({
            "usage": {
                "rolling": { "percent": 999 },
                "weekly": { "status": "ok", "percent": 1, "resetsAt": "x" },
                "monthly": { "status": "ok", "percent": 2, "resetsAt": "y" }
            }
        });
        let u = GatewayUsage::parse(&body).unwrap();
        assert_eq!(u.rolling.percent, 100);
        assert_eq!(u.rolling.status, "ok");
        assert_eq!(u.rolling.resets_at, "");
    }

    #[test]
    fn parse_rejects_missing_meter() {
        let body = serde_json::json!({"usage": {"rolling": {"percent": 1}}});
        assert!(GatewayUsage::parse(&body).is_none());
    }
}
