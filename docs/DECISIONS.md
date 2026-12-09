# 决策记录

> 每条记录：结论 · 理由 · 被否决的选项。已定的事项不再回头讨论，除非有新证据。

---

## D1 · 用 NSH Rust 应用，不用 TSX

**结论**：`nsh.json` = `{ "rust": ".", "root": "App" }`，全项目零 TSX。

**理由**
1. Rust 是编译进应用的本地代码（文档：*runs with the app's trust*），**不需要 `capabilities` 声明**；
   TSX 版要为 `process.execute` 逐个授权 762 个候选 IP，繁琐且易漏。
2. 探测可以进程内完成：`TcpStream::connect_timeout` 测 TCP、`rustls` 测握手、手写 HTTP 读 trace。
   TSX 版只能跨进程调 `curl.exe`，Windows 上每次多 30–60 ms 开销，且无法精确隔离 TLS 耗时。
3. 无 QuickJS 一层，启动更快、调试链路更短。

**否决**
- TSX 应用：被上述 1、2 拖累。
- Rust + TSX 混合（`gallery-rs` 模式）：本项目没有需要热更新的 UI，不值得维护两套。

> 早期曾按 TSX 写过一版方案和骨架（`App.tsx` / `App.test.tsx` / `tsconfig.json`），现已废弃。

---

## D2 · 单 crate + 模块树，不拆 workspace（**已修订**）

**结论（修订后）**：**两成员 workspace**

```
opencode-fastip/            # 主 crate：NSH 应用（UI + 探测 + 调度）
crates/hosts-core/          # 纯 std：hosts 块解析/渲染/合并 + 配置类型
```

**修订理由**（M0 实测）
1. 提权 helper 必须是**独立 exe**（D3 修订），而它不应链接 `nsh-core`（20 MB + tokio）。
   只有把 `hosts` 抽成无依赖 crate，helper 才能做到几百 KB。
2. `cargo test -p hosts-core` 秒级返回，不用先编 ns h-core。

**保留的部分**：主 crate 内部仍是 `tasks-rs` 同构的模块树
（`lib.rs` + 业务模块目录），不在 UI 层再切 crate。

**否决**：早期结论“单 crate 到底”—— 被“helper 不应链接 GUI 栈”这条实际约束推翻。

---

## D3 · 提权落盘用独立 `apply-hosts.exe` + 计划任务（**已修订**）

**结论**：

```
opencode-fastip.exe          → 托盘常驻（NSH release runner）
apply-hosts.exe <pending>    → 提权：读 P、改 hosts、写结果、退出
```

计划任务 `opencode-fastip\ApplyHosts`（RunLevel=Highest）只注册一次，之后普通权限触发。

**修订理由**（M0 spike #4 实测）：原先计划的“同一 exe + `--apply-hosts` 参数”**不成立**。
`nsh package` 产出的是 NSH 的 release runner，把 root 组件编译进去，
**`src/main.rs` 在打包产物里根本不执行**。证据：

```
opencode-fastip.exe --spike-args "hello world"   → 无 [args] 日志，直接启动 GUI
```

`target\debug\*.exe --spike-args` 却能正常读到 3 个参数。所以 argv 这条路只存在于开发态。

**保留的理由**：单一真相源、可测、不踩 shell 编码坑。

**打包代价**：`nsh package` 不包含额外 bin，安装脚本要多一步拷贝（见 PLAN §5.1）。

**否决**
| 方案 | 理由 |
|---|---|
| 应用整体 requireAdministrator | 每次开机 UAC；per-user 安装装不了 |
| Windows 服务 | 可行但重，调试链长 |
| 直接 `fs::write` hosts | 非提权必失败 |
| 每次弹 UAC | 10 分钟一次，不可接受 |
| `apply-hosts.ps1` | 踩 UTF-8 BOM 编码坑，且逻辑要维护两处 |
| 同一 exe + `--apply-hosts` | **M0 实测否决** |

---

## D4 · 并发固定 32

**结论**：粗筛阶段 32 个 worker（`std::thread` + `mpsc`）。

**理由**
1. 实测 NSH 的 `net.connect` 单 VM 上限是 **32 个 socket**（40 并发会 `ERR_NSH_QUOTA_EXCEEDED`）；
   虽然 Rust 侧无此限制，但沿用同一水位便于对照，且 762 候选约 10–20 s 已够快。
2. 再高会打满出口，反而拉高抖动，让"最优 IP"的判断不稳定。

**否决**：128（原方案）—— 既超限又无收益。

---

## D5 · 探测用 rustls，不用 curl 子进程

**结论**：`net/tls.rs` 用 `rustls` + `webpki-roots`，手写 HTTP/1.1 请求 `/cdn-cgi/trace`。

**理由**
1. 能精确测出**纯 TLS 握手耗时**（决定排序质量；`curl -w %{time_appconnect}` 也可以，但要跨进程）。
2. 天然支持"socket 连 IP、SNI 用域名"（等价 `curl --resolve`），这是选机房的前提。
3. 无进程创建开销，40 个候选并发时差别明显。

**风险与退路**：`rustls` 的加密后端（`ring` / `aws-lc-rs`）在 Windows 可能要 perl / nasm / cmake。
若构建受阻 → 退回 `curl.exe` 子进程，**只替换 `net/tls.rs` 一个文件**，其余结构不变。

---

## D7 · 选优必须防抖

**结论**：只有同时满足 `gain ≥ 15%` 且 `Δ ≥ 12 ms` 才切换；两次实际写入间隔 ≥ 30 分钟；
候选需 ≥2 个有效样本取中位数。

**理由**：本次实测见过同一个 IP 在 65 ms 与 1454 ms 之间跳（运营商拥塞）。
没有防抖的话，每轮都会重写 hosts，缓存失效反而更慢。

---

## D8 · UI 三视图同窗口切换（不做 Sheet / 不做多窗口）

**结论**：窗口顶部 `ToggleGroup` 三段：`状态` / `设置` / `日志`，内容区切换。

**理由**
1. 三者都是"读一眼 / 改一下"的信息，没有需要并行查看的场景。
2. Sheet / Dialog 会遮挡状态卡，而设置里最常改的正是"机房优先级"，改完想立刻看候选表变化。
3. 多窗口带来位置记忆、二次启动聚焦、关窗语义等一堆边缘情况。

**否决**：两个 Tab + 设置 Sheet（多一层交互）；导航栈（`createNavStack`，杀鸡用牛刀）。

---

## D9 · 候选表占满剩余空间，内部滚动

**结论**：候选区 `flex_1()` + 内部 `Scroll`，不做"显示 5 行 + 还有 N 个"。

**理由**：默认 8–10 个合格候选，正好一屏；内部滚动不挤压"最近切换"，也不需要分页状态。
窗口最小时仍保证至少 3 行可见。

---

## D10 · 「立即应用」每次都二次确认

**结论**：无论守护模式是否开启，手动点「立即应用」都弹 `AlertDialog` 确认；
定时自动应用不需要确认（无人值守）。

**理由**：写 hosts 是本工具唯一破坏性动作，且生效即全机可见。
自动路径已有阈值 + 节流闸门，手动路径没有理由更激进。

**否决**："只在与当前不同时问"（用户点按钮就是想改，此时不该弹）；"不问"（风险不可接受）。

---

## D11 · 机房优先级用拖动排序

**结论**：设置页机房列表支持拖动重排，保留 `↑` `↓` 作为键盘/无障碍回退。

**理由**：优先级是本工具的核心概念，8 个以上机房时"点 6 次箭头"已经很难受。
NSH 有拖拽手势基础（`PanResponder` / 原生手势），成本可控。

**回退**：若拖动在 Windows 后端表现不稳，降级为纯箭头排序，状态机不变。

---

## D12 · 日志页现在就做

**结论**：M4 一起做，用 `Terminal` 组件，等宽、可选中、自动滚底。

**理由**：这个工具的行为高度依赖网络时序，出问题时用户唯一能给的证据就是日志
（"几点测的 / 测到什么 / 为什么没切 / 应用成功没"）。推迟到 M5 会让 M3 的联调很难受。

---

## D13 · 删掉 `tsconfig.json` 与 TSX 测试

**结论**：迁移时删除 `App.tsx`、`App.test.tsx`、`tsconfig.json`、`src/*.test.ts`。

**理由**：`nsh check` / `nsh test` 对没有 tsconfig 的 Rust 应用只跑 `cargo check` / `cargo test`。
UI 自动化测试改由 `nsh-testing::Headless` 在 Rust 侧完成（`examples/tasks-rs/tests/flows.rs` 已验证可行）：
`Headless::start(EngineConfig::new(Root::of::<App>()))` + `app.press("role:button[立即检测]")`。

> 曾担心"删掉 TSX 就失去 UI 断言能力"，此判断**有误，已撤回**。

---

## D14 · 优先机房不可达时降级，但必须显示出来

**结论**：设置页每个机房行显示可达性（`✓ 可达 60ms` / `⚠ 当前线路不可达` / `— 未测试` / `↓ 已降级`）。

**理由**：本次实测这条线路（电信 163）到 Cloudflare 的 **NRT / KIX 完全不可达**，
而 FRA 有 103 个、SIN 只有 15 个 IP 段可达。若 UI 不说明，用户把"东京"排第一却没变化，
只会认为程序坏了。

---

## 待定（尚未决策）

| 事项 | 何时定 |
|---|---|
| 托盘左键是否弹 Popover 小卡 | M4，先做纯菜单 |
| 是否为“钉住某 IP”提供长期覆盖 | M2，看决策器是否需要 `Pinned` 状态 |
| 安装包用 Inno（默认）还是 MSIX | M6 |
| 是否提供“只改 www、不改 api”的细粒度开关 | M4，若有人提需求 |

---

## D15 · 配置路径自算，不用 `data_dir()`

**结论**：`%LOCALAPPDATA%\opencode-fastip\`。

**理由**（M0 实测）：`data_dir()` 在打包产物里正确（`%APPDATA%\Roaming\com.skyland.opencodefastip`），
但 `cargo run` 下返 `...\Roaming\default`（应用 id 未生效）。
而计划任务要读的 `pending.json` 路径必须**在开发与发布两种形态下都可预测**。

**代价**：不用系统推荐的目录，需自己 `create_dir_all`。可接受。

---

## D16 · 确认 M0 全部结论

| # | 结论 | 证据 |
|---|---|---|
| 1 | 不需要 LLVM / libclang | `cargo build` 4m48s 成功 |
| 2 | 托盘常驻成立 | 进程无窗口存活至 `quit()` |
| 3 | 开机自启仅打包后可用 | `cargo run` 得 `Err(Unavailable)`；打包后 `Ok` 且持久化 |
| 4 | 打包产物不传 argv | 直接启动 GUI，无参数日志 |
| 5 | 首次打包 19.6 min | runner 编译 16m36s |

## D17 · 检测代理/VPN，并把它当一等公民

**结论**：`Sample::looks_proxied()`（`loc != CN`）与 UI 上的醒目警告；代理开启时明确告知
“hosts 优选基本无效”，而不是默默给一个看似很好的结果。

**理由**（M1 实测）：测试期间本机开了 Clash，同一个 IP 从 **SIN** 变成 **NRT**，
`loc` 从 CN 变 JP，TCP connect 从 65 ms 变 1–5 ms，可达数从 283/762 变成 762/762。

如果 UI 不提示，用户会以为“工具帮我选了东京最优”，实际上是代理出口的 PoP。

---

## D18 · TCP 无区分度时改跨网段抽样

**结论**：`select::select_fine_candidates()` —— TCP 延迟极差 < 8 ms 时，
在排序后的列表里等距抽样，而不是取前 K 个。

**理由**（M1 实测）：代理场景下所有候选 TCP 都是 4 ms，稳定排序退化为“输入顺序”，
前 40 个全部来自列表最前面的网段 → 只拿到 15 个 colo 且清一色 NRT。
改为等距抽样后覆盖到各网段，甚至出现了 **BCN（巴塞罗那）**。

**参数**：`DEGENERATE_SPREAD_MS = 8`，已单测锁定。

---

## D19 · 定时用 prelude 原生的 `set_interval`

**结论**：直接用 `set_interval(Duration, Fn)` / `set_timeout` / `timer(delay).await`。

**修订理由**（M0 实测）：之前以为 JS 定时器被节流、需自建线程。实际上 Rust prelude 就导出了
`set_interval` / `set_timeout` / `timer_until`（基于 tokio），实测 12 秒内稳定触发 4 次，
打包产物也正常。**自建调度线程无必要**。

配套：
- 立即检测：另存一个 `Spawned` 句柄或用一个 `signal` 标志位
- worker → UI：`blocking()` 跑阻塞 IO，`run_on_main_thread()` 回主线程
- 醒后补测：`wake_count()`

---

