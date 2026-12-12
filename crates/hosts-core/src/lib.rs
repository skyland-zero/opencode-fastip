//! hosts 文件的自有块：解析、渲染、合并。
//!
//! 这个 crate 只做**纯逻辑**，不依赖 nsh，也不直接决定路径，
//! 目的是让 GUI 主进程与提权 helper (`apply-hosts.exe`) 共用同一份实现，
//! 并让 `cargo test -p hosts-core` 秒级跑完。

mod block;
mod file;
mod merge;
mod pending;
mod validate;

pub use block::{BEGIN_MARKER, END_MARKER, HostsEntry, extract_block, render_block};
pub use file::{apply, read_best_effort, write_atomic, write_atomic_bytes};
pub use merge::{BlockAction, MergeOutcome, merge};
pub use pending::{ApplyResult, Pending};
pub use validate::{
    Error, PINNED_DOMAIN, is_pinned_domain, validate_entries, validate_hardened, validate_pinned,
};

/// 本工具认领的块标记（写进 hosts 的注释行）。
pub const TOOL: &str = "opencode-fastip";
