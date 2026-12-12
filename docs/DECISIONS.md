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


## D20 · 网关不做请求协议转换

> 协议选择部分已被 [D27](#d27--多入口原样转发调用方选格式网关不猜协议) 取代：不再按 `protocol_priority` 猜协议。

**结论**：网关按客户端发来的请求形状**原样转发**。每个模型仍按 `protocol_priority`
选它支持的最优先协议（目录 `api` 里有 base_url 的才算支持），但**不把 chat-completions
请求改写成 responses / messages**，响应（含流式 SSE 事件）也不做反向转换。

**理由**
1. opencode 客户端说的是 OpenAI chat completions。跨协议要改请求体、工具调用、
   SSE 事件和错误映射，任何一处偏差都会静默改坏对话，比直接报错更难查。
2. 上游已按模型给出各协议的 base_url：协议一致时原样转发就是全部功能；
   不一致时让上游返回错误，问题定位更直接。
3. 没有真实 key 的环境无法验证转换的正确性，不做出无法验证的正确性承诺。

**否决**：内置 chat → responses 转换器 —— 等有真实需求和可对照的测试数据再回头。

---

## D21 · 接入客户端只做本地网关，撤销用 JSON 指针

**结论**
1. 只做「接入 / 撤销本地网关」，不做 magpie / opencode-go 之类的通用多档案切换。
2. 每个目标同一时间只有一份 `active` 记录；重复应用沿用最初的 `before`，只更新 `after`。
3. 撤销按 touched JSON 指针逆向。冲突三选一：取消 / 跳过冲突 / 整份恢复备份。
4. `pi` 的 `enabledModels` **只在已非空时**合并；缺省（等于全部模型）时不创建，否则会把可选模型限死。
5. `pi` 写 `providers.<id>` + `defaultProvider` / `defaultModel`；`opencode` 写 `providers.<id>`（旧文件是 `provider` 就沿用）＋ 顶层 `model`。

**理由**
- 用户要的是「打开网关 → 客户端能用 → 一键关掉」，不是管理一堆供应商档案。
- 指针级撤销不会覆盖接入后用户对其它字段的手工修改；整份快照只作为冲突时的兜底。
- 单份 active 记录保证「撤销」就是清理，而不是退回到上一次网关状态。
- `group/*` 只写一条，成员由网关在请求时展开，模型增减不用重写客户端。

**否决**
| 方案 | 理由 |
|---|---|
| 每次应用新建一条记录（栈） | 撤销一次只回到上一次网关状态，供应商和模型仍残留 |
| 撤销直接整份恢复快照 | 会丢掉接入后的手工修改；只在用户明确选择时做 |
| 自动创建 `enabledModels` | 缺省 = 全部模型，写入后反而缩小可选范围 |
| 同时改 `auth.json` | 不必要；`models.json` 的 `apiKey` 已够，且 auth 优先级更高容易造成误解 |

---

## D22 · 目录变化用标记文件，由 UI 心跳同步

**结论**
1. 网关在启动与每次目录刷新后比较免费模型集合；有变化就原子写 `catalog-change.json`。
2. UI 的每秒心跳读标记，重新展开分组，并对**已接入**的 pi / opencode 重新执行一次应用，然后删除标记。
3. `free:*` 是模式，`gateway.json` 里的分组不因目录变化而改写。
4. 网关未启用或没有上游 key 时跳过同步：拉不到目录，也不改客户端。

**理由**
- 网关跑在 tokio 线程，UI 跑在主线程；标记文件是最简单的单向通道，不需要把 UI 句柄塞进网关。
- 所有客户端配置写入仍发生在 UI 线程，与手动「一键应用」同一条路径，不需要额外锁。
- 只同步有 active 记录的目标：没接入的文件绝不能被自动改。
- 应用本身幂等��重复同步不产生多余写入。

**否决**
| 方案 | 理由 |
|---|---|
| 网关线程直接写客户端配置 | 与 UI 并发写同一文件；也看不到 UI 的选择状态 |
| UI 自己每小时拉上游 | 要重复 key / 代理 / 协议逻辑，且和网关的目录缓存不一致 |
| 目录一刷新就全量重写 | 大多数刷新免费集合没变，没必要动用户文件 |

---

## D23 · 网关决定对下游提供什么（启用的组 + 启用的模型）

**结论**
1. `gateway.json` 的 `groups[].enabled`（默认 true）与 `enabled_models` 决定下游能看到、能请求的集合。
2. `/v1/models` 只列启用的组与模型；`/v1/chat/completions` 对停用的组、未启用的直接模型返回 404。
3. 接入页的模型清单来自同一集合；`integration.json` 的 `models: null` 表示全部勾选（不再只是勾路由组）。
   （D32 扩展：接入页会列出目录全部模型，勾选未启用项时自动加进网关。）

**理由**
- 一个地方决定「提供什么」：pi / opencode 两边的勾选不会各自漂移，也不用改两个客户端的配置来禁用模型。
- 组是聚合入口，直连模型是白名单；在网关侧收敛后，客户端配置可以完全由网关推导。
- 默认勾选全部启用项：接入后客户端看到的正是网关提供的东西，要子集再手动取消。
- 目录里有 embedding / decision 模型，默认不启用它们，就不会污染客户端的模型列表。

**否决**
| 方案 | 理由 |
|---|---|
| 只在接入页勾选、网关不限制 | 知道模型 id 的客户端仍可绕过；两处选择也容易不一致 |
| 目录里的模型默认全部启用 | embedding / decision 这类模型不该默认出现在聊天客户端里 |

---

## D24 · 成员停用只打标记，不挪出 `members`

**结论**：路由组的成员统一在 `members` 里排序；`disabled_members` 只是一份被跳过的 id 清单。
网关页把成员渲染成可拖动列表（`⠿` 把手 + 固定行高换算落点），每行可停用/启用/删除。

**理由**
- 停用后仍占原位，重新启用回到同一优先级；拖动的目标下标也就是 `members` 的真实下标。
- `members` 的形状没变，已有 `gateway.json` 直接兼容；`group::resolve` 一处跳过即可同时影响网关与接入页。
- 删除时同步清掉停用标记，`sanitize` 再兜底清理陈旧标记，避免脏配置堆积。

**否决**
| 方案 | 理由 |
|---|---|
| 把停用成员移到单独的数组 | 顺序会丢；重新启用只能追加到末尾 |
| 把 `Vec<String>` 改成带 `enabled` 的对象数组 | 要改所有读写点，旧配置文件还得写反序列化兼容层 |
| 只用 ↑↓ 不用拖拽 | 成员多时点很多次，M4 已验证 `PanGesture` 可用 |

---

## D25 · 精测从 TLS 排序升级为「多轮 HTTP TTFB + 抖动 + EMA」

**结论**
1. `net/tls.rs` 在已有握手计时之外记录 HTTP 首字节（`ttfb_ms`），排序不再拿 TLS 握手冒充后端延迟。
2. 每个精测候选跑 `probe_rounds`（默认 3）轮，过半成功才合格；以多数 colo 为准，取 TTFB 中位数 + 极差（抖动）+ EMA 平滑值。
3. 决策分数 `score = ema + jitter/2`；抖动超过 `max_jitter_ms` 直接淘汰，EMA 超过 `max_ttfb_ms` 不合格。
4. 当前 IP 的分数也跨轮做 EMA；`switch_confirm`（默认 2）轮连续判定更优才真正写 hosts，单轮毛刺只记日志。
5. 旧配置的 `max_tls_ms` 通过 serde alias 自动映射到 `max_ttfb_ms`。

**理由**
- 实测同一候选 TCP 都是 60~70ms，但 TTFB 在 208~409ms 之间跳；握手快不代表首字节快，社区优选工具早已从 TCP 转到 HTTP TTFB + 抖动。
- 单次精测会被瞬时拥塞带偏；中位数抗孤立毛刺，EMA 让持续变慢也能被看见，两者互补。
- 抖动折半计入分数，避免「一半 60ms、一半 600ms」的线路靠低均值胜出。
- 实测 64 个精测候选 × 3 轮只多花约 3 秒（总 26.7s），可以接受；代理/TUN 环境下阶段 3 仍会用 `loc` 标记并跳过自动写入。

**否决**
| 方案 | 理由 |
|---|---|
| 加下载测速阶段 | opencode.ai 是 SSE 小包场景，TTFT 与抖动才是瓶颈；下载测速要拉 MB 级数据、拖慢全量扫描且会污染流量计费 |
| 只改排序键、不加多轮 | 单样本噪声会让防抖形同虚设 |
| 用 P90 代替 EMA | P90 需要更多样本才稳定；3 轮下 EMA + 中位数更实用 |
| 保留 `max_tls_ms` 字段名 | 语义已变，继续叫 TLS 会让设置页和日志误导；alias 已覆盖老配置 |

---

## D26 · 提权链路全程不闪控制台窗口

**结论**
1. `src/hosts/elevate.rs` 里 `schtasks /Query` 与 `/Run` 加 `CREATE_NO_WINDOW`。
2. `src/bin/apply-hosts.rs` 声明 `windows_subsystem = "windows"`，计划任务拉起它时不再开控制台；`ipconfig /flushdns` 同样加 `CREATE_NO_WINDOW`。
3. 帮助程序不靠 stdout 传结果，全部写 `result.json`，所以改成 GUI 子系统不影响链路。

**理由**
- 原来写一次 hosts 会闪 2–3 个黑框：`schtasks`（主进程拉起）、helper 自身（控制台exe）、`ipconfig /flushdns`。这不是 UAC，也不是失败。
- 用户会误以为出错；托盘工具应该静默完成。
- 旧任务 XML 指向固定路径 `%LOCALAPPDATA%\opencode-fastip\bin\apply-hosts.exe`，覆盖该文件即可生效，不需要重新 UAC 注册。

**否决**
| 方案 | 理由 |
|---|---|
| 任务 XML 里加 `Hidden` | 那只控制任务本身在计划任务程序里是否显示，不控制子进程控制台 |
| 让整个托盘应用提权 | 每次开机弹 UAC，违背 D3 的计划任务方案 |
| 去掉 flushdns | 会让 hosts 改动在部分程序里迟迟不生效 |

---

## D27 · 多入口原样转发：调用方选格式，网关不猜协议

**结论**
1. 网关暴露三个入口：`POST /v1/chat/completions`、`POST /v1/responses`、
   `POST /v1/messages`；分别对应上游 `chat-completions` / `responses` / `messages`。
2. 请求体原样转发，只替换 `model` 为组内成员 id；**不做** `messages ↔ input`
   之类的转换，响应/SSE 也不转换。
3. 组内成员按「入口是否支持」过滤：不支持该协议的成员退出本轮；单模型若不支持
   该入口直接 400，并列出它可用的入口。
4. `protocol_priority` 只用于 `/v1/models` 的 `api` 展示，不再决定转发路径；
   UI 已改名为「目录首选协议」。
5. `/v1/models` 每项加 `native_endpoints`：单模型是它自己支持的入口，组是
   「任一成员支持」的入口，方便客户端选对格式。

**理由**
- Magpie：`endpointOf = {Chat: /v1/chat/completions, Responses: /v1/responses,
  Anthropic: /v1/messages}`，原生端点按原样转发；组按共同协议决定入口。
- CLIProxyAPI：`/v1/chat/completions`、`/v1/messages`、`/v1/responses` 分属不同 handler。
- 之前按 `best_api` 猜协议会把 chat body 发到 `/responses`，上游要求 `input`，
  免费组因此 400。让调用方显式选格式即可根除，且不需要实现无法验证的转换器。
- 不做转换意味着一个组的不同成员可能落在不同入口上（例如免费组里 chat 模型走
  `/v1/chat/completions`，responses 模型走 `/v1/responses`），这比偷偷改写请求更安全。

**否决**
| 方案 | 理由 |
|---|---|
| 入口固定为 chat，组内自动翻译到 responses/messages | 要改请求体、工具调用、SSE 事件与错误映射，无法验证正确性 |
| 入口固定为 chat，遇到非 chat 模型就报错 | 用户手上明明有 responses 模型却调用不了 |
| 组只取所有成员的协议交集 | 混合协议的免费组会一个入口都没有；按入口过滤更实用 |
| 保留 `best_api` 决定转发 | 正是 400 的根因 |

---

## D28 · 延迟探测分三层：trace 全量 → `/models` 前 5 → 免费模型校验 1 个

**结论**
1. 全量候选继续用 `/cdn-cgi/trace` 做 TCP/TLS/TTFB/colo/抖动测量。
2. 前 `api_top_k`（默认 5）名额外跑 `GET /inference/go/v1/models`，带 gateway.json 里的
   `upstream_key`，每候选 2 轮取中位数；**403 等区域限制也照记 TTFB**，只打标记。
3. 前 `api_top_k` 名还各跑一次 `api_probe_model`（默认 `subq-savant-1.4-free`）
   最小 chat 请求；403 同样照记 TTFB，只打标记。
4. 统一排序分 `rank_ms = 网络 30% + /models 30% + chat 40%`。网络层用
   `EMA(TTFB) + 抖动/2`（TCP/TLS 已包含在 TTFB 里，不重复计分）；未进入前 N 名的
   候选用网络层同值填补，不额外惩罚。`colo` 优先级仍是第一关键字。
5. 候选表、决策器、手动应用、当前绑定的跨轮比较全部使用同一 `rank_ms`；
   `score_ms` 保留为 TTFB 门槛/线路劣化判断用。
6. 优选页在检测时显示：阶段、当前 IP、已完成/总数、进度条、最近一次耗时/失败原因。

**理由**
- 实测 chat 的 TTFB 被模型排队和 reasoning 主导：`iceman` 约 3.0s、`subq` 约 1.2s，
  而 `/models` 约 0.49s、trace 约 0.29s。所以 chat 只给前 5 名测，且权重设得比
  trace 高但不至于完全压倒网络层。
- `/models` 走真实上游路径和鉴权，能发现 trace 正常但 origin 回源慢的线路。
- 区域 403 是出口国家判断，换 Cloudflare 边缘 IP 解决不了；本项目只把它当标记，
  不为延迟排序淘汰候选。区域受限模型由网关侧代理配置解决。
- 检测耗时可能到十几秒，没有进度会让用户以为卡死。

**否决**
| 方案 | 理由 |
|---|---|
| 全量候选都跑 chat 探测 | 速率限制 + 模型波动 + 推理耗时；只对前 5 名跑，兼顾统一口径与成本 |
| chat 结果只展示不排序 | 用户要求统一口径，最终优选也要按真实端到端延迟选 |
| 只靠 trace，不碰上游 API | 看不到 origin 回源与鉴权路径的延迟 |
| 把 403 当失败淘汰 | 用户明确说区域限制后续走代理，不该干扰 IP 排序 |
| 在探测线程里直接操作 UI 控件 | 状态统一走 `AppState` 信号，跨线程只写 `Signal` |

---

## D29 · 概览页路由舞台：真实事件驱动，agent 由 User-Agent 识别

**结论**
1. 网关在 `completion()` 里留痕到最近 64 条 `RouteEvent`：agent、session、请求的
   组/模型、选路策略、有序成员、每次尝试的状态与耗时、最终模型。
   UI 每 tick 拉一次增量（只在概览页 + 网关运行时），事件不阻塞请求路径。
2. `agent::identify` 只看 `User-Agent`（`originator` 优先），先匹配内置 agent 表，
   再排除 HTTP 库/SDK（curl、node、python-httpx、openai…）；库后面若跟着真正的
   app 名就取那个，否则归为 `other`。**不猜测**，不把 UA 原文当身份。
3. 概览舞台按 agent 分行：最多 3 个来源，每个一条自己的贝塞尔线，包点用该 agent
   的主题色（id 稳定哈希到 primary/chart-1/4/2），同一 agent 永远同色。
4. 飞行包固定 3 个槽位，不重建画布：0–0.45 去网关；成功 0.45–0.95 去上游（实心点），
   失败先由成员空心环退回网关，改试过下一个再飞一次。hub 收到新事件脉冲一圈。
5. 请求失败时状态行转 `destructive`；成员节点行按「未试 / 失败(红,状态码) / 成功(绿)」
   上色，最终回答的成员用强调色描边 + 淡底。
6. 减少动效（应用开关或系统设置）时全部停飞：包停在终点、脉冲不播，信息仍由文字与
   成员节点给出。

**理由**
- Magpie 的 Routing 舞台是这个功能的信息密度上限：谁发的、走的哪个组、试了谁、
  最后谁答的，都能一眼看到。我们已经有完整的决策链，只缺把 `User-Agent` 变成身份。
- `AgentOf` 式的库名表是必要的：没有它，curl / python-httpx / OpenAI SDK 会各自
  冒充一个 agent，舞台上全是噪音。
- 事件用环形队列 + 固定动画槽位，而不是每个请求建一个动画对象：canvas 闭包一旦
  随场景结构变化就会重建，代价远高于改参数。

**否决**
| 方案 | 理由 |
|---|---|
| 按请求动态创建飞行包 | nsh 的 canvas 闭包里动画节点必须固定，动态结构等于每帧重建 |
| 用 UA 原文当节点名 | 又长又乱，且同一客户端的版本号会分裂成多个来源 |
| 只显示"最近一次请求" | 并发时看不出是哪个 agent 在发，也看不出重试 |
| 把事件推给 UI（channel/回调） | UI 已有每秒 tick，拉增量更简单且天然只在可见时工作 |

---

## D30 · Windows 视觉规范对齐 Fluent 2（导航保持顶部）

**结论**
1. 界面语言采用 Fluent 2（WinUI 3），继续用 NSH + 纯 Rust，不迁到 WinUI / Electron。
2. 主题以 Fluent 语义 token 为基准（`FLUENT_THEME`），映射到 nsh 的 shadcn token；
   圆角分级：控件 4、卡片/浮层 8；字体 Segoe UI Variable（Text / Display）。
3. **导航栏固定在顶部**，不改成左侧 NavigationView、不折叠成菜单；
   只按 Fluent 的 top 摆放模式调外观：项高 40、字号 14、指示条 2px。
4. 动效取 Fluent Motion 的时长（250 / 150 / 300 / 100ms），曲线因 nsh 只提供
   命名缓动而取最接近的枚举（标准用 `EaseOut`，重排用 `EaseInEaseOut`）。
5. 间距按 4px 栅格。

**理由**
- 这是 Windows 上唯一的桌面目标，用户对系统原生控件有肌肉记忆；Fluent 让托盘
  工具"不显眼"，而不显眼正是这类工具的需求。
- 控件本来就是 nsh 原生自绘，主题只是一层 token，不需要换框架。
- 导航在顶部是现有信息架构的核心（六页单窗口切换），Fluent 官方也支持
  NavigationView 的 top 摆放，因此位置不动、只对齐样式。

**否决**
| 方案 | 理由 |
|---|---|
| Material 3 | Windows 上像安卓应用，与系统割裂 |
| 自创皮肤 | 维护成本高，且没有原生感 |
| 把导航改成左侧栏 | 440px 宽的窗口里左侧栏会挤占内容；用户明确要求保持顶部 |
| 换成 WinUI 3 | 现有 UI、状态与网关都在 NSH/Rust 里，迁移成本远超收益 |

---

## D31 · 提权 helper 的信任边界加固（不强调整体提权）

**结论**
1. `apply-hosts.exe` 安装到 `%ProgramFiles%\opencode-fastip`，目录 ACL 只给
   Administrators/SYSTEM 写权限，Users 只读/执行；计划任务不再执行用户可写目录里的 exe。
2. helper 的域名策略固定为 `opencode.ai` 及其子域，**不接受请求自带的允许列表**；
   `allowed_domains` 字段从 `Pending` 移除。
3. 备份/锁/结果目录由计划任务通过 `--work-dir` / `--result` 固定传入
   `%ProgramData%\opencode-fastip`；`Pending.backup_dir` 移除，请求方不能指定提权进程的写入路径。
4. `task_status()` 查询任务 XML，旧版任务（无 `--work-dir`）显示为 `Outdated`，
   提示重新跑一次 bootstrap，避免继续使用旧的不安全路径。
5. UI 的“添加域名”与 `Config::sanitize()` 都限制在固定策略内；不在策略内的配置会被修正。
6. 设置页增加“注册/修复”，通过 UAC 拉起 Program Files 里的 bootstrap 脚本；
   不再要求用户手工去找用户可写目录里的脚本。

**理由**
- 原方案把 helper 放在 `%LOCALAPPDATA%\opencode-fastip\bin`，计划任务固定执行该路径。
  任何当前用户进程都能替换 exe，再 `schtasks /Run` 获得最高权限进程；这等于绕过 UAC。
- `pending.json` 是用户可写文件，原实现还让请求自带 `allowed_domains`，空列表直接放行；
  这会让提权 helper 变成“任意域名写 hosts”的代理。
- 备份/锁目录来自 `pending.backup_dir`，也让提权进程的写入路径可被请求控制。
- 整体管理员运行能省掉 helper，但会让常驻网关、探测和 UI 全部进入管理员进程，
  并把开机自启变成每次 UAC；对托盘工具不划算（见上一轮评估）。

**否决**
| 方案 | 理由 |
|---|---|
| 整个应用 `requireAdministrator` | 每次登录/启动 UAC；网关等大攻击面全部提权 |
| helper 继续放 `%LOCALAPPDATA%` | 用户可替换 exe，计划任务等于免 UAC 的管理员执行入口 |
| 请求里自带域名白名单 | 白名单由请求方控制，无法形成安全边界 |
| 允许任意域名 | 本工具只需要 `opencode.ai`；任意域名会把提权 helper 变成通用 hosts 写入器 |
| 每次应用弹 UAC | 自动应用每 N 分钟一次，体验不可接受 |

---

## D32 · 接入页列出全部模型，勾选即启用

**结论**
1. 接入页的模型清单不再只列网关已启用的条目：所有路由组（含停用）与
   `catalog.json` 里的所有模型都列出来，并标出网关当前是否启用。
2. 勾选一个未启用的条目时，先把它加进网关：组置 `enabled=true`，直连模型
   加入 `enabled_models`，再为当前客户端勾上它，避免写进一个会 404 的模型。
3. 取消勾选只从当前客户端的 `integration.json` 移除，不改网关启用状态；
   pi / opencode 仍可各自保留不同的子集。
4. 真正写进客户端的模型仍由 `gateway_models()` 按网关启用集合过滤；
   `integration.json` 里残留的停用项不会被写出去。

**理由**
- 用户想看到的是「这里能选哪些模型」，而不是「网关碰巧启用了哪些」；
  不用在网关页和接入页之间来回切换。
- 与 D23 不冲突：对下游提供什么仍由 `gateway.json` 决定，接入页只是
  提供了修改它的快捷方式。
- 取消勾选只影响当前客户端，保留两个目标各自的勾选差异；要彻底停用
  某个模型仍在网关页操作。

**否决**
| 方案 | 理由 |
|---|---|
| 保持只列网关已启用项，另加「启用模型」弹窗 | 多一次弹窗；用户明确要求直接列出全部 |
| 取消勾选时同时从网关移除 | 会连带影响另一个客户端，破坏各自的子集 |
| 目录模型默认全部启用 | embedding / decision 模型会污染客户端列表（同 D23） |

---

## D33 · 网关配置热更新（监听地址与总开关除外）

**结论**
1. 网关启动后 `GatewayState` 会发布到全局槽；UI 保存 `gateway.json` 时通过
   `gateway::apply_config()` 直接替换运行中的 `config`，下一个请求按新配置选路。
2. 立即生效的字段：路由组/成员顺序/启用状态、`routing`、`enabled_models`、
   `proxy` 规则、`catalog_refresh_minutes`。上游 `base`/`key`/代理地址与凭据/超时变化时
   重建 `Upstream`（两个 reqwest Client）并原子替换，不改端口；范围与例外因每个请求重读配置，
   无需重建。代理支持 `http(s)://` 与 `socks5(h)://`，账号密码可用独立字段或写进 URL。
3. 已绑定的 `listen` 与进程生命周期总开关 `enabled` 无法原地切换：`update_config`
   返回提示并保留运行时旧值，UI 日志显示“需重启应用生效”。
4. 请求开始时 clone 一份配置与上游 client，单次请求内保持一致；正在进行的
   流式响应不受热更新影响。
5. 重建上游 client 失败（如代理 URL 非法）时整次热更新放弃，旧配置继续服务，
   UI 记录错误，文件里的新配置等下次保存或重启再应用。

**理由**
- 拖完成员顺序、改完白名单还要重启应用，体验太差；配置本身是纯数据，
  替换锁里的值就能生效。
- 端口绑定和监听循环不能原地改，划为重启项比做复杂的停/起状态机更稳。

**否决**
| 方案 | 理由 |
|---|---|
| 保存后重启整个应用 | 中断流式请求，且用户没有预期 |
| 监听 `gateway.json` 自动 reload | 多一个线程和去抖；UI 保存路径已经知道新配置，直接推送更简单 |
| 热更新时连 `listen` 一起换 | 需要重建 listener 与 axum 服务，收益低、状态复杂 |

---

## D34 · responses ↔ messages 经 chat 中转两跳互转

**结论**
1. chat 与另两种协议的四条直译路径补齐之后，responses ↔ messages 不另写直译器，
   改经 chat-completions 做中转枢纽：请求串联 `responses_to_chat → chat_to_messages`
   （反向同理），非流式响应串联对应的响应转换函数，SSE 用两段 `SseState` 串联
   （第一跳状态机在本机、第二跳在 `hop2` 槽里）。
2. `can_translate` 扩到全部六对后，`pick_upstream_protocol` 与 `/v1/models` 的端点
   列表随之把跨协议成员算作可用：Responses 入口能命中只支持 messages 的模型，
   反之亦然，不再按入口协议一刀切过滤。
3. `finish_sse` 的两跳收尾有固定顺序：先让第一跳把残余事件与终止信号（如 `[DONE]`）
   冲出来，再喂进第二跳，最后第二跳自己收尾；顺序反了会丢终态或重复发。
4. 代价是叠加两跳的有损映射：reasoning/thinking 等字段在某一跳被丢弃，
   usage 靠中间的 chat chunk 传递（messages 的 input_tokens 经 `message_start`
   在第一跳状态机里暂存，`message_delta` 带出）。形状与事件语义最终一致。

**理由**
- 四条直译路径已经覆盖各自字段映射的难处；枢纽方案只需串联，边际成本最低，
  新增字段映射只改一处、六对全受益。
- SSE 两段状态机串联是机械拼接，第一跳的终止信号（`[DONE]` / 完成事件）天然
  就是第二跳的输入事件，不需要新发明对齐规则。

**否决**
| 方案 | 理由 |
|---|---|
| 为 responses ↔ messages 各写一套直译状态机 | 与 chat 路径重复实现同一批字段映射，长期容易漂移 |
| 继续不支持、按入口协议过滤成员 | 混合组里 Responses 客户端用不了 messages-only 模型，反之亦然，用户侧只看到莫名其妙的「没有可用模型」 |

---

## D35 · 网关优先：自动优选默认关、启动不检测

**结论**
1. 应用重心是随托盘启动常驻的本地网关；hosts 优选改为默认手动：
   新增配置开关 `auto_probe`（默认 `false`，优选页「检测」组第一行「自动优选」）。
2. 开关关着时三处调度全部停摆：启动不排首次检测（`initial_next_probe_at` 给哨兵值），
   `tick` 的到点触发跳过，探测/应用完成后 `schedule_next` 只停摆不重排。
   手动「检测」仍可跑一轮，守护模式照常决定结果是否自动应用。
3. 开关从关到开时保存路径立刻补排：1 秒后跑首轮，之后恢复周期调度；
   从开到关立即停摆。旧配置无此字段时按 `serde(default)` 取关闭值，升级后行为即变安静。
4. tab 顺序：概览 → 网关 → 接入 → 优选 → 日志 → 设置。概览是应用首页
   （路由动画 / 当前生效 / 快捷动作）放第一并作默认落地页；网关优先体现在
   紧随其后（原顺序在接入之后）和上面启动不跑探测的行为上。

**理由**
- 启动 5 秒后自动探测、接着可能自动改 hosts，对以网关为日常路径的产品是意外副作用；
  探测要扫 762 个 IP、耗流量和 CPU，还和网关冷启动拉目录抢资源。
- 只关「首次检测」保留周期调度的话，半小时后仍会突然自动写 hosts，和「默认不自动更新 hosts」矛盾，所以开关管的是整条自动调度。

**否决**
| 方案 | 理由 |
|---|---|
| 只关启动首测，保留周期检测 | 守护模式下到点仍自动改 hosts，默认行为依然不「安静」 |
| 开关放设置页 | 检测策略（周期/守护/确认）本来就集中在优选页，决策开关和执行开关分家更难理解 |
| 网关放第一、挤掉概览首页 | 概览是首页，落地页和第一 tab 都该是它；网关优先用第二位序 + 启动行为已经足够表达 |

---

## D36 · `free-cheap` 只留免费成员，不免费的不进组兜底

**结论**
1. `Routing::FreeCheap`（默认 `free` 组的策略，界面名「仅免费」）的语义从
   「免费先用、其余按价格垫底」改为：目录里已知的付费成员直接剔除，
   只用免费模型；免费成员之间按价格排序（同为 0 时保持配置顺序）。
2. 目录里查不到的未知成员仍保留并垫底，好让尝试能拿到上游的明确报错，
   不在这里静默变成空组。
3. 默认 `free` 组的成员本来就是 `free:*` 模式（展开只认免费模型），
   所以默认配置行为不变；这条堵的是显式写进组里的付费成员
   （含上游改收费后仍留在组里的旧成员）被当成兜底花钱。

**理由**
- 这个分组的用途就是「只用免费模型」：付费兜底意味着免费成员全挂时
  静默开始烧订阅额度，与组名和用户预期不符。

**否决**
| 方案 | 理由 |
|---|---|
| 保持付费成员垫底兜底 | 免费成员不可用时静默花钱，用户很难察觉 |
| 只在默认 `free` 组 id 上特判 | 策略语义应对所有用 `free-cheap` 的组一致，特判组名不可扩展 |
