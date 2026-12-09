//! GUI 与提权 helper 之间交换的两个 JSON 文件。

use crate::block::HostsEntry;

/// 主进程写好、由提权 helper 读取并执行。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Pending {
    /// 请求 id，用于把 result 对回这次请求。
    pub request_id: String,
    /// 要写入的条目。
    pub entries: Vec<HostsEntry>,
    /// 允许写的域名白名单（helper 侧强制校验）。
    pub allowed_domains: Vec<String>,
    /// 写入前把原文件备份到哪（留空则用默认规则）。
    #[serde(default)]
    pub backup_dir: Option<String>,
}

/// 提权 helper 执行完写回的结果。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ApplyResult {
    pub request_id: String,
    pub ok: bool,
    /// 失败时的错误码（`"E_PERM"` `"E_VALIDATE"` `"E_IO"` `"E_FLUSH"` …）。
    #[serde(default)]
    pub code: Option<String>,
    /// 人类可读的说明。
    #[serde(default)]
    pub message: String,
    /// 实际写入的条目。
    #[serde(default)]
    pub applied: Vec<HostsEntry>,
    /// 合并动作：`inserted` / `replaced` / `unchanged`。
    #[serde(default)]
    pub action: String,
    /// 块外被删掉的同域旧记录数。
    #[serde(default)]
    pub removed_foreign: usize,
    /// 完成时间（Unix 毫秒）。
    #[serde(default)]
    pub finished_at_ms: u64,
}

impl ApplyResult {
    pub fn ok(request_id: impl Into<String>) -> Self {
        Self {
            request_id: request_id.into(),
            ok: true,
            code: None,
            message: String::new(),
            applied: Vec::new(),
            action: String::new(),
            removed_foreign: 0,
            finished_at_ms: 0,
        }
    }

    pub fn err(request_id: impl Into<String>, code: &str, message: impl Into<String>) -> Self {
        Self {
            request_id: request_id.into(),
            ok: false,
            code: Some(code.to_string()),
            message: message.into(),
            applied: Vec::new(),
            action: String::new(),
            removed_foreign: 0,
            finished_at_ms: 0,
        }
    }
}
