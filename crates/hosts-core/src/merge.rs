//! 把新块合并进已有的 hosts 文本。
//!
//! 规则（这也是安全边界）：
//! 1. 只动**自有块**，以及**我们自己认领的域名**的其他行。
//! 2. 其他一切行原样保留，顺序不变。
//! 3. 结果幂等：对同一输入合并两次，第二次 `action == Unchanged`。

use crate::block::{BEGIN_MARKER, END_MARKER, HostsEntry, render_block};

/// 这次合并对块做了什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockAction {
    /// 原本没有块，追加了。
    Inserted,
    /// 有块，内容变了，替换了。
    Replaced,
    /// 有块，内容完全一致，没动。
    Unchanged,
}

/// 合并结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeOutcome {
    /// 合并后的完整文本（`\n` 行尾，末尾带一个换行）。
    pub content: String,
    /// 块的动作。
    pub action: BlockAction,
    /// 被删掉的、属于我们认领域名的块外行数（例如别处的旧 pin）。
    pub removed_foreign: usize,
}

/// 把我们认领的域名写成自有块。
pub fn merge(existing: &str, entries: &[HostsEntry]) -> MergeOutcome {
    let claimed: Vec<&str> = entries.iter().map(|e| e.domain.as_str()).collect();
    let block = render_block(entries);

    // 拆行，去掉行尾 \r（hosts 常是 CRLF 或混用）
    let lines: Vec<String> = existing
        .lines()
        .map(|l| l.trim_end_matches('\r').to_string())
        .collect();

    // 找出所有自有块的范围（可能有历史残留的重复块）
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if lines[i].trim().starts_with(BEGIN_MARKER) {
            let start = i;
            let mut end = None;
            for (j, line) in lines.iter().enumerate().skip(i + 1) {
                if line.trim().starts_with(END_MARKER) {
                    end = Some(j);
                    break;
                }
            }
            match end {
                // 有头有尾：整块吃下
                Some(end) => {
                    ranges.push((start, end));
                    i = end + 1;
                }
                // 有头没尾：不认这行为块，原样保留（避免吞掉后面的文件）
                None => i += 1,
            }
        } else {
            i += 1;
        }
    }

    let in_block = |idx: usize| ranges.iter().any(|(s, e)| idx >= *s && idx <= *e);

    // 块外、但任意别名命中我们认领域名的生效行：删掉（避免与我们冲突）。
    // 一行可以写多个主机名（`1.2.3.4 a.example opencode.ai`），只看第一个会漏删。
    let mut removed_foreign = 0;
    let mut kept: Vec<String> = Vec::with_capacity(lines.len());
    for (idx, line) in lines.iter().enumerate() {
        if in_block(idx) {
            continue;
        }
        if !line.trim_start().starts_with('#')
            && active_domains(line)
                .iter()
                .any(|d| claimed.iter().any(|c| c.eq_ignore_ascii_case(d)))
        {
            removed_foreign += 1;
            continue;
        }
        kept.push(line.clone());
    }

    let had_block = !ranges.is_empty();
    // 归一化后的原文（行以 \n 连接、末尾带换行）：与最终内容完全一致才算 Unchanged。
    // 这样重复块被合并、块被挪位等「条目没变但文件要变」的情况会正确报 Replaced，
    // `apply()` 才不会因为误报 Unchanged 而把清理跳过。
    let normalized: String = {
        let mut n = String::with_capacity(existing.len());
        for l in &lines {
            n.push_str(l);
            n.push('\n');
        }
        n
    };

    // 去掉尾部空行，挂上块
    while kept.last().is_some_and(|l| l.trim().is_empty()) {
        kept.pop();
    }

    let mut content = String::with_capacity(existing.len() + block.len() + 64);
    for line in &kept {
        content.push_str(line);
        content.push('\n');
    }
    if !kept.is_empty() {
        content.push('\n');
    }
    content.push_str(&block);
    content.push('\n');

    let action = if !had_block {
        BlockAction::Inserted
    } else if content == normalized {
        BlockAction::Unchanged
    } else {
        BlockAction::Replaced
    };

    MergeOutcome {
        content,
        action,
        removed_foreign,
    }
}

/// 一行生效记录里的全部主机名（`#` 之后是注释，不算）。
/// IP 可以是 IPv4（数字+点）也可以是 IPv6（含冒号），如 `::1 opencode.ai`。
fn active_domains(line: &str) -> Vec<&str> {
    let mut it = line.split_whitespace();
    let Some(ip) = it.next() else { return Vec::new() };
    let is_ip = ip.contains(':')
        || (ip.contains('.') && ip.chars().all(|c| c.is_ascii_digit() || c == '.'));
    if !is_ip {
        return Vec::new();
    }
    let mut out = Vec::new();
    for tok in it {
        if tok.starts_with('#') {
            break;
        }
        out.push(tok);
    }
    out
}
