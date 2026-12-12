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
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

static STARTED: AtomicBool = AtomicBool::new(false);
static STATE: OnceLock<Mutex<Option<Arc<server::GatewayState>>>> = OnceLock::new();
/// 运行中网关线程的回收句柄（中止句柄 + 线程句柄），停止时用。
static RUNTIME: OnceLock<Mutex<Option<(tokio::task::AbortHandle, std::thread::JoinHandle<()>)>>> =
    OnceLock::new();
/// 串行化启停：快速连点开关时后一个操作必须等前一个的线程真正退出再开始，
/// 否则旧线程还没死、新线程就因 CAS 失败被拒，状态会卡在错误的一侧。
static LIFECYCLE: OnceLock<Mutex<()>> = OnceLock::new();

fn lifecycle_lock() -> MutexGuard<'static, ()> {
    let m = LIFECYCLE.get_or_init(|| Mutex::new(()));
    match m.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    }
}

fn runtime_slot() -> &'static Mutex<Option<(tokio::task::AbortHandle, std::thread::JoinHandle<()>)>> {
    RUNTIME.get_or_init(|| Mutex::new(None))
}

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
    let _guard = lifecycle_lock();
    let mut cfg = config::GatewayConfig::load_or_create();
    if !cfg.enabled {
        return;
    }
    cfg.sanitize();
    if cfg.upstream_key.trim().is_empty() {
        log::warn!("网关未启动：gateway.json 里没有 upstream_key");
        return;
    }
    start_with_config(cfg);
}

/// 停止运行中的网关并回收线程（开关从开到关时调用）；没在跑时无副作用。
/// 同步等待线程退出，返回后端口已释放，可以立刻再启动。
pub fn stop_gateway() {
    let _guard = lifecycle_lock();
    let taken = {
        let mut slot = match runtime_slot().lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        slot.take()
    };
    let Some((abort, join)) = taken else {
        STARTED.store(false, Ordering::SeqCst);
        return;
    };
    abort.abort();
    let _ = join.join();
    STARTED.store(false, Ordering::SeqCst);
}

fn start_with_config(cfg: config::GatewayConfig) {
    if STARTED
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }
    let (abort_tx, abort_rx) = std::sync::mpsc::channel();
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
            rt.block_on(async move {
                let task = tokio::spawn(server::serve(cfg));
                let _ = abort_tx.send(task.abort_handle());
                match task.await {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => log::error!("网关退出: {e}"),
                    Err(_) => log::info!("网关已停止"),
                }
            });
            // 清掉状态槽：停掉或启动失败后，UI 不该再读到旧状态的路由事件/指标。
            match slot().lock() {
                Ok(mut g) => *g = None,
                Err(p) => *p.into_inner() = None,
            }
            STARTED.store(false, Ordering::SeqCst);
        });
    match spawned {
        Ok(join) => {
            // 中止句柄在线程 spawn 服务任务后立刻回送；收不到说明线程中途退出。
            match abort_rx.recv() {
                Ok(abort) => {
                    let mut slot = match runtime_slot().lock() {
                        Ok(g) => g,
                        Err(p) => p.into_inner(),
                    };
                    *slot = Some((abort, join));
                }
                Err(_) => {
                    let _ = join.join();
                    STARTED.store(false, Ordering::SeqCst);
                }
            }
        }
        Err(e) => {
            log::error!("网关线程启动失败: {e}");
            STARTED.store(false, Ordering::SeqCst);
        }
    }
}
