# opencode-fastip

本地 LLM 网关（OpenCode Go 订阅的多协议路由）+ Cloudflare 边缘 IP 优选工具：网关随托盘启动常驻；IP 优选默认手动，开启「自动优选」后才定期探测并把 `opencode.ai` 钉到延迟最低的机房节点上（见 [D35](docs/DECISIONS.md#d35--网关优先自动优选默认关、启动不检测)）。

**技术栈**：[Native Shell](https://nsh.dev) 0.9.0 + 纯 Rust（无 TSX / 无 QuickJS）· Windows

---

## 它解决什么问题

`opencode.ai` 挂在 Cloudflare 后面，同一域名的不同 IP 会落在不同机房：

| IP | 落地 PoP | TCP RTT（实测） |
|---|---|---|
| `104.18.32.1` | **新加坡 SIN** | 66 ms |
| `172.64.153.71` | 新加坡 SIN | 65 ms |
| `104.18.11.66` | 洛杉矶 LAX | 320 ms |

系统 DNS 常常给你洛杉矶那个 → 页面 2–5 秒。手动钉一个新加坡 IP → 0.35 秒。**差 6–8 倍。**

但这个"好 IP"会变：运营商路由调整、节点拥塞、机房维护。所以要有人**定期重测并自动改 hosts**。

## 它做什么

```
每 N 分钟 ──► 扫描 762 个 Cloudflare IP ──► TCP 粗筛 ──► TLS 精测 + 读落地机房 colo
                                                        │
                                                        ▼
                              按「机房优先级 + 最低延迟」选优（带防抖，不瞎切）
                                                        │
                                          ┌─────────────┴─────────────┐
                                    有明显更优                      差不多
                                          │                           │
                                    改 hosts（提权）              不动，等下一轮
```

同时支持**手动**：随时点「立即检测」，看到结果再点「立即应用」。
默认「自动优选」关闭：启动不自动检测，周期调度停摆，hosts 不会被自动改写；
在优选页开启开关后，恢复启动检测 + 周期检测（守护模式下自动写 hosts）。

提权 helper 只接受 `opencode.ai` 及其子域，安装在 `Program Files`；计划任务通过固定的
`--work-dir` 写备份，请求方不能指定写入路径。详见 [D31](docs/DECISIONS.md#d31--提权-helper-的信任边界加固不强调整体提权)。

## 文档

| 文档 | 内容 |
|---|---|
| [docs/PLAN.md](docs/PLAN.md) | 设计方案：目标、架构、探测流水线、选优算法、提权机制、里程碑、风险 |
| [docs/STRUCTURE.md](docs/STRUCTURE.md) | 目录结构、模块职责、官方示例对照 |
| [docs/UI.md](docs/UI.md) | UI 框线图、交互细节、状态变体、布局规范 |
| [docs/DECISIONS.md](docs/DECISIONS.md) | 决策记录 D1–D21（结论 + 理由 + 否决项） |
| [docs/M0-RESULTS.md](docs/M0-RESULTS.md) | 环境与 spike 实测结果 |
| [docs/M1-RESULTS.md](docs/M1-RESULTS.md) | 探测引擎实测结果 |
| [docs/M2-RESULTS.md](docs/M2-RESULTS.md) | 决策器与配置实测结果 |
| [docs/M3-RESULTS.md](docs/M3-RESULTS.md) | 提权落盘链路实测结果 |
| [docs/M4-RESULTS.md](docs/M4-RESULTS.md) | UI 实现与两个 NSH 约束 |
| [docs/PROVIDERS.md](docs/PROVIDERS.md) | 接入 pi / opencode：应用、撤销、模型同步 |

## 开发

```powershell
# 1. 安装 nsh（本机已装，重装用）
.\scripts\install-nsh.ps1

# 2. 构建 / 运行
cargo build
cargo run

# 3. 跑起来
cargo run --bin nsh-app-opencode-fastip

# 4. 测试
cargo test                     # 252 单测 + 4 端到端
cargo test --test live_probe -- --ignored --nocapture   # 真实网络（会打 Cloudflare）

# 4. helper 自测（不碰真 hosts）
.\scripts\test-apply-hosts.ps1

# 5. 注册提权计划任务（一次 UAC；helper 安装到 Program Files，更新 helper 后需重跑）
#    也可以启动应用后在「设置 → 提权任务」点「注册/修复」
Start-Process powershell -Verb RunAs -ArgumentList '-NoProfile','-ExecutionPolicy','Bypass','-File','scripts\bootstrap-task.ps1'

# 6. 真实链路验证（会真的改 hosts）
cargo test --test real_chain -- --ignored --nocapture

# 7. 打包（构建 helper、复制 bootstrap、生成管理员安装包）
.\scripts\package.ps1
# 产物：.nsh\out\opencode-fastip-setup.exe
#       .nsh\out\opencode-fastip.zip（便携版，含 scripts\apply-hosts.exe）
# 安装包是管理员安装：安装时自动注册计划任务；主程序以原用户身份启动。

# Inno Setup 不在 PATH 里时，打包前先临时加进去：
#   $env:Path = "$env:LOCALAPPDATA\Programs\Inno Setup 6;$env:Path"
```

### 前置条件

| 项 | 说明 |
|---|---|
| nsh 0.9.0 | `%LOCALAPPDATA%\nsh\bin\nsh.exe` |
| Rust 工具链 | rustup + MSVC 生成工具（Desktop development with C++） |
| 磁盘 | `target/` 约 2–4 GB |

## 发布

推 `v*` tag 会触发 `.github/workflows/release.yml`，在 `windows-latest` 上构建
安装包和便携 zip，并创建 GitHub Release：

```powershell
# 先保证 Cargo.toml 与 nsh.json 的 version 一致
git tag -a v0.3.0 -m "opencode-fastip 0.3.0"
git push origin v0.3.0
```

也可以手动触发：`gh workflow run Release --ref v0.3.0`。

私有仓库的 GitHub Actions 需要可用额度；额度不足时，用本地构建 + 手动发布：

```powershell
.\scripts\package.ps1
gh release create v0.3.0 `
  .nsh\out\opencode-fastip-setup.exe `
  .nsh\out\opencode-fastip.zip `
  .nsh\out\SHA256SUMS.txt `
  --title "opencode-fastip v0.3.0" --generate-notes
```

## 项目状态

| 阶段 | 状态 |
|---|---|
| 方案设计 | ✅ 完成（本仓库 docs） |
| M0 环境与 spike | ✅ 完成（[M0-RESULTS](docs/M0-RESULTS.md)） |
| M1 探测引擎 | ✅ 完成（[M1-RESULTS](docs/M1-RESULTS.md)） |
| M2 决策 + 配置 | ✅ 完成（[M2-RESULTS](docs/M2-RESULTS.md)） |
| M3 提权落盘 | ✅ 完成（[M3-RESULTS](docs/M3-RESULTS.md)）计划任务已注册，真机验证通过 |
| M4 UI 三页 + 托盘 | ✅ 完成（[M4-RESULTS](docs/M4-RESULTS.md)）真机截图验证 |
| M5 自启 + 定时 + 日志 | ✅ 定时、日志裁剪、开机自启（接系统登录项，仅打包产物生效） |
| M6 打包 | 🟡 `nsh package --target windows` 出目录 + zip；安装包需本机装 Inno Setup 6

测试：**252 单测 + 4 端到端 + 8 需真实环境（默认忽略）**。精测已改为多轮 HTTP TTFB / 抖动 / EMA 评分（见 [D25](docs/DECISIONS.md#d25--精测从-tls-排序升级为多轮-http-ttfb--抖动--ema)）。

## 网关（给 OpenCode Go 订阅做路由组）

随托盘应用一起启动（没有单独的可执行文件），对客户端提供三种入口：
`GET /v1/models`、`POST /v1/chat/completions`、`POST /v1/responses`、
`POST /v1/messages`（均含流式）。模型原生支持入口协议时原样转发，否则经网关做协议转换
（chat ↔ responses/messages 直译，responses ↔ messages 经 chat 两跳，见 [D34](docs/DECISIONS.md#d34--responses--messages-经-chat-中转两跳互转)）；
`protocol_priority` 决定跨协议转换时选哪个上游原生协议。配置在
`%LOCALAPPDATA%\opencode-fastip\gateway.json`：

```json
{
  "enabled": true,
  "listen": "127.0.0.1:8787",
  "api_key": "",
  "provider": "laputa",
  "protocol_priority": ["chat-completions", "responses", "messages"],
  "upstream_base": "https://opencode.ai/inference/go/v1",
  "upstream_key": "oc_sk_...",
  "proxy": {
    "url": "http://127.0.0.1:7892",
    "limited_regions": "auto",
    "models": {}
  },
  "groups": [
    { "id": "free", "name": "Auto Free", "enabled": true, "members": ["free:*"], "routing": "free-cheap", "stays": "session" },
    { "id": "deepseek-flash", "name": "DeepSeek Flash", "enabled": true, "members": ["deepseek-v4.1-flash"], "routing": "order", "stays": "session" }
  ],
  "enabled_models": ["gpt-6-luna"]
}
```

- **区域受限模型自动走代理**：上游 `/v1/models` 里 `go.limited_regions` 为真的模型
  （目前是 muse-spark、muse-ember、subq-savant、beam-contributor、jev 等）在 `limited_regions=auto`
  下走 `proxy.url`；其它直连。也可用 `proxy.models` 按模型或 `group/<id>` 覆盖成 `proxy` / `direct`。
- **组**：`members` 可以是模型 id、glob（`*deepseek*`）或免费规则（`free:*`），
  模式每次按当前目录展开，上游新增的模型自动进来。
- **对下游提供什么**：`groups[].enabled`（默认 true）与 `enabled_models`（直连模型白名单）。
  `/v1/models` 只列启用的组与模型，未启用的组/模型直接请求返回 404；接入页会列出目录里的全部模型，勾选未启用项时会自动加进网关。
- **热更新**：网关运行时保存配置（成员顺序、组开关、路由策略、白名单、代理、上游 base/key/超时）
  会直接替换内存里的配置，下一个请求即生效；只有 `listen` 与总开关 `enabled` 仍需重启应用。
- **选路**：`order`、`free`、`free-cheap`、`expiring`、`cheap`、`rotate`、`weight`、`manual` 已实现；
  `smart`/`fast` 暂按 `order`。首选不可用（429/5xx/403）时自动换下一个成员。
- **协议**：模型原生支持下游入口协议时直通；否则按 `protocol_priority` 在模型支持的协议里
  选第一个可转换的上游协议，经网关做最小映射转换（chat ↔ responses、chat ↔ messages 直译，
  responses ↔ messages 经 chat 两跳中转，见 `docs/DECISIONS.md` D34）。图片、thinking 等字段不保证保真。
- 客户端（opencode）把 provider 的 `baseURL` 指向 `http://127.0.0.1:8787/v1`，
  provider id 用 `provider` 字段的值（默认 `laputa`），模型填 `laputa/free`、`laputa/deepseek-flash` 或上游模型 id。

## 接入 pi / opencode

「接入」页把本地网关写进客户端配置，一键应用、一键撤销：

- **pi**：`models.json` 的 `providers.<id>`；`settings.json` 的 `defaultProvider` / `defaultModel`，
  `enabledModels` 已非空时把网关模型全部并进去（缺省 = 全部模型，不创建）
- **opencode**：`opencode.json` 的 `providers.<id>` 与顶层 `model`
- 模型清单列出目录全部模型与路由组；默认勾选网关已启用的条目，勾选未启用项会自动开启组或加入 `enabled_models`，取消勾选只从当前客户端移除；`group/free` 在网关侧动态展开成员，成员变化不用重写客户端
- 撤销按 JSON 指针逆向，只撤自己写的字段；文件被改过时可「跳过冲突」或「整份恢复」
- 每个目标只保留一份当前接入记录，重复应用仍回到第一次接入前
- 网关启动时与定时刷新上游目录；免费模型有变化时自动重新展开分组并同步已接入的配置

详见 [docs/PROVIDERS.md](docs/PROVIDERS.md)。

## 排障

需要手工核对某段 IP 的落地机房时，用会话中留下的扫描脚本：

```powershell
%USERPROFILE%\cfscan.ps1 -FastMs 260   # 全量扫描 + colo 探测
%USERPROFILE%\cfstab.ps1 -Rounds 8     # 候选 IP 多轮稳定性复测
```

原理：任意 Cloudflare 边缘节点都能服务该 zone，所以可以拿**任何**低延迟 CF IP 配 hosts + SNI。

## 许可

个人自用工具，未发布。
