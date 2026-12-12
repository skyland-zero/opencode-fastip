//! 文件层面的落盘：原子写、备份、编码处理。
//!
//! hosts 的历史包袱：可能是 UTF-8（含 BOM）、可能是 ANSI。
//! 读的时候尽力而为，写的时候统一 UTF-8 **无 BOM**（Windows 的 hosts 解析器两者都吃，
//! 但带 BOM 会让第一行注释被当成内容，容易出幺蛾子）。

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::block::HostsEntry;
use crate::merge::{BlockAction, merge};

/// 读文本，容忍 BOM 与非法 UTF-8。
pub fn read_best_effort(path: &Path) -> std::io::Result<String> {
    let bytes = fs::read(path)?;
    let text = match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    };
    Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_string())
}

/// 原子写：写同目录临时文件 → flush → rename 覆盖。
pub fn write_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    write_atomic_bytes(path, content.as_bytes())
}

/// [`write_atomic`] 的字节版：给非 UTF-8 文件做字节保真往返用。
pub fn write_atomic_bytes(path: &Path, content: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = dir.join(format!(
        ".{}.tmp{}",
        path.file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "hosts".into()),
        std::process::id()
    ));

    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(content)?;
        f.sync_all()?;
    }

    // Windows 上 rename 到已存在文件是"替换"，行为符合预期
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// 一次完整的应用：备份 → 合并 → 原子写。
///
/// 返回合并动作与块外被清理的同域旧记录数。
pub fn apply(
    hosts_path: &Path,
    entries: &[HostsEntry],
    backup_dir: Option<&Path>,
    keep_backups: usize,
) -> std::io::Result<(BlockAction, usize)> {
    // hosts 可能是 GBK 等非 UTF-8 编码（中文 Windows 常见）：若走 lossy 解码，
    // 其它行的非 ASCII 字节会被替换字符永久腐蚀。所以非 UTF-8 时先把每个字节
    // 一对一映射成 U+0000..=U+00FF 的字符参与合并，写回时再映射成字节。
    // 域名/IP 与标记全是 ASCII，合并的结构（行、空白、标记匹配）不受影响；
    // 个别字节恰好是 U+0085/U+00A0 时 trim 判定可能有偏差，落在注释里无妨。
    let raw: Vec<u8> = if hosts_path.exists() {
        fs::read(hosts_path)?
    } else {
        Vec::new()
    };
    let (existing, byte_mapped) = match String::from_utf8(raw.clone()) {
        Ok(text) => (text.strip_prefix('\u{feff}').unwrap_or(&text).to_string(), false),
        Err(_) => (raw.iter().map(|&b| b as char).collect::<String>(), true),
    };

    // 备份（仅在内容确实要变时才写，避免每轮刷一堆备份）
    let outcome = merge(&existing, entries);
    if outcome.action == BlockAction::Unchanged && outcome.removed_foreign == 0 {
        return Ok((BlockAction::Unchanged, 0));
    }

    let dir = backup_dir
        .map(|d| d.to_path_buf())
        .unwrap_or_else(|| {
            hosts_path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .to_path_buf()
        });
    let _ = fs::create_dir_all(&dir);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let backup = dir.join(format!("hosts.bak.{stamp}"));
    let _ = fs::write(&backup, &raw);
    prune_backups(&dir, keep_backups);

    if byte_mapped {
        // 映射回来：合并结果里的字符应全在 U+0000..=U+00FF；任何超界字符都按
        // UTF-8 字节展开兜底（理论上只有我们写入的 ASCII 标记，不会发生）。
        let mut bytes: Vec<u8> = Vec::with_capacity(outcome.content.len());
        for c in outcome.content.chars() {
            if let Ok(b) = u8::try_from(u32::from(c)) {
                bytes.push(b);
            } else {
                let mut buf = [0u8; 4];
                bytes.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
        }
        write_atomic_bytes(hosts_path, &bytes)?;
    } else {
        write_atomic(hosts_path, &outcome.content)?;
    }
    Ok((outcome.action, outcome.removed_foreign))
}

/// 只保留最近 `keep` 份 `hosts.bak.*`。
fn prune_backups(dir: &Path, keep: usize) {
    if keep == 0 {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut backups: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().starts_with("hosts.bak."))
                .unwrap_or(false)
        })
        .collect();
    if backups.len() <= keep {
        return;
    }
    backups.sort();
    let drop = backups.len() - keep;
    for p in backups.into_iter().take(drop) {
        let _ = fs::remove_file(p);
    }
}
