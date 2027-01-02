# 设计文档索引（`docs/design`）

本目录沉淀 **专题设计**：ADR（架构决策）、设计草案、字段级契约、实施计划与运行手册。
架构总览见 [开发文档](../开发文档.md)，未完成事项见 [待办清单](../待办清单.md)。

**约定**：文件名后缀表示文档形态 —— `*_contract.md` 为字段级接口规格、`*_todo.md` 为实施计划、
`*_runbook.md` 为操作手册；其余多为 ADR 或设计草案。方案落地后请更新文档内状态；
已过期或被取代的文档移入 [`archive/`](archive/)。

## 1. Client / 双仓（8）

| 文档 | 说明 |
|---|---|
| [client_shell_split.md](client_shell_split.md) | ADR：官方 Client 与本仓「只维护 Server」（路径 A） |
| [client_shell_split_todo.md](client_shell_split_todo.md) | 官方 Client 拆分 — 执行计划（路径 A） |
| [client_ui_runtime_split.md](client_ui_runtime_split.md) | Client 承载 UI · Server 默认纯 API（运行时拆分） |
| [client_display_crate_sink.md](client_display_crate_sink.md) | ADR：展示 crate 下沉 Client（执行计划） |
| [client_contract_versioning.md](client_contract_versioning.md) | Client 契约发版与钉版本（Phase 1 + UI 钉清单） |
| [client_compat_matrix.md](client_compat_matrix.md) | Client ↔ Server 兼容矩阵（路径 A） |
| [client_turn_smoke_runbook.md](client_turn_smoke_runbook.md) | 三端真实回合冒烟（B3 Runbook） |
| [vscode_extension.md](vscode_extension.md) | 官方 VS Code 扩展：设计备忘与路线图 |

## 2. 后台工具任务（5）

| 文档 | 说明 |
|---|---|
| [background_tool_jobs.md](background_tool_jobs.md) | ADR：后台工具任务（background tool jobs） |
| [background_tool_jobs_contract.md](background_tool_jobs_contract.md) | 后台工具任务：字段级接口规格 |
| [background_tool_jobs_output_streaming.md](background_tool_jobs_output_streaming.md) | ADR：后台工具任务实时输出流 |
| [background_tool_jobs_output_streaming_contract.md](background_tool_jobs_output_streaming_contract.md) | 实时输出流：字段级接口规格 |
| [long_running_tool_execution_todo.md](long_running_tool_execution_todo.md) | 长耗时工具执行：待办（文末「仍开放」为现行口径） |

## 3. 工具系统（7）

| 文档 | 说明 |
|---|---|
| [tool_calling_evolution.md](tool_calling_evolution.md) | 工具调用层：对标开源 Agent 的演进方向（含薄封装收敛 §8.5） |
| [tool_thin_wrapper_candidates.md](tool_thin_wrapper_candidates.md) | 工具薄 CLI 封装：剩余家族候选盘点与判定（§8.5 配套） |
| [tool_runner_typed_migration.md](tool_runner_typed_migration.md) | `ToolRunner` Legacy → Typed 迁移：**已清零（2026-10-28）且 `Legacy` 变体已删除**（「不新增 Legacy」改由编译期保证）；保留孪生宏对照与逐条清单作历史。注意 `parse_tool_output`（原 `parse_legacy_output`，2026-10-28 去 legacy 命名）仍在服役（服务 `AsyncOnly` 与 Typed 下游回读），别当残留删掉 |
| [tool_outcome_pipeline.md](tool_outcome_pipeline.md) | 工具结果管线：用 `ToolOutcome` 消除「Typed → String → 启发式再解析」回环。**设计稿（#1143），未实现**。核心判断：`crabmate_tool_output` 头的「进程内通道」身份交给结构体，**线格式一字不改** |
| [tool_management_api.md](tool_management_api.md) | 设计草案：工具管理 API 补齐 |
| [permission_levels.md](permission_levels.md) | 工具权限等级（L0–L4）：S1–S8 已落地（S7 覆盖文件轴与命令轴）；**Client S5d 未做**；见该文头部状态与 §12 |
| [computer_use.md](computer_use.md) | `#1683` computer use：**Phase 0 已落地**（工具 / MCP 图片回灌 + 最近 N 张），Phase 1–3 为**草案**（等 Q1–Q4 拍板） |

## 4. 回合 / Agent 运行时（12）

| 文档 | 说明 |
|---|---|
| [agent_state_management.md](agent_state_management.md) | CrabMate Agent 状态管理设计 |
| [agent_autonomy_enhancement.md](agent_autonomy_enhancement.md) | Agent 自主能力增强路线：跨回合续航、证据化完成判定、子任务隔离、审批策略包 |
| [completion_judge.md](completion_judge.md) | 完成判定第 ② 层（LLM 语义判定）：锚点校验、判定/处置分离、可注入判定器 |
| [agent_turn_split.md](agent_turn_split.md) | Agent turn 拆分 |
| [agent_self_evolution_roadmap.md](agent_self_evolution_roadmap.md) | Server Agent 自进化能力增强路线 |
| [turn_host_decouple.md](turn_host_decouple.md) | 回合宿主解耦（Turn Host Decouple） |
| [turn_runtime_placement.md](turn_runtime_placement.md) | ADR：回合执行面落点（`crabmate-turn-runtime`） |
| [run_loop_state_ownership.md](run_loop_state_ownership.md) | 回合可变状态归属 |
| [per_state_machine_consolidation.md](per_state_machine_consolidation.md) | PER 编排：用显式状态机收拢分支 |
| [audience_critic_role.md](audience_critic_role.md) | 观众角色（侧向点评）：设计草案 |
| [multi_agent_collaboration.md](multi_agent_collaboration.md) | 多 Agent 协作：分层演进设计草案（L0–L4 与 A2A 定位） |
| [subagent_delegation.md](subagent_delegation.md) | 隔离上下文的子 Agent 委托（#839）：**P1 已落地、默认开**（#1389/#1394/#1395/#1397） |

## 5. 上下文 / 提示词（9）

| 文档 | 说明 |
|---|---|
| [context_trimming_scheme.md](context_trimming_scheme.md) | 上下文裁剪方案设计 |
| [context_window_management_react_pruning.md](context_window_management_react_pruning.md) | 上下文窗口管理（ReAct 循环裁剪） |
| [context_window_compaction.md](context_window_compaction.md) | ADR：上下文窗口压缩 — Token 主导 + 跨回合基线化 + 原文归档 |
| [context_usage_single_source.md](context_usage_single_source.md) | 回合输入用量的单一来源（#1347 S3）：**S3a+S3b 已实施**（用量单点 + SSE 口径拆分 + `/status` 预算） |
| [context_timeline_detail.md](context_timeline_detail.md) | 上下文时间线事件类型化（#1347 S4）：**S4a 已实施**（wire 字节不变）；**S4b 已决策不做**（见该文 §2.2） |
| [design_prompt_caching.md](design_prompt_caching.md) | Prompt Caching 支持 — 设计文档 |
| [system_prompt_assembly.md](system_prompt_assembly.md) | 系统提示词动态组装 |
| [tool_body_compression_staging.md](tool_body_compression_staging.md) | 工具正文压缩分档（#1327）：**方案待评审**；最新一条也被压、且不看窗口余量 |
| [handoff_brief.md](handoff_brief.md) | 移交摘要（#1496）：`TaskState.files` + 分区预算 brief；**已落地**（`e40f0f29`） |

## 6. 记忆 / 会话（5）

| 文档 | 说明 |
|---|---|
| [memory_management_api.md](memory_management_api.md) | 设计草案：长期记忆（memory）管理 API 补齐 |
| [memory_todo.md](memory_todo.md) | 长期记忆可视化面板 |
| [summarize_experience.md](summarize_experience.md) | 经验总结工具 `summarize_experience` |
| [summarize_experience_todo.md](summarize_experience_todo.md) | `summarize_experience` 待实现功能 |
| [conversation_management_api.md](conversation_management_api.md) | 设计草案：会话（conversation）管理 API 补齐 |

## 7. Web / UI 宿主（6）

| 文档 | 说明 |
|---|---|
| [web_host_extract.md](web_host_extract.md) | Web 宿主提取（modular monolith） |
| [web_host_p5_placement.md](web_host_p5_placement.md) | ADR：P5 — `chat_job_queue` / chat handler 贴近 web-host |
| [web_api_integration.md](web_api_integration.md) | Web API 第三方集成：架构备忘与增强方向 |
| [web_theme_presets.md](web_theme_presets.md) | Web 前端：多套预设主题（扩展 `data-theme`） |
| [web_tui_stream_to_opencode_style.md](web_tui_stream_to_opencode_style.md) | Web 聊天：OpenCode / OpenClaw 式流式跟底演进 |
| [workspace_git_status_projection.md](workspace_git_status_projection.md) | #1457 / #1498：`/workspace/git` 只读 git 状态投影（四态 + 脏摘要 + `?files=true` 文件清单；**已实施**，增补见该文 §12） |
| [workspace_git_write_routes.md](workspace_git_write_routes.md) | #1658：`POST /workspace/git/stage` 与 `POST /workspace/git/commit` 受控写入口（错误码分档、钩子与超时的三态、与 `GET` 共用投影；**已实施**） |
| [workspace_changelist_structured.md](workspace_changelist_structured.md) | #1656：变更集 `files` 的**条数上限 + 截断标志**与 `GET /workspace/changelog/diff`（单路径 diff，与 markdown 同生成器；**已实施**） |

## 8. 工程 / 基础设施（8）

| 文档 | 说明 |
|---|---|
| [crate_dep_policy.md](crate_dep_policy.md) | Crate 依赖策略（降低耦合） |
| [crates_io_single_package.md](crates_io_single_package.md) | ADR：单包 `crabmate` 发布到 crates.io |
| [sdk_facade.md](sdk_facade.md) | SDK 面与命令薄封装：**已实施完毕（S1–S6 六条线闭环，设计转入维护态）**；逐条切片与现状证据见该文 §2 / §10.1，Q1–Q6 已决（§11） |
| [user_data_dir.md](user_data_dir.md) | 本机用户数据目录（`~/.local/share/crabmate`）设计 |
| [e2e_real_llm_testing_architecture.md](e2e_real_llm_testing_architecture.md) | E2E 真实 LLM 自动化测试架构 |
| [ide_mode_roadmap.md](ide_mode_roadmap.md) | Web / 桌面内置 IDE 模式：完善规划 |
| [server_api_completeness.md](server_api_completeness.md) | ADR：Server API 完备度边界与演进基线 |
| [src_layout_shim_cleanup.md](src_layout_shim_cleanup.md) | `src/` 布局 shim 清理：**P0 已实施；P1–P3 待办** |

## 9. CLI / 运维（1）

| 文档 | 说明 |
|---|---|
| [ctl_workspace_unset.md](ctl_workspace_unset.md) | 声明可省略工作区、由同机 client 运行时设置：**已实现（#1183）**。语义：一实例一工作区（409 拒绝覆盖、空路径复位）、运行期绑定落盘到实例目录 `.workspace-bound`（不写回声明，`restart` / `supervise` 读回且优先于记录里的启动值）、未设置时工具面拒绝 `WORKSPACE_NOT_SET`（仅拦 `SyncDefault` 类工具）；待绑定语义只对 ctl 起的实例生效 |

## 已归档（`archive/`）

**仅作历史参考，不是实现索引**。每篇头部都有状态标注，三种口径：

- **已废弃** —— 所述能力已从本仓移除（如 D2.2 硬删的进程内 `repl` / `chat` / `tui`），只用于决策考古。
- **已采纳** —— 方案已落地，归档件仅记录设计来源；现行权威是实现所在的 `docs/` 文档。
- **已被取代** —— 能力迁往别处（如 Web UI 迁 Client 仓），以新位置的文档为准。

| 文档 | 说明 | 状态 |
|---|---|---|
| [TUI_CLI改造实施步骤.md](archive/TUI_CLI改造实施步骤.md) | CLI → TUI 改造实施步骤（与 Web 布局对齐） | **已废弃**：`repl` / `chat` / `tui` 随 D2.2 硬删，官方终端为 Client `crabmate-tui` |
| [tui_align_tauri_display.md](archive/tui_align_tauri_display.md) | 终端 TUI 对齐 Tauri / Web 展示规划 | **已废弃**：同上；展示对齐改跟 Client 远程 TUI / Web |
| [tui_chat_display_ownership.md](archive/tui_chat_display_ownership.md) | TUI 中区展示所有权（ADR） | **已废弃**：决策只适用于已删除的 `src/runtime/tui/` |
| [分层多智能体架构.md](archive/分层多智能体架构.md) | 分层多 Agent 协作架构：Manager + Operator + 多 Agent 群体 | **已废弃**：`src/agent/hierarchy/` 已整棵移除，现行恒为 ReAct 外循环 |
| [orchestration_decision_engine.md](archive/orchestration_decision_engine.md) | 编排决策引擎：从二元门控到多因子评分 | **已废弃**：`staged_planning_gate` 未作为现行路径保留 |
| [Web界面美化设计.md](archive/Web界面美化设计.md) | Web 界面美化（Leptos 前端） | **已被取代**：UI 源码在 Client 仓 `frontend/`；样式契约见 [web_theme_presets.md](web_theme_presets.md) |
| [代码库索引方案.md](archive/代码库索引方案.md) | 工作区统一代码索引与增量缓存 | **已采纳后移除**：曾实现为 `codebase_semantic_search` 与 `codebase_semantic_*`，**已于 #1634 随 `fastembed` 特性整体删除**（现仅存归档设计稿） |
| [web_ui_todo.md](archive/web_ui_todo.md) | Web UI 未来功能规划（设置页路由化、移动端适配等） | **已被取代**：Web UI 源码与实现计划在 Client 仓 `frontend/`；未落地条目（消息编辑重发 · 会话分支 · Reactions · Toast 等）随 UI 归 Client 仓跟踪 |
| [subprocess_session_tokio_migration_todo.md](archive/subprocess_session_tokio_migration_todo.md) | 子进程会话 tokio 化迁移：实施计划 | **已采纳**：PR0–PR4 已实施完成，权威是代码与该文「仍开放」 |
| [background_tool_jobs_todo.md](archive/background_tool_jobs_todo.md) | 后台工具任务：实施计划 | **已采纳**：核心链路 + `tool_job_finished` 补发已落地，权威是 ADR 与字段级契约 |
| [background_tool_jobs_output_streaming_todo.md](archive/background_tool_jobs_output_streaming_todo.md) | 实时输出流：实施计划 | **已采纳**：环形缓冲 + 输出端点已实现，权威是 ADR 与字段级契约 |
