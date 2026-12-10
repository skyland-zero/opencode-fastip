# opencode-fastip 目录结构（纯 Rust / NSH Rust 应用）

> 面向评审。所有结构依据 `nsh 0.9.0` 的 `nsh init --template rust` 真实产物 + 官方文档，
> 不使用 TSX，不做 QuickJS 入口。

## 0. 与当前状态的差异

当前目录是 TSX 脚手架（`App.tsx` / `App.test.tsx` / `tsconfig.json` / `src/*.test.ts`），
要整体换成 Rust 模板：

| 处理 | 文件 |
|---|---|
| 删除 | `App.tsx`、`App.test.tsx`、`tsconfig.json`、`src/probe-spike.test.ts`、`src/t1.test.ts` |
| 新增 | `Cargo.toml`、`src/main.rs`、`src/lib.rs`、`src/<模块树>` |
| 改写 | `nsh.json` 加 `"rust": "."` 与 `"root": "App"` |
| 保留 | `PLAN.md`（移到 `docs/`）、`scripts/install-nsh.ps1`、`.gitignore` |

删掉 `tsconfig.json` 的副作用是**期望的**：`nsh check` / `nsh test` 会退化为只跑 `cargo check` / `cargo test`，
不再要求 TypeScript（文档：Rust 应用没有 tsconfig 时只跑 Rust 侧）。

---

## 1. 目录树

```
opencode-fastip/
├── Cargo.toml                     # 同时是 workspace 根与主 package
│                                  #   [workspace] members = ["crates/hosts-core"]
│                                  #   [[bin]] apply-hosts = src/bin/apply-hosts.rs
├── Cargo.lock
├── nsh.json                       # { "rust": ".", "root": "App" }
├── .gitignore
├── README.md
├── docs/
│   ├── PLAN.md  STRUCTURE.md  UI.md  DECISIONS.md  M0-RESULTS.md
│
├── scripts/
│   ├── install-nsh.ps1            # ✅ 已完成：镜像分段下载 + SHA256 + 安装 nsh
│   ├── test-apply-hosts.ps1       # ✅ 已完成：helper 全链路自测（假 hosts，不动真文件）
│   └── bootstrap-task.ps1         # ⬜ M3：首次注册计划任务（一次 UAC）
│
├── assets/
│   ├── tray.svg                   # 托盘图标（16–24px 单色）
│   └── icon.png                   # 应用图标（nsh package 用）
│
├── crates/
│   └── hosts-core/                # 纯 std + serde，不依赖 nsh（helper 复用）
│       ├── Cargo.toml
│       ├── src/
│       │   ├── lib.rs             # 出口 + TOOL 常量
│       │   ├── block.rs           # 块标记、render_block、extract_block
│       │   ├── merge.rs           # merge：只动自有块与认领域名，幂等
│       │   ├── validate.rs        # IP / 域名 / 白名单校验
│       │   ├── file.rs            # 原子写、备份轮转、BOM 容忍、read_best_effort
│       │   └── pending.rs         # Pending / ApplyResult（serde）
│       └── tests/patch.rs         # ✅ 17 个单测，0.00s
│
├── src/
│   ├── main.rs                    # cargo run 入口（打包产物不执行，见 M0 #4）
│   ├── lib.rs                     # 根组件 App：装配 state / ui / tray / scheduler
│   ├── bin/
│   │   └── apply-hosts.rs         # ✅ 提权 helper（738 KB，不链接 nsh-core）
│   │
│   ├── app/
│   │   ├── mod.rs
│   │   ├── state.rs               # AppState：current / best / last_run / next_at / status
│   │   ├── scheduler.rs           # set_interval + wake_count + 暂停/立即
│   │   ├── tray.rs                # set_tray 图标 / tooltip / 菜单
│   │   └── commands.rs            # run-now / toggle / apply / open-hosts / quit
│   │
│   ├── net/
│   │   ├── mod.rs
│   │   ├── ranges.rs              # Cloudflare 15 个段 + /24 采样器（纯函数）
│   │   ├── tcp.rs                 # TcpStream::connect_timeout（纯 TCP RTT）
│   │   ├── tls.rs                 # rustls 握手计时 + 最小 HTTP/1.1 GET
│   │   └── trace.rs               # /cdn-cgi/trace 解析（纯函数）
│   │
│   ├── probe/
│   │   ├── mod.rs                 # 两段式流水线：粗筛 → 精测 → 合格
│   │   ├── pool.rs                # 32 worker 有界池（blocking + run_on_main_thread）
│   │   └── sample.rs              # Sample + 多轮中位数
│   │
│   ├── decide/
│   │   ├── mod.rs                 # Decision
│   │   └── rules.rs               # 阈值 / 比例 / 优先级 / 降级（纯函数）
│   │
│   ├── hosts/
│   │   ├── mod.rs                 # 调 hosts-core + 触发计划任务 + 轮询结果
│   │   └── elevate.rs             # 计划任务注册 / 检测 / schtasks 封装
│   │
│   ├── config/
│   │   ├── mod.rs                 # Config + 默认值 + version 迁移
│   │   └── store.rs               # %LOCALAPPDATA%\opencode-fastip 原子读写
│   │
│   ├── log/
│   │   └── mod.rs                 # 环形 jsonl 历史
│   │
│   └── ui/
│       ├── mod.rs
│       ├── main_window.rs         # 三页 ToggleGroup + 内容区
│       ├── status.rs              # 状态条 / 主卡片 / 按钮行 / 候选表 / 历史
│       ├── settings.rs            # 周期 / 域名 / 机房拖动 / 阈值 / 系统
│       ├── logs.rs                # Terminal + 筛选
│       └── widgets.rs             # 复用小件
│
└── tests/
    ├── decide.rs                  # 防抖 / 降级 / 无机房（cargo test）
    └── flows.rs                   # UI 流程（nsh-testing::Headless，M1 起）
```

约 **22 个源文件**（主 crate 16 + hosts-core 6）+ 3 个脚本。

---

## 2. 为纯 Rust 而做的关键调整

### 2.1 不再需要能力声明（capabilities）
TSX 应用跑在 QuickJS 沙箱里，`process.run` / `fs` 都要在 `nsh.json` 里逐项授权。
Rust 是编译进应用的本地代码，按文档"runs with the app's trust"，**`nsh.json` 不需要 `capabilities`**，
也就没有"762 个 IP 逐个授权"的问题。方案 §2 里那段 capabilities 声明可以整段删除。

### 2.2 探测不再依赖 curl 子进程
原方案 Stage2 靠 `curl.exe`，每次跨进程（Windows 上约 30–60 ms 开销）+ 无法精确隔离 TLS 耗时。
改成 Rust 原生三件套：

| 指标 | 实现 | 说明 |
|---|---|---|
| TCP RTT | `TcpStream::connect_timeout` | 零依赖，超时精确可控 |
| TLS 握手 | `rustls::ClientConnection` + `StreamOwned` | 自己计时，测的是纯握手 |
| HTTP | 手写 `GET /cdn-cgi/trace\r\nHost: …` | 只要状态码 + 几百字节正文 |

同时天然支持"连 IP、SNI 用域名"（等价于 curl `--resolve`），这正是选机房的前提。

> 保留 `scripts/*.ps1` 里的 curl 方案作为**排障兜底**，不进入主链路。

### 2.3 并发改成有界线程池
原方案写"并发 128"，但 NSH 的 `net.connect` 单 VM 上限是 **32 个 socket**（实测会 `ERR_NSH_QUOTA_EXCEEDED`）。
Rust 原生 TCP 无此限制，但仍用 **32 worker 固定池**：够快（762 候选约 10–20 s），也不至于把出口打满。

### 2.4 定时用线程，不用 JS timer
`scheduler.rs` 用一个常驻 `std::thread` + `mpsc::Receiver::recv_timeout`：
- 正常：按 `interval` 触发
- 立即检测：向 channel 发 `Wake`
- 暂停：改共享 `AtomicBool`，循环内检查
- 不用 `setInterval`，避免 JS 定时器在后台被节流

UI 线程只读信号；worker 线程通过 channel 回报结果，由 `effect` 落到信号上，避免跨线程碰 UI。

### 2.5 测试分层
- `cargo test`：`tests/*.rs` 覆盖纯逻辑（hosts 合并、选优防抖、trace 解析），不需要 GUI
- `nsh test nsh.json --trace`：headless 挂一次根组件，确认 UI 树能构建
- 不写 `App.test.tsx`（保持零 TSX）

---

## 3. 依赖清单

```toml
[dependencies]
nsh-core = "0.9.0"          # 元素/信号/desktop（tray、launch_at_login、window）
nsh-base = "0.9.0"          # 主题、按钮等基础组件
env_logger = "0.11"         # 脚手架默认

serde = { version = "1", features = ["derive"] }   # 配置与结果文件
serde_json = "1"

rustls = "0.23"             # TLS 握手计时（ring 后端，Windows 下免 nasm 用 aws-lc？见风险）
webpki-roots = "1"          # 根证书
```

> `rustls` 的加密后端选型会影响 Windows 编译（`ring` 需要 perl/nasm，`aws-lc-rs` 需要 cmake）。
> 若构建受阻，退化为：`curl.exe` 子进程（已验证可行），结构不变，只换 `net/tls.rs` 的实现。

---

## 4. 与方案 §3 架构图的对应

| 原架构块 | 现在落在哪个目录 |
|---|---|
| UI 层（主窗口/设置/托盘） | `src/ui/*`、`src/app/tray.rs` |
| 调度层 Scheduler | `src/app/scheduler.rs` |
| 探测引擎 Prober | `src/net/*` + `src/probe/*` |
| 决策器 Decider | `src/decide/*` |
| 应用器 Applier | `src/hosts/apply.rs` + `scripts/apply-hosts.ps1` |
| 提权注册 | `src/hosts/elevate.rs` + `scripts/bootstrap-task.ps1` |
| Config / Log | `src/config/*`、`src/log/mod.rs` |
| 客户端接入 | `src/providers/*` + `src/ui/providers.rs` |

---

## 5. 前置条件（比 TSX 版本更重）

| 项 | 状态 | 说明 |
|---|---|---|
| `nsh` CLI | ✅ 已装 0.9.0（SHA256 校验通过） | `%LOCALAPPDATA%\nsh\bin` |
| Rust 工具链 | ❌ 未装 | 需 `rustup`（`cargo` / `rustc`） |
| MSVC 生成工具 | ❓ 未确认 | rustup 安装时选择 "Desktop development with C++" 与 Windows SDK |
| LLVM / libclang | ❓ 未确认 | 文档说构建运行时需要（QuickJS 绑定）；纯 Rust 应用是否需要待验证 |
| 磁盘 | D: 约 22 GB 可用 | `target/` 预计 2–4 GB |

**M0 的实际工作量从 0.5 人日上调到 1 人日**，主要花在 Rust 工具链与首次 `cargo build` 上。

---

## 6. 已知风险

| 风险 | 影响 | 处理 |
|---|---|---|
| 首次 `cargo build` 需编译 `nsh-core` + 平台后端，耗时长（10–30 min） | 开发节奏 | 先 `cargo build` 一次预热；建议用 `huacnlee/cargo` 共享 target |
| `rustls` 后端在 Windows 的编译依赖 | 构建失败 | 退化为 curl 子进程，只换 `net/tls.rs` |
| NSH 信号是否可跨线程 | 调度器设计 | M0 验证；若不可，则全部经 channel 回主线程 |
| 计划任务被安全软件拦截 | 写入链路断 | 保留"手动提权"按钮与可粘贴命令 |
| 单包结构日后变胖 | 维护 | `net`/`decide`/`hosts` 已是纯逻辑，随时可抽成 workspace 子 crate |

---

---

## 8. 官方示例对照（已实查）

拉取了 `longbridge/nsh` 的 `examples/` 目录逐个核对：

| 示例 | 形式 | 结论 |
|---|---|---|
| `examples/tasks-rs` | **纯 Rust**：`Cargo.toml` `nsh.json` `src/` `tests/` | ✅ 就是本项目的参照模板 |
| `examples/gallery-rs` | Rust + TSX 测试（`"rust": "native"`） | 混合型，不适用 |
| `examples/tray` | **只有 TSX**（`App.tsx`） | ❌ 无 Rust 版 |
| `examples/desktop` | **只有 TSX** | ❌ 无 Rust 版 |

### 8.1 `tasks-rs` 验证了“单 crate + 模块树”

```rust
// examples/tasks-rs/src/lib.rs
mod components;
mod nav;
mod pages;
mod shell;
mod store;
```

`src/` = `lib.rs`（根组件 + `#[native_module]`）+ `main.rs`（`cargo run` 入口）+ 业务模块目录。
**与本文 §1 的结构一致**，因此确认单 crate 方案，不需拆 workspace。

### 8.2 `tasks-rs/src/store.rs` 验证了状态模式

官方写法：`Signal` 私有，对外只给纯函数访问器：

```rust
fn tasks() -> Signal<Tasks> { global::<Tasks>() }
pub(crate) fn task_count() -> usize { tasks().with(|t| t.list.len()) }
pub(crate) fn add_task(title: &str) { tasks().update(|t| { … }) }
```

所以 `src/app/state.rs` 按这个写：内部 `Signal<State>`，外部一维一维的读/写函数，UI 只调函数。

### 8.3 自动测试：Rust 侧有 headless 测试框架

`tasks-rs/tests/flows.rs` 用 `nsh-engine` + `nsh-testing` 在无窗口环境驱动真实 UI：

```rust
let mut app = Headless::start(EngineConfig::new(Root::of::<tasks_rs::App>())).unwrap();
app.wait_for("Write the first page").unwrap();
app.press("role:button[Add]").unwrap();
assert_eq!(app.screen().input_text("text:New task").unwrap(), Some(""));
```

`Cargo.toml` 对应 dev-dependencies：

```toml
[dev-dependencies]
nsh-engine.workspace = true
nsh-testing = { workspace = true, features = ["live"] }
```

→ **不需要 TSX 也能做 UI 自动化测试**，之前担心的“删了 tsconfig 就失去 UI 断言能力”不成立。

### 8.4 风险：Rust 版托盘无先例

- `examples/tray` 与 `examples/desktop` **都只有 TSX**，仓库里没有纯 Rust 的托盘示例
- Rust 侧 API 存在且有文档：`set_tray(tray().icon(..).menu(..).on_click(..))`、
  `launch_at_login()` / `set_launch_at_login(enabled)`、`set_quit_mode`
- 但“第一个用 Rust 写 NSH 托盘应用”的成本要算进去 → **M0 增加 spike**（见 §10）

---

## 9. 提权落盘：从 ps1 改为同一二进制的 `--apply-hosts` 模式

原方案让计划任务调用 `apply-hosts.ps1`。本次实测已踩到 PowerShell 的坑（UTF-8 无 BOM 被当 ANSI，
中文全线乱码，脚本直接解析失败）。改为：

**同一个二进制 + 两个入口模式**

```
opencode-fastip.exe                   # 无参数 → 托盘常驻（普通权限）
opencode-fastip.exe --apply-hosts P   # 提权模式 → 读 P，改 hosts，写结果，退出（无 UI）
```

计划任务只注册一次（一次 UAC）：

```
任务名  opencode-fastip\ApplyHosts     RunLevel = Highest
动作    "<安装目录>\opencode-fastip.exe" --apply-hosts "<dataDir>\pending.json"
```

| 收益 | 说明 |
|---|---|
| 单一真相源 | hosts 块的解析/渲染/合并就在 `src/hosts/mod.rs`，GUI 与提权模式共用 |
| 可测 | `tests/hosts_patch.rs` 直接测同一份代码，不用测 shell 脚本 |
| 无依赖 | 不依赖 PowerShell 版本、执行策略、BOM 编码、中文输出 |
| 无额外产物 | 不增第二个 exe，打包只发一个 |

**待验证（M0 spike）**：`nsh package` 生成的 Windows 产物是否保留 exe 的 argv。
若不保留 → 退路：改 `src/bin/apply-hosts.rs` 作为第二个 bin target，逻辑仍复用 `hosts::`。

### 关于“自动 / 手动”的职责划分（回应评审提问）

| 动作 | 触发方式 | 执行位置 |
|---|---|---|
| 探测（测速 + 选机房） | 自动：定时器；手动：托盘/窗口按钮 | 主进程，**不需要提权** |
| 替换（写 hosts） | 自动：决策通过后；手动：“立即应用”按钮 | 提权模式（计划任务拉起） |
| 验证 | 每次替换后读回校验 + `ipconfig /flushdns` | 提权模式 |
| 回滚 | 决策失败 / 校验不过时自动还原备份 | 提权模式 |

应用器不是“额外功能”，只是**权限桥**：主进程没有管理员权限，写不了 `System32\drivers\etc\hosts`。
自动与手动两条路走的是同一个 `apply` 函数，只是触发源不同。

---

## 10. M0 spike 清单（开工第一件事）

| # | 验证什么 | 失败退路 |
|---|---|---|
| 1 | `cargo build` 跑通（Rust 工具链 + MSVC + rustls 后端） | rustls 换成 curl 子进程 |
| 2 | 纯 Rust 下 `set_tray` + `set_quit_mode("explicit")` 能否常驻 | 退化为“只开窗不常驻” |
| 3 | `launch_at_login` 在打包产物里是否生效（`nsh run` 下恒为 false） | 手动写 Run 注册表项 |
| 4 | `nsh package --target windows` 产物是否保留 argv | 改用 `src/bin/apply-hosts.rs` |
| 5 | `nsh-testing` headless 在 Windows 后端可用 | UI 测试只测纯逻辑，放弃 headless |

---

## 11. 已确认

全部结构决策已定，详见 [`DECISIONS.md`](./DECISIONS.md)（D1–D14）。与本文件相关的几条：

| 编号 | 结论 |
|---|---|
| D1 | 纯 Rust NSH 应用，零 TSX |
| D2 | 单 crate + 模块树（官方 `tasks-rs` 同构） |
| D3 | 提权落盘用同一二进制的 `--apply-hosts`，不用 ps1 |
| D4 | 并发固定 32 |
| D13 | 删除 `tsconfig.json` 与 TSX 测试，UI 测试改用 `nsh-testing` |

### 迁移待办（M0 执行）

| 删 | `App.tsx` · `App.test.tsx` · `tsconfig.json` · `src/probe-spike.test.ts` · `src/t1.test.ts` · 根目录 `PLAN.md` |
|---|---|
| 改 | `nsh.json` 加 `"rust": "."` `"root": "App"`；`Cargo.toml` 按脚手架生成 |
| 增 | `src/main.rs` · `src/lib.rs` · `src/<模块树>` · `assets/` |
