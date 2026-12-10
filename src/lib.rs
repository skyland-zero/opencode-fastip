//! opencode-fastip：把 `opencode.ai` 钉到延迟最低的 Cloudflare 节点。
//!
//! 分层：`net`（TCP/TLS/trace）→ `probe`（两段式探测）→ `decide`（是否切换）
//! → `hosts`（提权落盘）→ `ui`（三段视图 + 托盘）。
//! 里程碑与取舍见 `docs/PLAN.md`、`docs/DECISIONS.md`。

pub mod config;
pub mod decide;
pub mod gateway;
pub mod hosts;
pub mod log;
pub mod net;
pub mod probe;
pub mod providers;
pub mod ui;

pub use ui::App;

use nsh_core::element::Registry;
use nsh_core::prelude::*;

#[native_module("opencode-fastip/native")]
fn native(registry: &mut Registry) {
    registry.register::<App>();
}
