//! 本地网关：给 OpenCode Go 订阅加一层带路由组的 OpenAI 兼容入口。
//!
//! 结构：
//! - [`config`]  `gateway.json`（监听、上游 key、代理、组）
//! - [`catalog`] 上游模型目录（含 `go.limited_regions`、价格、上下文）
//! - [`group`]   组解析（`free:*`、glob）与选路策略
//! - [`upstream`] 直连/代理两个 client，请求转发
//! - [`server`]  axum 服务（`/v1/models`、`/v1/chat/completions`）
//!
//! 组与目录的日志写到 `%LOCALAPPDATA%\opencode-fastip\gateway.log`。

pub mod catalog;
pub mod config;
pub mod group;
pub mod server;
pub mod sync;
pub mod upstream;

use std::sync::OnceLock;

static STARTED: OnceLock<()> = OnceLock::new();

/// 网关是否已经在本进程里启动过。
pub fn started() -> bool {
    STARTED.get().is_some()
}

/// 在后台线程里启动网关（应用启动时调用一次；重复调用无副作用）。
pub fn start_default() {
    let mut cfg = config::GatewayConfig::load_or_create();
    if !cfg.enabled {
        return;
    }
    cfg.sanitize();
    if cfg.upstream_key.trim().is_empty() {
        log::warn!("网关未启动：gateway.json 里没有 upstream_key");
        return;
    }
    if STARTED.set(()).is_err() {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("gateway".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    log::error!("网关运行时创建失败: {e}");
                    return;
                }
            };
            if let Err(e) = rt.block_on(server::serve(cfg)) {
                log::error!("网关退出: {e}");
            }
        });
    if let Err(e) = spawned {
        log::error!("网关线程启动失败: {e}");
    }
}
