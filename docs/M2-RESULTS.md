# M2 决策器与配置 · 结果

日期：2026-12-09

---

## 1. 交付

| 模块 | 文件 | 行数 | 测试 |
|---|---|---|---|
| 配置结构 | `src/config/mod.rs` | 215 | 6 |
| 配置读写 | `src/config/store.rs` | 168 | 6 |
| 决策入口 | `src/decide/mod.rs` | 330 | 14 |
| 决策纯函数 | `src/decide/rules.rs` | 165 | 7 |
| pending 组装 | `src/hosts/mod.rs` | 78 | 3 |
| 计划任务封装 | `src/hosts/elevate.rs` | 55 | 3 |
| 端到端 | `tests/pipeline_e2e.rs` | 215 | 4 |

**全量：71 单测 + 4 端到端 + 5 真实网络（默认忽略）= 80 个测试全绿。**

---

## 2. `fine_top_k` 40 → 64 的效果（实测）

| | 40 | 64 |
|---|---|---|
| 拿到 colo | 13 | **16** |
| 合格候选 | 5 | **9** |
| 精测耗时 | 6.25 s | 10.03 s |

合格候选接近翻倍，多花 3.8 秒。**采纳 64 为默认值。**

---

## 3. 决策规则（已单测锁定）

```
① 过滤：机房 ∈ 允许列表 且 tls_ms ≤ max_tls_ms
② 排序：(机房优先级, tls_ms)
③ 无当前绑定            → Apply(NoCurrent)
④ 节流中（<30min）      → Keep(Throttled)   ← 但机房被移出允许列表时例外
⑤ 当前机房不被允许      → Apply(ColoNotAllowed)
⑥ 显著更优（15% 且 ≥12ms）→ Apply(SignificantlyBetter)
⑦ 当前劣化（>800ms 且连续 2 次）→ Apply(Degraded)
⑧ 否则                  → Keep(NotSignificant)
```

### 双门槛为什么必要

| 场景 | 比例 | 绝对 | 结论 |
|---|---|---|---|
| 200 → 150 | 25% | 50ms | ✅ 换 |
| 20 → 17 | 15% | 3ms | ❌ 不换（收益太小） |
| 320 → 300 | 6% | 20ms | ❌ 不换（不够显著） |
| **320 → 66**（实测 LAX→SIN） | 79% | 254ms | ✅ 换 |

### 节流的例外

用户把 `SIN` 从机房列表删掉时，即使刚写过 10 秒也要**立刻**切换 ——
配置变更是人的意图，不该被自动节流挡住。

---

## 4. 端到端验证（假 hosts，不碰真文件）

`tests/pipeline_e2e.rs` 覆盖四条路径：

| 测试 | 验证 |
|---|---|
| `decision_then_apply_writes_hosts_block` | 决策 → pending → helper → 块写入，其它记录保留 |
| `second_apply_is_idempotent` | 第二次 `action == "unchanged"`，文件字节不变 |
| `switching_ip_replaces_block_and_cleans_foreign_pin` | 换 IP 整块替换 + 清理别处的旧 pin |
| `helper_rejects_domain_outside_allow_list` | 白名单外域名被拒，hosts 未被改动 |

### 踩到的坑：测试可执行文件不在 `target/debug/`

nsh 的 cargo 包装把测试 exe 放在
`target/debug/build/<crate>/<hash>/out/`，所以 `current_exe().parent().parent()`
找不到 `apply-hosts.exe`。改成**向上找 8 层 + 回退到 `CARGO_MANIFEST_DIR/target/{debug,release}`**。

### 踩到的坑：并行测试争全局锁

`build_pending` 默认把 `backup_dir` 指向 `%LOCALAPPDATA%\opencode-fastip`，
四个测试并行跑时会争同一个 `.apply.lock` → `E_BUSY`。
测试里用 `isolate()` 把 `backup_dir` 改到各自的临时目录。

---

## 5. 配置健壮性

| 场景 | 行为 |
|---|---|
| 文件不存在 | 返回默认值，`created = true` |
| 字段缺失 | `#[serde(default)]` 逐字段补默认 |
| 未知字段（未来版本写的） | 忽略，不报错 |
| JSON 损坏 | 改名成 `config.json.broken` 留证，回默认值 |
| 值越界（间隔 0、并发 999） | `sanitize()` 夹紧并返回被修正字段名 |
| 机房码大小写混乱 | 统一大写，非三字母的丢掉 |
| 域名带空格/大写/重复 | 去空白、转小写、去重 |

---

## 6. 下一步（M3 收尾 + M4）

M3 的 helper 已完成，还差：
- `scripts/bootstrap-task.ps1`（一次 UAC 注册计划任务）
- 真实注册与触发链验证（需管理员）
- `hosts::apply` 串起来：写 pending → `schtasks /Run` → 轮询 result → 回滚

之后进 M4（UI 三页 + 托盘），届时才能看到实际界面。
