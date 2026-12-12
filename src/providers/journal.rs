//! 接入日志：快照、JSON 指针、可逆写入。
//!
//! 每个目标只有一份「当前接入」记录（`active/`）。重复应用沿用最初的
//! before、只更新 after，所以撤销永远回到第一次接入前的状态。
//! 撤销前再把现场备份到 `pre-undo-<时间戳>/`。

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Target;

/// 保留多少份撤销前的现场备份。
pub const KEEP_PRE_UNDO: usize = 5;

/// 一个被改过的 JSON 指针及其前后值。
///
/// `before`/`after` 里 `None` 有两种含义，必须靠 present 标记区分：
/// 键不存在 vs 键存在但值是 JSON `null`。旧格式 meta 没有这两个字段，
/// 按默认 `true` 读：旧的 `Some(v)` 仍是「存在」；旧的 `None`（当时当成不存在）
/// 会变成「显式 null」——撤销时把键设回 null 而非删除，是无害的历史收敛。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Touched {
    pub pointer: String,
    #[serde(default)]
    pub before: Option<Value>,
    #[serde(default)]
    pub after: Option<Value>,
    #[serde(default = "default_true")]
    pub before_present: bool,
    #[serde(default = "default_true")]
    pub after_present: bool,
}

fn default_true() -> bool {
    true
}

impl Touched {
    pub fn new(pointer: impl Into<String>, before: Option<Value>, after: Option<Value>) -> Self {
        Self {
            before_present: before.is_some(),
            after_present: after.is_some(),
            pointer: pointer.into(),
            before,
            after,
        }
    }
}

/// 一个目标文件。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileRecord {
    pub path: PathBuf,
    pub name: String,
    /// 接入前文件是否存在。
    pub before_exists: bool,
    pub touched: Vec<Touched>,
}

/// 当前接入记录。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub target: Target,
    pub at_ms: u64,
    pub updated_ms: u64,
    pub provider: String,
    pub models: usize,
    pub files: Vec<FileRecord>,
}

/// 一次要写入的文件。
#[derive(Debug, Clone)]
pub struct FileEdit {
    pub path: PathBuf,
    /// 原文；`None` = 文件原本不存在。
    pub before_text: Option<String>,
    pub after_text: String,
    pub touched: Vec<Touched>,
}

/// 应用结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommitReport {
    pub written: Vec<PathBuf>,
    pub unchanged: bool,
}

/// 撤销时的一个冲突字段。
#[derive(Debug, Clone, PartialEq)]
pub struct Conflict {
    pub path: PathBuf,
    pub pointer: String,
    pub expected: Option<Value>,
    pub current: Option<Value>,
}

/// 撤销计划里的一个文件。
#[derive(Debug, Clone)]
pub struct UndoFile {
    pub path: PathBuf,
    pub name: String,
    pub before_exists: bool,
    pub current_text: Option<String>,
    pub current_doc: Option<Value>,
    pub after_doc: Option<Value>,
    /// 只撤掉自己写的字段后的文档。
    pub surgical_text: Option<String>,
    /// 接入前的原文。
    pub full_text: Option<String>,
    pub has_conflict: bool,
}

/// 撤销计划：先算好，再由用户决定冲突怎么办。
#[derive(Debug, Clone)]
pub struct UndoPlan {
    pub target: Target,
    pub at_ms: u64,
    /// 计划对应的接入记录版本；执行前复验，变了就作废（期间可能重新应用过）。
    pub updated_ms: u64,
    pub files: Vec<UndoFile>,
    pub conflicts: Vec<Conflict>,
}

impl UndoPlan {
    pub fn has_conflicts(&self) -> bool {
        !self.conflicts.is_empty()
    }
}

/// 有冲突时怎么办。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictMode {
    /// 什么都不做。
    Cancel,
    /// 只撤没有冲突的字段。
    Skip,
    /// 冲突文件整份恢复成接入前的原文。
    Restore,
}

/// 撤销结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UndoReport {
    pub restored: Vec<PathBuf>,
    pub skipped: usize,
    /// 未完全撤完（跳过/失败/残留冲突）：journal 保留着，还能再次撤销。
    pub retained: bool,
}

/// 接入记录 meta 的三态。
#[derive(Debug, Clone)]
pub enum MetaState {
    Missing,
    Corrupt(String),
    Entry(Entry),
}

/// 统一文本视图：去掉 UTF-8 BOM。pi/opencode 计划里存的 before 已去 BOM，
/// 乐观锁和撤销计划拿原文比时必须用同一视图，否则 BOM 文件永远比不上、也解析不了。
fn normalize_text(text: Option<String>) -> Option<String> {
    text.map(|t| t.strip_prefix('\u{feff}').unwrap_or(&t).to_string())
}

/// 备份根目录 + 一套操作。
#[derive(Debug, Clone)]
pub struct Journal {
    root: PathBuf,
}

impl Journal {
    /// `%LOCALAPPDATA%\opencode-fastip\provider-backups`。
    pub fn real() -> Self {
        Self {
            root: crate::config::Config::data_dir().join("provider-backups"),
        }
    }

    /// 指定根目录（测试用）。
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn target_dir(&self, t: Target) -> PathBuf {
        self.root.join(t.key())
    }

    pub fn active_dir(&self, t: Target) -> PathBuf {
        self.target_dir(t).join("active")
    }

    fn meta_path(&self, t: Target) -> PathBuf {
        self.active_dir(t).join("meta.json")
    }

    fn before_path(&self, t: Target, name: &str) -> PathBuf {
        self.active_dir(t).join(format!("{name}.before"))
    }

    fn after_path(&self, t: Target, name: &str) -> PathBuf {
        self.active_dir(t).join(format!("{name}.after"))
    }

    /// 当前接入记录的完整状态：损坏与不存在必须能区分，
    /// 否则下一次 apply 会把损坏前的原始备份当成新 before 覆盖掉。
    pub fn meta_state(&self, t: Target) -> MetaState {
        match fs::read_to_string(self.meta_path(t)) {
            Ok(text) => match serde_json::from_str(&text) {
                Ok(entry) => MetaState::Entry(entry),
                Err(e) => MetaState::Corrupt(e.to_string()),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => MetaState::Missing,
            Err(e) => MetaState::Corrupt(e.to_string()),
        }
    }

    /// 当前接入记录（损坏时同 Missing 返回 None；要区分用 [`Self::meta_state`]）。
    pub fn active(&self, t: Target) -> Option<Entry> {
        match self.meta_state(t) {
            MetaState::Entry(entry) => Some(entry),
            _ => None,
        }
    }

    pub fn has_active(&self, t: Target) -> bool {
        matches!(self.meta_state(t), MetaState::Entry(_))
    }

    /// 失败时把 meta 与 .after 备份恢复成提交前的样子。
    fn restore_entry_snapshot(
        &self,
        t: Target,
        was_active: bool,
        old_meta_text: &Option<String>,
        old_afters: &[(PathBuf, Option<String>)],
    ) {
        for (path, old) in old_afters {
            match old {
                Some(text) => {
                    let _ = hosts_core::write_atomic(path, text);
                }
                None => {
                    let _ = fs::remove_file(path);
                }
            }
        }
        if was_active {
            if let Some(text) = old_meta_text {
                let _ = hosts_core::write_atomic(&self.meta_path(t), text);
            }
        } else {
            let _ = fs::remove_dir_all(self.active_dir(t));
        }
    }

    /// 写入一组文件编辑，并合并进当前接入记录。
    ///
    /// 顺序是备份 → meta → 目标文件（write-ahead）：崩溃时 `.before` 一定先就位，
    /// 最差是 meta 说了已应用但目标没写全，撤销时按冲突整份恢复即可，原件不丢。
    pub fn commit(
        &self,
        t: Target,
        provider: &str,
        models: usize,
        edits: Vec<FileEdit>,
    ) -> Result<CommitReport, String> {
        if edits.is_empty() {
            return Ok(CommitReport {
                unchanged: true,
                ..Default::default()
            });
        }

        let now = crate::log::now_ms();
        let existing = match self.meta_state(t) {
            MetaState::Entry(entry) => Some(entry),
            MetaState::Missing => None,
            MetaState::Corrupt(e) => {
                return Err(format!(
                    "{} 已损坏（{e}），已保留现有备份，请修复或删除后重试",
                    self.meta_path(t).display()
                ));
            }
        };
        let was_active = existing.is_some();
        let old_meta_text = if was_active {
            fs::read_to_string(self.meta_path(t)).ok()
        } else {
            None
        };
        let mut entry = existing.clone().unwrap_or(Entry {
            target: t,
            at_ms: now,
            updated_ms: now,
            provider: provider.to_string(),
            models,
            files: Vec::new(),
        });
        entry.updated_ms = now;
        entry.provider = provider.to_string();
        entry.models = models;

        // 手动修改守卫：标量字段（默认模型、enabledModels 等）自上次接入后被用户改过时，
        // 不静默覆盖——重复应用沿用第一份 before 的语义下，被覆盖的修改无处可退。
        // provider 整块豁免：计划时已把用户附加的键合并回来，不算丢失。
        if let Some(old_entry) = &existing {
            for e in &edits {
                let Some(rec) = old_entry.files.iter().find(|f| f.path == e.path) else {
                    continue;
                };
                for x in &e.touched {
                    if is_container_or_provider_pointer(&x.pointer) {
                        continue;
                    }
                    if let Some(prev) = rec.touched.iter().find(|y| y.pointer == x.pointer)
                        && x.before != prev.after
                    {
                        return Err(format!(
                            "{} 的 {} 在上次接入后被手动修改过，已停止覆盖；请先撤销接入或恢复该字段后重试",
                            e.path.display(),
                            x.pointer
                        ));
                    }
                }
            }
        }

        // 乐观锁：计划时的原文必须仍是现在的原文（两边统一去 BOM 后比）。
        // 读不到不等于不存在：权限/占用错误直接中止，不能当成「文件没了」放行。
        for e in &edits {
            let now_text = match fs::read_to_string(&e.path) {
                Ok(text) => Some(text),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
                Err(err) => {
                    return Err(format!("读 {} 失败: {err}", e.path.display()));
                }
            };
            if normalize_text(now_text) != normalize_text(e.before_text.clone()) {
                return Err(format!(
                    "{} 在接入过程中被改动，请重试",
                    e.path.display()
                ));
            }
        }

        // 旧 .after 快照：任一步失败时恢复用。
        let mut old_afters: Vec<(PathBuf, Option<String>)> = Vec::new();
        for e in &edits {
            let after = self.after_path(t, &file_name(&e.path));
            old_afters.push((after.clone(), fs::read_to_string(&after).ok()));
        }

        // 1) 先落备份 + meta（原子写）：目标还没动，原件已经安全。
        let step1 = (|| -> Result<(), String> {
            fs::create_dir_all(self.active_dir(t)).map_err(|e| e.to_string())?;
            for e in &edits {
                let name = file_name(&e.path);
                let is_new_record = !entry.files.iter().any(|f| f.path == e.path);
                if is_new_record && entry.files.iter().any(|f| f.name == name) {
                    return Err(format!(
                        "{} 与已有接入记录的文件 {name} 同名，备份会互相覆盖，请先撤销旧接入",
                        e.path.display()
                    ));
                }
                hosts_core::write_atomic(&self.after_path(t, &name), &e.after_text)
                    .map_err(|e| e.to_string())?;
                match entry.files.iter().position(|f| f.path == e.path) {
                    Some(i) => {
                        for x in &e.touched {
                            match entry.files[i]
                                .touched
                                .iter_mut()
                                .find(|y| y.pointer == x.pointer)
                            {
                                Some(old) => {
                                    old.after = x.after.clone();
                                    old.after_present = x.after_present;
                                }
                                None => entry.files[i].touched.push(x.clone()),
                            }
                        }
                    }
                    None => {
                        match &e.before_text {
                            Some(text) => {
                                let normalized =
                                    normalize_text(Some(text.clone())).unwrap_or_default();
                                hosts_core::write_atomic(
                                    &self.before_path(t, &name),
                                    &normalized,
                                )
                                .map_err(|e| e.to_string())?;
                            }
                            None => {
                                let _ = fs::remove_file(self.before_path(t, &name));
                            }
                        }
                        entry.files.push(FileRecord {
                            path: e.path.clone(),
                            name,
                            before_exists: e.before_text.is_some(),
                            touched: e.touched.clone(),
                        });
                    }
                }
            }
            let text = serde_json::to_string_pretty(&entry).map_err(|e| e.to_string())?;
            hosts_core::write_atomic(&self.meta_path(t), &format!("{text}\n"))
                .map_err(|e| e.to_string())
        })();
        if let Err(err) = step1 {
            self.restore_entry_snapshot(t, was_active, &old_meta_text, &old_afters);
            return Err(err);
        }

        // 2) 再写目标文件（失败回滚目标 + 恢复备份快照）。
        let mut written: Vec<(PathBuf, Option<String>)> = Vec::new();
        for e in &edits {
            if let Some(parent) = e.path.parent() {
                if let Err(err) = fs::create_dir_all(parent) {
                    rollback(&written);
                    self.restore_entry_snapshot(t, was_active, &old_meta_text, &old_afters);
                    return Err(format!("创建 {} 的目录失败: {err}", e.path.display()));
                }
            }
            match hosts_core::write_atomic(&e.path, &e.after_text) {
                Ok(()) => written.push((e.path.clone(), e.before_text.clone())),
                Err(err) => {
                    rollback(&written);
                    self.restore_entry_snapshot(t, was_active, &old_meta_text, &old_afters);
                    return Err(format!("写入 {} 失败: {err}", e.path.display()));
                }
            }
        }

        Ok(CommitReport {
            written: edits.into_iter().map(|e| e.path).collect(),
            unchanged: false,
        })
    }

    /// 计算撤销计划；不改任何文件。
    pub fn plan_undo(&self, t: Target) -> Result<UndoPlan, String> {
        let entry = match self.meta_state(t) {
            MetaState::Entry(entry) => entry,
            MetaState::Missing => return Err("没有可撤销的接入记录".to_string()),
            MetaState::Corrupt(e) => {
                return Err(format!(
                    "{} 已损坏（{e}），已保留现有备份，请修复或删除后重试",
                    self.meta_path(t).display()
                ));
            }
        };
        let mut files = Vec::new();
        let mut conflicts = Vec::new();

        for f in &entry.files {
            // 读不到要分清「不存在」和「读失败」：后者中止计划，
            // 否则会把存在的文件当成已删除、备份里只留一个 .missing 标记。
            let current_text = match fs::read_to_string(&f.path) {
                Ok(text) => Some(normalize_text(Some(text)).unwrap_or_default()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
                Err(err) => {
                    return Err(format!("读 {} 失败: {err}", f.path.display()));
                }
            };
            let full_text = normalize_text(fs::read_to_string(self.before_path(t, &f.name)).ok());
            let after_doc = fs::read_to_string(self.after_path(t, &f.name))
                .ok()
                .and_then(|x| serde_json::from_str::<Value>(&x).ok());

            let Some(current_text) = current_text else {
                // 文件没了：原本存在才算冲突（可以从备份整份恢复）
                if f.before_exists {
                    for x in &f.touched {
                        conflicts.push(Conflict {
                            path: f.path.clone(),
                            pointer: x.pointer.clone(),
                            expected: x.after.clone(),
                            current: None,
                        });
                    }
                }
                files.push(UndoFile {
                    path: f.path.clone(),
                    name: f.name.clone(),
                    before_exists: f.before_exists,
                    current_text: None,
                    current_doc: None,
                    after_doc,
                    surgical_text: None,
                    full_text,
                    has_conflict: f.before_exists,
                });
                continue;
            };

            let mut doc: Value = match serde_json::from_str(&current_text) {
                Ok(v) => v,
                Err(e) => {
                    // 坏了不能外科手术，只能整份恢复
                    for x in &f.touched {
                        conflicts.push(Conflict {
                            path: f.path.clone(),
                            pointer: x.pointer.clone(),
                            expected: x.after.clone(),
                            current: None,
                        });
                    }
                    files.push(UndoFile {
                        path: f.path.clone(),
                        name: f.name.clone(),
                        before_exists: f.before_exists,
                        current_text: Some(current_text),
                        current_doc: None,
                        after_doc,
                        surgical_text: None,
                        full_text,
                        has_conflict: true,
                    });
                    log::warn!("{} 不是合法 JSON，撤销只能整份恢复: {e}", f.path.display());
                    continue;
                }
            };
            let current_doc = Some(doc.clone());

            let mut has_conflict = false;
            for x in f.touched.iter().rev() {
                let cur = get_pointer(&doc, &x.pointer).cloned();
                if cur == x.after {
                    // present 区分「键不存在（删）」与「显式 null（设回 null）」。
                    if x.before_present {
                        set_pointer(
                            &mut doc,
                            &x.pointer,
                            x.before.clone().unwrap_or(Value::Null),
                        );
                    } else {
                        remove_pointer(&mut doc, &x.pointer);
                    }
                } else {
                    has_conflict = true;
                    conflicts.push(Conflict {
                        path: f.path.clone(),
                        pointer: x.pointer.clone(),
                        expected: x.after.clone(),
                        current: cur,
                    });
                }
            }

            files.push(UndoFile {
                path: f.path.clone(),
                name: f.name.clone(),
                before_exists: f.before_exists,
                current_text: Some(current_text),
                current_doc,
                after_doc,
                surgical_text: Some(pretty(&doc)),
                full_text,
                has_conflict,
            });
        }

        Ok(UndoPlan {
            target: t,
            at_ms: entry.at_ms,
            updated_ms: entry.updated_ms,
            files,
            conflicts,
        })
    }

    /// 执行撤销计划。计划上有时间戳——确认框停留期间记录可能已被自动同步更新、
    /// 文件可能被手改，所以执行前必须复验：记录版本没变、每个文件与计划时一致，
    /// 任一不符就整单作废、要求重新规划，绝不用陈旧快照覆盖新改动。
    pub fn apply_undo(&self, plan: &UndoPlan, mode: ConflictMode) -> Result<UndoReport, String> {
        if mode == ConflictMode::Cancel {
            return Ok(UndoReport::default());
        }

        // 复验 1：接入记录还是不是计划那一份。
        match self.meta_state(plan.target) {
            MetaState::Entry(entry) => {
                if entry.at_ms != plan.at_ms || entry.updated_ms != plan.updated_ms {
                    return Err(
                        "接入记录在计划之后已变更（可能重新应用过），撤销计划已过期，请重新撤销"
                            .to_string(),
                    );
                }
            }
            MetaState::Missing => {
                return Err("接入记录已不存在，无法撤销".to_string());
            }
            MetaState::Corrupt(e) => {
                return Err(format!(
                    "{} 已损坏（{e}），已保留现有备份，请修复或删除后重试",
                    self.meta_path(plan.target).display()
                ));
            }
        }

        // 复验 2：逐个文件与计划时的内容一致（不存在也要一致）。
        let mut live_texts: Vec<Option<String>> = Vec::with_capacity(plan.files.len());
        for f in &plan.files {
            let now = match fs::read_to_string(&f.path) {
                Ok(text) => Some(normalize_text(Some(text)).unwrap_or_default()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
                Err(err) => {
                    return Err(format!("读 {} 失败: {err}", f.path.display()));
                }
            };
            if now != f.current_text {
                return Err(format!(
                    "{} 在撤销计划生成后已变动，为避免覆盖新改动已停止撤销，请重新撤销",
                    f.path.display()
                ));
            }
            live_texts.push(now);
        }

        // 现场备份（用刚复验过的实时内容，不是计划快照）。
        let stamp = crate::log::now_ms();
        let pre = self.target_dir(plan.target).join(format!("pre-undo-{stamp}"));
        fs::create_dir_all(&pre).map_err(|e| e.to_string())?;
        for (f, live) in plan.files.iter().zip(live_texts.iter()) {
            match live {
                Some(text) => {
                    fs::write(pre.join(&f.name), text).map_err(|e| e.to_string())?;
                }
                None => {
                    fs::write(pre.join(format!("{}.missing", f.name)), b"")
                        .map_err(|e| e.to_string())?;
                }
            }
        }

        let mut report = UndoReport::default();
        let mut failures = 0usize;
        for f in &plan.files {
            let chosen = match mode {
                ConflictMode::Restore if f.has_conflict => {
                    f.full_text.clone().or_else(|| f.surgical_text.clone())
                }
                _ => f.surgical_text.clone(),
            };
            let Some(text) = chosen else {
                // 我们创建的文件已不在：终态已达成（本来就该不存在），不算跳过。
                if !f.before_exists && f.current_text.is_none() {
                    report.restored.push(f.path.clone());
                } else {
                    report.skipped += 1;
                }
                continue;
            };

            // 接入前不存在、且文件仍是我们写的原样 → 直接删掉
            let untouched = match (&f.current_doc, &f.after_doc) {
                (Some(cur), Some(after)) => cur == after,
                _ => false,
            };
            if !f.before_exists && untouched && !f.has_conflict {
                match fs::remove_file(&f.path) {
                    Ok(()) => report.restored.push(f.path.clone()),
                    Err(e) => {
                        failures += 1;
                        report.skipped += 1;
                        log::warn!("删除 {} 失败: {e}", f.path.display());
                    }
                }
                continue;
            }

            if f.current_text.as_deref() != Some(text.as_str()) {
                if let Some(parent) = f.path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                match hosts_core::write_atomic(&f.path, &text) {
                    Ok(()) => report.restored.push(f.path.clone()),
                    Err(e) => {
                        failures += 1;
                        report.skipped += 1;
                        log::warn!("写回 {} 失败: {e}", f.path.display());
                    }
                }
            } else {
                report.restored.push(f.path.clone());
            }
        }

        // 只有全部文件都到了目标状态才删 journal：跳过/失败的文件还要能再次撤销，
        // 否则唯一的原始备份会被销毁、残留的网关条目就成了永久居民。
        // Skip 时还有冲突字段留在原地也算未完成（文件级 surgical 写成功了，
        // 但冲突指针没撤，journal 删了就再也没法整份恢复）。
        let residual_conflict = mode == ConflictMode::Skip
            && plan.files.iter().any(|f| f.has_conflict);
        if failures == 0 && report.skipped == 0 && !residual_conflict {
            fs::remove_dir_all(self.active_dir(plan.target)).map_err(|e| e.to_string())?;
            self.prune_pre_undo(plan.target);
        } else {
            report.retained = true;
            log::warn!(
                "撤销未完全完成（跳过 {}、失败 {}），接入记录保留，可再次撤销",
                report.skipped,
                failures
            );
        }
        Ok(report)
    }

    fn prune_pre_undo(&self, t: Target) {
        let dir = self.target_dir(t);
        let Ok(rd) = fs::read_dir(&dir) else {
            return;
        };
        let mut dirs: Vec<PathBuf> = rd
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .map(|n| n.to_string_lossy().starts_with("pre-undo-"))
                    .unwrap_or(false)
            })
            .collect();
        if dirs.len() <= KEEP_PRE_UNDO {
            return;
        }
        dirs.sort();
        let drop_n = dirs.len() - KEEP_PRE_UNDO;
        for p in dirs.into_iter().take(drop_n) {
            let _ = fs::remove_dir_all(p);
        }
    }
}

/// `/providers`、`/provider` 容器本身与 `/providers/<id>` 整块：
/// 计划时已合并保留用户附加键，不走「手动修改」守卫。
fn is_container_or_provider_pointer(pointer: &str) -> bool {
    let segs: Vec<&str> = pointer.split('/').skip(1).collect();
    matches!(segs.first(), Some(&"providers") | Some(&"provider")) && segs.len() <= 2
}

fn rollback(written: &[(PathBuf, Option<String>)]) {
    for (path, before) in written.iter().rev() {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        match before {
            Some(text) => {
                if let Err(e) = hosts_core::write_atomic(path, text) {
                    log::warn!("回滚 {} 失败: {e}", path.display());
                }
            }
            None => {
                let _ = fs::remove_file(path);
            }
        }
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into())
}

/// 两空格缩进 + 末尾换行（与 pi / opencode 自己的写法一致）。
pub fn pretty(v: &Value) -> String {
    format!("{}\n", serde_json::to_string_pretty(v).unwrap_or_default())
}

// ------------------------------------------------------------ JSON 指针

fn tokens(pointer: &str) -> Vec<String> {
    pointer
        .split('/')
        .skip(1)
        .map(|s| s.replace("~1", "/").replace("~0", "~"))
        .collect()
}

/// 转义一个指针片段（`~` → `~0`，`/` → `~1`）。
pub fn escape_token(s: &str) -> String {
    s.replace('~', "~0").replace('/', "~1")
}

pub fn get_pointer<'a>(doc: &'a Value, pointer: &str) -> Option<&'a Value> {
    let mut cur = doc;
    for t in tokens(pointer) {
        cur = match cur {
            Value::Array(a) => a.get(t.parse::<usize>().ok()?)?,
            _ => cur.get(&t)?,
        };
    }
    Some(cur)
}

pub fn set_pointer(doc: &mut Value, pointer: &str, value: Value) {
    set_in(doc, &tokens(pointer), value);
}

fn set_in(cur: &mut Value, path: &[String], value: Value) {
    if path.is_empty() {
        *cur = value;
        return;
    }
    if !cur.is_object() {
        *cur = Value::Object(Default::default());
    }
    let obj = cur.as_object_mut().expect("object");
    let child = obj.entry(path[0].clone()).or_insert(Value::Null);
    set_in(child, &path[1..], value);
}

pub fn remove_pointer(doc: &mut Value, pointer: &str) {
    remove_in(doc, &tokens(pointer));
}

fn remove_in(cur: &mut Value, path: &[String]) {
    if path.is_empty() {
        return;
    }
    let Some(obj) = cur.as_object_mut() else {
        return;
    };
    if path.len() == 1 {
        obj.remove(&path[0]);
    } else if let Some(child) = obj.get_mut(&path[0]) {
        remove_in(child, &path[1..]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "opencode-fastip-providers-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn edit(path: &Path, before: Value, after: Value, ptr: &str) -> FileEdit {
        FileEdit {
            path: path.to_path_buf(),
            before_text: Some(pretty(&before)),
            after_text: pretty(&after),
            touched: vec![Touched::new(
                ptr,
                get_pointer(&before, ptr).cloned(),
                get_pointer(&after, ptr).cloned(),
            )],
        }
    }

    #[test]
    fn pointer_helpers_roundtrip() {
        let mut v = json!({"a": {"b": 1}, "arr": [1, 2]});
        assert_eq!(get_pointer(&v, "/a/b"), Some(&json!(1)));
        set_pointer(&mut v, "/a/c", json!("x"));
        assert_eq!(v["a"]["c"], json!("x"));
        remove_pointer(&mut v, "/a/b");
        assert!(v["a"].get("b").is_none());
        assert_eq!(get_pointer(&v, "/arr/0"), Some(&json!(1)));
        assert_eq!(escape_token("a/b~c"), "a~1b~0c");
    }

    #[test]
    fn apply_then_undo_restores_original() {
        let d = tmp("roundtrip");
        let f = d.join("cfg.json");
        let before = json!({"keep": true, "a": 1});
        let after = json!({"keep": true, "a": 2, "new": "x"});
        fs::write(&f, pretty(&before)).unwrap();

        let j = Journal::new(d.join("backups"));
        let e = FileEdit {
            path: f.clone(),
            before_text: Some(pretty(&before)),
            after_text: pretty(&after),
            touched: vec![
                Touched::new("/a", Some(json!(1)), Some(json!(2))),
                Touched::new("/new", None, Some(json!("x"))),
            ],
        };
        j.commit(Target::Pi, "laputa", 1, vec![e]).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&fs::read_to_string(&f).unwrap()).unwrap(),
            after
        );

        let plan = j.plan_undo(Target::Pi).unwrap();
        assert!(plan.conflicts.is_empty());
        j.apply_undo(&plan, ConflictMode::Skip).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&fs::read_to_string(&f).unwrap()).unwrap(),
            before
        );
        assert!(!j.has_active(Target::Pi));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn reapplying_keeps_the_first_before() {
        let d = tmp("reapply");
        let f = d.join("cfg.json");
        let v1 = json!({"a": 1});
        let v2 = json!({"a": 2});
        let v3 = json!({"a": 3});
        fs::write(&f, pretty(&v1)).unwrap();
        let j = Journal::new(d.join("backups"));

        j.commit(
            Target::Pi,
            "laputa",
            1,
            vec![edit(&f, v1.clone(), v2.clone(), "/a")],
        )
        .unwrap();
        let at = j.active(Target::Pi).unwrap().at_ms;
        j.commit(
            Target::Pi,
            "laputa",
            2,
            vec![edit(&f, v2, v3.clone(), "/a")],
        )
        .unwrap();
        let entry = j.active(Target::Pi).unwrap();
        assert_eq!(entry.at_ms, at, "重复应用不新建记录");
        assert_eq!(entry.models, 2);
        assert_eq!(entry.files[0].touched[0].before, Some(json!(1)));

        let plan = j.plan_undo(Target::Pi).unwrap();
        j.apply_undo(&plan, ConflictMode::Skip).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&fs::read_to_string(&f).unwrap()).unwrap(),
            v1,
            "撤销回到第一次接入前"
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn external_edit_is_a_conflict() {
        let d = tmp("conflict");
        let f = d.join("cfg.json");
        let v1 = json!({"a": 1, "b": 1});
        let v2 = json!({"a": 2, "b": 2});
        fs::write(&f, pretty(&v1)).unwrap();
        let j = Journal::new(d.join("backups"));
        j.commit(
            Target::Pi,
            "laputa",
            1,
            vec![FileEdit {
                path: f.clone(),
                before_text: Some(pretty(&v1)),
                after_text: pretty(&v2),
                touched: vec![
                    Touched::new("/a", Some(json!(1)), Some(json!(2))),
                    Touched::new("/b", Some(json!(1)), Some(json!(2))),
                ],
            }],
        )
        .unwrap();

        // 用户手工改了 b
        let mut edited: Value = serde_json::from_str(&fs::read_to_string(&f).unwrap()).unwrap();
        edited["b"] = json!(99);
        fs::write(&f, pretty(&edited)).unwrap();

        let plan = j.plan_undo(Target::Pi).unwrap();
        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(plan.conflicts[0].pointer, "/b");

        // 跳过冲突：a 还原，b 保留用户的 99
        j.apply_undo(&plan, ConflictMode::Skip).unwrap();
        let got: Value = serde_json::from_str(&fs::read_to_string(&f).unwrap()).unwrap();
        assert_eq!(got["a"], json!(1));
        assert_eq!(got["b"], json!(99));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn restore_mode_wins_over_external_edit() {
        let d = tmp("restore");
        let f = d.join("cfg.json");
        let v1 = json!({"a": 1});
        let v2 = json!({"a": 2});
        fs::write(&f, pretty(&v1)).unwrap();
        let j = Journal::new(d.join("backups"));
        j.commit(
            Target::Pi,
            "laputa",
            1,
            vec![FileEdit {
                path: f.clone(),
                before_text: Some(pretty(&v1)),
                after_text: pretty(&v2),
                touched: vec![Touched::new("/a", Some(json!(1)), Some(json!(2)))],
            }],
        )
        .unwrap();
        fs::write(&f, pretty(&json!({"a": 99, "other": true}))).unwrap();

        let plan = j.plan_undo(Target::Pi).unwrap();
        assert!(plan.has_conflicts());
        j.apply_undo(&plan, ConflictMode::Restore).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&fs::read_to_string(&f).unwrap()).unwrap(),
            v1
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn file_created_by_us_is_removed_on_undo() {
        let d = tmp("created");
        let f = d.join("new.json");
        let after = json!({"providers": {"laputa": {"models": []}}});
        let j = Journal::new(d.join("backups"));
        j.commit(
            Target::Opencode,
            "laputa",
            1,
            vec![FileEdit {
                path: f.clone(),
                before_text: None,
                after_text: pretty(&after),
                touched: vec![Touched::new(
                    "/providers/laputa",
                    None,
                    Some(json!({"models": []})),
                )],
            }],
        )
        .unwrap();
        assert!(f.exists());

        let plan = j.plan_undo(Target::Opencode).unwrap();
        assert!(plan.conflicts.is_empty());
        j.apply_undo(&plan, ConflictMode::Skip).unwrap();
        assert!(!f.exists(), "我们创建的文件在撤销后应删除");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn empty_commit_leaves_the_entry_alone() {
        let d = tmp("noop");
        let f = d.join("cfg.json");
        let v1 = json!({"a": 1});
        let v2 = json!({"a": 2});
        fs::write(&f, pretty(&v1)).unwrap();
        let j = Journal::new(d.join("backups"));
        j.commit(Target::Pi, "laputa", 1, vec![edit(&f, v1, v2, "/a")])
            .unwrap();

        let before = j.active(Target::Pi).unwrap();
        let r = j.commit(Target::Pi, "laputa", 1, vec![]).unwrap();
        assert!(r.unchanged);
        assert_eq!(j.active(Target::Pi).unwrap(), before, "空提交不应动记录");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn cancel_changes_nothing() {
        let d = tmp("cancel");
        let f = d.join("cfg.json");
        let v1 = json!({"a": 1});
        let v2 = json!({"a": 2});
        fs::write(&f, pretty(&v1)).unwrap();
        let j = Journal::new(d.join("backups"));
        j.commit(Target::Pi, "laputa", 1, vec![edit(&f, v1, v2.clone(), "/a")])
            .unwrap();

        let plan = j.plan_undo(Target::Pi).unwrap();
        j.apply_undo(&plan, ConflictMode::Cancel).unwrap();
        let got: Value = serde_json::from_str(&fs::read_to_string(&f).unwrap()).unwrap();
        assert_eq!(got, v2);
        assert!(j.has_active(Target::Pi));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn skip_undo_keeps_the_journal_for_a_second_try() {
        let d = tmp("skip-keeps");
        let f = d.join("cfg.json");
        let v1 = json!({"a": 1, "b": 1});
        let v2 = json!({"a": 2, "b": 2});
        fs::write(&f, pretty(&v1)).unwrap();
        let j = Journal::new(d.join("backups"));
        j.commit(
            Target::Pi,
            "laputa",
            1,
            vec![FileEdit {
                path: f.clone(),
                before_text: Some(pretty(&v1)),
                after_text: pretty(&v2),
                touched: vec![
                    Touched::new("/a", Some(json!(1)), Some(json!(2))),
                    Touched::new("/b", Some(json!(1)), Some(json!(2))),
                ],
            }],
        )
        .unwrap();
        let mut edited: Value = serde_json::from_str(&fs::read_to_string(&f).unwrap()).unwrap();
        edited["b"] = json!(99);
        fs::write(&f, pretty(&edited)).unwrap();

        let plan = j.plan_undo(Target::Pi).unwrap();
        let _report = j.apply_undo(&plan, ConflictMode::Skip).unwrap();
        // b 还留在用户改过的值上：只要还有冲突没撤干净就不能删记录，
        // 原始备份还在，还能再撤销一次。
        assert!(j.has_active(Target::Pi), "Skip 后必须保留 journal");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn stale_plan_is_rejected_after_file_changes() {
        let d = tmp("stale-plan");
        let f = d.join("cfg.json");
        let v1 = json!({"a": 1});
        let v2 = json!({"a": 2});
        fs::write(&f, pretty(&v1)).unwrap();
        let j = Journal::new(d.join("backups"));
        j.commit(Target::Pi, "laputa", 1, vec![edit(&f, v1, v2, "/a")])
            .unwrap();
        let plan = j.plan_undo(Target::Pi).unwrap();
        // 计划之后文件被改：执行必须拒绝，不能拿快照盲目覆盖。
        fs::write(&f, pretty(&json!({"a": 3, "user": true}))).unwrap();
        let err = j.apply_undo(&plan, ConflictMode::Skip).unwrap_err();
        assert!(err.contains("已变动"), "{err}");
        let got: Value = serde_json::from_str(&fs::read_to_string(&f).unwrap()).unwrap();
        assert_eq!(got["a"], json!(3), "用户的新改动不能被覆盖");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn explicit_null_before_is_restored_as_null_not_removed() {
        let d = tmp("null-before");
        let f = d.join("cfg.json");
        let v1 = json!({"a": null});
        let v2 = json!({"a": 2});
        fs::write(&f, pretty(&v1)).unwrap();
        let j = Journal::new(d.join("backups"));
        j.commit(Target::Pi, "laputa", 1, vec![edit(&f, v1.clone(), v2, "/a")])
            .unwrap();
        let plan = j.plan_undo(Target::Pi).unwrap();
        j.apply_undo(&plan, ConflictMode::Skip).unwrap();
        let got: Value = serde_json::from_str(&fs::read_to_string(&f).unwrap()).unwrap();
        assert!(got.get("a").is_some_and(Value::is_null), "应恢复成显式 null: {got}");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn corrupt_meta_blocks_commit_and_keeps_backup() {
        let d = tmp("corrupt-meta");
        let f = d.join("cfg.json");
        let v1 = json!({"a": 1});
        let v2 = json!({"a": 2});
        fs::write(&f, pretty(&v1)).unwrap();
        let j = Journal::new(d.join("backups"));
        j.commit(Target::Pi, "laputa", 1, vec![edit(&f, v1.clone(), v2, "/a")])
            .unwrap();
        let meta = j.meta_path(Target::Pi);
        let backup_before = fs::read_to_string(j.before_path(Target::Pi, "cfg.json")).unwrap();
        fs::write(&meta, "{ truncated").unwrap();

        assert!(!j.has_active(Target::Pi));
        let err = j
            .commit(Target::Pi, "laputa", 1, vec![edit(&f, v1, json!({"a": 3}), "/a")])
            .unwrap_err();
        assert!(err.contains("已损坏"), "{err}");
        // 原始 before 没被新 commit 覆盖。
        assert_eq!(
            fs::read_to_string(j.before_path(Target::Pi, "cfg.json")).unwrap(),
            backup_before
        );
        let _ = fs::remove_dir_all(&d);
    }
}
