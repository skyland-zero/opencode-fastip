//! 目录变化标记：网关线程写，UI 线程读。
//!
//! 网关在启动与定时间隔刷新上游模型目录。免费模型集合变化时写一个
//! 标记文件；UI 的心跳读到后重新展开分组，并把已接入的 pi / opencode
//! 配置同步一遍（分组本身是 `free:*` 模式，不需要改配置）。

use std::collections::BTreeSet;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::gateway::catalog::Catalog;

/// 标记文件名。
pub const FILE: &str = "catalog-change.json";

/// 一次免费模型变化。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreeChange {
    /// 写入时间（Unix 毫秒），UI 用它判重。
    pub at_ms: u64,
    /// 新增的免费模型 id。
    pub added: Vec<String>,
    /// 消失的免费模型 id。
    pub removed: Vec<String>,
    /// 现在的免费模型总数。
    pub free_total: usize,
}

impl FreeChange {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty()
    }

    /// `免费模型 +2 -1（共 9）`
    pub fn summary(&self) -> String {
        format!(
            "免费模型 +{} -{}（共 {}）",
            self.added.len(),
            self.removed.len(),
            self.free_total
        )
    }
}

/// 比较两份目录里的免费模型。
pub fn diff(old: &Catalog, new: &Catalog) -> FreeChange {
    let before = free_ids(old);
    let after = free_ids(new);
    FreeChange {
        at_ms: crate::log::now_ms(),
        added: after.difference(&before).cloned().collect(),
        removed: before.difference(&after).cloned().collect(),
        free_total: after.len(),
    }
}

/// 目录里的免费模型 id（有序）。
pub fn free_ids(c: &Catalog) -> BTreeSet<String> {
    c.models
        .iter()
        .filter(|m| m.is_free())
        .map(|m| m.id.clone())
        .collect()
}

/// 标记文件（默认在 `%LOCALAPPDATA%\opencode-fastip`）。
#[derive(Debug, Clone)]
pub struct SyncMarker {
    root: PathBuf,
}

impl SyncMarker {
    pub fn real() -> Self {
        Self {
            root: crate::config::Config::data_dir(),
        }
    }

    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn path(&self) -> PathBuf {
        self.root.join(FILE)
    }

    pub fn read(&self) -> Option<FreeChange> {
        let text = std::fs::read_to_string(self.path()).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn write(&self, change: &FreeChange) -> io::Result<()> {
        std::fs::create_dir_all(&self.root)?;
        let text = serde_json::to_string_pretty(change).map_err(io::Error::other)?;
        hosts_core::write_atomic(&self.path(), &format!("{text}\n"))
    }

    /// 只在标记仍是这一条时删除（避免删掉网关刚写的新标记）。
    pub fn clear(&self, at_ms: u64) {
        if self.read().map(|c| c.at_ms == at_ms).unwrap_or(false) {
            let _ = std::fs::remove_file(self.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::catalog::ModelEntry;

    fn entry(id: &str, free: bool) -> ModelEntry {
        ModelEntry {
            id: id.into(),
            name: id.into(),
            canonical_id: String::new(),
            limited_regions: false,
            recommended_api: "chat-completions".into(),
            context: 0,
            max_output: 0,
            input_modalities: vec![],
            output_modalities: vec![],
            input_price: if free { 0.0 } else { 1.0 },
            output_price: if free { 0.0 } else { 1.0 },
            cache_read_price: 0.0,
            priced: true,
            reasoning: false,
            apis: Default::default(),
        }
    }

    fn catalog(ids: &[(&str, bool)]) -> Catalog {
        Catalog {
            fetched_at_ms: 0,
            models: ids.iter().map(|(id, free)| entry(id, *free)).collect(),
        }
    }

    #[test]
    fn diff_reports_added_and_removed_free_models() {
        let old = catalog(&[("a-free", true), ("gone-free", true), ("paid", false)]);
        let new = catalog(&[("a-free", true), ("new-free", true), ("paid", false)]);
        let c = diff(&old, &new);
        assert_eq!(c.added, ["new-free"]);
        assert_eq!(c.removed, ["gone-free"]);
        assert_eq!(c.free_total, 2);
        assert!(!c.is_empty());
        assert_eq!(c.summary(), "免费模型 +1 -1（共 2）");
    }

    #[test]
    fn paid_model_changes_are_ignored() {
        let old = catalog(&[("a-free", true), ("p1", false)]);
        let new = catalog(&[("a-free", true), ("p2", false)]);
        assert!(diff(&old, &new).is_empty());
    }

    #[test]
    fn marker_roundtrips_and_clears() {
        let d = std::env::temp_dir().join(format!(
            "opencode-fastip-sync-{}-{}",
            std::process::id(),
            crate::log::now_ms()
        ));
        let _ = std::fs::remove_dir_all(&d);
        let m = SyncMarker::new(&d);
        assert!(m.read().is_none());

        let c = FreeChange {
            at_ms: 123,
            added: vec!["x".into()],
            removed: vec![],
            free_total: 1,
        };
        m.write(&c).unwrap();
        assert_eq!(m.read(), Some(c.clone()));
        m.clear(999);
        assert!(m.read().is_some(), "别的 at_ms 不能删");
        m.clear(123);
        assert!(m.read().is_none());
        let _ = std::fs::remove_dir_all(&d);
    }
}
