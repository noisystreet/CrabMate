# 上下文裁剪方案设计

**状态**：与当前实现同步的设计说明（会话同步管道以源码为准；分层 ReAct 专用裁剪另见下文关联文档）。  
**受众**：维护 `agent::message_pipeline`、`agent::context_window` 与 Agent 主循环的开发者。  
**权威实现**：`src/cm_agent/message_pipeline/`（**`sync_pipeline.rs`**：`apply_session_sync_pipeline` 顺序契约；**`transforms.rs`**）、
  `src/agent/context_window.rs`（**`prepare_messages_for_model`**、**`maybe_summarize_with_llm`**）。
**单轮预算**（墙钟 / LLM 次数 / Token 粗估；与 messages 体积裁剪正交）：
  **`src/cm_agent/turn_budget.rs`**（**`agent_turn` Operator** 共用 **`TurnBudgetCounter`**）。
**配置与环境变量**：键名与默认值以 **`docs/配置说明.md`**、`config/default_config.toml` 为准。

---

## 1. 目的与范围

### 1.1 文档目的

归纳 CrabMate **发往模型前**对会话 **`messages`** 的裁剪与压缩策略的设计要点：动机、分层、固定顺序、观测方式及演进边界，便于评审配置变更与新增管道步骤。

### 1.2 范围

| 包含 | 不包含（另见） |
|------|----------------|
| 进程内 `Vec<Message>` 同步变换（tool 压缩、条数/字符裁剪、孤立 tool、合并 assistant） | HTTP 层 **`stream_chat`** 内与其它绕过管道的拼装（应避免新增此类路径） |
| 可选「中间段 LLM 摘要」（**`maybe_summarize_with_llm`**） | 供应商网关适配（**`conversation_messages_to_vendor_body`**、vendor adapter）的完整枚举——仅描述其与裁剪的衔接关系 |
| **`GET /status`** 计数器与日志字段 | 前端展示策略 |

### 1.3 非目标

本文件**不**替代 `src/agent/message_pipeline/` 目录内注释；步骤顺序以源码 **`MessagePipelineStage`** 与 **`apply_session_sync_pipeline`** 为准。

---

## 2. 为何需要裁剪

1. **上下文上限**：消息总长超过模型窗口会导致报错、截断或隐性丢失末尾内容。  
2. **成本与延迟**：输入 token 与费用、首字延迟正相关。  
3. **工具输出体积**：`role: tool` 正文（命令输出、大 JSON）往往远大于自然语言轮次，若不先压缩再删条，易出现「条数很少但仍撑爆窗口」。  
4. **信噪比**：远期轮次对当前决策贡献通常低于近期轮次；在保留尾部的前提下压缩中部，是常见权衡。

---

## 3. 两阶段架构（必须区分）

设计上分为两步，**职责不同，勿混为一谈**：

### 3.1 会话同步（Session sync）

- **入口**：
  **`message_pipeline::apply_session_sync_pipeline`**（由 **`context_window::prepare_messages_before_model_call_sync`** /
  **`prepare_messages_for_model`** 调用）。
- **作用对象**：进程内会话 **`Vec<Message>`**（就地修改）。  
- **目标**：控制长度、压缩工具噪声、维护对话结构合法性（孤立 tool、相邻 assistant 等）。

### 3.2 供应商出站（Vendor body）

- **入口**：
  **`conversation_messages_to_vendor_body`** / **`normalize_stripped_messages_for_vendor_body`** 等（见 **`crabmate_llm::vendor_messages`**；
  根包经 **`message_pipeline`** 再导出）。
- **作用对象**：从会话切片构造 **`ChatRequest.messages`**，**不写回**会话 `Vec`。  
- **典型处理**：跳过 UI 分隔线 / 长期记忆注入展示条、按网关处理 **`reasoning_content`**、OpenAI 兼容 **normalize**、可选 **system→user** 折叠。

**原则**：会话侧裁剪解决「体积与结构」；出站路径解决「供应商兼容」。新增裁剪逻辑时默认落在 **会话同步**，除非明确只做 HTTP 层语义且不应改写会话 truth。

---

## 4. 会话同步管道顺序（契约）

以下顺序**固定**，实现见 **`apply_session_sync_pipeline`**；新增步骤须同步更新：

1. **`MessagePipelineStage`** 枚举  
2. **`message_pipeline/mod.rs` 模块文档**编号列表  
3. **`src/agent/message_pipeline/`** 模块文档（阶段顺序真源）  


当前顺序（与源码一致）：

1. 暂存 **`crabmate_timeline`**（不计入条数/字符预算），记录起点快照（观测）  
2. **`compress_tool_message_contents`**（**`tool_message_max_chars`**）  
3. **`trim_messages_by_count`**（**`max_message_history`**）  
4. 若 **`context_char_budget > 0` 或按 `llm_context_tokens` 推导的预算 `> 0`**（**`AgentConfig::effective_context_char_budget_for_pipeline`**
  取显式与推导的**更小非零**）：**`trim_messages_by_char_budget`** → 再次 **`compress_tool_message_contents`**
5. **`drop_orphan_tool_messages`**，再接回暂存的时间线旁注

**设计意图简述**：

- **先压 tool 再按条数删**：避免「轮次少了但单条 tool 仍极大」。  
- **字符预算后再压一遍 tool**：删旧消息后剩余 tool 仍可能触线。  
- **相邻 assistant 合并已移至供应商出站阶段**（[`conversation_messages_to_vendor_body`]），不在会话同步管道内执行，避免污染持久化消息粒度。

---

## 5. 可选 LLM 摘要（中间段压缩）

当 **`context_summary_trigger_chars > 0`** 且非 system 文本总字符超过阈值时，**`maybe_summarize_with_llm`** 可发起**无 tools** 的 `chat/completions`，
  将「中间段」折叠为一条 **`user.name=crabmate_context_summary`** 摘要（正文前缀 **`[较早对话已摘要，以下为压缩要点]`**），
  尾部保留 **`context_summary_tail_messages`** 条（细节见 **`context_window.rs`**）。该条**落盘并送模型**，**不**计入分叉用户序号，
    也**不**出现在 **`GET /conversation/messages`** 快照（与首轮工作区画像同类）。窗口裁剪/摘要命中时另发 `timeline_log`（`kind=context_trim`）
  并在回合结束写入 `crabmate_timeline`。

提示词：**`context_summary_system_file`** / **`context_summary_user_file`**（默认 **`config/prompts/context_summary_*.md`**；读盘优先，
  失败回退 **`include_str!` 嵌入**）。user 模板须含 **`{transcript}`**（缺失则运行时追加）；长度占位符 **`{max_tokens}`**（别名 **`{max_chars}`**）。
  默认骨架为「目标 / 已完成 / 未决 / 关键路径与错误」。桌面/deb 模板路径为 **`/etc/crabmate/config/prompts/`**（与配置键相对路径一致）。

**设计要点**：

- **额外成本与失败语义**：摘要是一次独立 LLM 调用，失败策略需在实现中保持可预期（勿静默丢历史）。  
- **幻觉风险**：摘要可能遗漏或歪曲约束；通过尾部保留条数、触发阈值与提示词约束缓解。  
- **与同步管道的关系**：摘要通常在同步裁剪**之后**执行（见 **`prepare_messages_for_model`** / **`prepare_session_messages_shared`** 调用链），
  具体顺序以源码为准。

### 5.1 与单轮预算（`TurnBudgetCounter`）联动

**`src/agent/context_budget_pressure.rs`** 供主 Agent 外循环与分层 Operator 共用：当 **`TurnBudgetCounter::budget_usage_percent`** ≥ **70%** / **90%** 时：

- 将会话同步管道的 **`context_char_budget`** 缩放至 **70%** / **50%**（下限 4096 字符）；
- 将 LLM 摘要触发阈值上限压至 **12288** / **6144** 字符（在 **`effective_context_summary_trigger_chars`** 基线上取 `min`）。

入口：**`prepare_messages_before_model_call_sync_with_budget`**、**`prepare_session_messages_shared`**（主路径；分层 Operator 入口已移除）。

### 5.2 模型可见的运行态提示（#1233）

压缩对模型**不能是静默的**：被删的历史不留痕迹，模型会把「没读到」当成「不存在」，于是重复读同一个大文件。
因此 `finalize_token_budget_compaction` 在两种**事件**发生时各追加一行：

| 事件 | 提示 |
|---|---|
| 纯删组（`removed_turn_groups > 0` 且未做 LLM 摘要） | `context: 已压缩 N 组历史（before … → after … tokens）；被移出的原文已不在当前上下文里` |
| 预算跨档（70% / 90%，`TurnBudgetCounter::claim_budget_notice_tier`） | `context: 本回合预算已用 …%` |

两条硬约束：

- **不新增消息**：提示写进已有 `system` 正文末尾（段落头 `[运行态提示]`）。视图必须保持「canonical 的删减」——
  `RemovedPrefix` 按 canonical 坐标归档，`归档 ∪ canonical[1..] == 完整历史` 也依赖它；插一条消息会同时破坏两者。
- **无事件不注入**：`system` 逐字不变，前缀缓存可复用。摘要路径不重复提示，因为
  `[较早对话已摘要，以下为压缩要点]` 已经说过。

提示幂等：每次先按段落头切出基线与已有行再重建，跨轮不累积。

提示的**措辞由能力派生**（单一判据 `context_window::ARCHIVE_RECALL_TOOL`）：当前没有面向模型的回灌工具
（`context_slice` 仍留到 L3），所以只陈述「被移出的原文已不在当前上下文里」；将来真加了回灌工具，
改那一个常量即可让文案指向工具名，不会再出现「说得到、做不到」（#1686 P0-2）。

---

## 6. 设计要点清单（评审用）

实现或改配置时建议逐项核对：

### 6.1 对话合法性

- **`tool_calls` / `role: tool`** 配对完整；删中间消息后不残留悬空 tool。  
- 裁剪后仍满足 **`normalize_messages_for_openai_compatible_request`** 一类契约。

### 6.2 预算口径

- **条数**（**`max_message_history`**）与 **近似字符**（**`context_char_budget`**）互补：条数控制轮次规模，字符抑制超长单条；二者与真实 token 仅为近似关系。  
- 若未来引入 **token 级预算**，应与现有顺序分层定义，避免多重裁剪冲突。

### 6.3 保留优先级（策略层）

- **System / 用户目标 / 近期轮次**通常优先于远古轮次。  
- **失败证据、验收结果、审批结论**是否必须留在窗口——业务上若关键，应在规则或摘要提示词中显式强调。

### 6.4 工具正文 vs 自然语言

- 优先压缩 **`crabmate_tool`** 信封内 **`output`**（首尾采样 + **`output_truncated`** 等元数据），非信封路径按前缀截断；便于模型知晓「保留比例」
  而非误以为全文可用。

### 6.5 多入口一致性

- Web / CLI / 分阶段路径统一经 **`prepare_messages_for_model`**（会话同步 + 可选摘要等）。
- **分层（已移除）**：原 Manager/Operator 曾走独立 `prepare_messages_for_hierarchical_*`；
  现行仅 **ReAct 外循环** 经 **`prepare_messages_for_model`** / **`prepare_session_messages_shared`**。

### 6.6 可观测性

- **`MESSAGE_PIPELINE_COUNTERS`**：**`trim_count_hits`**、**`trim_char_budget_hits`**、**`tool_compress_hits`**、**`orphan_tool_drops`**；
  **`GET /status`** 暴露累计值（进程级，非单会话）；
  **分层 Manager / JSON 修复 / 动态分解 / SmartRouter LLM 路由** 等路径在命中同步管道时同样递增这些计数器。
- **日志**：**`crabmate::message_pipeline=trace`** 输出逐步 **`session_sync_step`**。

### 6.7 安全与脱敏

- 裁剪与日志不得输出完整密钥或整条 Authorization；工具正文日志遵循 **`secrets-and-logging`** 仓库规则。

### 6.8 厂商与出站衔接

- **`reasoning_content`**、**`fold_system`** 等在出站阶段处理；会话侧勿过早丢弃下游仍需要的字段，除非已与 **`LlmVendorAdapter`** 策略对齐。

---

## 7. 配置索引（查阅用）

具体默认值、环境变量前缀与 clamp 范围以 **`docs/配置说明.md`** 为准，常用键包括：

- **`tool_message_max_chars`** / **`CM_TOOL_MESSAGE_MAX_CHARS`**  
- **`max_message_history`** / **`CM_MAX_MESSAGE_HISTORY`**  
- **`context_char_budget`** / **`CM_CONTEXT_CHAR_BUDGET`**  
- **`context_summary_trigger_chars`**、**`context_summary_tail_messages`** 等 **`CM_CONTEXT_*`**

---

## 8. 与其它设计文档的关系

| 文档 | 关系 |
|------|------|
| **`docs/design/context_window_management_react_pruning.md`** | 面向 **`hierarchy`** Operator **ReAct** 的长循环裁剪（**状态：待实现**）；与本文全局 **`message_pipeline`** 互补，落地时应复用 **`context_window`** / **`message_pipeline`** 能力，避免第二套条数字符逻辑。 |
| **`docs/design/agent_state_management.md`** | 更广义的会话/产物状态；与裁剪正交。 |
| **`docs/开发文档.md`** | 架构概要入口；管道细节以本文 + `message_pipeline` 源码为准。 |

---

## 9. 演进建议（非承诺）

1. **分层 ReAct**：实现 **`context_window_management_react_pruning.md`** 时优先 token 估算与 **`prepare_messages_for_model`** 挂钩。  
2. **契约测试**：固定 fixture 覆盖「条数边界、超长 tool、孤儿 tool、摘要触发」等回归场景。  
3. **长期记忆 / 向量检索**：与裁剪顺序协调，避免重复注入或互相覆盖（参见 **`docs/待办清单.md`** 记忆相关条目）。

---

## 10. 修订记录

| 日期 | 摘要 |
|------|------|
| 2026-05-01 | 初版：会话同步契约、两阶段架构、设计要点与关联文档。 |
| 2026-05-02 | 分层 Manager / JSON 修复 / 动态分解 / SmartRouter：`prepare_messages_for_hierarchical_llm_sync` 与主路径 **`message_pipeline`** 对齐；§6.5/6.6 多入口与观测说明更新。 |
