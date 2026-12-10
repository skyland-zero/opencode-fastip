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
    /// 域名不在允许列表里。
    DomainNotAllowed(String),
    /// 允许列表为空（生产模式下不允许“放行一切”）。
    EmptyAllowList,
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
            Self::EmptyAllowList => write!(f, "域名白名单为空"),
            Self::TooMany(n) => write!(f, "条目过多: {n}"),
            Self::DuplicateDomain(d) => write!(f, "域名重复: {d}"),
        }
    }
}

impl std::error::Error for Error {}

/// 条目数量上限。
pub const MAX_ENTRIES: usize = 64;

/// 本工具只负责把 opencode.ai 及其子域钉到优选 IP。
///
/// 这是提权 helper 的固定能力边界：请求方不能自带白名单，
/// 否则任何本机进程都能借提权 helper 改任意域名的 hosts。
pub const PINNED_DOMAIN: &str = "opencode.ai";

/// 域名是否落在固定策略内：`opencode.ai` 或 `*.opencode.ai`。
///
/// 用 label 边界判断，`opencode.ai.evil.com` / `notopencode.ai` 都不算。
pub fn is_pinned_domain(s: &str) -> bool {
    s == PINNED_DOMAIN
        || (s.len() > PINNED_DOMAIN.len() + 1
            && s.ends_with(PINNED_DOMAIN)
            && s.as_bytes()[s.len() - PINNED_DOMAIN.len() - 1] == b'.')
}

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
/// 空 `allowed` 直接拒绝：生产路径不允许“放行一切”。
/// 需要固定策略时用 [`validate_pinned`]。
pub fn validate_hardened(entries: &[HostsEntry], allowed: &[String]) -> Result<(), Error> {
    validate_entries(entries)?;
    if allowed.is_empty() {
        return Err(Error::EmptyAllowList);
    }
    for e in entries {
        if !allowed.iter().any(|a| a.eq_ignore_ascii_case(&e.domain)) {
            return Err(Error::DomainNotAllowed(e.domain.clone()));
        }
    }
    Ok(())
}

/// helper 在生产模式下使用的固定策略：只允许 `opencode.ai` 及其子域。
///
/// 不读取请求里的任何白名单字段——能力边界必须编译在 helper 里。
pub fn validate_pinned(entries: &[HostsEntry]) -> Result<(), Error> {
    validate_entries(entries)?;
    for e in entries {
        if !is_pinned_domain(&e.domain) {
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
