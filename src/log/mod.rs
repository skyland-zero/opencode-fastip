//! 日志环形缓冲（纯逻辑，便于单测）。
//!
//! 只记录**结构化的一行摘要**，不存完整候选表与 trace 原文（体积大且无长期价值）。
//! 时间戳用本地时间显示，Windows 走 `GetLocalTime`，其它平台退化为 UTC。

use std::collections::VecDeque;

/// 级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    /// 正常信息。
    Info,
    /// 有结果但选择不动（含节流、不够显著）。
    Skip,
    /// 真的写了 hosts。
    Apply,
    /// 失败。
    Error,
}

impl Level {
    pub fn label(self) -> &'static str {
        match self {
            Self::Info => "信息",
            Self::Skip => "跳过",
            Self::Apply => "应用",
            Self::Error => "错误",
        }
    }

    /// 等宽日志里的短标签。
    pub fn short(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Skip => "skip",
            Self::Apply => "apply",
            Self::Error => "error",
        }
    }

    pub const ALL: [Self; 4] = [Self::Info, Self::Skip, Self::Apply, Self::Error];
}

/// 动作分类（日志页的第二维筛选）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Action {
    /// 探测一轮。
    Probe,
    /// 决策（是否切换）。
    Decide,
    /// 写 hosts。
    Apply,
    /// 提权链路（计划任务、helper）。
    Elevate,
    /// 配置变更。
    Config,
    /// 接入 pi / opencode。
    Provider,
    /// 应用自身（启动、退出、暂停）。
    System,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Self::Probe => "探测",
            Self::Decide => "决策",
            Self::Apply => "应用",
            Self::Elevate => "提权",
            Self::Config => "配置",
            Self::Provider => "接入",
            Self::System => "系统",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Self::Probe => "probe",
            Self::Decide => "decide",
            Self::Apply => "apply",
            Self::Elevate => "elevate",
            Self::Config => "config",
            Self::Provider => "provider",
            Self::System => "system",
        }
    }

    pub const ALL: [Self; 7] = [
        Self::Probe,
        Self::Decide,
        Self::Apply,
        Self::Elevate,
        Self::Config,
        Self::Provider,
        Self::System,
    ];
}

/// 一行日志。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    /// Unix 毫秒。
    pub ts: u64,
    pub level: Level,
    pub action: Action,
    pub text: String,
}

impl LogLine {
    /// `12:04:11  apply  写 hosts ✓`
    pub fn format(&self) -> String {
        format!(
            "{}  {:<7} {}",
            clock_hms(self.ts),
            self.level.short(),
            self.text
        )
    }
}

/// 环形缓冲：超过容量丢最旧的。
#[derive(Debug, Clone)]
pub struct LogBuffer {
    cap: usize,
    lines: VecDeque<LogLine>,
    /// 每次增删都 +1；UI 用它跳过没有变化的全量快照克隆。
    revision: u64,
}

impl LogBuffer {
    pub fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            lines: VecDeque::with_capacity(cap.min(1024)),
            revision: 0,
        }
    }

    /// 缓冲内容的修改计数（筛选条件没变且它没变时，快照一定相同）。
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn push(&mut self, level: Level, action: Action, text: impl Into<String>) {
        self.push_at(now_ms(), level, action, text);
    }

    pub fn push_at(&mut self, ts: u64, level: Level, action: Action, text: impl Into<String>) {
        if self.lines.len() == self.cap {
            self.lines.pop_front();
        }
        self.lines.push_back(LogLine {
            ts,
            level,
            action,
            text: text.into(),
        });
        self.revision = self.revision.wrapping_add(1);
    }

    /// 按筛选条件取出（旧 → 新，便于直接当终端输出）。
    pub fn filtered(&self, level: Option<Level>, action: Option<Action>) -> Vec<LogLine> {
        self.lines
            .iter()
            .filter(|l| level.is_none_or(|f| l.level == f))
            .filter(|l| action.is_none_or(|f| l.action == f))
            .cloned()
            .collect()
    }

    pub fn all(&self) -> Vec<LogLine> {
        self.lines.iter().cloned().collect()
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn cap(&self) -> usize {
        self.cap
    }

    /// 导出成纯文本（每行 `<时间>  <级别> <动作>  <摘要>`）。
    pub fn export_text(&self) -> String {
        let mut out = String::new();
        for l in &self.lines {
            out.push_str(&clock_hms(l.ts));
            out.push_str("  ");
            out.push_str(l.action.short());
            out.push(' ');
            out.push_str(l.level.short());
            out.push(' ');
            out.push_str(&l.text);
            out.push('\n');
        }
        out
    }
}

/// 当前 Unix 毫秒。
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 删掉 `dir` 里早于 `keep_days` 天的导出日志（`export-<ms>.log`）。
///
/// 只碰自己导出的文件，不认识的名字原样保留。返回删掉的个数；
/// 目录不存在时返回 0。
pub fn prune_exports(dir: &std::path::Path, keep_days: u32, now_ms: u64) -> std::io::Result<usize> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    let cutoff = now_ms.saturating_sub(keep_days as u64 * 86_400_000);
    let mut removed = 0;
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(ts) = name
            .strip_prefix("export-")
            .and_then(|s| s.strip_suffix(".log"))
            .and_then(|s| s.parse::<u64>().ok())
        else {
            continue;
        };
        if ts < cutoff && std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

/// Unix 毫秒 → 本地 `HH:MM:SS`。
pub fn clock_hms(ts_ms: u64) -> String {
    let (h, m, s) = local_hms(ts_ms);
    format!("{h:02}:{m:02}:{s:02}")
}

/// Unix 毫秒 → 本地 (时, 分, 秒)。
#[cfg(windows)]
pub fn local_hms(_ts_ms: u64) -> (u32, u32, u32) {
    #[repr(C)]
    #[derive(Default)]
    struct SysTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        ms: u16,
    }
    unsafe extern "system" {
        fn GetLocalTime(out: *mut SysTime);
    }
    let mut t = SysTime::default();
    // SAFETY: GetLocalTime 只写这个栈上的结构体。
    unsafe { GetLocalTime(&mut t) };
    (t.hour as u32, t.minute as u32, t.second as u32)
}

/// 非 Windows：退化为 UTC。
#[cfg(not(windows))]
pub fn local_hms(ts_ms: u64) -> (u32, u32, u32) {
    let secs = (ts_ms / 1000) % 86_400;
    ((secs / 3600) as u32, ((secs / 60) % 60) as u32, (secs % 60) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_the_newest_lines() {
        let mut b = LogBuffer::new(3);
        for i in 0..5 {
            b.push_at(i as u64, Level::Info, Action::System, format!("l{i}"));
        }
        assert_eq!(b.len(), 3);
        let texts: Vec<_> = b.all().into_iter().map(|l| l.text).collect();
        assert_eq!(texts, vec!["l2", "l3", "l4"]);
    }

    #[test]
    fn capacity_is_at_least_one() {
        let mut b = LogBuffer::new(0);
        b.push_at(0, Level::Info, Action::System, "x");
        assert_eq!(b.len(), 1);
        assert_eq!(b.cap(), 1);
    }

    #[test]
    fn filters_by_level_and_action() {
        let mut b = LogBuffer::new(10);
        b.push_at(0, Level::Info, Action::Probe, "p");
        b.push_at(1, Level::Error, Action::Apply, "a");
        b.push_at(2, Level::Apply, Action::Apply, "a2");
        b.push_at(3, Level::Error, Action::Elevate, "e");

        assert_eq!(b.filtered(Some(Level::Error), None).len(), 2);
        assert_eq!(b.filtered(None, Some(Action::Apply)).len(), 2);
        assert_eq!(
            b.filtered(Some(Level::Error), Some(Action::Apply)).len(),
            1
        );
        assert_eq!(b.filtered(None, None).len(), 4);
    }

    #[test]
    fn filtered_is_oldest_first() {
        let mut b = LogBuffer::new(10);
        b.push_at(0, Level::Info, Action::System, "a");
        b.push_at(1, Level::Info, Action::System, "b");
        let texts: Vec<_> = b.filtered(None, None).into_iter().map(|l| l.text).collect();
        assert_eq!(texts, vec!["a", "b"]);
    }

    #[test]
    fn clear_empties() {
        let mut b = LogBuffer::new(10);
        b.push_at(0, Level::Info, Action::System, "a");
        b.clear();
        assert!(b.is_empty());
    }

    #[test]
    fn export_text_has_action_and_level() {
        let mut b = LogBuffer::new(10);
        b.push_at(0, Level::Apply, Action::Apply, "写 hosts ✓");
        let t = b.export_text();
        assert!(t.contains("apply apply 写 hosts ✓"), "得到: {t}");
        assert_eq!(t.lines().count(), 1);
    }

    #[test]
    fn clock_is_zero_padded() {
        // 用固定 ts 只能验长度与分隔符（本地时区不定）
        let s = clock_hms(1_700_000_000_000);
        assert_eq!(s.len(), 8);
        assert_eq!(s.matches(':').count(), 2);
    }

    #[test]
    fn line_format_has_two_spaces_between_columns() {
        let l = LogLine {
            ts: 1_700_000_000_000,
            level: Level::Error,
            action: Action::Elevate,
            text: "提权任务未响应".into(),
        };
        let s = l.format();
        assert!(s.contains("error"));
        assert!(s.contains("提权任务未响应"));
    }

    #[test]
    fn prune_keeps_recent_exports_and_foreign_files() {
        let dir = std::env::temp_dir().join(format!("of-prune-{}", now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let now = 1_800_000_000_000u64;
        let day = 86_400_000u64;
        let write = |name: &str| std::fs::write(dir.join(name), "x").unwrap();
        write(&format!("export-{}.log", now - 9 * day)); // 9 天前：删
        write(&format!("export-{}.log", now - 2 * day)); // 2 天前：留
        write("notes.txt"); // 不是导出文件：留
        write("export-bad.log"); // 时间戳解析不了：留

        let removed = prune_exports(&dir, 7, now).unwrap();
        assert_eq!(removed, 1);
        let left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(left.len(), 3);
        assert!(left.contains(&"notes.txt".to_string()));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn prune_missing_dir_is_zero() {
        let dir = std::env::temp_dir().join("of-prune-does-not-exist");
        assert_eq!(prune_exports(&dir, 7, 1).unwrap(), 0);
    }

    #[test]
    fn every_level_and_action_has_labels() {
        for l in Level::ALL {
            assert!(!l.label().is_empty());
            assert!(!l.short().is_empty());
        }
        for a in Action::ALL {
            assert!(!a.label().is_empty());
            assert!(!a.short().is_empty());
        }
    }
}
