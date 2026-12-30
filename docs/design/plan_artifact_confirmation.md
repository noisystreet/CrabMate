# Plan 产物的结构化下发与用户确认（#1660）

> **状态**：切片 B（SSE `plan_artifact`）、A（Plan 模式要求结构化 + 耗尽降级）与
> C（`POST /chat*` 的 `plan_confirmation`）已落地；只剩 Client 仓那一片（见 §6）。
> 关联：[`docs/SSE协议.md`](../SSE协议.md)、[`docs/命令行与路由.md`](../命令行与路由.md)、
> `#1660`（本设计）、`#840`（Act 主路径 P–E–V，**不阻塞**本设计）。

## 1. 结论摘要

「计划」在本仓**已经是一等产物**：`agent_reply_plan` v1（`steps[]`: `id` / `description` / 可选
`workflow_node_id` / 可选 `executor_kind`，定义在 `src/cm_agent/plan_artifact/types.rs`）。
缺的不是结构，而是三件连接件：

1. **可判别**：Plan 模式回合终答里的结构与普通正文，在 SSE 面上分得开；
2. **确认的接收路径**：用户确认后不必重打需求；
3. **防过期**：确认的是「哪一份计划」，会话被截断后不拿旧计划执行新状态。

## 2. 现状事实（做决策前必须记住的）

| 事实 | 锚点 |
| --- | --- |
| 结构化计划**不一定存在**：`final_plan_requirement` 只有 `never` / `workflow_reflection`（默认） / `always`；**切片 A 之前**它与 `session_mode` 无关 | `src/cm_config/final_plan_requirement_mode.rs`、`per_coord/final_plan_gate_context.rs` |
| Plan 模式提示词**曾**只说「**可含**分步说明或结构化规划」（切片 A 改成「须」） | `config/prompts/mode_plan.md` |
| 展示投影会**吃掉**计划 JSON（转成 `1. \`id\`: desc` 有序列表，或删围栏） | `src/cm_runtime/message_display.rs`、`src/cm_agent/plan_artifact/display.rs` |
| 控制面曾是**预留**：`SsePayload::PlanRequired { plan_required: bool }` 在生产路径**从未被发出** | `src/cm_sse_protocol/sse/protocol.rs` |
| 「确认」的既有先例是**请求字段**：`clarify_questionnaire_answers` | `src/cm_api_contract/chat.rs`、`chat_keys.rs` |
| 会话 `revision` + `CONVERSATION_CONFLICT` 语义已有；`/chat/branch` 用 `expected_revision` | `docs/命令行与路由.md` |

## 3. 决策（D1–D7）

| # | 决策 | 取值 | 状态 |
| --- | --- | --- | --- |
| D1 | **可判别**怎么做 | 新增 SSE 控制面 **`plan_artifact`**（体含 `plan_id` / `steps[]` / `revision` / `no_task`），在 `conversation_saved` 之后补发。**不**改预留的 `plan_required`（那是 boolean，改形状属破坏性）。**不**让 Client 从正文解析 JSON | 已落地 |
| D2 | Plan 模式是否**强制**结构化 | **强制**（策略不是 `never` 时）：`plan_requirement_source = SessionModePlan`，终答须嵌 `agent_reply_plan` v1；重写次数耗尽**降级**为正文并正常收尾（**不**发 SSE 错误，也**不**发帧）。降级/步数按**回合属性** `plan_mode_active` 判，`source` 被工作流反思改写也不丢。工作流反思那条路径的报错收尾**不变** | 已落地 |
| D3 | 是否进历史 | 首版**不新增历史元数据**：canonical 里仍是正文内嵌 JSON（既有行为）。重载会话后**无法**凭历史确认计划 | 已按此实现 |
| D4 | 防过期判据 | `plan_id` = `pa_` + 16 位十六进制，**内容派生**（`no_task` + 每步 `id`/`description`）；确认请求带 `plan_id` + `expected_revision` | `plan_id` 已落地；核对未做 |
| D5 | 可编辑 | 确认请求回传**编辑后**的 `steps[]`；服务端只做宽松校验（非空 / 条数 / 单步长），**不**比对原计划——「改了」不等于「没确认」 | 未做 |
| D6 | 拒绝语义 | 不切模式、留在 Plan，等用户改需求或再问一轮（一句话，无代码） | 已定 |
| D7 | **步数** | `agent_reply_plan` v1 别处是**固定单步**（多步仅限「每步绑 `workflow_node_id` + 有 validate-only 上下文」）。Plan 模式的产物是给人看的分步方案、没有节点可绑，故单独放开到 **`PLAN_MODE_MAX_STEPS = 12`**（`validate_agent_reply_plan_v1_plan_mode` / `parse_agent_reply_plan_v1_plan_mode`）；**其余路径一字不变** | 已落地 |

## 4. 线协议

### 4.1 SSE `plan_artifact`（已落地）

```json
{"v":1,"plan_artifact":{"plan_id":"pa_0123456789abcdef","no_task":false,
 "steps":[{"id":"s1","description":"读 README 并改那一段"}],"revision":42}}
```

线上实际编码是 **AG-UI**（`default_encoder()` 是 `V2Encoder`），即：

```json
{"type":"CUSTOM","customType":"plan_artifact",
 "data":{"planId":"pa_…","noTask":false,"steps":[{"id":"s1","description":"…"}],"revision":42}}
```

下发规则（`src/chat_job_queue/plan_artifact_sse.rs` 的 `frame_line`）：

- **只看本回合生效的 `session_mode`**（请求 > 会话持久值 > 角色默认 > 配置默认），`plan` 之外一律不发；
- 取本轮最后一条 `user` 之后**末条不带 `tool_calls` 的 assistant**；解析失败 ⇒ 不发帧；
- 用 **`parse_agent_reply_plan_v1_plan_mode`**（与门控同一个解析口，见 D7）：Plan 模式允许多步，
  用别处的固定单步解析口会把分步方案判成非法 ⇒「正文有计划、SSE 没计划卡」；
- 解析只认**可见正文**（`message_content_as_str`），**不合并思维链**：终答门控走的是
  `parse_agent_reply_plan_v1_from_assistant_message`（合并 `reasoning_content`，因为有些网关把
  JSON 放进思维链），但那是**校验**口径；发帧是给用户**确认**用的 —— 正文里没这段话就不该弹确认卡；
- `revision` 是**落盘后**的会话 revision，与紧邻的 `conversation_saved.revision` 同值；
- **缺帧是合法回合**（模型没给结构化计划 / 非 Plan 模式 / Plan 下已降级）：消费方不得报错、不得重试；
- 帧在 `conversation_saved` 之后、`stream_ended` 之前；不进模型上下文。

`steps[]` 只带 `id` / `description`：`workflow_node_id` 与 `executor_kind` 是工作流反思路径的
校验件，Plan 产物不涉及，**不**进线协议（也不参与 `plan_id`）。

### 4.2 请求字段 `plan_confirmation`（已落地）

顶层键 `plan_confirmation`（`PlanConfirmationBody`）已加入 `CHAT_REQUEST_BODY_ALLOWED_KEYS`
（**字母序二分数组**，插错位置会静默判成未知字段）：

```json
{"message":"…","conversation_id":"…","session_mode":"act","plan_confirmation":{
  "plan_id":"pa_…","expected_revision":42,
  "steps":[{"id":"s1","description":"读 README 并改那一段"}]}}
```

服务端（`web/chat_handlers/chat/{turn_build,enqueue}.rs` +
`cm_agent::plan_artifact::confirmation`）：

1. `steps` 形状校验（1～12 步、`id` 语法/去重/无首尾空白、`description` 非空且 ≤ 2000 字符、
   未知字段拒绝）→ 非法 `PLAN_INVALID`；`plan_id` 须 `pa_` + 16 位**小写**十六进制。
2. **必须同时 `session_mode: "act"`**（D8）：否则 `PLAN_CONFIRMATION_REQUIRES_ACT` ——
   服务端**不**因为「你确认了计划」就改会话模式或抬权限。
3. 在**会话 canonical** 里核对（D9）：`expected_revision` 给了且与当前不符 → `PLAN_STALE`；
   `plan_id` 用 `find_confirmed_plan_in_messages` **重算**比对（与 SSE 下发同口径：只看 assistant
   **可见正文**、`parse_agent_reply_plan_v1_plan_mode`）→ 找不到 `PLAN_NOT_FOUND`（新会话同理）。
4. 把（可能被编辑过的）`steps` 合并进本轮 user 文本（`merge_user_text_with_plan_confirmation`：
   一个 `agent_reply_plan` JSON 围栏 + 「按此顺序执行」），随后就是**一条普通 Act 回合**。

`message` 可以为空（只点「确认」）—— `EMPTY_MESSAGE` 判定已把「带 `plan_confirmation`」算作有效载荷。
`expected_revision` **省略**表示不做防过期比对（允许，但不推荐）。

## 5. 错误码（已落地）

| 码 | 含义 | 前端 |
| --- | --- | --- |
| `PLAN_NOT_FOUND` | 该 `plan_id` 在当前会话（或当前构建）里找不到 | 提示「计划已失效，请重新生成」 |
| `PLAN_STALE` | `expected_revision` 落后（会话被 `/chat/branch` 截断或又有新回合） | 提示刷新会话后重试 |
| `PLAN_INVALID` | `steps[]` 不合法（空 / 超 12 步 / id 语法 / 重复 / 未知字段 / `plan_id` 形状） | 就地表单校验提示 |
| `PLAN_CONFIRMATION_REQUIRES_ACT` | 带 `plan_confirmation` 但没同时声明 `session_mode: "act"` | 提示先切到 Act 再确认（**不**自动切） |

全部为 **400**，且不复用 `CONVERSATION_CONFLICT`（那是「写冲突」，处置不同）。

| # | 决策 | 取值 | 状态 |
| --- | --- | --- | --- |
| D8 | **模式**：确认是否自动切 Act | **不切**。带 `plan_confirmation` 的请求必须**自己**声明 `session_mode: "act"`，否则 400 `PLAN_CONFIRMATION_REQUIRES_ACT` —— 「不替用户拍板」是硬口径，也避免半执行（只读 caps + 已确认计划）这种自相矛盾态 | 已落地 |
| D9 | 核对口径 | `plan_id` 在 canonical 里按**可见正文**、`parse_agent_reply_plan_v1_plan_mode` **重算**（与 SSE 下发同口径）；`expected_revision` 可选，给了就严格比对 | 已落地 |

## 6. 分片与进度

| 片 | 内容 | 状态 |
| --- | --- | --- |
| A | Plan 模式**要求**结构化计划（`PlanRequirementSource::SessionModePlan`）+ 耗尽**降级**为正文 + 步数放宽到 12（D7） | **已落地** |
| B | SSE `plan_artifact` + `plan_artifact_id` + 分类/AG-UI/SDK 清单 + 金样 + 文档 | **已落地** |
| C | `plan_confirmation` 请求字段 + 四个错误码 + canonical 核对 + 注入执行 | **已落地** |
| D | Client 仓：`parser_v2` / `sse_dispatch` 接 `plan_artifact`（本仓 golden 与两份协议文档已备齐）+ 计划卡 UI | 未做（另一仓） |

切片 A 落地时避开的两个坑（勿退回去）：

- 现有 `PlanRewriteExhausted` 路径会 **SSE error + break**（`outer_loop_reflect.rs`）—— Plan 模式必须在
  门控里就**降级**（`FinalPlanGateRoute::SemanticsFailedRewriteExhaustedDegraded` + `StopTurn`），
  否则会把一条本可用的回答变成失败回合；
- `agent_reply_plan` v1 在别处是**固定单步**，直接用会把 Plan 的「分步方案」判成 `TooManySteps` 并反复
  重写 —— 因此 Plan 走自己的校验/解析口（D7），门控与 `plan_artifact` 帧都换过去。

## 7. 其余口径

- **非流式 `POST /chat`**（`/chat/async` 同）**不**下发 `plan_artifact`：它是 SSE 面事件。JSON 路径
  没有 SSE 通道，客户端要计划就改用 `/chat/stream`。
- **历史与导出**：canonical 保留正文内嵌 JSON（既有行为）；`projection=display` 仍渲染为有序列表。
  Client 两侧按本口径读：历史里的计划**不可确认**，只有本轮流里的 `plan_artifact` 帧可确认。
- **与 #840 的关系**：`#840`（Act 主路径 P–E–V）若将来定下新的计划结构，本设计的 `plan_artifact`
  只换内部取值，`plan_id` 口径与帧形状不必变。

## 8. 非目标

- 不在 Client 侧发明计划语义；不自动从 Plan 跳 Act。
- 不做并行多计划、分支树、计划模板库。
- 不改 Ask / Act 的既有行为（含 Act 路径里 `agent_reply_plan` 的门控语义）。
