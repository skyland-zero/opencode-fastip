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

pub mod agent;
pub mod catalog;
pub mod config;
pub mod group;
pub mod metrics;
pub mod server;
pub mod sync;
pub mod translate;
pub mod upstream;
pub mod usage;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

static STARTED: AtomicBool = AtomicBool::new(false);
static STATE: OnceLock<Mutex<Option<Arc<server::GatewayState>>>> = OnceLock::new();

/// 网关是否已经在本进程里启动过（或正在启动）。
pub fn started() -> bool {
    STARTED.load(Ordering::SeqCst)
}

fn slot() -> &'static Mutex<Option<Arc<server::GatewayState>>> {
    STATE.get_or_init(|| Mutex::new(None))
}

/// 注册运行中的网关状态（server 启动时调用）。
pub(crate) fn publish_state(st: Arc<server::GatewayState>) {
    match slot().lock() {
        Ok(mut g) => *g = Some(st),
        Err(poisoned) => *poisoned.into_inner() = Some(st),
    }
}

/// 对运行中的状态读一次；网关未启动时给默认值。
fn with_state<T: Default>(f: impl FnOnce(&server::GatewayState) -> T) -> T {
    let guard = match slot().lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.as_ref().map(|s| f(s.as_ref())).unwrap_or_default()
}

/// 最近路由事件（给 UI 读；网关未启动时为空）。
pub fn recent_routes() -> Vec<server::RouteEvent> {
    with_state(|s| s.recent_routes())
}

/// 最近 72 小时用量记录（给 UI 读；网关未启动时为空）。
pub fn recent_metrics() -> Arc<Vec<metrics::UsageRecord>> {
    with_state(|s| s.recent_metrics())
}

/// metrics 写入版本；与上次读到的值相同就无需再克隆全量快照。
pub fn metrics_version() -> u64 {
    with_state(|s| s.metrics_version())
}

/// 已分配的最大路由事件 seq；没变说明没有新事件需要同步。
pub fn route_seq() -> u64 {
    with_state(|s| s.route_seq())
}

/// 把新配置热更新进运行中的网关（组、成员顺序、路由、白名单、代理、上游客户端）。
///
/// `Ok` 里是只能重启才生效的提示（`listen`、总开关）；未运行或上游 client
/// 重建失败时返回错误，运行中的旧配置保持不变。
pub fn apply_config(cfg: config::GatewayConfig) -> Result<Vec<String>, String> {
    let st = {
        let guard = match slot().lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.as_ref().cloned()
    };
    match st {
        Some(st) => st.update_config(cfg),
        None => Err("网关还没有运行状态".to_string()),
    }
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
    if STARTED
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("gateway".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                // 网关是单用户本地代理转发，IO 为主：2 个 worker 足够。
                // 默认按 CPU 核数起 12 个只多占线程栈和运行时内存。
                .worker_threads(2)
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    log::error!("网关运行时创建失败: {e}");
                    STARTED.store(false, Ordering::SeqCst);
                    return;
                }
            };
            if let Err(e) = rt.block_on(server::serve(cfg)) {
                log::error!("网关退出: {e}");
                STARTED.store(false, Ordering::SeqCst);
            }
        });
    if let Err(e) = spawned {
        log::error!("网关线程启动失败: {e}");
        STARTED.store(false, Ordering::SeqCst);
    }
}
