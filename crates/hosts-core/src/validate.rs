//! 输入校验：任何写进 hosts 的内容都必须先过这一关。

use std::fmt;
use std::net::Ipv4Addr;

use crate::block::HostsEntry;

/// 校验失败的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// 条目列表为空。
    Empty,
    /// IP 不是合法的 IPv4 字面量。
    BadIp(String),
    /// 域名不合法。
    BadDomain(String),
    /// 域名不在 pending 声明的白名单里。
    DomainNotAllowed(String),
    /// 条目数超上限（防止被当成大文件写爆 hosts）。
    TooMany(usize),
    /// 同一个域名出现了多次。
    DuplicateDomain(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "条目为空"),
            Self::BadIp(ip) => write!(f, "非法 IP: {ip}"),
            Self::BadDomain(d) => write!(f, "非法域名: {d}"),
            Self::DomainNotAllowed(d) => write!(f, "域名不在白名单: {d}"),
            Self::TooMany(n) => write!(f, "条目过多: {n}"),
            Self::DuplicateDomain(d) => write!(f, "域名重复: {d}"),
        }
    }
}

impl std::error::Error for Error {}

/// 条目数量上限。
pub const MAX_ENTRIES: usize = 64;

/// 校验条目本身是否合法（不看白名单）。
pub fn validate_entries(entries: &[HostsEntry]) -> Result<(), Error> {
    if entries.is_empty() {
        return Err(Error::Empty);
    }
    if entries.len() > MAX_ENTRIES {
        return Err(Error::TooMany(entries.len()));
    }
    let mut seen: Vec<String> = Vec::with_capacity(entries.len());
    for e in entries {
        if e.ip.parse::<Ipv4Addr>().is_err() {
            return Err(Error::BadIp(e.ip.clone()));
        }
        if !is_domain(&e.domain) {
            return Err(Error::BadDomain(e.domain.clone()));
        }
        if seen.iter().any(|s| s.eq_ignore_ascii_case(&e.domain)) {
            return Err(Error::DuplicateDomain(e.domain.clone()));
        }
        seen.push(e.domain.clone());
    }
    Ok(())
}

/// 白名单校验 + 条目校验。
///
/// `allowed` 为空表示"不限制域名"（仅用于开发自测），
/// helper 在提权模式下收到的 pending 一定带着非空白名单。
pub fn validate_hardened(entries: &[HostsEntry], allowed: &[String]) -> Result<(), Error> {
    validate_entries(entries)?;
    if allowed.is_empty() {
        return Ok(());
    }
    for e in entries {
        if !allowed.iter().any(|a| a.eq_ignore_ascii_case(&e.domain)) {
            return Err(Error::DomainNotAllowed(e.domain.clone()));
        }
    }
    Ok(())
}

/// 域名合法性：小写字母/数字/连字符，点分，至少两段，单段 1..=63。
fn is_domain(s: &str) -> bool {
    if s.is_empty() || s.len() > 253 || !s.contains('.') {
        return false;
    }
    if s != s.to_ascii_lowercase() {
        return false;
    }
    s.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    })
}
