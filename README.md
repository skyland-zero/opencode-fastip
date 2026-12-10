# opencode-fastip

Cloudflare 边缘 IP 优选工具：常驻托盘，定期探测，把 `opencode.ai` 钉到延迟最低的机房节点上。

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

## 文档

| 文档 | 内容 |
|---|---|
| [docs/PLAN.md](docs/PLAN.md) | 设计方案：目标、架构、探测流水线、选优算法、提权机制、里程碑、风险 |
| [docs/STRUCTURE.md](docs/STRUCTURE.md) | 目录结构、模块职责、官方示例对照 |
| [docs/UI.md](docs/UI.md) | UI 框线图、交互细节、状态变体、布局规范 |
| [docs/DECISIONS.md](docs/DECISIONS.md) | 决策记录 D1–D19（结论 + 理由 + 否决项） |
| [docs/M0-RESULTS.md](docs/M0-RESULTS.md) | 环境与 spike 实测结果 |
| [docs/M1-RESULTS.md](docs/M1-RESULTS.md) | 探测引擎实测结果 |
| [docs/M2-RESULTS.md](docs/M2-RESULTS.md) | 决策器与配置实测结果 |
| [docs/M3-RESULTS.md](docs/M3-RESULTS.md) | 提权落盘链路实测结果 |
| [docs/M4-RESULTS.md](docs/M4-RESULTS.md) | UI 实现与两个 NSH 约束 |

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
cargo test                     # 106 单测 + 4 端到端
cargo test --test live_probe -- --ignored --nocapture   # 真实网络（会打 Cloudflare）

# 4. helper 自测（不碰真 hosts）
.\scripts\test-apply-hosts.ps1

# 5. 注册提权计划任务（一次 UAC）
Start-Process powershell -Verb RunAs -ArgumentList '-NoProfile','-ExecutionPolicy','Bypass','-File','scripts\bootstrap-task.ps1'

# 6. 真实链路验证（会真的改 hosts）
cargo test --test real_chain -- --ignored --nocapture

# 7. 打包（出 zip；装了 Inno Setup 6 后同时出安装包）
nsh package --target windows

# Inno Setup 不在 PATH 里时，打包前先临时加进去：
#   export PATH="$LOCALAPPDATA/Programs/Inno Setup 6:$PATH"
```

### 前置条件

| 项 | 说明 |
|---|---|
| nsh 0.9.0 | `%LOCALAPPDATA%\nsh\bin\nsh.exe` |
| Rust 工具链 | rustup + MSVC 生成工具（Desktop development with C++） |
| 磁盘 | `target/` 约 2–4 GB |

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

测试：**106 单测 + 4 端到端 + 2 真实链路 + 5 真实网络（后两者默认忽略）**。

## 网关（给 OpenCode Go 订阅做路由组）

随托盘应用一起启动（没有单独的可执行文件），对客户端提供 OpenAI 兼容接口：
`/v1/models`、`/v1/chat/completions`（含流式）。配置在
`%LOCALAPPDATA%\opencode-fastip\gateway.json`：

```json
{
  "enabled": true,
  "listen": "127.0.0.1:8787",
  "api_key": "",
  "provider": "laputa",
  "upstream_base": "https://opencode.ai/zen/go/v1",
  "upstream_key": "oc_sk_...",
  "proxy": {
    "url": "http://127.0.0.1:7892",
    "limited_regions": "auto",
    "models": {}
  },
  "groups": [
    { "id": "free", "name": "Auto Free", "members": ["free:*"], "routing": "free-cheap", "stays": "session" },
    { "id": "deepseek", "name": "DeepSeek", "members": ["*deepseek*"], "routing": "cheap", "stays": "session" }
  ]
}
```

- **区域受限模型自动走代理**：上游 `/v1/models` 里 `go.limited_regions` 为真的模型
  （目前是 muse-spark、muse-ember、subq-savant、beam-contributor、jev 等）在 `limited_regions=auto`
  下走 `proxy.url`；其它直连。也可用 `proxy.models` 按模型或 `group/<id>` 覆盖成 `proxy` / `direct`。
- **组**：`members` 可以是模型 id、glob（`*deepseek*`）或免费规则（`free:*`），
  模式每次按当前目录展开，上游新增的模型自动进来。
- **选路**：`order`、`free`、`free-cheap`、`expiring`、`cheap`、`rotate`、`weight`、`manual` 已实现；
  `smart`/`fast` 暂按 `order`。首选不可用（429/5xx/403）时自动换下一个成员。
- 客户端（opencode）把 provider 的 `baseURL` 指向 `http://127.0.0.1:8787/v1`，
  provider id 用 `provider` 字段的值（默认 `laputa`），模型填 `laputa/free`、`laputa/deepseek` 或上游模型 id。

## 排障

需要手工核对某段 IP 的落地机房时，用会话中留下的扫描脚本：

```powershell
%USERPROFILE%\cfscan.ps1 -FastMs 260   # 全量扫描 + colo 探测
%USERPROFILE%\cfstab.ps1 -Rounds 8     # 候选 IP 多轮稳定性复测
```

原理：任意 Cloudflare 边缘节点都能服务该 zone，所以可以拿**任何**低延迟 CF IP 配 hosts + SNI。

## 许可

个人自用工具，未发布。
