# 声明可省略 workspace：由同机 client 运行时设置

> **状态**：**已实现**（跟踪 Issue #1183）。三条核心语义于 2026-10-29 拍板，实现不得回退。
>
> 落地锚点：ctl 侧五处改动 + `serve --workspace-unset`（`cm_config/cli/definitions.rs`）
> → `POST /workspace` 的 409 `WORKSPACE_ALREADY_SET`（`web/workspace/handlers.rs`）→ 工具面 `WORKSPACE_NOT_SET`（`cm_api_contract/error_codes.rs`；
> gate 在 `tool_registry/execute/{dispatch_body,run_command_host,terminal_session}`）。回归测试：
> `tool_registry::tests::{pending_workspace_blocks_sync_default_tool, explicit_default_workspace_does_not_block_sync_default_tool}`、
> `web::workspace::handlers_workspace_set_http_tests`、
> `tests/cli_contract.rs` 的三条 `serve_workspace_unset_*`。
> 相关：[命令行与路由](../命令行与路由.md)（`crabmatectl` 子命令与 socket 协议）、[permission_levels.md](permission_levels.md)（工具面门控）、
> [server_api_completeness.md](server_api_completeness.md)。

## 1. 目标

把「实例 ↔ 工作区」的绑定从**静态声明**改为**运行时状态**：

- `instances.toml` 只描述「这个实例叫什么、用什么 profile / 端口 / env」
- 工作区由 client 连上后通过 `POST /workspace` 设置
- `crabmatectl` 不再要求 `Declaration.workspace` 必填

**不改 HTTP 契约**：设置端点、三态语义、白名单校验、读回接口均已存在（§4）。

### 被否决的替代方案

| 方案 | 否决理由 |
|---|---|
| 只给 `workspace` 加 `#[serde(default)]` | 空串会先通过 TOML、再被 `validate` 拒（`bad_instances_entry`），症状相同但报错更晚、更难定位 |
| 把 client 设过的值**写回 `instances.toml`** | 把运行时状态伪装成声明状态，作者语义含混（§2 ② 只把绑定落成 ctl 管理的实例缓存，不改声明） |
| 不做「未设置即拒绝」 | 见 §2 ③：`serve` 会在 `run_command_working_dir` 上跑命令，用户以为没选目录、实际已经在一个目录里动手 |

## 2. 已定语义

### ① 一个实例只对应一个工作区 —— 服务端拦截

`workspace_override: Arc<RwLock<Option<String>>>` 是**进程级单值**。两个 client 各设一个目录，后到者覆盖前者，前者的下一次工具调用落在错误目录。
  因此不做「文档提醒」，而做服务端拒绝：

- `POST /workspace` 在「已设置且新值不同」时返回 **409 `WORKSPACE_ALREADY_SET`**，不覆盖
- 同值重复设置 → 幂等成功（客户端重连/重试不应报错）
- `None`（待绑定）与 `Some("")`（显式选默认目录）继续区分
- 换工作区 = **换实例**；原地换必须先 `POST /workspace {"path": ""}` 显式复位

### ② 运行期绑定持久化到实例目录 —— 不写回声明

`--restart on-failure` 或 ctl 重启后，实例仍回到「声明省略 workspace」的形态。为了让用户选过的目录不丢：

- 子 `serve` 在 `POST /workspace` 成功后，把新值写到 ctl 注入的实例绑定文件
  （`<state>/instances/<name>/.workspace-bound`，路径经 `CRABMATECTL_WORKSPACE_FILE` 传入；
  非 ctl 直启的 `serve` 没有该变量，不落任何文件）
- `crabmatectl restart` / `supervise` 重建启动规格时读取该绑定值；它比记录里的启动值新，
  空串复位也覆盖
- **声明显式写了 workspace 时，启动用声明值；运行期绑定按「新旧」决定信谁**：非空且与
  当前值不同会被 409 拒，但 `POST /workspace {"path": ""}`（复位）**不受**那条拦截
  （`web/workspace/handlers.rs` 的 `filter(|_| !raw.is_empty())`），复位之后任意目录都能
  再设成功。因此「绑定是不是上一轮会话的残留」只能看时间：**mtime 早于记录里的
  `started_at`** 才算残留、才不参与显示（`cm_ctl/workspace_bind.rs` 的 `binding_is_stale`，
  落点 `cm_ctl/query.rs` 的 `with_runtime_workspace`）；本进程启动后写入的绑定（含复位与
  复位后新设的目录）一律照常回填。ctl 也在这类实例启动时删掉残留 —— 否则
  「声明改回省略 workspace」时旧目录会原地复活。
- **不写回 `instances.toml`**：声明仍是作者的输入；绑定只是 ctl 管理的实例缓存，`prune` 回收记录时一并删除
- 边界：首次启动仍是待绑定，直到 client 设置一次；此后崩溃恢复可自愈，不再需要 client 重设
- 边界：复位（空串）也落盘——否则旧路径会在重启后复活；ctl 没有「用配置默认目录」的启动参数，
  重建时按待绑定处理，等 client 再设置

### ③ 未设置时工具必须拒绝

现状是**静默回落**：`chat/stream.rs:238-243` 在 `eff_ws.is_empty()` 时用 `cfg.command_exec.run_command_working_dir`，
  而 `effective_workspace_path_from_override`（`app_state.rs:118`）对 `None` 返回空串——两者叠加即「从未设置」被当作「用默认目录」。改为：

- `workspace_is_set() == false`（override 为 `None`）⇒ **不 fallback**，工具面返回 **`WORKSPACE_NOT_SET`**
- `Some("")`（显式选默认）仍走 `run_command_working_dir`，不得误伤
- 所有 fallback 点逐个核对（§5）

### ④ 待绑定语义只对 ctl 起的实例生效（范围限定）

**`serve` 单独启动保持今天的行为**：未传 `--workspace` 等价于 `Some("")`，用 `run_command_working_dir`。

理由：CLI / headless 直启 `serve` 的用户没有 client 来设置工作区；若也要求设置，纯 CLI 用法会被打断，属本设计范围之外的破坏性变更。

**实现约束（重要）**：`--workspace` 本就是 `Option<String>`，「未传」这一个信号无法同时表达两种意图。
  因此 ctl spawn 时必须额外传一个**显式标志**（建议 `--workspace-unset`，或等价的受控环境变量），`serve` 据此把 override 初始化为 `None`；
  没有该标志时仍按旧逻辑取 `run_command_working_dir`。省略参数本身**不足以**表达「待绑定」。

该标志属对外 CLI 面变更，实现时须同步 `README.md` 与[命令行与路由](../命令行与路由.md)。

### ⑤ 启动期 workspace 来源优先级（#1629）

**本节补在三条核心语义（①–③）之外，不改它们。** 单实例人工 `crabmatectl start <name>` 的
workspace 来源从「只有 `--workspace`」改为一条贯通的优先级（与 `restart` / `supervise` /
`start --all` 同源，实现落点 `cm_ctl::run` 的 `manual_start_workspace`）：

1. `--workspace`（CLI）—— **一次性**覆盖；
2. `instances.toml` 的 `workspace` —— 实例配置的事实来源（经 `Declaration::workspace_path()`
   归一：`~` 展开 + 绝对化，与 `supervise` / `restart` 取同一个值）；
3. 运行期绑定 `.workspace-bound`（client `POST /workspace` 选过）—— 仅声明**省略** workspace 时；
4. 都没有 ⇒ 待绑定，且**仅限**「声明里存在且省略 workspace」这一种。

**不变的两支**：声明里**没有该实例**、声明**不可读** —— 仍报 `missing_workspace`（那时无从判断
「是否待绑定」）。`crabmatectl run` 仍**必填** `--workspace`。

**为什么改**：旧口径（「声明里写了 workspace 也不代读，人工 `start` 的唯一真源是命令行」）是孤例
（`restart` / `supervise` / `start --all` 全都直接消费声明值），而且方向反了 —— 真正「悄悄换目录」
的是 `restart`（CLI 覆盖一次性、无提示地回声明值）。那条原则要达成的目的（别让人不知道目录换了）
改由**可观测性**承担：

- 来源回显：`workspace 取自 instances.toml 声明：<path>`（`render::notes` 原样打到 stdout、**不带** `WARN:`
  前缀 —— `warn` 那条走 stderr 且带前缀，是**告警**通道；一句「这次用了哪个目录」不该看着像出了问题）；
- 实例**已在运行**时不下发（`ops::up` 直接复用健康实例，这次根本没选过目录）；
- `--workspace` 覆盖且与声明值不同：`--workspace X 覆盖了声明值 Y：本次一次性生效，下次 restart / supervise 会回到声明值`；
- 声明值与**上次启动值**（`InstanceRecord.workspace`）不同：直接打出 `旧 → 新`；
- 与声明值相同的 `--workspace` 不出提示（否则每次正常启动都是噪音）。

**非目标**：不引入 clap flag（`--workspace` / `--instances-file` 的 help 文本随之更新，故 `man/crabmatectl.1`
需重生成）；不把 CLI 覆盖做成「粘住」（实例长期偏离声明会让收敛语义复杂化）；不碰 §2 ①–③。

## 3. 状态机

### 3.1 工作区三态（服务端）

```
None ──POST /workspace {path:"/p"}──► Some("/p")        待绑定 → 已绑定
None ──POST /workspace {path:""}────► Some("")          显式选默认（合法终态）
Some(x) ──POST /workspace {path:x}──► Some(x)           幂等
Some(x) ──POST /workspace {path:y}──► 409 WORKSPACE_ALREADY_SET（原绑定不变）
Some(x) ──POST /workspace {path:""}─► Some("")          显式复位
```

工具面判定：

| override | `workspace_is_set()` | 工具执行 |
|---|---|---|
| `None` | false | **拒绝**，`WORKSPACE_NOT_SET` |
| `Some("")` | true | 用 `run_command_working_dir` |
| `Some(p)` | true | 用 `p`（已过白名单校验） |

### 3.2 实例生命周期（ctl）

```
声明（无 workspace）─► up / spawn（不传 --workspace，带 --workspace-unset）
                    ─► ready（工作区待绑定）
                          │
        client POST /workspace ─┘─► 已绑定（进程内状态 + 实例目录 .workspace-bound）
                          │
进程崩溃 ─► restart on-failure ─► 读回 .workspace-bound ─► 恢复原工作区
```

`InstanceRecord.workspace` 只在启动时写；运行期绑定另存 `.workspace-bound`，`restart` / `supervise`
在记录为空时读回它，`ls` / `status` 只对**声明省略 workspace**的实例回填显示。声明是输入，
绑定是 ctl 管理的缓存 —— 声明一旦写了 workspace，启动规格就由它决定，绑定只在「client 显式
复位（空串）」这一种情形下还会回到显示里（那是复位之后 serve 真正所在的目录）。

## 4. 现状核对（基线 `main` @ `0b9081f2`）

| 能力 | 证据 |
|---|---|
| `serve --workspace` 可省略 | `src/cm_config/cli/definitions.rs:12-14`：`workspace: Option<String>`，省略则用配置的 `run_command_working_dir` |
| 设置端点已存在 | `src/web/routes/workspace/mod.rs:26-27` → `workspace_set_handler`（`POST /workspace`），支持 `path` 与 `project` 字段 |
| 读回端点已存在 | 同一路由 `get(workspace_handler)` |
| 白名单校验已存在 | `validate_workspace_set_path`（`src/web/workspace/handlers.rs:119`）：须存在、是目录、落在 `workspace_allowed_roots` 内、不命中敏感系统目录 |
| 三态语义已实现 | `set_workspace_from_raw_path`（`handlers.rs:172-187`） |
| 已设置判定已存在 | `workspace_is_set_from_override`（`app_state_facets.rs:396`）；`chat/stream.rs:237` 已在读 `state.workspace_is_set()` |
| **静默回落（要改）** | `chat/stream.rs:238-243`：`eff_ws.is_empty()` ⇒ `run_command_working_dir`；`app_state.rs:118`：`None` ⇒ 空串 |

## 5. 改动清单

### ctl 侧

1. `src/cm_ctl/instances.rs`：`Declaration.workspace: Option<String>`；`validate` 去掉「缺少 workspace」（`:206-211`）
2. `src/cm_ctl/ops.rs`：`prepare_up` 不再要求工作区（现在报 `bad_workspace`）
3. `src/cm_ctl/spawn.rs`：`build_args` 无工作区时不加 `--workspace`，改加 `--workspace-unset`（`:146-147`）
4. `src/cm_ctl/record.rs`：`InstanceRecord.workspace` 保持「启动时值」；运行期绑定另存 `.workspace-bound`
   （`spawn` 注入 `CRABMATECTL_WORKSPACE_FILE`，`query` / `relaunch` / `supervise` 读回）
5. `control.rs::list`、`ops::status`、`supervise --dry-run`：待绑定显示为 `workspace: null`，不得显示成默认目录

### web / CLI 侧

6. `serve` CLI：新增 `--workspace-unset`（与 `--workspace` 互斥）。**落点已勘察（2026-10-29）**，需贯穿 5 处结构体/构造点：
  `cm_config/cli/definitions.rs`（`ServeCmd` 加字段）→ `ParsedCliArgs`（`serve_desktop_ready_json` 的兄弟字段）
  → `cm_cli::serve::run(session, &global, &serve)` → `cm_cli::serve::runtime_state::build`（S6/#1295 起这三个落点都在 `src/cm_cli/serve/`；
    `cli_run_session` / `cli_run_serve_branch` 两个模块已删除）。
   初始 override 的算法定死为：`--workspace-unset` ⇒ `None`（待绑定）；否则 ⇒ `Some(workspace_cli.unwrap_or_default())`（`Some("")` 表示默认目录，等价旧行为）。
   现状是 `initial_workspace: workspace_cli.clone()`（拆分后该处位于 `cm_cli::serve::run`，经 `cm_cli::serve::paths::initial_workspace_override`）
     ——「未传」本来就已经是 `None`，只是被 `chat/stream.rs:238-243` 的 fallback 掩盖成「用默认目录」。**§2 ③ 要拆开的正是这一层**：让 `None` 不再被掩盖，
     同时把「未传」的语义显式改成 `Some("")`，旧行为才不会被打破
7. `workspace_set_handler` / `set_workspace_from_raw_path`：加冲突拦截，新增 `WORKSPACE_ALREADY_SET`
8. 未设置即拒绝，逐点核对：
   - `src/web/chat_handlers/chat/stream.rs:238-243`
   - `src/web/chat_handlers/chat/enqueue.rs:96`
   - `src/process_handles.rs:136`（先区分「进程 cwd」与「agent 工作区」，前者未必该拒）
   - `src/cli_run_serve.rs:142`、`:221`
   - `src/runtime/benchmark/runner.rs:57`
   - `src/runtime/cli_*` 的 `cli_effective_work_dir` 各处
9. 错误码 `WORKSPACE_NOT_SET` 落在共享常量层；若出现在 SSE / HTTP 错误体中，同步 [SSE 协议](../SSE协议.md)

## 6. 与既有模式的交互

| 场景 | 行为 |
|---|---|
| 纯对话（不触工具） | 允许；待绑定不影响对话 |
| 触发任一工具 | `WORKSPACE_NOT_SET`，提示 `POST /workspace` |
| `no_tools` | 无工具可触发，无需拒绝 |
| `ask` / `plan`（只读档） | 只读工具同属工具面 ⇒ 同样拒绝 |
| 工具调用后 client 才设置工作区 | 下一轮读到新值即可用，无需重开会话（override 是进程级） |

## 7. 兼容与迁移

- **旧声明（带 `workspace`）行为逐字不变**：仍传 `--workspace`，与今天一致
- **不写 `workspace` 是新增能力**，不是新默认
- `POST /workspace` 的 409 属**行为收紧**（原先覆盖）：CHANGELOG 记入 `Changed`，并提示 client 适配——收到 409 应提示「该实例已绑定其他工作区」而非静默重试

## 8. 验收

- 声明只有 `profile` / `port` 时 `supervise --dry-run` 接受，计划显示工作区待绑定
- 实例能起到 `ready`，`GET /workspace` 报未设置态
- client 设置工作区后工具作用域随之切换；越界路径 → 403/400（既有行为）
- 第二次设**不同**工作区 → 409 `WORKSPACE_ALREADY_SET`，原绑定不变
- 同值重复设 → 幂等成功
- **待绑定时任一工具返回 `WORKSPACE_NOT_SET`**，且 `Some("")` 不受影响（两条对照测试）
- `--restart on-failure` 重启后恢复运行期绑定（`restart` / `supervise` 读回 `.workspace-bound`）
- **声明写了 workspace 的实例**：启动用声明值；显示上只忽略**mtime 早于进程 `started_at`**
  的残留绑定，本进程启动后 client 改设的目录照常显示；下一次启动还会删掉那份残留
  （`stale_binding_is_cleared_only_when_declaration_pins_workspace`）
- **复位与复位后再设目录都要显示**：`POST /workspace {"path": ""}` 之后即使声明钉住
  workspace，`ls` / `status` 也显示空串；再设新目录后显示新目录
  （`declaration_pinned_workspace_still_honours_reset_binding` /
  `declaration_pinned_workspace_honours_binding_written_after_start`）
- **`serve` 直启（不带 `--workspace-unset`）行为不变**：不设置也能用 `run_command_working_dir`（对照测试，防 §2 ④ 被误伤）
- `cargo test` 全量 + `pre-commit run --all-files` 绿；文档同步 `README.md`、[命令行与路由](../命令行与路由.md)、`CHANGELOG.md`

## 9. 已收口的未决项（原「实现前仍需定」）

1. `cm_internal/process_handles.rs` 的 `run_command_working_dir` 回落**不拒绝**：
  那里解析的是长期记忆库的**存储路径**（`run_command_working_dir/.crabmate/long_term_memory.db`），属服务自身数据落点，不是工具作用域。
  工具面 gate 只认 `workspace_is_set`。
2. ~~socket 控制面的 `add` **仍必填 `workspace`**~~（`cm_ctl/control.rs` 的 `AddRequest.workspace: String`）——
  **已改判（#1577）**：`add`（CLI 与 socket）的 `workspace` 改为**可选**，省略即待绑定，与手写 `instances.toml`
  省略该键同形。原理由「client 知道目录才 `add`」把「先建实例、连上后再绑定」这条流程挡在门外（只能手写 TOML），
  而 §2 ④ 的担心不需要靠必填来解决：`crabmatectl run` 仍要求显式 `--workspace`；单实例 `start` 的
  workspace 来源按 §2 ⑤（#1629）的优先级解析 —— 只有**声明省略** workspace 的实例才允许待绑定启动，
  且 `add` 输出会明说「工作区待绑定」。
3. 错误码定为 **`WORKSPACE_NOT_SET`**（`cm_api_contract/error_codes.rs`），SSE 侧沿用既有的小写 `workspace_not_set`（[SSE 协议](../SSE协议.md)）。

实现时确认的一条边界（本设计原未写明）：gate **只拦 `SyncDefault` 类工具**，出网类（`http_fetch` / `web_search` 等）
  在待绑定态仍可用——它们不落本地工作区，一并拦下只会无端缩小能力面。
  该判定落在 `dispatch.rs` 的 `!workspace_is_set && matches!(hid, HandlerId::SyncDefault)`。
