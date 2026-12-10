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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Touched {
    pub pointer: String,
    #[serde(default)]
    pub before: Option<Value>,
    #[serde(default)]
    pub after: Option<Value>,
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

    /// 当前接入记录。
    pub fn active(&self, t: Target) -> Option<Entry> {
        let text = fs::read_to_string(self.meta_path(t)).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn has_active(&self, t: Target) -> bool {
        self.meta_path(t).exists()
    }

    /// 写入一组文件编辑，并合并进当前接入记录。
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
        let existing = self.active(t);
        let was_active = existing.is_some();
        let mut entry = existing.unwrap_or(Entry {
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

        // 乐观锁：计划时的原文必须仍是现在的原文
        for e in &edits {
            let now_text = fs::read_to_string(&e.path).ok();
            if now_text != e.before_text {
                return Err(format!(
                    "{} 在接入过程中被改动，请重试",
                    e.path.display()
                ));
            }
        }

        // 1) 写目标文件（失败则回滚）
        let mut written: Vec<(PathBuf, Option<String>)> = Vec::new();
        for e in &edits {
            match hosts_core::write_atomic(&e.path, &e.after_text) {
                Ok(()) => written.push((e.path.clone(), e.before_text.clone())),
                Err(err) => {
                    rollback(&written);
                    return Err(format!("写入 {} 失败: {err}", e.path.display()));
                }
            }
        }

        // 2) 备份 + meta（失败也回滚目标文件）
        let mut old_afters: Vec<(PathBuf, Option<String>)> = Vec::new();
        let result = (|| -> Result<(), String> {
            fs::create_dir_all(self.active_dir(t)).map_err(|e| e.to_string())?;
            for e in &edits {
                let name = file_name(&e.path);
                let after = self.after_path(t, &name);
                old_afters.push((after.clone(), fs::read_to_string(&after).ok()));

                match entry.files.iter().position(|f| f.path == e.path) {
                    Some(i) => {
                        fs::write(&after, &e.after_text).map_err(|e| e.to_string())?;
                        for x in &e.touched {
                            match entry.files[i]
                                .touched
                                .iter_mut()
                                .find(|y| y.pointer == x.pointer)
                            {
                                Some(old) => old.after = x.after.clone(),
                                None => entry.files[i].touched.push(x.clone()),
                            }
                        }
                    }
                    None => {
                        if let Some(text) = &e.before_text {
                            fs::write(self.before_path(t, &name), text)
                                .map_err(|e| e.to_string())?;
                        }
                        fs::write(&after, &e.after_text).map_err(|e| e.to_string())?;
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

        if let Err(err) = result {
            rollback(&written);
            for (path, old) in old_afters {
                match old {
                    Some(text) => {
                        let _ = fs::write(path, text);
                    }
                    None => {
                        let _ = fs::remove_file(path);
                    }
                }
            }
            if !was_active {
                let _ = fs::remove_dir_all(self.active_dir(t));
            }
            return Err(err);
        }

        Ok(CommitReport {
            written: edits.into_iter().map(|e| e.path).collect(),
            unchanged: false,
        })
    }

    /// 计算撤销计划；不改任何文件。
    pub fn plan_undo(&self, t: Target) -> Result<UndoPlan, String> {
        let entry = self
            .active(t)
            .ok_or_else(|| "没有可撤销的接入记录".to_string())?;
        let mut files = Vec::new();
        let mut conflicts = Vec::new();

        for f in &entry.files {
            let current_text = fs::read_to_string(&f.path).ok();
            let full_text = fs::read_to_string(self.before_path(t, &f.name)).ok();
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
                    match &x.before {
                        Some(v) => set_pointer(&mut doc, &x.pointer, v.clone()),
                        None => remove_pointer(&mut doc, &x.pointer),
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
            files,
            conflicts,
        })
    }

    /// 执行撤销计划。
    pub fn apply_undo(&self, plan: &UndoPlan, mode: ConflictMode) -> Result<UndoReport, String> {
        if mode == ConflictMode::Cancel {
            return Ok(UndoReport::default());
        }

        // 现场备份
        let stamp = crate::log::now_ms();
        let pre = self.target_dir(plan.target).join(format!("pre-undo-{stamp}"));
        fs::create_dir_all(&pre).map_err(|e| e.to_string())?;
        for f in &plan.files {
            match &f.current_text {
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
        for f in &plan.files {
            let chosen = match mode {
                ConflictMode::Restore if f.has_conflict => {
                    f.full_text.clone().or_else(|| f.surgical_text.clone())
                }
                _ => f.surgical_text.clone(),
            };
            let Some(text) = chosen else {
                report.skipped += 1;
                continue;
            };

            // 接入前不存在、且文件仍是我们写的原样 → 直接删掉
            let untouched = match (&f.current_doc, &f.after_doc) {
                (Some(cur), Some(after)) => cur == after,
                _ => false,
            };
            if !f.before_exists && untouched && !f.has_conflict {
                let _ = fs::remove_file(&f.path);
                report.restored.push(f.path.clone());
                continue;
            }

            if f.current_text.as_deref() != Some(text.as_str()) {
                hosts_core::write_atomic(&f.path, &text)
                    .map_err(|e| format!("写回 {} 失败: {e}", f.path.display()))?;
            }
            report.restored.push(f.path.clone());
        }

        fs::remove_dir_all(self.active_dir(plan.target)).map_err(|e| e.to_string())?;
        self.prune_pre_undo(plan.target);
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

fn rollback(written: &[(PathBuf, Option<String>)]) {
    for (path, before) in written.iter().rev() {
        match before {
            Some(text) => {
                let _ = hosts_core::write_atomic(path, text);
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
            touched: vec![Touched {
                pointer: ptr.into(),
                before: get_pointer(&before, ptr).cloned(),
                after: get_pointer(&after, ptr).cloned(),
            }],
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
                Touched {
                    pointer: "/a".into(),
                    before: Some(json!(1)),
                    after: Some(json!(2)),
                },
                Touched {
                    pointer: "/new".into(),
                    before: None,
                    after: Some(json!("x")),
                },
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
                    Touched { pointer: "/a".into(), before: Some(json!(1)), after: Some(json!(2)) },
                    Touched { pointer: "/b".into(), before: Some(json!(1)), after: Some(json!(2)) },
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
                touched: vec![Touched { pointer: "/a".into(), before: Some(json!(1)), after: Some(json!(2)) }],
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
                touched: vec![Touched {
                    pointer: "/providers/laputa".into(),
                    before: None,
                    after: Some(json!({"models": []})),
                }],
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
}
