# Changelog

All notable changes to **CrabMate** (this server repository) are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

中文说明：本文件以英文为主（与默认 [`README.md`](README.md) 一致）；面向使用者的中文入口见 [`README.zh.md`](README.zh.md)。
  发版时先在 **`[Unreleased]`** 积累条目，打 tag 前再切到版本分区。

## [Unreleased]

### Added

- **出站图片「只保留最近 N 张」：更旧的历史图降级成带路径的占位文本（#1683 Q5）。**
  此前 `seen` 只挡「同一次请求里同一路径重复」，跨回合的旧截图**每轮都重新 base64 一遍** ——
  屏幕 / MCP 截图这类一次回合好几张的工具开起来，token 与成本跟轮数线性涨。现在
  `MAX_INLINE_IMAGES_PER_REQUEST = 4`（`cm_llm/outbound_images.rs`，`0` = 关掉这道闸）：从最新一条
  消息往回数**不同的图片键**（**跨消息去重**：`user` / `tool` 角色的 `@` / `file://` 栅格图引用 +
  已有 `image_url` part；`seen` 只让同一路径内联一次，所以「N 张」也是不同图 —— 别的角色的 `@路径`
  不会被内联，不计），越界的旧消息里的图**降级成 `（历史图片已省略：只保留最近 4 张，此图见 @…）`
  占位文本** —— 不读盘、不占字节预算、也**不进 `seen`**（同路径在更新的消息里仍能内联）。
  **最新那条有图的消息里的图不计入 N**：否则一条带 5 张图的消息在 `N = 4` 下会被整条丢光。
  旧 **tool 消息**里的图同样降级，占位就地附在本条 tool 消息里（**不**插那条合成 `user` 图片消息 ——
  它的提示语说的是「附图」，那里并没有图）。非视觉网关行为不变。
  测试 5 个（降级 / 最新消息全给 / tool 路径不插合成消息 / 降级消息不毒 `seen` / cutoff 计数）。
  文档：`docs/开发文档.md`。

- **MCP 工具返回的图片不再被丢掉：`ContentBlock::Image` 落盘工作区 → `@路径` → 进视觉通道（#1683 Phase 0 收尾）。**
  此前 `content_to_text` 把 MCP 的 `Image` / `Audio` 块一律压成「图像/音频内容已省略」——「截图靠 MCP」
  的服务器（Playwright / desktop 类）等于让模型闭眼跑。现在图像块解码后落到
  `<workspace>/agent_space/mcp_images/<内容哈希>.<ext>`（同图只写一份；扩展名只认 png/jpeg/webp/gif，
  `svg` 仍压占位），结果文本里给 `@相对路径`，由 `#1684` 那条「`@路径` → 合成 `user` 图片消息」的出站
  通道打成 `image_url`。没有工作区 / 解码失败 / 超 16 MiB ⇒ 占位文本写明原因（不吞错，也不让整个 MCP
  结果变成错误）；音频块保持原占位。落盘走 `write_bytes_under_root`（`openat2` `RESOLVE_IN_ROOT` +
  `mkdirat` 链）—— 与 `create_file` 同一条工作区路径策略，`agent_space/` 若是指向工作区外的软链
  也不会把产物写到外面（AGENTS §4.6）。工作区根由 `try_short_circuit_dispatch` 传进 `call_mcp_tool`
  （未设工作区即 `None`）。**不**记进会话变更集（工具产物，与 `/uploads/` 附图同档）。
  新文件 `src/mcp/mcp_images.rs`；测试 10 个（落盘 5 / `content_to_text` 4 / 端到端 1）。
  文档：`docs/开发文档.md`。

- **`/user-data/llm-overrides` 也上乐观锁：`revision` + `ETag`/`If-Match` + 409 `USER_DATA_CONFLICT`（#1689）。**
  `PUT /user-data/llm-overrides` 此前是**整文件替换、无版本**（`#1621` 没覆盖到它）：任何持旧 / 不全视图的
  写者一次 PUT 就能抹掉别人的字段且不留痕迹——最先中招的是只由 Desktop「模型配置」页维护的 `saved_models[]`
  （客户端缓存冷启动为空 ⇒ body 带 `saved_models: []` ⇒ 列表消失，界面还提示「保存成功」）。现
  `LlmOverridesFile` 带 `revision: u64`（旧文件读成 0，每次成功写 +1）：`GET` 回 **`ETag: "<revision>"`**
  （与 body 的 `revision` 同值），`PUT` 可带 **`If-Match: "<revision>"`**，不符回 **409
  `USER_DATA_CONFLICT`** 且**不写盘**；缺省 / `*` = 无条件写（**旧 Client 行为不变**）；形状非法回 400
  `INVALID_IF_MATCH`。写路径换成 `save_llm_overrides_if_revision`（`flock` 跨进程排他锁里的
  read-compare-write，落盘前照旧剥 `saved_models[*].api_key`；无条件的 `save_llm_overrides` 已删，
  `None` 即无条件）。
  **顺带修掉读路径的同类写者**：遗留 `api_key` 的清洗写回原本是「拿读到的快照直接写、`revision` 照抄」——
  它自己就是持旧视图的写者（会把别人刚写的字段抹掉、还把 `revision` 拽回去）。现在同样进锁、内容变了
  就 +1 并把新值回给读者。**未做**部分更新（`PUT` 仍是整份替换，「缺席字段 = 不动」那条不采纳）；
  Client 义务（读 `ETag` → 带 `If-Match` → 409 重读并重试）与 `#1621` 同。测试 5 个（store 条件写冲突 /
  并发不丢修订号 / 清洗抬版本；handler 过期 `If-Match` 409 且 `saved_models` 不丢 / 形状 400）。文档：
  `docs/命令行与路由.md`(+en)、`docs/design/user_data_dir.md` §7.1、`docs/命令行契约.md`(+en)、
  `docs/openapi.json`。

- **工具输出里的图片回灌模型：`tool` 消息附图 → 合成 `user` 图片消息（#1684）。**
  此前只有 `role: "user"` 的 `@路径` 栅格图会被打成 `image_url`（`outbound_workspace_images::attach_workspace_image_refs`
  一进来就 `msg.role != "user"` 返回），工具（截图 / 渲染 / 图表）产出的图只以纯文本路径留在上下文里，模型看不见。
  现在 `rewrite_messages_for_vendor` 会为 **`role: "tool"` 正文里的 `@` 栅格图**插入一条合成 `user` 消息承载——
  不能塞进 tool 消息本身（OpenAI 兼容协议的 `tool` 角色 `content` 只收文本，带 `image_url` 会被严格网关拒收），
  插入点也钉在**一整块连续 tool 消息之后**（否则打乱 `assistant.tool_calls` ↔ `tool` 位次）。
  与 user 消息共享同一个出站预算（`MAX_INLINE_IMAGE_BYTES`），并在**一次请求内按路径去重**（`seen`：历史每轮重发，
  同图重复内联只是白烧上下文）；非视觉网关、未设工作区、或全部读盘失败时
  **不插入任何消息**（给用户发言写的「不支持视觉」占位不套到工具输出上）。纯出站，不落盘、不改会话历史。
  已知权衡：tool 输出里**任何**被提及的 `@栅格图` 都会附图（不只「自称截图」的那类）；跨回合「只保留最近 N 张」
  仍未做（#1683 Q5）。
  测试 7 个：附图落位 / 连续 tool 只插一条 / 同路径只内联一次（tool 与 user 各一）/ 非视觉网关不插 /
  读盘失败不插 / assistant 仍不附图。文档：`docs/开发文档.md`。

- **会话变更集结构化：`files` 条数上限 + `GET /workspace/changelog/diff`（#1656）。**
  `#1655` 落地的 `files`（`path` + `status` + `hunk_count`）与 `revision` 已经满足 issue 的大半验收
  （3 条状态、不依赖正文解析、删除项可识别、只读）；本轮补剩下两条：
  **① 条数上限与截断标志**：`GET /workspace/changelog` 加 `files_total`（全量条数）/ `files_limit`
  （生效上限 = `CHANGELOG_FILES_LIMIT` = 500）/ `files_truncated`（= `files.len() < files_total`）——
  **超限不静默截断**。`files` 只按**条数**裁、`markdown` 仍按 `session_workspace_changelist_max_chars`
  （字符）裁，两个预算互不裁剪；`entries_of_limited` **先截断再算 `hunk_count`**（逐文件 `TextDiff`）。
  **② 单路径 unified diff**：新路由 `GET /workspace/changelog/diff?path=<p>`（只读、受保护）回
  `{revision, path, status, hunk_count, diff, diff_truncated}`——**按需**给，不塞进列表（默认 12000 字符预算
  塞不下几个文件的 diff；500 条 × 6000 字符最坏 3 MB）。`diff` 与 markdown 里那块**同一个生成器**
  （新抽 `changelist::unified_diff_for` + `UNIFIED_DIFF_MAX_CHARS = 6000`），所以 `@@` 段数**恒等于**
  `hunk_count`；截断时给前缀并置 `diff_truncated`（不把截断藏进文案）。`path` **原样查表**（不 trim 不规范化、
  不做路径解析）：查不到 404 `CHANGELOG_PATH_NOT_FOUND`，空串 400 `WORKSPACE_PATH_EMPTY`。
  `changelist.rs` 的 `mod tests` 移到 `changelist_tests.rs`（加了用例后越过 fn-nloc 的 920 行上限）。
  文档：`docs/命令行与路由.md`、`docs/en/CLI.md`、`docs/开发文档.md`、`README.md`(+zh)、
  `docs/openapi.json`；设计 `docs/design/workspace_changelist_structured.md`。

- **工作区 git 的受控写入口：`POST /workspace/git/stage` 与 `POST /workspace/git/commit`（#1658）。**
  补上 `GET /workspace/git` 之后「能看不能写」的那一半：暂存（`paths` 或 `all: true`，**二选一**；都给了 /
  都没给 / `paths` 空数组 → 400 `GIT_STAGE_REQUEST_INVALID`）与提交（`{message}`，经 **stdin** 交给
  `git commit --file=- --cleanup=whitespace`，message 以 `-` 开头也不当选项）。**不**做空提交、**不**替你
  `add -A`、**不**代填身份、**不**在 detached HEAD 上提交，`--no-verify` 永不使用。四类拒绝各有自己的码
  （`GIT_COMMIT_MESSAGE_EMPTY` / `GIT_COMMIT_NOTHING_STAGED` / `GIT_IDENTITY_UNCONFIGURED` /
  `GIT_HEAD_DETACHED`，另补 `GIT_INDEX_CONFLICTED` 与 `GIT_OPERATION_IN_PROGRESS`）；`git commit` 非零退出时按
  「HEAD 动没动」分成「确定未提交」（`GIT_COMMIT_FAILED`）与「可能已提交」（`GIT_COMMIT_UNKNOWN`），
  钩子输出截断片段（≤800 字符）放在 `ApiError.details[]` 里 `code = GIT_OUTPUT` 那条；超时（300 秒）单独一类
  `GIT_COMMIT_TIMEOUT`（**结果未知**，重读 `GET /workspace/git` 自证——服务端不会把超时写成「已提交」）。
  响应分别是 `{staged, status}` 与 `{oid, short_oid, status}`：`status` 是**写后重新探测**的投影（与
  `GET /workspace/git` 同形状且**恒带** `files`，并回写投影缓存，客户端紧接着的 GET 不会拿到 TTL 内的旧值）。
  判据取自 `GET` 的**同一份**投影（`git_projection::Projection` 字段放开到 `pub(crate)`），不另跑一套命令；
  含 U+FFFD（#1498 的非 UTF-8 lossy 遗留）或**首尾空白**（trim 后会命中另一个文件）的路径一律
  400 `GIT_PATH_UNSUPPORTED`：**不回写**，请到终端暂存。
  权限与既有工作区写路由同档（Bearer + 路径沙箱），**不**看 `permission_level`；**不**暴露成工具
  （写侧 git 工具此前已按薄封装收敛降级为 `run_command`）。新文件：`src/web/workspace/git_write.rs`
  （+ `git_write_tests.rs`）、`handlers_git_write.rs`（+ HTTP 冒烟）；设计见
  `docs/design/workspace_git_write_routes.md`。

- **会话标题：`PATCH /conversation/{conversation_id}` + `GET /conversation/messages` 回带 `title`（#1657）。**
  标题权威从 Client 侧栏挪到 serve 的会话记录（新增 `title` 列，`TEXT NOT NULL DEFAULT ''`，空串 = 从未写过显式标题）：
  Client 侧栏行的 `title` 自此是**缓存**（绑定了 `server_conversation_id` 的行以服务端为准，未绑定或 404 才回落本地）。
  **生效标题 = 显式优先，否则派生**自首条**真实**用户消息（判据取 `user_message_counts_for_branch_truncation`，
  与 `POST /chat/branch` 同一份「真实用户发言」定义）；口径只有一份，在 `cm_api_contract/conversation_title.rs`，
  `GET /conversation/messages` 与 `PATCH` 的响应都回 `title` + `title_source`（`explicit` / `derived` / `none`），
  TUI 与 Web 从此读同一个字。请求体 `{title}` 三态：字符串写入（`trim` 后校验，空 / 纯空白 / 含换行或控制字符 /
  超 200 **字符** → 400 `INVALID_CONVERSATION_TITLE`）、`null` 清除并回落派生、缺字段 400
  `EMPTY_CONVERSATION_TITLE_PATCH`；会话不存在 404（不 upsert）；同名重复写幂等。
  **与 `POST /conversation/state` 同属窄列写**：不碰消息、不 bump `revision`（改标题不会让进行中回合的落盘变成
  `CONVERSATION_CONFLICT`），回合落盘也不会覆盖 `title`。不动 `SSE_PROTOCOL_VERSION`。
  设计翻案记录见 `docs/design/conversation_management_api.md` §2.1；文档同步 `docs/命令行与路由.md`、
  `docs/en/CLI.md`、`docs/开发文档.md`、`README.md`、`README.zh.md`、`docs/openapi.json`。
  新文件：`src/cm_api_contract/conversation_title.rs`、`src/web/conversation_title/`（handler + HTTP 冒烟）、
  `src/conversation_store/title_tests.rs`。

- **会话工作区变更集：允许还原到「会话内首次触碰」基线（#1655）。**
  新增 `POST /workspace/changelog/restore`：把 `WorkspaceChangelist` 记的 `baseline` 写回磁盘（**不碰 git**，非 git 工作区同样可用）
  —— `baseline` 不存在（会话内新建）→ 删除该文件；`current` 不存在（会话内删除）→ 写回基线；磁盘已等于基线 → `skipped`（幂等）。
  **要么全做要么不做**：先逐路径校验磁盘现状（须等于记录的 `current`，或已等于 `baseline`），任一不符 → 409 `RESTORE_CONFLICT`
  （点名冲突路径）且一个文件都不写；`expected_revision` 对不上 → 409 `CHANGELIST_REVISION_MISMATCH`；`paths` 给了必须都在变更集里
  （否则 400 `INVALID_RESTORE_PATHS`）。响应 `{revision, restored[], deleted[], skipped[], residual?}`（`revision` 有实际改动才 +1；
  `residual` = 还原后仍 dirty 且**不在**变更集里的路径，best-effort，非 git 工作区省略该键）。
  `GET /workspace/changelog` 同时加**结构化** `files`（`{path, status}`，`status` = `added` / `modified` / `deleted` / `unchanged`）
  —— Client 不必再解析 Markdown；`diff` / 截断标志 / 规模上限归 #1656。
  **只还原变更集里的路径**（`run_command` 等没走 `record_mutation` 的改动不在范围内）；权限与既有工作区写路由同档
  （Bearer + 路径沙箱，**不**看 `permission_level`——那是 agent 回合的工具面）。
  记账：变更集仍是**进程内**的（serve 重启后没有可还原对象），hunk 级还原与持久化留 follow-up。
  文档：`docs/命令行与路由.md`、`docs/en/CLI.md`、`docs/开发文档.md`、`README.md`(+zh)、`docs/openapi.json`。

- **会话工作区变更集：落盘 + 按 hunk 还原（#1655 PR2）。**
  - **持久化**：新增 `crabmate_changelist` 表（与会话共库 `conversation_store_sqlite_path`、同 TTL 淘汰），
    `WorkspaceChangelistRegistry` 加 `ChangelistPersistence` 端口（`SqliteChangelistPersistence`）：每次
    `record_mutation` / 还原都写穿，取某作用域时缺则**懒加载** ⇒ 重启 `serve` 后 `revision` 连续、仍可还原。
    内存会话后端不落盘（行为同 PR1）。
  - **hunk 级还原**：`GET /workspace/changelog` 的 `files[i]` 加 `hunk_count`（当前 diff 的 `@@` 段数，
    与 markdown 的 diff 块同分组 `grouped_ops(3)`）；`POST /workspace/changelog/restore` 请求体加
    **`hunks: [{path, indices}]`**（与 `paths` 二选一，同时给 400）；只支持 `modified` 文件（新建 / 删除 → 400）、
    下标越界 → 400、同路径重复取并集；落盘的是**混合**文件、`current` 随之更新（`commit_restore`）、
    响应在 **`hunks_restored`** 回报。冲突 / 过期 / 要么全做要么不做 与整文件同口径。
  - 文档：`docs/命令行与路由.md`、`docs/en/CLI.md`、`docs/开发文档.md`、`docs/openapi.json`（bless）。

### Changed

- **定时任务改用 `croner` + 自建 `tokio` 定时循环，移除调度库 `tokio-cron-scheduler`。**
  `serve` 只用「按 cron 表达式触发一个 async 闭包」这一件事，调度库捎带的时区库（`chrono-tz`）、
  任务 uuid、运行时增删与作业锁全是白付成本。解析选项沿用其内部同款
  （`CronParser::builder().seconds(Seconds::Required).dom_and_dow(true)`）⇒ **配置串语义不变**：
  六段秒级、UTC、每次触发独立 `spawn`。启动校验（`cm_config::scheduled_agent_task`）改走
  `web::cron_scheduler::parse_schedule_cron`，与运行时触发同一入口，两处口径不会再漂。
  `Cargo.lock` 净减 5 个包（`tokio-cron-scheduler` 0.15.1 / `chrono-tz` **0.10.4** / `phf` 0.12.1 /
  `phf_shared` 0.12.1 / `num-derive` 0.4.2；`chrono-tz` 0.9.0 仍由 `tokei` 构建链保留，另计）；
  `croner` 原本就在树里（经调度库间接拉入），改为直接依赖。
  测试 6 个（六段解析与下次触发时刻 / 五段必拒 / `inclusive=false` / 配置定稿期校验 /
  `sleep_until_utc` 的未来等待与过期立即返回）。文档：`docs/配置说明.md`、`docs/待办清单.md`。

- **非视觉网关下，工具输出里的图片也会有说明（`#1683` 验收第 1 条收口）。**
  此前只有用户发言会补 `FLATTEN_PLACEHOLDER`，工具输出（含 MCP 图像块）在非视觉网关下**什么都不说** ——
  模型只看到 `@路径`，不知道图片没送到。现在 tool 消息**就地**附一句工具口径的 `TOOL_FLATTEN_PLACEHOLDER`
  （「工具输出了图片，但当前模型不支持视觉输入。」）：不复用用户那句（「用户发送了图片」套在工具输出上是
  假话），也不插合成 `user` 图片消息。非视觉下的用户发言行为不变（仍 `FLATTEN_PLACEHOLDER`）。
  另补 `docs/design/computer_use.md`（`#1683` Phase 1–3 草案：开关 / 审批 / 沙盒冲突 / 坐标约定 + 待拍
  Q1–Q4）与 `docs/待办清单.md` 的 `#1683` 记账。

- **完成判定的「本窗口有没有成功的工具」收敛到单一真源（#1681）。**
  `outer_loop_window_has_any_successful_tool` 不再自备文本判据 `text_reports_zero_exit_code`
  （「正文里出现过 `退出码：0` 就算成功」），改读第 ① 层 `EvidenceSet::collect(window)`——
  与 completion judge 的输入同一份证据、同一片窗口（`messages_slice_since_last_real_user`）。
  顺带修掉两道门对同一条结果给出相反结论的旧账（`退出码：1\n退出码：0`：旧纠偏门算成功、
  judge 输入算失败）。**无信封的历史行**改为只认解析出的**数值退出码**（`exit_code == Some(0)`），
  不再采信 `parse_tool_output` 的文本兜底 `ok`（它含「没看到错误前缀就算成功」的第 ④ 级 fail-open，
  会把 `expected exit code: 0, got 1` 判成功）。方向是 fail-closed：漏判只多跑一轮，不会谎报完成。

- **`cargo audit` 恢复裸跑：`zbus` 升到 5.19.3 修 `RUSTSEC-2026-0752`，并撤掉 `RUSTSEC-2026-0724` 的 ignore。**
  `zbus 5.19.2` 被 2026-12-31 的新 advisory 命中（「A deadlock can stop a D-Bus service from
  answering calls」，CVSS 5.5，补丁 `^5.19.3` / `>=6.12.0`）。本仓这条链只接受 zbus ^5
  （`keyring 4.2.0` → `zbus-secret-service-keyring-store 1.0.0` → `secret-service 5.1.0`），
  故取 `^5.19.3` 这一支，只动锁文件：`zbus` / `zbus_macros` 5.19.2 → **5.19.3**
  （`cargo update -p zbus --precise 5.19.3` 还会把 `windows-sys` / `getrandom` 的激活依赖记录
  重新解析一遍，这里手工只改这两条，diff 4 行；`cargo check --locked --all-targets` 通过）。
  5.19.3 同时满足 `RUSTSEC-2026-0724`（补丁 `^5.19.1`）与 `RUSTSEC-2026-0740`，于是 CI 的
  `cargo audit --ignore RUSTSEC-2026-0724` 与 `deny.toml` 的 `[advisories] ignore` 已无对象，两处一起删
  （`docs/待办清单.md` P0 那条同时删）。余下 9 条 `unmaintained` warning 仍是上游无补丁版本，
  不阻塞 `cargo audit` 退出码。

- **「终答缺失」判据放宽到「非空」——撤掉 24 字符的绝对下限（#1669）。**
  `outer_loop_has_visible_final_answer_since_last_user` / `outer_loop_assistant_lacks_visible_final_answer`
  原先要求 assistant 正文（`trim` 后）≥ `OUTER_LOOP_MISSING_FINAL_ANSWER_MIN_CHARS`（24，常量已删）才算
  「有可见终答」，于是用户明确要求极短回答时（「只回复那一行」）11 字符的终答被判「没有终答」，
  连注两次【编排纠偏】、白烧 1–2 轮（真机：kimi-k3.2-flash / mimo-v2.6-pro 各 4 轮 → 放宽后 2 轮）。
  纠偏文案同步去掉「或过短」（「…但助手终答为空。…」）。
  **不影响早停**：停不停轮仍由第 ② 层 judge 定，本判据只决定「要不要再催一次」；带 `tool_calls`
  的过程叙述依旧不算终答（#1414）。**已知代价**：非空但无信息量的答复（`好的` / `Done.`）从此放行。
  新增两个用例（短非空正文算终答 / 纯空白不算）。

### Fixed

- **删组提示向模型承诺了做不到的能力（#1686 P0-2）。**
  `finalize_token_budget_compaction` 的「已压缩 N 组历史」提示原本写死「原文可用归档回灌」，
  但归档只对分支 re-expand / `GET /conversation/messages?include_archive` / `/uploads` 扫描可见，
  **模型侧没有任何工具能取回**（`context_slice` 仍留到 L3）。现在措辞由能力判据
  `ARCHIVE_RECALL_TOOL`（单一来源，当前 `None`）派生：无工具时只陈述「被移出的原文已不在当前上下文里」，
  有工具时指向工具名。抽纯函数 `removed_groups_notice` 并新增用例覆盖两侧；
  文档同步 `docs/design/context_trimming_scheme.md` §5.2。Issue #1686。

- **上下文 LLM 摘要的 transcript 超上限时「保头弃尾」（#1686 P0-1）。**
  `build_transcript_middle`（`src/agent/context_window/transcript.rs`）在
  `context_summary_transcript_max_chars`（默认 120000）
  溢出时走 `chars().take(cap - 80)`，而 transcript 按时间递增排列 ⇒ **保留最旧一段、丢掉离当前最近的一段**；
  这次摘要又会替换掉整个中间段，被丢掉的那部分既不进摘要也不在模型视图里（只剩归档表）。
  现在改为逐条渲染后**保尾**截断，并三层递降：**完整交互组边界 → 整条消息边界 → 按字符取尾**
  （省略提示前置并给出省略条数）。与 `tool` 正文降级同取向（保尾）。
  新增用例 `transcript_overflow_keeps_recent_groups` /
  `transcript_overflow_falls_back_to_whole_message` / `transcript_overflow_falls_back_to_char_tail`；
  `summary_transcript_excludes_tail_injections` 仍绿。
  文档：`docs/配置说明.md` / `docs/en/CONFIGURATION.md`。Issue #1686。

- **`crabmate e2e` 报告的「期望输出匹配」判错了对象（工具回合里恒 ❌）。**
  `expected_output_matched` 与 `final_output_preview` 取的是 `messages.last()`，而回合末尾会被追加
  非 assistant 的簿记消息（`context_inject` 的 system 标记、短答纠偏注入的 user 提示），于是真机工具回合
  跑出「成功 ✅ / 期望输出匹配 ❌ / 末条角色 system」——`success` 只看 `turn_result.is_ok()`，两者本不是
  一回事。现取**最后一条带正文的 assistant 消息**（`e2e_scenario::final_assistant_text`），预览与匹配同源；
  `last_role` 仍是字面末条，字段 doc 写明它不等于回复角色。新增 `src/e2e_scenario_tests.rs`
  （该文件此前 0 个测试）。回归来源：GLM-5.4 真机工具回合。

- **SSE 帧「静默丢弃」不再无声；收尾帧缺 `delta` 不再丢 `finish_reason`。**
  两处网关形状差异原先都是**一声不响**地丢整帧：① `StreamChunk` 反序列化失败直接 `return Ok(())`
  （无日志无计数）；② `StreamChoice.delta` 是必填字段，网关的收尾帧若只给 `finish_reason` 不给
  `delta`，该帧整帧被丢 → `finish_reason` 丢失 → 流被误判成「被切断」（`STREAM_TRUNCATED`）。
  现：`delta` 加 `#[serde(default)]`；反序列化失败计入 `SseStreamAccum::dropped_chunks`，
  首条打一条 warn（**不**中断流，也**不**透传原文，只给 120 字符 preview），消费结束时再打一条
  汇总，`chat completions 流式响应拼装完成` 那条 debug 也带 `dropped_chunks=`。
  `StreamToolCallDelta.index` **故意仍为必填**（按 0 兜底会把并行调用的 `arguments` 拼进同一个），
  缺 `index` 就走上面的计数。另把 `data:` **冒号后的空格改为可选**（SSE 规范即如此）：`data:{…}`
  原先被当成「非 data 行」静默忽略——连 `dropped_chunks` 都进不去（还没走到解析），现在与
  `data: {…}` 等价；`event:` / `: keepalive` / 空行仍跳过。补 18 个用例：
  `src/cm_llm/api/sse_parser_tests.rs`（TCP 拆包 / CRLF / `: keepalive` / 无换行残留行 / 坏帧计数 /
  只带 `finish_reason` 的收尾帧 / 缺 `index` / `arguments` 为 object / 分片拼装 / usage-only 帧 /
  `data:` 无空格 / 非 data 行跳过）与 `sse_turn_segment_emit.rs` 的 `merge_tool_call_deltas`
  5 个（分片、交错并行、id/name 重复、下标空洞、**index 每帧复位会塌成一个调用**这一已知限制的 characterization）。

## [0.11.0] - 2026-12-27

### Added

- **配置可发现性：`crabmate config get <key>` / `config show --effective [--json]`（#1640）。**
  `config get <key>`（TOML 平铺键名）按 **`LAYERS`** 顺序逐层读**原始载体**（内嵌 7 分片 → 用户 TOML
  （**带实际文件路径**）→ `llm_overrides.json` / 钥匙串 → CLI flag），报「哪一层写过 / 写成什么 / 写在哪」+
  最后写入的层；受监视的 5 个键另附**生效值**（与 `doctor` 的「配置层溯源」同源）。
  未知键给最近似候选，用的是「未知配置键」报错**同一套**表（`known_keys::<T>()` + `nearest_known_key`
  提成 `pub(crate)`）；**不新建键清单**，新增配置键自动可查。
  `config show --effective --json` 是新机器契约（`schema`=`crabmate.config.effective.v1`），
  **只承诺 `WatchedKey::ALL` 5 个键**；`config get` 给的是**写入值**，不是 `finalize()` 派生值（口径已写进
  `docs/配置说明.md`）。**裸 `crabmate config` 保持原样**（一行「配置检查通过」）——`Commands::Config`
  改成 `Config(ConfigCmd{sub: Option<…>})`，连带改 `help_argv` / `cli_contract` 的断言。
  `LayerTrace` 顺带把 user TOML 的**实际加载路径**带出来（原先 `merge_user_config_layers` 丢掉了它）。
  env 层命中用**约定**（`CM_` + 键名大写）+ `fixtures/env_override_keys.txt`（`env_override_guard.py` 守着的
  `CM_*` 键 golden）校验，命中时**点名变量名**；`env_overrides` 表驱动化留作 follow-up。
  新文件：`src/cm_config/written_layers.rs`（写入侧）、`src/runtime/cli_config_report.rs`（渲染）、
  `tests/config_provenance_cli.rs`（真进程 5 条）。文档：`docs/配置说明.md`、`docs/命令行与路由.md`、
  `docs/en/CLI.md`、`docs/命令行契约.md`（+ en）、`docs/开发文档.md`、CHANGELOG。

- **`crabmate doctor` 结论先行 + `--json`，`serve` 起完给下一步（#1639）。**
  默认视图**瘦身到 ≤ 15 行**、第一行就是结论（能跑 / 不能跑 + 阻塞 code），并给一行可复制的修复命令；
  `--verbose` 才是原来那 12 个全量块，`--json` 是**单行**机器可读（`schema`=`crabmate.doctor.v1`、
  `verdict`{ok, summary, blockers[], warnings[], next[]}、`blocks`{id: {title, lines}}、`block_order`）。
  判定口径：只有**硬阻塞**让 `ok=false`（`web_api_require_bearer=true` 但密钥空、工作区目录不存在）；
  `API_KEY` 未设 / 未配共享密钥 / 未开写工具审计 / 工作流文件校验失败是 `warnings`。
  块正文（`doctor_block_lines`）是 `--verbose` 与 `--json` 的**同一份数据源**，不另写第二份文案；
  这是 `cli_doctor.rs` 12 个 `print_doctor_*` 直接 `println!` 改成返回 `Vec<String>` 的原因。
  `serve` 监听成功后追加 3 行：`curl http://<addr>/health`、UI 在 Client 仓、模型密钥与 Web API 共享密钥是两回事。
  `src/runtime/cli_doctor_report.rs` 新文件（verdict + 精简视图 + JSON）；`tests/doctor_cli.rs` 用真进程钉住
  「≤ 15 行 / 结论先行 / `--json` 单行合法 / 三视图都不打印 bearer 明文」。文档同步 `docs/调试指南.md`、
  `docs/命令行与路由.md`、`docs/en/CLI.md`、`docs/命令行契约.md`（+ `docs/en/CLI_CONTRACT.md`，新增
  `doctor --json` 契约段）、`docs/开发文档.md`、`README.md`、`README.zh.md`、`man/crabmate.1`。

- **`/chat/stream` 的空闲心跳改成带 `data:` 的 `CUSTOM` 帧（#1620）。**
  此前用的是 axum `Sse::keep_alive(KeepAlive::default())`，发的只是**注释帧**（`: \n\n`，每 15 s）——
  注释不算 `data:` 负载，Client 的「多久没收到 `data:` 负载」上限（`SSE_NO_TERMINAL_PAYLOAD_CEILING_MS`，1 h，见 #780）
  看不到它，长工具静默时仍会攒到上限、被当成断流。现改发常量
  **`SSE_HEARTBEAT_FRAME = {"type":"CUSTOM","customType":"stream_heartbeat","data":{}}`**
  （`KeepAlive::new().interval(15s).event(Event::default().data(…))`；**不能用 `KeepAlive::text(..)`**，
  axum 0.8 的 `text()` 发的仍是 `comment`）。三个 `/chat/stream` 响应点（主路径 / 重连路径 / 内建命令单帧）共用 `sse_keep_alive()`。
  **不带 `id:`**、不经 `SseStreamHub`：不占 `id` / 重连环形缓冲槽位，也不参与 `stream_resume` 回放。
  两端都按忽略处理：本仓 `classify_ag_ui_sse_data` 认 `type == "CUSTOM"` 即 `handled`，
  Client `ag_ui_parser::dispatch_custom` 的 `_ => {}`（未知 `customType`）。**不动 `SSE_PROTOCOL_VERSION`**，
  金样 `fixtures/sse_ag_ui_golden.jsonl` 加一行；协议文档 `docs/SSE协议.md` / `docs/en/SSE_PROTOCOL.md` 同步。

### Changed

- **CLI `--help` 信息架构（#1638）：`--web-ready-json` 变主名、`serve` 位置参数 `PORT` 删除（BREAKING）、子命令分层、doc 注释去掉 Markdown。**
  - **BREAKING**：`crabmate serve 8080` 不再可用（位置参数 `PORT` 已删），改用 `--port 8080`（clap 报未知参数）。
  - `--web-ready-json` 为主名，`--desktop-ready-json` 退为 `visible_alias`（**仍接受**、未删；老脚本不用改）。
  - 子命令列表改为按「日常」（serve / config / doctor / web-bearer / models / probe / save-session）在前、
    运维与开发在后排序（`display_order`），后 8 项的 about 带 `【运维与开发】` 前缀 —— clap 4 的子命令列表
    只有一个标题（`subcommand_help_heading`），不能按子命令分组。
  - 面向终端的 doc 注释去掉 `**` 与反引号；`man/*.1` 已重生成；`tests/fixtures/cli/parse_contract.json` 里
    两条位置参数 `PORT` 用例随之删除（新增断言：位置参数被拒、旧旗标名仍作为别名解析）。

- **用户数据加乐观锁：`revision` + `ETag`/`If-Match` + 409 `USER_DATA_CONFLICT`（#1621）。**
  `PUT /user-data/prefs` 与 `PUT /user-data/workspaces/current/sessions` 此前是**整表覆盖**、无版本 —— 多窗口 / 多进程
  各写一次时先到者的改动被静默丢掉（桌面多窗口即踩到）。现文件带 `revision: u64`（旧文件读成 0，每次成功写 +1）：
  `GET` 回 **`ETag: "<revision>"`**（与 body 的 `revision` 同值），`PUT` 可带 **`If-Match: "<revision>"`**，不符回
  **409 `USER_DATA_CONFLICT`** 且**不写盘**；缺省 / `*` = 无条件写（**旧 Client 行为不变**）；弱 ETag / 列表 / 乱码回
  **400 `INVALID_IF_MATCH`**（新错误码，进 `error_codes` 与 `docs/命令行契约.md`）。写路径改为 `flock` 跨进程排他锁里的
  read-compare-write（`save_prefs_if_revision` / `save_web_sessions_if_revision`；无条件的 `save_prefs` / `save_web_sessions`
  入口已删，`None` 即无条件）；`prefs` 拆两种读法：`load_prefs`（进程内稳定快照，system prompt 用）与
  `load_prefs_fresh`（直接读盘、不写缓存，`GET /user-data/prefs` 用）。
  CORS 暴露 `etag`、预检放行 `If-Match`。**客户端义务**（读 ETag → 带 If-Match → 409 重读并重试）在 Client 仓另开 issue。

- **`crabmatectl start <name>` 省略 `--workspace` 时改用 `instances.toml` 的声明值，并回显 workspace 来源（#1629）。**
  此前「声明里写了 workspace」的实例会报 `missing_workspace`、逼用户把声明值再抄一遍 —— 而 `start --all` /
  `supervise --from-config` / `restart` 全都直接消费声明值，`start` 是孤例。现统一成一条来源优先级：
  `--workspace`（一次性覆盖）→ 声明 `workspace`（经 `Declaration::workspace_path()` 归一：`~` 展开 + 绝对化，
  与 supervise / restart 取同一个值）→ 运行期绑定 `.workspace-bound`（仅声明省略 workspace 时）→ 待绑定。
  **声明里没有该实例 / 声明不可读**仍报 `missing_workspace`；`run` 仍必填 `--workspace`。
  来源随启动输出回显（`render::notes` 原样打到 stdout、**不带** `WARN:` 前缀 —— 说明不混进告警通道）：来源本身、`--workspace` 覆盖（本次一次性，下次 `restart` /
  `supervise` 回声明值）、声明值与上次启动值不同的 `旧 → 新` 差异；与声明值相同的 `--workspace` 不出提示；
  实例已在运行时不下发（`ops::up` 直接复用健康实例，这次没选过目录）。
  `--workspace` / `start --instances-file` 的 help 文本随之更新，`man/crabmatectl.1` 已重生成；
  设计口径见 `docs/design/ctl_workspace_unset.md` §2 ⑤。

- **`tool_call.summary` 推不出来时省略该键，不再下发 `tool: <name>` 占位文案（#1604）。**
  `ToolCallSummary.summary` 从 `String` 改为 `Option<String>`（`skip_serializing_if`），
  `tool_call_summary_from_args` 直接返回推导结果（`None` ⇒ 缺键），AG-UI `TOOL_CALL_START.summary` 随之省略。
  那句占位串看着像真文案，消费方无法区分「信号缺失」与「真实值恰好是这句」，各端只能各自写一遍模式匹配
  （`tool: <name>` / 裸工具名 / 空串；Web 与 TUI 历史上已漂移过一次）。官方 Client 的 `ag_ui_parser`
  把缺键读成空串，再由 `tool_display` 从参数 JSON 重建展示行，**无需兼容窗口**；旧帧（带 `summary`）照旧解码。
  **不**提升 `SSE_PROTOCOL_VERSION`。契约不变式见 `docs/SSE协议.md`「工具摘要不变量」；
  内部面（`crabmate_tool.summary`、统计与归一化信封）仍保留兜底，模型上下文与统计口径不变。

### Removed

- **移除 `fastembed` 可选特性：删掉 `codebase_semantic_search` 工具与长期记忆的本地向量嵌入（#1634）。**
  `fastembed` 是唯一要外部 C++ 工具链（`g++` / libstdc++）且带上百个可选依赖的特性，而**默认构建（`server`）
  里它一直关着**：无该 feature 时 `finalize` 早已把 `codebase_semantic_search_enabled` 强制为 `false`、
  工具从工具表剔除，只留下永远编不到的 ~2.5k 行索引代码与 12 个 `codebase_semantic_*` 配置键。
  本次一并删除：`Cargo.toml` 的 `fastembed` feature 与依赖（启用时 +119 crate）；
  `src/cm_memory/memory/codebase_semantic_index/`（6 文件）、`codebase_semantic_invalidation.rs`、
  `fastembed_init.rs`、`vector_math.rs`；`codebase_semantic_search` 的工具 spec / runner /
  `CodebaseSemanticToolHost` / `tool_spec_requires_fastembed` 门 / `cm_names::CODEBASE_SEMANTIC_SEARCH`；
  `CodebaseSemanticConfig` 整段（12 键）与全部 `CM_CODEBASE_SEMANTIC_*` 环境变量、
  `cm_workflow::WorkflowSemanticParams`、`tool_sandbox` 的注入点；长期记忆里的嵌入器
  （`LongTermMemoryRuntime.embedder`）与向量召回 / 回填路径——召回只走关键词 / 标签 / 经验优先
  （`long_term_memory_recall::keyword_rank_rows`）。
  **破坏性**：`long_term_memory_vector_backend = "fastembed"` 不再是合法取值（加载期报
  「未知的 long_term_memory_vector_backend」，`config/memory.toml` 默认同步改为 `disabled`）；
  全部 `codebase_semantic_*` 键写进 `[agent]` 会因 `deny_unknown_fields` 加载失败；
  `codebase_semantic_search` 从工具表与 `fixtures/tool_registry_golden.json` 消失。
  **默认构建的依赖图不受影响**（该 feature 本就没启用；`cargo tree` 仍是 407 crate）。

### Fixed

- **CLI 错误信息降噪：一条错误只打印一次、未知配置键给最近似候选、绑定失败带下一步（#1637）。**
  `cm_cli/config_load` 与 `main.rs` 各 `eprintln!` 一次 ⇒ 任何配置错误都在 stderr 出现两条相同消息；现删掉前者
  （`require_api_key_for_cli_models_probe` 同病，一并改成把「该敲什么」写进返回的错误本身）。
  `未知配置键` 报错此前把 serde 的 `expected one of …` 整段（约 250 个键）拼进 `Display`；现在 `UnknownKey` 带
  `suggestion`（同表内编辑距离 ≤ 3 的最近似已知键，同分取字典序最小），文案收成
  `未知配置键 modl（agent 段拒绝未知字段）——你是不是想写 model？`；全量候选表只在 **`CM_VERBOSE`**
  （新环境变量，仅影响报错排版）下展开。`serve` 绑定失败由裸 `Address already in use (os error 98)` 改为
  `监听 <addr> 失败：<err> → <下一步>`（端口占用建议 `--port <port+1>` 或 `crabmatectl list`；
  `EACCES` 提示 1024 以下需特权），错误 `kind` 原样保留。单测钉住最近似键与两种文案形态；
  新增 `tests/cli_error_messages.rs` 真进程断言 stderr 只出现一次。

- **通用参数摘要的语义槽序与 Client `tool_display` 对齐：Query 槽排到 Path 槽之前（#1619）。**
  `summary_args::VALUE_SLOT_KEYS` 的组序原是 path → query → url → ident，与它自己的注释
  （「与 Client `crabmate-client-api::tool_display` 同一套、同一优先级」）和 Client 的
  `VALUE_SLOTS = [Query, Path, Url, Ident]` 相反：同时带两槽的 args（`{"pattern":"x","root":"."}`）
  在兜底路径给出 `root=.`，而 summary 缺失时 Client 从 args 重建会给出 `pattern=x`
  ⇒ 同一次调用在实时（SSE）与水合两条路上可能不同一行。现只交换两组顺序，**不改 Client**
  （Query 优先是它刻意的设计，反过来只会退化成 `root=.`）。`summary_args` 补 5 条单测钉住
  组序 / 组内键序 / shell 槽优先 / 无值不出行 / 槽全空退回字典序；`tests_summarize` 那条钉旧槽序
  的兜底断言改为 `pattern=x`，并补一条 `glob_files` + 数组成员 `pattern`（`summary_line` 落空 ⇒
  走兜底）的样本。顺带删掉 `generic_pair_line` 里恒不命中的槽序循环（死代码，行为不变）——
  槽序只剩 `SHELL_SLOT_KEYS` / `VALUE_SLOT_KEYS` 一处定义。不动 `SSE_PROTOCOL_VERSION`。

- **自动续跑在 JSON 队列收尾也会触发（`#1386` L2 / `#1455` C 步）。**
  `WebTurnEndpoint::Json` 此前刻意不带暂停回传口（理由写的是「自动续跑对非流式没有语义」），
  `worker/json_job.rs` 收尾也不调 `maybe_auto_resume_next_turn`。但续跑回合本身就走 JSON 队列
  （`submit_resumed_turn` → `try_submit_json`），于是链条只续一跳：`autonomy_max_autonomous_turns > 1`
  与无进展止损的第二回合起永不生效。现两条路径收尾同调 `maybe_auto_resume_next_turn`，
  JSON 侧的新 revision 由共享的 `load_saved_revision` 取（与流式收尾同一口径）。
  默认配置（`autonomy_enabled = false`）行为逐字不变。

- **预算暂停（`Err(TurnBudgetExhausted)`）也补一次部分落盘，自动续跑才拿得到 revision（`#1386` L2 / `#1455` C 步）。**
  预算耗尽在 `outer_loop` 里置 `paused_reason` 后 `?` 成 `Err`，而 `post_turn_web_prepare_and_save`
  只在成功分支落盘 ⇒ `saved_revision` 恒 `None`，`plan_auto_resume` 永远 `Skip(NotSaved)`，
  **自动续跑一次也不会发生**（流式与 JSON 两条路径同病）。现取消路径的
  `save_cancelled_turn_best_effort` 泛化为 `save_partial_turn_best_effort`（返回写回后的 revision），
  暂停路径同样调用；两层开关未全开时一次也不做（默认配置零 IO）。`load_saved_revision`
  的整段会话读也按两层开关收窄。

- **真机验证暴露的三处断点（`#1386` L2 / `#1455` C 步）。**
  ① `check_shared_turn_budget` 用 `.or_else(...)` 组合单轮 / 累计判定：单轮已拒时被「累计未设上限
  （默认 0）⇒ `Ok(())`」顶掉，主循环的预算拒绝永不触发 ⇒ `paused_reason` 与 `TaskState` 从不写入
  （自动续跑一次也不会发生）。改走 `deny_llm_call_or_cumulative`（`and_then`）。
  ② 预算暂停（`Err(TurnBudgetExhausted)`）原先不把本轮部分输出写回 canonical（只有中断 / 取消做）⇒
  收尾的部分落盘看不到可见助手输出、`saved_revision` 永远 `None`。现与中断 / 取消同列
  （`finish_turn_result` 的 `append_partial_output`）。
  ③ `last_user_goal` 把运行时注入的 user 消息（暂停摘要 / 续跑指令 / 长期记忆…）当成用户目标 ⇒
  `TaskState.goal` 逐轮自我嵌套。现跳过 `is_server_injected_user_message`。

## [0.10.0] - 2026-12-10
### Added

- **`UserPrefs` 增加 `show_turn_context_inject`（#1597）。** Client 的 Web/TUI 偏好 DTO 早已带这个键
  （`frontend/src/user_prefs_sync.rs` / `crates/crabmate-tui/src/serve/user_data.rs`），Server 的 `UserPrefs` 没有，
  于是 `PUT /user-data/prefs` 里该字段被 serde 静默忽略、`GET` 也不回显：用户打开「显示逐轮注入信息」开关后
  刷新 / 换端即回默认，且没有任何报错。现补 `Option<bool>`（与 `bg_decor` / `status_bar_visible` 同形，
  `skip_serializing_if = "Option::is_none"`）；旧 `prefs.json` 缺键读成 `None`（等同关），无需迁移。
  纯壳层呈现开关，服务端不参与判定。
  **注意**：`PUT` 仍是整份替换（既有语义），任一端写 prefs 都会整体覆盖——若某端二进制不认识该键
  （旧 Client / 旧 TUI），它的一次写入会把开关清回缺省；官方两端 `build_prefs_dto()` 恒发全量，不受影响。

- **Skill 资源读取：`skill_read` 更名 `load_skill`，新增 `read_skill_resource`（Agent Skills 渐进披露）。**
  `load_skill` 仍按可调用 id 返回 `SKILL.md` 正文；目录形态技能额外返回**技能包资源清单**。
  `read_skill_resource` 再按 `id` + **技能包内相对路径**读取 `references/`、`templates/` 等配套文件。
  包根取自扫描结果（跨层覆盖后不会误读被遮蔽的低层技能），路径经规范化与 `canonicalize` 校验，
  拒绝绝对路径、`..` 与指向包外的符号链接；仅 `<id>/SKILL.md` 目录形态可用，平铺 `*.md` 没有资源目录。
  **破坏性变更**：工具名 `skill_read` → `load_skill`（旧名不再注册）。

- **`crabmatectl add` 可以不带 `--workspace`：实例建成「待绑定」态（#1577）。** 原先 `add`（CLI 与 socket 控制面）
  都把 `workspace` 当必填，于是「先把实例建出来、client 连上后再绑定工作区」（#1183 的待绑定语义）只能**手写**
  `instances.toml`。现在 `workspace` 三处（`AddCmd` / `AddSpec` / `AddRequest`）都是 `Option<String>`：省略即
  与声明文件省略该键同形，实例照常收敛起来，等 client 经 `POST /workspace` 设置；在此之前 SyncDefault 类工具
  返回 `WORKSPACE_NOT_SET`（出网类不受限，同 #1183）。`add` 的输出会**明说**当前是待绑定，避免 §2 ④ 担心的
  「静默进待绑定、以为实例坏了」。配套放宽 `crabmatectl start <name>`：未给全局 `--workspace` 时，只有**声明里
  省略** workspace 的实例才允许待绑定启动：若它此前被 client 绑定过，`start` 沿用
  `<state>/instances/<name>/.workspace-bound`（与 `restart` / `supervise` / `ls` 同口径，
  `stop → start` 不会丢掉用户选过的目录）；从未绑定才以待绑定态启动。声明写了 workspace
  （人工 `start` 的唯一真源仍是命令行）或声明不可读时仍报 `missing_workspace`，且消息会
  说明是哪一种，所以旧行为逐字不变。`crabmatectl run`（前台、没有 client 来绑定）与
  `POST /workspace` 的三态 / 409 语义均未改动。见 `docs/design/ctl_workspace_unset.md` §9。

- **OpenAPI 规范级门禁：`scripts/check-openapi-spec.sh`（接入即抓到一处真实 INVALID）。** 自写断言
  （`cargo test --lib openapi`）只覆盖我们想到的不变量，**「这份文档作为 OAS 3.0 是否合法」没人穷举**
  ——用 `openapi-spec-validator`（版本固定 `0.9.0`，临时 venv 安装）校验提交进库的
  `docs/openapi.json`（该文件已被快照测试钉死等于 `build_openapi_spec()` 的输出，所以等价于校验
  运行期产物，且不必先编译 crate）。挂进 `client-contract` CI job（经 `scripts/check-client-contract.sh`）。
  **首次运行就判整份文档 INVALID**：`ClarifyQuestionnaireAnswersBody.answers` 是
  `#[serde(default)] serde_json::Value`，schemars 写 `default: null`，而 `schema_with` 给的是
  `type: object`——OAS 3.0 要求 `default` 符合同级 `type`。已在适配层修掉
  （`adapt_null_default`：`default: null` 且无 `nullable` 时补 `nullable: true`，`Value::default()`
  本就是 `Null`，所以语义正确），并补两条 Rust 侧断言：
  `cm_api_contract::openapi::tests::null_default_gains_nullable` /
  `non_null_default_is_left_alone`、`web::openapi::tests::null_default_is_always_nullable`
  （本地 `cargo test` 即可发现，不必装 python 依赖）。顺带新增 `.gitattributes`
  把 `docs/openapi.json` 标为 `linguist-generated`：GitHub PR 视图默认折叠该文件的 diff，
  **不改变任何 git 行为**。
- **In-process rate limiting for `POST /chat` and `POST /chat/stream` (#1153).** Optional token bucket
  (default **off**, `web_chat_rate_limit_per_minute = 0`) applied **after auth and before body parsing**,
  keyed by client IP (`web_chat_rate_limit_key = "ip"`, default; when
  `web_audit_trust_x_forwarded_for` is on, uses the **rightmost** `X-Forwarded-For` hop so client-spoofed left-hand
  values cannot rotate buckets) or by the shared Bearer / `X-API-Key` fingerprint (`"bearer"`, falling back to IP when
  no matching credential is sent; with the single shared token this is effectively a global quota). Over-limit requests
  get **HTTP 429** with stable `code: "RATE_LIMITED"` plus `Retry-After` (now exposed via CORS) — HTTP JSON, **not** an
  SSE `data:` error; this is distinct from the upstream quota code `LLM_RATE_LIMIT`. Bucket capacity is
  `web_chat_rate_limit_burst` (`0` = same as per-minute). State is **process-local** (resets on restart; replicas are
  independent); pruning is throttled and never evicts the key currently being checked, so a full table cannot reset a
  live bucket. `/chat/async` is deliberately out of scope. Docs: `docs/配置说明.md`, `docs/命令行契约.md`,
  `docs/SSE协议.md`.
- **`stream_ended.reason=partial` — distinguish "answered but unfinished" from `completed` (#1472).**
  The `stream_ended` reason set gains one **additive soft value**: when a turn has a visible final answer
  but the tier-2 completion judge reported `partial` / `unsatisfied`, the terminal frame now says
  `partial` instead of `completed`. The judge's structured `CompletionVerdict` (`status` + `missing`)
  was previously collapsed to a single `status == Satisfied` bool inside the early-stop gate and
  thrown away; it is now carried through `PerTurnFlight` to `chat_job_queue::stream_finish`.
  Deliberately **no** keyword heuristics: a verdict produced only because anchor validation downgraded
  a `satisfied` answer (`degraded`) still counts as `completed`, and a missing verdict is **fail-open**
  (`completed`) — a judge that is disabled / failed / stale never turns a finished turn into an
  unfinished one. `SSE_PROTOCOL_VERSION` is **not** bumped (old clients ignore unknown reasons).
  The v2 (AG-UI) **`RUN_FINISHED`** frame now also carries `reason` and `missing` as CrabMate extension
  fields, following the existing `tiktokenPromptTokens` precedent — the AG-UI standard frame has **no**
  reason, so before this the `partial` value was invisible to every v2 client (the default encoder).
  `missing` is only present when `reason == "partial"` (max 8 items × 120 chars) and is omitted otherwise.
- **`GET /workspace/git` — read-only git status projection (#1457).** New protected route in the
  `/workspace/*` family for the Client sidebar (branch + dirty summary). Always **200**: availability
  lives in **`state`** (`ok` / `not_a_repo` / `git_unavailable` / `failed` + `reason_code`), so
  "not a repo", "no `git` on PATH" and "timed out" become three different answers instead of one
  empty default. `head.kind` separates `branch` from `detached` (a detached HEAD carries **no**
  `name` key rather than an empty string), `counts` is per-category (`staged` / `unstaged` /
  `untracked` / `conflicted` / `total`), and `dirty` means "uncommitted changes **under the current
  workspace root**" — `git status` paths are cwd-relative, so records outside the root (`../x`) are
  dropped instead of being returned. Server-side **2 s** cache exposed as `source`
  (`probe` / `cache` / `stale_cache`) plus `?refresh=true` (skips the cache read, still writes it).
  The projection parses `--porcelain=v2 --branch` only and deliberately does **not** share the
  tool-card's fuzzy `git status` heuristic (`structured_preview`), which must stay lenient for
  previews; both divergences are documented on both sides. Contract tag: `client-contract-v0.4.0`
  (marked after merge, not inside the feature PR).
- **`GET /workspace/git?files=true` — list the dirty files, not just their counts (#1498).** The
  projection used to stop at `counts` (`staged` / `unstaged` / `untracked` / `conflicted` /
  `total`), so a sidebar could only say "3 uncommitted changes". `?files=true` now adds
  **`files`** (`items` / `truncated` / `limit`=500) plus **`untracked_mode`** (`folded`), and it is
  **opt-in**: without the flag the response body is unchanged. Each entry is one porcelain v2
  record with `path` + `kind` (`file` / `dir`) + the four booleans, so `counts` and `items` are two
  views of the same parse (`items.len() == counts.total` whenever `truncated` is false) — one
  code path writes both, they cannot disagree. A folded untracked directory stays one `kind=dir`
  entry (counts semantics untouched); a rename stays one entry; `truncated` is explicit rather
  than a silent crop, and `counts.total` remains the full number. The cache always stores the
  **full** list and `files` is stripped on the way out, so a plain request never poisons a later
  `?files=true`. Contract tag: `client-contract-v0.5.0` (additive; mark **after**
  `client-contract-v0.4.0`).
- **`cargo_check` / `cargo_clippy` / `cargo_run` can now run in the background (`async: true`).**
  The background-task assembly table (`tool_registry/execute/background_job.rs`) gained the three
  remaining cargo tools, reusing the same `build_cargo_subcommand_command` the foreground path uses —
  argv / cwd are byte-identical, and cancel / wall-clock / output buffering need **no** `tool_jobs`
  changes. Each Args struct gains the optional **`async`** field (`CargoCommonCliArgs` covers both
  `cargo_check` and `cargo_clippy`), and the default **`background_job_async_tools`** stays
  **`["run_command"]`**, so nothing is backgrounded until a tool is explicitly allowlisted.
  **Upgrade note**: with the default allowlist unchanged, `async: true` on these three now fails with
  `invalid_args` ("not in `background_job_async_tools`") instead of being silently ignored and running
  synchronously — a model that previously "got away with" it will see an error until the tool is
  allowlisted. `cargo_run` is commonly long-lived: poll with `background_job_wait` rather than repeated
  `background_job status`, and note that a long-lived job holds one `background_job_max_concurrent` slot
  until it is cancelled or hits TTL.

- **Cross-turn task state, persisted only (#1386 S2 / #1455 step A).** With `autonomy_enabled = true` (off by
  default) a turn that stops because its budget ran out writes `<workspace>/.crabmate/tasks/<conversation>.json`
  holding `status = "paused"`, the pause reason (`budget_wall_clock` / `budget_llm_calls` / `budget_tokens`), the goal
  summary, evidence **pointers** (`ev_N` / tool / ok / exit code) and a budget snapshot — no tool stdout, no
  credentials. **Nothing reads these files yet**: resuming a paused turn is step C, so this changes no turn semantics
  and issues no extra LLM calls. `autonomy_max_tasks` (200) and `autonomy_task_ttl_secs` (7 days) bound the directory;
  one conversation always overwrites a single file, and the file name is whitelist-filtered. Write failures only log a
  warning — they never change the turn outcome.
- **`crabmate backfill-layout`** — recomputes `layout_meta_json` from stored `messages_json` with
  `layout_meta_from_messages` (same function used when persisting). **Dry-run by default**, `--apply` writes in one
  transaction, `--db FILE` overrides the store path. Rows whose `messages_json` cannot be parsed are counted and
  **left untouched**, and the run then refuses to claim "legacy read path is removable" (#1338 S3 prerequisite).

### Changed

- **XDG directory resolution is now a single implementation (`cm_xdg`) — relative paths are no longer
  accepted.** Previously `cm_config::xdg`, `user_data::path` and `cm_ctl::paths` each resolved the same
  variables with three different answers (three different `HOME`-missing behaviours, inconsistent `CM_*`
  names). There is now one resolver for CONFIG / DATA / STATE / CACHE / RUNTIME plus `CM_CRABMATE_*_DIR`
  overrides; the old modules are thin forwarding layers.
  **Behaviour change:** a *relative* `CM_CRABMATE_*_DIR` / `XDG_*_HOME` used to be taken as cwd-relative
  and is now treated as unset (with one `warn`), per the XDG spec — a ctl-spawned `serve` has its cwd in
  the per-instance directory, so honouring relative paths silently created one config tree per instance.
  Fix: use absolute paths. No data is lost, it just stays at the previous location.
  `CM_CRABMATE_USER_DATA_DIR` is renamed to `CM_CRABMATE_DATA_DIR`; the old name is still recognised
  (and warns).
- **Directory mode tightening is unified on `cm_xdg::ensure_dir_0700`, including already-existing dirs.**
  ctl's `create_dir_0700` and user_data's `ensure_tree` / `restrict_dir` were two implementations of the
  same thing; they now share one. An existing directory that cannot be tightened (foreign owner,
  read-only mount) only `warn`s instead of aborting startup — the old code skipped existing dirs
  entirely, so "used to start, now refuses" would have been an unintended regression.

- **`GET /openapi.json`：`/tools*` 的请求/响应 schema 改由 serde 类型派生（消除手抄漂移，#1566）。** `#1562`
  迁 `/tools*` 到声明表时为求快照零 diff，用 `SchemaDecl::Inline` 手抄了
  `cm_web_host/http_types/tools.rs` 里的 serde 结构体；两份定义会各自漂移。现在 10 个类型派生
  `JsonSchema`，`routes/decl/tools.rs` 的 6 处手抄 schema（5 个响应 + `PUT /tools/{tool_name}/enabled`
  的请求体）全改成 `$ref`，删掉约 130 行。
  组件在 `web/openapi/openapi_components.rs` 注册：`cm_api_contract` 属 `protocol` 层、
  **不能**反向引用 `cm_web_host`（`--no-default-features` 下模块不存在），但复用同一套
  OAS 3.0 适配（`insert_adapted_schema` 改为 `pub(crate)`），不复制第二份适配实现。
  **契约变准**：`required` / `nullable` 现在来自 serde 真实形状（`absent_reason` /
  `workspace_root` 为可选 + nullable）；`plugins[].items` 从 `{type: object}` 展开为
  `DynamicToolFileView` 全结构；`usize` / `u64` 字段带 `format: uint` / `uint64` +
  `minimum: 0`。手抄里的枚举约束（`category` / `source` / `permission_level`）**保留**——
  serde 侧是 `String`，用 `#[schemars(schema_with = …)]` 表达，不弱化契约。
  顺带修掉一个**潜伏的适配器 bug**：`adapt_bare_value_property` 会把 `properties` **容器**
  误当裸值属性，只要容器里有名为 `description` 的字段就给它补 `type` /
  `additionalProperties: true`，凭空长出两个假字段，`openapi-spec-validator` 因此判整份文档
  INVALID（本次派生首次触发）。新增 `properties_never_contain_bogus_keyword_fields` 钉住。
- **`GET /openapi.json`: every parameter now carries a `description`.** 20 parameters shipped without one
  (`job_id`, `tool_job_id`, `tool_name`, memory `offset` / `kind` / `sort` / `id`, MCP server `id`,
  `DELETE /workspace/dir` 的 `path` / `confirm` / `recursive`, …), which left client generators
  emitting `param1`-style names and forced integrators to read handler source before calling. All are
  filled from the implementation (`confirm` = 防误删门槛、`recursive` = 非空目录开关、
  `X-CrabMate-GitHub-Token-Delivery: body` = 令牌进 JSON 体、`kind` / `sort` 的枚举语义等), and
  `web::openapi::tests::every_parameter_documents_a_description` now fails on any parameter without a
  non-empty description — the `ParamDecl::description: Option` escape hatch is no longer usable for new
  params. The `PATH_REQUIRED_NO_DESC` constant is renamed `PATH_REQUIRED` (its name no longer described
  it). Wire behavior unchanged; snapshot regenerated.
- **`GET /openapi.json`: field descriptions on `$ref`-typed properties are no longer dropped.** schemars
  emits `{"$ref": …, "description": …}` for doc-commented `Option<Struct/Enum>` fields, and OAS 3.0
  (JSON Reference) ignores **every sibling of `$ref`** — so 5 field descriptions
  (`ConversationMessagesResponseBody.layout`, `ConversationStateView.permission`,
  `PermissionView.caps` / `.level_source`, `WorkspaceGitStatusResponse.untracked_mode`) never reached
  Swagger UI or code generators. The schemars adaptation now rewrites them as
  `{"allOf": [{"$ref": …}], "description": …}` — the same trick already used for `anyOf: [X, null]` — and
  `web::openapi::tests::no_ref_has_sibling_keys` fails if any `$ref` gains a sibling again.
  **Schema-shape note**: those five properties are now `allOf`-wrapped instead of a bare `$ref`; a consumer
  that pattern-matches `$ref` directly must follow `allOf[0].$ref`. Also refreshed the stale gap list in
  `docs/design/tool_management_api.md` (`/tools/jobs/*` route docs, the `TOOL_*` / `SKILL_*` error-code
  constants and the top-level `skills` tag all landed since it was written).
- **`GET /openapi.json`: error contracts and response headers now mirror the implementation.** Every
  response of every operation declares **`x-request-id`** (`attach_request_id` writes it on all
  responses). The **429 of `/chat` and `/chat/stream`** additionally declares **`Retry-After`**
  (seconds) — those are the two routes carrying the rate-limit middleware; the 429 of
  `/workspace/clone/stream` (`CLONE_BUSY`, clone concurrency) does **not** set that header, so the
  rule keys on path+status, not status alone. **71 of the 72** `protected` operations gain an injected
  **401 with `$ref ApiError`** — injected by the renderer (`route_render::render_responses`) instead of
  copied per declaration, since the auth middleware rejects *before* any handler; before this only 1 of
  72 declared 401 at all (and that one, `/github/oauth/token/refresh`, keeps its own 401 — a
  GitHub-side rejection with a different body shape). **24 error responses across 13 operations**
  switched from description-only to `$ref ApiError` where the handler provably returns
  `(StatusCode, Json<ApiError>)` (`/tools*`, `/tools/jobs/*`, `/chat/stream` 429, `/chat/async` 503,
  `/chat/jobs/{id}`, `/conversation/*`, `/permission`). `info.description` gains an **error-body**
  section spelling out the three forms that are *not* `ApiError` (workspace `ok=false` soft envelope,
  `web::json_error_response` `ok`/`code`/`error`, `/memory/*` `enabled`), so the spec stops implying a
  single error shape. Guardrails added: `protected_operations_document_401_with_api_error`,
  `every_response_documents_request_id_and_retry_after_only_on_rate_limited_ops`. Wire behavior is
  unchanged — this is documentation plus the regenerated `docs/openapi.json` snapshot;
  `docs/命令行契约.md` synced.
- **`crabmatectl restart` now starts a declared instance that has never been started.** A missing state
  record used to fail with `instance_not_found` and pointed at `start`, which required repeating
  `--workspace`; `restart` now rebuilds the spec from `instances.toml` and launches it, matching
  `systemctl restart` semantics for an inactive unit. Only "no record *and* no declaration" still fails
  with `instance_not_found`. Instances started this way are recorded as `cli`-owned.
- **`delegate_task` is now enabled by default (`subagent_enabled` defaults to `true`).** The bounded read-only
  sub-agent shipped off-by-default, which in practice meant most deployments never reached it. Flipping the
  default is **not** a widening of the permission surface: sub-tasks can only use the `is_readonly_tool` subset,
  permission stays `min(parent, config cap)`, nesting is rejected (`subagent_max_depth` accepts `1` only), and the
  LLM-call / wall-clock caps still apply. Deployments that want the old behaviour set `subagent_enabled = false`
  (`CM_SUBAGENT_ENABLED=0`); the key stays `/config/reload`-able, so the tool can be dropped without a restart.
  Cost of the default: one read-only tool-subset derivation plus one extra tool schema in the prompt **per turn**.
  The tool description shown to the model changed accordingly, so `fixtures/tool_registry_golden.json` was
  regenerated.
- **BREAKING: `search_replace` renames its two text parameters to `old_text` / `new_text`.** `search` and
  `replace` are both verbs, and `replace` reads either as "the text to be replaced" (old) or "the text to replace
  with" (new), so swapping the two values carried no signal at all. Canonical names are now **`old_text`** (the text
  already in the file) and **`new_text`** (what to put there); `search` / `replace`, `old_string` / `new_string`,
  `find` / `replacement` and a few more stay as **inbound aliases** on both layers that matter: `tool_args_coerce`
  maps them onto the canonical keys *before* JSON Schema validation (aliases never enter the schema, so an alias
  that reached the `required` check first would already have failed), and `#[serde(alias)]` covers the
  direct-deserialization call sites (`tool-replay`, tests). No client change: the tool **name** is untouched and
  nothing on the Client side parses these argument names.
  Two failures that used to be silent are now loud. (1) **Omitting `new_text` is rejected** instead of defaulting
  to `""` — that default turned "forgot the new text" into a silent deletion; a delete must now pass `""`
  explicitly, and the success body leads with `⚠ 删除内容`. (2) When `old_text` matches nothing, the tool also
  probes `new_text` in the file and, if that hits, reports that **the two values look swapped** with the hit lines
  and the corrected call — zero hits was already a failure, so the probe adds no new failure branch and turns a dead
  end into a one-step fix. `args_summary` reads the raw JSON (not the typed struct) and now accepts both key sets,
  otherwise an `old_text` call would silently lose its summary line.
- **`/workspace/git` cache hits stop deep-copying the file list (#1507).** The cache entry used to
  hold the whole assembled response, so every hit cloned it — harmless when that meant a few
  counters, but after `?files` it meant up to 500 `String` paths copied and then immediately
  thrown away by the file-stripping step. Sidebar polling runs every 2 s and mostly without the
  flag, so that copy was pure waste. The entry is now a `skeleton` (a response whose `files` is
  **always** `None`) plus `files: Option<Arc<WorkspaceGitFileList>>`: a flag-free hit clones only
  the skeleton, `?files=true` copies the list once (ownership has to move to the response), and
  writing the cache **moves** the list into the `Arc` instead of copying it. No contract change —
  JSON shape, `source`, TTL and `refresh` semantics are untouched.
- **Cache-stability observability splits into first-system vs all-system hash (#1475).**
  `system_prompt_stability` used to hash **every** `system` message concatenated, so the metric drifted whenever a
  trailing `system` message appeared (`system_execution_constraint_hint`) — those live at the end of history and only
  cost a tail miss, never a prefix break. The log now emits `first_system_hash` / `first_system_chars` (the segment
  prefix caching actually matches) plus `all_system_hash` / `all_system_chars` (diagnostic only), and
  `prompt_cache … hit= miss= ratio=` gains the same `first_system_hash`. Hit ratio can therefore be correlated with
  Web's `first_system_compose path=web_new|web_existing` line and attributed per entry point. `path` is deliberately
  **not** threaded into `cm_llm`: it is a Web-entry concept and the shared layer stays structural-change-free.
  The `chars` counts are now real characters (previously byte length). The legacy `hash=` / `chars=` keys on that
  line are **gone**, so grep-based dashboards must switch to `first_system_hash`. The hash uses `DefaultHasher`
  (std does not guarantee a stable algorithm across Rust releases): compare it **within one build only**.
- **BREAKING (Rust API): budget exhaustion collapses into one `RunAgentTurnError::TurnBudgetExhausted` (#1478).**
  `TimeLimitExhausted` and `TokenLimitExhausted` are removed; their role is taken by a single variant carrying
  `TurnBudgetDeny` (`WallClock` / `LlmCalls` / `Tokens`) plus the user-facing message. Two reasons:
  one-variant-per-cause scaled as `1 + 7 × N` (seven exhaustive `match` sites in `errors.rs`), and
  `TokenLimitExhausted` was **never constructed** by production code — `Tokens` was silently mapped to `Other`,
  which is exactly what forced `delegation` to sniff `message.contains("LLM 调用次数上限")`.
  Now `delegation` matches `TurnBudgetExhausted { .. }` and the text scan is gone; SSE code / HTTP status /
  user message are all dispatched from `deny` in one place. New SSE code **`LLM_CALL_LIMIT_EXHAUSTED`**
  (HTTP 422, same shape as `TIME_LIMIT_EXHAUSTED`); `TIME_LIMIT_EXHAUSTED` / `TOKEN_LIMIT_EXHAUSTED` keep
  their codes. Client is unaffected (it references neither `RunAgentTurnError` nor any of these codes).
- **BREAKING (soft field): `context_inject.detail` is now `kinds` only (#1478).**
  `skills` / `forced` are **deleted outright**, not deprecated: both were derived by matching Chinese
  headings inside the `system` text (`【项目技能（skills）】` / `【用户显式选用技能（/…）】`), and after the
  skills **index** moved into `system` (#1475) the first was always empty while the second only re-derived
  what the caller already knew. The whole text scan (`skill_hint_from_messages` / `forced_skill_id` /
  `skill_file_ids`) is gone. Two consequences for readers: `detail.skills` / `detail.forced` no longer
  appear (historical `detail` strings still contain them — ignore unknown keys), and a turn whose **only**
  injection was a skill no longer emits a `context_inject` event at all, since `has_inject` is now driven
  solely by `kinds`.
- **`context_inject.detail` re-gains a *structured* `skills` array (#1478 follow-up, crabmate-client#581).**
  Unlike the pre-#1478 field (which matched Chinese headings inside `system` text), `skills` is
  `[{ id, source }]` with `source: "forced"`, derived from the fixed title line of the `/<id>` injection message
  we generate ourselves (`cm_config::skills::forced_skill_id_from_injection_text`; generation and parsing share
  the same constants). It is **omitted when empty**, so turns without `/<id>` keep byte-identical details (the
  golden fixture is unchanged). This also fixes the second consequence recorded in the #1478 entry above: a turn
  whose only injection was a skill **does** emit `context_inject` again, because `has_inject` now counts `skills`.
- **Plan display no longer lifts a breakdown sentence out of the first step (#1478).**
  `format_agent_reply_plan_for_display` used to guess whether `steps[0].description` began with a
  「以下是…拆解」 lead and splice it above the bubble (`contains("以下") && contains("拆解")` plus a
  72/4/80-char heuristic). It judged free-form model prose with no structured signal available to replace
  it (`agent_reply_plan` has no `goal` field), so the heuristic is deleted rather than renamed: the bubble
  now shows the pre-fence prose plus the step list only.
- **Prose-substring contracts from the A-class list are now shared constants (#1478).** The skill-injection
  system headings and the `技能文件: ` line prefix lived as separate literals on the producing side
  (`cm_config::skills`, `web/chat_handlers/chat/builtin_skills`) and the consuming side
  (`cm_agent::context_timeline`), so rewording one silently stopped the other from matching. They now come
  from one set of `pub const`s, and the index-only form stays deliberately non-triggering (pinned by a test
  using the **real** production string rather than a hand-written variant).
  `locale_output_language_label` classifies `zh` by **BCP-47 subtag** (script first, then region) instead of
  `contains("tw"/"hk"/"mo")`: `zh-Hans-TW` / `zh-Hans-MO` / `zh-Hans-HK` are Simplified (previously
  misread as Traditional),
  while `zh-TW` / `zh-HK` / `zh-MO` stay Traditional. The `plan_artifact` display heuristic and the doctor
  provenance lines keep their behaviour, but their magic numbers and the secret `未设置` /
  `已设置（值已隐藏）` labels are now named constants the tests reference.
- **DeepSeek model ids migrated to the current catalog.** The vendor catalog and the embedded default `model`
  now use the two ids DeepSeek actually serves — `deepseek-flash` (DeepSeek-V4.1-Flash-1017, **image
  understanding supported**) and `deepseek-v4-pro` (no image support) — instead of `deepseek-v4-flash` /
  `deepseek-v4-flash-vision-exp`. Those legacy ids still work (requests are served by V4.1-Flash and billed at
  Flash rates) but no longer name a distinct model, so keeping them as advertised defaults was misleading.
  `deepseek-flash` now takes the image-capable path (`image_url_content_parts`); `id_contains = ["-vision"]`
  stays so callers still on the legacy ids keep the vision treatment. `--api-base-set deepseek` suggests
  `deepseek-flash`.
- **Prompt prefix stability: `/<skill-id>` body moved out of the first `system`, deterministic tool-table
  order (#1475).** The forced skill body used to be appended to the first `system` message, which made the
  *entire* prompt prefix (system + all history) uncacheable for that turn — DeepSeek's disk cache matches
  whole "cache prefix units", so a single mismatch costs at least two turns (the miss itself, plus the round
  where the common prefix is re-persisted). It is now injected as a dedicated `user` message
  (`crabmate_forced_skill`, a server-injected `user` message: hidden from the Web transcript and stripped
  before persistence, rebuilt every turn) placed right after the real user message. The `system` message is therefore
  byte-identical for the whole session as long as `AGENTS.md`, the skills index and the session mode are
  unchanged; diagnostics keep reporting the hit as `L5→user`. Separately, MCP / dynamic tool lists are now
  sorted by name before merging (`merge_tool_lists` sorts only `extra`, so the built-in table order — and its
  golden — is untouched) and `dynamic_tools::load_files` sorts its `read_dir` result: tool order previously
  depended on server return order and directory iteration order, and a pure reordering is just as fatal to
  prefix caching as a content change (Anthropic-style gateways chain `tools → system → messages`, so a tools
  change invalidates the rest).

- **Sandbox axes reach the permission projection (#1150, MB-6).** `sync_default_tool_sandbox_mode = docker`
  now actually narrows two axes instead of being silently ignored at the caps layer: with no
  `sync_default_tool_sandbox_docker_network` the container has no egress (`net_scope = none`), and a
  non-empty `workspace_allowed_roots` is clamped back to the session root (sibling roots are not mounted).
  Both show up in `GET /permission`'s `clamped_by` as `sandbox` **only when something is really clamped**,
  plus one startup log line. `unrestricted` × Docker is now a **rejected combination** at finalize time —
  the check looks only at an explicit/effective L4 (default level `unrestricted`, or an explicit
  `permission_level_max = unrestricted`) and deliberately **not** at the L4 that loopback auto-derivation
  produces, so `loopback + docker` keeps working.
- **Multi-root path scope for file tools (#1149, S7).** `workspace_allowed_roots` now actually widens the
  file-tool path axis at **`workspace` / `approved`**: resolution uses `{session root} ∪ allowed roots` with
  longest-prefix root selection, so `read_file ../crabmate-client/...` no longer asks for approval. L1 is
  unchanged (its promise is "read inside the workspace"), L4 stays unrestricted, and an **empty** list fails
  closed back to `SessionRoot` — deliberately the opposite of the Web-selection rule ("empty = anywhere").
  `GET /permission` and `self_config_info` now report `path_scope = allowed_roots` in that configuration.
  `read_file`'s registered runner also stops dropping `path_scope` (it silently forced `SessionRoot`, so not
  even L4 ever worked for that tool), and user-message `@path` expansion now follows the same axis instead of
  staying pinned to `SessionRoot`. The Docker sync sandbox keeps `SessionRoot` on purpose — there is no
  mount for sibling roots.
- **Multi-root path scope now also covers the command axis (#1315).** `run_command` (argv and `cwd`) and
  the argv of a new `terminal_session` are judged against `{session root} ∪ workspace_allowed_roots`: a
  `..` / absolute path arg under
  any allowed root counts as safe, so `cargo --manifest-path ../crabmate-client/Cargo.toml` and
  `git -C ../crabmate-client status` stop prompting at `approved` and stop hard-failing at `workspace`.
  Only when **every** path-shaped arg is in-root is the call treated as having no external path; otherwise
  the deny / approval message lists just the escaping args rather than the whole argv. Two behaviours stay
  put: `script` bodies still require shell approval, and the Docker sandbox still clamps to `SessionRoot`.
  Granularity is unchanged — an `approved` `AllowAlways` key is a level-scoped whole-tool switch, so
  approving a partially escaping call releases all of its args. `cwd` is no longer rejected at parse time
  (that check could not see the root set); the decision moved to the scan gate plus
  `prepare_run_command_spec`, keeping the same `UnsafeArg`.
- **No business frames after a terminal frame (#1338 E4/S1).** The SSE hub now **refuses to deliver** a turn's
  business frames once `RUN_FINISHED` / `RUN_ERROR` has gone out: the frame is dropped before a `seq` is assigned,
  so it neither enters the resume ring nor reaches HTTP (`stream_resume` therefore has no sequence hole). Two
  exceptions stay: the existing `RUN_ERROR` → `RUN_FINISHED` teardown shape (cancel / conflict / failed turn), and
  `tool_job_finished` — a cross-job control frame whose primary channel is `GET /tools/jobs/{id}`; dropping it would
  silently lose background-job completion notices. `event_after_terminal_count` now counts *rejected* frames, so a
  long-run zero means the gate is idle rather than "nothing happened". Clients need no change (they simply stop
  receiving frames that should never have existed); `SSE_PROTOCOL_VERSION` stays **2**.
- **One definition of an unusable `layout_meta_json` (#1338 S3 prerequisite).** `crabmate doctor`'s layout
  coverage, `crabmate backfill-layout`'s candidate selection and the `GET /conversation/messages` read path
  each carried their own test and disagreed on "empty": SQL `trim(x)` drops spaces only, while Rust
  `str::trim()` also drops `\t\n\r`. The same row could therefore count as legacy *and* as "has layout",
  which made "zero legacy rows" both true and false. `conversation_store::layout_column` is now the single
  judge, and it also covers rows that are **non-empty but not valid JSON** and rows whose
  `layout_schema_version < 2` — neither used to be a backfill candidate nor counted by doctor, so they
  would have become unreadable the moment the legacy read path is deleted. Doctor reports the corrupt/v1
  count separately: "never written" and "written but unusable" differ only in how you fix them, and both
  block the `#1338 S3` precondition.
- **`crabmate backfill-layout` no longer certifies itself under dry-run (#1338).** `ready_for_contract()`
  now requires an actual `--apply` with zero unparsable rows; the command exits **non-zero** when the
  criterion is unmet (a dry-run that finds unparsable rows exits non-zero too), so a script can gate the
  legacy-read-path deletion instead of reading a human-oriented summary. Its output grows from three
  counters to total rows / to-backfill / filled / skipped-unparsable.
- **BREAKING: `GET /conversation/messages` now requires a usable `layout` (#1338 E4/S3).** `layout` left the
  optional half of the contract: a conversation whose stored `layout_meta_json` is missing, not valid JSON, or
  still `layout_schema_version: 1` answers **HTTP 500 `CONVERSATION_LAYOUT_MISSING`** instead of `layout: null`.
  That is the whole point of E4 — the official Client carries no "no layout" read path any more, so serving
  `null` would only hide un-migrated data. **Before deploying this build: run `crabmate backfill-layout`
  (dry-run → `--apply` → dry-run again; a non-zero exit means rows remain).**
  `cm_turn_layout::layout_prefers_projection` is gone with it, and the `hydration_projection_source` log value
  is now always `layout_v2` (`legacy` can no longer occur). v2 conversations see no shape change other than
  "there is no longer a null case".
- **`/health` dependency probes and the `serve` startup summary stop judging by wording (#1478).**
  The dependency check used to flatten "not installed" and "installed but exited non-zero" into one
  human-readable string, then re-derive the meaning in the startup summary by matching that string
  (`contains("No such file")` / `contains("not found")` / `starts_with("exit=")`, plus
  `contains("低于建议最低")` for version incompatibility) — a judgement whose truth depended on the text it
  had just formatted. `capture_probe` now returns a structured `ProbeResult`
  (`Ok` / `Missing` / `SpawnFailed` / `Failed { code, stderr }`), `health_item_from_probe` pairs it with a
  `ProbeKind` (`Ok` / `Missing` / `Broken` / `VersionIncompat`), and `HealthReport` carries the kinds in a
  `#[serde(skip)]` side table, so `GET /health`'s JSON shape is unchanged (`detail` stays display-only).
  Both string predicates are deleted. **Behaviour change in the startup log only**: a dep CLI that is
  present but exits non-zero is `Broken` and lands in 【其他】 instead of being reported as
  「可选 CLI 未安装」; its `detail` now also carries the first stderr line (`exit=3: …`, capped at 160 chars).
- **Unknown-key and bad-argument errors are identified structurally, not by matching wording (#1478).**
  Four call sites branched on the text of an error the process had just produced.
  `POST /chat` guessed `INVALID_SESSION_MODE` from `e.contains("session_mode")`: `build_messages_for_turn`
  now returns a typed `TurnBuildError` (`Skill` / `SessionMode` / `Other`) whose variant picks the code, so
  `/chat/stream` also gains the `INVALID_SESSION_MODE` answer it never had. `cm_config::source`'s tests could
  only assert `contains("unknown field")` because `toml::de::Error` exposes just `span()`, never the field
  name: parsing now goes through `ConfigSourceError::UnknownKey { table, key }`, and the key is located by
  comparing `toml::Value` keys against the type's own key set (derived from a fully populated value, pinned by
  a test, so it cannot drift). `cm_ctl`'s `instances.toml` / `profiles.toml` hints matched
  ``unknown field `workspace` `` with both quote styles — the hint now comes from that same key-name lookup
  (`cm_ctl::toml_unknown`). `deny_unknown_fields` still decides accept/reject; only the *naming* changed, and a
  bad `config.toml` key now reads 「未知配置键 `x`（agent 段拒绝未知字段…）」 instead of serde's English
  `unknown field …` — the serde original (which carries the `expected one of …` candidate list) is still
  appended, because that list is exactly what a typo needs. MCP: `McpConfigError::{BothStdioAndUrl, NeitherStdioNorUrl}` (from
  `ResolvedMcpServer::config_error`) replaces the `contains("不能同时")` rule inside
  `classify_mcp_connect_error`, which now classifies **external** errors only and leaves the self-produced
  config case to the structured kind. Being reachable at all is what changes two outputs for a server with
  **neither** `command` nor `url` (`mcp list --probe`, `GET /user-data/mcp-servers/status`): `last_error` goes
  from `command 为空` to 「须配置 command 或 url 之一」and `last_error_kind` from `unknown` to `config`.
- **Text-decode errors are typed, so `read_file`'s error code no longer depends on wording (#1478).**
  `cm_tools::text_encoding` returned `Result<_, String>`, and `read_file_pipeline` recovered the category from
  that very string (`contains("UTF-8")` / `contains("非法字节")` / `contains("解码")` / `contains("非法序列")`),
  which is what chose between `read_file_utf8_decode`, `read_file_io` and `read_file_internal`. The module now
  returns `TextDecodeError` (`UnsupportedEncoding` / `Utf8Invalid` / `DecoderInvalid` / `InvalidBytes` / `Io` /
  `Internal`); `From<TextDecodeError> for ReadFileBodyError` maps **variant → code**, and
  `read_file_body_error_from_pipeline_string` — documented as the pipeline's last wording-dependent branch — is
  deleted. `Display` reproduces every existing Chinese message byte-for-byte (including the two
  UTF-8-with-BOM flavors and the decoder's malformed / truncated split), so user-visible text and the
  `read_file_*` codes are unchanged; the `web/workspace` callers just adapt with `.to_string()`.
- **`gh pr create`'s temp-file failure is no longer re-judged from its own message (#1494).**
  `write_pr_create_body_temp` received a typed `ToolError`, then re-derived the category from that error's
  `message` (`contains("临时文件路径非 UTF-8")`) and re-emitted it as `invalid_args` with a hard-coded sentence —
  which additionally contradicted the contract recorded further below (`--body-file` / `--notes-file` temp
  failures are **`gh_temp_file_failed`**). The wrapper is deleted; the call site propagates
  `write_workspace_temp_markdown`'s error directly, like the other four callers. **Behaviour**: that path's code
  returns to `gh_temp_file_failed` (from `invalid_args`) and its text regains the label prefix
  (「错误：PR 正文 临时文件路径非 UTF-8」).
- **Plan-rewrite injections without the machine marker are no longer hidden in the chat area (#1494).**
  `cm_display_rules::is_plan_rewrite_injected_user_content` used to fall back to three **prompt sentences**
  (`你的最终回答缺少**结构化规划**` / `crabmate_plan_semantic_feedback` / `侧向校验认为你的 **agent_reply_plan**`)
  as a compatibility shim for sessions persisted before the marker existed. All three are deleted; the
  judgement is now `contains(PLAN_REWRITE_INJECTION_MARKER)` and nothing else. Safe because **every** producer
  goes through `cm_agent::plan_rewrite::plan_rewrite_user_text_base`, whose body starts with the marker (both the
  `_with_issue` and the semantic-feedback wrappers embed that base). **Behaviour**: a `role: user` message that
  carries the rewrite text but neither the marker nor `name = CRABMATE_PLAN_REWRITE_NAME` is now shown
  (previously hidden). Messages built by `Message::user_plan_rewrite_injection` are unaffected — they are
  identified by `name` before any text is consulted. `fixtures/display_hide_user_golden.jsonl` flipped its two
  shim samples to `show`, and `plan_rewrite_hidden_only_by_marker` pins both directions.

### Removed

- **The built-in `get_weather` tool is gone, together with its config key (`BREAKING`).** It was one of the
  two 2026-10-28 Typed-runner migrations and a fixed member of every parallel read-only batch, but it only
  ever wrapped Open-Meteo behind a bespoke geocode+forecast pair of blocking calls — a use case `http_fetch`
  already covers with an approval/prefix gate the model can reason about. Removed with it: the
  `GetWeatherArgs` schema, `HandlerId::GetWeather` / `ToolExecutionClass::WeatherSpawnTimeout` (so
  `tool_registry_parallel_wall_timeout_secs."weather_spawn_timeout"` is no longer read),
  `execute_get_weather_web`, the `get_weather` sandbox runner kind, and the error codes
  `weather_api_error` / `weather_client_failed` / `weather_city_not_found` / `weather_no_current_data`
  (a caller that string-matched on them now gets the generic `unknown_tool` /「未知工具：get_weather」 instead of a body).
  **`[agent] weather_timeout_secs` and `CM_WEATHER_TIMEOUT_SECS` are removed too** — the repo rejects
  unknown keys by design, so an existing `weather_timeout_secs` in `config.toml` / `tools.toml` now
  **fails startup**; delete the line before upgrading. `self_config_info`'s `sections` list loses
  `weather` (unknown section names are ignored, so an old `["weather"]` filter degrades to empty output
  rather than an error). Existing workflow files whose node says `tool_name: get_weather` now fail
  load-time validation, exactly as a typo would. Workflows that only used weather for "what is the
  weather in X" should call `http_fetch` against the geocoding/forecast endpoints instead.

- **BREAKING: the two Web turn build-arg bags are gone (#1379).** `WebChatStreamBuildArgs` (25 flat fields)
  and `WebChatJsonBuildArgs` (22) — plus the `WebChatJobCommonParts` / `from_web_job_common` relay between
  them and `TurnRequest` — collapse into one `WebTurnInputs` (10 fields) and an explicit
  `WebTurnEndpoint::{Stream, Json}` covering all four endpoint-only inputs (`out` / `cancel` / `web_tool_ctx` /
  `paused_reason_sink`). Both structs were `#[doc(hidden)]` and never entered the promise surface
  (`fixtures/public_api_golden.txt` stays at 112 items), so only code that spelled
  `crabmate::WebChatStreamBuildArgs` literally breaks. `TurnRequest::web_chat_stream` / `web_chat_json` are
  removed with them: call `TurnRequest::web(shared, session, llm, inputs)` instead, which now owns the three
  derivations both call sites used to copy (memory scope from `conversation_id`, trace span from
  `job_id + conversation_id + request_id`, transport defaults). The endpoint difference is a single `match`,
  so the JSON endpoint can no longer be handed a `cancel` flag that would be silently ignored.
- **BREAKING: `tool_result_envelope_v1` / `CM_TOOL_RESULT_ENVELOPE_V1` are removed (#1440 K6/K7).** The flag
  let a deployment turn `role: tool` messages back into plain text, which made the whole evidence pipeline
  re-derive "was this a build?" from output wording. `crabmate_tool` is now the only shape. A
  `tool_result_envelope_v1` key in `[agent]` fails as an unknown field (delete the line); the environment
  variable is ignored. The `ToolTranscriptConfig` field and the whole `bool` parameter chain behind
  `emit_tool_result_sse_and_append` are gone with it, so no code path writes a plain-text `role: tool`
  message any more.
- **Two "guess the task type from output text" fallbacks are deleted (#1440 K6/K7).**
  `evidence::run_command_output_looks_like_verify` (10 markers) and
  `auto_summarize_experience::run_command_looks_like_build` (8 words) are gone: this turn's `run_command`
  output always carries the `命令：` line, so `structured_payload.invocation` is always present and the
  fallbacks were unreachable — keeping them only let `make sure …` in some output count as a build. Turn
  evidence and auto-experience now read the command line only. If a future early-exit path stops emitting
  `invocation`, that message simply stops counting as a build (the conservative direction) and
  `run_command_verify_requires_structured_invocation` will flag it.

### Fixed

- **空 `prefs.json` 的 `GET /user-data/prefs` 曾回 `{"schema_version":0}`（#1597 顺带）。**
  `UserPrefs` 用 `derive(Default)`，而 `#[serde(default = "default_schema_version")]` 只在反序列化缺键时生效，
  于是「文件不存在 / 空对象」这条路径给出 `schema_version = 0`，与 serde 缺键时的 `SCHEMA_VERSION` 不一致，
  按 `SCHEMA_VERSION` 校验的客户端会误判。改为手写 `impl Default`（`schema_version: SCHEMA_VERSION`），
  字段清单由编译器强制与结构体同步（与 `WebSessionsFile` / `McpServersFile` 同写法）。

- **`gh_*` 写工具的 `extra_args` 能覆盖已校验字段（#1595）。**
  pflag 对标量 flag 取后者，而 `extra_args` 恒追加在 argv 末尾——`{"method":"GET","extra_args":["-X","DELETE"]}`
  能把 `gh_api` 的方法白名单顶掉；`{"title":"ok","extra_args":["-t","带\n换行的标题"]}` 能绕过
  `validate_pr_title`；`["-R","other/repo"]` 绕过 `validate_repo`；`["-F",".env"]` 把工作区文件内容
  当 Issue/PR 正文发到远端（`.env` 这类相对路径过得了原有校验，且不经 `read_file`、不留工具输出）。
  这类绕过在 #1593 修 `-X` 时只堵了 `gh_api` 一个工具。
  现收敛到 `common.rs` 的 `reject_reserved_extra` / `push_extra_args_from_json(v, argv, reserved)`：
  每个子命令声明自己的保留表（长形式 + `gh <cmd> --help` 实测的短形式，含 `-e`/`--editor` 这类会挂住
  非交互调用的），前缀匹配使 `-tX` / `-t=X` / `--title=X` 同样命中。**行为变化**：这些 flag 以前被接受、
  现在整条调用报错（`--paginate` / `--fill` / `--generate-notes` 等装饰旗标仍放行）。
  每个 builder 都补了「保留表 ↔ 实际发出的 flag」对齐测试，防止两边只改一处；`gh_pr` 的 `merge` /
  `comment` argv 在 `try` 里内联拼、没有独立 builder，由表级「逐项拦得住」测试覆盖。
  匹配规则：长形式按 `=` 前整段精确比对（`--notes` 不吃 `--notes-from-tag`），短形式按前缀
  （`-tX` / `-t=VAL` 这类 pflag 粘连写法同样命中）。

- **`gh_api` 的 `query` 在无 body 的写请求里落进了请求体（#1593）。**
  `gh api` 对 `-f` 的落点取决于有没有 `--input`：无 `--input` 时进请求体（并把数字/布尔字符串化），
  给了 `--input` 才进 URL query——同一个 `query` 入参在「写方法 + 无 body」与「写方法 + 有 body」
  两条分支上语义不同，`DELETE ?force=true` 之类会变成 DELETE 请求体。
  `build_gh_api_argv` 不再用 `-f`：`query` 改由 `append_query_string` percent-encode
  （RFC 3986 unreserved 之外逐字节 `%XX`）后拼进 endpoint URL 的 query string，各方法落点一致；
  `validate_api_path` 未放宽——仍拒模型传入的 `?`，拼接发生在校验之后。
  另给 `gh_api` 的 `extra_args` 加了拒绝表：`-f` / `-F` / `-X` / `--field` / `--raw-field` /
  `--input` / `--method`。`-f`/`-F` 能重新打开这条语义漂移，`--input` 还会让 `gh` 去读 argv
  指向的文件、并与本工具写 stdin 的 body 打架，`--method` 及其短形式 `-X` 会盖掉已校验的方法白名单。
  `-H` / `--hostname` 等请求面旗标仍放行（不在本次收口范围）。
  `GhApiArgs` 的字段 doc 与工具 description 同步改口径（字段 doc 是模型唯一可见的语义）。

- **`gh_api` 带 `body` 的写操作全部返回 `Body should be a JSON object`（#1591）。**
  `gh api` 只有见到 `--input` 时才读 stdin，而 argv 构造从不追加它——body 虽已写进子进程 stdin，
  仍被静默丢弃、请求以空体发出；400 文案指向「body 形状不对」，把排查引向错误方向。
  `build_gh_api_argv` 现在按 `body_nonempty` 追加 `--input -`（与既有 `-f key=value` 的 query
  参数可共存，`gh` 2.98 实测），并补两条 argv 单测钉住「有 body 才加、无 body 不加」。
  建 issue / 发评论 / 改正文 / 放文件等经 `gh_api` 的写路径随之恢复；`gh_pr` /
  `gh_issue_create` 等走 `--body-file` 的路径本就不受影响。

- **`crabmatectl list` / `status` 的 `workspace` 被陈旧的运行期绑定盖掉，与 TUI 显示对不上。**
  `ls` / `status` 无条件拿实例 home 的 `.workspace-bound` 覆盖状态记录：声明已写成 A、绑定还停在
  上一轮会话的 B 时，`crabmatectl list` 显示 B，而 serve 实际跑 A（`GET /workspace` 也是 A）
  —— 两个面板都「对」，只是答的不是同一题。判据现收敛到 `cm_ctl/workspace_bind.rs`：
  - **绑定是否「残留」看时间**：`mtime` 早于记录里的 `started_at` 才算上一轮会话的旧目录、
    才不参与显示（`binding_is_stale`）；本进程启动后写入的绑定一律照常回填 —— 包括
    `POST /workspace {"path": ""}` 复位，以及**复位之后再设另一个目录**（复位不受那条
    409 `WORKSPACE_ALREADY_SET` 拦截，之后任意目录都能设成功）；
  - 声明省略 `workspace` / 声明里没有该实例 ⇒ 行为逐字不变（绑定仍是唯一新鲜事实，
    `stop → start` / `restart` 照旧读回它）。
  同一判据也用在 `restart_record`（重启回给客户端的 status 行同源）。另：ctl 启动「声明写了
  workspace」的实例时会删掉那份残留绑定，避免「哪天把声明里的 `workspace` 删掉」时旧目录原地
  复活。`DeclaredWorkspace` / `binding_is_stale` 都在 `cm_ctl/workspace_bind.rs`，
  `run` / `query` / `ops` 共用一份判定。

- **`check_private_file` now also checks the parent directory's write bits
  (`instances.toml` / `profiles.toml`).** A `0600` file does not survive `unlink` + recreate: removal is
  governed by the *parent* directory's mode, so a group/other-writable parent made the 0600 argument
  hollow. Loading is refused with an explicit `chmod 700` hint; unreadable parent metadata is skipped
  (fail-open), matching the `/proc/self` handling in the same function.

- **A workspace changed at runtime on a ctl-managed instance is now persisted and restored (#1183).**
  The declaration may omit `workspace` (the Client binds it after startup), and an instance may also be
  started with an explicit workspace; in both cases a later `POST /workspace` only lived in the child's
  memory, so a `restart` / `supervise` rebuild dropped the user's latest choice (back to "pending", or
  back to the startup value stored in the record). The child `serve` now writes each successful
  `POST /workspace` value — including the empty-string reset — to
  `<state>/instances/<name>/.workspace-bound` (path injected by ctl via
  `CRABMATECTL_WORKSPACE_FILE`; a directly launched `serve` has no such variable and writes nothing).
  The file is written atomically and is treated as newer than `InstanceRecord.workspace` by
  `restart` / `supervise` / `ls` / `status`; a declaration that names a workspace still wins. The value
  is **not** written into `instances.toml` — the declaration stays the author's input — and `prune`
  removes the binding along with the record so a re-created instance cannot resurrect it.

- **`/workspace/git` returned paths from outside the workspace root when `status.relativePaths`
  was off (#1498).** The old root-vs-outside test was "path starts with `../`", which silently
  depended on `git status` emitting cwd-relative paths. With `status.relativePaths=false`
  (per-user or per-repo config) the paths become repo-root-relative, so `outside.txt` no longer
  started with `../` and was counted as inside — `counts` inflated, and once a file list exists
  it would have leaked concrete out-of-root paths. The projection now asks git for its own
  ground truth (`rev-parse --show-prefix`) and crops by prefix, which no git config can move.
  While there, the probe pins the remaining shape-affecting configs with `-c`
  (`core.quotePath`, `status.renames`, `core.fileMode`) and reads `--porcelain=v2 --branch -z`:
  the record framing becomes NUL-separated and paths come back verbatim, so non-ASCII, spaced,
  quoted or newline-containing filenames survive intact (previously non-ASCII paths were
  C-quoted with octal escapes, harmless for counts but garbage in a list).
  `--untracked-files=normal` is spelled out explicitly: `-z` does **not** imply `-uall`, so the
  `counts` semantics did not change.

- **Plan-rewrite injections are hidden again — the rule was matching a sentence nobody produces (#1478).**
  `is_plan_rewrite_injected_user_content` looked for `你的最终回答缺少**结构化规划**`, but the only producer
  (`plan_rewrite_user_text_base`, which also backs `_with_issue`) emits
  `…缺少**或未通过**结构化规划**校验…`. So every "missing field / parse failed" rewrite prompt leaked into the
  chat transcript. The display golden was pinned to a third, hand-written wording and never caught it.
  Producers now write a stable machine marker (`PLAN_REWRITE_INJECTION_MARKER = 【规划重写】`) at the head of the
  base text, and the rule keys off that marker instead of prose. The three legacy substring checks stay
  **only** to keep already-stored turns hidden, and the golden gains a `show` case for a plain user message that
  merely mentions 结构化规划, so the rule cannot quietly widen back into substring matching.
  User-visible: those prompts disappear from the transcript. **Client must bump its `crabmate` rev** — the
  frontend calls `cm_display_rules::user_message_should_hide_for_chat_display` directly and keeps no copy.
- **A failed `git clone` now says why (#1440 K4).** `CLONE_GIT_FAILED` used to carry only
  `git clone 失败（退出码 Some(128)）` — the `Option` Debug form, and no cause at all. It now renders the exit
  code as `128` (or `被信号终止` when the process was signalled) and appends the last 3 **redacted** stderr
  lines (≤400 chars). Error codes are unchanged.
- **The "no GitHub credentials" branch no longer asserts it was a credentials problem.** With no token, *any*
  GitHub HTTPS failure returned `CLONE_AUTH_REQUIRED` with "需要有效凭据" — so a public repo cloned over a
  broken network, or a repo that does not exist (GitHub answers `404` for a private repo you cannot see),
  told the user to go configure a token, and they hit the same failure after doing so. That branch now lists
  the possible causes and points at the stderr tail; the token-present-but-rejected branch may still state it
  plainly. Codes are unchanged, so clients keying on `CLONE_AUTH_REQUIRED` keep working.
- **The clone auth-wording heuristics finally have tests.** `line_suggests_git_auth_failure` had zero
  coverage, so its documented promise not to match generic fatals (`could not read from remote repository`,
  `Could not resolve host`, `repository not found`) was not enforced. Added hit / miss tables plus a
  `clone_fail_code_and_message` decision matrix.
- **An upstream `5xx` is no longer reported as a rate limit (#1440 K3).** The quota / rate-limit check was a
  substring scan over the user-facing message, which always embeds `（HTTP {status}）` — so an upstream `503`
  matched the `HTTP 503` needle and surfaced to clients as `LLM_RATE_LIMIT` / HTTP **429**. The SSE golden
  hid this because its 503 case used a synthetic message that production never emits.
- **The decision now happens once, at the construction point.** `LlmCallError` carries a structured
  `LlmFailureClass` decided from the HTTP status plus the **raw response body** (never the rendered message),
  `LlmCompleteError` gained a `RateLimit` variant, and the SSE code / HTTP status mapping reads that variant
  instead of the text. Goldens add the real 503 wording, `402 → 429`, and the 401 balance-wording case.
- **`401` / `403` / `404` now short-circuit the wording scan.** A body like `账户余额充足` or
  `quota exceeded` behind an auth / route failure is now reported as that failure. This is a behaviour change
  for those statuses: `403` / `404` carrying quota wording used to become `LLM_RATE_LIMIT` / `429`.
- **The CLI exit-code path is unchanged.** `classify_model_error_message` still scans the error string — it
  only ever gets a string, with no HTTP status — and is now documented as such. No wire change:
  `SSE_PROTOCOL_VERSION` stays **v2**.

## [0.9.1] - 2026-11-18

**First stable tag after `v0.9.0`.** The `v0.9.1-alpha.0` pre-release carried the completion-judgement rework
  (#1401 / #1414 / #1415); this cut adds the follow-up sweeps. Two of that rework's switches land **on by
  default**, so an untouched deployment does notice it: the Act turn-start read-only narrowing now costs **one
  extra LLM call per turn**, and early stop has a single verdict path — with `completion_judge_enabled` off, no
  `API_KEY`, or a failed judge call, **no turn stops early at all** (it runs to the iteration cap). The offline
  keyword heuristics are gone, so the narrowing is also absent when the gateway is unreachable (fail-open). On
  top of that, auto experience summarization now defaults to **off** (#1438) and the 「只说不做」build-idle
  correction is removed outright (#1440). **No SSE / HTTP wire change** — `SSE_PROTOCOL_VERSION` stays **v2**.

### Fixed

- **Tool-batch early stop no longer ends a turn without a final answer (#1414).** The gate runs after every
  tool batch and used to stop the loop even when that round's assistant produced only `tool_calls` — the user
  saw tool output, no answer, and `stream_ended: completed`, because the terminal fallback could only replay a
  reasoning fragment. It now requires a visible final answer for the turn, and otherwise injects the existing
  "missing final answer" nudge and continues one more round.
- **A successful verify run no longer marks a task done by itself.** The generic evidence fallback treated any
  successful `cargo_check` / `cargo_test` as proof the goal was met, so an unrelated or mixed task was marked
  complete mid-flight (measured: a turn whose user message was just `1+2` was stopped right after a passing
  `cargo_check`). Layer ① now only reports facts; whether those facts are **enough** is layer ②'s call.
- **Only a text-only assistant turn counts as the final answer before early stop (#1414).** Counting any
  assistant body ≥24 chars let a "here is my plan, now I will run the tests" narration satisfy the gate, so a
  turn could still stop before the user saw a conclusion. Narration that carries `tool_calls` no longer counts.
- **A turn ending with tools but no answer now gets a deterministic closing summary.** The missing-final-answer
  nudge has a 2-injection budget; once exhausted the terminal fallback had nothing to emit and the turn ended
  with tool output only. It now falls back to a single-line, truncated digest of the last tool result
  (`stream_ended: fallback`).
- **A `"make\n"` marker could never match in the build-progress table (#1422).** The matcher
  required a right-hand token boundary even when the marker itself ended in a newline, so a `make`
  line followed by more output was never counted as build progress.

### Changed

- **Act turn-start read-only narrowing is now a semantic judgement, not keyword matching (#1401).**
  The old `at_turn_start` heuristics matched three substring tables: they missed explicit prohibitions
  such as 「别动代码」 while misfiring on `explainer` / `show token`. They are deleted and replaced by one
  short tool-less call at turn start that answers a single yes/no question; a `true` verdict narrows the
  turn to `review_readonly` exactly as before (tool-list filtering + execution-time early-deny).
  **Fail-open**: disabled / call failure / cancelled / unparsable → **no constraint**. Note this means
  the protection is absent when no `API_KEY` is configured or the gateway is unreachable — the old
  heuristics worked fully offline.
  New key `turn_execution_constraint_judge_enabled` (`CM_TURN_EXECUTION_CONSTRAINT_JUDGE_ENABLED`,
  default `true`) costs **one extra LLM call per Act turn**; it is independent of
  `completion_judge_enabled` (different consumer, so turning that one off does not disable this).
  The `先问我 / 先确认` hint (`ask_before_mutation`) is removed together with the heuristics.

- **The completion judge is now on by default (`completion_judge_enabled = true`).** With the removals below,
  layer ① no longer decides completion from task wording, so build/test and read-only turns depend on layer ②.
  Cost stays bounded: at most **3** judge calls per turn, an evidence-fingerprint dedupe, `max_tokens` 512, and
  fail-open (a failed or unparsable judgement never yields an early stop). **Turning it off means those turns no
  longer stop early** — only the domain detector (the C++ write → compile → run triple) can still allow it.
- **Judge input is windowed, and its verdict is shared with the synchronous gates.** Two follow-ups made the
  removal above safe: the judge now receives only the evidence since the last real user message (it used to get
  the whole history, so a *previous* task's passing `cargo_test` could be cited to complete the current one —
  the anchor check only asks whether a `verify`/`write` success exists, not whose), and the verdict is cached
  per turn so the redundant-probe gate, which is synchronous and cannot call the judge, reaches the same
  conclusion as the early-stop gate instead of diverging.
- **Early stop now depends entirely on the judge.** With layer ① gone there is no deterministic short-circuit:
  when `completion_judge_enabled` is off, `API_KEY` is absent, or the judge fails, **no turn stops early** and it
  runs to the iteration cap. That is the accepted cost of a single verdict path. Golden coverage moved to
  `confirmed: true` / `false` rows on the `suppress_replanning` and `redundant_tools` cases.
- **Fewer redundant-probe suppressions once a goal is met (#1422).** Plan-step description markers
  now go through the same token-boundary matcher as the other text heuristics, so English markers no
  longer hit word-internal substrings (`build` no longer matches `rebuild` unless the `re-` / `-ing`
  form is listed explicitly). Expect **more tool calls and slightly higher token cost**, not fewer:
  the miss direction is deliberately conservative. `make ` / `cmake` and the Chinese markers are
  unchanged.
- **Payload tool headers now carry an explicit `ok: true`** for `read_file` / `read_dir` /
  `list_tree` / `search_in_files`, replacing the implicit "a header means success" convention.
  Visible to clients in SSE `structured_preview`; `SSE_PROTOCOL_VERSION` stays **v2**.
- **Auto experience summarization is now off by default (#1438).**
  `long_term_memory_auto_summarize_experience` / `CM_LONG_TERM_MEMORY_AUTO_SUMMARIZE_EXPERIENCE`
  defaults to **`false`**: the judgement "this failure→success is worth remembering" moves to the
  model itself, which calls the `summarize_experience` tool (the shipped system prompt gained a
  matching paragraph). With the server-side gate off by default, the keyword table behind
  `user_message_suggests_task` decides nothing unless you re-enable the key, and `run_command`
  build detection now reads the structured `invocation` instead of scanning output text.
  Set the key to `true` to restore the previous server-side fallback. Deduplication
  (`has_duplicate_text`), `max_entries` eviction and content validation are unchanged.

### Removed

- **Keyword heuristics are gone from the completion-evidence layer (#1415).** Two paths were removed rather than
  extended: `build_or_test_intent` (13 substring matches — `"test"` hit `greatest`, `"make"` hit `make sure`,
  while a composite task like "refactor X without changing behaviour" matched nothing) and
  `assistant_gave_conclusion` (treating a "done / completed" self-report as completion evidence). The same facts
  no longer flip verdicts on wording.
- **Layer ① and its domain detector are deleted (#1415).** `GOAL_EVIDENCE_DETECTORS` had exactly one entry — the
  C++ write → compile → run triple — and `is_program_build_run_request` was itself substring matching, so keeping
  it meant two verdict paths over the same facts. `task_level_evidence/` now only collects structured evidence:
  `GoalCompletionEvidenceCheck`, `common.rs` and the whole of `verify.rs` are gone, together with the
  `AllowEarlyStop` / `DenyEarlyStop` decision variants and the golden `early_stop` case type. The
  `turn_completion_deny_reason` value emitted when a gate blocks also changed: `early_stop_not_allowed` is now
  `completion_not_confirmed` (the gate no longer has an evidence layer to name) — update any log filter or
  dashboard keyed on the old string.
- **BREAKING: removed the orphaned acceptance verification kernel (#1429).** `AcceptanceSpec`,
  `AcceptanceEvidence`, `VerifyOutcome`, `ExitCodePolicy`, `FileResolveKind`, `verify_against_spec`,
  `verify_plan_step_acceptance_for_tool_message`, `parse_exit_code_from_combined_output`,
  `effective_plan_step_acceptance` and `default_exit_code_for_build_execution_description` had no
  production caller left after `chore(staged-removal)` deleted the staged engine and `GoalVerifier`
  — only goldens and unit tests referenced them, and those went with them. The two survivors kept at
  that point (`apply_executor_kind_acceptance_defaults` and `PlanStepAcceptance::is_effective`) were
  themselves removed in the follow-up sweep below.
- **BREAKING: removed the now-orphaned `PlanStepV1` acceptance / retry / transition fields (#1427).**
  With the verifier gone (#1429), `acceptance` (`PlanStepAcceptance`, `JsonPathEqualsRule`),
  `max_step_retries` and `transitions` (`PlanStepControlFlow`) had no reader left — and
  `validate_plan_step_transitions` kept strictly validating a state machine that nothing executed.
  Removed alongside them: `cm_agent/acceptance/` (whose only job was injecting `expect_exit_code`),
  `align_plan_step_acceptance_with_executor_kind`, the `normalize_*_acceptance_in_place` helpers, and
  the path-shape / keyword heuristics that fed them. `PlanStepV1` is now exactly `id` + `description`
  + `workflow_node_id` + `executor_kind`. The prompt constants (`PLAN_V1_SCHEMA_RULES`,
  `PLAN_V1_REWRITE_BRIEF_RULES`, `PLAN_V1_EXAMPLE_JSON`) no longer advertise the removed fields.
  Plans still carrying them keep parsing, since `PlanStepV1` has no `deny_unknown_fields`.
- **Removed the unwired post-step replan-suppression gate and its text tables (#1424).**
  `plan_steps_are_redundant_after_completion`, `plan_step_requires_formal_execution`,
  `evaluate_turn_suppress_replanning`, the `Allow`/`DenySuppressReplanning` decision variants, the
  `suppress_replanning` golden rows and `PlanStepV1.step_kind` had no production caller — the only
  wrapper was `#[cfg(test)]` and the golden header already said "production `outer_loop` not wired".
  With them went `FOLLOWUP_WRITE_OR_FIX_MARKERS`, `REDUNDANT_PROBE_TEXT_MARKERS`,
  `STEP_KIND_WRITE_OR_FIX` and `STEP_KIND_PROBE`, which supersedes the plan-step half of the #1422
  entry above. Kept: the tool-call redundant-probe gate (live via `outer_loop`) and the #1422 B1
  description tables — the latter did not survive the build-idle removal below. Plans still carrying
  `step_kind` keep parsing, since `PlanStepV1` has no `deny_unknown_fields`.
  The same sweep removed the plan helpers orphaned by `chore(staged-removal)` —
  `plan_steps_fingerprint`, `tool_name_implies_readonly_probe`,
  `tool_name_implies_patch_write_progress`, plus one unused
  `parse_agent_reply_plan_v1_from_assistant_message*` variant — and made five
  display/parse helpers module-private instead of re-exported (#1435).
- **Removed the build-idle「只说不做」correction (#1440).** `outer_loop_build_idle` is gone in full:
  its three keyword tables (`BUILD_MARKERS` / `BUILD_ACTION_MARKERS` / `INTENT_MARKERS`), the
  streak / feedback counters in `OuterLoopReflectMemo`, and the
  `OuterLoopReflectPreGateReason::BuildIdleFeedback` variant. With it went
  `plan_step_description_implies_build_execution` / `BUILD_EXECUTION_KEYWORDS` and the now-unused
  `cm_agent::text_markers` module. Rationale: it was a four-layer keyword heuristic guarding a
  failure mode ("promises to build, then calls no tool") that strong models rarely exhibit, while
  false positives injected a user-visible「【编排纠偏】」turn. Truncated-answer and
  missing-final-answer corrections stay unchanged; their shared prefix constant was renamed to
  `OUTER_LOOP_ORCHESTRATION_FEEDBACK_PREFIX` (text stays【编排纠偏】).

## [0.9.0] - 2026-11-15

**First stable tag since `v0.8.0`.** The `0.8.1` line only ever shipped as **pre-releases** (`v0.8.1-alpha.0` →
  `v0.8.1-alpha.1` → `v0.8.1-beta.0` → `v0.8.1-beta.1`), so this is the first artifact set on the release track after
  **`v0.8.0`**. Unlike the `0.8.1` pre-releases it is **also published to crates.io**, so `cargo install crabmate`
  picks it up (default feature `server`); the GitHub Release tarball / `.deb`, and `cargo install --path .` /
  `--git` at this tag, remain available.

One entry below is **BREAKING**, and it is the reason this is a minor bump rather than another `0.8.x` pre-release:
  `crabmatectl up|down|ls` no longer parse — the subcommands are `start` / `stop` / `list`, with **no aliases** (this
  lands pre-1.0, so the old spellings stop immediately). Everything else is additive and **default-off**, so an
  untouched deployment behaves as before: `delegate_task` (`subagent_enabled`) and the completion judge
  (`completion_judge_enabled`) change nothing until switched on, the control-plane `restart` / `status` ops and
  `supervise --dry-run --json` are new surfaces only, and the `env_file` credential channel is opt-in per
  declaration. **No SSE / HTTP wire change in this round** — `SSE_PROTOCOL_VERSION` stays **v2**.

### Added

- **`delegate_task` lets the model hand a bounded read-only sub-task to a child agent (default off).** With
  `subagent_enabled = true` the tool is injected and the model can delegate the work whose exploration surface is
  large, or whose tool log should not land in this turn: the child runs in its **own message window and budget** and
  returns a bounded report (`subagent_max_report_chars`, default 4000) instead of flushing its transcript into the
  parent. Three boundaries are deliberate. **Off means not injected**, not "injected then refused", so the model
  cannot loop on a call that is bound to fail. **The child only reaches the read-only subset** (derived from
  `is_readonly_tool`) at the parent turn's `min` permission, and `delegate_task` is excluded from the child's own
  tool set, so nesting cannot recurse — `subagent_max_depth` accepts **only `1`** and a larger value fails config
  load instead of silently doing nothing. **A busted child is not contagious**: budget exhaustion, cancellation or
  failure surfaces as a report status (`budget_exhausted`, …) and the parent turn keeps going.
  `subagent_max_llm_calls` (8) and `subagent_max_wall_secs` (300) are clamped against the parent quota — stricter
  only, never looser — and there is deliberately no `max_tool_calls` key, since the turn budget has LLM-count /
  token / wall-clock axes and nothing to apply a tool cap to. `self_config_info` gained a `subagent` section.
  Design: `docs/design/subagent_delegation.md`.
- **Turn completion is now a two-layer verdict: structured evidence first, an optional LLM judge second (default
  off).** The old evidence check read as objective but was a keyword / exit-code heuristic, and §3.2 of
  `docs/design/agent_autonomy_enhancement.md` measured the three ways it failed: the **same** fact came out
  `Satisfied` through `run_command cargo test` and `NotApplicable` through the dedicated `cargo_test` tool, a
  write-only turn was `Satisfied` with **zero** verification, and the assistant's own narration was part of the
  decision. Layer ① now only **collects** typed evidence — exit codes (dedicated `cargo_test` / `cargo_check` /
  `cargo_clippy` included), file writes, test pass/fail counts, diff excerpts — carrying a `strong` / `weak`
  strength; it states what happened and never claims completion, stays LLM-free, and is golden-testable, so the
  tool-name asymmetry cannot come back. Layer ② (`completion_judge_enabled`, default `false`) answers the part layer
  ① cannot — whether those facts are **enough** for a composite task ("refactor X without changing behaviour") or a
  read-only analysis. Its input is the task plus the evidence and **deliberately not the transcript**; a `satisfied`
  answer must cite non-empty `evidence_refs` with at least one successful `verify` / `write` record or it is
  downgraded to `unsatisfied`; and an API failure or unparsable answer keeps layer ①'s verdict — fail-open, so it
  can promote `NotApplicable` but **never vetoes** a certain conclusion and never early-stops on its own failure.
  Cost is bounded twice: at most **3** judge calls per turn (`MAX_COMPLETION_JUDGE_CALLS_PER_TURN`) plus an
  evidence-fingerprint dedupe, so a tool-heavy turn cannot mint one LLM call per batch.
  `completion_judge_max_tokens` (512) and `completion_judge_model` (empty = the default model) size the request, and
  the judge model is **not** required to differ from the executor — single-model deployments (local Ollama,
  one-model gateway) must stay usable, so self-report bias is answered mechanically ("no narration + mandatory
  anchors") rather than by swapping models. The switch is separate from `final_plan_semantic_check_*` on purpose:
  different consumers, and one shared switch would mean "want one, enable two".
- **The user-level systemd unit is now `Type=notify` (#1355 F).** `systemctl --user start` used to return as soon
  as the `crabmatectl` process existed; it now blocks until the **first reconcile round** finished, i.e. until every
  planned instance is TCP-reachable or has timed out. `crabmatectl` sends `READY=1` plus a `STATUS=` line
  ("N 个实例就绪" / which ones are not) itself: a small `NOTIFY_SOCKET` sender in `src/cm_ctl/notify.rs`, written
  against the `libc` dependency the crate already had, so **no new crate**. It handles systemd's
  abstract-namespace address (`@/…/notify`, `sun_path[0] = 0`), which `std::os::unix::net` cannot express.
  Three deliberate boundaries: with `NOTIFY_SOCKET` unset (running `supervise --watch` in a terminal) every send
  is a silent no-op, so no `--no-notify` flag is needed and `man/crabmatectl.1` is unchanged; a **partially
  failed** first round still reports `READY=1`, with the failure names in `STATUS=`, because staying silent
  would let systemd hit its start timeout and restart the whole unit; and the unit pins `TimeoutStartSec=300`,
  since the first round is serial and each step may wait `--timeout` (10s), so eight lanes can approach
  systemd's 90s default. `STOPPING=1` and `WatchdogSec` stay out of scope (both need signal handling, which is
  a separate decision).
- **The model is now told when compaction silently dropped history (#1233).** Pure group removal
  (`removed_turn_groups > 0` without an LLM summary) was invisible: the dropped turns simply were absent, so the
  model re-read the same large file believing it had never seen it. `finalize_token_budget_compaction` now appends
  one line to the **existing** `system` body (`context: 已压缩 N 组历史（before … → after …）；原文可用归档回灌`), and
  `TurnBudgetCounter::claim_budget_notice_tier` adds a second line when usage **crosses** 70% / 90%
  (`context: 本回合预算已用 …%`). Two constraints are deliberate: **no new message** — the view must stay
  "canonical minus removed" because `RemovedPrefix` archives by canonical coordinates — and **no notice when
  nothing happened**, so an unchanged `system` keeps the prompt cache warm. The LLM-summary path stays silent
  because `[较早对话已摘要，以下为压缩要点]` already tells the model.
- **`supervise --dry-run --json` exposes the convergence plan as JSON (#1355 D).** `ls` and `status` had
  `--json`, but the reconcile plan — the thing a client wants to show as "what will this round do" — was only
  available as a Chinese table. Each step now serialises with a **fixed key set** (`name` / `action` / `reason`,
  plus `restart` / `port` / `workspace` / `profile` / `no_tools` / `env_keys` / `cred_keys` with `null` where
  unused), so a client parses one shape instead of branching per action. `--json` **requires** `--dry-run`
  (enforced by clap): the result state (`started` / `stopped` / `failed`) stays out of the JSON contract, where
  the conclusion belongs to exit codes and `ls` / `status`. Env **values** never appear — only key names, in
  `env_keys` (declaration / profile) and `cred_keys` (`env_file`), pinned by `step_json_hides_secret_values`.
  New golden group `supervise_step` in `fixtures/ctl_contract.json`; the client repository needs no change
  until it wants to render plans.
- **The control-plane socket gained `restart` and `status` (#1355 B).** `supervise --socket` could only
  `add` / `remove` / `list` / `disable` / `enable`, so a client could neither restart a single lane nor read one
  instance's detail without pulling the whole list. `{"op":"restart","name":"x","grace":10,"timeout":30}` runs the
  same `ops::restart` the CLI uses and answers with the **result** — the `status --json` row plus
  `restarted` / `notes` — because a failed restart leaves the instance stopped, so `ok` must not be a mere
  acknowledgement. `{"op":"status","name":"x"}` answers with that same row plus `ok`, reusing
  `render::status_json` instead of minting a second shape. `grace + timeout` must stay within 50s of the 60s
  handler budget (`restart_budget_exceeded` otherwise): past it the client would only see `handle_timeout`
  while the instance may already be down. No CLI behaviour changed; client-side `CtlRequest` sync lives in the
  client repository.
- **`env_file` gives supervised instances a credential channel (#1355 A).** `API_KEY` / `*_TOKEN` /
  `*_SECRET` stay rejected in declaration `env` and `profiles.toml` (that is the isolation gate), so
  "resident instance + cloud model" did not actually work: every request had to carry
  `client_llm.api_key`. A declaration — or `crabmatectl up --env-file` — may now point at a
  `KEY=VALUE` file that must be `0600` and owned by the current user. It is parsed without shell
  semantics; `CM_*` plus every key the spawn whitelist owns (`PATH` / `HOME` / `XDG_*` / proxies /
  `SSL_CERT_*`) and injection keys (`LD_PRELOAD` …) stay rejected; values never reach the state
  record (only names land in `env_keys`) and are never echoed in errors. Credentials travel in
  their own `SpawnSpec.env_file_env` channel (`CredEnv`, whose `Debug` prints a key count only),
  so declaration `env` keeps rejecting them, and on a key clash the declaration wins.
  `crabmatectl up --env-file` and `run --env-file` take the same path; editing the file needs
  `crabmatectl restart` — the `--watch` fingerprint covers `instances.toml` only.

### Changed

- **`crabmatectl` subcommands are now `start` / `stop` / `list` (#1353 follow-up).** `up` borrowed
  docker-compose's "create and start the declared set" reading, but here it only starts *one* named instance —
  reconciling a declared set is `supervise --from-config` — so `start` / `stop` (matching `systemctl`) say what
  the command does. `ls` → `list` removes the last place where one thing carried two names: the control-plane
  socket has always spoken `{"op":"list"}`, only the CLI said `ls`. **No aliases** — this lands pre-1.0, so the
  old spellings stop parsing immediately. Touch points: `--help`, `man/crabmatectl.1` (regenerated),
  `docs/命令行与路由.md` / `docs/命令行契约.md` / `docs/en/CLI.md` / `README.md`, and the integration tests that
  spawn the binary; guard error strings now point at `crabmatectl stop`. The wire protocol is untouched
  (`start` / `stop` / `ls` were never socket ops), so the client repository only needs three user-facing
  strings updated — no contract pin bump.

  BREAKING CHANGE: `crabmatectl up|down|ls` no longer parse; use `crabmatectl start|stop|list`.
- **`make package-deb` is warning-free again (#1363).** The packaging script and `cargo-deb` were clean; the noise
  came from two **manifest lints** cargo prints on every `cargo build` / `cargo deb`: `cargo::redundant_homepage`
  (`[package] homepage` only repeated `repository`) and `cargo::unused_dependencies` (`urlencoding` was declared but
  never referenced in `src/`). Both are gone — the field is dropped, and the dependency is removed from
  `[workspace.dependencies]`, the `server` feature and the crate's `[dependencies]`, so `Cargo.lock` loses only
  `urlencoding 2.1.3`. The `.deb` layout, assets and maintainer scripts are untouched.

### Fixed

- **`docs_health_sweep` no longer reads its own rendered text to decide whether a phase failed.** Its two verdict
  helpers were string lookups on output it had just formatted: `spell_tool_failed` scanned for `(exit=` /
  「无法启动」, `markdown_links_failed` for `结论: 发现`. Both break silently when the rendering changes — and the
  second one was already broken: `md_output_format: "json"` renders no 「结论:」 line at all, so **every broken link
  came back as `passed`** whenever the caller asked for JSON. The phases now return real state
  (`ProcessRunReport.exit_code` / `SpellCheckStatus` / `MarkdownLinkVerdict.problem_count`), so pass-fail no longer
  depends on a glyph. Two adjacent swallows went with it: a malformed `paths`, a missing `config_path` or a missing
  dictionary file used to be reported as **`passed`** (the message matched neither `(exit=` nor 「无法启动」); it is
  now `invalid_args`, which is what the module's own doc comment already promised — only argument errors and
  execution faults return `Err`. `json_output_format_still_reports_findings` pins the format-independent verdict.
- **The error-text literals that `classify_error_code` reverse-looks-up now live in one place**
  (`cm_tools::tool_result::error_text`). The classifier matches **substrings**, so renaming a producer's wording
  silently degraded the code to `{tool}_failed` — no compile error, no failing test. Producers that can share a
  constant now do (`parse_args`, `write_precheck`, the two `run_command` short-circuit messages,
  `ToolError::unknown_tool`, `output_util`'s 「执行失败」); `RunCommandError`'s `thiserror` attributes cannot
  reference constants, so a unit test asserts their `Display` prefix instead. Also fixes a real miss:
  「参数 JSON 无效:」 was never classified and fell through to `{tool}_failed` rather than `invalid_args`.
  That one **does** widen the substring surface — a body that merely quotes 「参数 JSON 无效:」 now maps to
  `invalid_args`. Accepted because the branch only runs on the legacy path (no `ok` header, no exit code),
  where the alternative was `{tool}_failed`: equally wrong, just differently. The reverse-lookup table is
  now pinned by literal snapshots (`historical_error_text_reverse_maps_to_its_code`), so renaming a producer
  without updating the classifier turns the suite red instead of silently degrading the code.
- **`supervise` now restarts an instance when the declaration gains env keys.** Editing `[instances.x.env]`
  while a lane was `ready` produced「已就绪（无动作）」forever: `step_for_decl` only restarted for "no record /
  profile change / observed state != ready", so the declaration and the running process could disagree with
  nothing in the output saying so. `restart_reason` (profile change) now also consults `env_change_reason`,
  which compares the env keys the start spec would use (profile merge when a profile is set, `decl.env`
  otherwise) against the record's `env_keys` and asks for a restart naming the missing keys.
  **Only additions are detected, by design**: the record keeps key names and never values (#1355 A), so a
  changed value still needs an explicit `crabmatectl restart` — pinned by
  `changed_env_value_is_not_detected_by_design`. `env_file` keys do not participate (the credentials file is
  not part of the declaration fingerprint).
- **The `.deb`'s `copyright` file no longer carries the whole README (#1363).** `[package.metadata.deb]` pointed
  `license-file` at `README.md`, so `cargo-deb` wrote the 15 KB README in as the license body of
  `/usr/share/doc/crabmate/copyright`, under a `Comment: Copyright information missing` header — a DEP-5 file whose
  only license text was prose. It now points at `LICENSE` (the real Apache-2.0 text) and declares
  `copyright = "CrabMate contributors"`, so the file opens with `Copyright:` / `License: Apache-2.0` and the comment
  is gone. Nothing else moved: `README.md` still ships under `/usr/share/doc/crabmate/`.
- **`crabmatectl restart` no longer trips over its own previous process's port.** A lane whose `down` ended in
  `SIGKILL` could be judged `port_in_use` on the immediate `up`: the signal only means "delivered", so the old
  listener may still own the address for a few hundred milliseconds (this surfaced as a flaky `ctl_process`
  failure on a 2-core runner). `restart` now waits until the port is genuinely bindable (5s cap) before
  re-spawning, and otherwise fails with `port_in_use` that names the instance and suggests a retry.
- **The `.deb`'s user-level supervisor unit no longer ships a dead `ExecStart`.** The packaged
  `/usr/lib/systemd/user/crabmate-supervise.service` inherits the source-install path
  `%h/.local/bin/crabmatectl`, which does not exist on a deb install; `postinst` now writes the corrected
  `ExecStart` into `/etc/systemd/user/crabmate-supervise.service.d/10-deb-binary-path.conf`
  (removed on `purge`). Previously `systemctl --user enable --now` failed with `203/EXEC`.

### Security

- **`quinn-udp` bumped to 0.5.16 for RUSTSEC-2026-0538.** The affected 0.5.14
  ("receive loop can spin after a truncated datagram") came in transitively through `reqwest 0.12` (pulled by
  `hf-hub` on the `fastembed` path, not the workspace's own `reqwest 0.13`); `cargo audit` failed the
  `Dependency security` job on it. The lockfile now resolves 0.5.16 (advisory's `>=0.5.16, <0.6.0`); the only
  other lockfile delta is four Windows-only `windows-sys` references that cargo corrected from a stale 0.52.0
  to 0.61.2.

## [0.8.1] - 2026-11-12

**Git pre-release `v0.8.1-beta.1`** (fourth pre-release of the `0.8.1` line, after `v0.8.1-alpha.0`,
  `v0.8.1-alpha.1` and `v0.8.1-beta.0`; still the first thing after **`v0.8.0`** on the release track). crates.io remains **`0.8.0`**
  (`cargo install crabmate` does not pick this up). Install from the GitHub Release tarball / `.deb`, or
  `cargo install --path .` / `--git` at this tag. **Not** a crates.io publish.

Two entries below are **BREAKING** for existing configs: `permission_confirm_tools` and `skills_top_k` are both gone,
  and a leftover line for either one in `[agent]` now fails the config load — read `Removed` before upgrading.
  Everything else is behaviour-preserving: the `run_command` rewrite explanations stay opt-in
  (`CM_RUN_COMMAND_ECHO_REWRITES`), and the skill-description fix only changes text that used to render as a
  literal `>-`.

This round adds **two more BREAKING entries on the SSE / API side**, so read `Changed` and `Removed` before
  upgrading a pinned client: `tiktokenPromptTokens.used_input_tokens` is now always the tiktoken estimate
  (upstream `usage` moved to `provider_input_tokens`), and `sse_capabilities.terminal_order` is gone.
  `SSE_PROTOCOL_VERSION` stays **v2** — no field was added or removed on the wire.

### Added

- **`skill_read`: skills 正文改为按需读取（discovery-based loading, #1326).** It takes a callable id only
  (frontmatter `name` / flat-file stem / `<id>/SKILL.md` dir name) and resolves it through the same logic as
  `/<skill-id>`, so the readable scope is exactly the configured three skill layers — which is why it can also reach
  the user layer (`$XDG_CONFIG_HOME/crabmate/skills`) and the system layer (`/etc/crabmate/skills`) that `read_file`
  cannot touch (they live outside the session workspace). Bodies are truncated at `skills_max_chars`.
- **Four port traits are now part of the promised SDK surface (S6-d).** `TurnEngine` / `PolicyEngine` /
  `ApprovalBroker` / `SessionStore` and their signature closure (`TurnOutcome`, `RunAgentTurnError`,
  `ConversationRetention`, `ConversationTurnSeed`, `SaveConversationOutcome`, `BranchTruncateOutcome`, `ArchiveRow`, ...)
  are exported from the crate root, so a downstream crate can implement and inject them instead of only calling
  `run_agent_turn`. The promise list grew from 50 to **67** of 112 root items, and the new
  `tests/ports_implementable.rs` implements all four from outside the crate — the only hard evidence that
  "promised" means "implementable". `ToolExecutionHost` / `ToolDispatch` / `ToolOutcomeRecorder` are deliberately
  **not** hoisted (their signatures name crate-internal types), no `prelude` is added, and no existing type was
  renamed: `ChatCompletionsBackend`, `TraceSink` and `mod tool_sandbox` were already promised, so renaming them
  would have been breaking. `async_trait` is re-exported for version alignment only — the `#[async_trait]`
  expansion still refers to `::async_trait`, so downstreams keep their own dependency on it.

- **The `context_compaction` debug line now names its caller and survives the no-budget case.**
  `ContextCompactionReport` gained `format_for_log()`, and both callers now go through one
  `log_compaction_report(phase, report)` helper. Before this only `prepare_messages_for_model` emitted the line — the
  read-only `/btw` entry (`prepare_readonly_model_messages`) compacted with no log at all — and it was gated on
  `budget.is_some()`, so with `llm_context_tokens = 0` (the char-budget fallback path) nothing was printed. That is
  exactly the path where "how much did trimming actually remove" had no answer in the logs. The line also reports
  `context_window_tokens`, `vendor_overhead_tokens`, `compressed_old_tool_messages`, `token_triggered`,
  `summarized_for_token_budget` and `provider_input_tokens`; budget fields print `-` when no budget is configured, and the
  prefix is `phase=session` or `phase=readonly`.

- **Markdown line length is now a ratchet gate (`md-line-length-ratchet`); no hook looked at prose width before.**
  Measured over the 135 markdown files here, the p90 prose line is already **177** display columns — the "one paragraph per line" shape Chinese
  docs drift into — so making 160 columns a hard limit would have turned the whole tree red on day one. The gate therefore follows `unwrap-ratchet` /
  `tool-name-literal-ratchet`: per-file counts of lines over **160 display columns** (East Asian wide characters count as 2, tabs as 4) are
  frozen in `scripts/md_line_length_baseline.txt` and may only go down — **2148 lines across 107 files** today. Table rows and fenced code
  blocks are exempt because wrapping them is not a fix (a table row is still one row; wrapped code changes meaning); everything else must fold.
  Counting alone leaves a hole, though: delete one long line, write a longer one, and the per-file count is flat. So the gate carries a second,
  orthogonal constraint — a **single-line hard cap** (`hard-limit=` in the baseline header, initial **4883** columns = today's longest line,
  `docs/工具说明.md:55`), which rejects any line past it regardless of the frozen count and may also only be lowered (the script refuses a
  `--hard-limit` raise). Shrinking it is the point: fold the long lines, then write the smaller number into the header to lock the win in.
  The header also records `limit=` / `count-mode=`, so an exploratory `--limit 200` cannot be mistaken for a mass regression. Consequence for
  contributors: a new entry in this file has to be hard-wrapped as well — being the changelog exempts nothing.

- **A version bump is one command again (`make set-version`), and the derived files can no longer drift silently.**
  `Cargo.toml` → `[package] version` is the single point of truth for the *source*, but `docs/openapi.json` → `info.version`,
  both `man/*.1` pages and `Cargo.lock` carry it too, and each was expected to be edited from memory. Cutting `v0.8.1-alpha.0` showed the cost:
  openapi drifted (the `client-contract` job failed with a message that reads like contract drift)
  and both man pages kept saying `0.8.0` with no signal at all. `make set-version VERSION=X.Y.Z[-pre]` rewrites all four,
  re-resolves the lockfile and prints the CHANGELOG heading (core version only — a `-pre` heading breaks `release.yml`'s extraction)
  plus the link-reference line; it writes files and never commits or tags. `scripts/check-version-sync.sh` (pre-commit + `ci.yml`)
  asserts the four agree and names the drifted file. Refs #1269.
- **The user-level systemd unit now starts `crabmatectl` with `--socket`.** `packaging/systemd-user/crabmate-supervise.service`
  ran `supervise --from-config --watch --restart on-failure` with no control plane, which left TUI / Desktop without
  `/ctl`, `/lane new`, `/lane close` and `/lane open` — those go through the unix socket precisely because the client
  is forbidden to spawn `crabmatectl` or to write `instances.toml` itself (that would race `--watch` on one file).
  It now passes an explicit `--socket %t/crabmate/ctl.sock` and declares `RuntimeDirectory=crabmate` (+ `0700`), so the
  socket is derived from the same `$XDG_RUNTIME_DIR` the clients compute and disappears with the unit on
  `systemctl --user stop`. No `src/` change; the Server side already offered the control plane.
- **Two-gate context self-check (#1342).** Config load now compares the message-count cap against the token trigger
  (`max_message_history × assumed 1,200 tokens/message` vs `trigger_tokens`) and logs a `warn` with the suggested cap
  when the count gate would fire first — the failure mode behind #1339. `crabmate doctor` prints the same comparison
  (window → input budget, both gates, which fires first). The trigger formula now has exactly one implementation
  (`cm_config::context_gates`), shared by the runtime budget, the self-check and doctor, so the three cannot drift.
- **Config layer precedence is now data, not call order (#1342).** Five layers (embedded → user TOML → `CM_*` env →
  user-data → explicit CLI flags) are expressed once in `cm_config::layer_precedence::LAYERS`, and `LayerTrace` records
  which layer last changed `llm_context_tokens` / `max_tokens` / `max_message_history` /
  `tool_registry_disabled_tools` / `web_api_bearer_token`. `crabmate doctor` prints the order plus those
  `key → last writing layer` rows (secrets as set/unset only), so "who wins" is answerable without reading the call
  sequence (#1340's root cause). A fixture-driven matrix (`fixtures/config_layer_precedence.json`) fails if a layer
  moves.
- **Two-gate warning names an unreachable suggestion.** When the computed cap exceeds the `max_message_history` upper
  bound (1024), the warning says so and points at `context_token_trigger_percent` instead of an impossible value; the
  bound is now defined once and shared with config validation.

### Changed

- **The skills index now lists every skill with its description** (`id — description`). Entry count is no longer
  bounded by `skills_top_k`, only by `skills_max_chars`.
- **`skills_top_k` defaults to `0` instead of `4`** (per-turn body pre-injection is off by default), so the first
  `system` message stops changing every turn (the session prefix cache survives) and the skills directories are no
  longer rescanned per turn. `0` is now a valid value (the validation range was 1–64); `skills_top_k > 0` keeps the
  old scored-selection path.
- **The skills index is composed when the first `system` message is built, using the session workspace root** as its
  scan base (the same base `skill_read` uses), instead of being baked into the process-level `finalize` output with
  `run_command_working_dir`. Multi-workspace servers now list exactly the skills the session can actually read; a
  failed scan only logs a warning and drops the index instead of failing the whole turn.

- **`turn-replay-events.jsonl` writes `context_inject` / `context_trim` details as JSON objects, not double-encoded text.**
  Both events already produced a JSON string for `detail`, which replay then wrapped again as
  `{"text": "<json string>", "phase": …}` — reading `before_tokens` offline meant `jq '.detail.text | fromjson'`. They now
  go through `append_turn_replay_event_json_if_configured`, so `jq '.detail.before_tokens'` works directly. Details that
  are not JSON containers (plain text, JSON scalars) keep the old wrapper, so every other event is unchanged, and
  `crabmate sse-replay` still behaves the same — it only maps `llm_response_done`. Scripts pinned to the old
  double-encoding for these two events must drop the `fromjson`.
- **The semver promise is now an explicit, gate-checked list instead of "whatever is `pub` at the root" (S6).**
  The docs described the `server` promise as "the explicit `pub use` at the root", which is not a list but the automatic set of root `pub` items:
  any new `pub` joined the semver promise with zero friction,
  the opposite of the recorded decision. The promise is now `fixtures/public_api_golden.txt` — **96** names, **50** `promised` / **46** `excluded`,
  each tagged with the surface it appears on. `scripts/check-public-api.py` runs on every commit and fails on a root `pub` in neither bucket,
  on a vanished item, and on a `promised` item carrying `#[doc(hidden)]` or `#[deprecated]`;
  `CRABMATE_PUBLIC_API_BLESS=1` rewrites the file but deliberately files newcomers as `unclassified`,
  so a new public item cannot be laundered into the promise. Three `excluded` items gained `#[doc(hidden)]` and left rustdoc. No wire protocol,
  config key, tool surface or Client change. Refs #1297.

- **The CLI's subcommand now survives to the dispatcher, and the command layer is thin again (S5, BREAKING for Rust callers of `parse_args`).**
  `parse_args` flattened the 14-variant clap enum into **24** `Option` fields, so `cli_run.rs` walked **11** `try_early_*` probes asking "
  is this the command the user asked for" — information the parser had just discarded,
  and three disconnected places to edit per new subcommand. `ParsedCliArgs` is now `{ global, command }` and a single `match` dispatches. **Breaking
  for Rust callers**: the flat fields are gone, and with them `ExtraCliCommand` and `E2eCliArgs`;
  two derivations that were never parse results moved to where they are interpreted (`ServeCmd::bind_port()`,
  the `CM_HTTP_HOST` fallback). The CLI surface is untouched — no `#[command]` / `#[arg]` attribute changed,
  so `--help` and `man/crabmate.1` regenerate byte-identically and every subcommand keeps its exit code, output and `API_KEY` requirements. Refs #1295.

- **`src/cm_cli/` is now the CLI's single entry point, and its shape is enforced by scripts rather than by convention (S5).**
  The five `cli_run*.rs` files became `cm_cli/`: `mod.rs` holds `CliContext` plus one `match`, one module per command family,
  and a `serve/` subdirectory carries the serve assembly;
  `cli_run.rs` went **493 → 34 lines** and now only installs logging. `CliContext` deliberately holds no config,
  so a broken config cannot block repairing the keyring. Two design rules that lived only in prose are now hooks:
  `scripts/check-crate-deps.sh` forbids `src/cm_cli` → `crate::cm_internal`,
  and `fn_nloc_rust_metrics.py` keeps `cm_cli/*.rs` at **≤ 200 lines**. One premise did not survive:
  moving the serve assembly into `cm_web_host` collides with axum's `FromRef` orphan rule, so it stayed root-side. No wire protocol,
  config key or SSE event moved. Refs #1295.

- **The conversation store no longer rides on the `web` feature graph: a new `sqlite` feature carries it, and `StructuralCommit` moved into `cm_types`.**
  The store needs only `rusqlite` plus the `protocol` types but inherited Axum and the whole turn orchestration,
  which made reusing it from `save-session` / `bench` / a terminal impossible. `StructuralCommit` is now `cm_types::StructuralCommit` (**additive**,
  and the old path is re-exported so no caller changes), the module sits under `#[cfg(feature = "sqlite")]`,
  and `web = ["sqlite", …]` with `default = ["server"]` unchanged keeps existing builds compiling exactly the same code. The proof is that
  `cargo check --no-default-features --features protocol,sqlite` now genuinely compiles the store instead of skipping it. Refs #1278.

- **The turn facade got its documented names — `TurnRequest` / `TurnEngine` / `TurnOutcome` — and `run_agent_turn` left the `nloc` danger zone (197 → 177).**
  Two mechanical slices of S2 (#1285). `turn_runner::TurnRunner` / `DefaultTurnRunner` / `default_turn_runner()` were `pub(crate)` with three call
  sites,
  so they became `TurnEngine` / `DefaultTurnEngine` / `default_turn_engine` and keep no alias. `RunAgentTurnParams` is public API — `lib_server.rs` is
  `include!`d into the root and an external test consumes it — so it became `TurnRequest` with a `#[deprecated]` type alias for one migration window.
  `TurnRunOutcome` → `TurnOutcome` stays a type alias:
  turning it into a struct was a separate decision still open. The 61-line `RunLoopParams` literal now goes through a private intermediate,
  which is what bought the function its headroom; total file lines went **up**, and that is stated rather than hidden. No behaviour change. Refs #1285.

- **`TurnOutcome` now carries a read-only `stats` alongside the structural commit (BREAKING for Rust callers).**
  "How many LLM calls did this turn make / was it degraded / was the answer truncated" could only be answered by reading `PerTurnFlight`,
  `TurnBudgetCounter` and the SSE `done` frame separately,
  so the aggregate lived nowhere. It is now `TurnOutcome { commit, stats }` with
  `TurnStats { llm_calls, outer_loop_iterations, estimated_tokens, elapsed_secs, degraded, truncated }`,
  every field a snapshot of an existing counter taken before the loop state is dropped. Per-turn tool-call count is deliberately absent:
  `ToolOutcomeRecorder` is process-wide, so any number reported there would be unrelated to the turn. Three consumers adapted;
  error paths still carry no stats. Refs #1285.
- **BREAKING: turn usage is now two planes and `/status` exposes the input budget (#1347 S3b).**
  SSE `tiktokenPromptTokens.used_input_tokens` is now **always the tiktoken estimate**; upstream `usage` no longer
  overwrites it and only appears in `provider_input_tokens`. `counting_source` no longer takes the value
  `provider_usage` — that field now describes only the estimator (`matched_tokenizer` / `fallback_tokenizer` /
  `conservative_bytes`). `prompt_tokens` stays message-only as the legacy fallback it was documented to be.
  `StatusShellView` gains an optional `context_budget`
  (`context_window_tokens` / `max_input_tokens` / `trigger_tokens` / `target_tokens`), derived from the same
  `cm_config::context_gates` as the runtime budget and `crabmate doctor`; the doctor's context block now labels
  itself "预算推导，非回合实测". `StatusShellView` and `ContextBudgetView` are **response** bodies and no longer
  `deny_unknown_fields`, so a client pinned before this change keeps working (it ignores the new key) — the
  attribute is still used on request bodies where rejecting typos matters. **Migration:** upgrade the client pin
  (`client-contract-v0.3.0`) to actually consume `context_budget`; nothing breaks if you don't. `SSE_PROTOCOL_VERSION`
  stays `2` (the field set is unchanged; only the semantics of `used_input_tokens` tightened, so state bars on
  providers that report usage will read 1–3 % lower).
- **`context_trim` carries an explicit `history_removed` flag (#1345).** The SSE timeline event used to distinguish
  "tool output truncated" from "history trimmed" only through its localized `title`, so consumers reset the
  context-usage watermark on *every* tool-body truncation: the status bar dropped each turn while no history was
  actually removed (`removed_turn_groups=0`, `summarized=false`). The `detail` now always includes
  `history_removed = count_hit || char_hit || summarized || removed_turn_groups > 0`; consumers should reset the
  watermark only when it is `true` and otherwise keep the rolling maximum. Additive field — the title, existing
  fields and `SSE_PROTOCOL_VERSION` are unchanged.
- **`GET /conversation/messages` always carries `layout` (#1333 P4).** The "omit the key when the stored row has no
  `layout_meta_json`" fallback is gone: unpersisted sessions now serialize `"layout": null` instead of dropping the key.
  `Option`-typed clients see no difference; the OpenAPI schema still says optional/nullable, i.e. it is *looser*
  than the implementation (the key is now always emitted).
- **`crabmate doctor` reports conversation-layout coverage (#1333 P4).** A new read-only block prints the session-row
  count and how many rows lack `layout_meta_json` (NULL or blank) — i.e. how much traffic can only use the legacy read
  path. It feeds the §16.5 threshold check before that path is removed; the threshold itself is **not** hardcoded.
- **v1 turn projectors removed (#1333 P2).** `cm_turn_layout::project_turn` (golden-only) and `project_turn_web`
  (`crabmate sse-replay` + golden) are **deleted**; `sse-replay --format rows` now projects through
  `project_turn_web_v2`, so its row list no longer contains aggregated `assistant_batch_narration` entries
  (closed commentary becomes its own row, plus `assistant_timeline`). `fixtures/turn_project_golden.jsonl` and
  `fixtures/turn_project_web_golden.jsonl` are removed; Web's contract golden stays
  `turn_project_projection_golden.jsonl`. `batch_narration_text` / `batch_narration_row` remain public (the
  Client imports the former). **CLI-visible**: the `rows` output shape changes; no flag, wire protocol or config move.
- **`max_message_history` default raised from 256 to 1024 (#1339).** The message-count trim used to fire long before the
  token budget did (tool-heavy ReAct sessions average ~1,200–1,650 tokens/message, so 256 messages ≈ 300k–420k tokens,
  against `trigger_tokens` ≈ 834k at a 1M window) — which read as "context compaction at 30%". The count cap now sits
  above the token-trigger equivalent; see `docs/配置说明.md` §上下文窗口. Same config key, only the default changes.

### Removed

- **BREAKING: per-turn scored skill pre-injection and its `skills_top_k` key are gone (#1326).** Skill bodies now have
  exactly two sources: an explicit `/<skill-id>` forced injection and `skill_read` on demand. A leftover `skills_top_k`
  (or `CM_SKILLS_TOP_K`) in an existing config now **fails the config load** — delete that line. This also drops the old
  scoring path (path `+4` / name `+5` / body-head `+1`, falling back to the first N by path when nothing matched), which is
  why Chinese queries used to get the same alphabetically-first skills regardless of topic.

- **The `permission_confirm_tools` config key and `CM_PERMISSION_CONFIRM_TOOLS` are removed — the key never had a consumer.**
  It was parsed from TOML, merged from the environment variable, trimmed, and stored on `PermissionConfig`;
  nothing ever read it. The confirm gate that does exist is hard-coded inside the tools (`delete_files` / `delete_dir` require `confirm=true` in
  `cm_tools::tools::file::mutate`, regardless of permission level), so the key advertised a switch that did nothing:
  `docs/配置说明.md` and design §9 MB-4 told operators they could decide *which* tools must confirm by editing that list,
  an empty list looked like a way to switch the confirmation off entirely,
  and neither was true. Wiring the list up was considered and rejected deliberately — there is no generic confirm middleware,
  so honouring it would have turned a hard-coded safety default into a switch that `CM_PERMISSION_CONFIRM_TOOLS=[]` disables. **Removed**:
  the TOML key (`config/default_config.toml`), the env override, the `PermissionConfig` field,
  and its builder / merge plumbing. The permission docs now state plainly that the confirm requirement comes from each tool's own `confirm` argument
  and has no configuration switch. **Migration — breaking for existing configs**:
  delete the line from `[agent]` in your TOML. `AgentSection` is `deny_unknown_fields`,
  so a leftover `permission_confirm_tools` now **fails the config load** rather than being ignored;
  a leftover `CM_PERMISSION_CONFIRM_TOOLS` in the environment is simply no longer read (silently ignored,
  no startup failure). Behaviour is unchanged either way: `delete_files` / `delete_dir` still require `confirm=true` at every level,
  including `unrestricted`. The neighbouring gap — `run_command`'s dangerous-argv gate (`git reset --hard` / `git push --force`)
  being promised by the docs but never implemented — is a separate issue and stays tracked in `docs/待办清单.md`. Refs #1260.
- **BREAKING: `sse_capabilities.terminal_order` is gone (#1333 P3).** The first SSE frame no longer carries the soft
  field `terminal_order` (`saved_before_finished`), and `cm_sse_protocol::SSE_TERMINAL_ORDER_SAVED_BEFORE_FINISHED`
  is removed from the public API. The order it advertised is now the only one the server emits
  (`stream_draining` → persist → `conversation_saved` → `RUN_FINISHED`), so clients only had to ignore the field;
  `SSE_PROTOCOL_VERSION` stays **v2**. Integrations that branched on it should drop the branch.
  Note: this deliberately skips the "deprecate one release first" step written in #1333, to clear P3 in a single PR;
  restoring a compat window means re-adding one field plus one constant.

### Fixed

- **A skill whose frontmatter used a YAML block scalar advertised its indicator (`>-`) as the description**:
  skill frontmatter is read by a hand-rolled parser that took only the text after `description:` on the same line,
  so the overwhelmingly common shape — `description: >-` followed by indented lines,
  which is how every Cursor-style `SKILL.md` in the wild is written — parsed to the literal string `>-`. Nothing rescued it either:
  `skill_ui_description` substitutes the first body line only for a *missing or blank* description, and `>-` is neither, so `/skills list`,
  the Web `/` completion popup and `skill_manage`'s `list` all showed `— >-` for such skills (25 of 25 entries in one real user-layer catalog),
  while the model-facing skill index — which renders `name` only — looked perfectly healthy,
  which is why nobody noticed. The parser now understands block scalars: `>` folds its lines with single spaces (blank lines become paragraph breaks),
  `|` keeps newlines, both honour chomping/indent suffixes (`>-`, `|2+`),
  a blank `key:` followed by an indented block is read as a folded multi-line scalar, and the block's own lines are **skipped**,
  so an indented `name:` inside a description can no longer be mistaken for a second key. A closing `---` and top-level keys still terminate the block,
  so a block can never swallow the frontmatter boundary; flat single-line and quoted values keep their previous behaviour. Tests: folded `>-`,
  literal `|`, indented-plain multi-line, quoted single line, both block boundaries, an indented `name:` staying inside the description,
  an empty block falling back to the first body line, and one end-to-end `list_skills` scan of a `<id>/SKILL.md` file.
- **`run_command`: command substitution no longer breaks the generated `bash -c` script.**
  When `args` contained a backtick or `$(` alongside another expansion trigger (glob / `$VAR` / `~` / an operator token),
  the token was rewritten to `\$(`, which only literalises the `$` and leaves an unquoted `(` behind,
  so the whole line died with `bash: -c: line 1: syntax error near unexpected token '('`. Such tokens are now always double-quoted (inside double
  quotes `\$` is a literal `$` and `(` is ordinary),
  so they stay literal as `docs/工具说明.md` already promised. Command substitution is still not executed and still does not trigger wrapping on its
  own.
- **`run_command`: a glob inside an argument that also contains whitespace no longer fails silently.**
  `["src/*.rs count:", "wc"]` is quoted (it has whitespace),
  so the glob never expands — previously with no trace at all. When wrapping happens the decision is now recorded in the `rewrites` channel
  (`echo *.toml → bash -c 'echo *.toml'（shell 包装：glob）`),
  plus a dedicated note listing tokens whose glob was suppressed by quoting. `rewrites` stays opt-in via **`CM_RUN_COMMAND_ECHO_REWRITES`**,
  so default output is unchanged byte-for-byte.
- **`run_command`: a nested shell call is no longer double-wrapped, which used to blank out its variables.**
  `env FOO=inner bash -c "echo FOO=$FOO"` was treated as an ordinary argv needing expansion,
  so the outer wrapper expanded `$FOO` **before** the inner shell ever ran — the inner shell received `echo FOO=` and printed nothing,
  while `$(…)` in the same string was deferred to the inner shell,
  making one token carry two different expansion layers. The same fault silently corrupted file content:
  `env bash -c "cat > f <<'EOF' … $HOME … EOF"` wrote the **expanded** path instead of the literal `$HOME`,
  because the outer layer expanded it before the quoted heredoc could protect it. When argv already contains a nested shell invocation (`bash`/`sh`
  followed by `-c`, after any `NAME=VALUE` prefix) the outer wrap is now skipped and argv is handed over verbatim;
  the inner shell does all the expanding, as it would without the tool. `argv_needs_posix_shell_wrap` deliberately still reports `true` for these calls,
  so the `$VAR` check exemption and the approval `needs_shell` path are untouched — only the actual wrapping step is cut. The detection is
  intentionally coarse (it does not model wrapper programs, so `["echo","bash","-c"]` also counts),
  trading a rare missed expansion for the absence of silent wrong values.
- **`run_command`: `structured_payload.invocation` no longer truncates a multi-line invocation.**
  The payload is rebuilt by re-parsing the rendered text and took `.lines().next()`, so any invocation spanning lines — a heredoc script,
  a multi-line `git commit -m` — reached the client as its **first line only** (`printf '[%s]' "line1` for a two-line script);
  timeout and cancel responses, which prepend a notice line,
  lost the invocation entirely. The splitter now walks from `命令：` to the first terminator (`退出码：` / `标准输出：` / `标准错误：` / `(无输出)`)
  and keeps every line in between, and it no longer assumes `命令：` is on line 1. Residual ambiguity:
  an invocation containing its own line that starts with `退出码：` is still cut there.

- **`/chat/stream` no longer drops the terminal frames it just wrote when the job finished.** `run_stream_queued_job` ended with
  `drop(sse_tx)` immediately followed by `remove_job` (no `await` in between), and the SSE bridge published through a hub lookup, so every
  frame queued after the last real IO point — `conversation_saved`, the state snapshot, `RUN_FINISHED` — found the registration already gone and
  was silently discarded. That is why clients saw a permanently frozen `ctx` gauge: the only remaining source was the end-of-turn re-fetch.
  Delivery is now decoupled from discovery: the bridge holds a `StreamPublisher` captured at registration and publishing never consults the hub
  map, and the hub stores `Weak` entries so a registration lives exactly as long as the stream may still emit. The worker no longer touches the
  hub at all — the bridge task drops the registration when its channel closes, i.e. when no frame can follow — so "registered" means "may still
  emit" and therefore also "can still `stream_resume`", with no second state and no time window. A reconnect during the draining window now
  replays those terminal frames instead of answering 410. Refs #1316.
- **The `final_response` fallback stopped asking the SSE hub what it had already sent.** Deciding "did this turn emit a terminal timeline?" meant
  reading the hub ring buffer back and retrying up to 5×20ms — the worker interrogating the forwarding layer about its own output, and ~100ms of
  dead wait on every streamed turn. The fallback is the only producer of that frame, so the decision is local now: it claims
  `PerTurnFlight::final_response_emitted` with `swap(true)` before sending, which keeps it idempotent with no cross-layer read. Refs #1316.
- **Context compaction stopped short of the model window whenever the round had run an LLM summary,
  and a misconfigured `llm_context_tokens` then had no fallback at all.** Two silent gaps on one path. After a summary the view is
  `[system, summary, tail…]`, so the `min_tail_messages` guard held on every iteration: removal deleted zero groups,
  and an oversized retained tail went out over budget. Removal now runs in two stages — the soft target first, honouring the guard; then,
  only if the hard input limit would still be exceeded, the guard is released (the recent two groups always survive,
  and dropped groups stay archived through `removed_prefix`, so no history is lost). Separately,
  with `llm_context_tokens > 0` the char budget was switched off,
  so a value larger than the model's real window meant neither level ever triggered until the upstream returned a context-overflow error;
  compaction now logs a visible warning when the estimate still exceeds the input budget. No config key, wire protocol or SSE event change.
- **`docs/en/TOOLS.md` claimed a `run_command` dangerous-argv gate that never existed — the claim is withdrawn, not implemented.**
  The permission table's footnote told readers that `unrestricted` still gates dangerous argv (`git reset --hard`, `git push --force`),
  and the Chinese doc said the same as design intent. Neither was true: there is no such check in `src/`, and `git` is an ordinary allowlisted command,
  so those invocations were already silent at `workspace` level — the promise made the level look stricter than it is. The gate is now deliberately not
  implemented (#1259), because it could not be honest: `script`, `terminal_session` or `python_snippet_run` reach the same effect,
  and `unrestricted` has `approval = AuditOnly` with no dialog in which to ask a human,
  so hard-denying there would make L4 less capable than L3 while staying bypassable. Docs, design §9 MB-4 and the tracked TODO are updated;
  **behaviour is unchanged**. Refs #1259.
- **`man/crabmate.1` / `man/crabmatectl.1` were still stamped `0.8.0` while the package was `0.8.1-alpha.0`**,
  so a `.deb`/tarball install showed a man page whose `.TH` and VERSION section disagreed with `crabmate -V` — nothing caught it because man
  regeneration was manual and untested. Both pages are regenerated here, and the new version-sync guard keeps them in step from now on. Refs #1269.
- **Global `--llm-context-tokens` was silently overridden by user-data (#1340).** `load_cli_agent_config` applied the CLI
  override *before* `apply_user_data_llm_overrides`, so a `client_llm.llm_context_tokens` entry in
  `~/.local/share/crabmate/llm_overrides.json` always won and `serve --llm-context-tokens N` had no effect. The CLI
  override is now applied last (explicit CLI beats user-data); tool overrides are unchanged, because
  `apply_user_data_tool_overrides` only ever *adds* disables.


## [0.8.0] - 2026-11-01

**crates.io** release of the single crate **`crabmate`** (default feature **`server`**; Client pins **`protocol`**). Install:
  **`cargo install crabmate`**. Git tag **`v0.8.0`** matches this package. SSE wire protocol stays **v2**. Cut as a **minor** per
  [`docs/design/client_contract_versioning.md`](docs/design/client_contract_versioning.md) §2.2 (at **`0.y.z`** a minor may denote a breaking change):
  two themes dominate and one of them rewires the tool surface, so read the **BREAKING** entries and the **Removed** section before upgrading.

**`crabmatectl` — a local multi-instance manager, new in this release.** A second binary (Linux-only;
  other platforms are refused at the entry point as `platform_unsupported`) supervises several `serve` processes:
  `up` / `down` / `restart --grace` / `run` / `ls` / `status` / `logs` / `prune` / `gc` / `supervise`,
  plus `add` / `remove` / `disable` / `enable` so the declaration is editable from the shell again. Convergence is declarative (`instances.toml` +
  `supervise --from-config` / `--watch` / `--restart on-failure` / `--socket`),
  and `ls --json` / `status --json` / the on-disk record are pinned as contracts because `crabmate-client` reads them directly. Safety is deliberately
    asymmetric:
  `gc` never removes a directory whose record is already gone, `up` / `prune` refuse to touch a record whose process is still identity-verified,
  and nothing is deleted without `--yes`.

**The tool surface moved to typed runners and lost its fine-grained wrappers.** Nearly every built-in tool now parses arguments through a typed `Args` struct,
  which closes the "silent success" family where a malformed call used to return OK. In parallel,
  thin wrappers were merged into action-dispatch tools — **`code_nav`**, **`rust_analyzer`**, **`git`**, **`gh_pr`** / **`gh_run`**, **`background_job`**,
  **`structured`**, **`reminder`** / **`event`** — and a long tail was removed outright (`run_lints`, `hash_file`, `chmod_file`, `format_files`,
  `rust_compiler_json`, `get_current_time`, `calc`, `convert_units`, and three aggregate quality-check tools),
  reachable instead through generic **`run_command`** and the expanded default allowlist. Both merges are **BREAKING** for callers that named the old tools.

Also in this release:
  **workspace binding became one-way** — `POST /workspace` answers **409 `WORKSPACE_ALREADY_SET`** to a second *different* path (re-sending the same path stays
  an idempotent 200),
  a pending workspace now refuses `SyncDefault` tools with **`WORKSPACE_NOT_SET`** instead of silently falling back to the configured default directory,
  and **`serve --workspace-unset`** is the explicit way to start pending. **Permission levels** advanced through S5b/c/d: `POST /chat` accepts a session level,
  `GET /tools` reports `available_at_level` per tool, approval dialogs and timeline entries carry the level,
  and level decisions emit structured audit events. **Security**: `AGENTS.md` no longer follows a symlink that resolves outside the workspace,
  and three RustSec advisories were cleared (`rustls-webpki` / `webpki-roots` / `webpki-root-certs`).

### Added

- **`crabmatectl gc`: retiring a lane finally gives the disk back**:
  `prune` only ever deleted `<name>.json`, so the instance directory (`<name>/`: conversation store, uploads)
  and `<name>.log` stayed on disk **forever** — a few rounds of adding and retiring lanes left data nobody could attribute to anything,
  and nothing in the CLI could reclaim it. That gap was deliberate (deleting data is a class more dangerous than deleting a record),
  so the new subcommand keeps every conservative choice rather than trading them for convenience. Candidates are exactly the states `prune` already
  accepts (`stopped` / `failed` / `stale`); `ready` / `starting` / `held` are never candidates. There is **no `--force`**:
  a record whose process is still alive and identity-verified is skipped unconditionally,
  because deleting the record only costs that process its address while deleting the directory takes its **cwd**,
  conversation store and uploads with it — the escape hatch is `down` first, and that is a decision a human makes,
  not a flag. Measurement *and* deletion go through `symlink_metadata`,
  so a symlinked `instances/<name>` is unlinked and never traversed (`remove_dir_all` would happily empty the link target,
  which turns a typo in the state directory into someone's home directory). Nothing is removed without `--yes`:
  the default run prints the concrete paths with the reclaimable bytes, `--keep-data` keeps the directory and reclaims only logs,
  and `--older-than` (`30m` / `24h` / `7d`; the unit is **required** — `7` is a usage error rather than a guess between seven seconds and seven days)
  filters on the mtime of the record and the candidate paths so a lane stopped five minutes ago and still being debugged is not swept. Leftovers whose
  record was already pruned (an `instances/old-lane/` with no `old-lane.json`) are **reported, never deleted**:
  with no record there is no way to tell whether a serve is still running inside,
  so the tool names them and leaves the decision to the operator — which is also why the documented order is `gc` first,
  `prune` second. Deletion holds the state-directory lock so a concurrent `up` cannot spawn into a directory being removed,
  `paths::instance_home_checked` validates the name before any recursive delete (a hand-edited record must not be able to point it elsewhere),
  and the record itself is never touched — that stays `prune`'s job. Tests: dry-run measures without touching disk, apply keeps the record,
  `--keep-data`, `--older-than` refusing a freshly stopped lane, a live substituted process refused,
  a symlinked directory unlinked with its target intact, record-less leftovers reported but preserved,
  and a record not being mistaken for a leftover (the bug the first end-to-end run of the real binary exposed). Docs:
  `docs/命令行与路由.md` (关键语义 15), `docs/开发文档.md`, regenerated `man/crabmatectl.1`. Refs #1213.
- **`crabmatectl` gained `add` / `remove` / `disable` / `enable`: the declaration is editable from the shell again**:
  `instances.toml` could only be changed by hand or through the `supervise --socket` control plane,
  so a shell user had no way to add or retire a lane without an editor. The four subcommands reuse the socket's exact field surface (`name` /
  `workspace` / `profile` / `port` / `enabled`; `remove` / `disable` / `enable` take only `name`) and — deliberately — the same **verbs**, so the CLI,
  the socket `op` and the file keys stop being three vocabularies for one concept (the earlier candidate name `decl` was rejected for exactly that
  reason). They **write configuration only**: nothing starts or stops, `add` needs a later `up` or a converging `supervise`,
  `disable` waits for the resident `supervise --watch` to stop the process,
  and `down` remains the immediate killer. `enable` still clears the `desired_state = stopped` marker that `down` leaves behind:
  the socket's `enable` already did,
  so letting the CLI skip it would give one command two behaviours depending on the channel — and the lane would be skipped forever while the
  declaration said `enabled = true`. `env` and `config` are **not** accepted,
  for the same reasons the socket refuses them (`config` would re-open arbitrary config paths;
  `env` in an idempotent `add` only invites「为什么我给的变量没生效」); both stay hand-written,
  and `add` therefore also cannot create a `workspace`-less pending lane — that stays a file-only affordance,
  consistent with `crabmatectl up <name>` already rejecting a missing workspace. Implementation is one copy, not two:
  `control.rs`'s `add` / `remove` / `set_decl_enabled` were extracted into `src/cm_ctl/decl.rs` returning `Result<_, CtlError>`,
  with the socket adapting that into its existing JSON (`created` / `changed` / `cleared_down` / `note` / `warning` all unchanged,
  so the socket's own tests now guard the CLI path as well)
  and the CLI adapting it into human output via `render` — which also spells out that only the declaration changed and who acts on it. The socket
  `note` text loses a typo along the way（「再无 add」→「再 add」). Docs:
  `docs/命令行与路由.md` (a CLI / socket / hand-written split table plus the `up`-vs-`add` and `down`-vs-`disable` distinction), `docs/开发文档.md`,
  and a regenerated `man/crabmatectl.1` — this is the first **structural** subcommand addition,
  and unlike adding a flag it does change the man page. Tests: `decl` primitives (idempotent `add` that preserves a hand-written `env`,
  `bad_workspace` / `bad_name` rejection with no file written, idempotent `remove`, `disable` preserving `profile` + `env`,
  `enable` clearing the down marker, retry-safe `changed: false`) plus the CLI dispatch (`--enabled` defaults to true, `--instances-file` is honoured,
  `env` / `config` never written). Refs #1215.
- **New tool `background_job_wait`: wait for a background job instead of polling it across turns**:
  `run_command` / `cargo_test` / `pytest_run` could already hand a long job to the queue with `async: true`,
  but the only way to learn it had finished was for the model to call `background_job action=status` again and again — each round a full LLM round-trip,
  which the issue that requested this (#1194)
  measured as the dominant cost of using background jobs at all. The new tool blocks **inside one tool call** until a condition holds:
  `until=exit` (default) returns when the job reaches a terminal state, `until=output_matches` returns as soon as a **substring** (not a regex,
  ≤256 bytes) appears in the retained output window — the dev-server case,
  where `listening on` arrives minutes before the process exits. `timeout_secs` is clamped to 1–600 (default 60) and **never cancels the job**:
  a timeout only ends the wait, leaving the job `queued` / `running`, so the caller can wait again or fall back to `background_job action=output`;
  the response deliberately keeps「等待结果」and「任务状态」apart,
  because a job that ended in `timed_out` and a wait that timed out are different facts that used to collide in one word. Three decisions worth
  recording. (1) **It is a separate tool name, not a fourth `background_job` action**:
  blocking tens of seconds would break the identity the three existing actions rely on — they are in the parallel read-only batch and they are
  dedup-cacheable,
  and a cached second wait on the same id would return the first wait's answer forever. The new name is therefore added to
  `builtin_parallel_sync_denied_exact` (out of the parallel read batch) and `builtin_dedup_cache_exempt_tools` (out of the same-turn dedup cache)
  while staying **out of** `write_effect_tools`, since a timed-out wait changes nothing. The read-only TTL cache needed no change:
  `serial_try_ttl_run_command_cache_hit` only ever applies to `run_command`. (2) **Waiting is event driven, not polled**:
  the registry's lock is a plain `std::sync::Mutex` and tool bodies already run under `spawn_blocking`,
  so a `Condvar::wait_timeout` is the right primitive — the condition check and the wait happen under the same lock, so a wake cannot be lost,
  and `notify_all` fires on every output push (not only on terminal states, or `output_matches` would never wake), on `complete`,
  on both `cancel` branches, on `try_start`, and when `cleanup` removes an entry. Matching scans only the newly appended blocks,
  carrying a `len(pattern)-1` byte tail so a substring split across two pushes still matches — matching cost tracks new output, not buffer size. (3)
  **The inner wall clock reserves one second under `command_exec command_timeout_secs`**:
  `SyncDefault` tools are wrapped in an outer `tokio::time::timeout` carrying that same value,
  so without the reserve a 600 s wait would be cut by the outer timer and the model would receive the generic「工具执行超时」
  instead of the structured wait result. Docs: `docs/工具说明.md` / `docs/en/TOOLS.md` (new tool + `run_command` `async` note),
  `docs/配置说明.md` (no new config key, wall-clock reservation), and `docs/design/background_tool_jobs_contract.md` §10 (why a separate tool,
  the `Condvar` design, the reserve, the four `notify_all` points). Tests: `registry_wait_tests` (terminal returns immediately,
  `output_matches` wakes without waiting out the timeout, substring across two pushes, timeout leaves the job untouched,
  `queued`→`running`→terminal wake, cancel wake, two consecutive waits on the same id both observe new progress, `NotFound`/`Expired`,
  20× complete-vs-wait race), host-level wording, and tool-level clamping / `deny_unknown_fields` / no-host degradation.
- **`crabmatectl restart --grace <SECS>`: the "gentle remedy" is no longer forced into `SIGKILL`**:
  `restart` hard-coded the 10 s default grace while `serve` measures **~30 s** to exit after `SIGTERM`,
  so the exact command `docs/命令行与路由.md` prescribes for "profile changed, needs a restart"
  reliably ended in `SIGKILL` — killing an instance mid-shutdown precisely in the flow that is supposed to be the polite one,
  with no way to widen the window. The flag reuses the knob `down --timeout` and `supervise --grace` already expose (same meaning:
  grace before `SIGKILL`), so no new semantics were invented;
  the readiness wait stays on `--timeout`. `docs/命令行与路由.md` now names both widenings instead of only `down`'s.

### Fixed

- **`crabmatectl restart` no longer silently drops the declared `env` (and the docs no longer promise a `-e` flag that never existed)**:
  two defects in the same family as the earlier lost `--yes`. (1) `ops::restart` rebuilt the launch spec from `profiles.toml` alone,
  feeding `&BTreeMap::new()` as the *instance-level* env into `profiles::resolve`; with **no** profile the resolve result was `None`,
  whose `env` then fell back to `unwrap_or_default()`. Either way every `[instances.x.env]` entry vanished after a manual `crabmatectl restart x` with
  no signal at all — precisely in the flow `docs/命令行与路由.md` prescribes for「profile 改了要重启」, and unrecoverable,
  because the state record only keeps `env_keys` (names, never values). `restart` now reads the declaration first (`instances::load_optional`) and,
  when the instance is declared, rebuilds the spec from it through the very same `supervise::start_spec` the convergent path uses (no second copy),
  resolving the profile with `&decl.env`; the state record is the fallback for **undeclared** instances only,
  which is also where `--yes` and the `cli` / `supervise` owner still come from (a declaration cannot carry `--yes`). Three semantics are preserved on
  purpose: a declaration that omits `workspace` (pending) keeps the directory the client bound at runtime instead of reverting to pending;
  `serve_config` still falls back to `rec.config` when the declaration says nothing;
  and `restart` of an `enabled = false` lane is allowed but announces that the next convergence will stop it again. Everything the rebuild cannot
  reproduce is now reported instead of swallowed — the `rec.env_keys` entries that will no longer be injected are listed **by name** (the boundary
  itself is untouched: env values still never reach the record), a changed profile is named,
  and an unusable `instances.toml` (`instances_file_insecure` / `instances_file_invalid`)
  degrades to the record with a WARN rather than blocking the one command that can recover a broken lane. The spec is also computed **before** `down`,
  so a declaration that has since gained a sensitive key fails with `forbidden_env` while the instance is still running instead of after it was
  stopped. (2) The docs described「手工 `up -e FOO=bar` 给的环境变量」, but `UpCmd` has no `--env` and `run.rs` always passes `env: Default::default()`;
  that sentence now states the truth (env can only come from the declaration or a profile),
  and adding the flag stays a separate decision — every value supplied that way is exactly what a later `restart` could not restore. Tests in
  `cm_ctl::relaunch`: declared `env` surviving the rebuild, a resolved profile's merged env passed through unchanged,
  a pending declaration keeping the bound workspace, lost variables reported for both the undeclared and the declared-but-removed case,
  `enabled = false` / profile drift flagged, and a forbidden declared key rejected before any action. Docs:
  `docs/命令行与路由.md` (关键语义 12 corrected + new 14, `restart` example). Refs #1212.
- **`crabmatectl` no longer deletes or overwrites the record of a process that is still running**:
  `Observed::Stale` (`src/cm_ctl/probe.rs`) merges two opposite situations — a reused PID pointing at an unrelated process,
  and *our* serve still alive but not answering on its port — and both `prune` and `up` acted on that single verdict. `prune` therefore removed
  `<name>.json` while the process kept running,
  and `up` overwrote the record with the pid of a newly spawned process (which then failed on the instance directory's `.serve.lock`),
  leaving the original serve alive with nobody able to address it: `down` answered「实例不存在」, `ls` did not list it,
  `supervise` would not reclaim it. That is the orphan the macOS platform gate (`cm_ctl::PLATFORM_SUPPORTED`) exists to prevent,
  arriving through a different door. The predicate is now `pid_alive && identity.is_match()` (`Probe::process_is_live_and_ours`)
  — the same facts `down` already trusts — and it lives in a new `src/cm_ctl/guard.rs` shared by both call sites:
  `prune` skips such records by default and prints the reason per entry (`prune --force` still clears them,
  for the case where `down` cannot stop that process and the operator chooses to abandon it),
  while `up` / `restart` refuse with `instance_already_live` and point at the next step for the observed state (`starting` means a start is in flight —
  check `status`; anything else means `down`)
  instead of overwriting. That refusal shares **exit code 2** with `port_in_use` through a new `CtlError::conflict`,
  because for a caller both mean the same thing — *retrying right now is pointless* — and splitting them across 1 and 2 would force a script to test
  two codes to recognise it (`identity_mismatch` deliberately stays on `general`: the record is untrustworthy, not occupied,
  and the remedy is manual inspection). The check runs before port selection **and** again inside the state lock,
  because another ctl could start an instance in between. Records whose identity does *not* match stay prunable — clearing those is exactly what that
  branch is for — which is why `prune_still_removes_identity_mismatch` sits next to the two new cases. Tests drive a real substituted process
  (`sh -c 'sleep 30; :' serve`, whose cmdline carries the standalone `serve` token `identity::verify` looks for) and assert behaviour,
  not just the error code: the refused `prune` must leave the record in place, and the refused `up` must not rewrite it. Docs:
  `docs/命令行与路由.md` → 本地多实例（关键语义 + 已知限制）。Refs #1211.
- **`background_job_wait` review pass: no silently-wrong waits, no idling waiters**:
  four defects found by reviewing the new tool before merge. (1)
  **`output_matches` without `until` silently waited for exit.** The most natural call — “wait until the log says `listening on`”
  — sent only `output_matches`,
  and because `until` defaulted to `exit` the pattern was dropped and the call blocked on a process that (for a dev server) never exits,
  burning the full timeout and then reporting a timeout the caller never asked for. A non-empty `output_matches` now **infers** `until=output_matches`;
  a blank pattern still means `exit`. (2)
  **A cancelled job left the waiter idling.** `cancel` sets `cancel_requested` on a `running` job but leaves the record non-terminal (the worker lands
  the terminal state), and the wait condition only looked at terminal states — so a user turn stop (or `background_job_cancel`)
  released a waiter only when the worker unwound, or never before the deadline,
  holding a blocking thread for up to `timeout_secs`. The condition now includes the cancel flag and returns a distinct `CancelRequested` outcome,
  whose body says the wait ended early instead of pretending to be a timeout; the check order is terminal → match → cancel,
  so a substring already present in the log is still reported as a hit rather than as a cancellation. (3)
  **`WaitOutcome::TimedOut` renamed to `WaitOutcome::DeadlineReached`** — sharing the name of `JobStatus::TimedOut` reintroduced, inside the code,
  exactly the confusion the result body was written to avoid. (4)
  **One record snapshot instead of two.** The wait body used to render the head from the wait outcome and then re-read the record through `status`,
  so a record expiring between the two reads produced 「已到终态」 and 「已过保留时长」 in the same reply;
  both paths now share `render_job_record`. Alongside those,
  the seam scan no longer builds a block-sized temporary `String` while holding the registry lock (it searches the block in place and then only the
  `len-1` byte bridge, snapped to char boundaries),
  since the worker's `push_output` needs that same lock and a chunk can approach `output_buffer_bytes`. The tool is also added to
  `builtin_retry_denied`: a wait's duration *is* its budget,
  so transparent retries would double the wall clock and eat the one-second reserve that keeps the outer timer from firing first. Docs
  (`docs/design/background_tool_jobs_contract.md` §10.2–§10.4, `docs/工具说明.md`, `docs/en/TOOLS.md`) spell out the inference rule,
  the exit-condition order and the early cancel return. Tests added: `output_matches` inference and its blank-pattern counterpart,
  a multibyte pattern split across two pushes (the new bridge code must not panic on a non-char boundary), hit-wins-over-pending-cancel,
  `running`-cancel releasing the waiter immediately, and the host-level 「已请求取消」 wording.
- **`glob_files` and `search_in_files` were never treated as redundant read-only probes**:
  `READONLY_PROBE_TOOL_NAMES` listed `list_dir` / `glob` / `search` — three names that have never been real tools (cleaned up in #1155)
  — so the list read like six entries while only three were live (`read_file` / `read_dir` / `list_tree`). Neither real search tool had an entry of its
  own,
  so once the active goal already had completion evidence a `glob_files` / `search_in_files` call was *not* suppressed and the turn ran one more search
  instead of stopping, while the strictly weaker `list_tree` was. Both are now in the list (as `crate::cm_names::*`),
  pinned by a new `redundant_tools` golden row (`readonly_redundant_glob_probe` in `fixtures/turn_completion_golden.jsonl`)
  and by `completed_gate_marks_search_family_probe_tools_redundant`;
  dropping either constant makes the golden fail with `tools_not_redundant`. Refs #1204.

- **`crabmatectl` claimed macOS support while its process management silently misread every instance**:
  identity and liveness (`boot_id` / `pid_start_ticks` / `cmdline` / `pid_alive`) all read `procfs`,
  and `src/cm_ctl` had no platform gate — so on macOS `pid_alive` was permanently `false`. That value is not merely optimistic,
  it inverted the meaning of `down`: `down_record` filters on `identity::pid_alive`, so the process was never signalled,
  the record was rewritten as `stopped` with `pid` cleared, and the command reported「未在运行（无需停止）」
  while `serve` kept running as an orphan nobody could address afterwards. `ls` reported every lane as `stopped` and `--restart on-failure` treated
  that as a crash, starting one more `serve` per sweep. The root cause is conceptual: "no answer from procfs" was being expressed as "
  the process is dead". `cm_ctl::PLATFORM_SUPPORTED` (`cfg!(target_os = "linux")`) is now checked at the single entry point `cm_ctl::run`,
  rejecting everything else with `platform_unsupported` before any state file is read or written; the binary's `about`, module docs, `README.md`,
  `docs/命令行与路由.md`, `docs/开发文档.md`, `AGENTS.md` and the regenerated `man/crabmatectl.1` said "Unix" and now say "Linux"
  with the reason attached. A real macOS port (start time via `proc_pidinfo`, liveness via `kill(pid, 0)`)
  is deliberately **not** part of this entry — it needs a decision, not a side effect.

- **`crabmatectl restart` silently dropped `--yes`, turning「跳过白名单」into「白名单生效」**:
  `ops::restart` rebuilt its launch spec from the state record — which is the right source,
  since it is the only thing that survives a ctl restart — but the record had no `yes` field and the call site passed `yes: false` unconditionally. An
  instance started with `crabmatectl up --yes` therefore came back, after any `restart`, with the command allowlist enforced again:
  a permission **narrowing**, but also a different instance than the one the user asked to restart, announced by nothing except "
  the tools suddenly stopped working". `InstanceRecord` gained `yes` (`#[serde(default)]`,
  so existing records on disk read back as `false` — the pre-fix behaviour), `up` / `run` write it, `restart` restores it,
  `supervise` keeps passing `false` (its own comment already forbids `--yes` from the declaration side),
  and `status` prints it — as do `ls --json` / `status --json`,
  since a client that only sees the JSON would otherwise have to read the state file behind the public contract — so the answer does not require
  digging through shell history. `fixtures/ctl_contract.json` gained `yes` in `record_fields` **and** in `ls_row` / `status_row` — the deliberate
  review step that keeps `crabmate-client` from discovering the field by accident.

- **Resetting a bound workspace is no longer misread as "a different workspace"**:
  the one-workspace-per-instance gate compared `!raw.is_empty() && already == raw`,
  so the empty path counted as *different* — once an instance was bound to `/a`,
  `POST /workspace {"path":""}` answered `409 WORKSPACE_ALREADY_SET` instead of resetting. That closed the escape hatch
  `docs/design/ctl_workspace_unset.md` §3.1 spells out (`Some(x) --{path:""}--> Some("")`) and made "switch workspace" impossible in practice:
  the client TUI's `/workspace off` (which maps `off` / `default` to an empty path) failed first,
  so the second step could never run. The empty path is now outside the gate — an idempotent replay of the *same* path and the 409 for a *different*
  path are unchanged — and the 409 message names the next step (reset first,
  or start another instance). Pinned by `web::workspace::handlers_workspace_set_http_tests::workspace_set_is_one_bind_per_instance`;
  `docs/命令行与路由.md` now documents the three outcomes. Refs #1183.

- **`crabmatectl up --port` 撞上已被占用的端口时报「已就绪」，且 `base_url` 指向别人的进程**:
  `up b --port 8080` 在 8080 已被实例 `a` 监听时会「成功」，
  写出 `state: ready` 的记录并把 `base_url` 写成 `http://127.0.0.1:8080/` —— 和 `a` **一模一样**。根因在 `readiness::wait_tcp`：
  它把「我 spawn 的 pid 还活着」和「这个地址能连上」当作两件独立的事来检查，端口被别人占着时 `connect` 连到的是**别人**，于是判定自己的实例就绪。
  后果不是显示错误而是数据串台：客户端连 `b` 全落到 `a` 上，两个 lane 共用一份会话库，正是 `crabmatectl` 每实例独立 cwd / 会话库的初衷被绕过；
  同时 `b` 的 serve 还活着但没监听，被记成健康后连 `supervise --restart on-failure` 也不会去救。
  现在显式 `--port` 在 spawn 之前先检查 `127.0.0.1:PORT` 是否已被监听，占用则报 `port_in_use`（退出码 2）并指出端口号，不进 readiness 等待。
  auto 分配不受影响（端口池本就跳过占用，其 TOCTOU 窗口仍由 `port_race` 顺延兜住）。新增单测与真进程集成测试各一条，后者钉的是**行为**而不只是错误码：
  失败的 `up` 不得留下任何记录。已把修复临时短路复验过——测试会如期报「端口被占用时 up 应失败」。见 `docs/命令行与路由.md` → 关键语义第 9 条。

- **A `crabmatectl up` whose readiness wait times out no longer parks the instance in `starting`**:
  on timeout `up` used to leave the child alive and keep `state: starting`, writing only a `last_error`. That combination is a dead end,
  and the reason is structural rather than cosmetic: `probe::observe` maps "`starting` + process alive + port closed" to `Observed::Starting`,
  while `restart::is_failure` only accepts `stopped` / `failed` / `stale` — so `supervise --restart on-failure` skipped the instance on **every** sweep,
  and it was neither retried nor reclaimed (exactly the "`starting` never self-heals"
  gap recorded in #1177 / #1180). Clients saw an ambiguous `starting` plus a non-empty `last_error` and could not tell "still booting" from "
  gave up". `#1163`'s own semantics table already said the opposite of the code ("timeout → `failed` + `last_error`, reclaim the process just started"),
  so the code moved: the timeout path now terminates the child's **process group** (`signal::terminate`, `SIGTERM` → grace → `SIGKILL`),
  clears `pid` / `pgid` / `base_url`, and writes `state: failed` with a readable `last_error` (pid and log path,
  plus a note when `SIGKILL` was needed or reclamation itself failed). A slow `serve` therefore either becomes `ready` or becomes an explicit `failed`
  that the backoff sweep can pick up, instead of lingering in a state nothing acts on. See `docs/命令行与路由.md` → 关键语义第 10 条.

- **`enable` on an instance whose declaration was already `enabled = true` answered `ok` and converged nothing**:
  the socket response's second value — "re-converge now" — was `changed` from `instances::set_enabled`,
  which only tracks the `enabled` field. `enable` *also* clears the `desired_state = stopped` marker a `down` leaves behind (without it `supervise`
  skips the instance forever), and that is a separate write, so the two disagreed:
  a client retrying `enable` — the obvious way to bring back a lane someone stopped with `crabmatectl down` — got
  `ok / changed:false / cleared_down:true` while no convergence ran at all. With the default `--restart never` and `--watch` following only the
  declaration fingerprint (a `desired_state` change is not part of it),
  the instance then stayed down indefinitely while the client showed it as running. The convergence flag is now `changed || cleared_down`,
  pinned by `enable_on_already_enabled_but_downed_instance_reconverges` — the earlier test could not reach this case because it went through a real
  `disable` first,
  so `changed` was always true there. Three doc comments and the `--socket` `--help` text also still listed `add` / `remove` / `list` only;
  they now name `disable` / `enable`.

### Changed

- **A workflow's `tool_name` is validated when the file loads, not when its turn comes**:
  a node's tool is a bare string,
  and nothing on the load path asked whether it exists — not the author-layer schema (which only requires `tool` to be *a string*),
  not `validate_dag` (deps and cycles), not `workflow_validate_only_finish` (a thin wrapper around those two). A typo (`cargo_tst`)
  or a name left behind by a removed tool therefore passed `workflow_validate` and surfaced only as `unknown_tool` once the DAG *reached* that node —
  by which point an earlier node may already have written files, so the turn ended half-applied with the verification node never run,
  and the one error class a user-written workflow file cannot catch at compile time was left to the worst possible moment. The check now runs at load
  time and is shared by all four entry points: `workflow_execute`'s `validate_only`, the real execution path,
  the ops CLI **`crabmate workflow validate`** — which until now did not even call `validate_dag`,
  so unknown dependencies went unnoticed there too — and the workspace workflow-file check inside **`crabmate doctor`**,
  which for the same reason only ran `topo_layers` (cycles yes,
  unknown deps no). The predicate is the executor's own (`cm_tools::tools::is_registered_tool_name`, a thin wrapper over `find_spec`), so "loadable"
  and "executable" cannot drift apart the next time a tool is renamed; `for_each`'s tool is checked as well (`spec.for_each_pending`),
  because it does not enter `spec.nodes` until expansion and validating only `nodes` would have left that door open. Two consequences are worth stating
  rather than discovering: **exemption is not executability** — workflow nodes still dispatch through the built-in registry,
  so a `mcp__*` / `dyn__*` node is exempted from the load-time check yet still receives `unknown_tool` at run time (connecting workflow nodes to the
  MCP proxy host is a separate change); and the built-in name set follows Cargo features,
  so `archive_pack` / `archive_unpack` (gated behind `archive-tools`)
  are rejected on a default build exactly as they fail at run time. `tests/workflow_fail_fast_dag.rs` had been manufacturing its first-node failure
  with `calc`, a name that has not been a tool for some time; it now fails through invalid arguments on a registered tool,
  with a comment saying why. Tests:
  `tests/workflow_load_validation.rs` pins the two real entry points — both must answer `*_error` rather than `*_result`, leave the workspace untouched,
  and never enter the DAG (no `trace`) — plus the `mcp__*` exemption;
  `cm_workflow::tool_name_check` and `cm_workflow::run` cover the predicate and the error-JSON shape. The integration test was confirmed to have teeth
  by disabling the call site: it then fails with exactly the pre-fix behaviour (`workflow_execute_result` carrying an `unknown_tool` node). Docs:
  `docs/工具说明.md` (the 「静态校验」 bullet now states load-time, `for_each`, the four entry points, exemptions and the feature caveat),
  `docs/工作流Markdown作者层设计.md` §11. Refs #1202.

- **`crabmatectl` instance logs rotate before every start, and `logs` reads only the tail**:
  `<name>.log` was opened with create+append and never checked for size,
  so a long-lived lane grew its log without bound and the only way to reclaim it was to delete the file by hand — a management tool whose own
  bookkeeping silently fills the host disk. Before spawning, the log is now renamed to `<name>.log.1` once it passes **32 MiB**,
  keeping exactly one previous copy: what debugging needs is "the run before and the run after a restart",
  and an archive/compression policy is a different feature. Rotation happens **before** `spawn` rather than on a timer,
  deliberately — a short-lived CLI should not carry a resident consumer just to watch one file. `crabmatectl logs` no longer calls `read_to_string` on
  the whole file (the first command anyone runs when something is wrong was the one that could pull a gigabyte into memory):
  the tail is read backwards in 8 KiB chunks,
  stopping once it has `n + 1` newlines — the extra newline is what discards the half line a chunk boundary may have landed in,
  so the output is byte-identical to "read it all,
  then take the last n". Only a file with fewer than `n` lines is read from the head. Because exactly one old copy is kept,
  a freshly rotated log would otherwise make `logs --tail 200` return two lines; the current file is topped up from `.log.1` (old first),
  and an unreadable old copy degrades to the current log instead of failing a command that had already produced output. `logs -f` keeps re-opening by
  path and replays from the head when the file gets shorter,
  which is the same behaviour `tail -f` users expect across a rotation. `ops::ready_json_from_log` (the `up --web-ready-json` finish)
  was switched to the same tailed read — it was the second `read_to_string` on that path, just nobody had noticed. Tests:
  last-n semantics without a trailing newline, fewer lines than requested, empty file, missing file,
  a multi-chunk file (pinning the backwards concatenation order),
  a multibyte character split on a chunk boundary (no replacement character may leak into the output), rotation keeping exactly one copy,
  rotation of a missing log as a no-op, `.log.1` topping the window up, and `open_log` rotating an oversized log before appending (sparse file,
  so the test does not write 32 MiB). Docs: `docs/命令行与路由.md` (关键语义 16), `docs/开发文档.md`. Refs #1213.
- **`search_replace` no longer replaces every occurrence by default — an ambiguous `search` is now refused instead of silently rewriting the file**
  (*breaking for callers that relied on "omit `max_replacements` → replace all"*): the old code read `max_replacements.unwrap_or(0)`, collapsing **"
  not stated"** and **"unlimited"** into the same value, so a one-line intent like "change `let x = 1;`"
  quietly rewrote every occurrence — and the success body only said「已替换 N 处匹配」, which the caller (usually the model)
  read as confirmation that the *one* edit landed. The tool description made it worse by mentioning `max_replacements` only as「可限制最大替换次数」,
  an optional optimization rather than a warning,
  and `dry_run`'s `true` default was no defence because callers pass `dry_run=false` in the same call and never see the preview. The default is now
  inverted: **omitting both `max_replacements` and `replace_all` means the anchor must match exactly once**;
  multiple hits are rejected with `invalid_args` (nothing written)
  and the body lists each hit's line number and trimmed text plus two concrete ways forward (tighten the anchor,
  or declare the scope). Explicit forms are unchanged and now named: `max_replacements=N` means "first N",
  while `max_replacements=0` — kept as the historical escape hatch — and the new **`replace_all: true`** both mean "every match";
  supplying a non-zero `max_replacements` together with `replace_all=true` is a hard error rather than a silent precedence rule. Three further defects
  in the same code path were fixed while it was open, all found while writing the tests: (1) **`max_replacements > 0` re-scanned the mutated string**,
  so the loop's next `find` could hit text the previous iteration had just inserted (`"aXa"` with `a → aa` yielded `"aaaXa"`,
  leaving the second original `a` untouched) and each iteration rebuilt the whole string with `format!` (quadratic);
  replacement now walks the **original** text via `str::replacen` / `Regex::replacen`,
  which also keeps the regex crate's `$1` / `${name}` expansion intact (a hand-rolled splice would have broken capture references). (2)
  **The dry-run preview compared lines by index** (`zip`),
  so any replacement that changed the line count made every following line look changed and burned the 20-line cap — it now returns the same unified
  diff the write path renders. (3) **The write was non-atomic and had no CAS**: `write_bytes_under_root` is `open` + `write_all` (truncating),
  so a crash mid-write left a truncated file,
  and unlike `modify_file` / `apply_patch` there was no revision ticket. It now commits through `file::write_bytes_with_revision_guard` (tmp → inherit
  metadata → `fsync` → revision check → `rename`)
  and accepts an optional **`base_revision`**. The turn's `read_file` binding is honoured when it exists,
  but **is deliberately not required** — text anchoring does not depend on a line-number snapshot,
  and this tool is exactly what `modify_file`'s `missing_revision_baseline` message recommends as the way out,
  so requiring a baseline here would contradict its own advice. Multi-site writes now lead with `⚠ 多处替换` plus the hit line numbers,
  and `search` validation uses `is_empty()` rather than `trim().is_empty()` so whitespace-only anchors (`"\n\n"` to collapse blank lines,
  an indentation run) stay usable. **Migration**: add `"replace_all":true` (or `"max_replacements":0`) to any call that genuinely wants every match;
  otherwise the anchor now has to be unique. Pinned by nine new tests in `file::mutate` (ambiguous rejection with line numbers, both "all" forms,
  first-N not re-hitting inserted text, regex `$1` under a limit, scope conflict, whitespace-only anchor, unified-diff preview, stale `base_revision`)
  plus `search_replace_ambiguous_match_is_invalid_input_and_does_not_write` in `tests_typed_write_ops.rs`. See `docs/工具说明.md` / `docs/en/TOOLS.md`.

- **`POST /workspace` refuses to replace a workspace the instance is already bound to**
  (409 `WORKSPACE_ALREADY_SET`): the endpoint used to overwrite `workspace_override` on every call,
  so one `serve` process could serve two projects over its lifetime — and the second client inherited a running agent whose tools were pointed at a
  directory it never chose. `#1183` settles the model as **one workspace per instance**:
  a second *different* path is a 409 that names the current binding and says to start another instance,
  while re-sending the *same* path is an idempotent `200` (no runtime re-sync). The nuance that keeps this from being a breaking change for existing
  deployments: `Some("")` — "no `--workspace` given, use the configured default directory" — is **not** treated as bound,
  so the Web UI's first directory pick still works as before. Switching workspaces still has an explicit escape hatch (`POST /workspace` with an empty
  path resets), but it is no longer reachable by accident. Implemented in `set_workspace_from_raw_path`;
  `apply_workspace_override` (the internal path used by config reload and startup) is deliberately left unfiltered — it must be able to (re)
  establish the initial value. The `WORKSPACE_NOT_SET` gate on tool calls landed in a separate slice — see the `Added` entry below,
  which closes the gap this paragraph originally recorded.

### Added

- **A pending workspace now refuses tools instead of silently using the configured default directory**
  (`WORKSPACE_NOT_SET`, closing the gate #1183 describes): `serve --workspace-unset` starts an instance with `workspace_override: None`,
  but the tool boundary used to fall back to `command_exec.run_command_working_dir` anyway — so an instance whose client had not picked a directory ran
  commands and edited files in a directory the user never chose. Every `SyncDefault` tool now answers `WORKSPACE_NOT_SET` with an actionable hint (set
  the workspace in the panel, or `POST /workspace`); the same gate covers `run_command`, `terminal_session`, dynamic tools,
  the workflow node executor and `@` / `file://` references inside a chat message. Three boundaries are deliberate. **Only `SyncDefault` tools are
  gated**: egress tools (`http_fetch` / `web_search`) stay usable while pending,
  because they never touch the local tree and refusing them would shrink the capability surface with no safety gain (`execute_dispatch_body.inc.rs`).
  **`Some("")` is not pending**: an explicit "use the configured default" — a plain `serve` with no `--workspace` — keeps working,
  which is the control case that stops a CLI-only install from breaking. **The gate reads `workspace_is_set`, not the directory string**,
  so an empty path can never be confused with "unset". Pinned by `tool_registry::tests::pending_workspace_blocks_sync_default_tool` (pending ⇒ refused,
  no payload, hint present) plus `explicit_default_workspace_does_not_block_sync_default_tool` (bound ⇒ the tool really runs);
  the pair is exactly what a gate written as "refuse when the working dir is empty"
  would fail. `docs/design/ctl_workspace_unset.md` is now marked implemented and its three former open questions are closed (the long-term-memory store
  path is not tool scope; socket `add` keeps `workspace` required; the code is `WORKSPACE_NOT_SET`).

- **`crabmatectl`'s socket gained `disable` / `enable`, so a client can drop a lane without losing its `env` / `config`**:
  `enabled = false` was already the documented meaning of "keep this entry in the declaration, do not run it"
  — `supervise` stops it if alive and skips it otherwise — but no `op` could write that field. A client wanting to drop a lane therefore had only
  `remove`, which deletes the declaration entry; recreating it later with `add` writes `env: BTreeMap::new()` and `config: None`,
  so whatever a human had written into `instances.toml` by hand was lost for good. `add` could not cover the gap either:
  it is idempotent by design (an existing declaration is returned untouched, precisely so a UI cannot clobber a hand-written `env`),
  and `AddRequest.enabled` only applies to a *new* entry — so "flip an existing entry off"
  had no path except the one that loses fields. `{"op":"disable","name":"x"}` / `{"op":"enable","name":"x"}` now flip that single field in place:
  `instances::set_enabled` uses `get_mut`, so `env` / `config` / `profile` / `port` / `workspace` survive,
  which is the entire point. Three semantics line up with `remove` so a client can retry blindly:
  **idempotent** (`changed: false` when the value already matches, and it does *not* re-converge — no wasted probe round),
  **a missing target is a success** (no `list`-then-write dance), and both ops accept **only `name`** (they are not `update`;
  changing `workspace` / `profile` / `port` still means an explicit `remove` + `add`,
  and `config` stays unreachable from the socket). Two failure modes that would have made `enable` useless or `disable` destructive are closed.
  **`enable` clears a `down` marker**: `ops::down` writes `desired_state = stopped`,
  and `supervise` treats that as user intent that outranks `enabled = true`,
  so a naive disable→enable pair left the instance permanently skipped while the declaration said it should run — the same trap `restart::book`
  documents at length; `ops::mark_wanted_running` restores it before convergence runs,
  and the response reports `cleared_down` so the client can explain itself. **`disable` no longer stops a `cli`-origin instance**:
  the `!enabled` branch of `step_for_decl` used to `Stop` anything with a live pid, ignoring `Origin`, contradicting the module's own "
  only reclaim what we started" rule — reachable before only by hand-editing the file,
  but a one-click `disable` would have turned it into a way to kill the `crabmatectl up` instance a user is actively working in. That branch now
  requires `Origin::Supervise` and otherwise reports a skip reason naming the origin. `docs/命令行与路由.md` states `enabled = false` as the formal "
  client soft-delete" wording,
  since clients previously had to infer it from comments. Pinned by seven unit tests — `env` / `config` surviving a `disable`,
  a second `disable` returning `changed: false` without re-converging, a missing name still succeeding, `enable` restoring `running`,
  the extra-field rejection on the hand-written whitelist, and both `Origin` branches of the disabled plan. Closes #1187.

- **`serve --workspace-unset`: an instance can start without a workspace and let the client bind it**
  (with `crabmatectl` no longer requiring `workspace` in `instances.toml`):
  every `serve` process used to need a workspace at startup — either `--workspace` or the configured default directory — so "start the lane first,
  point it at a directory later" was impossible; a declaration had to name the path,
  and changing your mind meant editing the file and restarting. `--workspace-unset` sets the initial `workspace_override` to `None` (pending)
  instead of `Some("")`,
  and `crabmatectl` emits it whenever a declaration omits `workspace`. Three details are load-bearing. **The default had to change with it**:
  `initial_workspace` was `Some(workspace_cli.unwrap_or_default())` in effect already, so a plain `serve` (no flag)
  now explicitly records `Some("")` — otherwise removing the chat fallback would have made CLI-started servers unusable,
  which `#1183` explicitly excludes. **`--workspace` and `--workspace-unset` are mutually exclusive**,
  and clap's `conflicts_with` does **not** enforce it across a global option and a subcommand option (measured: both values were accepted and recorded),
  so `parse` gained a `validate_parsed` check instead. **Omitting the key and writing `workspace = ""` are different** — the former means pending,
  the latter is a typo rejected as `bad_instances_entry`. Deliberate asymmetries kept on purpose:
  an interactive `crabmatectl up` still requires `--workspace` (a human who forgets it should get an error, not a quietly pending instance),
  socket `add` still requires it,
  and `restart` of a pending instance stays pending rather than inventing a path. `crabmatectl ls` / `--dry-run` show `（待绑定：等 client 设置）`
  instead of pretending the default directory is the instance's. See `docs/design/ctl_workspace_unset.md` and `docs/命令行与路由.md`.

- **`crabmatectl`'s socket `list` reports the derived observation state and can include instances it does not manage**:
  `list` returned only the on-disk `state` (four values), while `stale` — "the record says it is running,
  but the port is closed or the process identity does not match" — is deliberately never written to disk (it is a read-time fact,
  see `probe`). So `crabmatectl ls` could report `stale` while socket `list` still answered `ready` together with the old `base_url`;
  a client using `list` as its connection source would then dial a dead port — the very "fake ready" that #1180 fixed inside ctl,
  resurfacing at the client boundary. Every item now carries an additional `observed` field (`ready` / `starting` / `stale` / `stopped` / `failed` /
  `held`) next to an unchanged `state`,
  which keeps its meaning per #1163 (additive only). `list` also accepts `{"op":"list","include_unmanaged":true}` to merge in instances that have a
  state record but no declaration (started by a command-line `up`), each item carrying `declared` (bool) and `managed_by` (`cli` / `supervise`);
  the default stays "only what the declaration contains", byte-for-byte as before. Both are pinned by unit tests:
  a `ready` record whose port is closed must report `observed: stale` while `state` stays `ready`,
  and an unmanaged instance must appear only when explicitly requested. See `docs/命令行与路由.md` → 本地多实例（`crabmatectl`）.
 `list` returned only the on-disk `state` (four values), while `stale` — "the record says it is running,
   but the port is closed or the process identity does not match" — is deliberately never written to disk (it is a read-time fact,
   see `probe`). So `crabmatectl ls` could report `stale` while socket `list` still answered `ready` together with the old `base_url`;
   a client using `list` as its connection source would then dial a dead port — the very "fake ready" that #1180 fixed inside ctl,
   resurfacing at the client boundary. Every item now carries an additional `observed` field (`ready` / `starting` / `stale` / `stopped` / `failed` / `held`)
   next to an unchanged `state`,
   which keeps its meaning per #1163 (additive only). `list` also accepts `{"op":"list","include_unmanaged":true}` to merge in instances that have a state
     record
   but no declaration (started by a command-line `up`), each item carrying `declared` (bool) and `managed_by` (`cli` / `supervise`); the default stays "
   only what the declaration contains", byte-for-byte as before. Both are pinned by unit tests:
   a `ready` record whose port is closed must report `observed: stale` while `state` stays `ready`,
   and an unmanaged instance must appear only when explicitly requested. See `docs/命令行与路由.md` → 本地多实例（`crabmatectl`）.

- **`crabmatectl`'s JSON output and state file are now pinned as contracts**:
  `#1163` requires the state file to be a stable contract because `crabmate-client` reads it directly,
  but the only assertion in the suite was `serde_json::from_slice(...).expect("ls --json 输出应是合法 JSON")` — a shape check with no field-name check.
  Renaming `state` to `status`, or `env_keys` to `env`,
  would have gone green everywhere while the client silently read `null` and its lane list showed every instance as "unknown";
  adding an internal field to the row would likewise have turned private structure into a contract that can no longer be removed. Neither direction has
  a compile-time or runtime signal, which is the same reason the SSE protocol has a golden. Three surfaces are covered — `ls --json` (18 keys,
  `render::row_json`), `status --json` (21 keys, the same row plus `identity` / `pid_alive` / `tcp_ok`), and the on-disk record (24 fields,
  `record::InstanceRecord`) — against a single `fixtures/ctl_contract.json`,
  with tests that fail in **both** directions so a new field forces a deliberate golden edit (the review point)
  rather than drifting in. `status --json` used to build its object inline inside the `println!` branch, where no test could reach it;
  it is now `render::status_json` and `status()` calls it. The unit tests pin the structures and `tests/ctl_process.rs` additionally pins the **real**
  `ls --json` output,
  so swapping `ls` onto a second serialization path cannot slip past. Verified by deliberately renaming `state` → `status` in the golden and watching
  the assertion name both sides, then restoring it. Fields that are explicitly *not* promises (`uptime_secs` moves with the clock,
  `ctl_version` is diagnostic only) are documented rather than silently included. See `docs/命令行契约.md` → `crabmatectl` 输出与状态文件.

- **`crabmatectl supervise <name>`: guard one declared instance instead of the whole file**:
  `#1163`'s command set listed `supervise <name> [--restart on-failure]`,
  but `supervise` only ever did `--from-config` full convergence — starting what is missing, stopping what `enabled = false`,
  stopping what was deleted. That made two things awkward: wanting crash-restart for *one* lane meant every lane in the file got swept,
  and watching a single instance during debugging also reclaimed the others. `supervise <name> --from-config` scopes the same plan to one name. Three
  boundaries are load-bearing. **The plan is filtered, not re-derived**: it still comes from `supervise::plan`, so "what needs starting"
  keeps exactly one definition (declaration parsing, profile fingerprints, port pool, workspace preflight). **Other instances' steps are dropped,
  including their `Stop` and orphan reclamation** — "guard this one" must not become "also stop things nobody asked me to stop",
  the same boundary `up --all` drew. **The target's own steps stay**,
  including a `Stop` the declaration assigns it (`enabled = false` is still a fact). Under `--watch` / `--socket` / `--restart on-failure` the scope
  rides along on `Opts` and is applied by `scoped_plan`, which is now the **only** entry point for turning a declaration into steps;
  that is not tidiness — the first implementation filtered inside `apply()` (the `--watch`/`--socket` path)
  and let the one-shot path call `plan` directly,
  so `supervise alpha --dry-run` still listed `beta`. The fix was to delete the second call site rather than patch it,
  and a test now pins the real plan (`scoped_plan_on_real_plan_excludes_other_instances`)
  precisely because a pure-function test could not have caught it. Scope is restricted to **declared** instances:
  a name missing from `instances.toml` is `not_declared` (exit 2) rather than an empty plan. The reason is concrete,
  not conservative — the state record stores `env_keys` but **not env values**,
  so rebuilding a start spec from it would silently drop `up -e FOO=bar` on the next restart,
  and a daemon whose configuration quietly changed is worse than no daemon. A record-driven guard is therefore a non-goal;
  write the instance into the declaration instead. See `docs/命令行与路由.md` → 本地多实例（`crabmatectl`）.

- **`crabmatectl up --all`: start what the declaration asks for, and reclaim nothing**:
  `#1163` promised `up --all  # 按实例配置批量起`, but `up` only ever took a single name, so "start them all"
  meant going through `supervise --from-config` — which also *reclaims*:
  it stops instances that are `enabled = false` or vanished from the file. Those are two different intents. "Bring up everything declared" and "
  the declaration is the only truth" both deserve to exist,
  and conflating them meant an operator who just wanted their lanes running would also lose the ones they had started by hand. `up --all` is therefore
  a **replay of the `supervise` plan filtered to `Start` steps**, not a second batch path:
  `Running` never enters the execution set (so repeat runs are idempotent),
  and `Stop` / `Skipped` are never executed — reclamation stays owned by `supervise`,
  the same boundary the crash-restart sweep already established. The alternative was worse than it looks: a second implementation of "
  what needs starting" would re-derive declaration parsing, profile fingerprints, the port pool and the workspace preflight,
  and the two definitions would drift the first time either side changed. `--dry-run` comes along for free (prints the plan, touches nothing),
  `--instances-file` names the declaration, and the single-instance flags (`--serve-config` / `--port` / `--yes`)
  are **rejected** under `--all` with `conflicting_flags` instead of being silently ignored — they live in the declaration or its profile,
  so accepting them would only *look* like it worked. Giving both a name and `--all` is also `conflicting_flags`;
  giving neither stays `missing_name`. A partial failure returns `up_all_partial_failure` with exit code 1,
  matching `supervise_partial_failure`. One message was corrected rather than duplicated: `instances_file_missing` used to say the file is needed "
  `supervise --from-config` 需要它",
  which is misleading now that `up --all` reads the same declaration. Pinned by five `cm_ctl::run` tests (missing name, name + `--all`,
  single-instance flags, `starts_only` dropping `Running` / `Stop` / `Skipped`,
  and a real `plan` over a declaration whose `enabled = false` instance must not reach the start set) plus an end-to-end `--dry-run` comparison:
  `up --all` lists only the start while `supervise` also lists the skip. See `docs/命令行与路由.md` → 本地多实例（`crabmatectl`）.

- **`crabmatectl` gains a man page and a user-level systemd unit,
  so handing ctl to a user without root no longer means reading the flags to re-derive the setup**:
  `crabmatectl` has shipped in both the tarball and the .deb since it was added,
  yet `man crabmatectl` answered `No manual entry` — `man/crabmate.1` comes from `root_clap_command_for_man_page()` and naturally only covers `crabmate`,
  and the generator **structurally could not** reach the second binary either: `CtlCli` lived inside `src/bin/crabmatectl.rs`,
  which another bin crate root cannot see. The type moved into `cm_config::cli::ctl` beside `ctl_clap_command_for_man_page()`,
  so the CLI and its manual page are two renderings of **one** definition instead of two copies waiting to drift;
  `crabmate-gen-man` now writes both pages, rewriting subcommand cross-references to bold names in both (a single page is installed,
  so a `crabmatectl\-up(1)` link would only dangle). The failure mode "new subcommand, forgot the man page"
  has no compile-time signal — it just leaves a dangling reference nobody reads — so `SUBCOMMAND_NAMES` is pinned against the clap definition by
  `subcommand_names_match_cli`. Distribution: `man/crabmatectl.1` joins the deb assets,
  and `scripts/package-release.sh` copies `man/*.1` instead of naming one file. The **user** unit example deliberately lives in `packaging/systemd-user/`,
  not `packaging/systemd/`: the latter is globbed by `systemd-units` into **system** units,
  so a user unit placed there would be installed to `/etc/systemd/system/`,
  where its `%h` and `default.target` semantics are simply wrong. It runs `supervise --from-config --watch --restart on-failure` and its header spells
  out the two things that otherwise cost an hour: `instances.toml` (and any referenced `profiles.toml`)
  must be `0600` — ctl refuses wide permissions by design — and `ExecStart` needs an absolute path. `man/crabmate.1` is **byte-identical** after the
  generator refactor, verified by regenerating and diffing. No CLI, flag,
  exit-code or state-file change. See `docs/命令行与路由.md` → 本地多实例（`crabmatectl`）.

- **`crabmatectl supervise --restart on-failure`: crashed instances come back, on a written-down backoff**:
  `--watch` only converged on **declaration change**, so a lane that died on its own stayed dead until someone edited the file,
  sent a socket request or restarted ctl — "what happens when a lane crashes" had the answer "nothing". The switch is **opt-in**:
  `never` is the default and behaves byte-for-byte like before,
  because a supervisor that silently resurrects processes is a capability with a real cost and has to be asked for,
  exactly like `--yes`. Four boundaries are load-bearing. **The trigger set is explicit** (`stopped` / `failed` / `stale`)
  and `starting` is deliberately excluded — that is the intermediate state of a boot, `up`'s own readiness wait is its judge,
  and sweeping it would turn "slow start" into "crash". **The judgement is reused, not re-written**:
  a sweep runs the read-only `plan` and executes only its `Start` steps (`Running` clears the backoff, `Stop` / `Skipped` are never executed),
  so reclamation stays owned by declaration changes instead of quietly becoming "kill something every 30 s", and the second definition of "unhealthy"
  cannot drift from the first. **The backoff is persisted, not in memory** (`restart_attempts` / `next_restart_at`, additive record fields):
  a ctl restart must not hand a crash-looping instance a free immediate retry; the curve is `min(initial × 2^(n-1), max)` (5 s → 10 s → …
  capped at 300 s) with no attempt ceiling — a supervisor that gives up silently is worse than one that keeps trying,
  and the failure stays readable through `status`. **Failures are booked too**,
  otherwise an instance that can never start is retried on every sweep and the backoff does not exist in practice. Health sweeps run on their own
  cadence (`--health-interval`, default 30 s) rather than per declaration poll (1 s),
  because the latter only stats and reads a file while the former opens a TCP connection per instance;
  attempts blocked by the backoff stay silent (the record shows `next_restart_at`),
  so a crash loop does not print the same line every 30 s. One bug is worth recording because a test caught it during implementation:
  the restart path calls `ops::down` first, and `down` writes `desired_state = stopped` as the "user stopped this"
  marker — so **a single failed restart parked the instance as user-stopped forever and the backoff could never run again**;
  the bookkeeping now restores `running` (that internal `down` is ours, not the user's intent),
  and `down` itself clears the backoff fields so a later `up` is not gated by the previous episode. `--restart on-failure` without `--watch` /
  `--socket` is refused (`restart_requires_resident`):
  one-shot convergence has no next sweep. `ls --json` gained `restart_attempts` / `next_restart_at` (additive). Pinned by eight `cm_ctl::restart` tests
  (curve, clamping, gate inside/outside the window, an unparsable timestamp let through instead of stalling, `down`ed and `starting` instances skipped,
  failure booking plus a retry after the window, `Never` touching nothing) and a real-process end-to-end: start `serve` from the declaration,
  `kill -9` it, wait for a *different* pid to report `ready`. See `docs/命令行与路由.md` → 退避重启 and `src/cm_ctl/restart.rs`.

- **New `crabmatectl` binary: a local multi-instance `serve` supervisor (Unix-only)**:
  it ships as a **separate binary**, not a `crabmate ctl` subcommand — it manages other processes rather than serving one agent turn,
  so a distinct entry point is what makes the purpose self-evident. It still builds from the same crate and the same `server` feature,
  so its version cannot drift from the `crabmate` it launches (a sibling `crabmate` must sit next to it, or point `CRABMATECTL_BIN` elsewhere;
  otherwise it fails with `serve_binary_missing` instead of spawning the wrong binary — `current_exe()` would be `crabmatectl` itself,
  whose CLI has no `serve` subcommand). `serve` resolves its conversation DB and `.serve.lock` **relative to the process cwd**,
  so two instances started from the same directory collide by construction — running several projects side by side meant hand-made `cd`s,
  ad-hoc ports and `kill` by eyeball. `ctl` (`up` / `down` / `restart` / `run` / `ls` / `status` / `logs` / `prune` / `supervise`)
  gives each instance its own cwd,
  a port from the **8080-8089** pool and a state file under `$XDG_STATE_HOME/crabmate/instances/`. The load-bearing decisions,
  as opposed to incidental ones: **readiness is a TCP connect,
  not `GET /health`** (that endpoint runs external-CLI probes and may touch the LLM endpoint, so a "not ready"
  verdict would kill a healthy instance that is merely slow); **the child gets `env_clear` plus an explicit allowlist**,
  because inheriting `CM_*` / `API_KEY` would make "isolated instances"
  a lie — the record's `env_keys` lists the injected *names* for exactly that audit, and declaring a sensitive name is rejected outright;
  **signals go to the process group and only after identity verification** (`boot_id` + `/proc/<pid>/stat` start ticks + **token-level** `cmdline`
  match), since a reused PID would otherwise mean `SIGTERM` to an unrelated group — a substring match on `serve` is not enough,
  because the workspace path `/…/crabmate/server` contains it and would validate any process under it (this was a real bug caught by a test during
  implementation); **`--config` and the new `--serve-config` stay separate** (the former is ctl's own, the latter is handed to the child)
  so a child cannot silently inherit ctl's config. `down` writes `desired_state = stopped` **before** signalling,
  so a future `supervise` cannot race the user by restarting it,
  and it refuses to signal at all when identity verification fails (`identity_mismatch` — better to not kill than to kill wrongly). Observed state
  `stale` / `held` is **derived at read time, never stored**,
  keeping the four on-disk states unambiguous. `--web-ready-json` / `--desktop-ready-json` also gained a `config` field (the file actually loaded,
  `null` when none), which is where `status`'s `config_in_use` comes from — purely additive on stdout, no HTTP contract change. Known limit,
  measured while building it: `serve` takes **~30 s** to exit after `SIGTERM`,
  so the default 10 s grace usually ends in `SIGKILL`. That is **by design** — `serve` shuts down gracefully and unhurried — so the output says so
  explicitly and `--grace` / `--timeout` widen the window;
  the restart path in `supervise` is where you will actually meet it. State/log dirs are created `0700` and files `0600`. `up` / `run` also preflight
  the workspace against the **child's** `workspace_allowed_roots`:
  an out-of-roots workspace is rejected with `workspace_out_of_roots` and never auto-whitelisted,
  and a relative `--serve-config` is absolutized against ctl's cwd before being handed to the child (the child's cwd is the instance directory,
  so `rel.toml` used to resolve somewhere else entirely — a real bug surfaced while adding the check). That preflight is deliberately limited to the
  explicit `--serve-config` case: the child resolves its own config against its own cwd, so inferring it from ctl's cwd would name the wrong file;
  without `--serve-config` the command only warns. `tests/ctl_process.rs` pins the four existence-level claims against real `serve` processes (ready
  with a matching `base_url`, two instances ready simultaneously, duplicate `up` idempotent,
  `down --all` after ctl has already exited). See `docs/命令行与路由.md` → 本地多实例（`crabmatectl`）and `src/cm_ctl/`.

- **`crabmatectl supervise` profiles: a preset menu instead of arbitrary `--config` paths**:
  instances could name a `config` file, which is unusable from a browser or phone (they cannot see the server's filesystem)
  and unbounded in principle (naming an arbitrary path means loading arbitrary TOML into a child process). `profiles.toml` turns that into a menu:
  the declaration side defines `[profiles.<name>]` once, instances only write `profile = "<name>"`,
  and `profile` + `config` together is rejected (`profile_and_config_conflict`)
  rather than silently preferring one. Fields are a fixed allowlist mapped onto existing `serve` capabilities — `config` → `--config`,
  `allowed_commands` → `CM_ALLOWED_COMMANDS`, `permission_level` → `CM_PERMISSION_LEVEL`,
  `llm_model` / `llm_api_base` → `CM_LLM_MODEL` / `CM_LLM_API_BASE`, `no_tools` → `--no-tools`,
  plus an `env` table — so no new HTTP contract is introduced. Merge order is ctl default → profile-derived keys → `profile.env` → `instance.env`,
  the last one winning. Four boundaries are load-bearing. **`workspace` and `yes` are permanently forbidden inside a profile**:
  `workspace` may only come from the instance (where `preflight` checks it against the child's `workspace_allowed_roots`),
  and allow-all must be an instance-level explicit decision — which also means `allowed_commands = ["*"]` is rejected,
  since it is `--yes` wearing a different hat. **`profiles.toml` gets the same `0600` gate as `instances.toml`** (`profiles_file_insecure`),
  because it decides which commands and which permission level a child gets;
  the check was extracted into `paths::check_private_file` so the two files cannot drift apart. **`CM_*` is a four-key allowlist, not a prefix**:
  passing a `CM_` prefix through would let a declaration inject `CM_SERVE_DISABLE_INSTANCE_LOCK` and dismantle instance isolation,
  so only the four keys above are allowed,
  all other `CM_*` / `API_KEY` / `*_TOKEN` / `*_SECRET` names keep failing with `forbidden_env`. **`permission_level` values are validated** (`chat` /
  `read` / `workspace` / `approved` / `unrestricted`)
  so a plausible-looking `readonly` fails loudly instead of being ignored. Changing a profile never hot-reloads a running instance:
  the state record now keeps a **fingerprint** of the effective profile (`config` + `no_tools` + the sorted env), not just its name,
  because editing `allowed_commands` / `permission_level` / `env` leaves the name untouched while changing exactly the capabilities that matter — a
  name-only check would report `ready` forever while the old permission set stayed in effect (this was caught by an end-to-end run,
  not by a unit test). Convergence then plans a restart that names the old and new profile,
  `restart` re-resolves the profile against the current file (dropping `--no-tools` or `allowed_commands` on restart would quietly widen an instance's
  permissions), and `status` shows `profile` (declared) next to `profile_in_use` (actual)
  with a hint when they differ. Successful starts are reported through a distinct result state, so a restart shows up as **已重启（原因）
  ** instead of collapsing into `Running` and printing "no action taken"
  — the first version did exactly that and made a real restart invisible. Plan-time resolution means a dangling reference fails as `profile_not_found`
  with the lookup path instead of at spawn. `ls --json` gained `profile` / `profile_in_use` (additive). See `docs/命令行与路由.md` → Profile：
  预设菜单 and `src/cm_ctl/profiles.rs`.

- **`crabmatectl supervise --watch`: declarations go live without a restart**:
  the one-shot convergence above needed an external scheduler to notice an edited `instances.toml`, which made "add a lane from the UI"
  a two-system dance. `--watch` polls the declaration (default 1 s, `--interval` adjustable)
  and re-converges whenever it changes. Polling rather than inotify is deliberate and matches `logs -f`: inotify is unreliable on container overlayfs,
  where bind-mounted files also miss `IN_MODIFY`. The fingerprint is **content plus permission bits**, and that second half is the load-bearing part:
  `chmod 600` fixes a `0644` declaration without changing a byte of it, so a content-only fingerprint would leave the watcher permanently stuck in "
  paused" with no way to observe the repair. When the declaration is unusable — too-wide permissions, foreign owner, TOML syntax error,
  or missing — convergence **pauses and warns** instead of exiting: editors invalidate files mid-save,
  and quitting a resident process over a half-written TOML is worse than pausing. Nothing is started from a broken declaration either, since "
  launch processes listed in a file I could not fully validate" is strictly worse than "
  launch nothing". The pause is observable (one `WARN` per distinct state, so a stable error does not spam every second) and self-healing (fix the file,
  the fingerprint changes, convergence resumes)
  — both paths are pinned by unit tests plus an end-to-end run that only widens permissions and changes no content. `--watch` and `--dry-run` are
  mutually exclusive (`conflicting_flags`). Backoff restarts arrive in a later entry. See `docs/命令行与路由.md` → 声明式收敛.

- **`crabmatectl supervise --socket`: a local unix-socket control plane, so a UI can add instances without spawning**:
  `--watch` made an edited `instances.toml` take effect but left "who writes that file"
  unanswered — a client writing it becomes a second writer racing the watcher, and a client running `crabmatectl` is a client spawning processes,
  which the client-side rules forbid. `supervise --socket` closes that loop:
  line-delimited JSON over a unix socket (`$XDG_RUNTIME_DIR/crabmate/ctl.sock` by default) with `add` / `remove` / `list`,
  and **ctl stays the only writer** of both the declaration and the processes — the socket thread only enqueues, the main loop writes and converges,
  so the two paths cannot interleave on the file. Authentication is **file permissions alone** (directory `0700`, socket `0600`, same user only; no TCP,
  unreachable over the network),
  which is precisely what separates this from exposing `POST /instances` on `serve`. `add` accepts only `name` / `workspace` / `profile` / `port` /
  `enabled`: **`config` is rejected**,
  because letting a socket caller name an arbitrary config path would reintroduce exactly the unbounded capability set that `profiles.toml` exists to
  remove. Worth recording that serde's `deny_unknown_fields` **does not apply to internally tagged enums** (`#[serde(tag = "op")]`),
  so the field allowlist is hand-written — relying on the attribute made `{"op":"list","evil":1}` succeed silently,
  which the `unknown_field_is_rejected` test caught. `add` is idempotent and refuses to overwrite an existing declaration (that would drop a
  hand-written `env` table); `remove` succeeds for an unknown instance;
  a live socket at the same path yields `socket_in_use` while a crashed leftover is cleared and rebound. Out-of-roots `workspace` is deliberately
  **not** judged at write time (that needs the child's config)
  — it surfaces during convergence as `failed` plus a readable `last_error`. Pinned by `cm_ctl::control`'s twelve tests (owner-only permissions,
  second bind refused, unknown op / field rejected, idempotent add and remove, `starting` before a record exists), plus a `ctl_process` fix:
  `down --all --timeout 1` now waits for the ports and records to settle instead of asserting immediately,
  which is what made that end-to-end test flake on a two-core CI runner. See `docs/命令行与路由.md` → 本地控制面 and `src/cm_ctl/control.rs`.

- **`crabmatectl supervise --from-config`: declarative convergence from `instances.toml` (first slice of the guardian work)**:
  `crabmatectl` could start and stop instances one at a time, but nothing reconciled a *declaration* against reality, so "
  which instances should be running on this box"
  lived only in the operator's head. `supervise --from-config` reads `$XDG_CONFIG_HOME/crabmate/instances.toml` (`[instances.<name>]` with `workspace`
  required, plus optional `config` / `port` / `enabled` / `env`) and converges once: start what is missing, stop `enabled = false`,
  reclaim what the declaration no longer mentions. Four boundaries are load-bearing rather than incidental. **The file must be `0600` or stricter**,
  otherwise it is refused with `instances_file_insecure` — it *is* a process-launch manifest,
  so a same-machine user who can write it could start a `serve` pointed at any directory,
  and this permission gate is precisely what separates `ctl` from exposing an `/instances` HTTP endpoint. **Unknown keys are rejected**
  (`instances_file_invalid`) instead of silently ignored: a typo like `enabledd` would otherwise only ever show up as "
  the instance mysteriously does not start" (and `profile` gets a hint that it belongs to a later slice). **Reclamation is scoped to instances `ctl`
  itself started** — the state record gained an additive `managed_by` field (`cli` / `supervise`),
  because without it deleting a declaration would kill an instance the user started by hand;
  `restart` preserves the original owner so a supervised instance does not become ownerless. **An explicit `down` outranks the declaration**:
  `desired_state = stopped` makes convergence skip the instance even when `enabled = true`,
  which is the whole point of `down` writing that marker before signalling. Convergence is deliberately split into a read-only plan plus an execute
  step, so `--dry-run` prints the plan without writing a single state file,
  and the plan logic is unit-tested without spawning a real `serve`. `profiles.toml` and the unix-socket control plane are **not** in this slice — the
  resident `--watch` mode arrives in the entry that follows. A single failing instance does not abort the rest (per-instance `Failed` lines),
  but the exit code is non-zero (`supervise_partial_failure`). See `docs/命令行与路由.md` → 声明式收敛 and `src/cm_ctl/{instances,supervise}.rs`.

- **`rust_analyzer` moved to a typed runner, closing the last silent-success hole in the legacy audit**:
  the audit had carried exactly one `KnownBug` since the background-job batch — `{"action":"hover","path":"no_such_file.rs","line":0}` answered
  `路径无法解析: No such file or directory`, a body that starts with 路径 and contains neither 失败 nor 超时,
  so `parse_legacy_output` classified it `ok: true`. A model asking for a hover on a file that does not exist was told the request succeeded and got an
  empty result, which reads as "
  there is no information at this position". Reading the LSP layer while migrating turned up a **second** instance of the same failure mode that the
  audit never touched:
  every response formatter (`format_lsp_hover` / `format_lsp_document_symbols` / `format_workspace_symbols` / `format_lsp_document_highlights` /
  `format_lsp_locations`) returned `"{title}: LSP error: …"` when rust-analyzer answered with an `error` object — again no 错误 / 失败 keyword,
  again `ok: true`. Both are now `Err(ToolError)`. The implementation already had a `Result<_, String>` skeleton (`lsp_rust_analyzer_handshake`,
  `read_response_until_id`, `parse_ra_lsp_json_inputs`, `load_ra_workspace_sources`, `spawn_rust_analyzer_server`),
  so this was a type change rather than new error plumbing: parameter problems (missing / unknown `action`, malformed JSON,
  missing `path` / `line` / `query`, absolute path or `..`, path outside the workspace or not a file, file >512 KiB) stay `invalid_args`;
  `rust_analyzer_file_not_found` (`canonicalize` failed), `rust_analyzer_read_failed`,
  `rust_analyzer_spawn_failed` and `rust_analyzer_lsp_failed` are `External`; `rust_analyzer_workspace_resolve_failed` is `Workspace`;
  the LSP read timeout reuses `timeout`;
  a pipe-less child is `rust_analyzer_internal` (`Internal` — an invariant break the caller cannot fix). Success bodies are byte-identical;
  only the `error` branches changed type. **Legacy ratchet 20 → 19** (`builtin_legacy_runner_count_matches_baseline`),
  and the audit's `KNOWN_BUG_BUDGET` drops **1 → 0** — with no `KnownBug` left the table carries only `Fails` / `Legal`,
  so a new `KnownBug` now means a new hole rather than known debt. The audit's single `rust_analyzer` row is gone (the tool is no longer Legacy);
  the eight `action` branches are pinned in `rust_ide::tests` instead (`ra_every_action_fails_on_missing_file`, `ra_lsp_error_response_is_a_failure`,
  `ra_rejects_absolute_and_parent_paths`, `ra_unresolvable_workspace_is_a_workspace_error`). `docs/en/TOOLS.md` caught up as well:
  its `rust_analyzer` section still described the eight separate `rust_analyzer_*` tools from before the merge. See `docs/工具说明.md` and
  `docs/design/tool_runner_typed_migration.md` §4.10.
- **The write-effect tool list has one source of truth now, and it stops lying about `cargo_test` / `cargo_run` / `pytest_run`**:
  the "does this tool mutate?" set existed twice — in `cm_tools::registry_policy` (read-only decisions: parallel read-only batch,
  read-only TTL / same-turn dedup, L1's read-only positive list)
  and in `cm_memory::memory::codebase_semantic_invalidation` (invalidate the codebase semantic index after a workspace write). Both had drifted. The
  `cm_memory` copy still listed tools that no longer exist (`apply_diff` / `write_file` / `edit_file` / `mkdir` / `append_lines` / `set_env_var` …)
  while missing `structured`, `reminder`,
  `event` and `archive_pack` / `archive_unpack` — so **writes made by those tools never invalidated the semantic index**,
  which is the one thing that list exists for. The `cm_tools` copy missed `cargo_test`, `cargo_run` and `pytest_run` (all three execute user code)
  plus `summarize_experience`,
  and still listed the deleted `run_executable`. Both now read `crate::cm_config::tool_write_effect::builtin_write_effect_tools()`;
  the list moved down to `cm_config` precisely because both consumers already depend on that layer, so "someone edited only one copy"
  is no longer expressible. Consequence worth naming rather than burying: `cargo_test` / `cargo_run` / `pytest_run` are now classified as writes,
  so they leave the parallel read-only batch, the read-only TTL / dedup cache,
  `Ask`·`Plan` read-only gating and L1's read-only positive list. That is the fix,
  not a regression — running the project's code is not a read. `cargo_check` / `cargo_clippy` deliberately stay read-only:
  they write `target/` build artifacts but never execute the project's own code, and the boundary (plus the residue that build scripts *do* run)
  is stated in the module header. The dead `run_executable` entry is gone, so the list is 33 entries. Ratchet:
  `write_effect_list_matches_registered_tools` asserts both directions at once — every listed name must be registered,
  every known-mutating tool must be listed,
  six pure-read tools must not be — which is exactly what would have caught either drift. Each entry now also has a consumer:
  `archive_pack` / `archive_unpack` gained theirs in the preceding commit. Docs that had already rotted are corrected with it: the "builtin 34 entries"
  counts (now 33), the `registry_policy.rs:105` / `:156` anchors (the list lives in `cm_config/tool_write_effect.rs`),
  and three places that still described `run_executable` as a live tool.

- **`archive_pack` / `archive_unpack` now resolve every path through `PathAccess`, and both count as write-effect tools**:
  two gaps left over from the typed migration. **Paths**: all four entry-point paths (`output` / `sources` / `archive` / `output_dir`)
  went through a bare `working_dir.join(…)`,
  so `..` could climb out of the workspace and an absolute path was accepted verbatim — the `AGENTS.md` rule that `resolve_for_read` /
  `resolve_for_write` must not be bypassed simply did not hold for this tool. They now go through `PathAccess::for_read` / `for_write` (the runners
  moved from `define_runners_cwd_ctx_try!` to `define_runners_paths_ctx_try!`),
  which also makes L4's `PathScope::Any` projection count instead of being silently ignored. Error split: a missing archive stays `archive_not_found`,
  while escaping the root or passing an absolute path becomes `workspace_resolve_failed` — "the name is wrong" and "you may not touch that"
  remain distinguishable. One behaviour change falls out:
  a `sources` entry that is neither file nor directory used to be **silently skipped** and is now a resolution error. Known limit,
  stated rather than hidden: `../missing.tar` normalizes outside the root but `canonicalize` then reports `NotFound`,
  so it surfaces as `archive_not_found`; a `../` target that *does* exist is still caught by `ensure_canonical_within_root`. **Write effect**:
  `archive_pack` / `archive_unpack` were missing from `builtin_write_effect_tools()`,
  so a tool that creates an archive and one that unpacks into the workspace were classified read-only — they entered the parallel read-only batch,
  the read-only TTL / duplicate-suppression cache and the L1 read-only positive list. Both are now listed;
  `archive_list` correctly stays read-only. Pinned by `archive_paths_outside_workspace_are_rejected` (escaping `output` / `output_dir` plus an absolute
  `archive` are rejected and nothing lands outside) and the existing `archive_tools_report_typed_errors`.

- **`archive_pack` / `archive_unpack` / `archive_list` moved to typed runners, closing a silent-success branch**:
  `detect_format` returns `unknown` for any suffix outside its table (`.tar.zst`, `.tar.lz`, `.rar5`, …),
  and all three entry points answered `不支持的归档格式: {name}` — a body containing neither `错误` nor `失败`,
  so `parse_legacy_output`'s keyword table judged it **`ok: true`**. A caller could not tell "the archive was written" from "
  this format is not supported",
  the same class of defect the `text_transform` / `text_diff` / `file_core` batches closed. All three now return `Result<String, ToolError>` behind
  `define_runners_paths_ctx_try!` (feature-gated with `archive-tools`), taking the Legacy ratchet baseline **28 → 25 on the `archive-tools` side**;
  both sides now read 25, because every feature-gated tool is Typed. Codes:
  argument and unknown-format branches become `invalid_args` (texts kept verbatim), a missing archive becomes **`archive_not_found`**,
  and pack / unpack / list failures become **`archive_pack_failed`** / **`archive_unpack_failed`** / **`archive_list_failed`** — all four registered
  explicitly in `failure_category_for_error_code` as `external`, following `file_core`'s "target does not exist ⇒ IO side"
  convention rather than giving a missing path a different meaning here. The 7z / unrar branches keep collapsing onto their per-tool code:
  that text is an external tool's stderr, and splitting it further buys nothing. Success bodies are unchanged (`已创建归档: …`, `format_unpack_success`,
  the list body including the 250-entry cap and the top-level summary); the internal helpers (`pack_zip` / `pack_tar` / `unpack_*` / `list_*`)
  keep their `Result<_, Box<dyn Error>>` shape, so only the three entry points changed type. With the last `String`-only runner gone,
  `define_runners_cwd_ctx!` had no instances left and is deleted (`unused_macros` would otherwise fire). Pinned by `archive_tools_report_typed_errors`
  — unknown suffix ⇒ `invalid_args` with the original text, missing archive ⇒ `archive_not_found`,
  missing `output` ⇒ `invalid_args` — plus the legacy-ratchet baseline.

- **Idle-time session state writes (`POST /conversation/state`), completing S6**:
  the three session intents (`agent_role` / `session_mode` / `permission_level`) were previously persisted only *at turn end*,
  so switching a selector while the conversation was idle left the server uninformed — a page refresh, a second tab,
  or a bare `GET /permission` fell back to the old value (`level_source=config`)
  until the next `/chat` happened to carry it along. The endpoint covers all three fields rather than just the level,
  because they share one storage shape (`active_agent_role` / `active_session_mode` / `active_permission_level`) and patching only one produces "
  switching the mode does nothing, switching the level works". **Hard constraint 1**:
  it writes **only** those intent columns (`conversation_store::set_active_state`) — never `messages_json`, never bumps `revision`,
  never touches `updated_at_unix`; a bump would turn an in-flight turn's end-of-turn CAS save into `Conflict`,
  i.e. the user flips one switch and the whole turn silently stops persisting. **Hard constraint 2** (its mirror image):
  the turn-end save now writes **only the fields that request explicitly asked for** — `save_if_revision`'s `active_*` arguments changed from "
  `None` → empty string" to "`None` → the column stays out of `SET`",
  so the snapshot read at turn start can no longer revert a switch made while that turn was running;
  the three `persisted_*_after_turn` merge helpers are deleted with their unit tests. **No upsert**:
  a missing conversation returns **404** — inventing an empty `messages_json` row would pollute the conversation list,
  `GET /conversation/messages` and TTL eviction; a client switching before the first message only needs local state,
  since the first `/chat` request carries the value anyway. **No escalation**:
  over-ceiling values are stored as *intent* and re-clamped by the same per-turn min chain,
  with `PermissionView::clamped_by` explaining it — deliberately agreeing with `POST /chat` instead of rejecting on one surface what the other accepts.
  The response echoes the written `active_*` plus the same `PermissionView` as `GET /permission`,
  so a client refreshes its selector in one round-trip. Errors:
  400 `INVALID_CONVERSATION_ID` / `INVALID_PERMISSION_LEVEL` / `INVALID_SESSION_MODE` / `INVALID_AGENT_ROLE` / `EMPTY_CONVERSATION_STATE_PATCH`,
  404 `CONVERSATION_NOT_FOUND`;
  `conversation_id` is typed `Option<String>` on the wire side so a missing field yields the documented 400 rather than axum's 422 — the same class of
  client mistake should not have two error shapes. Known limits are deliberate:
  a switch does not affect the turn already running (`PermissionCaps` is frozen at turn start),
  an already-queued `/chat/async` job keeps its enqueue snapshot, and there is no "
  clear" (write the config default instead). **Storage failures are not 404s**:
  `set_conversation_active_state` returns `Result<bool, String>` (a new `sqlite_conversation_store_op_result` keeps the fallback-to-a-sentinel shape
  out of this path),
  so a poisoned lock / SQLite error / panicked blocking task answers **500 `CONVERSATION_STORE_ERROR`** instead of masquerading as a missing
  conversation — the detail stays in the log,
  the client gets a generic message. Pinned by `conversation_store`'s `save_load_active_*_roundtrip` (`None` preserves the column)
  and `web::session_state::http_tests` — `conversation_state_does_not_bump_revision_nor_get_clobbered_by_turn_save` exercises the two constraints
  *together*, plus the bad-input / unknown-role / missing-`conversation_id` cases. See `docs/design/permission_levels.md` §16.1.1.

- **Approval dialogs and tool timeline entries now carry the permission level (§16.5 / §11.3)**:
  the level was enforced everywhere but never *shown* at the two moments it matters most,
  so a user could approve an out-of-scope action without knowing which level was asking,
  and a rejected tool call left no trace of which level rejected it — both cases forced a trip back to the `/chat` request or the config snapshot.
  **Approval**: `CommandApprovalBody` gains an optional `permission_level` (v1 snake face, omitted when unset)
  with the matching `permissionLevel` on the AG-UI `CommandApprovalData`;
  it reuses the level already present on the approval path rather than adding a third source (`SharedAllowlistHandles.level` for the interactive gate —
  the same scoped level `AllowAlways` will be written to, `allow_handles.level` for unknown-command `run_command`,
  `WorkflowApprovalMode::Interactive.permission_level` for workflow nodes). **Timeline**: `ToolCallSummary` gains `permission_level` (v1)
  and `ToolCallStart` gains `permissionLevel` (AG-UI CrabMate extension, alongside `summary` / `argsPreview` / `arguments`),
  filled from the turn's `PermissionCaps` via the serial path's `SerialToolIterationSsePreface.permission` and the parallel read-only batch. Both are
  **display-only** — no release/deny decision reads them,
  so the single predicate in `cm_agent::permission` stays the only judge — and both use `skip_serializing_if`,
  so unset means the key is absent and old clients are byte-for-byte unaffected. `SSE_PROTOCOL_VERSION` unchanged. Pinned by
  `ag_ui_convert::tests::command_approval_data_carries_permission_level_only_when_set` (present when set, absent when not). See `docs/SSE协议.md`,
  `docs/design/permission_levels.md` §11.3 / §16.5.

- **`GET /tools` now reports `available_at_level` per tool, completing S5c**:
  the endpoint enumerates all three sources (builtin / dynamic / MCP),
  so under a narrow `permission_level` a client would happily render tools that are actually denied — the "CLI sees it, UI sees it, actually rejected"
  blind spot. Each `ToolListItem` now carries **`available_at_level: bool`**,
  computed with the very predicate the turn loop uses (`cm_agent::permission::tool_allowed_by_caps`),
  so there is no second set of level-comparison rules. It is a **separate axis from `present`**: `present` says "
  can this tool be registered this turn" (feature / config switch / `disabled_tools`), `available_at_level` says "can it actually be called",
  and only when both are `true` is the tool usable — keeping them apart is what lets a client tell "not built into this binary" from "
  your level cannot call it". The baseline is the **process default**:
  with no conversation and no request body the min chain collapses to `min(permission_level, permission_level_max)`,
  and the `ask` / `plan` axis is deliberately excluded because it belongs to a session,
  not to a process-level enumeration. The endpoint still enumerates everything and still takes **no** `?permission_level=` filter (Q7): it is "
  enumeration + policy projection", not "the current turn's usable set" — use `GET /permission` for the selector. **The baseline level is echoed back**:
  `ToolsListResponse` gains a top-level `permission_level` holding the level the booleans were computed at (the process default clamped by
  `permission_level_max`), because a conversation can persist its own level (S5b)
  and often differs from it — a bare `false` with no baseline is unexplainable to a client,
  and `GET /tools/{tool_name}`'s `ToolDetailView` carries the same field computed by the same predicate so the list and the detail page cannot
  contradict each other. Pinned by `web::tools_handlers::tests::tool_list_item_reports_availability_per_level` (five levels × read / write / command
  tools,
  asserted **through the `tool_list_item` function the handler actually calls** — re-deriving the predicate inside the test would stay green even if
  the handler hard-coded the field), `present_and_available_at_level_are_independent_axes` (`present=true` + `available_at_level=false`,
  with both proven to reach the JSON),
  and `ceiling_clamps_default_projection_caps` (lowering `permission_level_max` narrows both the baseline and the list immediately,
  proving it is a projection rather than a config echo). See `docs/design/permission_levels.md` §16.4 and `docs/design/tool_management_api.md`.

- **`POST /chat` accepts a session `permission_level`, completing S5b**:
  the level could previously be set only by config or env,
  so the selector rendered from `GET /permission` had nothing to write to — picking L4 in the UI changed nothing. The intent now follows the existing
  `session_mode` three-stage path instead of growing a new management surface. **Write**:
  `ChatRequestBody` / `ChatRequestBodyWire` gain an optional `permission_level`,
  registered in the `chat_keys` allowlist in alphabetical position between `message` and `readonly_tool_ttl_cache_secs` (that table is
  `binary_search`ed, so a misplaced entry fails *silently*),
  parsed next to `session_mode` in `turn_build::parse_chat_mode_and_permission_level` (merged into one helper because `parse_chat_*_request_tail`
  already sits at the CCN ceiling), unknown values → **400 `INVALID_PERMISSION_LEVEL`**. **Persist**:
  a new `active_permission_level` column through the idempotent `ensure_text_column` (no migration framework),
  holding the **intent** only — `''` means "never specified",
  which must fall back to the config default rather than freezing the conversation at whatever it was clamped to that day;
  persisting a concrete level would make a later `permission_level_max` reduction silently skip existing sessions. Written at turn end by
  `cm_types::persisted_permission_level_after_turn` (request wins, otherwise the previous intent survives),
  the same rule as `persisted_session_mode_after_turn`. **Read**: `GET /conversation/messages` returns both `active_permission_level` (intent)
  and `effective_permission_level` (the result of the same `resolve_permission_level_for_turn` min chain,
  reused through `web::permission::permission_levels_for_snapshot` rather than re-implemented,
  so there is no second set of comparison rules). Both fields are mandatory: the level is clamped by the ceiling, the role cap and `ask`·`plan`,
  so echoing one value produces "I switched to L4 but it is still read-only" with no way to tell why. With the write path in place,
  `GET /permission`'s `level_source` finally reports `persisted` for conversations that asked for a level;
  a corrupt stored string is treated as unspecified with a `warn` instead of failing the whole read-only page. Turn-internal plumbing:
  `RunAgentTurnAttach.permission_persisted` → `prepare_turn_cfg_and_permission(..., persisted)` → `PermissionTurnInput.persisted`,
  with the worker choosing request-over-persisted via `resolve_job_permission_persisted` (a bad string falls back to the config default,
  matching how a bad `session_mode` falls back to `act`). **Compatibility**:
  a client that omits the field gets verbatim previous behavior — the persisted stage stays `None` and `chosen` still falls back to the config default;
  `cron` / `/btw` and other entries without the field pass `None` explicitly. Note that the request level and the conversation's persisted intent are
  passed to the min chain as **two separate stages** (`PermissionTurnInput.requested` / `.persisted`),
  so `ResolvedPermission.requested` carries the real request and a future audit can tell "this turn asked for too much" apart from "
  this conversation was clamped long ago". An earlier draft of this change merged them into the `persisted` stage — behaviorally identical,
  but it left `requested` permanently `None` on every chat path (the same shape the previous commit deleted `PermissionDecision::Clamped` for). A
  corrupt stored string is likewise parsed twice on purpose: the request comes from the already-validated body,
  the persisted value from the database (a bad string falls back to the config default with a `warn`,
  matching how a bad `session_mode` falls back to `act`). Pinned by `conversation_store`'s
  `migrate_adds_active_permission_level_column_to_legacy_table`, `cm_types`'s `persisted_level_after_turn_prefers_request_then_keeps_previous`,
  `worker`'s `resolve_job_permission_requested` / `resolve_job_permission_persisted` split (two independent stages; blank and invalid both mean unset),
  `cm_agent`'s `requested_stage_reaches_caps_and_wins_over_persisted` (a request for `read` really narrows `caps` and outranks a persisted `approved` —
  the assertion that goes red if the stages are merged again), and `turn_build`'s `unknown_level_is_invalid_permission_level` (400),
  and `web::permission`'s `snapshot_reports_intent_and_effective_separately` (an `ask` session that persisted `unrestricted` still reports `read`)
  plus `snapshot_tolerates_missing_and_corrupt_persisted_level`. See `docs/design/permission_levels.md` §16.1 and `docs/配置说明.md`.

- **Level-based permission decisions now emit structured audit events, completing S4's `ApprovalPolicy::AuditOnly`**:
  `unrestricted` (L4) never asks for approval, so its entire value rests on being able to see, after the fact, what it allowed — without a trail,
  `AuditOnly` is silent privilege. A new **`cm_types::permission_audit`** module lives in the leaf layer (`cm_types` → `cm_config` → `cm_tools` →
  `cm_agent`), because the path axis must be recorded from `cm_tools`' `PathAccess` and `cm_agent` would invert that dependency;
  `ApprovalPolicy` moved down to `cm_types` with it and is re-exported from `cm_agent::permission`,
  so no call site changed. It provides `PermissionAxis` (`tool` / `path` / `command` / `net` / `external`),
  `PermissionDecision` (`allowed` / `denied` / `approved`), `PermissionAuditEvent`, and the single predicate `should_emit`. Wiring:
  tool visibility / early-deny (axis follows the reject reason — `external`, or `command` for the four command tools at L0/L1),
  `http_net_gate` (`Any` plus both `Deny` arms), `run_command`'s `external_path_gate_by_caps`, the unknown-command allowlist hit and L2 hard-deny,
  `read_dir`'s workspace-external path,
  **`PathAccess::for_read` / `for_read_open` / `for_write` under `PathScope::Any`** — the single choke point every file tool goes through,
  i.e. the path axis is now fully covered rather than only via `read_dir` — and the two level conclusions in workflow nodes (`run_command` → `command`,
  generic approval gate → `tool`). Human approvals are recorded at one central point (`interactive_gate_after_whitelist_miss`,
  so `AllowOnce` and `AllowAlways` both leave a trace,
  axis derived from `SensitiveCapability`). Records go through `tracing` under `target: "permission_audit"` with `permission_level` / `permission_axis`
  / `permission_decision` / `tool` / `detail`; denials log at `warn`, everything else at `info`. Audit text is redacted:
  the network axis records only the `origin`,
  the path axis only the last two path segments. **`allowed` is recorded only at L4** — under `chat` / `read` / `workspace` / `approved` a whitelist
  hit is the normal case on every step, and logging it would drown the L4 records that actually need auditing;
  `denied` and `approved` are always recorded, since those mean a boundary really moved. There is deliberately **no `clamped` variant**:
  level clamping happens in `resolve_permission_level_for_turn`, which belongs to none of the five axes,
  and `GET /permission`'s `clamped_by` is already the outward answer — the never-emitted placeholder was dropped instead of being carried along. No
  behavior change: only log lines are added,
  and field names are `permission_*` rather than the dotted form in the design doc because `tracing` field names must be Rust identifiers. Pinned by
  `cm_types/permission_audit_tests.rs` (a 9-case `should_emit` matrix, string-stability asserts, `path_scope = any` only at L4,
  and a minimal-subscriber capture proving the five fields reach `tracing` while an L3 allow emits nothing)
  plus **wiring regressions** — `http_net_gate_tests::net_gate_emits_audit_only_on_l4_direct_allow` and
  `file::path::tests::unrestricted_scope_emits_path_audit` assert the emitted event rather than the return value,
  so deleting a `record_*` call turns them red. See `docs/design/permission_levels.md` §6.3 / §11.2 and `docs/配置说明.md`.

- **`modify_file` gained `expect_first_line` / `expect_last_line` for line-range guards**:
  `expect_content` validates a replaced range line by line,
  which is exact but forces the caller to re-transcribe the whole span — painful for deletions,
  where the block often starts or ends on a blank line and every `\n` has to be hand-written (a slip is only caught by `dry_run`). The new pair anchors
  just the first (`start_line`) and last (`end_line`) line of the range, enough to prove "
  this is the block I meant". They are **mutually exclusive** with `expect_content` (supplying both is rejected rather than silently picking one),
  are rejected for `insert_after_line` (that keeps `expect_line_content`),
  and work in both top-level `replace_lines` and per-edit `edits[]` replace entries. Failure text matches `expect_line_content`:
  actual content plus the relocate hint (`实际位于行 N` / `出现 N 处` / `未找到`),
  so a drifted line number self-corrects. Pinned by five tests in `tests_guards_batch.rs`. See `docs/工具说明.md`.

- **`GET /status` reports the tool-definition token cost**:
  new optional field **`tiktoken_tool_definitions_tokens`** on the full (non-`view=shell`)
  status payload — the `tiktoken` estimate for the serialized **`tools`** array. It closes the last blind spot of the per-request fixed prefix:
  `tiktoken_new_session_baseline_by_agent_role` counts `messages` only,
  so tool JSON (the single largest fixed constant once the registry reaches three digits)
  was invisible. Computed once per **300s** — same TTL as the baseline cache, keyed by model + tool count + first/last tool name — via `spawn_blocking`,
  then cached. The value is an **upper bound** for "Act + a role without `allowed_tools`":
  Ask/Plan and role-filtered turns narrow the array at turn-execution time (`run_dispatch` / `session_mode_turn`),
  which this view cannot see. Reports `0` under `--no-tools`; the key is omitted when serialization fails. See `docs/命令行与路由.md`.

### Changed

- **`docs_health_sweep` moved to a typed runner, keeping "the checker found problems" apart from "the checker broke"**:
  the aggregator answered with a bare `String`,
  so its verdict came from `parse_legacy_output`'s `contains("失败")` rule — and the body *always* contains 失败 whenever any phase reports a finding
  (`整体: 存在失败项（见上）`). The result was backwards:
  a sweep that ran perfectly and found three typos was reported to the caller as a **tool failure**,
  inviting a retry of something that had already succeeded. Migrating forced a three-way split. **Arguments** (malformed JSON, wrongly-typed `md_roots`)
  ⇒ `invalid_args`. **A phase that cannot run** (`markdown_check_links_try` returning `Err` for workspace-resolution / scan-IO)
  ⇒ now propagates as a real `Err`; before, `e.message` was pasted into the body and counted as *passed*,
  so a genuine execution failure was swallowed as success. **Findings** (typos, misspellings, broken links)
  ⇒ stay `Ok` with the summary block and `整体: 存在失败项` byte-identical; the tool did its job,
  and whether a broken link matters is the caller's call. New code **`docs_health_serialize_failed`** (`Internal`)
  covers the phase-argument re-serialization path,
  which can only trip on a `serde_json` invariant break since the args already parsed once. **Legacy ratchet 4 → 3**;
  the audit table's `docs_health_sweep` row is replaced by a comment and the coverage moved into four tests — `content_findings_stay_ok` (broken link ⇒
  `Ok` **with** `存在失败项`), `markdown_phase_error_fails_the_sweep` (missing workspace root ⇒ `markdown_check_links_workspace_failed`),
  `bad_args_is_invalid_args`, plus the existing clean-sweep case. Worth stating:
  `md_roots: ["../outside"]` does **not** return `Err` — an out-of-root root is recorded as one local issue, i.e. a finding,
  which is why the failure test uses a missing workspace root instead. Runner side:
  `runner_docs_health_sweep_try` joins `define_runners_cwd_maxlen_try!`,
  and `define_runners_cwd_maxlen!` lost its last instance and is deleted (`unused_macros` would fire otherwise). See
  `docs/design/tool_runner_typed_migration.md` §4.19.
- **`present_clarification_questionnaire` moved to a typed runner, so a malformed questionnaire is no longer "a success with an exit code"**:
  the control-plane tool validated `questionnaire_id` / `intro` / `questions` and, on failure,
  returned `退出码：1\n{e}\n` — a shape only `parse_legacy_output`'s exit-code branch recognised as a failure, so `{}` (every required field missing)
  relied entirely on that fallback. It now returns `Err(ToolError::invalid_args(…))`, and every validation branch (invalid questionnaire id,
  blank / over-long `intro`, question count outside 1–12, malformed or duplicate question `id`, blank / over-long `label` or `hint`, unknown `kind`)
  lands on the same code. **The success body is byte-identical, header included**: `cm_internal::clarification_sse_bridge` decides "
  this was a registered questionnaire" by `tool_output.trim_start().starts_with("退出码：0")`,
  so touching that first line would have silently disabled the Web SSE control event — pinned by
  `present_runner_keeps_exit_zero_header_and_reports_invalid_args`. With the last args-only Legacy tool gone,
  `define_runners_args_only!` becomes `define_runners_args_only_try!` and gains a `try_macro_typecheck` expansion,
  so every macro shape now has a real `_try` implementation type-checked against it. **Legacy ratchet 3 → 2**;
  the audit row is replaced by a comment. See `docs/design/tool_runner_typed_migration.md` §4.20.

- **`diagnostic_summary` / `repo_overview_sweep` / `crate_contract_map` moved to typed runners, with "tolerates bad input" kept apart from "bad arguments"**:
  each of the three read-only aggregators had exactly one real failure point — `parse_args_json` — answered with a bare `String`,
  so the verdict came from `parse_legacy_output`'s keyword table. Everything else in them is deliberate tolerance,
  and the audit table pinned all three as `Legal`: `diagnostic_summary` ignores a non-array `sections` (falling back to "all sections")
  and writes `无法解析工作区根: …` into the body while still emitting the toolchain / env sections;
  `repo_overview_sweep` drops wrongly-typed `doc_paths` / `source_roots` and labels missing paths 不存在;
  `crate_contract_map` clamps out-of-range `head_lines_per_file` / `keyword_hits_per_file` and skips bad `extra_paths`. The order is the point of the
  batch: **the tolerance is pinned in tests first** (`*_tolerates_*`),
  then the return type changes — otherwise the migration would quietly turn a degraded-but-valid answer into a failure,
  the trap the `pytest_run` batch ran into from the other direction. Codes: only **`invalid_args`**, for a malformed argument JSON;
  no new code and no `_failed` code, because none of the three has an IO or network failure branch that is not already tolerated. Runners:
  `runner_diagnostic_summary_try` / `runner_crate_contract_map_try` are hand-written (multi-arg forwarding),
  while `runner_repo_overview_sweep_try` joins the existing `define_runners_cwd_maxlen_try!`. **Legacy ratchet 11 → 8**
  (`builtin_legacy_runner_count_matches_baseline`); the audit table's three rows collapse into a comment,
  and their `Legal` coverage moved into `contract_map::tests` (1 → 3), `diagnostics::tests` (2 → 4) and `repo_overview::sweep::tests` (2 → 4)
  — each pair holds one "tolerates" case next to one `invalid_args` case, so the rule is not "
  everything succeeds". `Expect::Legal` has no legacy user left;
  the variant stays with `#[allow(dead_code)]` and a stated reason. See `docs/design/tool_runner_typed_migration.md` §4.16.

- **`pytest_run` / `python_snippet_run` moved to typed runners, with "no tests" kept apart from "tests failed"**:
  both tools answered with a plain `String`,
  so a non-zero exit existed only as `exit=N` inside the body and `parse_legacy_output`'s keyword heuristic decided the verdict. Two branches had to be
  carved out **before** the return type changed, or the migration would have turned normal answers into failures. First,
  `pytest_run` in a workspace without `pyproject.toml` / `setup.py` / `setup.cfg` / `requirements.txt` returns `pytest: 跳过（…）`,
  which the old code produced via `Err(String)` but which never contains 错误/失败 — the heuristic read it as success,
  and the audit table pins that as `Legal`. `build_pytest_command` now returns `PytestCommand::{Run, Skipped}` and `Skipped` becomes `Ok(msg)`;
  the background assembler `pytest_run_background_argv` still reports it as an error (there is no command to run, so the old behaviour stands). Second,
  **pytest exit 5 (no tests collected) counts as success** — "this repo has no tests"
  is a legitimate answer — so the new `run_and_format_try` carries an `allowed_exit` list (`PYTEST_OK_EXITS = &[0, 5]`). Exit **1 is deliberately not
  in it**: a failing assertion is a real failure, matching `cargo_test`'s `cargo_test_failed`. That is a different question from `gh pr checks`' 1/8,
  where 1 and 8 are CI states, not tool faults. Codes: `invalid_args` (missing/blank `code`, `code` over 256 KiB, `use_uv` without `pyproject.toml`,
  bad `test_path` / `keyword` / `markers`); `workspace_resolve_failed`; `python_snippet_temp_file_failed`;
  **`python_snippet_temp_path_outside_workspace`** (`PolicyDenied`,
  registered explicitly — a temp script escaping the workspace root is a security refusal, not IO noise); `command_not_found` / `spawn_failed`;
  `timeout` / `cancelled` via `ToolError::session_stop`,
  which keeps `legacy_parsed`'s stdout/stderr so the timeout tests can still assert the partial output survived;
  and `pytest_failed` / `python_snippet_failed`. `ToolError::cargo_subcommand_failed` is renamed **`subprocess_failed`** since cargo,
  pytest and python_snippet now share it (the exit code still lands in `legacy_parsed.exit_code`). **Legacy ratchet 13 → 11**;
  the audit table's two Python rows are gone and the coverage moved into `python_tools::tests` (3 → 8 cases: non-zero exit → `python_snippet_failed`,
  blank `code` → `invalid_args`, "no project marker" → success, shell-ish `keyword` → `invalid_args`). Stated rather than hidden:
  `python_tools::run_and_format_try` and `cargo_subcommand::run_and_format_try` still duplicate ~60 lines (the latter has no `allowed_exit`);
  the comment records that the shared helper should be extracted at the third occurrence,
  not by touching the already-migrated cargo path in this batch. See `docs/design/tool_runner_typed_migration.md` §4.13.
- **The `git` tool moved to a typed runner, so a failing `git` subcommand can no longer pass for a success**:
  all ten read-only actions ended at `helpers::run_and_format` → `output_util::run_command_output_formatted`,
  which rendered `status.code()` into the body as `title (exit=N)` and then discarded it — the same defect the `gh_*` batch just closed,
  one family over. Rather than special-casing git, `output_util` gained **`run_command_output_try(cmd, …, failure_code)`**:
  the rendering moved into a private `render_process_output` shared by both entry points, so the `Ok` body is byte-identical and the only addition is "
  non-zero exit ⇒ `Err(external_code_owned(failure_code))`". `helpers::run_and_format` therefore grew one `failure_code` parameter,
  and the ten actions pass their own (`git_status_failed` / `git_diff_failed` / `git_clean_check_failed` / `git_log_failed` / `git_show_failed` /
  `git_blame_failed` / `git_file_history_failed` / `git_branch_list_failed` / `git_remote_status_failed` / `git_remote_list_failed`). Argument /
  `action` / `path` / `mode` problems are `invalid_args`; a working directory that is not a Git repository becomes **`git_not_a_repo`** (`Workspace`,
  registered explicitly because it does not end in `_failed` — changing directories is the fix, not changing arguments);
  a missing `git` binary is `command_not_found` with the install hint. **There is no `allowed_exit` list**, unlike `gh pr checks`'s 1 / 8:
  no read-only git subcommand treats a non-zero exit as a normal answer (the ones that need exit codes, `--exit-code` and friends,
  are write operations and already live in `run_command`). The cost is stated rather than hidden:
  **`log` / `show` in an empty repository (no commits yet)
  now report a failure** — exit 128 with git's own `fatal: … does not have any commits yet` kept in the body — which is the price of "
  non-zero is always a failure" instead of guessing from wording. Success bodies are unchanged,
  including the historical `git clean check (exit=1)：存在未提交改动：…` (`clean_check` still treats "there are uncommitted changes" as success;
  only a non-zero `git status` exit is a failure now). `ensure_git_repo` keeps its `String` signature as a thin shell over the new
  `ensure_git_repo_try` so `github_cli::pr_body` keeps wrapping it as its own `gh_git_failed` rather than mixing the two families' codes. Runner side:
  `define_git_runners!` was replaced by the twin `define_git_runners_try!` (the old macro is deleted — `unused_macros` fires otherwise)
  and `try_macro_typecheck` now expands it against `git::dispatch`,
  so the macro is type-checked instead of assumed. **Legacy ratchet 14 → 13** (`builtin_legacy_runner_count_matches_baseline`);
  the audit table's `git` row is gone and its coverage moved into `git::read_ops::tests`, which grew from three cases to eight:
  `non_repo_directory_reports_git_not_a_repo`,
  `nonzero_exit_reports_git_action_failed` (a `git show deadbeef` that must come back as `git_show_failed`),
  `log_in_empty_repository_is_a_failure` paired with `log_after_first_commit_is_success` (so the rule is not "everything fails"),
  and `status_on_repository_is_success` pinning the `Ok` body prefix. See `docs/design/tool_runner_typed_migration.md` §4.12.
- **The five `gh_*` tools moved to typed runners, so a failing `gh` can no longer pass for a successful one**:
  every GitHub tool ended at the same place — `run_gh_vec` → `command::run` → `render(max_output_len)` — which returned a formatted command transcript
  as a plain `String`. A non-zero exit therefore existed only as the line `退出码：N` inside the body,
  and whether the caller saw a failure at all depended on `parse_legacy_output`'s `parse_exit_code` branch happening to fire. `CommandOutcome` had been
  carrying `status: ExitStatusKind` the whole time;
  the old code rendered it into text and dropped it. `run_gh_vec` now returns `Result<String, ToolError>` and the exit code is read before rendering:
  `parse_command_spec` / `command::run` failures go through the existing `RunCommandError::into_tool_error()` (which already carries the
  `command_not_found` install hint), `-1` — the historical `ExitStatusKind::exit_code` value for timeout/cancel — becomes `timeout`,
  and any other non-zero exit becomes **`gh_{subcommand}_failed`** with the subcommand taken from `argv[0]` (`pr` / `run` / `issue` / `release` /
  `api`). Because the name comes from `argv` rather than a new parameter,
  the seventeen call sites keep their signatures and only the return type changes. Validation previously returned `Err("错误：…".to_string())` and is
  now `invalid_args` with the texts kept verbatim; a `gh` missing from `allowed_commands` becomes **`command_not_allowed`** (`PolicyDenied`,
  the code `run_command`'s allowlist refusal already uses);
  the temp-file failures behind `--body-file` / `--notes-file` become **`gh_temp_file_failed`**;
  `gh_api` does not go through `run_gh_vec` at all (its body travels over stdin, so it spawns the child itself)
  and gets its exit check in `format_gh_api_process_output` under **`gh_api_failed`**. Two places deliberately do *not* treat a non-zero exit as
  failure. **`gh pr checks`** exits 1 when checks failed and 8 while checks are still pending,
  with valid JSON on stdout — calling that a tool failure would report a normal CI state as a broken tool,
  so a second entry point `run_gh_vec_allow_exit(argv, ctx, &[0, 1, 8])` exists for exactly this one caller. And **`gh` older than 2.50** answers
  `unknown flag: --json` with a non-zero exit; `gh_pr_checks` used to detect that by scanning the output,
  so the fallback-to-table path now inspects `Err.message` and its hint text is unchanged. One behavioural fix rides along in `gh_pr create`:
  the actionable hints (`no commits between` → push the branch, `a pull request already exists` → use `gh pr view`, …)
  used to be appended by annotating a `String`; with failures now being `Err`, the annotation is applied to `Err.message` instead,
  so the hints survive rather than becoming dead code. Success bodies are byte-identical. **Legacy ratchet 19 → 14**
  (`builtin_legacy_runner_count_matches_baseline`); the audit table's five `gh_*` rows are gone (the tools are no longer Legacy)
  and the branch coverage moved into each file's unit tests — `gh_pr_edit_requires_gh_in_allowlist` / `gh_pr_checks_requires_gh_in_allowlist` now
  assert `code == "command_not_allowed"`,
  while `dispatch_tests::call_pr` / `call_run` unwrap `err.message` so their existing assertions are untouched. `docs/工具说明.md` / `docs/en/TOOLS.md`
  gained the error-code list including the `gh pr checks` exception. Known limit, stated rather than hidden:
  the non-zero-exit branch has **no unit test** — it needs a real `gh` binary — so it is pinned only by the error-code mapping and by the fact that the
  exit code is now read from `CommandOutcome` instead of parsed back out of text. See `docs/design/tool_runner_typed_migration.md` §4.3.
- **`background_job` / `background_job_cancel` / `workflow_execute` migrated to typed runners,
  clearing three of the four silent-success holes the new audit found**: the audit added in the previous commit (`tools/tests_legacy_audit.rs`)
  proved that `parse_legacy_output`'s six-keyword heuristic (`starts_with("错误")` / `contains("失败")` / `contains("超时")` / …)
  let three tools report failure as success. `background_job` and `background_job_cancel` answered a missing/blank `tool_job_id` with ``参数错误：
  `tool_job_id` 不能为空…`` — the first character is 参, not 错, so `starts_with("错误")` missed it and so did `contains("失败")`:
  a model that dropped the id was told the query succeeded,
  the same failure mode as the four `reminder` / `event` branches fixed earlier. They now return `Result<String, ToolError>` (`invalid_args` for a
  missing/blank id, an unknown or missing `action`, a malformed argument shape, and a context without the in-process registry),
  with the old `String` functions kept as thin `unwrap_or_else(|e| e.message)` shells so existing internal callers and the unit tests keep working.
  `workflow_execute`'s sync placeholder was worse in kind, not degree:
  it returned `由运行时引擎执行（若你看到这条，说明拦截未生效）。` — a sentence that literally says *the interception failed* — and because it carries
  neither 错误 nor 失败, it parsed as success. Real execution happens in `tool_dispatch`'s `Workflow` entry;
  reaching the runner means the interception indeed did not fire, which is an internal defect,
  so it now returns `ToolError::internal_code("workflow_execute_not_intercepted", …)` (category `Internal`, deliberately not `invalid_args`:
  nothing the caller can fix). **Legacy ratchet 23 → 20** (`builtin_legacy_runner_count_matches_baseline`),
  and the audit's `KNOWN_BUG_BUDGET` drops 4 → 1 — `rust_analyzer`'s `路径无法解析: No such file or directory` is the only silent success left,
  because it needs the LSP runner migrated rather than a wording fix. Success bodies are byte-identical (pinned by
  `successful_paths_stay_byte_identical`), and the new failure paths are asserted on `e.code`,
  not on message substrings (`typed_errors_carry_invalid_args_code`,
  `workflow_execute_sync_placeholder_is_an_error`). No `builtin_write_effect_tools` change: both background tools were already registered there.
- **`rust_test_one` deleted — it was `cargo_test` + `test_filter` in disguise, and the one tool that ran user code while being classified read-only**:
  `cargo_tools::rust_test_one_try` did nothing but copy `test_name` into `test_filter` and then call the *same* `maybe_cache_cargo_test_try` +
  `run_cargo_subcommand_value_try("test", …)` as `cargo_test`,
  so `{"test_name":"x"}` and `{"test_filter":"x"}` are the same call down to the cache entry (`cargo_test_args_fingerprint` keys on `test_filter`)
  and the output body. It was a strict subset besides: no `release`, no `async` background job. The second reason matters more:
  `rust_test_one` was **absent from `builtin_write_effect_tools()`**, and `is_readonly_tool()` (`registry_policy.rs:131`)
  decides purely on membership — so a tool that compiles and executes arbitrary test code counted as read-only. It could join the parallel read-only
  batch, the read-only TTL / same-turn dedup caches,
  and — worse — `ReviewReadonly` sub-agent steps could call it (`step_executor_policy.rs:111` routes through `is_readonly_tool`),
  while `cargo_test` / `cargo_run` / `pytest_run` were all correctly registered as writes in the earlier write-effect unification. Deleting the name
  closes that hole without a `builtin_write_effect_tools` edit. Removed: the `ToolSpec`, `runner_rust_test_one_try`, `rust_test_one_try`,
  `RustTestOneArgs`, its `dev_tag` entry, its slot in the `test_runner` default tool list (`cargo_test` / `pytest_run` / `run_command` remain,
  so nothing loses access), and the "tool exists" assertion in `build_tools_names` — which now lists it among the names that must not come back,
  with the read-only reason spelled out. `maybe_cache_cargo_test_try` stays (`cargo_test_try` still uses it). **Breaking**: `allowed_tools`,
  agent-role lists, workflow `tool_name` fields and saved sessions that pin `rust_test_one` must switch to `cargo_test` + `test_filter`. Docs:
  `docs/工具说明.md` / `docs/en/TOOLS.md` now show the `test_filter` form,
  the test-result-cache rows in `docs/配置说明.md` / `docs/en/CONFIGURATION.md` drop the name,
  and `docs/design/tool_thin_wrapper_candidates.md` §3.2 / §3.2.1 record it as a free prerequisite for the planned `cargo` + `action` merge (that merge
  is now 4 → 1, not 5 → 1).
- **`reminder` / `event` moved to typed runners, closing four silent-success branches**:
  the dispatch layer added with the nine-into-two merge validated two mandatory fields by *returning a `String`* —
  `参数错误：`add` 需要非空的 `title`。` and `参数错误：`id` 不能为空；…` — and `complete` / `update` / `delete` answered an unknown id with
  `未找到提醒：id=…`. None of those bodies contains 错误 / 失败 / 超时, so `looks_like_failure` judged all four **`ok: true`**:
  a model that passed a wrong argument, or a typo'd id, was told the write succeeded. Both tools (five and four actions,
  one shared `schedule.rs` storage layer) now return `Result<String, ToolError>`,
  taking the Legacy ratchet baseline **25 → 23**. The five helpers (`ensure_data_dir` / `read_json` / `write_json` / `parse_update_reminder_fields` /
  `prepare_new_event`) and all nine entry points changed type together, so one slice covered both families;
  the runner side only moved two lines from `define_runners_cwd!` to the existing `define_runners_cwd_try!` — **no new macro**. Codes:
  `invalid_args` for argument / required-field / unknown-action problems,
  **`reminder_not_found`** / **`event_not_found`** for a missing id (`InvalidInput`, deliberately *not* `External`:
  an id can only come from the caller — these files are written by these very tools — so `action=list` is the self-correction path,
  unlike `archive_not_found`'s filesystem state), **`schedule_io_failed`** / **`schedule_parse_failed`** (`External`),
  and `schedule_serialize_failed` (`Internal`, via the existing `ends_with("_serialize_failed")` arm). Two behaviours are deliberately unchanged:
  `list` still degrades a malformed arg JSON to "no filters" instead of failing (that leniency predates the merge),
  and every success body is byte-identical. `ToolError` gained a general `with_code` constructor and `workspace` / `external_code` now delegate to it
  (three identical copies collapsed into one) — `reminder_not_found` needs a code whose category is `InvalidInput`,
  which neither existing constructor expressed. No `builtin_write_effect_tools` change:
  both tools were already listed as writes. Pinned by `unknown_id_reports_not_found_instead_of_success`, `empty_list_is_success_not_failure`,
  `io_failure_reports_schedule_io_failed` (triggered by making `.crabmate` a regular file,
  since a chmod-ed read-only directory is not enforced under root and would be flaky)
  and the retargeted `reminder_requires_title_and_id` / `event_requires_title_start_at_and_id`,
  which now assert `e.code` instead of `contains("title")`. See `docs/工具说明.md` / `docs/en/TOOLS.md`.
- **The four `structured_*` tools merged into a single `structured` with an `action` selector**:
  `structured_validate` / `structured_query` / `structured_diff` / `structured_patch` each carried their own name for what is one document model and
  one set of parsers,
  so the registry spent four slots on four verbs. They are now one tool — `structured` with `action` = `validate` / `query` / `diff` / `patch` —
  following the same multi-action precedent as `git` (10 → 1), `gh_pr`,
  `code_nav` and `reminder` / `event`. **This is a deliberate trade with a visible cost**: `builtin_write_effect_tools` classifies by *tool name*,
  so the whole tool now counts as a write — `action=validate` / `query` / `diff` lose the parallel read-only batch, read-only retry,
  the read-only TTL / duplicate-suppression cache, the L1 read-only positive list, and `Ask`·`Plan` read-only gating,
  and `PlanStepExecutorKind::ReviewReadonly` steps can no longer call them (`PatchWrite` still can). That is the same loss `gh_pr` recorded when it
  merged its write actions; the alternative — action-level read/write classification — would move `is_readonly_tool_for_permission`,
  the derivation source of L1's read-only boundary, a far larger change than the two names it would save. **One field had to be renamed**:
  the patch sub-verb `set` / `remove` used to live in `action`, which the top level now claims,
  so it moves to **`mutation`** (`{"action":"patch","mutation":"remove",…}`);
  omitting it still means `set`. Dispatch lives in a new `src/cm_tools/tools/structured_dispatch.rs`:
  it parses the union struct `StructuredArgs` once (`action` required, unknown keys rejected, `additionalProperties: false`),
  validates the per-action required fields with the pre-merge error texts (`错误：缺少 path` / `错误：缺少 query（…）` / `错误：缺少 path_a`),
  and forwards **only the keys that action understands** — so the union schema stays usable by the model without the downstream `deny_unknown_fields`
  structs rejecting a sibling action's field (`fields_of_other_actions_are_ignored` pins that, "and nothing gets written"
  included). Optional fields are omitted rather than defaulted at the dispatch layer,
  so every existing `serde` default (`has_header` / `summarize` / `dry_run` / `create_missing` / `max_diff_lines`)
  keeps its single definition. **Behavior is otherwise unchanged**: the four implementations,
  their success bodies and their error codes (`structured_io_failed` / `structured_parse_failed` / `structured_diff_path_{a,b}_resolve_failed` /
  `structured_patch_*`) are untouched;
  only the user-visible `structured_patch` prefix in the preview / write / csv-rejection texts became `structured patch`,
  matching the merged summary line (`structured patch: path [set @ /k]`). The four `ToolSpec`s became one,
  the four `Dynamic` summaries became one action-aware `structured` summary, `dev_tag` collapsed to a single `GENERAL` entry,
  and `codebase_semantic_invalidation` / `step_executor_policy` / `tool_retry_policy` now name `structured`. **Breaking**:
  anything pinning `structured_validate` / `structured_query` / `structured_diff` / `structured_patch` in `allowed_tools`,
  role lists or workflow nodes must switch to `structured` + `action`,
  and patch callers must move `action` → `mutation`. The Legacy ratchet baseline is unchanged — all four were already Typed. Pinned by nine new
  `structured_dispatch` tests (missing / unknown `action`, unknown keys, per-action required fields, cross-action field tolerance,
  patch dry-run preview, `mutation=remove` write, csv rejection before forwarding, the action-name list)
  and a rewritten `structured_schema_requires_action_and_exposes_the_union`,
  which asserts `action` is required *and* that the union's properties really reach the JSON. See `docs/工具说明.md` / `docs/en/TOOLS.md`.

- **The five read-only `file_core` tools moved to typed runners, and their argument/path errors carry explicit codes**:
  `read_dir` / `glob_files` / `list_tree` / `read_binary_meta` / `hash_file` signalled failure by writing a `String` whose first line
  `parse_legacy_output` had to classify. Every branch did get a verdict — but from unrelated substrings:
  metadata / open / read failures pass only because their text happens to contain `失败` (`打开文件失败: …`, `读取元数据失败: …`),
  and argument errors survive on the `错误：` prefix — collapsing all of them onto the generic `{tool}_failed` / `external` regardless of the actual
  cause. Two branches were worse than they looked in a subtler way:
  `read_binary_meta` / `hash_file`'s workspace-path failures did route through `tool_user_error_from_workspace_path(e)`,
  whose `prefixed_user_message()` starts with `错误：`,
  so `looks_like_failure` already marked them failed — but every cause (escaping the workspace root, a missing file, an absolute path, an empty path)
  collapsed onto the generic `{tool}_failed` / `external`. (An earlier draft of this entry claimed those branches came back as `ok: true`;
  that was wrong — the `错误` prefix is enough for `looks_like_failure`. The real defect was the loss of cause, not a false success.)
  They now return `Result<String, ToolError>` (per-module `*_try` behind the shared `define_runners_cwd_try!` macro),
  taking the Legacy ratchet baseline **49 → 44** (46 → 41 with `archive-tools`). Tool names, descriptions and parameter schemas are unchanged,
  and **success bodies are byte-identical** — the `crabmate_tool_output` v1 headers of `read_dir` / `list_tree` and `hash_file`'s `digest_hex:` line
  are pinned by existing tests routed through an `out_str(...).expect("expected success")` helper. The failure surface only gains sharper codes,
  all registered in `failure_category_for_error_code`: argument / JSON errors become `invalid_args`, "not a directory / not a file"
  preconditions become **`read_dir_path_not_dir`** / **`glob_files_path_not_dir`** / **`list_tree_path_not_dir`** /
  **`read_binary_meta_path_not_file`** / **`hash_file_path_not_file`** (`invalid_input`),
  the `*_workspace_resolve_failed` / `*_workspace_root_resolve_failed` family reports `workspace` (**now only** when the path escapes the workspace
  root or the root itself cannot be resolved — a missing target is an IO failure; see `workspace_path_tool_error` in `src/cm_tools/tools/file/path.rs`),
  sensitive-path rejection on `read_dir` (`/proc` / `/sys` / `/dev` / `/root` / `/etc`) becomes **`read_dir_sensitive_path`** (`policy_denied`),
  and metadata / open / read plus path-resolution failures become **`read_dir_io_failed`** / **`glob_files_io_failed`** / **`list_tree_io_failed`** /
  **`read_binary_meta_io_failed`** / **`hash_file_io_failed`** (`external`; the last two already existed, the first three are new,
  and all five are listed explicitly in `failure_category_for_error_code` instead of relying on the `ends_with("_failed")` fallback). Message texts are
  unchanged, including the two branches described above;
  the regression pins create a real file in the workspace's parent directory so that `OutsideWorkspaceRoot` (not `PathResolveFailed`)
  is actually exercised,
  and two further cases pin missing targets onto the `*_io_failed` codes. `repo_overview_sweep`'s internal aggregation of `list_tree` / `glob_files`
  keeps its byte-identical contribution by routing through `*_try(..).unwrap_or_else(|e| e.message)` (the error body is the same text the legacy facade
  returned), so the `String` facades (`file::read_dir` / `glob_files` / `list_tree` / `read_binary_meta` / `hash_file`)
  are deleted with no orphaned consumers, and the stray `pub use file::list_tree` re-export in `tools/mod.rs` goes with them. Docs:
  the per-tool `error_code` lists in `docs/工具说明.md` gained the new stable codes, and the stale "SHA-256 / SHA-512 / BLAKE3"
  claim on `hash_file` was corrected to SHA-256 / SHA-512 only (what the implementation actually accepts;
  `read_binary_meta`'s prefix hash is also SHA-256 only).

- **`text_transform` moved to a typed runner, closing three silent-success branches**:
  it signalled failure with `String` bodies whose first line matched none of the keywords `parse_legacy_output` scans for,
  so `text 过长：N 字节，上限 M`, `delimiter 过长：…` / `lines_split 必须提供非空 delimiter`,
  and `切分后段数 N 超过上限 M` all came back **`ok: true`**. It now returns `Result<String, ToolError>` (`run_try`,
  behind a hand-written `runner_text_transform_try` — the args-only macro has no Typed twin),
  taking the Legacy ratchet baseline **51 → 49** (48 → 46 with `archive-tools`) together with `structured_patch` below. Success bodies are unchanged;
  those three branches plus `Base64 解码失败：…` and `URL 解码失败：…` now report `invalid_args`. Two things worth recording:
  a non-UTF-8 Base64 result keeps returning **success** with a hex preview (unchanged — that output *is* the answer),
  and the plan's worry about `urlencoding::decode` returning `Ok` on invalid UTF-8 did **not** hold:
  it already mapped `Err` to `URL 解码失败`. Pinned by `oversized_text_is_invalid_args` / `lines_split_without_delimiter_is_invalid_args`.

- **`structured_patch` moved to a typed runner, the last mutating tool on the legacy surface**:
  two branches were silently `ok: true` — `read_limited`'s errors were forwarded as a bare `e.to_string()` (no `错误：` prefix, no keyword),
  and `parse_patch_query_tokens` reports `query 无效: …` — so a patch against an oversized or unreadable file, or with a malformed path expression,
  came back successful. The whole chain (`run_structured_patch` / `prepare_structured_patch` / `detect_structured_patch_format` /
  `read_limited_json_value` / `apply_patch_mutation` / `finish_structured_patch`) now returns `Result<String, ToolError>`. Codes:
  `invalid_args` for argument / query / revision-guard / csv-tsv / patch-application problems,
  **`structured_io_failed`** (shared with the read-only `structured_*` tools through the same `structured_io_error` helper) +
  **`structured_patch_parse_failed`** on the read side, **`structured_patch_serialize_failed`** for serialization,
  and **`structured_patch_write_failed`** for the atomic-commit path. That last one was *not* silently succeeding — its text contains `失败`,
  so it was already judged failed — but it collapsed onto the generic `structured_patch_failed` / `external`,
  which is exactly the code a caller should be able to act on, so it now reports the specific one. **`dry_run` still defaults to `true`**,
  and the preview / write bodies are byte-identical;
  `read_limited`'s errors keep their text but gain the `错误：` prefix (that prefix is what made them fail at all). Pinned by six existing
  `tests_revision` cases (now routed through a local `run_str`), the new `structured_patch_over_long_query_segment_is_invalid_args`,
  and the legacy-ratchet baseline;
  `file/tests_guards_batch.rs` calls `structured_patch_try(..).expect(..)`. **`structured_patch_write_failed` itself has no test**:
  provoking it needs a read-only parent directory, and `chmod` is not enforced when the suite runs as root (the usual CI-container case),
  so such a test would be flaky rather than reassuring.

- **`markdown_check_links` and the three read-only `structured_*` tools moved to typed runners,
  closing one more silent-success branch plus one defence-in-depth gap**:
  the helpers behind the three `structured_*` tools (`read_limited` / `detect_format` / `parse_to_json`) report failures as `String`,
  and most of those began with `错误：`,
  so `parse_legacy_output` did judge them failed — but `structured_diff`'s `detect_format(path_a, fmt_override)?` propagated a bare
  `无法从扩展名推断格式，请显式传 format…` (no prefix, no keyword)
  and came back `ok: true`. `markdown_check_links`'s `参数 JSON 与 markdown_check_links 形状不一致: …` has the same shape,
  but is **unreachable from the tool surface** — `tool_args_validate` rejects those payloads first against the same `MarkdownCheckLinksArgs`,
  so it can only be hit by the internal caller — making that one a defence-in-depth fix in the `env_var_check` tradition,
  not a daily-path one. They now return `Result<String, ToolError>` (`structured_validate_try` / `structured_query_try` / `structured_diff_try` /
  `markdown_check_links_try`, the last delegating to `markdown_check_links_inner_try`),
  taking the Legacy ratchet baseline **55 → 51** (52 → 48 with `archive-tools`). Tool names, descriptions and schemas are unchanged,
  and **success bodies are byte-identical** — `validate_ok_body_is_verbatim` pins the `校验通过: …\n格式: Json\n` head. The rest of the surface only
  gains sharper codes: argument / extension-detection problems become `invalid_args`, `read_limited` splits between `invalid_args` (`文件过大`)
  and **`structured_io_failed`** while keeping the `错误：…` body prefix, parse failures become **`structured_parse_failed`**,
  and path resolution reports `workspace_resolve_failed` / **`markdown_check_links_workspace_failed`** / **`structured_diff_path_{a,b}_resolve_failed`**
  (the last two keep their original `错误 path_a: …` text,
  which already failed before). `structured_patch` deliberately stays `Legacy` — it writes to disk and belongs with the mutating batch. Two consumers had
  to move with it: `docs_health_sweep` now matches on the `Result`,
  but keeps its own `markdown_links_failed` predicate (`结论: 发现` means *link problems were found*, not *the tool failed*),
  and the six `markdown_links` module tests call `markdown_check_links_try(..).expect(..)`. Pinned by `structured_data`'s
  `validate_missing_path_is_invalid_args` / `validate_ok_body_is_verbatim` / `diff_unknown_extension_is_invalid_args` /
  `query_missing_query_is_invalid_args` / `query_ok_body_is_verbatim`, `markdown_links`'s `missing_workspace_root_reports_workspace_failed`,
  and the legacy-ratchet baseline.

- **`text_diff` / `table_text` moved to typed runners, and their parameter errors stop being reported as success**:
  both signalled failure by writing a `String` whose first line `parse_legacy_output` had to classify — but its keyword table is only `错误` /
  `未知工具` / `参数解析错误` / `执行失败` / `失败` / `超时`, so **every argument-check branch was silently `ok: true`**: `文件过大：N 字节，上限 M`,
  `left 过长` / `right 过长`, `text 过长`, `mode 仅支持 inline 或 paths`, `context_lines 须在 0～20 之间`, `inline 模式需要 left（字符串）`,
  `paths 模式需要 left_path`, `delimiter 仅支持 auto、comma/csv…`, `filter_rows 需要 column`, `aggregate 需要 column/op`,
  `columns 不能为空`. They now return `Result<String, ToolError>` (per-module `run_try` behind the shared `define_runners_cwd_try!` macro),
  taking the Legacy ratchet baseline **54 → 52** (57 → 55 with `archive-tools`). Tool names, descriptions and schemas are unchanged,
  and **success bodies are byte-identical** — `preview_inline_keeps_body_verbatim` pins `table_text`'s `delimiter=…` head. On the failure side the
  previously-broken verdicts become `invalid_args` / `invalid_input`, while the branches that already failed keep their text but sharpen their codes:
  path resolution now reports **`workspace_resolve_failed`** / `workspace` (previously the generic `{tool}_failed` / `external`)
  via `ToolError::path_resolve_failed` — the body still reads `错误：…` because that helper's `prefixed_user_message` is exactly `错误：{user_message}`
  — and metadata / read / open failures become **`text_diff_io_failed`** / **`table_text_io_failed`**,
  with CSV parse errors on **`table_text_parse_failed`**. One branch is deliberately *not* `invalid_args`:
  `aggregate.op`'s value set is enforced by the `TableTextAggregateOp` enum during deserialization,
  so a bad `op` fails as `invalid_args` at the serde layer and never reaches `run_aggregate` (covered by `aggregate_without_op_is_invalid_args` on the
  missing-`op` path instead). The `run` String facades were deleted — no internal consumer was left (the only other reference was a rustdoc link,
  retargeted at `run_try`) — and module tests call `run_try` directly. Two supporting changes came with it:
  `failure_category_for_error_code` now maps the three new codes explicitly instead of relying on the `ends_with("_failed")` fallback,
  and gained a `*_serialize_failed` / `*_internal` arm ordered **before** that fallback so re-deriving a category from the code agrees with
  `ToolError::internal_code`'s `Internal` (`json_format_serialize_failed`, added earlier,
  was misclassified as `external` until now). Pinned by `text_diff`'s `unknown_mode_is_rejected_before_runner` /
  `missing_inline_operand_is_invalid_args`,
  `table_text`'s `missing_source_is_invalid_args` / `aggregate_without_op_is_invalid_args` / `preview_inline_keeps_body_verbatim`,
  `typed_parameter_error_without_keyword_reaches_string_surface_with_code` (the `String` surface the main agent actually reads),
  `typed_ok_body_is_not_stamped_with_a_header`, and the legacy-ratchet baseline.

- **Four `Basic` tools moved to typed runners, so their failures carry explicit error codes**:
  `regex_test` / `date_calc` / `json_format` / `env_var_check` used to signal failure by writing「错误：…」as the first line of a `String`,
  which `parse_legacy_output` then had to infer back into an `ok` flag and an `error_code` — so all four collapsed onto the generic `{tool}_failed`
  with `failure_category = external`. They now return `Result<String, ToolError>` (a `run_try` per module behind a one-line `Typed` runner),
  taking the Legacy ratchet baseline from **58 → 54** (61 → 57 with `archive-tools`). Tool names, descriptions and parameter schemas are **unchanged**,
  and **success** bodies are byte-identical — pinned by `misc_basic_typed_ok_keeps_body_verbatim`,
  which compares `json_format`'s output against the exact pretty-printed text. The failure surface does change, and it is worth reading twice: (1)
  argument and parse errors now report **`invalid_args`** with `failure_category = invalid_input` instead of `{tool}_failed` / `external`,
  and an uncompilable pattern gets its own **`regex_test_invalid_regex`** (same `invalid_input` family as `search_in_files_invalid_regex`),
  registered in `failure_category_for_error_code`; (2)
  `env_var_check`'s `参数 JSON 无效: …` branch was **silently reported as success** — the text matches none of the keywords `parse_legacy_output` scans
  for (`错误` / `失败` / `超时`), so a malformed `names` value came back `ok: true`;
  it now fails as `invalid_args`. That branch is effectively unreachable from the tool surface (`tool_args_validate` rejects the same payloads first,
  against the same `EnvVarCheckArgs`), so it is a defence-in-depth fix rather than a daily-path one. Two consequences worth naming:
  a **serialization** failure in `json_format` (where the `serde_json::Value` has already parsed)
  is now `json_format_serialize_failed` / internal rather than a success body reading「序列化失败」; and because these four echo user text back,
  a **successful** call whose output happens to contain「失败」/「超时」(formatting JSON that contains that word, say)
  now gains a one-line `crabmate_tool_output` header — the same trade-off `read_file` already makes,
  accepted here rather than special-cased. Their four `Legacy` runners and the `run` String facades were **deleted**,
  since no internal consumer was left (`file` tools keep theirs because `create_file` is still called directly);
  module tests go through a local `run_str` helper. Pinned by `misc_basic_typed_error_codes`,
  `misc_basic_typed_failure_reaches_string_surface_with_code` and the legacy-ratchet baseline. No user-facing tool surface changed,
  so `docs/工具说明.md` / `docs/en/TOOLS.md` are untouched.

- **BREAKING: the four read-only code-navigation tools are now one `code_nav` tool with an `action` selector**:
  `find_symbol` / `find_references` / `rust_file_outline` / `call_graph_sketch` were four specs across three modules (`symbol` / `code_nav` /
  `call_graph_sketch`)
  whose parameters repeated `path` / `symbol` / `max_results` / `include_hidden` two to four times each in the always-resend `tools` array. They are
  now one spec (`CodeNavArgs` + `CodeNavAction` = `find_symbol` / `find_references` / `file_outline` / `call_graph_sketch`),
  taking the Legacy ratchet baseline from **61 → 58** (64 → 61 with `archive-tools`)
  and shrinking the `text_code_nav` shard from four descriptions to one. **Unlike `gh_pr` / `reminder`, this merge costs no read-only semantics**:
  every action is read-only, so `code_nav` stays out of `builtin_write_effect_tools()` and keeps the parallel read-only batch, read-only retry,
  `Ask`/`Plan` gating and the read-only TTL cache — `tool_name_implies_readonly_probe` now keys on `code_nav` alone. The four implementations are
  **unchanged**: `code_nav_dispatch` only adapts `action` → the per-action DTO (one extra JSON round-trip on small payloads),
  so the verified search / outline / scoring flows are not rewritten. Required-field rules the union cannot express (`find_symbol` / `find_references`
  want `symbol`, `file_outline` wants `path`, `call_graph_sketch` wants `symbol` or `symbols`) now live in the dispatcher with actionable messages,
  and a call with no `action` at all returns the list of accepted values instead of a bare serde "missing field". Two deliberate schema choices,
  both spelled out in the tool description:
  fields irrelevant to the chosen `action` are **ignored** rather than rejected (unknown keys still fail through `deny_unknown_fields`),
  while the schema ranges themselves keep applying to **every** call regardless of action — `max_results: 0` is rejected even for `file_outline`,
  which never reads it; and `max_results` is declared `1..=300` — the wider of the two former caps — because one `schemars(range)` covers every action;
  `find_symbol` still clamps to 200 inside its own implementation,
  so the only behavior change is that a `max_results` between 201 and 300 is now **accepted and clamped** rather than rejected by schema validation.
  **Breaking**: `allowed_tools` entries, workflow `tool_name`s,
  agent-role lists and saved sessions naming any of the four must switch to `code_nav` + `action`; the built-in `refactor_precheck` template,
  `fixtures/workflows/04_loop_for_each.yaml` (+ `.expected.json`),
  `docs/工作流编写教程.md` and `docs/工作流Markdown作者层设计.md` were updated here. Pinned by `code_nav_schema_requires_action_and_denies_unknown`,
  the retargeted `test_run_tool_code_nav_call_graph_sketch_smoke`, the `refactor_precheck` template assertions (which now also check `action`)
  and the legacy-ratchet baseline. See `docs/工具说明.md` / `docs/en/TOOLS.md`.

- **`get_current_time` / `calc` / `convert_units` removed from the registry**:
  three `ToolCategory::Basic` shims that kept arithmetic,
  time and unit conversion behind their own specs even though each had a better home — `date` is already on the `run_command` allowlist,
  and `python_snippet_run` / `run_command` cover the other two. The Legacy ratchet baseline drops **67 → 64** (64 → 61 without `archive-tools`),
  the `basic_network` shard loses three descriptions, and the `unit-tools` Cargo feature goes with them (`uom` dependency removed;
  `calc.rs` / `time.rs` / `unit_convert.rs` deleted). Two capabilities go with them and are named explicitly rather than glossed over:
  `calc`'s **`bc -l` arbitrary precision** (Python float division truncates differently) and `convert_units`'s **`uom` type safety**,
  including the decimal-vs-binary data distinction (`KB` vs `KiB`)
  — a hand-rolled conversion table gets temperature offsets and prefix chains wrong *silently*,
  since a wrong conversion raises no error. `get_current_time`'s `mode=calendar` month grid has no `run_command` equivalent either (`cal` is not
  allowlisted). Two follow-on consequences: (1) **`builtin_sync_default_inline_tools()` is now empty** — it contained exactly these two tools,
  so by default no `SyncDefault` tool skips `spawn_blocking`; the `tool_registry_sync_default_inline_tools` config key still overrides it; (2)
  `/health` no longer probes `bc` (`dep_bc` gone) and the `bc` install hint left `cli_missing_install_hint_for_base_name`. **Breaking**:
  any `allowed_tools` entry,
  agent-role list or workflow naming the three must drop them. Test fixtures that leaned on them as convenient tool names
  (`dispatch_tool_single_call_when_retry_disabled`, `dispatch_tool_retry_enabled_success_still_single_call`, `try_dispatch_meta_unknown_is_none`,
  `sync_default_inline_tools`, the dev-tag / schema / `known_tool_rejects_wrong_type` asserts, `tests/lib_smoke.rs`)
  were retargeted at `json_format` / `text_transform`,
  and the e2e scenario `orch_single_agent_tool` — which instructed the model to call `get_current_time` — was removed rather than pointed at a
  different tool. See `docs/工具说明.md` / `docs/en/TOOLS.md`.

- **The nine `schedule` tools are now `reminder` + `event`, and both finally count as write-effect tools**:
  `add_reminder` / `list_reminders` / `complete_reminder` / `delete_reminder` / `update_reminder` and `add_event` / `list_events` / `delete_event` /
  `update_event` shared two JSON files (`.crabmate/reminders.json` / `.crabmate/events.json`) and most of their field names,
  yet each carried its own `ToolSpec`. They are now two specs (`ReminderArgs` + `ReminderAction` = `list` / `add` / `update` / `delete` / `complete`;
  `EventArgs` + `EventAction` = `list` / `add` / `update` / `delete`),
  taking the Legacy ratchet baseline from **74 → 67** (71 → 64 without `archive-tools`). The nine existing implementations are **unchanged** — each
  still parses its original per-action DTO and the new dispatchers only adapt `action` → DTO — so the verified read/write flows are not rewritten;
  the cost is one extra JSON round-trip on tiny payloads. Required-field rules that used to live in the DTO alone (`add` needs a non-empty `title` /
  `start_at`; `update` / `delete` / `complete` need `id`) are now enforced in the dispatcher with actionable messages,
  since a union struct cannot express them per action. **These nine were also missing from `builtin_write_effect_tools()`** — a pre-existing defect
  that let `add` / `update` / `delete` / `complete` run as "read-only",
  so they were eligible for the parallel read-only batch and the same-turn dedup cache. `reminder` and `event` are now listed there,
  which means `list` loses its read-only treatment as well (the same trade-off `gh_pr` accepted for `checks`)
  — the alternative was per-action read-only tracking, deliberately **not** introduced. **Breaking**: `allowed_tools` entries, workflow `tool_name`s,
  agent-role lists and saved sessions naming any of the nine old tools must switch to `reminder` / `event` + `action`. Pinned by
  `reminder_action_dispatch_covers_all_five` / `event_action_dispatch_and_required_fields` plus the three pre-existing flow tests. See
  `docs/工具说明.md` / `docs/en/TOOLS.md`.

- **The three read-only background-job tools are now one `background_job` tool with an `action` selector, while `background_job_cancel` keeps its own tool**:
  `background_job_status` / `background_job_list` / `background_job_output` queried the same in-process `ToolJobRegistry` through the same
  `ToolJobsToolHost`,
  so the always-resend `tools` array carried `tool_job_id` / `cursor` / `limit` in three near-duplicate parameter objects. They are now one spec
  (`BackgroundJobArgs` + `BackgroundJobAction` = `status` / `list` / `output`),
  taking the Legacy ratchet baseline from **76 → 74** (73 → 71 without `archive-tools`). `background_job_cancel` is deliberately **not** folded in:
  it mutates job state and therefore sits in `builtin_write_effect_tools()`,
  so merging it would have dragged the three read-only actions out of the parallel read-only batch, read-only retry,
  `Ask`/`Plan` gating and read-only TTL cache — the same cost `gh_pr` accepted for `checks`. The tool-name consequence is handled:
  `builtin_dedup_cache_exempt_tools()` now exempts `background_job` instead of the three old names,
  without which same-turn re-queries would start hitting the read-only dedup cache and return stale job state. Sub-implementations,
  trim-then-reject on an empty `tool_job_id`, the `limit` default/clamp and the host-missing degradation text stay the same,
  with `status` / `output` now sharing one `require_job_id` helper. Two semantic details are worth calling out,
  both now spelled out in the tool description and `docs/工具说明.md`:
  fields irrelevant to the chosen `action` are **ignored** rather than rejected (the union struct keeps `deny_unknown_fields`,
  so unknown keys still fail, but e.g. `cursor` alongside `action=list` no longer errors),
  while `limit` keeps its `schemars(range(1..=100))` and is therefore range-checked for **every** action even though only `list` reads it — passing
  `limit` with `action=status` fails schema validation instead of being silently dropped. **Breaking**: any `allowed_tools` entry, workflow `tool_name`,
  agent-role list or saved session naming `background_job_status` / `background_job_list` / `background_job_output` must become `background_job` +
  `action`; `background_job_cancel` is unchanged. See `docs/工具说明.md` / `docs/en/TOOLS.md`.

- **BREAKING: the eight `rust_analyzer_*` tools are now one `rust_analyzer` tool with an `action` selector**:
  `goto_definition` / `find_references` / `hover` / `document_symbol` / `goto_implementation` / `goto_type_definition` / `document_highlight` /
  `workspace_symbol` were eight `ToolSpec` entries whose only real difference was which `RaLspOp` they handed to the same `lsp_rust_analyzer_request` —
  so the `tools` array resent on **every** turn carried `path` / `line` / `character` / `server_path` / `wait_after_open_ms` up to eight times over.
  They are now one spec (`RustAnalyzerArgs` + `RustAnalyzerAction`),
  taking the registry from **115 → 108** tools and the `cargo_rust` shard from **610 → 376** estimated description tokens;
  the parameters side loses the repeated field declarations as well (five shared fields, previously declared 4–8 times each,
  now appear once). Old tool names are **gone** — a call naming `rust_analyzer_goto_definition` now fails as an unknown tool,
  so saved session replays and client prompts that hard-code them must switch to `{"action":"goto_definition", …}`. Everything else is unchanged:
  `path` / `line` validation still lives in the shared `lsp_rust_analyzer_request`,
  so the missing-`path` and missing-`line` messages stay byte-identical, `document_symbol` / `workspace_symbol` still skip the position fields,
  and a missing or unknown `action` returns an error listing all eight accepted values. The eight near-identical `RustAnalyzer*SummaryArgs` collapsed
  into one `RustAnalyzerSummaryArgs` that switches on `action` for the tool-card line (same wording as before, including the `workspace_symbol` "
  prime <path>" form). Pinned by five tests in `rust_ide::tests` and `rust_analyzer_summary_tests`. See `docs/工具说明.md`.

- **`apply_patch` now previews on request, commits atomically, and never half-applies a multi-file patch**:
  it was the last write tool still doing a bare `std::fs::write` per file — and because it applied hunk by hunk,
  a 5-file patch that failed on the 3rd file had already written the first two (the only signal was a「补丁部分应用」line). It now runs in two phases:
  every hunk is first **planned** (read + `diffy::apply`, nothing written),
  and only if all of them succeed does anything hit disk — a partial failure now leaves the workspace byte-identical. New **`dry_run`** (default
  `false`, because the tool's name is "apply")
  returns the same unified-diff preview the other write tools give. Writes go through `file::write_bytes_with_revision_guard` (tmp → inherit metadata →
  `fsync` → revision check → `rename`),
  and a new optional **`base_revision`** gives single-file patches the same CAS as `modify_file` / `structured_patch` — passing it for a multi-file
  patch is a hard error rather than a silent no-op,
  since one revision cannot express several files' baselines. Deletes honour both knobs too (`dry_run` keeps the file,
  `base_revision` gates the removal). The signature changed from `(args, workspace_root, changelist)` to `(args, &ToolContext)` so the guard can reach
  the turn's revision binding;
  the hunk helpers were folded into `PatchApply` + `PlannedPatch` so no function takes more than 4 parameters. New tests in `patch/tests_write.rs`
  (dry_run keeps bytes, delete not removed, stale revision rejected, multi-file + `base_revision` rejected)
  and the partial-failure test now asserts nothing was written. See `docs/工具说明.md`.
- **Three aggregate quality-check tools removed (`ci_pipeline_local` / `quality_workspace` / `release_ready_check`)**:
  the family existed to chain `cargo fmt` / `clippy` / `test` / frontend lint / ruff / pytest / mypy / `cargo audit` / `cargo deny` / worktree-clean
  into one call with `fail_fast` + `summary_only` + per-section summaries. Two problems decided it: (1)
  **its check set did not match the real gate** — `ci_pipeline_local` advertised "CI critical checks"
  while running none of the `pre-commit` hooks that this repo actually enforces (lizard CCN, fn-param/nloc ratchets, docs link check, typos,
  crate dep policy), so a green run read as "CI passed" while the most common hook rejections were invisible; (2)
  `ci_pipeline_local` and `quality_workspace` were the **same parameter surface** with different defaults (`run_fmt` / `run_cargo_fmt_check`,
  `run_ruff_check` / `run_ruff_check`, …), leaving the model to pick between two indistinguishable tools. Removed together with their implementations:
  `ci_tools.rs` (807 lines), `quality_tools/` (318 lines),
  and `security_tools.rs` (98 lines — `cargo_audit` / `cargo_deny` had no other caller once `release_ready_check` went),
  plus `CiPipelineLocalArgs` / `ReleaseReadyCheckArgs` / `QualityWorkspaceArgs`, three `ToolSpec`s, runners, `dev_tag` arms,
  the `builtin_parallel_sync_denied_exact` entries and the registry/schema test asserts. **Replace with `run_command`**:
  `{"command":"bash","args":["-c","cargo fmt --all --check && cargo clippy --all-targets --all-features -- -D warnings && cargo test"]}` (and
  `... && cargo audit && cargo deny check advisories licenses bans sources && git status --porcelain` before a release). **Lost**:
  `fail_fast` short-circuiting, `summary_only`, per-section `passed`/`failed`/`skipped` tables, and the "skip when no `Cargo.toml`"
  auto-detection — chain with `&&` and read the full output instead. **Breaking**:
  any `allowed_tools` list naming these three must drop them. `docs/工具说明.md` / `docs/en/TOOLS.md` now teach the `run_command` equivalents;
  the design docs keep the historical decisions but mark them as superseded.

- **Read-only Git tools merged into one `git` tool with a required `action` selector**:
  the ten `git_*` tools (`git_status` / `git_diff` / `git_clean_check` / `git_log` / `git_show` / `git_blame` / `git_file_history` / `git_branch_list`
  / `git_remote_status` / `git_remote_list`) are now one **`git`** tool. The always-resend tool-definition prefix drops ten parameter objects to one,
  and ten descriptions (277 tokens combined) to one; nothing else moved — `git::read_ops` still owns each subcommand,
  the new `dispatch` only decides which one to call, and the repository check,
  path safety and error text are unchanged. Each `action` reads only its own field group, so extra fields are ignored rather than rejected;
  `action=diff` keeps the `stat` / `name_only` / `base` it absorbed earlier. **Breaking**: (1) any `allowed_tools` entry,
  workflow `tool_name` or saved session that names a `git_*` tool must become `git` + `action` — the built-in `code_review` template,
  the workflow fixtures (`fixtures/workflows/*`, `examples/workflows/*`) and the `tool_name_implies_readonly_probe` list are updated here; (2)
  read-only probe detection now keys on `git` alone,
  which is safe because every action is read-only (write operations went to `run_command` in §8.5.4). Pinned by three `dispatch` tests (missing /
  unknown action, known actions actually forwarded)
  plus a schema test asserting `action` is required and the union fields survive. See `docs/工具说明.md` / `docs/en/TOOLS.md`.

- **`structured_patch` now commits through the shared write pipeline (optional CAS + atomic replace) and previews a unified diff**:
  it was the only **structured-data** write tool that rewrote a whole file with a bare `fs::write` — no revision check, no temp file,
  and a preview that reported `新文件大小: N 字节` instead of what would change. (`apply_patch` still writes with a bare `fs::write` too,
  but it is a patch-application tool with its own root-checked path resolution and typed errors; its gaps — no `dry_run`,
  no atomic replace — are separate work, not conflated here.)
  It now calls `file::write_bytes_with_revision_guard` (the same entry `modify_file`'s `full` mode uses):
  same-directory temp → inherit owner/permissions/xattrs → `fsync` → revision check → `rename`,
  so a concurrent reader never sees a truncated file and a `nlink > 1` target keeps its inode. New optional **`base_revision`** provides the CAS:
  pass the `revision` from a `read_file` output header and a stale file yields `错误[stale_revision]` with nothing written. It is deliberately **not**
  auto-bound to the turn's `read_file` (unlike line-mode edits) — key-path edits do not drift the way line numbers do,
  so requiring a baseline would break existing callers for no safety gain. Previews (`dry_run` omitted or `true`)
  now return the unified diff (`--- a/<path>` / `+++ b/<path>`, rendered by the same `text_diff::diff_unified` and byte-budgeted)
  instead of a byte count,
  and they honour an explicit `base_revision` too — a stale snapshot fails the preview rather than handing back a diff that looks safe. The diff is
  only built on the preview path, so a write does not pay for rendering it. Note the write still re-serializes the whole document (JSON → pretty,
  TOML/YAML regenerated without comments), which is why a previewed diff often looks like a full re-layout;
  that is now called out in `docs/工具说明.md` together with the advice to prefer `modify_file` / `search_replace` for comment-bearing configs. The
  write path also propagates the typed `错误[...]` codes on its first line instead of wrapping them as `写入失败: {e}`. Pinned by four tests in
  `structured_data_patch/tests_revision.rs`. See `docs/工具说明.md`.

- **`modify_file` guards collapsed into one `guard` object, and its description shrank ~4×**:
  the four flat guard parameters (`expect_content` / `expect_first_line` / `expect_last_line` / `expect_line_content`)
  were defined **twice** — once on `ModifyFileArgs`,
  once again inside `ModifyFileEditArgs` — with eight duplicated doc blocks and the mutual-exclusion rules restated in prose at each site. They are now
  one `WriteGuard { content, first_line, last_line, anchor_line }` reused by both structs (`ModifyFileArgs` 16 → 13 fields, `ModifyFileEditArgs` 9 → 6),
  so each rule lives in one type and one code path. Two layers keep existing calls working:
  `tool_args_validate::uplift_guard_keys` lifts the flat keys into `guard` **before** schema validation (so `deny_unknown_fields` never sees them),
  and `file::write_guard::guard_view` reads `guard` first with the legacy keys as fallback — which is also why history replay and the guard regression
  tests that still pass flat keys stay meaningful. Failure text now names `guard.content` / `guard.first_line` / `guard.last_line` /
  `guard.anchor_line`,
  so a rejection points at a key that actually exists in the schema instead of one the model is no longer told about. The `modify_file` description
  dropped from **1620** to **598** characters by leaving the exclusion matrix, the error-code list and the mode table to `docs/工具说明.md`:
  it is resent on every turn,
  and it alone accounted for 20% of the whole `file_core` spec file. New `file::write_guard` unit tests pin the precedence (guard beats legacy)
  and the legacy fallback. See `docs/工具说明.md`.

- **Preview no longer requires a revision baseline, and `append_file` joined the single write knob**:
  a preview writes nothing,
  so gating it behind `missing_revision_baseline` / `stale_revision` only punished the safe path — with `dry_run` defaulting to `true`, "
  just show me the diff" became "refused to write" for any line-mode call that had not `read_file`'d the target this turn,
  and the error text (「拒绝写入」) described an operation nobody asked for. `modify_file_try` now resolves `dry_run` once, before dispatch,
  and skips only the *turn-binding* baseline check for previews (an explicit `base_revision` still always validates,
  and the write path still verifies right before the rename). Preview tests that had been forced to pass `allow_stale_revision=true` dropped it,
  and `test_write_tools_default_to_preview_without_dry_run` now pins "
  preview works with no baseline". **`append_file` was the last write tool outside the knob** (`#[serde(default)]`,
  so it wrote when `dry_run` was omitted) — the one direction where the new mental model was unsafe: a caller who learned "omit `dry_run` → preview"
  would have silently written. It now defaults to `true` too,
  so all four write tools share one rule. The four scattered `dry_run` reads collapsed into `write_ops::dry_run_arg`,
  so a new dispatch branch cannot re-introduce an old default. `SearchReplaceArgs.confirm` / `StructuredPatchArgs.confirm` are marked deprecated in
  their schema doc. See `docs/工具说明.md`.

- **`modify_file` now defaults to preview (`dry_run=true`), and the three write tools share one write gate**
  — breaking for callers that relied on "omit `dry_run` and it writes". The old state had **two** separate inconsistencies:
  `modify_file` defaulted `dry_run=false` (wrote unless told otherwise) while `search_replace` / `structured_patch` defaulted `true`;
  and those two additionally demanded `confirm=true` on top of `dry_run=false`,
  a second lock that the model always supplied anyway — its only reliable effect was producing "silently didn't write"
  when forgotten (it happened to me mid-session). Now there is one rule: **omit `dry_run` and you get a preview;
  pass `dry_run=false` and it writes.** `confirm` is no longer checked by `search_replace` / `structured_patch` (fields kept so existing calls stay
  valid). Still deliberately kept: `delete_files` / `delete_dir`'s `confirm` (destructive)
  and `modify_file`'s `confirm_full_overwrite` (high-risk shrink). **Migration**:
  add `"dry_run":false` to any `modify_file` call that expects a write — 47 test call sites and 4 default-value read sites updated here. New
  `test_write_tools_default_to_preview_without_dry_run` pins the default;
  `search_replace_try_missing_confirm_is_invalid_input` became `search_replace_try_writes_without_confirm_when_dry_run_false`. See `docs/工具说明.md`.

- **`modify_file` line-mode edits now require a snapshot baseline**:
  previously, if the model had never `read_file`'d the target during the turn **and** passed no `base_revision`,
  `verify_write_revision` returned `Ok(())` — line numbers written from memory (or from an earlier turn) were applied with **no validation at all**,
  the exact failure mode the revision ticket exists to prevent. It now returns **`错误[missing_revision_baseline]`** and refuses to write
  (`NOT_WRITTEN_HINT`), naming three ways forward: `read_file` first, pass the `revision` it returns as `base_revision`,
  or opt out explicitly with `allow_stale_revision=true`. Everything else is unchanged — an explicit `base_revision` still always validates,
  `allow_stale_revision` still only skips the turn binding, and `mode=full/overwrite` (which does not depend on line numbers)
  is still not auto-bound. **Batch `edits` path**: its commit failure was re-wrapped as `写入文件失败: {e}`,
  which pushed `错误[...]` to line 2 and silently dropped the typed code (`parse_legacy_output` only reads the first line)
  — it now returns the body as-is,
  so `stale_revision` / `missing_revision_baseline` survive. Existing tests that exercise replacement / guard / metadata semantics opt out via
  `allow_stale_revision`; `test_line_mode_without_read_baseline_is_rejected_with_code` pins the new rejection. See `docs/工具说明.md`.

- **Repository engineering rules moved into `AGENTS.md`**:
  dropping `.cursor/rules` compatibility also stopped the 14 `.cursor/rules/*.mdc` files from reaching the agent (only the workspace-root `AGENTS.md`
  is injected), which silently retired rules the repo still referenced from its PR template. Their enforceable content — commit/push flow,
  `cargo test` scoping, `unwrap`/`unsafe` rules, secret redaction, security-sensitive surfaces, doc-sync triggers, the chat/SSE two-end checklist,
  tool-registration steps, dependency licensing,
  CLI/TUI/Web sharing — is now one **`AGENTS.md` → Repository engineering rules** section (rendered 28979 chars,
  well under the 48000 cap). The 28 `.mdc` files (14 under `.cursor/rules/` plus the `.trae/rules/` copy) were **deleted** in the same change,
  and ~50 doc/PR references now point at the authoritative section instead — `AGENTS.md` is the single rule source.

- **`AGENTS.md` is now injected from the session workspace root, at runtime**:
  the rule appendix is appended to the first `system` by `context_bootstrap::prompt_compose` (right after the L3 base, before L4/L5)
  instead of being baked into the finalized `system_prompt`. Two consequences — **(1)** the path is the **session workspace root**,
  not the process `cwd`, so switching workspaces on Web now switches the rules (previously `std::env::current_dir()` was read at config load,
  so a pooled-workspace switch silently kept the server's own `AGENTS.md`); **(2)** it is **not** composed once:
  for existing Web conversations the first `system` is recomposed **every turn** (`refresh_existing_turn_system`),
  so editing `AGENTS.md` takes effect on the next turn and invalidates that session's prefix cache (rule freshness chosen over cache hit rate);
  it is also no longer attached to every agent role's system separately — one copy applies to all roles. Absent/empty file or
  `agents_md_enabled = false` appends nothing (same as before),
  while `agents_md_max_chars` must stay within **1024–1000000** (out-of-range values fail startup validation — a `0` does **not** disable it). The
  `GET /status` baseline (`tiktoken_new_session_baseline_by_agent_role`) now goes through the same compose entry,
  so it counts the `AGENTS.md` block instead of silently omitting it. See `docs/配置说明.md` / `docs/design/system_prompt_assembly.md`.

- **First-turn context injection no longer includes the project profile**:
  `build_first_turn_user_context_markdown` (Web `/chat*` and CLI `chat` / `repl` / TUI first turn) now merges only **living docs**,
  **`agent_memory`** and the **dependency brief**;
  the project-profile Markdown is dropped from the injected `user` block. That removes a **full-workspace scan (tokei,
  or the extension walk on default builds)
  plus a `cargo metadata --no-deps` subprocess per new conversation** — both ran unconditionally even though the dependency brief already shells out to
  `cargo metadata` a second time. The profile stays available **on demand**: **`GET /workspace/profile`** (Web sidebar)
  and the **`repo_overview_sweep`** tool (`include_project_profile`, default on)
  still call the same `build_project_profile_markdown` — note the **tool is not gated** by `project_profile_inject_enabled`;
  it keeps its own `include_project_profile` / `project_profile_max_chars` arguments. Config keys are **kept but re-scoped**:
  `project_profile_inject_enabled` is now the **master switch for `GET /workspace/profile`** (empty body when `false`)
  and `project_profile_inject_max_chars` (`0` = disabled) caps that body. **Behavior change**:
  `project_profile_inject_enabled = false` used to leave the sidebar working (it only skipped first-turn injection)
  and now blanks it. `merge_first_turn_injections` lost its `profile_markdown` parameter. See `docs/配置说明.md` / `docs/命令行与路由.md`.

- **`command_max_output_len` default lowered from 512KiB to 64KiB**:
  a single long command (a full `cargo test` log, a `grep -rn` over a large tree)
  could previously dump hundreds of thousands of tokens into the model context in one tool result,
  tripping the compaction threshold and paying for a summary plus re-exploration. **`git diff` / `git diff_base` are unaffected** — they clamp to
  `max(config, GIT_DIFF_MIN_CAP_BYTES)` (512KiB) — so full patches are still delivered; for other long output,
  redirect to a file and read it back by line or anchor. **Background jobs are affected too**:
  `run_command` with `async:true` trims each stream's terminal tail to the output cap,
  so a finished job's captured output now maxes out at 64KiB (live streaming via `GET /tools/jobs/{id}/output` stays bounded by
  `background_job_output_buffer_bytes`, default 256KiB). Raise the key explicitly if a workflow depends on the old ceiling. See `docs/配置说明.md`.

- **`archive-tools` is no longer part of the default `server` build**:
  the three archive model tools (**`archive_pack`** / **`archive_unpack`** / **`archive_list`**)
  now sit behind the opt-in **`archive-tools`** feature (`cargo build --features archive-tools`). This trims the always-resend tool-definition prefix
  by three tools and drops **`tar`** / **`bzip2`** / **`xz2`** from default builds. **`GET /workspace/dir/archive` is unaffected**:
  it only needs the `zip` crate, which moved into the **`web`** feature,
  and `web/workspace/handlers_dir_archive.rs` lost its `cfg(feature = "archive-tools")` gate — the old **501** `WORKSPACE_ARCHIVE_UNAVAILABLE` branch
  is gone, so the Client "save folder" flow keeps working on a default build. **Behavior change**:
  with default features the model can no longer pack/unpack archives through dedicated tools;
  `run_command` already allowlists **`7z`** / **`unrar`** for extraction (`tar` / `zip` CLIs are not allowlisted). See `docs/命令行与路由.md` /
  `docs/en/CLI.md` / `docs/后端核心框架设计.md`.

- **`gh_*` wrappers merged into `gh_pr` / `gh_run`**:
  the seven PR wrappers (`gh_pr_checks` / `gh_pr_create` / `gh_pr_merge` / `gh_pr_review` / `gh_pr_comment` / `gh_pr_edit` / `gh_pr_body_draft`)
  and the two Actions wrappers (`gh_run_rerun` / `gh_run_failure_summary`) are now one tool each,
  selected by **`action`** (`checks` / `create` / `merge` / `review` / `comment` / `edit` / `body_draft`,
  and `rerun` / `failure_summary`). The always-resend tool-definition prefix drops from 12 to 5 GitHub tools,
  removing 7 parameter schemas while keeping every code path: sub-implementations, argv builders,
  validators (`validate_repo` / `validate_pr_title` / `validate_run_id` / …),
  the `--body-file` / `--notes-file` temp-file path and JSON pretty-printing are untouched,
  and the union argument struct is strictly deserialized (`deny_unknown_fields` + enum values) before dispatch,
  so a bad `action` never reaches `gh`. **Breaking**: (1)
  sessions or agent roles pinning `gh_pr_*` / `gh_run_*` in `allowed_tools` must switch to `gh_pr` / `gh_run`; (2)
  `gh_pr` / `gh_run` are classified as write-effect tools **as a whole**, so the read-only actions (`checks`, `body_draft`, `failure_summary`)
  lose read-only status — no read-only TTL cache, no parallel read-only batch, unavailable in `ask` / `plan` modes,
  and (when `tool_call_explain_enabled` is on) they now require `crabmate_explain_why` like any other mutating tool,
  so even a plain `checks` query asks for a justification first. See `docs/工具说明.md` / `docs/en/TOOLS.md`.

### Removed

- **Four more tools removed: `run_lints`, `hash_file`, `chmod_file` and `text_transform`**:
  each had a command-line or in-process substitute the model can reach directly,
  and none carried a semantic the replacement lacks — but every removal trades a little convenience for one fewer name in the registry,
  so the costs are named explicitly. **`run_lints`** aggregated `cargo check` + `cargo clippy` + `npm run lint` + `ruff check` into one call;
  with it go `lint.rs`, `frontend_tools.rs` (its only remaining consumers were `run_lints`),
  `python_tools::ruff_check` / `parse_rel_paths` (same reason), `RunLintsArgs` and the whole `specs/format_lint.inc.rs` shard. Cost:
  a combined lint check is now **three or four `run_command` round-trips** instead of one, and the "no `Cargo.toml` / no `package.json` → skip"
  guards are gone. **`hash_file`** streamed SHA-256 / SHA-512 with an optional `max_bytes` prefix; `sha256sum` / `sha512sum` are now allowlisted,
  so the prefix form is `sha256sum f | cut -c1-16` and the whole-file form is the plain command. Cost: no `digest_hex:` field, no streaming buffer cap,
  and very large files hit `run_command`'s output cap. **`chmod_file`** wrapped `set_permissions` behind `confirm=true`; `chmod` is allowlisted. Cost:
  the `confirm` gate and the octal-mode validation are gone — a malformed mode now fails inside `chmod` rather than before it. **`text_transform`** did
  Base64 / URL encode-decode / short hash / line join-split in memory; `base64` is now allowlisted, `sha256sum` + `cut` covers the short hash,
  `tr` / `paste` cover join-split, and URL encode-decode goes through `python3 -c`. **That last one is the largest convenience loss of the four**:
  percent-encoding has no small CLI equivalent,
  and it is exactly the kind of transform a model performs *unreliably* by hand — expect more `python_snippet_run` use here. Legacy-ratchet baseline
  **29 → 28** (26 → 25 without `archive-tools`); Typed tools 44 → 41. **Breaking**: `allowed_tools`,
  role lists and workflow nodes pinning any of the four must switch to `run_command` (`sha256sum` / `sha512sum` / `chmod` / `base64` allowlisted;
  URL encoding via `python3`). Removed alongside: the three `hash_file_*` error codes,
  `HashFileAlgorithm` / `HashFileArgs` / `ChmodFileArgs` / `TextTransformOp` / `TextTransformHashAlgo` / `TextTransformArgs`, both summary bindings,
  all `dev_tag` mappings,
  `chmod_file` in `registry_policy`'s write-effect list and `hash_file` / `chmod_file` in `codebase_semantic_invalidation`'s path-arg list. The
  `orch_single_agent_tool` e2e scenario — whose prompt told the model to call `text_transform` — was **retargeted at `json_format`** rather than
  deleted, because it exists to prove the tool-call → final-answer loop, not that specific tool. See `docs/工具说明.md` / `docs/en/TOOLS.md`.

- **`rust_compiler_json` removed: its JSON output duplicated `cargo_check`**:
  the tool ran `cargo check --message-format=json`,
  filtered `reason == "compiler-message"` lines and re-rendered each as `[error] E0308 mismatched types` + `message.rendered` + the first 5 spans + the
  first 8 children. Every one of those pieces is something cargo already prints — `rendered` *is* cargo's human-readable block (arrow, snippet, labels)
  and the extra span / child lists restate it — so the net value over the existing typed, read-only `cargo_check` was only "
  number the diagnostics and cap them at `max_diagnostics`". Deleted: the `ToolSpec`, the `cwd_maxlen` runner entry, `RustCompilerJsonArgs`,
  the `dev_tag` tag, the `builtin_parallel_sync_denied_exact` entry (it was already excluded from the parallel read-only batch,
  precisely because it shells out to cargo),
  and the whole `cargo / rustc JSON` section of `rust_ide.rs` (~230 lines incl. `parse_cargo_check_args` / `build_cargo_check_command` /
  `collect_compiler_messages` / `format_compiler_message` and its smoke test). Legacy-ratchet baseline **33 → 32** (30 → 29 without `archive-tools`).
  **No read-only capability is lost** — unlike a downgrade to `run_command`, the replacement `cargo_check` is itself read-only, so the read-only retry,
  `Ask`·`Plan` gating and TTL cache still apply. **Breaking**: anything pinning the name in `allowed_tools`,
  roles or workflows must switch to `cargo_check` (raw JSON: `run_command` + `jq`).

- **`changelog_draft` / `license_notice` tools removed, taking the `release_docs` module with them**:
  both were release-time conveniences with strong command-line substitutes,
  and each carried a legacy `String` runner whose failures `parse_legacy_output` had to infer from text. `changelog_draft` (`git log` → Markdown draft,
  grouped by date / `flat` / `tag_ranges`) is covered by `gh_release_create`'s `auto_notes` (the same "recent tag → HEAD commit list" draft)
  and by `git` / `run_command` with `git log --pretty`; `license_notice` (`cargo metadata` → `crate → license` table)
  is covered for *gating* by `cargo deny check licenses` (already wired in `deny.toml` and CI) and, for the table itself,
  by `run_command` + `cargo metadata --format-version 1 | jq` — a multi-round-trip answer instead of one tool call,
  which is the deliberate trade being made. Deleted: the two `ToolSpec`s in `specs/diagnostics_docs.inc.rs`,
  the two `define_runners_cwd_maxlen!` entries, `ChangelogDraftArgs` / `ChangelogGroupBy` / `LicenseNoticeArgs`, both `dev_tag` tags,
  and the whole `src/cm_tools/tools/release_docs.rs` — its helpers (`is_safe_git_ref` / `run_git_stdout` / `truncate_str` / the changelog and license
  renderers) had no other consumer, so the file went in one piece rather than being left half-dead. `cargo_metadata_command` **stays**:
  the first-turn project profile and dependency brief still use it. Legacy-ratchet baseline **35 → 33** (32 → 30 without `archive-tools`). **Breaking**:
  anything pinning either name in `allowed_tools`, roles or workflows must switch to `run_command` / `gh_release_create`.

- **`/health` no longer probes optional CLIs that only matter once a command runs**:
  `mvn`, `gradle`, `ast-grep`, `podman`, `typos` and `codespell` are gone from the dependency checks,
  so `dep_mvn` / `dep_gradle` / `dep_ast_grep` / `dep_podman` / `dep_typos` / `dep_codespell` no longer appear in `GET /health`,
  can no longer push the report to `degraded`, and no longer land in the `serve` startup summary's 「可选 CLI 未安装」
  group. A missing Maven / Gradle / ast-grep / container / spell CLI only matters at the moment `run_command` actually invokes it,
  which already fails loudly there — pre-checking it just produced startup noise on machines that never touch those stacks. **No capability is lost**:
  all six stay on the embedded `allowed_commands` (`config/tools.toml`), `output_util` keeps their install hints,
  and `docs_health_sweep` still calls `typos` / `codespell` (that step reports `skipped` when the CLI is absent). `dep_check_label` lost its `ast_grep`
  arm together with the probe.

- **`.cursor/rules` compatibility removed; `cursor_rules_*` keys replaced by `agents_md_*`**:
  `cm_config::cursor_rules` (the `*.mdc` reader, `AGENTS.md` merge and 48k-char appendix renderer)
  is deleted. `AGENTS.md` is now the **only** rule source, and the four config keys shrink to two: `cursor_rules_enabled` → `agents_md_enabled`,
  `cursor_rules_max_chars` → `agents_md_max_chars` (same 48000 default, validated to 1024–1000000, out-of-range fails startup);
  `cursor_rules_dir` and `cursor_rules_include_agents_md` are gone (the directory concept no longer exists,
  and `AGENTS.md` is no longer optional-on-top). The env vars follow: `CM_CURSOR_RULES_ENABLED` → `CM_AGENTS_MD_ENABLED`,
  `CM_CURSOR_RULES_MAX_CHARS` → `CM_AGENTS_MD_MAX_CHARS`;
  `CM_CURSOR_RULES_DIR` / `CM_CURSOR_RULES_INCLUDE_AGENTS_MD` are dropped from the tracked-env list in `doctor`. **Breaking**:
  any `.cursor/rules/*.mdc` content must be moved into the workspace root `AGENTS.md` by hand,
  and old keys now fail as unknown keys in `[agent]` (`deny_unknown_fields`). See `docs/配置说明.md` / `docs/en/CONFIGURATION.md`.

- **`format_files` tool removed**
  — its `.rs` branch was broken: it shelled out to `rustfmt` **without `--edition`**,
  and standalone rustfmt does not read `Cargo.toml` (that is `cargo fmt`'s job),
  so it parsed every file as **edition 2015** and failed on any edition-2018+ syntax. On this repo (`edition = "2024"`)
  that meant `format_files` answered `rustfmt 格式化失败，退出码：1` + `error: let chains are only allowed in Rust 2024 or later` for files such as
  `src/cm_tools/tools/format.rs`, **even though `cargo fmt --check` was clean** — the same wrapper worked on 2015-only files and failed on newer ones,
  which read like the file itself was broken. Rather than teach the wrapper to sniff editions per file, the tool is retired:
  formatting now goes through `run_command` (`cargo fmt` for Rust, `ruff format`, `clang-format -i`, `gofmt -w`, `shfmt -w`, `xmllint --format`,
  `sqlfluff format`,
  `prettier --write`). This also drops the extension→formatter router and the batch/partial-failure aggregation. **`prettier` was added to the embedded
  `allowed_commands`** — it was the only one of those formatters missing from the allowlist — so no capability is lost. **Breaking**:
  anything pinning `format_files` in `allowed_tools`, roles or workflows must switch to `run_command`.

### Fixed

- **The `search_replace` tool-card line now spells the tool the way the registry does**:
  `SearchReplaceSummaryArgs::summary_line` hard-coded `search-replace{}: …`,
  while the tool itself is `search_replace` — so every client showed a hyphenated name the tool list never uses
  (`search_replace (preview): a.rs / "foo"`; previously `search-replace (preview): …`). No other summary line spells a tool name with a hyphen:
  the rest either use plain words (`read file:` / `delete directory:` / `chmod:`) or the registry name itself (`terminal_session exec …` / `gh api …`),
  so this was a typo rather than a convention. No protocol change — the field, its type and its semantics are untouched,
  and the client TUI's `-`/`_` normaliser simply becomes a no-op: it can be deleted on its own schedule,
  with no behaviour change either way (nothing in this repo keys on the hyphenated form),
  so no Client-repo change is required to ship this. Pinned by tests in `cm_tools::tools::tests` covering both the preview and the write form.

- **`run_command` tool-card summary no longer degrades to the placeholder for array-shaped commands**:
  `RunCommandSummaryArgs.command` was declared `String`, so a model that wrote the whole command as an array (`{"command":["git","status","-sb"]}`)
  made the struct fail to deserialize — the summary fell back to `tool: run_command`,
  and every client then had to re-parse the argument JSON to recover the command (the Web shell and the TUI each carried their own copy of that
  recovery, which is exactly how the two drifted apart). `command` is now a `serde_json::Value`: a string stays verbatim (it *is* the line to display,
  so quoting it would be wrong), an array becomes one token per element,
  and `args` is appended in both shapes — `{"command":["git"],"args":["status","-sb"]}` renders `git status -sb` as well. An empty command still yields
  `None`,
  leaving the placeholder decision and any last-resort rendering to the client (unchanged). Pinned by three tests in `cm_tools::tools::tests` (array
  command, array plus `args`, empty command).

- **Spurious `run_command` failures on multi-line invocations**:
  the tool echoes the raw argv after `命令：`, so a multi-line argument (`git commit -m "…" -m "…"`)
  makes that echo span dozens of lines. `strip_leading_command_invocation_line` drops only up to the first newline, so the "first line"
  used for status was really **message body**: `parse_exit_code` missed `退出码：0`, the parser fell back to the `失败` / `超时` keyword heuristic,
  and reported `ok=false` with `exit_code=null` **even though the command had exited 0** (seen on `git commit` whose body contained 「失败」). The exit
  code is now also read by scanning the header region up to the first `标准输出：` / `标准错误：` marker,
  so multi-line echoes still yield the real code; the scan only trusts outputs carrying those markers,
  so an `退出码：N` inside another tool's payload (e.g. a file returned by `read_file`)
  is never mistaken for status. Non-zero exits still fail. The parser moved to `cm_tools::tool_result::run_command` — `tool_result/mod.rs` had been
  sitting exactly at the 920-line cap, so any further edit there was blocked.

### Security

- **`AGENTS.md` symlink escape blocked**:
  that file's content is injected into `system` and sent to the model, so a workspace symlink pointing at an arbitrary local file (e.g. `/etc/passwd`)
  would have pulled it into the conversation. The loader now canonicalizes the path and **ignores** the file when it resolves outside the workspace
  root; symlinks pointing inside the workspace still work. Unix-only. See `docs/配置说明.md`.

- **Cleared the three RustSec vulnerabilities flagged by `cargo audit`**:
  bumped three transitive TLS crates to their fixed patch releases — **`rustls-webpki`** `0.103.15` → `0.103.16` (**RUSTSEC-2026-0382**,
  certificate verification may accept distrusted intermediates), **`webpki-roots`** `1.0.6` → `1.0.10` (**RUSTSEC-2026-0381**)
  and **`webpki-root-certs`** `1.0.6` → `1.0.10` (**RUSTSEC-2026-0383**)
  — the latter two because their bundled root sets still trusted distrusted emSign intermediates. All three live in the existing `rustls 0.23` graph,
  so this is a lockfile-only patch-level bump: no source,
  wire-protocol or config change. The five remaining `cargo audit` entries are upstream-blocked **`unmaintained`** warnings (`paste`, `term_size`,
  `zbus_names`, `zvariant`, `zvariant_derive`), which `cargo audit` reports as non-fatal and which stay documented as transitive.

## [0.7.0] - 2026-10-18

**crates.io** release of the single crate **`crabmate`** (default feature **`server`**; Client pins **`protocol`**). Install:
  **`cargo install crabmate`**. Git tag **`v0.7.0`** matches this package. SSE wire protocol stays **v2**. Cut as a **minor** per
  [`docs/design/client_contract_versioning.md`](docs/design/client_contract_versioning.md) §2.2 (at **`0.y.z`** a minor may denote a breaking change):
  this release is dominated by **tool-surface consolidation** — dozens of thin CLI wrappers are removed and replaced by generic **`run_command`** (the default
  allowlist is expanded accordingly), so read the **BREAKING** entries below before upgrading. Additive highlights: **`serve --yes`**,
  background-job monitoring tools, **`GET /tools/plugins/{file}`**, context-archive retention keys, and **`GET /conversation/messages?include_archive=true`**.

### Added

- **`serve --yes` to bypass the command allowlist**:
  a new `serve` flag replaces `allowed_commands` with the allow-all sentinel **`["*"]`**,
  so **`run_command`** (and `terminal_session` first-frame `exec`)
  no longer validates the command name and runs any program. The sentinel is honored at the single host-side gate (`resolve_run_command_exec_path`),
  the approval layer (`cmd_missing_from_allowlist`, shell-wrap approval), and the peripheral consumers (`gh_allowed`, `error_output_playbook`,
  plugin/dynamic-tool validation, `doctor`),
  and is preserved across `POST /config/reload`. It is equivalent to **`CM_ALLOWED_COMMANDS=*`** and is intended **only** for fully trusted or
  already-isolated (container / dedicated host) environments;
  it does **not** disable workspace-external path approval or argument-safety checks. See `docs/命令行与路由.md` / `docs/工具说明.md` /
  `docs/配置说明.md`.

- **Background-job monitoring tools**:
  added two model-facing tools for the background tool-job lifecycle (design doc `docs/design/background_tool_jobs_contract.md` §9).
  **`background_job_output`** (read-only) incrementally pulls a job's output (`tail -f` semantics)
  via `tool_job_id` + optional `cursor` (the previous `next_cursor`), returning stdout/stderr deltas plus `next_cursor` and `eof`;
  it reuses the existing `ToolJobRegistry::poll_output` and is exempt from the same-turn read-only dedup cache (its output changes within a turn).
  **`background_job_cancel`** cancels a job (`queued` → `cancelled`, `running` sets the cancel flag, already-`cancelled` is idempotent success,
  other terminal states cannot be cancelled); it reuses `ToolJobRegistry::cancel`, is **termination** (not execution launch)
  so it does not violate the ADR's "no new execution-launching tool group" constraint,
  and is registered in `write_effect_tools` for auditing. Both are injected through `ToolJobsToolHost` (no allowlist approval). See `docs/工具说明.md`
  / `docs/en/TOOLS.md`.

- **`GET /tools/plugins/{file}` endpoint**:
  read-only single-file detail for a workspace dynamic tool definition (`<workspace>/plugins/{file}`),
  returning `file` / `name` / `description` / `valid` / `error` / `command_allowed` / `parameters` / `args` / `pass_args_json`. `{file}` must match
  `[A-Za-z0-9_-]+.json` (otherwise **400** `INVALID_PLUGIN_DEFINITION`);
  an unset workspace or a missing file returns **404** `PLUGIN_NOT_FOUND`. Closes the read-only tail of the tool-management API (design doc
  `docs/design/tool_management_api.md` §3.4). See `docs/命令行契约.md` / `docs/命令行与路由.md`.

- **Context-archive retention configuration**:
  two new `[agent]` keys make the cross-turn original-text archive (design doc `docs/design/context_window_compaction.md` §3.8 / §4.2)
  tunable. **`context_archive_max_rows_per_conversation`** (`CM_CONTEXT_ARCHIVE_MAX_ROWS_PER_CONVERSATION`, default **`256`**, `0` = unbounded)
  caps the per-conversation archived-prefix rows and drives the SQLite `prune` cascade;
  reclaiming an old prefix makes branch points older than the retained window fail to re-expand (the branch API returns an explicit error).
  **`context_archive_codec_min_bytes`** (`CM_CONTEXT_ARCHIVE_CODEC_MIN_BYTES`, default **`4096`**)
  is the archive-body codec threshold (below it `identity`,
  otherwise `gzip`). Both are hot-reloadable and validated (`0..=10_000_000` / `0..=4_194_304`). See `docs/配置说明.md` §会话持久与保留策略.

- **`/btw` LLM-summary toggle**:
  one new `[agent]` key, **`context_btw_summary_enabled`** (`CM_CONTEXT_BTW_SUMMARY_ENABLED`, default **`false`**),
  gates whether the off-the-record **`/btw`** side-question path (design doc `docs/design/context_window_compaction.md` §3.10 / §5.3.6)
  may make **one** optional LLM summary attempt while doing its read-only dry-run compaction. It is **off by default** so the default btw path stays
  purely local (no extra model call, no cost/latency);
  when enabled it follows the **same** summary-trigger rules as the main turn but still **never** persists (`/btw` never writes canonical, archive,
  or artifacts regardless). Hot-reloadable;
  the summary-only-optional behavior is also asserted by the regression `btw_readonly_summary_flag_defaults_off`. See `docs/配置说明.md` /
  `docs/en/CONFIGURATION.md`.

- **`GET /conversation/messages` can now include the archived original text**:
  a new optional query parameter **`include_archive`** (boolean, default **`false`**)
  makes the response carry an additional optional **`archive`** array with the conversation's already-archived (moved-out-of-canonical)
  original messages when set to `true` (design doc `docs/design/context_window_compaction.md` §5.3.4 C2). The field is omitted when empty
  (`skip_serializing_if`),
  so the default response body is byte-for-byte the same as before and old Clients are unaffected. Only the SQLite backend persists an archive (the
  memory backend returns an empty `archive`);
  `archive` rows share the same `WebClientSnapshotMessage` shape as `messages`. The OpenAPI snapshot (`docs/openapi.json`)
  and `docs/命令行与路由.md` are updated.

### Changed

- **Cancelled turns now persist their produced content**:
  when a Web stream turn is stopped (**`POST /chat/stream/{job_id}/cancel`**,
  or the SSE receiver drops while a cooperative cancel is pending — `cancelled_by_signal`),
  the partial output already produced in that turn (assistant text, `tool_calls`, completed `tool` results)
  is now **best-effort persisted** to the conversation store instead of being discarded, so the **next** turn's model context includes "
  what I already produced before the user interrupted". Two previously-leaking branches are covered:
  the `Ok` path (the agent had already merged the partial assistant and committed the derived view,
  but `stream_job_outcome_after_agent_turn` did `let _ = commit`)
  and the `Err`/`UserCancelled` path (the failed turn never wrote back). The interrupted path writes back **append-only** — no compaction, no archive,
  no `ConversationTurnGroup` derived view (`ModelContextView::append_current_turn_to`)
  — and completes a half-finished tool batch (`assistant(tool_calls=[A,B]) + tool(A)`)
  with placeholder `tool` messages so the persisted sequence stays legal (otherwise the next request would be rejected with an upstream **400**).
  Persistence reuses the existing CAS (`save_conversation_messages_if_revision`; `Conflict` is logged only),
  is skipped when the turn produced no visible assistant output,
  and **does not** change the SSE terminal semantics — the cancel path still emits only **`STREAM_CANCELLED`** with no `conversation_saved` / state
  snapshot / `stream_draining` and no long-term-memory async indexing. See `docs/SSE协议.md` / `docs/en/SSE_PROTOCOL.md` /
  `docs/design/context_window_compaction.md`.

- **Persist-time injection stripping now also drops execution-constraint ephemeral system messages**:
  the pre-persist / pre-structural-commit sanitize chain (design doc `docs/design/context_window_compaction.md` §3.7.1)
  is extracted into a single named helper **`strip_persist_injections`** (`src/chat_job_queue/stream_finish.rs`)
  and gains a fourth step — `retain(!is_execution_constraint_ephemeral_system)` — so any execution-constraint **system** injection that survives
  `outer_loop`'s per-turn `retain` is now **explicitly** removed before persistence instead of relying on that implicit side effect. **Behavior
  change**: previously such residue would have been persisted into `canonical`;
  the chain still **keeps** the baseline summary (`CRABMATE_CONTEXT_SUMMARY_NAME`)
  and the first-turn workspace profile (`CRABMATE_FIRST_TURN_WORKSPACE_CONTEXT_NAME`).
- **Raised the embedded default output/context budget for the shipped DeepSeek default**:
  `config/default_config.toml` now ships **`max_tokens = 16384`** (was **4096**) and **`llm_context_tokens = 262144`** (was **65536**, i.e. 256k),
  matching the real `deepseek-v4-flash` gateway (≈1M-token window, 384k max output, thinking on by default) instead of the old conservative "64k"
  placeholder. The higher completion cap reduces `finish_reason=length` truncation (reasoning tokens count toward the completion budget);
  the larger window stops the final-request token budgeter from over-trimming input,
  while `reserved_output_tokens = min(max_tokens, window - 256)` still keeps requests from exceeding the window. Both keys stay within their validated
  ranges (256–32768 / 0–10,000,000)
  and remain overridable via `config.toml` / `CM_MAX_TOKENS` / `CM_LLM_CONTEXT_TOKENS`. See `docs/配置说明.md` §上下文窗口.

- **Outer-loop recovery for truncated turns that also call tools**:
  when a turn is flagged truncated (upstream `finish_reason == "length"`, or the stream is cut off before `[DONE]`)
  **and** the same model response also carries `tool_calls`,
  the turn takes the `ProceedToExecuteTools` path and previously skipped the stop-turn continuation nudge. The outer loop now injects the same bounded
  continuation feedback **after the tools run** (still ≤2 per turn, shared with the stop-turn path) and forces the next iteration,
  so such turns resume instead of stalling as if complete. Pairs with the `stream_ended.reason="truncated"` terminal state;
  `SSE_PROTOCOL_VERSION` is unchanged (additive soft value). See `docs/design/run_loop_state_ownership.md` /
  `docs/design/client_contract_versioning.md`.

- **Background jobs now enabled by default**:
  **`[tool_registry] background_jobs_enabled`** (`config/tools.toml`) now defaults to **`true`** (was **`false`**),
  so **`run_command`** (and any tool in **`background_job_async_tools`**)
  can be launched with **`async: true`** out of the box. The model must still pass **`async: true`** explicitly — synchronous behavior is unchanged —
  and the async path still **rejects interactive approval** (the command must already be allowlisted or `AllowAlways`),
  so this does not widen the approval surface. The default **`background_job_async_tools`** stays **`["run_command"]`**. See
  `docs/design/background_tool_jobs_contract.md` §6 / `docs/配置说明.md`.

- **`run_command` allowlist expanded**:
  added 21 common developer CLIs to the default **`allowed_commands`** (`config/tools.toml`)
  so they can be driven through generic **`run_command`** instead of only via their dedicated tools — language toolchains **`npx`**, **`tsc`**,
  **`go`**, **`gofmt`**, **`golangci-lint`**, **`ruff`**, **`mypy`**, **`uv`**, **`rustfmt`**, **`clang-format`**, **`shfmt`**, **`xmllint`**,
  **`sqlfluff`**, **`pg_format`**; archives **`7z`**, **`unrar`**; system/package queries **`dpkg-query`**, **`rpm`**, **`ss`**, **`lsof`**,
  **`bc`**. This closes the previous gap where several built-in tools spawned these CLIs internally while `run_command` rejected them,
  and fixes the docs that already claimed **`npx`** / **`tsc`** were allowlisted. See `docs/配置说明.md` / `docs/en/CONFIGURATION.md`.

### Removed

- **BREAKING (tools)**:
  removed the orphaned **JVM implementation** (`jvm_tools`) and the **`quality_workspace` JVM flags** — **`run_maven_compile`**, **`run_maven_test`**,
  **`run_gradle_compile`**, **`run_gradle_test`** — together with the `QualityStep::{MavenCompile,MavenTest,GradleCompile,GradleTest}` variants,
  the `MavenCompileArgs` / `MavenTestArgs` / `GradleTasksArgs` schemas and their two schema tests,
  and the `maven_` / `gradle_` parallel-batch prefixes. Since the four `maven_*` / `gradle_*` `ToolSpec`s had already been removed (track A),
  `quality_workspace` was the only caller;
  drive Maven/Gradle through generic **`run_command`** (`mvn` / `gradle` are allowlisted). **`QualityWorkspaceArgs` keeps `deny_unknown_fields`**,
  so callers still sending the four flags now get a shape error instead of a silent ignore. The `mvn` allowlist entry, `/health` **`dep_mvn`**,
  install hints and `mvn` command recognition are independent and retained. See `docs/工具说明.md` / `docs/en/TOOLS.md`.

- **BREAKING (tools)**:
  removed **four spell/AST thin CLI wrappers** — **`typos_check`**, **`codespell_check`**, **`ast_grep_run`**,
  **`ast_grep_rewrite`** — together with their `ToolSpec` (`specs/docs_health.inc.rs`, renamed from `quality_ast.inc.rs`,
  now keeps only `docs_health_sweep`), runner registrations, summary bindings (`AstGrepRunSummaryArgs` / `AstGrepRewriteSummaryArgs`),
  typed argument schemas (`AstGrepRunArgs` / `AstGrepRewriteArgs`), the whole ast-grep implementation,
  and the `dev_tag` / write-effect / parallel-prefix / semantic-invalidation / retry-policy / schema-test references. Their CLIs are now on the default
  **`run_command`** allowlist (`config/tools.toml`, **123 → 126**): **`typos`**, **`codespell`**, **`ast-grep`**,
  so drive them through generic **`run_command`** (e.g. `{"command":"typos","args":["docs"]}`, `{"command":"codespell","args":["src"]}`,
  `{"command":"ast-grep","args":["run","--pattern","$A","--lang","rust"]}`). **`sg` is deliberately not allowlisted** (the system `/usr/bin/sg` is a
  switch-group utility, not ast-grep). **Behavior note**: these were **read-only** tools, so the downgrade **loses** read-only retry,
  `SessionMode::Ask`/`Plan` read-only gating and the read-only TTL cache (`run_command` is a write-effect tool);
  the spell wrappers also lose their path-safety / existence checks,
  and **`ast_grep_rewrite` loses its write-disk `confirm` gate** (`ast-grep run --rewrite` now needs an explicit `--update-all`,
  with no approval prompt). The `spell_tools::typos_check` / `codespell_check` **function bodies and `TyposCheckArgs` / `CodespellCheckArgs` are kept**
  (not dead code) because **`docs_health_sweep`** still calls them directly;
  the module was renamed `spell_astgrep_tools.rs` → `spell_tools.rs`. First on-the-record "expand the allowlist, then collapse" (track C)
  slice — design docs `docs/design/tool_thin_wrapper_candidates.md` §3.2 / §4 / §5 and `docs/design/tool_calling_evolution.md` §8.5.3 / §8.5.5. See
  `docs/工具说明.md` / `docs/en/TOOLS.md`.
- **BREAKING (tools)**:
  removed **five low-value thin/low-frequency built-in tools** — **`todo_scan`**, **`extract_in_file`**, **`file_exists`**,
  **`symlink_info`** and **`format_check_file`** — together with their `ToolSpec`, runner registrations,
  summary bindings (`ExtractInFileSummaryArgs` / `FileExistsSummaryArgs` / `SymlinkInfoSummaryArgs` / `FormatCheckFileSummaryArgs`),
  typed argument schemas (`TodoScanArgs` / `ExtractInFileArgs` + `ExtractInFileMode` / `FileExistsArgs` + `FileExistsKind` / `SymlinkInfoArgs` /
  `FormatOnePathArgs`), implementations (`todo_scan.rs` / `file/extract.rs` / `file/symlink.rs` / `file/rust_brace_scan.rs` deleted wholesale;
  `file/inspect.rs::file_exists` and `format.rs::run_check` removed)
  and the corresponding `dev_tag` / policy-list / schema-test / docs references. Replacements: `file_exists` → `run_command` (`stat`);
  `symlink_info` → `run_command` (`readlink` / `realpath` / `stat`); `extract_in_file` / `todo_scan` → **`search_in_files`** (or `run_command grep`);
  `format_check_file` → `run_command` with the formatter's check flag (e.g. `clang-format --dry-run --Werror`, `cargo fmt --check`). **Behavior note**:
  `file_exists` / `symlink_info` / `format_check_file` were read-only tools, so their replacements lose read-only retry,
  `Ask`/`Plan` read-only gating and the read-only TTL cache (`run_command` is write-effect);
  `format_files` is **kept** (including its internal `run_formatter(..., check_only)` path). Design doc `docs/design/tool_thin_wrapper_candidates.md`
  §3.2 / §3.3 / §5. See `docs/工具说明.md` / `docs/en/TOOLS.md`.
- **BREAKING (tools)**:
  removed the six dedicated source-analysis tools — **`shellcheck_check`**, **`cppcheck_analyze`**, **`semgrep_scan`**, **`hadolint_check`**,
  **`bandit_scan`**, **`lizard_complexity`** — together with their `ToolSpec`, dispatch,
  implementation modules and typed argument schemas. Their underlying CLIs (**`shellcheck`**, **`cppcheck`**, **`semgrep`**, **`hadolint`**,
  **`bandit`**, **`lizard`**) are now on the default **`run_command`** allowlist (`config/tools.toml`) and are driven through generic **`run_command`**;
  missing-CLI install hints are still surfaced by **`error_output_playbook`**. `/health` no longer probes them,
  so the **`dep_shellcheck`** / **`dep_cppcheck`** / **`dep_semgrep`** / **`dep_hadolint`** / **`dep_bandit`** / **`dep_lizard`** checks are gone (see
  `docs/工具说明.md` / `docs/en/TOOLS.md`).
- **BREAKING (tools)**:
  removed **17 write-side Git tools** — **`git_stage_files`**, **`git_commit`**, **`git_checkout`**, **`git_branch_create`**, **`git_branch_delete`**,
  **`git_push`**, **`git_merge`**, **`git_rebase`**, **`git_stash`**, **`git_tag`**, **`git_reset`**, **`git_cherry_pick`**, **`git_revert`**,
  **`git_clone`**, **`git_remote_set_url`**, **`git_apply`**,
  **`git_fetch`** — together with their `ToolSpec` / runner / typed-argument-schema / `write_effect` registrations (design doc
  `docs/design/tool_calling_evolution.md` §8.5.4 track B). **`git`** is on the default **`run_command`** allowlist,
  so drive these through generic **`run_command`** (e.g. `{"command":"git","args":["commit","-am","…"]}`);
  capabilities are loss-free. The **read-only** Git tools are kept (`git_status` / `git_diff` / `git_log` / `git_show` / `git_blame` /
  `git_file_history` / `git_branch_list` / `git_remote_status` / `git_remote_list` / `git_clean_check`)
  — they retain the read-only semantics that `run_command` lacks (parallel read-only batch, read-only retry, `Ask`/`Plan` gating,
  TTL cache). The former `git_diff_stat` / `git_diff_names` / `git_diff_base` are **merged into `git_diff`** via new optional `stat` / `name_only` /
  `base` fields. See `docs/工具说明.md` / `docs/en/TOOLS.md`.
- **BREAKING (tools)**:
  removed **14 low-frequency thin CLI wrappers** — JVM/container **`maven_compile`**, **`maven_test`**, **`gradle_compile`**, **`gradle_test`**,
  **`docker_build`**, **`docker_compose_ps`**, **`podman_images`** and Node/frontend **`npm_install`**, **`npm_run`**, **`npx_run`**, **`tsc_check`**,
  **`frontend_lint`**, **`frontend_build`**,
  **`frontend_test`** — together with their `ToolSpec` + runner registrations (design doc `docs/design/tool_calling_evolution.md` §8.5.4 track A).
  Their CLIs (**`mvn`** / **`gradle`** / **`docker`** / **`podman`** / **`npm`** / **`npx`** / **`tsc`**)
  are already on the default **`run_command`** allowlist,
  so drive them through generic **`run_command`** instead. The underlying implementation functions are **kept** (not dead code)
  because `quality_workspace` / `ci_pipeline_local` / `run_lints` still call them directly via their flags (`run_maven_*` / `run_gradle_*` /
  `run_docker_compose_ps` / `run_podman_images` / `run_frontend_lint` / `run_frontend_build`);
  the `npm_run` test-result-cache path is removed along with it. See `docs/工具说明.md` / `docs/en/TOOLS.md`.
- **BREAKING (tools)**:
  removed the thin CLI wrapper **`cargo_clean`** — together with its `ToolSpec`, runner registration,
  `cargo_clean_try` implementation and `CargoCleanArgs` typed schema. **`cargo`** is on the default **`run_command`** allowlist,
  so drive it through generic **`run_command`** (e.g. `{"command":"cargo","args":["clean","--dry-run"]}`). **Behavior note**:
  the former `dry_run`-defaults-to-**`true`** safety default is gone — pass **`--dry-run`** explicitly to preview only;
  the `package` / `release` / `doc` knobs remain reachable as raw argv. This loses **no** read-only semantics (both `cargo_clean` and `run_command` are
  write-effect tools,
  so `Ask`/`Plan` gating and semantic-index invalidation are unchanged). First pilot of the thin-CLI-wrapper consolidation — design doc
  `docs/design/tool_thin_wrapper_candidates.md` §3.1.1. See `docs/工具说明.md` / `docs/en/TOOLS.md`.
- **BREAKING (tools)**:
  removed three thin CLI wrappers with built-in safety gates — **`cargo_fix`**,
  **`go_mod_tidy`** and **`python_install_editable`** — together with their `ToolSpec`, runner registrations,
  implementations and typed argument schemas (`cargo_fix_try` / `CargoFixArgs`; `go_mod_tidy` / `GoModTidyArgs`;
  `python_install_editable` / `PythonInstallEditableArgs` + `PythonInstallBackend` + `summary_python_install_editable`). Their CLIs (**`cargo`** /
  **`go`** / **`uv`** / **`python3`**) are already on the default **`run_command`** allowlist,
  so drive them through generic **`run_command`** (e.g. `{"command":"cargo","args":["fix","--all-targets"]}`, `{"command":"go","args":["mod","tidy"]}`,
  `{"command":"uv","args":["pip","install","-e","."]}`). **Behavior note**:
  the former `confirm=true` gates plus the `Cargo.toml` / `go.mod` / `pyproject.toml`·`setup.py` existence pre-checks are gone. These gates were
  **not** a hard security boundary — `run_command` triggers approval only when a command is **not** allowlisted and has no sub-command-level policy,
  so `run_command cargo fix` could already bypass them. This loses **no** read-only semantics (all three are write-effect tools,
  so `Ask`/`Plan` gating and semantic-index invalidation are unchanged). Design doc `docs/design/tool_thin_wrapper_candidates.md` §3.1.2. See
  `docs/工具说明.md` / `docs/en/TOOLS.md`.
- **BREAKING (tools)**:
  removed **seven low-frequency read-only `cargo_*` thin CLI wrappers** — **`cargo_metadata`**, **`cargo_tree`**, **`cargo_doc`**, **`cargo_outdated`**,
  **`cargo_machete`**, **`cargo_udeps`**, **`cargo_publish_dry_run`** — together with their `ToolSpec`, runner registrations,
  implementations (`cargo_metadata_try` / `cargo_tree_try` / `cargo_doc_try` / `cargo_outdated_try` / `cargo_machete_try` / `cargo_udeps_try` /
  `cargo_publish_dry_run_try`) and typed argument schemas. **`cargo`** is on the default **`run_command`** allowlist,
  so drive them through generic **`run_command`** (e.g. `{"command":"cargo","args":["tree","--depth","2"]}`,
  `{"command":"cargo","args":["metadata","--format-version","1"]}`). **Behavior note**:
  unlike the earlier write-side slices these were **read-only** tools, so the downgrade **loses** read-only retry,
  `SessionMode::Ask`/`Plan` read-only gating and the read-only TTL cache (`run_command` is a write-effect tool);
  the parallel read-only batch never applied here (the `cargo_` prefix is already excluded by `builtin_parallel_sync_prefix_hit`). The internal shared
  helper `cm_tools::cargo_metadata_command` is **kept** (used by `project_profile` / `release_docs` / dependency-brief bootstrap). `/health` no longer
  probes **`cargo-machete`** / **`cargo-udeps`**, so the **`dep_cargo_machete`** / **`dep_cargo_udeps`** checks are gone. First slice (Slice A)
  of the `cargo_*` metadata/audit family — design doc `docs/design/tool_thin_wrapper_candidates.md` §3.2. See `docs/工具说明.md` / `docs/en/TOOLS.md`.
- **BREAKING (tools)**:
  removed **four `cargo_*` quality/test/audit thin CLI wrappers** — **`cargo_fmt_check`**, **`cargo_nextest`**, **`cargo_audit`**,
  **`cargo_deny`** — together with their `ToolSpec`, runner registrations,
  implementations (`cargo_fmt_check_tool` / `cargo_nextest_try` / `cargo_audit` / `cargo_deny`)
  and typed argument schemas (`CargoNextestArgs` / `CargoAuditArgs` / `CargoDenyArgs`). **`cargo`** is on the default **`run_command`** allowlist,
  so drive them through generic **`run_command`** (e.g. `{"command":"cargo","args":["fmt","--check"]}`,
  `{"command":"cargo","args":["deny","check","advisories","licenses","bans","sources","--all-features"]}`). **Behavior note**:
  these were **read-only** tools, so the downgrade **loses** read-only retry,
  `SessionMode::Ask`/`Plan` read-only gating and the read-only TTL cache. The internal implementation functions are **kept** (not dead code)
  because the aggregators still call them directly — `ci_tools::cargo_fmt_check_tool` / `cargo_tools::cargo_fmt_check` (via `quality_workspace` and
  `ci_pipeline_local`) and `security_tools::cargo_audit` / `cargo_deny` (via `ci_pipeline_local` / `release_ready_check`);
  the `quality_workspace` `run_cargo_fmt_check` flag is unchanged. The built-in workflow template **`rust_ci_light`** now expands its `rust_ci_fmt`
  node to **`run_command`** (`cargo fmt --check`), with fixtures/examples updated. Second slice (Slice B)
  of the `cargo_*` metadata/audit family — design doc `docs/design/tool_thin_wrapper_candidates.md` §3.2. See `docs/工具说明.md` / `docs/en/TOOLS.md` /
  `docs/工作流编写教程.md`.
- **BREAKING (tools)**:
  removed **ten read-only GitHub CLI thin wrappers** — **`gh_pr_list`**, **`gh_pr_view`**, **`gh_pr_diff`**, **`gh_issue_list`**, **`gh_issue_view`**,
  **`gh_run_list`**, **`gh_run_view`**, **`gh_release_list`**, **`gh_release_view`**, **`gh_search`** — together with their `ToolSpec`,
  runner registrations, implementations (`github_cli/pr_issue.rs` / `github_cli/run_release_search.rs` deleted wholesale;
  `gh_run_list` / `gh_pr_diff_argv` in `github_cli/pr_workflow.rs`), typed argument schemas (`*Args`)
  and the now-unused `GhPrState` / `GhIssueState` / `GhSearchScope` enums;
  the `github_cli/common.rs` helpers/constants that only served them were pruned,
  and their still-valid unit tests were migrated into `common.rs` / `pr_workflow.rs`. **`gh`** is on the default **`run_command`** allowlist,
  so drive them through generic **`run_command`** (e.g. `{"command":"gh","args":["pr","list","--json","number,title"]}`). **Behavior note**:
  like the other read-only slices this downgrade **loses** read-only retry,
  `SessionMode::Ask`/`Plan` read-only gating and the read-only TTL cache (`run_command` is a write-effect tool);
  the parallel read-only batch never applied here (the `gh_` prefix is already excluded by `builtin_parallel_sync_prefix_hit`). The remaining **12**
  `gh_*` tools are **kept**: read-side value-add **`gh_pr_checks`** / **`gh_run_failure_summary`**;
  write-side **`gh_pr_create`** / **`gh_pr_merge`** / **`gh_pr_review`** / **`gh_pr_comment`** / **`gh_pr_edit`** / **`gh_issue_create`** /
  **`gh_run_rerun`** / **`gh_release_create`** (typed params / file-based body matter, and `run_command` has no stdin channel);
  and §3.3 **`gh_pr_body_draft`** / **`gh_api`**. Read-only pure thin-wrapper slice of the `gh_*` family — design doc
  `docs/design/tool_thin_wrapper_candidates.md` §3.2 / §4. See `docs/工具说明.md` / `docs/en/TOOLS.md`.
- **BREAKING (tools)**:
  removed the **five read-only Go thin CLI wrappers** — **`go_build`**, **`go_test`**, **`go_vet`**, **`go_fmt_check`**,
  **`golangci_lint`** — together with their `ToolSpec`, runner registrations, implementation module (`go_tools.rs` deleted wholesale)
  and typed argument schemas (`GoBuildArgs` / `GoTestArgs` / `GoVetArgs` / `GoFmtCheckArgs` / `GolangciLintArgs`);
  the `go.inc.rs` / `golangci.inc.rs` spec files and the `SPECS_GO` / `SPECS_GOLANGCI` aggregations were removed too. **`go`** / **`gofmt`** /
  **`golangci-lint`** are on the default **`run_command`** allowlist,
  so drive them through generic **`run_command`** (e.g. `{"command":"go","args":["build","./..."]}`, `{"command":"go","args":["test","./..."]}`,
  `{"command":"gofmt","args":["-l","."]}`, `{"command":"golangci-lint","args":["run"]}`)
  — the arg-safety check accepts `./...` because `arg_has_parent_dir_ref` only rejects `..`. **Behavior note**: these were **read-only** tools,
  so the downgrade **loses** read-only retry,
  `SessionMode::Ask`/`Plan` read-only gating and the read-only TTL cache (`run_command` is a write-effect tool);
  the parallel read-only batch never applied here (the `go_` prefix is already excluded by `builtin_parallel_sync_prefix_hit`), and the former "
  skip when `go.mod` is absent"
  guard is gone. The Go family has **no** background-job assembly coupling. Whole-family slice of the Go/Python group — design doc
  `docs/design/tool_thin_wrapper_candidates.md` §3.2 / §4. See `docs/工具说明.md` / `docs/en/TOOLS.md`.
- **BREAKING (tools)**:
  removed **four read-only Python thin CLI wrappers** — **`ruff_check`**, **`mypy_check`**, **`uv_sync`**,
  **`uv_run`** — together with their `ToolSpec` (in `specs/frontend_python.inc.rs`), runner registrations,
  typed argument schemas (`RuffCheckArgs` / `MypyCheckArgs` / `UvSyncArgs` / `UvRunArgs`) and the `uv_run` summary binding (`UvRunSummaryArgs`);
  **`ruff`** / **`mypy`** / **`uv`** are on the default **`run_command`** allowlist,
  so drive them through generic **`run_command`** (e.g. `{"command":"ruff","args":["check","."]}`, `{"command":"mypy","args":["src"]}`,
  `{"command":"uv","args":["sync"]}`, `{"command":"uv","args":["run","pytest","-q"]}`). **Behavior note**: these were **read-only** tools,
  so the downgrade **loses** read-only retry,
  `SessionMode::Ask`/`Plan` read-only gating and the read-only TTL cache (`run_command` is a write-effect tool);
  the parallel read-only batch never applied here (the `ruff_` / `mypy_` / `uv_` prefixes are already excluded by `builtin_parallel_sync_prefix_hit`).
  The `python_tools::ruff_check` / `mypy_check` **function bodies are kept** (not dead code)
  because `ci_tools` / `quality_tools` / `run_lints` still call them via their `run_ruff_check` / mypy flags;
  `uv_sync` / `uv_run` had no internal reuse, so they were deleted wholesale (with the `MAX_UV_RUN_*` constants,
  `collect_uv_run_argv` / `is_safe_uv_run_arg` helpers and their tests). **`pytest_run` is kept** (background-job assembly). Python slice of the
  Go/Python group — design doc `docs/design/tool_thin_wrapper_candidates.md` §3.2 / §4. See `docs/工具说明.md` / `docs/en/TOOLS.md`.
- **BREAKING (tools)**:
  removed the read-only **`pre_commit_run`** thin CLI wrapper — together with its `ToolSpec` (in `specs/quality_ast.inc.rs`), runner registration,
  implementation module (`precommit_tools.rs` deleted wholesale,
  including `has_precommit_config` / `parse_pre_commit_json` / `validate_pre_commit_hook_id` / `apply_pre_commit_cli_flags` / `is_safe_hook_id` /
  `parse_files_array` and their tests), typed argument schema (`PreCommitRunArgs`) and the summary binding (`PreCommitRunSummaryArgs`);
  **`pre-commit`** is on the default **`run_command`** allowlist,
  so drive it through generic **`run_command`** (e.g. `{"command":"pre-commit","args":["run","--all-files"]}`,
  `{"command":"pre-commit","args":["run","<hook>","--files","<path>"]}`). **Behavior note**: this was a **read-only** tool,
  so the downgrade **loses** read-only retry,
  `SessionMode::Ask`/`Plan` read-only gating and the read-only TTL cache (`run_command` is a write-effect tool);
  the parallel read-only batch never applied here (the `pre_commit` prefix is already excluded by `builtin_parallel_sync_prefix_hit`), and the former "
  skip when `.pre-commit-config.yaml` / `.yml` is absent" guard is gone. The implementation file had **no** internal reuse by any aggregator,
  so it was deleted wholesale. Quality slice of the Go/Python group — design doc `docs/design/tool_thin_wrapper_candidates.md` §3.2 / §4. See
  `docs/工具说明.md` / `docs/en/TOOLS.md`.

### Fixed
- **A cancelled turn can no longer poison the next request with an incomplete `tool_calls` batch**:
  when a Web stream turn is stopped while the model is still streaming a tool call,
  the persisted history could end with `assistant(tool_calls=…)` whose `arguments` were truncated and which had no `tool` response. Every later turn
  then failed upstream with **400** (`An assistant message with 'tool_calls' must be followed by tool messages responding to each 'tool_call_id'`),
  so the conversation appeared to ignore "continue". Two layers now prevent it: (1) the cancel persistence path (`save_cancelled_turn_best_effort`)
  runs the same repair as the `Err`/`UserCancelled` path before writing — dropping calls that were never executed and whose `arguments` are not valid
  JSON, then filling placeholder `tool` messages for any remaining unanswered calls; (2)
  outbound request assembly (`conversation_messages_to_vendor_body` / `normalize_stripped_messages_for_vendor_body`)
  self-heals **existing** dirty histories by inserting the missing `tool` messages (logged as a warning),
  so already-affected conversations recover without manual database edits. Calls that do have a `tool` response keep their call/response pairing and
  their invalid `arguments` are still normalized to `{}` by the existing sanitizer.

## [0.6.0] - 2026-09-30

**crates.io** release of the single crate **`crabmate`** (default feature **`server`**; Client pins **`protocol`**). Install:
  **`cargo install crabmate`**. Git tag **`v0.6.0`** matches this package. SSE wire protocol stays **v2**. Cut as a **minor** per
  [`docs/design/client_contract_versioning.md`](docs/design/client_contract_versioning.md) §2.2 (at **`0.y.z`** a minor may denote a breaking change):
  this release removes several legacy config / CLI / HTTP compatibility surfaces — TOML **`[agent] mcp_command`** / **`CM_MCP_COMMAND`**,
  the plaintext-secret file migration, the retired **`client_llm`** / **`executor_llm`** slots in **`GET /user-data/secrets/status`**,
  **`final_plan_semantic_check_accept_legacy_text`**, the flat CLI flag compatibility layer,
  and **`config --dry-run`** — so read the **BREAKING** entries below before upgrading. Additive endpoints (**`/btw`**, **`DELETE /conversation/{id}`**)
  and the new soft config keys are backward-compatible.

### Added

- **`docs/openapi.json` snapshot**:
  committed OpenAPI 3.0.3 snapshot of `build_openapi_spec()` with a lock-step unit test (`openapi_docs_snapshot_matches_spec`);
  regenerate after route/contract changes or version bumps via
  `CRABMATE_BLESS=1 cargo test --lib web::openapi::tests::openapi_docs_snapshot_matches_spec` — same maintenance model as `man/crabmate.1`. Import into
  Swagger Editor / VS Code OpenAPI extensions / Postman for browsing or multi-language client generation;
  `GET /openapi.json` remains the live source of truth.
- **`DELETE /conversation/{conversation_id}`**:
  deletes one server-side persisted conversation record. **Idempotent** — **204** whether the row exists, is missing, or has already expired;
  an empty / over-long / illegal-character `conversation_id` returns **400** `INVALID_CONVERSATION_ID` (same `normalize_client_conversation_id` rules
  as `POST /conversation`). Deleting mid-turn is safe:
  the in-flight turn's next save hits the existing optimistic-concurrency path and fails with **`CONVERSATION_CONFLICT`** instead of resurrecting the
  row. The Client sidebar index is *not* cascaded — Clients keep maintaining their own `sessions` rows. Works for both backends (memory and SQLite)
  and is documented in `docs/openapi.json`, `docs/命令行与路由.md` / `docs/en/CLI.md`, and `docs/design/conversation_management_api.md`.
- **Conversation retention config keys**:
  TOML **`[agent] conversation_store_ttl_secs`** (default **`86400`**, env **`CM_CONVERSATION_STORE_TTL_SECS`**)
  and **`conversation_store_max_entries`** (default **`512`**, env **`CM_CONVERSATION_STORE_MAX_ENTRIES`**). `0` means "never expire" / "unlimited"
  respectively, so the previous hard-coded behavior can be restored by setting both to `0`. Applies to both the memory and SQLite backends;
  pruning runs after each successful save and from an hourly background task (plus once at `serve` startup),
  so an idle SQLite process no longer accumulates rows forever. Both keys are **hot-reloadable** via `POST /config/reload`;
  lowering the cap does not delete existing rows on the spot but takes effect on the next save / prune. See `docs/配置说明.md` /
  `docs/en/CONFIGURATION.md`.
- **`/btw` side-question built-in command**:
  `POST /chat` and `POST /chat/stream` now recognize **`/btw <问题>`** — a short-circuited *off-the-record* side question that answers **with the
  current conversation context but is never persisted** (the Q&A neither lands in `conversations.db` nor grows the session context)
  and is sent to the model with **no tools** (`tools: []` / `tool_choice: "none"`). It reuses the normal turn's message assembly (system / workspace
  profile / history) on a read-only clone, expands **`@` / `file:///` workspace file references** exactly like a normal turn (with a "
  select a workspace first" guard),
  shares the **`chat_queue_max_concurrent`** limit through the same queue semaphore and **fails fast with 503 `QUEUE_FULL`** when that limit is
  saturated (no indefinite wait), forwards attached **`image_urls`** and clarification answers,
  and prefixes the reply with a「旁路提问 · 未写入会话历史」
  marker. The model-facing hint is **prepended** so a question that itself starts with `/<skill-id>` is not misread as a forced-skill invocation.
  **`/btw` is unsupported on `POST /chat/async`** (returns **400** `ASYNC_BUILTIN_UNSUPPORTED`, same as `/skills`),
  and `btw` is added to the reserved slash-head list so Clients render it as a command rather than a skill chip. See `docs/命令行与路由.md` /
  `docs/en/CLI.md`.

### Changed

- **BREAKING**:
  Removed the legacy MCP config key — TOML **`[agent] mcp_command`** and env var **`CM_MCP_COMMAND`** — together with the one-shot TOML→user-data
  import (`maybe_import_legacy_toml_mcp`)
  and the **`toml_legacy_imported`** marker field in **`$XDG_DATA_HOME/crabmate/mcp_servers.json`**. MCP servers are configured **only** in that
  user-data file (via the Web UI / `PUT /user-data/mcp-servers`); leftover `toml_legacy_imported` keys on disk are ignored,
  while an old `config.toml` still carrying `[agent] mcp_command` is **rejected under `deny_unknown_fields`** — remove the key,
  otherwise the whole config fails to load (startup and hot reload alike).
- **BREAKING**:
  The system keyring is now the **only** source for persisted secrets. The legacy plaintext-file migration is removed: the server no longer reads,
  migrates, or deletes **`$XDG_DATA_HOME/crabmate/secrets/<account>`** files,
  and the **`secrets/`** subdirectory is no longer created under the user-data root. MCP server deletion now only clears the keyring entry (no on-disk
  prune). Any leftover plaintext files are ignored — re-enter the Web API Bearer / MCP Bearer via `crabmate web-bearer set` or the Web settings if a
  secret was never migrated.
- **BREAKING**:
  `GET /user-data/secrets/status` no longer returns the retired **`client_llm` / `executor_llm`** slots (they were always `{ "set": false }`
  compatibility fields since the model-key authority moved to the Client request body);
  the payload is now just **`{ "web_api_bearer": … }`**. Readings through `SecretsStatusResponse` / OpenAPI (`docs/openapi.json`) are updated;
  `crabmate doctor` and `crabmate web-bearer` already only consumed `web_api_bearer`.
- **BREAKING**:
  Removed TOML key **`final_plan_semantic_check_accept_legacy_text`**, env var **`CM_FINAL_PLAN_SEMANTIC_CHECK_ACCEPT_LEGACY_TEXT`**,
  and the **`final_plan_semantic_check_accept_legacy_text`** field in the **`GET /status`** payload. The side-check model now accepts **JSON only**;
  a plain-text `CONSISTENT` / `INCONSISTENT` reply fails open as consistent (previously it was only parsed when the flag was `true`). Old `config.toml`
  files carrying the key are rejected under `[agent]` (`deny_unknown_fields`) — remove it.
- **BREAKING**:
  Removed the flat CLI flag compatibility layer. Legacy argv without a subcommand (`--serve`, bare `--dry-run`, `--benchmark` / `--batch` / `--resume`,
  …) is **no longer** rewritten into `serve` / `config` / `bench`; clap now reports a missing subcommand,
  so write the subcommand explicitly. The only remaining argv normalization is the `help` subcommand (`help` → root `--help`,
  `help <subcommand>` → that subcommand's `--help`), implemented in `src/cm_config/cli/help_argv.rs` (`normalize_help_argv`)
  with contract fixture `tests/fixtures/cli/help_normalize.json`. `config --dry-run` (subcommand option) was still accepted then;
  it is removed in the **Removed** entry below.
- **Internal dedup (no behavior change)**:
  the duplicated JSON-path resolver was merged into a single implementation at `cm_workflow::resolve_json_path` (used by both workflow `run_if` /
  `for_each` and plan-step acceptance); `cm_agent::acceptance` no longer defines or re-exports its own copy.
- **Internal typed turn-budget denial (no behavior change)**:
  `TurnBudgetCounter::deny_llm_call_if_exhausted` now returns the structured `TurnBudgetDeny` (`WallClock` / `LlmCalls` / `Tokens`)
  instead of a user-facing `String`, so call sites branch on the variant rather than sniffing Chinese substrings;
  the dead `is_turn_budget_limit_user_message` helper is gone. User-visible SSE text and codes are byte-identical (wall clock still maps to
  `TIME_LIMIT_EXHAUSTED` in the outer loop,
  the retry gate still flattens to `LlmCompleteError::Other`). None of this is part of the semver promise surface:
  `cm_agent` is `#[doc(hidden)]` and the `TurnBudgetDeny` re-export is additive.
- **Internal dead-symbol cleanup (no behavior change)**:
  removed three dead internal symbols with **zero consumers anywhere** (this repo plus the `client` / `crabmate-client-s3` / `crabmate-client-cratesio`
  checkouts), none of which is part of the semver promise surface in `docs/design/crates_io_single_package.md` §2.4. (1)
  the `CrabmateRegistryToolDispatch` alias (`pub use CrabmateParallelToolDispatch as …` in `agent_turn::host::execute::tool_execution_host`)
  and its `agent::agent_turn` re-export — reachable as `pub(crate)` only, so never externally addressable; (2)
  `cm_llm::vendor::llm_vendor_adapter_for_model` together with its `pub use` in `cm_llm` (a `#[doc(hidden)]` module)
  and the `llm` composition-surface alias — the `server` promise covers the `llm` module's *existence*, not its members,
  and no Client enables `server` (`default-features = false, features = ["protocol"]` in all three Client checkouts); (3)
  the write-only private field `ReplayEntry::fingerprint` — its source of truth, the `pub RecordedResponse::fingerprint` in the on-disk snapshot schema,
  is untouched, so recording/replay JSON stays byte-identical. Conversely `cm_sse_protocol::sse::line` is **deliberately kept**:
  `pub` inside the `protocol` promise surface yet with no production consumer, it is the reserved "single Rust-side implementation"
  alignment anchor — now annotated as such in the module docs, `docs/SSE协议.md` / `docs/en/SSE_PROTOCOL.md`,
  and the two `api-sse-chat-protocol` rule files (whose stale `src/sse/line.rs` path is corrected).
- **Internal outer-loop driver consolidation (no behavior change)**:
  `OuterLoopDriver::phase_transition_allowed` no longer accepts a blanket "any phase → `IterationEnter`" edge;
  it now enumerates the only two back-edges the production loop can take (`ReflectDecided` and `ToolsExecute`,
  both when the iteration ends in `ContinueNextIteration`),
  so an accidental mid-iteration reset fails loudly in debug. The stateless forwarder `OuterLoopDriver::decide_post_tools_exit` is gone — both call
  sites (root `agent_turn::turn_loop::outer_loop` and the phase golden driver)
  call `reduce_outer_loop_post_tools_exit` directly. The phase golden fixture gains a `ToolsExecute → IterationEnter` row and two new `#[should_panic]`
  unit tests pin the rejected transitions. Phase traces, SSE output and user-visible behavior are unchanged; `cm_agent` is `#[doc(hidden)]`,
  so none of this is part of the semver promise surface.
- Bump **`worbrow`** to **0.2.4**. Upstream moved its static-SERP HTML GET from `reqwest` to blocking `ureq` (run on the Tokio blocking pool)
  behind the same `search` entry point, so CrabMate's `web_search` code, config keys and SSE output are unchanged;
  CLI/MCP **`--proxy`** still applies to that path and `HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY` / `NO_PROXY` are now honored by ureq itself.

### Removed

- **BREAKING (CLI)**:
  the no-op **`config --dry-run`** option is gone. **`config`** now takes no options (it always runs a config self-check and exits)
  and **`config --dry-run`** is rejected by clap;
  `cargo run -- config` output is unchanged. `src/cm_config/cli/definitions.rs` drops the `ConfigCmd` struct for a unit `Config` variant;
  **`ParsedCliArgs::dry_run`** (which drives `cli_run::run_dry_run`) keeps the same meaning.

### Fixed

- **Assistant prose keeps its paragraph blank lines in `display_content`**:
  the un-fenced prose dedup step `dedupe_adjacent_non_empty_trimmed_lines` (`cm_agent::text_sanitize`)
  used to **discard every blank line** and re-join the surviving non-empty lines with a single `\n`,
  so paragraph breaks written by the model disappeared from the assistant `display_content` served by `GET /conversation/messages`. Clients hydrate
  that field verbatim,
  so the chat area and session export showed run-together paragraphs even though the streaming deltas — and the persisted raw `content` in
  `conversations.db` — still carried the blank lines. Blank lines are now emitted as-is;
  the step still only removes **adjacent** non-empty lines whose trimmed text is identical (the occasional model repeat before a fence). Conversations
  stored before this fix keep the compressed text until they are re-hydrated or re-sent.

## [0.5.2] - 2026-09-07

**crates.io** release of the single crate **`crabmate`** (default feature **`server`**; Client pins **`protocol`**). Install:
  **`cargo install crabmate`**. Git tag **`v0.5.2`** matches this package. SSE wire protocol stays **v2**;
  all additions below are purely additive public protocol face (new exported types, wire JSON unchanged)
  — released as patch + notes per [`docs/design/client_contract_versioning.md`](docs/design/client_contract_versioning.md) §2.2; existing Clients keep working.

### Added

- **Public workspace HTTP DTOs**:
  the full `/workspace*` JSON contract (`WorkspaceSetBody` / `WorkspacePickResponse` / `WorkspaceEntry` / `WorkspaceResponse` /
  `WorkspaceProjectsListResponse`, file/dir/clone/search/changelog bodies — 27 types)
  moved from the server-gated `cm_web_host` into the public `cm_api_contract::workspace` module (protocol face); the original path now re-exports it,
  so `cm_web_host` / `web` call sites are unchanged and wire JSON is identical. OpenAPI's hand-written `WorkspaceSetBody` component now documents the
  previously missing `project` key.
- **Public sessions list-row projection**:
  `cm_api_contract::SessionListRow` (thin subset of the `GET/PUT /user-data/workspaces/current/sessions` row — `id` required;
  `title` / `updated_at` / `pinned` / `starred` / `server_conversation_id` / `server_revision` / `workspace_root` lenient defaults)
  plus `SessionListRow::parse_rows(&Value)` (non-array → empty,
  rows without `id` skipped). The server keeps storing client-authored rows opaquely (unknown fields like `messages` are tolerated,
  wire JSON unchanged); OpenAPI now `$ref`s the row component from `WebSessionsFile` / `PutWebSessionsBody`.
- **Public `command_approval` AG-UI parse type**:
  `cm_sse_protocol::CommandApprovalData` (camelCase keys matching the wire JSON 1:1) is now exported for Clients,
  with `From<&CommandApprovalBody>` bridging the snake-face protocol type. `ag_ui_convert` now builds the CUSTOM `command_approval` `data` through this
  type instead of a hand-written `json!` — wire shape unchanged (absent `allowlistKey` still serializes as `null`, key kept,
  not omitted). Documented the `data` fields in `docs/SSE协议.md` / `docs/en/SSE_PROTOCOL.md`.
- **Public `/health` contract view**:
  `GET /health` responses serialize through the `cm_api_contract` view layer (`HealthReportView` / `HealthCheckItemView`),
  registered in OpenAPI `components` with the `/health` response `$ref`-linked. Wire JSON is unchanged; `checks` keys (`dep_*` etc.)
  stay dynamic — the view intentionally omits `deny_unknown_fields` so older Clients keep deserializing when new check keys appear.

### Fixed

- **wasm32 protocol-only build**:
  `cargo check --target wasm32-unknown-unknown --no-default-features --features protocol` now compiles;
  `getrandom` enables its `wasm_js` feature on that target (previously failed because the unconditional dependency lacked it — the contract gate step
  silently skipped when the wasm32 target was absent).

### Security

- **Dependency hygiene**:
  targeted `cargo update` clearing 8 `cargo audit` warnings — unsound `event-listener` (RUSTSEC-2026-0221) / `rand` 0.8 & 0.9 (RUSTSEC-2026-0097),
  removed unmaintained+yanked `core2` (RUSTSEC-2026-0105),
  and de-yanked `chacha20` / `der` / `spin`. Remaining `paste` / `term_size` unmaintained warnings are transitive and upstream-blocked.

## [0.5.1] - 2026-09-02

**crates.io** release of the single crate **`crabmate`** (default feature **`server`**; Client pins **`protocol`**). Install:
  **`cargo install crabmate`**. Git tag **`v0.5.1`** matches this package. SSE wire protocol stays **v2**;
  all HTTP/contract additions below are backward-compatible (new endpoint + soft config, no schema/tool-contract change).

### Added

- **Transparent tool-failure retry**
  (`[tool_registry] tool_retry_*`, **off by default**): readonly,
  approval-free tools retry transient failures (`timeout` / `http_timeout` / `rate_limited` / `http_network_error`)
  at the dispatch layer with exponential backoff (`min(backoff*2^(n-1), 5000)`)
  and user-cancel awareness. Intermediate failures are **not** written to model context;
  only the final result is returned. `codebase_semantic_search` is hard-excluded (its `rebuild_index` writes workspace SQLite);
  `http_fetch` URLs that would require approval and external-path `read_dir` calls are skipped to avoid re-prompting.
- **Background tool job live output streaming**:
  `run_command` background jobs (`async:true`) expose **`GET /tools/jobs/{id}/output?cursor=`** incremental polling (`tail -f`):
  per-job bounded ring buffer (`seq`-monotonic items with `stdout`/`stderr`, `cursor` / `truncated` / `eof`),
  output not truncated by `command_max_output_len` during streaming, terminal tail trimmed to the output cap,
  ownership check identical to the status endpoint. New config `background_job_output_buffer_bytes` (default `262144`). Requires a matching
  **crabmate-client** build to show live output in the job bubble (old client ignores it; old `serve` falls back to status-only polling).

### Changed

- (none yet)

### Fixed

- **Explicit network-tool error codes**:
  `http_fetch` / `http_request` failures now carry first-line markers (`错误[code]：`) classified precisely — `http_timeout` (retryable),
  `http_network_error`, `http_body_read_error` — and `get_weather` / `web_search` map API failures to `weather_api_error` / `web_search_api_error`,
  instead of the coarse `*_failed` heuristic.

## [0.5.0] - 2026-08-24

**crates.io** release of the single crate **`crabmate`** (default feature **`server`**; Client pins **`protocol`**). Install:
  **`cargo install crabmate`**. Git tag **`v0.5.0`** matches this package. Follows GitHub pre-releases **`v0.5.0-alpha.0`** … **`v0.5.0-alpha.3`**.

SSE wire protocol stays **v2**; background-job fields on AG-UI `TOOL_CALL_RESULT` are soft (old clients ignore them). Chat image embeds,
  **Save to this device**, directory zip, in-tree file rename, and **Stop** (stream cancel) need a matching **crabmate-client** build;
  the model is prompted to write `![alt](relative.png)` rather than copying files onto `CM_WEB_STATIC_DIR`.

### Added

- **Model-context replay artifacts**:
  `GET /conversation/messages.context_artifacts` optionally exposes persisted summary and canonical-range recipes while chat rows remain unchanged.

- Conversation **`layout`**: optional metadata on **`GET /conversation/messages`**; persist on save;
  dual-read fingerprint (row count / kind order / `projection_hash`). Official Web dual-read must **not** stamp live stream keys (`turn-commentary-*` /
  `turn-final-answer`) onto GET-hydrated history.
- Timeline sidecars for context injection and trim events.

- **`GET /workspace/file/download`**:
  raw bytes of any workspace file (`path` query, **16 MiB**,
  `application/octet-stream`). Client **Save to this device** (PDF/binary). `GET /workspace/file/raw` stays image-only.
- **`GET /workspace/dir/archive`**: zip a workspace directory (`path` query or workspace root; **16 MiB** uncompressed, **256** files; no symlink follow).
- **`POST /workspace/file/move`**:
  rename/move a regular file (`from`/`to`, optional `overwrite` / `conversation_id`); **204**; records session changelist like `move_file`.
- **`POST /chat/stream/{job_id}/cancel`**:
  cooperative cancel for an in-flight SSE turn (`job_id` = `x-stream-job-id`). Also cancels that turn’s background `run_command` jobs. Aborting the SSE
  connection alone does **not** cancel (so `stream_resume` still works). Missing/finished job → **410** `STREAM_JOB_GONE` (same code as
  `stream_resume`).
- **`GET /workspace/file/raw`**:
  serve workspace **png/jpg/jpeg/webp/gif** bytes (relative `path`, 8 MiB cap, same auth as other protected APIs)
  so Client chat can show `![alt](relative.png)` without copying files onto `/uploads`.
- **`PUT /workspace/file/raw`**:
  write **raw bytes** into the workspace (`path` query, optional `create_only` / `update_only`; **16 MiB** cap,
  same as JSON `POST /workspace/file`). HTTP body limit on this route is **16 MiB** (not the ~220 MiB protected-API default). **204** on success. Used
  by Client OS-file drop (text and binary). `GET` on this path remains image-only. Path segments `.` / `..` are rejected;
  names like `foo..bar.bin` are allowed.
- System prompt + successful tool-result hint: embed those images with `![alt](relative.png)` in the final reply;
  do not tell users to copy files onto `CM_WEB_STATIC_DIR`.
- Outbound `chat/completions`:
  session still stores **`/uploads/<file>`**. Files live next to the session SQLite (**`.crabmate/chat_uploads/`** beside **`conversations.db`**),
  not the current `POST /workspace` root. Text models drop `image_url` parts;
  vision models inline JPEG/PNG/GIF/WebP as **`data:`**. Workspace **`@rel.png` / `file:///rel.png`** skip text expansion and are inlined from that
  turn’s working directory. **`GET /uploads/{filename}`** uses the same auth as other protected APIs;
  cleanup skips files still referenced in the conversation store.
- **Background tool jobs**:
  `run_command` can start **`async`** jobs;
  poll/cancel via **`GET /tools/jobs/{id}`** and **`POST /tools/jobs/{id}/cancel`**. AG-UI v2 forwards job metadata on **`TOOL_CALL_RESULT`**.
- **`http_fetch`**:
  curl-like **`Accept` / `Accept-Encoding`** (gzip/brotli/deflate), default **`User-Agent` `crabmate/<version>`**,
  and a hint when the env proxy is **SOCKS** (reqwest 0.13 does not support it).
- Shared subprocess sessions for **`python_snippet_run`**, **`cargo_test`**, and **`pytest_run`** (wall-clock / session stats).
- Host **`run_command`** emits **`tool_output_chunk`** streaming chunks.

### Changed

- **Context history**:
  raise the embedded `max_message_history` default from **24** to **256** and use it only as an abnormal count fallback once Token budgeting is
  enabled. `CM_MAX_MESSAGE_HISTORY` and TOML overrides remain available.
- **Context timeline**:
  tool-output-only compression now reports **“已压缩工具输出”**; **“已裁剪历史”
  ** is reserved for message-count/character trimming or summarization. SSE v2 and the `timeline_log` JSON shape are unchanged.
- **Token-aware context compaction**:
  estimate vendor-shaped messages, actual tools JSON, attachments, output reservation, and safety margin;
  trigger at **85%** and target **70%** of safe input by default. History, count fallbacks,
  and summary tails now preserve complete user/tool interaction groups. `context_trim.detail` adds optional Token/report fields while SSE remains v2.
- **Canonical history / model view split**:
  context transforms now mutate a derived `ModelContextView`;
  successful turns append only new current-turn output to complete SQLite history. HTTP/SSE token snapshots add optional safe-input components and
  prefer provider usage when returned; existing fields and SSE v2 remain compatible.
- **`http_fetch` / `http_request`**:
  embedded default **`http_fetch_allowed_prefixes = ["*"]`** allows any **http/https** URL without prefix approval. Entry **`*`** is the wildcard.
  Explicit empty TOML `[]` or **`CM_HTTP_FETCH_ALLOWED_PREFIXES=`** overrides the default and restores deny/approve-all-unmatched. Still rejects
  non-http(s) schemes. SSRF risk (loopback / metadata) is documented.
- Bump **`worbrow`** to **0.2.2**.
- **`run_command`**: split emit vs `parse_args`; shared HTTP approval Spec builders.

- **`lizard-rust`**:
  fail if any `src/` function has CCN > 10;
  drop per-module count/sum ratchets and `scripts/lizard_module_ccn_caps.toml`. Split remaining high-CCN helpers in `src/cm_*` so the global cap holds.
- On timeout or cancel, **`run_command`** kills the **process group**, not only the direct child.
- DeepSeek vendor match also uses **`model_id_prefixes = ["deepseek-"]`**,
  so a proxy `api_base` without the substring `deepseek` still gets text-vs-vision image handling.

### Fixed

- **`run_command` approval SSE**:
  `command_approval_request.args` is argv **tail** only (not the full script that already includes argv0),
  so Client `command + " " + args` no longer shows `curl curl …`. Timeline detail joins the same way (`command` + space + `args`).
- **Parallel read-only tool batches**:
  emit tool-call declarations before approval prefetch and execution,
  so Client loading cards appear before parallel execution begins instead of near batch completion.
- Label LLM context summaries as server injections so they are not shown as user turns.
- Persist layout segment keys and align timeline projection.

- Clicking Stop in the Client previously only aborted the browser fetch; the agent turn and tools kept running. Clients must call the new cancel route.
- Treat reqwest **`SendRequest`**-class transport errors as retryable (same backoff as other transient LLM HTTP failures).
- Upgrade **`h2`** for **RUSTSEC-2026-0258**.
- LLM HTTP retries clone the original `ChatRequest` each attempt so debug request previews do not dump inlined base64.

## [0.4.0] - 2026-08-16

First **crates.io** release of the single crate **`crabmate`** (default feature **`server`**; Client pins **`protocol`**). Install:
  **`cargo install crabmate`**. Git tag **`v0.4.0`** matches this package; do **not** treat **`v0.3.0`** as crates.io `0.3.0`.

### Changed

- **Public API docs**:
  rustdoc and README state the `0.4.0` semver whitelist (`protocol` six modules;
  `server` composition names + explicit `pub use`). `#[doc(hidden)]` is not a stable SDK.
- **`GET /openapi.json`**:
  document `/user-data/mcp-servers*` and `PUT /user-data/secrets/web-api-bearer`;
  test that OpenAPI **path+method** pairs match axum `.route(` in source (not a hand-maintained list; not E2E fixtures / static files).
- **Package metadata**:
  `repository` / `readme` / `include` for the crates.io tarball; maintainer docs point at `src/cm_*` instead of old workspace package names.
- **Client contract `client-contract-v0.2.0`**:
  drop `crabmate-tool-card` from this repo (Client vendors it). `GET /conversation/messages` no longer fills `display_*` on `role=tool`;
  `save-session` Markdown tool sections are no longer pixel-aligned with Web cards. Remaining pin crates are unchanged at Cargo `0.1.0`.

## [0.3.0] - 2026-08-15

Server cut after **D2.2**: in-process `chat` / `repl` / `tui` are gone;
  official terminal is Client **`crabmate-tui`**. Also drops the Feishu IM sidecar crate from this workspace.

### Added

- **`bench --samples N`**:
  multi-sample HumanEval scoring with unbiased **pass@k** aggregation (`humaneval_score_benchmark_results.py --k`);
  records pass@1 baselines (first 30 and full 164).
- **`gh_pr_create`**: annotates common GraphQL failures with actionable hints.

### Changed

- **BREAKING (D2.2)**:
  Hard-delete in-process **`chat` / `repl` / `tui`** implementation and Cargo features **`repl`/`tui`** (official terminal:
  Client **`crabmate-tui`**). Default features are **`web` + `mcp`**.
- **BREAKING**: Removed in-process CLI tool runtime and terminal approval. Interactive tool approval is **Web SSE** only.
- **BREAKING**:
  **`web_chat_json`** (`POST /chat`) no longer echoes assistant/tool transcript to the **`serve`** process stdout;
  remove direct dependencies on the in-process terminal render stack (`termimad` / `crossterm` / `indicatif`);
  **`CM_CLI_WAIT_SPINNER`** is ignored. **`unicode-width`** may remain transitively (e.g. via `console` for `web-bearer`).
- **BREAKING**:
  Removed **`--no-web`** / **`--cli-only`** (they were no-ops after API-only default). Use bare **`serve`** / **`config`** for API-only;
  **`--with-web`** to mount or check UI dist. Scripts that still pass those flags will get clap unknown-argument errors.
- **BREAKING**:
  TOML keys **`tui_load_session_on_start`**, **`tui_session_max_messages`**,
  **`repl_initial_workspace_messages_enabled`** rejected under `[agent]` (**`deny_unknown_fields`**). Remove them from user `config.toml`. Legacy
  **`CM_TUI_*` / `CM_REPL_*`** env vars for those settings are ignored. **`GET /status`** no longer reports the two session-UI booleans. Historical
  path **`.crabmate/tui_session.json`** remains for **`save-session`** / **`tool-replay`**.
- **BREAKING**:
  Removed **`CM_GITHUB_OAUTH_CLIENT_ID`** and **`/user-data/secrets/github*`**. Device Flow carries `client_id` in the request body;
  git/gh credentials are request-scoped (header/Cookie). Requires a matching Client upgrade.
- **BREAKING**:
  Server no longer reads/writes **`client_llm` / `executor_llm` / `saved_model_*`** keyring slots;
  **`PUT` client-llm** is removed. Secrets status for those slots is always unset. **`web_api_bearer`** and MCP bearer remain. LLM keys come from the
  Client request (`client_llm.api_key`) or process **`API_KEY`**.
- **BREAKING**: Removed workspace crate **`crabmate-im-bridge`**. Feishu/IM sidecar is no longer part of this server repository.
- **`GET /health`** and `serve` startup no longer treat a missing process **`API_KEY`** as a required failure (Client supplies `client_llm.api_key`).
- **`run_command` tool-call summary**:
  join `command` + `args` even when `args` is a JSON string (not only a string array);
  quote tokens that contain spaces. Tool cards also read `run_command_exit_v1.invocation` when the output body no longer starts with `命令：`.
- **`run_command`**:
  when argv needs glob / `$VAR` / `~` and **`bash`/`sh`** are allowlisted,
  join into one script and run **`bash -c`**. Standalone `&&` / `|` / `;` also wrap,
  but **Web always re-approves** that script (so `ls && rm` cannot silently bypass the single-command allowlist). `?` / `[` are not glob unless the
  token looks like a path glob (`file?.c`). Wrapped **`gh`** still receives **`GH_TOKEN`**. Plain argv still uses `execve`. Without bash/sh,
  expansion requires Web approval of the full script.
- **`bench --benchmark human_eval`**:
  adapter prepends a function-completion instruction and a system suffix so the default coding workbench does not ask clarifying questions;
  **`extract_humaneval_completion`** strips a repeated function prefix before scoring. Prefer global **`--no-tools`** (`--max-tool-rounds 0` does not
  disable tools).
- Produce **`crabmate_tool_output`** headers from serde structs (same on-wire contract).
- Maintainer docs point Client links at GitHub rather than a sibling checkout path.

### Fixed

- Judge tool success/failure from the **`crabmate_tool_output`** header contract, not from failure keywords inside the payload (avoids false “failed”
  when diffs or logs mention 失败).
- **`read_file`**: conflict errors show mutually exclusive `anchor_line` vs range usage.
- **`gh_pr_checks`**: fall back to table output when `gh pr checks --json` is unsupported.
- Enable **`console`** `std` feature so `Term` compiles after replacing `dialoguer`.

## [0.2.0] - 2026-08-09

Server cut after path-A Client split follow-ups: API-only `serve` by default, `--with-web`, and default CORS for official shells.

### Added

- Dev/package **Dockerfile** (Ubuntu **24.04** toolchain + `cargo-deb`)
  and **`make package-docker`** to produce host `dist/*.tar.gz` / `dist/*.deb` (not a runtime image; UI/Trunk stays in Client).

### Changed

- Default **`web_cors_allowed_origins`**:
  official Client shell Origins **`tauri://localhost`** + **`http://tauri.localhost`** (CORS on without env). Explicit empty env/TOML list still disables
  CORS; non-empty lists are merged with those defaults.
- **BREAKING**:
  `serve` is **API-only by default** (no SPA mount). Host Client UI with **`--with-web`** / **`--web`** plus **`CM_WEB_STATIC_DIR`** (or probed dist).
  **`--no-web`** / **`--cli-only`** remain as compat no-ops (mutually exclusive with **`--with-web`**). **`config` / dry-run** now **skips** UI static
  checks by default (previously required dist unless `--no-web`); add **`--with-web`** to require dist. Docs, systemd comments,
  and man page updated accordingly.
- Default pure-API `serve` skips `resolve_web_static_dir` / SPA probe; static root is resolved only with **`--with-web`**.
- Deb `depends` → **`libc6 (>= 2.39)`** to match binaries built on Ubuntu 24.04 / current CI (`ubuntu-latest`).
- **`lizard-rust`**
  gate: per-module **count of functions with CCN>10** (exact ratchet vs `scripts/lizard_module_ccn_caps.toml`), aligned with Client;
  replaces per-module max-CCN caps (`global_ccn_ceiling` / `ccn_max`).
- **`lizard-rust`**: also ratchets **`global_over_ccn_sum_cap`** — the sum of CCN across all functions with CCN>threshold (full-repo scans).
- Refactor small modules that had 1–2 functions with CCN>10 (meta dialogue, chat job queue, MCP, CLI serve, turn replay dump, e2e dump/judge,
  terminal render, runtime display/LaTeX, turn-layout, `cmd_mate`) so those module caps are **0**.
- Refactor `src/agent` outer-loop / reflect / serial early-emit / context summary helpers so its CCN>10 count is **0**.
- Refactor `src/runtime` (REPL/TUI/CLI helpers) so its CCN>10 count is **0**; full-repo over-threshold CCN sum ratchet lowered accordingly.

### Fixed

- (none)

## [0.1.0] - 2026-08-08

First public **server** release tag (`v0.1.0`). Cargo package version was already `0.1.0`;
  this changelog marks the cut for GitHub Release / installable artifacts.

**Scope**: this repo is the Agent **server** (HTTP API, tools, SSE). At this tag the tree still included in-process **CLI/REPL/TUI**;
  those entries were **removed in D2.2** (see [0.3.0]). Official Web UI and desktop/Android shells live in
  [`crabmate-client`](https://github.com/noisystreet/crabmate-client) (path A, Phase 4.2 complete).

### Added

- OpenAI-compatible `chat/completions` client (DeepSeek, MiniMax, Zhipu GLM, Moonshot Kimi, Ollama, …) with streaming, retries, and tool calling.
- HTTP **`serve`**: `/chat`, `/chat/stream` (SSE / AG-UI), workspace APIs, conversation SQLite under `.crabmate/`, optional Web API Bearer.
- Built-in tool registry (`run_command` allowlist, file tools, fetch, cargo/npm stacks, workflows,
  optional MCP / Docker sandbox / fastembed via Cargo features).
- CLI: `serve`, `doctor`, `models` / `probe`, `save-session`, `mcp`, packaging helpers. Historical at this tag also: `repl`, `tui`, `chat` (removed in D2.2).
- CLI **`web-bearer status|set|clear`**: persist the Web API shared secret in the system keyring (same slot as Web Settings);
  **`serve`** falls back when TOML / **`CM_WEB_API_BEARER_TOKEN`** are empty. Prefer **`set --stdin`** / **`set --from-env`** / interactive hidden input
  to avoid putting the secret on argv.
- Client contract versioning gates (`client-contract-v*`) and CI smoke for SSE / OpenAPI / consumer pins.
- Release packaging: `make package` → server-only **tar.gz** + **`.deb`**; **systemd** unit (`crabmate.service`),
  `/etc/crabmate/config.toml` + `config/prompts/`, env example (`KEY=value` only).
- GitHub Actions **Release** workflow (`.github/workflows/release.yml`): tag `vX.Y.Z` (or `vX.Y.Z-rc.N`)
  → `make package` + GitHub Release with tar.gz/deb; notes from this file’s core `X.Y.Z` section; re-run updates the same Release.
- Default English [`README.md`](README.md) with Chinese companion [`README.zh.md`](README.zh.md).

### Changed

- Path A: removed in-repo `frontend/`, desktop/mobile shells, and Playwright ownership from this repo; document pointers target Client.
- CI package job: server-only artifacts; test job avoids full `cargo clean` (clears incremental only when free disk is low).
- Packaged unit uses `--config /etc/crabmate/config.toml` (prompt path anchor);
  does **not** force `--no-web` so `CM_WEB_STATIC_DIR` can mount a Client-built UI.

### Fixed

- `crabmate-gen-man` packaging requires `--features gen-man`.
- Deb package smoke grep paths aligned with `dpkg-deb -c` output (`./usr/bin/…`).

### Known limitations (0.1.0)

- **Trusted workspace** model: `run_command` allowlist includes powerful tools (`bash`, `git`, `cargo`, …). Not a multi-tenant SaaS.
- Chat job queue is **single-process**; no Redis/SQS horizontal scale yet.
- Process auth is shared **Bearer** (optional); no per-user accounts in-process (use a gateway/BFF if needed).
- Default Cargo features include **`mcp`** (with `web`);
  in-process **`repl`/`tui` features removed** (D2.2). Heavy options such as **`fastembed`** remain opt-in.
- Systemd service user has a **minimal `PATH`**;
  extend via `/etc/crabmate/crabmate.env` for host toolchains. Bypass HTTP proxies for `127.0.0.1` when probing locally.
- Compatibility-layer shrink items **B2–B4**, full unwrap audits, and agent benchmarks remain backlog ([`docs/待办清单.md`](docs/待办清单.md)).

[Unreleased]: https://github.com/noisystreet/CrabMate/compare/v0.11.0...HEAD
[0.11.0]: https://github.com/noisystreet/CrabMate/compare/v0.10.0...v0.11.0
[0.10.0]: https://github.com/noisystreet/CrabMate/compare/v0.9.1...v0.10.0
[0.9.1]: https://github.com/noisystreet/CrabMate/compare/v0.9.0...v0.9.1
[0.9.0]: https://github.com/noisystreet/CrabMate/compare/v0.8.1-beta.1...v0.9.0
[0.8.1]: https://github.com/noisystreet/CrabMate/compare/v0.8.1-alpha.1...v0.8.1-beta.1
[0.8.0]: https://github.com/noisystreet/CrabMate/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/noisystreet/CrabMate/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/noisystreet/CrabMate/compare/v0.5.2...v0.6.0
[0.5.2]: https://github.com/noisystreet/CrabMate/compare/v0.5.1...v0.5.2
[0.5.1]: https://github.com/noisystreet/CrabMate/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/noisystreet/CrabMate/releases/tag/v0.5.0
[0.4.0]: https://github.com/noisystreet/CrabMate/releases/tag/v0.4.0
[0.3.0]: https://github.com/noisystreet/CrabMate/releases/tag/v0.3.0
[0.2.0]: https://github.com/noisystreet/CrabMate/releases/tag/v0.2.0
[0.1.0]: https://github.com/noisystreet/CrabMate/releases/tag/v0.1.0
