# 接入 pi / opencode（本地网关）

> 把本机网关写进 pi 与 opencode 的配置，一键应用、一键撤销。
> 只做网关这一个供应商；不做通用的多档案切换。

## 1. 目标

| # | 需求 | 验收 |
|---|---|---|
| P1 | 一键应用 | pi 的 `models.json` + `settings.json`、opencode 的 `opencode.json` 里出现网关供应商与勾选的模型 |
| P2 | 一键撤销 | 恢复到接入前的状态：供应商块、模型、默认模型、`enabledModels` 全部还原 |
| P3 | 模型来自网关 | 接入页列出目录全部模型与路由组，默认勾选网关启用的条目；勾选未启用项会自动加进网关，也可取消勾选做客户端子集 |
| P4 | scoped models | pi 的 `enabledModels` 非空时，把网关模型全部并进去 |
| P5 | 只动自己的字段 | 撤销按 JSON 指针逆向，不覆盖接入后的其它手工修改；有冲突时询问 |

**非目标**：在 magpie / opencode-go / 网关之间做多套档案切换；改 `auth.json`；改项目级配置。

## 2. 文件

| 客户端 | 文件 | 写入的字段 |
|---|---|---|
| pi | `%USERPROFILE%\.pi\agent\models.json`（`PI_CODING_AGENT_DIR` 可覆盖） | `providers.<id>`（`baseUrl` / `api` / `apiKey` / `models[]`） |
| pi | 同目录 `settings.json` | `defaultProvider`、`defaultModel`、`enabledModels`（仅当它已非空） |
| opencode | `%USERPROFILE%\.config\opencode\opencode.json`（`XDG_CONFIG_HOME` 可覆盖） | `providers.<id>`、顶层 `model` |

供应商 id 用网关配置里的 `provider`（默认 `laputa`），地址用
`http://<listen>/v1`（`listen` 是 `0.0.0.0` 时客户端用 `127.0.0.1`）。

## 3. 数据

`%LOCALAPPDATA%\opencode-fastip\integration.json`：

```jsonc
{
  "version": 1,
  "pi":       { "models": null, "default_model": "", "scoped_models": true },
  "opencode": { "models": null, "default_model": "", "scoped_models": true }
}
```

- `models: null` = 默认（网关启用的全部组与模型）；显式数组 = 用户勾选的结果。
- `default_model` 为空 = 用勾选里的第一个。

`%LOCALAPPDATA%\opencode-fastip\provider-backups\<target>\active\`：
`meta.json` + 每个文件一份 `*.before` / `*.after` 原文。
撤销前的现场再备份到 `pre-undo-<时间戳>/`，保留最近 5 份。

## 4. 应用 / 撤销

**应用**

1. 从网关配置 + `catalog.json` 生成模型表，按勾选取子集。
2. 读目标文件（坏 JSON 直接拒绝），生成新文档并记录每个被改 JSON 指针的 before/after。
3. 首次接入：备份原文件；已有接入记录：沿用最初的 before，只更新 after（所以重复应用不会堆栈）。
4. 原子写目标文件，最后写 `meta.json`；失败回滚已写的文件。

**撤销**

1. 读 `active/meta.json`，逐个指针检查当前值是否仍等于 after。
2. 全部相等 → 指针级还原（只撤自己写的字段）。
3. 有冲突 → 三选一：取消 / 跳过冲突 / 整份恢复（用 `.before` 原文）。
4. 撤销前先备份现场；成功后删除 `active/`。

## 5. 自动同步

网关在启动时拉一次上游目录，之后按 `catalog_refresh_minutes` 刷新（默认 30 分钟，满足“至少每小时一次”）。
每次刷新比较免费模型集合：

1. 有变化就写标记 `%LOCALAPPDATA%\opencode-fastip\catalog-change.json`。
2. UI 心跳读到标记后重新展开路由组（`free:*` 是模式，`gateway.json` 不用改），重算模型元数据。
3. 对每个**已接入**的目标重新执行一次「一键应用」：更新 `group/*` 的上下文/价格/模态，
   丢掉已经消失的单模型，并刷新默认模型。
4. 同步成功后删掉标记；失败则保留，下次目录变化或重启后重试。

没有接入记录的目标不会被自动写入。网关未启用或没有上游 key 时直接跳过：拉不到新目录，也就没有可同步的内容。

## 6. 模型映射

| 网关 | pi | opencode |
|---|---|---|
| `id` | `models[].id` | `models{}` 的 key |
| `name` | `name` | `name` |
| 上下文 | `contextWindow` | `limit.context` |
| 最大输出 | `maxTokens` | `limit.output` |
| 价格 | `cost.input/output/cacheRead/cacheWrite` | `cost.input/output/cache.read/write` |
| 输入模态 | `input` | `capabilities.input` |
| reasoning | `reasoning` | `capabilities.reasoning.supported` |

组是聚合体，取**保守值**：上下文/输出取成员最小、价格取最大、模态取交集、
reasoning 取「全部成员都支持」。`group/free` 只写一条，网关侧动态展开。

## 7. 代码

```
src/providers/
  mod.rs        Target、状态、apply/undo 编排
  settings.rs   integration.json
  models.rs     网关模型表与聚合
  journal.rs    备份、JSON 指针、指针级撤销
  pi.rs         pi 的两个文件
  opencode.rs   opencode.json
src/ui/providers.rs   接入页
```

## 8. 边界

| 场景 | 处理 |
|---|---|
| 客户端正在运行 | 允许写；提示重启 / `/model` 重载 |
| `enabledModels` 缺省 | 不动（缺省 = 全部模型，写进去反而限死） |
| 供应商 id 已存在 | 覆盖，撤销可还原 |
| 文件是 JSONC / 有注释 | 拒绝并说明原因（opencode 允许注释，但本工具只写纯 JSON） |
| 网关闭用的组 / 模型 | 接入页仍列出但默认未勾选；勾选会开启组或加入 `enabled_models`。客户端写入前仍按网关启用集合过滤，未启用的不会写出去 |
| 网关没启用 / 没 key | 仍可接入，页面提示 |
| 撤销时文件被外部改 | 冲突三选一，且先备份现场 |
