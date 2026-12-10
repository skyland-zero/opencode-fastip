# opencode-fastip 设计方案

> Windows 桌面小工具：常驻托盘，定期探测 Cloudflare 边缘 IP，按"指定机房 + 最低延迟"
> 自动改写 hosts，让 `opencode.ai` 走最优 PoP。
>
> 技术栈：**Native Shell (nsh 0.9.0) + 纯 Rust**，不使用 TSX / QuickJS。

版本 2.0 · 2026-12-09 · 状态：待评审

---

## 1. 目标

| # | 需求 | 验收标准 |
|---|---|---|
| G1 | 开机自启 | 登录后托盘出现图标，无 UAC 弹窗 |
| G2 | 定时检测 | 可选 10 / 30 / 60 / 自定义；唤醒后补测 |
| G3 | 自动更新最优 IP | 仅在明显更优时切换，切换后 hosts 生效 |
| G4 | 选择机房 | 可拖动排序 + 勾选（SIN / NRT / HKG / TPE / ICN / LAX …） |
| G5 | 自动 + 手动 | 定时自动跑；也能随时手动"检测"与"应用" |
| G6 | 可观测 | 状态页展示当前 IP、colo、RTT、上次/下次时机；日志页可追溯 |

**非目标**：通用代理 / VPN；绕过企业策略；跨平台（代码保持可移植，先只做 Windows）。

---

## 2. 技术选型

| 层 | 选择 | 理由 |
|---|---|---|
| 框架 | NSH Rust 应用（`nsh.json` `"rust": "."` `"root": "App"`） | 原生代码，无沙箱限制；`cargo run` 可直接调试 |
| UI | `nsh-core` 元素 + `nsh-base` 组件 | 系统原生控件，自动跟随暗色 |
| 常驻 | `set_tray` + `set_quit_mode("explicit")` | 关窗不退，托盘唤出 |
| 自启 | `launch_at_login()` / `set_launch_at_login()` | NSH 原生登录项，无需自己写 Run 键 |
| TCP 探测 | `std::net::TcpStream::connect_timeout` | 零依赖，超时精确 |
| TLS 探测 | `rustls` + `webpki-roots` | 自己计握手耗时；可钉 IP + 指定 SNI |
| HTTP | 手写 `GET /cdn-cgi/trace` | 只要状态码与几百字节正文 |
| 并发 | 32 个 `std::thread` 固定池 + `mpsc` | 够快，不打满出口 |
| 定时 | `set_interval` / `set_timeout` / `timer`（prelude 原生） | **实测可用**，基于 tokio；不需自建线程 |
| 跳线程 | `blocking()` + `run_on_main_thread()` | worker 回到 UI 线程的安全通道 |
| 配置 | `serde` + `serde_json`，写临时文件再 rename | 原子写，断电不损坏 |
| 提权 | 独立 bin `apply-hosts.exe` + 一次性注册的计划任务 | `--apply-hosts` 单二进制方案已否决（见 §5.1） |
| 测试 | `cargo test`（纯逻辑）+ `nsh-testing::Headless`（UI 流程） | 官方 `examples/tasks-rs` 已验证此路径 |

### 不需要能力声明
TSX 应用跑在 QuickJS 沙箱，`process` / `fs` 要逐项授权。Rust 是编译进应用的本地代码
（文档：*runs with the app's trust*），**`nsh.json` 不写 `capabilities`**。

---

## 3. 架构

```
┌──────────────────── opencode-fastip.exe（普通权限，托盘常驻）─────────────────────┐
│                                                                                  │
│  ┌──────────┐   ┌────────────┐   ┌───────────────┐   ┌──────────────────┐        │
│  │ ui/      │   │ app/       │   │ probe/        │   │ decide/          │        │
│  │ 状态页    │◄─►│ scheduler  │──►│ 32 线程池      │──►│ 机房优先级        │        │
│  │ 设置页    │   │ tray       │   │ ①TCP ②TLS ③HTTP│   │ 阈值/防抖/降级    │        │
│  │ 日志页    │   │ state      │   └───────────────┘   └────────┬─────────┘        │
│  └──────────┘   └────────────┘                                │                  │
│        ▲              ▲                                       ▼                  │
│   ┌────┴────┐   ┌─────┴──────┐                        ┌────────────────┐          │
│   │ config/ │   │ log/       │                        │ hosts/apply    │          │
│   │ 读写原子  │   │ 环形 jsonl │                        │ 写 pending.json│          │
│   └─────────┘   └────────────┘                        │ 触发计划任务    │          │
│                                                        │ 轮询 result.json│         │
│                                                        └───────┬────────┘          │
└────────────────────────────────────────────────────────────────┼─────────────────┘
                                                                  │ schtasks /Run
              ┌───────────────────────────────────────────────────▼──────────────┐
              │ 计划任务 opencode-fastip\ApplyHosts  (RunLevel = Highest)        │
              │ → opencode-fastip.exe --apply-hosts <pending.json>              │
              │   · 校验 pending（IP/域名白名单/行格式）                          │
              │   · 原子替换 hosts 自有块（保留其它行）                           │
              │   · ipconfig /flushdns                                          │
              │   · 写 result.json {ok, ts, entries, code, stderr}              │
              └─────────────────────────────────────────────────────────────────┘
```

### 线程模型

```
主线程（UI / 引擎）      worker 池（32）            调度线程（1）
  ├ 读信号渲染            ├ TCP connect_timeout      ├ recv_timeout(interval)
  ├ 收 channel 结果       ├ rustls 握手              ├ 收到 Wake 立即跑
  ├ effect 更新状态       └ HTTP GET trace           └ Paused 时挂起
  └ 决定是否调 apply  ──────────────────────────────────► 写 pending + schtasks
```

UI 线程不碰网络、不碰磁盘；worker 不碰信号，全部经 channel 回主线程。

---

## 4. 探测流水线

```
Stage 0  候选生成    Cloudflare 15 个 ips-v4 段，每 /24 取一个代表 → 762 个
Stage 1  粗筛        TcpStream::connect_timeout(ip:443, 800ms)，32 并发
                    → 取 RTT 最小前 40 个（约 10–20 s）
Stage 2  精测        对前 40 个并发跑 TLS + HTTP，一次拿齐：
                    http_code / connect_ms / tls_ms / colo
Stage 3  合格        http_code == 200 且 colo ∈ 允许集合
Stage 4  聚合        每个候选 ≥2 个有效样本，取中位数（抗瞬时抖动）
```

> **为什么两段式**：762 个候选全跑 TLS 要 2–3 分钟。TCP 握手只有 1 个 RTT，筛掉 95% 足够。
> **为什么必须读 colo**：同属 Cloudflare 的 IP，`172.64.153.71` 落 SIN 66ms、
> `104.18.11.66` 落 LAX 320ms，只看延迟会选错。

### 探针实现细节

```rust
// TCP
let t0 = Instant::now();
let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(800))?;
let connect_ms = t0.elapsed();

// TLS（rustls，DNS 解析仍用真实域名，socket 连的是钉住的 IP）
let t0 = Instant::now();
let mut conn = rustls::ClientConnection::new(cfg, ServerName::try_from("opencode.ai")?)?;
let mut tls = StreamOwned::new(conn, s);
let tls_ms = t0.elapsed();

// HTTP（注意：akamai/cloudflare 需要 Host 头）
tls.write_all(b"GET /cdn-cgi/trace HTTP/1.1\r\nHost: opencode.ai\r\nConnection: close\r\n\r\n")?;
```

---

## 5. 关键机制

### 5.1 提权落盘：独立 helper exe + 计划任务

**问题**：写 `C:\Windows\System32\drivers\etc\hosts` 需要管理员；托盘应用不能整体提权（每次开机 UAC）。

**方案**（M0 实测修正版）：

```
opencode-fastip.exe          → 托盘常驻（NSH release runner，普通权限）
apply-hosts.exe <pending>    → 提权执行：读 P，改 hosts，写结果，退出（纯 std）
```

**为什么不是“同一二进制加 `--apply-hosts` 参数”**：M0 spike #4 实测 —— `nsh package`
产出的是 NSH 的 release runner，把 root 组件编译进去，**`src/main.rs` 在打包产物里不执行**，
argv 分支无效。`cargo run` 的调试 exe 能读到 argv，但发布形态不行。

计划任务只注册一次（一次 UAC），之后普通权限触发：

```
任务名  opencode-fastip\ApplyHosts      RunLevel = HighestAvailable
动作    "%ProgramFiles%\opencode-fastip\apply-hosts.exe"
        "<dataDir>\pending.json" --result "%ProgramData%\opencode-fastip\result.json"
        --work-dir "%ProgramData%\opencode-fastip"
```

helper 与备份目录都放在管理员-only 目录；helper 只允许 `opencode.ai` 及子域，
请求方不能自带白名单或指定写入路径（D31）。

打包需多一步（`nsh package` 不包含额外 bin）：

```powershell
cargo build --release --bin apply-hosts
nsh package --target windows
# 已有 .iss 的 [Files] Source: "opencode-fastip\*" 会带上它
Copy-Item target\release\apply-hosts.exe .nsh\out\opencode-fastip\ -Force
ISCC.exe .nsh\out\opencode-fastip.iss
```

| 收益 | 说明 |
|---|---|
| 单一真相源 | hosts 块解析/合并就在 `crates/hosts-core`，GUI 与 helper 共用 |
| 可测 | `cargo test -p hosts-core` 秒级跑完 |
| 小体积 | helper 只依赖 std，不链接 nsh-core（20 MB + tokio） |
| 无依赖 | 不踩 PowerShell 执行策略 / BOM / 中文编码的坑 |

**被否决的方案**

| 备选 | 否决理由 |
|---|---|
| 应用整体 requireAdministrator | 每次开机 UAC；per-user 安装也装不了 |
| Windows 服务 | 可行但重，调试链长 |
| 直接 `fs::write` hosts | 非提权必失败 |
| 每次弹 UAC 确认 | 10 分钟一次，不可接受 |
| `apply-hosts.ps1` | 实测踩到 UTF-8 BOM 编码坑；且逻辑要在两处维护 |
| 同一 exe + `--apply-hosts` | **M0 实测否决**：打包产物的 argv 不到达应用代码 |

**`--apply-hosts` 的安全要求**
1. 全局 mutex 单实例，防并发写坏
2. 校验每行 `^(\d{1,3}\.){3}\d{1,3}\s+[a-z0-9.-]+$`，域名固定为 `opencode.ai` 及子域
3. 只替换 `# >>> opencode-fastip >>>` … `# <<< opencode-fastip <<<` 之间的块
4. 写同目录临时文件 → `rename`（原子）
5. 保留最近 5 份带时间戳的 `.bak`
6. 任一步失败即回滚并写 `{ok:false, code, stderr}`
7. 完成后 `ipconfig /flushdns`
8. helper、备份/锁目录都在管理员-only 位置；请求不能指定路径

### 5.2 选优算法（防抖是重点）

```rust
fn decide(current: Option<&Sample>, pool: &[Sample], cfg: &Config) -> Decision {
    // 1. 按机房优先级过滤 + 可达性门槛
    let allowed: Vec<_> = pool.iter()
        .filter(|s| cfg.colos.is_empty() || cfg.colos.contains(&s.colo))
        .filter(|s| s.tls_ms <= cfg.max_tls_ms)
        .collect();
    if allowed.is_empty() { return Decision::Keep(Reason::NoCandidate); }

    // 2. 排序：机房优先级 → TLS 中位
    let best = allowed.iter().min_by_key(|s| (rank(&s.colo, &cfg.colos), s.tls_ms))?;

    // 3. 无机房可用 / 当前机房不在允许集合 → 直接切
    let Some(cur) = current else { return Decision::Apply(best) };
    if !cfg.colos.is_empty() && !cfg.colos.contains(&cur.colo) {
        return Decision::Apply(best);
    }

    // 4. 防抖：显著更优才切（默认 15% 且 ≥12ms）
    let gain = (cur.tls_ms - best.tls_ms) as f64 / cur.tls_ms as f64;
    if gain >= cfg.switch_ratio && cur.tls_ms - best.tls_ms >= cfg.switch_min_ms {
        return Decision::Apply(best);
    }

    // 5. 当前值连续劣化 → 强制切
    if cur.tls_ms > cfg.degrade_ms && cfg.consecutive_bad >= 2 {
        return Decision::Apply(best);
    }

    Decision::Keep(Reason::NotSignificant)
}
```

**额外约束**
- 候选必须 ≥2 个有效样本（实测见过 65ms ↔ 1454ms 的运营商瞬时抖动）
- 两次实际写入间隔 ≥ `min_switch_interval`（默认 30 分钟）
- 首选机房全不可达时降级到下一个，并在 UI 标注 `已降级`

### 5.3 自启

```rust
let open = launch_at_login().await;              // 读真实状态
set_launch_at_login(enabled).await?;             // 仅在用户拨开关时写
```

启动时不写（尊重用户在系统设置里的改动）。注意 NSH 登录项的 **260 字符路径上限**。

---

## 6. 数据模型

```rust
struct Sample {
    ip: String,
    colo: String,       // "SIN"
    tcp_ms: u32,
    tls_ms: u32,
    samples: u8,        // 本轮有效样本数
}

struct Binding {                 // 当前生效
    ip: String,
    colo: String,
    tcp_ms: u32,
    tls_ms: u32,
    applied_at: SystemTime,
    source: BindingSource,       // Auto / Manual / Pinned / Fallback
}

enum Decision { Apply(Sample), Keep(Reason) }
enum Reason { NoCandidate, NotSignificant, Throttled }

struct Pending {                 // 写给提权模式
    entries: Vec<(String, String)>,   // (ip, domain)
    backup_to: PathBuf,
    request_id: String,
}

struct ApplyResult {
    ok: bool,
    request_id: String,
    code: Option<String>,
    applied: Vec<(String, String)>,
    stderr: String,
}
```

---

## 7. 配置

`%LOCALAPPDATA%\opencode-fastip\config.json`

**为什么不用 `data_dir()`**：M0 实测 — 打包产物正确返回
`%APPDATA%\Roaming\com.skyland.opencodefastip`，但 `cargo run` 下返 `...\Roaming\default`（id 未生效）。
计划任务要读 `pending.json`，路径必须在两种情况下都**可预测**，因此自算路径。

```jsonc
{
  "version": 1,
  "enabled": true,
  "probe_domain": "opencode.ai",              // 用哪个域问 colo
  "hosts_entries": ["opencode.ai", "www.opencode.ai", "api.opencode.ai"],
  "interval_minutes": 30,
  "guard_mode": true,                         // 自动应用
  "colos": ["SIN", "NRT", "HKG", "TPE", "ICN"],   // 有序 = 优先级
  "custom_ranges": [],                        // 空 = 用内置 15 段
  "custom_ips": [],
  "coarse_timeout_ms": 800,
  "coarse_concurrency": 32,
  "fine_top_k": 40,
  "max_tls_ms": 400,
  "switch_ratio": 0.15,
  "switch_min_ms": 12,
  "degrade_ms": 800,
  "min_switch_interval_minutes": 30,
  "confirm_before_apply": true,               // 每次应用都确认
  "launch_at_login": false,
  "log_keep_days": 7
}
```

---

## 8. 状态机

```
     ┌─────────┐  enable=false
     │  Idle   │◄──────────────┐
     └────┬────┘               │
  timer/Wake│                  │
     ┌────▼─────┐  error        │
     │ Probing  ├──────────┐    │
     └────┬─────┘          │    │
   pool ok│                │    │
     ┌────▼─────┐          │    │
     │Deciding  │          │    │
     └────┬─────┘          │    │
  apply?  │ no             │    │
    ┌─────┴──────┐         │    │
    ▼            ▼         │    │
┌────────┐  ┌─────────┐    │    │
│Applying│  │ Waiting │◄───┘    │
└───┬────┘  └─────────┘         │
    │ ok                        │
    └───────────────────────────┘
```

退避：连续失败 n 次 → 间隔 ×2（上限 4×），成功后复位。

---

## 9. 失败与边界

| 场景 | 处理 |
|---|---|
| 提权任务未注册 | 顶栏黄条"需要一次性授权"，点按走注册流程（一次 UAC） |
| hosts 被外部改（如 pi） | 每次写入前重读，按块标记定位；只改自有块，记日志 |
| 断网 / 全候选不可达 | 不切、保留现值；托盘图标转灰；连续失败告警 |
| 首选机房不可达 | 自动降级 + UI 标注（实测 NRT/KIX 当前不可达） |
| 睡眠唤醒 | 读 `wakeCount()`，立即补测 |
| 时钟跳跃 | 全部用 `Instant` 单调计时，不用 wall clock 差值 |
| IPv6 | 不支持：hosts 写 A 记录即屏蔽 AAAA。UI 注明 |
| 打包产物丢 argv | M0 spike；退路 `src/bin/apply-hosts.rs` |
| 托盘/自启在纯 Rust 下无先例 | M0 spike；退路见 §10 |

---

## 10. 里程碑

| M | 内容 | 产出 | 估时 |
|---|---|---|---|
| **M0** | 装 Rust 工具链；`cargo build` 跑通；5 个 spike（§11）；清掉 TSX 脚手架 | 空白托盘窗口 | 1d |
| **M1** | `net/` + `probe/` 流水线；用真实 762 候选验证 | 命令行打印候选表 | 1.5d |
| **M2** | `decide/` + `hosts/`（纯逻辑）+ `cargo test` | 单测全绿 | 1d |
| **M3** | `--apply-hosts` 模式 + 计划任务注册 + 回滚 | hosts 真被改写 | 1d |
| **M4** | UI 三页（状态/设置/日志）+ 拖动排序 + 托盘 | 可交互 | 2d |
| **M5** | 自启 + 定时 + 唤醒补偿 + 日志裁剪 + Toast | 全功能 | 0.5d |
| **M6** | `nsh package --target windows` + Inno 安装包 + 首次注册流程 | setup.exe | 0.5d |

合计约 **7.5 人日**（比 TSX 版多 2 人日：工具链、spike、rustls、UI 全手写 Rust）。

---

## 11. M0 spike 清单

**已全部执行，结果见 [`M0-RESULTS.md`](./M0-RESULTS.md)。**

| # | 验证 | 结果 |
|---|---|---|
| 1 | `cargo build` 通过 | ✅ 4m48s，不需 LLVM |
| 2 | `set_tray` + `set_quit_mode(Explicit)` 常数驻 | ✅ 打包产物也通过 |
| 3 | `launch_at_login` 生效 | ✅ 仅打包产物；`cargo run` 下 `Err(Unavailable)` |
| 4 | `nsh package` 产物保留 argv | ❌ **不成立** → 改用独立 `apply-hosts.exe` |
| 5 | `nsh-testing::Headless` 可用 | ⬜ 推到 M1 |

新发现（已写入 DECISIONS）：
- `set_interval` / `set_timeout` / `timer` 是 prelude 原生 API，无需自建调度线程（D6 修订）
- `blocking()` + `run_on_main_thread()` 是现成的 worker → UI 通道
- `data_dir()` 在开发期返 `default`，发布期返 app id
- `hosts` 逻辑应拆为纯 std crate，供 helper 复用（D2 修订）

---

## 12. 风险

| 风险 | 影响 | 缓解 |
|---|---|---|
| 纯 Rust 托盘无官方示例 | 核心需求不成立 | M0 spike #2 优先做 |
| 首次 `cargo build` 10–30 min | 开发节奏 | 先预热；用 `huacnlee/cargo` 共享 target |
| `rustls` 后端 Windows 编译依赖 | 构建失败 | 换 curl 子进程，仅替换 `net/tls.rs` |
| 计划任务被安全软件拦 | 写入链路断 | 手动提权按钮 + 可粘贴命令 |
| 频繁切换导致缓存失效 | 体验抖 | 30 分钟节流 + 15% 门槛 |
| CF 某些 IP 不服务该 zone | 精测 403 | Stage 3 用 `http_code==200` 过滤 |

---

## 13. 相关工作

| 文件 | 说明 |
|---|---|
| `docs/STRUCTURE.md` | 目录结构与模块职责 |
| `docs/UI.md` | UI 框线、交互、状态变体 |
| `docs/DECISIONS.md` | 已定决策与理由 |
| `scripts/install-nsh.ps1` | 本机安装 nsh（镜像分段下载 + SHA256） |

排障兜底脚本（本次会话产物，不进产品）：

| 文件 | 作用 |
|---|---|
| `%USERPROFILE%\cfscan.ps1` | 全量扫描 + colo 探测原型 |
| `%USERPROFILE%\cfstab.ps1` | 候选 IP 多轮稳定性复测 |
