**Languages / 语言:** [中文](../SSE协议.md) · English (this page)

# Agent SSE control-plane protocol (`/chat/stream`)

This document describes **control-plane JSON** sent by the CrabMate server on SSE `data:` lines,
  distinct from **plain-text model deltas**. **Payload shapes** and line classification live in **`src/cm_sse_protocol`** (`sse/protocol.rs`,
  `sse/line.rs`). Clients pin **`crabmate::cm_sse_protocol`** (`features = ["protocol"]`);
  the `sse` alias exists only on the `server` composition surface — **do not** use it from Client. The **numeric protocol version** is
    **`SSE_PROTOCOL_VERSION`** (shared with the Leptos UI). The browser consumes via Client
    [`frontend/src/api/chat_stream/parser_v2.rs`](https://github.com/noisystreet/crabmate-client/blob/main/frontend/src/api/chat_stream/parser_v2.rs)
    (AG-UI;
  sink shapes in [`frontend/src/sse_dispatch/types.rs`](https://github.com/noisystreet/crabmate-client/blob/main/frontend/src/sse_dispatch/types.rs)).

## Protocol version `v` and negotiation

- Each control JSON object **should** include top-level **`v`** (`u8`). Current value **`2`**,
  aligned with **`crabmate::cm_sse_protocol::SSE_PROTOCOL_VERSION`**.
- **Default**: Legacy payloads may omit `v`; deserialization treats missing as **`SSE_PROTOCOL_VERSION`** (`SseMessage` `#[serde(default = "default_sse_v")]`).
- **Request body (optional)**: JSON for **`POST /chat`** and **`POST /chat/stream`** may include **`client_sse_protocol`** (`u8`). If **omitted**,
  the server does not reject on that basis. If **`client_sse_protocol` > server `SSE_PROTOCOL_VERSION`** → **HTTP 400**,
  `ApiError.code` **`SSE_CLIENT_TOO_NEW`**; if **`0`** → **`INVALID_SSE_CLIENT_PROTOCOL`**;
    if a positive integer **below** the server version → **`SSE_PROTOCOL_MISMATCH`**.
- **First frame**: After a new stream is attached,
  the server emits **`sse_capabilities`** with **`supported_sse_v`** equal to server **`SSE_PROTOCOL_VERSION`**. The official Leptos client compares to
  its compile-time constant; on mismatch it calls `onError` and stops reading;
  the message includes **`SSE_SERVER_TOO_NEW`** (server newer, client older) or **`SSE_SERVER_TOO_OLD`** (server older;
    usually already rejected by **`SSE_CLIENT_TOO_NEW`**).
- **Evolution**: Bump **`src/cm_sse_protocol`**, this doc and the Chinese twin,
  and run **`cargo test --lib --no-default-features --features protocol cm_sse_protocol`** (doc marker self-check).
- **Semver / publishing / external pins**: Wire `SSE_PROTOCOL_VERSION` and Cargo crate semver are separate axes; breaking vs soft fields,
  **no N−1 wire decoder window today**,
  and git tag `client-contract-vX.Y.Z` pinning are in **[`docs/design/client_contract_versioning.md`](../design/client_contract_versioning.md)**. Gate:
  `bash scripts/check-client-contract.sh`.

## Transport and framing

- **Route**: **`POST /chat/stream`**; response **`text/event-stream`**. (Ops **`POST /config/reload`** is JSON, not SSE—see **CONFIGURATION.md** § hot reload.)
- **Event `id:`**: Each logical block has monotonic **`id:`** (`u64`,
  in-process hub). Reconnect with header **`Last-Event-ID`** and JSON **`stream_resume`**:
  `{ "job_id": <u64>, "after_seq": <u64> }` (omit `after_seq` → 0). Server uses **`max(Last-Event-ID, after_seq)`**,
  replays from the ring buffer, then subscribes to live broadcast. **In-process only**: once the job's frames are **drained** (the server
    drops its registration for that `job_id`; or the process restarts), reconnect returns **HTTP 410** with **`STREAM_JOB_GONE`**. Dropping
    the registration only affects the reconnect verdict, never the terminal frames on an established connection (#1316):
    `conversation_saved` / state snapshot / `RUN_FINISHED` are always delivered first, and a reconnect during the draining window still
    replays them.
    UI **Stop** must also **`POST /chat/stream/{job_id}/cancel`** (`job_id` =
    **`x-stream-job-id`**);
  **aborting the SSE connection alone does not stop** the model or tools (otherwise `stream_resume` could not work). New streams also expose
    **`x-stream-job-id`** (same as first-frame `sse_capabilities.caps.job_id`).
- **Event blocks**: Separated by **blank line `\n\n`**;
  each block may contain multiple **`data: `** lines. The frontend **joins** same-block `data:` lines with `\n` and preserves leading spaces/newlines
  for dispatch (only `[DONE]` sentinel checks use `trim`), so whitespace-only deltas are not dropped (see `sendChatStream` and `join_sse_data_lines`).
- **Text delta**: If the joined string is **not** valid control JSON, or parses as **`plain`**, it is treated as assistant content for `onDelta`.
- **Stream end**: Literal **`[DONE]`** may appear (OpenAI-style); frontend ignores it as content. See also **`stream_ended`**.
- **Idle heartbeat**: when the stream is idle for **15 s**, the server emits one
  **`data: {"type":"CUSTOM","customType":"stream_heartbeat","data":{}}`** frame (`SSE_HEARTBEAT_FRAME`, interval `SSE_HEARTBEAT_INTERVAL`).
  **Not a comment frame** (a `: \n\n` comment carries no `data:` payload, so a consumer predicate like "how long since the last
  `data:` payload" cannot see it, #1620). It has **no `id:`**, does not occupy the replay ring and never appears in
  `stream_resume` replay; the timer resets on any real frame, so it only shows up while silent.
  Both ends **ignore** it: server `classify_ag_ui_sse_data` → `handled` (it keys on `type == "CUSTOM"`),
  Client `ag_ui_parser::dispatch_custom` → `_ => {}` (unknown `customType`).

## Envelope shape

Control payloads are **single-line JSON** with logical structure:

```json
{ "v": 1, …payload… }
```

`SsePayload` uses **`serde(untagged)`**, so there is **no** outer `"SsePayload"` wrapper key;
  variants are distinguished by field shape (same as `SseControlPayload` in `api.ts`).

## Distinguishing from model text (`error` pitfall)

- If JSON has only **`error`** string and **`code` is missing or empty**, **do not** treat as protocol failure:
  model reasoning may contain example objects like `{"error":"…"}`.
- **Protocol stream errors** (stop stream, `onError`): require **non-empty `code`** (`tryDispatchSseControlPayload` / `classify_agent_sse_line`).
- Server **`encode_message` for `SsePayload::Error`** should always set non-empty `code`; serialization failure fallback uses `code: "SSE_ENCODE"`.

## Control variants (top-level keys)

These are **top-level keys** alongside `v`. Only one variant should match; parse order follows frontend `tryDispatchSseControlPayload`.

| Top-level shape | Meaning | Frontend handling |
|-----------------|---------|-------------------|
| `error` + **`code`** | Stream failure | `onError`, **stop** reading |
| `plan_required` | Reserved | `onPlanRequired`, continue |
| `assistant_answer_phase`: `true` | Following plain-text deltas are assistant **answer** `content` (previously reasoning); emitted before the first content chunk even when there is no reasoning chain | Web: **handled**; route `onDelta` to reasoning vs answer buffer, not as raw prose |
| `turn_segment_start` | Turn segment start; body: **`segment_id`**, **`kind`** (`commentary` \| `answer`), optional **`before_tool_call_id`** (display this segment **before** that tool; late deltas still anchor here) | Web: **handled**; `onTurnSegmentStart` updates canonical turn projection |
| `turn_segment_end` | Closes a segment opened by `turn_segment_start`; body: **`segment_id`** | Web: **handled**; `onTurnSegmentEnd` |
| `turn_tool_phase_end`: `true` | Tool batch finished; following text deltas are post-tool final answer (with `assistant_answer_phase`) | Web: **handled**; `onTurnToolPhaseEnd` |
| `clarification_questionnaire` | Clarification form: after a successful **`present_clarification_questionnaire`** tool run, emitted **after** the `tool_result` SSE; body has **`questionnaire_id`**, **`intro`**, **`questions[]`** (`id` / `label` / optional `hint` / `required` / `kind`: `text` \| `choice`) | Web: show form; next request includes **`clarify_questionnaire_answers`**; TUI: `line` treats as **ignore** |
| `thinking_trace` | Debug: **on by default** at runtime; disabled with **`CM_THINKING_TRACE_ENABLED=0`**. **Not** read from **`[agent]`** TOML. Body must include non-empty **`op`** (e.g. **`reasoning_delta`**, **`answer_phase`**, **`tool_call`**, **`tool_done`**); optional **`node_id`** / **`parent_id`** / **`title`**, **`chunk`** (reasoning fragment), **`context_snapshot`** (tool before/after context summary, not full text) | Web: accumulates in the **debug console** sidebar; TUI: `line` treats as **ignore** |
| `workspace_changed`: `true` | Tools updated workspace | `onWorkspaceChanged` |
| `tool_call` | Tool call summary (before run); body has **`name`**, optional **`summary`** (same source as `summarize_tool_call`; **omitted when it cannot be derived**, see "Tool summary invariant" below), optional **`tool_call_id`** (same as this turn’s `tool_calls[].id` / `tool_result.tool_call_id`, so the Web UI can route results to the right placeholder bubble), optional **`arguments_preview`** (single-line truncation, aligned with `execute_tools` logs), optional **`arguments`** when **`sse_tool_call_include_arguments`** / **`CM_SSE_TOOL_CALL_INCLUDE_ARGUMENTS`** is on (heuristically redacted, longer cap) | `onToolCall` (**handled** if any of **`summary`**, **`arguments_preview`**, **`arguments`** is non-empty) |
| `parsing_tool_calls` | Model streaming tool_calls | `onParsingToolCallsChange` |
| `tool_running` | Tool running | `onToolStatusChange` |
| `tool_output_chunk` | Incremental tool output (e.g. PTY, host **`run_command`**); **not** model context; body requires non-empty **`tool_call_id`** and **`seq`** (`u64`); optional **`name`**, **`chunk`** (UTF-8; may repeat), **`stream`** (`stdout` / `stderr` / `combined`); ends with **`tool_result`** | Web: **handled**, `onToolOutputChunk` appends to the tool bubble for that `tool_call_id`; TUI: control-plane mirror shows a truncated line |
| `tool_result` | Tool finished; includes `output` | `onToolResult` |
| `command_approval_request` | Approval for `run_command` / workflow | `onCommandApprovalRequest` |
| `chat_ui_separator` | UI separator; `true` short, `false` long | `onChatUiSeparator` |
| `conversation_saved` | Session persisted; `revision` for branching/conflict; optional **`tiktoken_prompt_tokens`** (legacy required fields plus Phase 3 soft fields below) | Updates `revision`; context meter prefers Server `used_input_tokens / max_input_tokens` |
| `plan_artifact` | `#1660`: the **structured plan** (`agent_reply_plan` v1 copy) found in a **Plan**-mode turn's final answer, sent **after** `conversation_saved`; body: **`plan_id`** (`pa_` + 16 hex, **content-derived**), **`steps[]`** (`id` / `description`), **`revision`** (same value as the adjacent `conversation_saved.revision`), **`no_task`** (`true` ⇒ empty `steps`). Contract: [design/plan_artifact_confirmation.md](../design/plan_artifact_confirmation.md) | Web: render the plan card + confirm; confirming uses **`plan_confirmation`** on `POST /chat*`. **A missing frame is a valid turn** (no structured plan / not Plan mode) — never treat it as a protocol error |
| `stream_draining` | Non-terminal wrap-up: model/tools done, persisting; `job_id` | Web: may enter Draining UI early; does **not** set `saw_stream_ended` |
| `sse_capabilities` | First frame: `supported_sse_v`, `resume_ring_cap`, `job_id` (matches `x-stream-job-id`) | Official Web: compare to local **`SSE_PROTOCOL_VERSION`**; if match, **swallow**; else **`onError`** and stop. Integrations can persist `job_id` for resume |
| `stream_ended` | End of stream; `job_id`, `reason` (`completed` / `truncated` / `cancelled` / `conflict` / `fallback` / `partial` / `no_output` / `gone`); optional **`tiktoken_prompt_tokens`** (successful path usually already sent `conversation_saved`). **`truncated`**: upstream `finish_reason == "length"` (token cap) or the stream was cut off before `[DONE]` (no clean finish); layer-1 truncation detection, which takes precedence over `fallback` / `completed` / `no_output` | Web: extract first and swallow (independent of other control-plane branches); update context meter; stop auto-reconnect |
| `timeline_log` | Timeline annotation; **not** in model context | `onTimelineLog` |

**`reason == "partial"`**: the turn **has** a visible final answer, but the tier-2 completion judge
  (`completion_judge`) returned `partial` / `unsatisfied` — "it spoke, but it did not finish" (#1472).
  Differs from `fallback` (the text here comes from the model, not from a server-side synthesis) and from
  `completed` only in the tier-2 verdict. Still `completed`: verdict `satisfied`; a `satisfied` downgraded
  by anchor validation (`degraded` — a citation-format problem, not unfinished work); and **no verdict at
  all** (judge skipped / disabled / failed / evidence changed) — a missing verdict is always fail-open.

**`missing`**: only when `reason == partial`, listing what the tier-2 judge found uncovered (max 8 items ×
120 chars); other reasons never carry it. **Exception — the fallback re-emit path**: when the main path never
emitted the frame and the worker re-emits it, `missing` is always empty (that path has no access to the main
path's verdict). Treat `partial` with an empty `missing` as a legal combination, not as "nothing left to do".

**Production emits v2, not v1**: `encode_message` delegates to `default_encoder()` (`V2Encoder`); the v1
`stream_ended` shape only serves tests and legacy consumers. So "unfinished" can only be observed through the
v2 `RUN_FINISHED` — the AG-UI standard frame has **no** reason field, and this repo adds two extension fields
following the existing `tiktokenPromptTokens` precedent:

- `reason` is **not optional — every terminal frame carries it** (same values as v1 `stream_ended.reason`);
- `missing` is omitted when empty and only appears for `partial`.

`type` alone cannot distinguish "finished" from "unfinished"; older clients that ignore these keys are unaffected.

A **`context_inject`** detail object carries `kinds` (injection categories) plus an **optional** `skills` array
  (`[{ id, source }]`, `source` currently always `forced`) listing the skills force-invoked via `/<id>` in this
  turn. `skills` is **omitted when empty**, so turns without `/<id>` keep byte-identical details. Its `id` comes
  from the fixed title line of the injection message we generate ourselves — not from sniffing `system` text, and
  not the pre-#1478 heading match. A turn whose **only** injection is a skill **does** emit `context_inject` again:
  `has_inject` now counts `skills`, fixing the "no event at all" behaviour introduced in #1478.
  **Compatibility (important)**: `skills` shares its name with the pre-#1478 field but **not its type** — that one
  was a string array (`["rust-style"]`), this one is an array of objects (`[{ "id": …, "source": "forced" }]`).
  An old parser will fail; read the new shape. Historical `detail` strings may still carry the old `skills` /
  `forced` keys — ignore unknown keys and type-mismatched legacy values (the server only writes, never reads them).

Common **`timeline_log.kind`** values include `context_inject` and `context_trim`. A `context_trim` detail object retains `count_hit`, `char_hit`,
  `n_before`, `n_after`, `compress_hits`, `summarized`, and `tail_kept`, and may additionally carry soft `before_tokens`, `after_tokens`,
  `max_input_tokens`, `reserved_output_tokens`, `message_tokens`, `tool_schema_tokens`, `attachment_tokens`,
  `counting_source`, `token_triggered`, `removed_turn_groups`, `removed_messages`,
    and `compaction_reason` fields. Counting sources are `matched_tokenizer`, `fallback_tokenizer`, or `conservative_bytes`;
    current reasons are `token_budget_summary`, `token_budget_turn_groups`, `token_budget_warning`, or `none`. When only `compress_hits > 0`,
  the wire title is **`已压缩工具输出`** (“Tool output compressed”);
    count/character/whole-group trimming or summarization uses **`已裁剪历史`** (“History trimmed”). All additions remain soft fields under the existing
    `timeline_log` shape.

Phase 3 soft fields under **`tiktoken_prompt_tokens`** are `used_input_tokens`,
  `max_input_tokens` (context window after output reservation and safety margin), `reserved_output_tokens`, `message_tokens`, `tool_schema_tokens`,
  `attachment_tokens`, `counting_source`,
  and optional `provider_input_tokens`. The source is `matched_tokenizer`, `fallback_tokenizer`, `conservative_bytes`,
    or response-calibrated `provider_usage`. Older peers may continue exchanging only `prompt_tokens` and `tiktoken_model`;
    `SSE_PROTOCOL_VERSION` is unchanged.

### `tool_result` common fields

| Field | Type | Description |
|-------|------|-------------|
| `name` | string | Tool name |
| `result_version` | number | **Tool-result payload version**, aligned with **`crabmate_tool.v`** in history (currently **1**). **Distinct from** top-level **`v`** (`SSE_PROTOCOL_VERSION`). Defaults to **1** if omitted. |
| `summary` | string? | Same source as `summarize_tool_call`; **omitted when it cannot be derived** (see "Tool summary invariant") |
| `output` | string | Full text output |
| `ok` | bool? | Success |
| `exit_code` | number? | For command-like tools |
| `error_code` | string? | Machine-readable (see below) |
| `failure_category` | string? | Coarse bucket aligned with Rust **`tool_result::ToolFailureCategory::as_str`** and history **`crabmate_tool.failure_category`**; derived from **`error_code`** (omitted on success). Stable values: **`failure_category` enum** below |
| `stdout` / `stderr` | string? | Split streams if present |
| `retryable` | bool? | Heuristic on failure (e.g. timeout) |
| `tool_call_id` | string? | OpenAI `tool_calls[].id` |
| `execution_mode` | string? | `serial` or `parallel_readonly_batch` |
| `parallel_batch_id` | string? | Shared id for parallel readonly batch |
| `structured_preview` | object? | Optional; **`read_file`** / **`read_dir`** / **`list_tree`**: small copy of first-line **`crabmate_tool_output`** JSON (**no** file body); **`run_command`**, **`cargo_*`**, **`http_fetch`**, **`http_request`**: mirrors or merges with **`crabmate_tool.structured_payload`** (see schema in **TOOLS** doc). When both a header preview and **`structured_payload`** exist, merged object with **`tool_output_header`** + **`structured_payload`** |

**Tool summary invariant (#1604)**: `summary` (v1 `tool_call.summary` / `tool_result.summary`, AG-UI `TOOL_CALL_START.summary`) is
**omitted when it cannot be derived** — a placeholder like `tool: <name>` is **never** sent as a summary (it reads like a real value, so
consumers cannot tell "signal missing" from "the real value happens to be that string"). Consumers treat a missing key as "no summary" and
rebuild the display line from `arguments` / `argsPreview`. New optional display fields follow the same rule (`Option` + omit, or an explicit
status bit). This narrows field semantics and does **not** bump `SSE_PROTOCOL_VERSION`.

### `tool_output_chunk` body fields

| Field | Type | Description |
|-------|------|-------------|
| `tool_call_id` | string | Required non-empty; aligns with **`tool_call`** / **`tool_result`** |
| `seq` | number | Required monotonic sequence (`u64`) |
| `chunk` | string | Optional incremental text (empty if omitted) |
| `name` | string? | Optional tool name |
| `stream` | string? | Optional `stdout` / `stderr` / `combined` |

### `command_approval_request`

| Field | Description |
|-------|-------------|
| `command` | Command name (`run_command` off-allowlist: argv0, e.g. `curl`) |
| `args` | Argument string **without** argv0 (clients join `command` + space + `args`). Empty when there are no args. The full script belongs in approval detail / timeline, not this field. |
| `allowlist_key` | Optional persistent allowlist key |

## Stream error `code` enum (`error` + `code`)

**`SsePayload::Error`** on SSE `data:` lines (`error` + non-empty `code`). Distinct from model text that only has `error` without `code` (see above).

| `code` | Source | Meaning |
|--------|--------|---------|
| `CONVERSATION_CONFLICT` | `web/chat_handlers/conflict`, `chat_job_queue` | Session revision / save conflict |
| `INTERNAL_ERROR` | `chat_job_queue` | Other orchestration failures (**`error`** is a generic user message; **`reason_code`** is a truncated internal summary, unlike the `plan_rewrite_exhausted` sub-code table) |
| `STEP_RETRY_EXHAUSTED` | `agent_turn` | Step-level retry budget exhausted (**`error`** generic; **`reason_code`** internal summary) |
| `REPLAN_EXHAUSTED` | `agent_turn` | Global replan budget exhausted (same shape) |
| `TIME_LIMIT_EXHAUSTED` | `agent_turn` | Wall-clock time limit (same shape) |
| `TOKEN_LIMIT_EXHAUSTED` | `agent_turn` | Token budget exhausted (same shape) |
| `LLM_REQUEST_FAILED` | `chat_job_queue` (mapped from `agent_turn`) | Model HTTP/transport failure (**`error`** is the redacted gateway message; quota / rate limit use **`LLM_RATE_LIMIT`**) |
| `LLM_RATE_LIMIT` | `chat_job_queue` (mapped from `agent_turn`) | Quota / rate limit (**structured** server-side: HTTP **429/402**, or quota wording in the upstream body; never the rendered message) |
| `turn_aborted` | `chat_job_queue` (mapped from `agent_turn`) | Orchestration early stop (e.g. SSE receiver closed while the turn continues); **`error`** is user-facing |
| `STREAM_CANCELLED` | `chat_job_queue` | Cancelled stream, delivered when channel still open (`POST /chat/stream/{job_id}/cancel` or internal cooperative cancel) |
| `plan_rewrite_exhausted` | `agent_turn/outer_loop` | Final plan rewrite budget exhausted |
| `SSE_ENCODE` | `sse/protocol` | `encode_message` serialization fallback |

**Optional `reason_code`**: sibling string sub-code for client branching under the same top-level `code`;
  **`plan_rewrite_exhausted`** uses the semantic table below; **`INTERNAL_ERROR`** / **`STEP_RETRY_EXHAUSTED`**,
  etc. use a **truncated internal summary** for triage (older clients may ignore it).

**Optional `turn_id`**: matches **`x-stream-job-id`** and **`sse_capabilities.job_id`** (`u64`); omitted on non-Web paths or legacy frames.

**Optional `sub_phase`**: orchestration sub-phase at failure, aligned with PER: `planner` \| `executor` \| `reflect`; older clients may ignore it.

**Optional `request_id`**: same value as HTTP **`x-request-id`** / JSON **`ApiError.request_id`** for the turn;
  Web stream jobs carry it via **`TracingChatTurn`** / the queue envelope (including in-turn `plan_rewrite_exhausted` and terminal failure frames)
  for support triage;
  does **not** bump `SSE_PROTOCOL_VERSION` (soft field). On AG-UI `RUN_ERROR.error` it is serialized as **`requestId`** (camelCase).

#### `reason_code` for `plan_rewrite_exhausted`

Approximate category of the **last** failed final answer when the rewrite budget is exhausted.

| `reason_code` | Meaning |
|----------------|---------|
| `plan_missing` | No parseable `agent_reply_plan` v1 in content |
| `plan_layer_count_mismatch` | Fewer `steps` than required `workflow_validate` `layer_count` |
| `plan_workflow_node_ids_invalid` | `workflow_node_id` not consistent with latest workflow node ids |
| `plan_workflow_node_coverage_incomplete` | Strict mode: not all workflow node ids covered |
| `plan_validate_only_node_binding_mismatch` | After `workflow_validate_only`, plan steps do not bind 1:1 to `nodes[].id` (count, required `workflow_node_id`, multiset) |
| `plan_semantic_inconsistent` | Side semantic check disagrees with recent tool output |
| `plan_rewrite_exhausted_other` | Defensive fallback (should not occur on main paths) |

**HTTP only** (JSON `ApiError`, not SSE `data:`), stream-related extras:

| `code` | HTTP | Notes |
|--------|------|------|
| `STREAM_JOB_GONE` | 410 | **`stream_resume`** job not in hub; also **`POST /chat/stream/{job_id}/cancel`** when the job is unregistered |
| `SSE_CLIENT_TOO_NEW` | 400 | **`client_sse_protocol`** greater than server **`SSE_PROTOCOL_VERSION`** |
| `INVALID_SSE_CLIENT_PROTOCOL` | 400 | **`client_sse_protocol == 0`** |
| `SSE_PROTOCOL_MISMATCH` | 400 | **`client_sse_protocol`** positive and **below** server version |
| `INVALID_AT_FILE_REF` | 400 | User message contains an invalid **`@…`** file reference; same rules as **`read_file`** |
| `INVALID_CLARIFY_QUESTIONNAIRE_ANSWERS` | 400 | Invalid **`clarify_questionnaire_answers`** payload; see `clarification_questionnaire` |
| `PLAN_NOT_FOUND` | 400 | **`plan_confirmation.plan_id`** has no matching plan in the session canonical (`#1660`; session truncated or typo) |
| `PLAN_STALE` | 400 | **`plan_confirmation.expected_revision`** != current session `revision` (plan expired; refresh and retry) |
| `PLAN_INVALID` | 400 | **`plan_confirmation`** malformed (bad `plan_id` shape, empty / >12 `steps`, bad or duplicate `id`, unknown fields) |
| `PLAN_CONFIRMATION_REQUIRES_ACT` | 400 | A request with **`plan_confirmation`** must also declare **`session_mode: "act"`** — the server never flips the mode or raises permissions for you |
| `LLM_RATE_LIMIT` | 429 | **`POST /chat`** rate limit / quota (same mapping as SSE) |
| `LLM_REQUEST_FAILED` | 502, etc. | **`POST /chat`** model HTTP/transport (status may mirror upstream when available) |
| `STEP_RETRY_EXHAUSTED` / `REPLAN_EXHAUSTED` / `TIME_LIMIT_EXHAUSTED` / `TOKEN_LIMIT_EXHAUSTED` | 422 | Orchestration budget failures (**`message`** generic; **`reason_code`** omitted) |
| `INTERNAL_ERROR` | 500 | Other orchestration failures (**`message`** generic; **`reason_code`** is a truncated internal summary **only** for this `code` in JSON) |
| `STREAM_CANCELLED` | 499 | User/cooperative cancel (non-standard; same mapping as SSE; some clients treat as 4xx) |

**Client-only hints** (in `onError` text from official Leptos when **`sse_capabilities`** disagrees): **`SSE_SERVER_TOO_NEW`**, **`SSE_SERVER_TOO_OLD`**.

### Persistence semantics for cancelled / interrupted turns

When the user stops generation (`POST /chat/stream/{job_id}/cancel`) or the SSE receiver drops while a cooperative cancel is pending,
  the content already produced in that turn (assistant text / `tool_calls` / completed `tool` results)
  is **best-effort persisted** to the conversation store, so the **next** turn's model context includes "
  what I already produced before the interruption". Notes:

- Persistence goes through `save_conversation_messages_if_revision` (CAS); a `Conflict` is logged only and is not treated as a cancel failure.
- The interrupted path writes back **append-only** (no compaction, no archive);
  if the turn stopped mid tool batch (`assistant(tool_calls=[A, B]) + tool(A)`),
  placeholder `tool` messages are synthesized for the missing responses so the persisted sequence stays legal (otherwise the next request would be
  rejected with an upstream **400**).
- No persistence when the turn produced no visible assistant output.
- **SSE semantics are unchanged**: only `STREAM_CANCELLED` is still emitted;
  the cancel path does **not** emit `conversation_saved` / state snapshot / `stream_draining` and does no long-term-memory async indexing.

## `tool_result.error_code` (tools / workflow)

Machine-readable failure classification (separate from stream `code`). Common values:

| `error_code` | Typical case |
|--------------|--------------|
| `invalid_args` | Argument parse error |
| `json_parse` | Tool arguments are not valid JSON (e.g. `run_command`) |
| `args_not_array` | `run_command` `args` is not an array of strings |
| `command_not_allowed` | Command not on allowlist |
| `command_denied` | User/policy denied |
| `workspace_not_set` | No workspace |
| `timeout` | Execution timeout |
| `unknown_tool` | Unknown tool name |
| `approval_required` | Awaiting approval |
| `approval_denied` | Approval denied |
| `repeated_tool_failure_short_circuit` | Same tool-call signature already failed; orchestration short-circuited this retry |
| `repeated_tool_family_failure_short_circuit` | Same failure family already occurred; orchestration short-circuited this similar call |
| `workflow_semaphore_closed` | Workflow concurrency closed |
| `workflow_node_missing_result` | Missing node result |
| `workflow_tool_join_error` | Workflow tool task join failed |
| `{tool_name}_failed` | Generic tool failure (e.g. `run_command_failed`) |

Full heuristics: `src/cm_tools/tool_result/mod.rs` (`classify_error_code`); **`error_code` → `failure_category`**:
  `src/cm_tools/tool_result/tool_error.rs` (**`failure_category_for_error_code`**, matches **`ToolFailureCategory`**). Workflow-specific:
  `src/cm_workflow/execute/`.

### `tool_result.failure_category` (and `crabmate_tool.failure_category`)

Same strings as Rust **`tool_result::ToolFailureCategory::as_str()`** so clients can **`match`** without overfitting **`error_code`** free-form strings:

| `failure_category` | Meaning |
|--------------------|---------|
| `invalid_input` | Args / JSON / required fields |
| `policy_denied` | Allowlist, rate limits, policy |
| `workspace` | Workspace not set, path outside allowed roots |
| `timeout` | Tool or subprocess timeout |
| `external` | Non-zero exit, IO, HTTP business failure |
| `internal` | Rare internal invariant |
| `unknown` | Unclassified or unknown tool |

New **`error_code`** values may map to **`unknown`** or fall through the `_failed` suffix rule to **`external`** until
  **`failure_category_for_error_code`** is extended.

## vs `POST /chat` HTTP errors

Queue full, auth failures, etc. return **HTTP 4xx/5xx + JSON** (e.g. `code: "QUEUE_FULL"`),
  **not** SSE `data:` lines. The full **`ApiError.code`** table lives in **`docs/命令行契约.md`**;
  **this doc** focuses on SSE control-plane and **`client_sse_protocol`**-related HTTP codes, complementing the stream error table above.

## Dual-end checklist

When changing any of:

1. **`src/cm_sse_protocol`**: **`SSE_PROTOCOL_VERSION`**; `sse/protocol.rs`: `SsePayload`, `SseErrorBody`,
  `ToolResultBody` (production default **`V2Encoder`** / `default_encoder()`)
2. **`src/cm_sse_protocol`**: `sse_frame.rs` (`parse_sse_event_id` / `join_sse_data_lines` / `is_sse_done_sentinel` / `extract_stream_ended_reason`)
  and `control_extract.rs` (`extract_*`) whenever frontend consumption semantics change
3. Client `frontend/src/api/chat_stream/parser_v2.rs` and **`frontend/src/api/`** (**`chat_stream/`**, etc.):
  classification order and **`client_sse_protocol`** in the request body
4. `src/cm_sse_protocol/sse/line.rs`: `classify_agent_sse_line` (optional / future TUI). **Reserved anchor**:
  `pub` inside the `protocol` promise surface but with no production consumer today — a deliberately kept same-semantics reference;
  do **not** sweep it as dead code
5. New `encode_message(SsePayload::…)` call sites

…keep Rust, Leptos, and this doc aligned.

## Contract tests (control-plane classification)

Current Web (AG-UI) classifies via Client **`frontend/src/api/chat_stream/parser_v2.rs`** (`handled` / `plain` / `stream_ended`);
  golden **`fixtures/sse_ag_ui_golden.jsonl`**. V1-shaped `stop` / `handled` / `plain` for non-Web consumers uses **`classify_sse_control_outcome`**
  (`control_classify.rs`) with reference vectors in **`fixtures/sse_control_golden.jsonl`**.

- **SSE golden**:
  `./scripts/check-sse-protocol.sh` (server-side classify + **HTTP/SSE failure-path** golden `fixtures/http_sse_failure_path_golden.jsonl`). Client
  AG-UI parser tests live in the Client repo.
When adding a new top-level key consumed by the Web UI: update **`parser_v2.rs`** and **`sse_ag_ui_golden.jsonl`**; if IM/V1 still needs the key,
  also update **`control_classify.rs`** and **`sse_control_golden.jsonl`**.

---

## Appendix: AG-UI protocol (v2, in development)

CrabMate is incrementally migrating from its custom SSE control-plane protocol (v1, the main body of this doc)
  to the [AG-UI protocol](https://docs.ag-ui.com/concepts/events) (v2). The two formats coexist during migration.

### Wire format

AG-UI events are single-line JSON without a `v` wrapper or `SseMessage` envelope:

```json
{"type":"RUN_FINISHED","threadId":"th-1","runId":"run-1"}
```

The `"type"` field discriminates event kind (`SCREAMING_SNAKE_CASE`).

### Lifecycle

| Event | Meaning |
|-------|---------|
| `RUN_STARTED` | Turn started (first frame) |
| `RUN_FINISHED` | Turn completed → frontend drains then `on_done` + `saw_stream_ended` (see terminal order below). Optional CrabMate field **`tiktokenPromptTokens`** (same shape as v1 `stream_ended.tiktoken_prompt_tokens`; usually already sent via `conversation_saved`, kept as fallback) |
| `RUN_ERROR` | Turn failed → frontend `on_error` + `saw_stream_ended` |

**CUSTOM `stream_draining`**: model/tools finished; persistence in progress;
  **not** terminal. Official Web may enter Draining UI early without setting `saw_stream_ended`; body must still be fully read.

**Terminal event order (Phase E1, current server)**

- **Server (new order)**: optional **`stream_draining`** → persist → **`conversation_saved`** → (optional `STATE_SNAPSHOT`)
  → **last** `RUN_FINISHED` / `RUN_ERROR`. The first frame no longer carries `terminal_order`
  (B4/P3 removed that soft field); the terminal order is **always** the new one and `SSE_PROTOCOL_VERSION` is unchanged.
- **Official Web (single order)**: still keeps reading after `RUN_FINISHED`;
  ~~also accepts the legacy order (`conversation_saved` after `RUN_FINISHED`)~~ that compat was removed in
  `crabmate-client` (#1338 E4/S4). At most one `on_done`, driven by body completion.
- **Post-terminal gate (E4/S1, `#1338`)**: business frames emitted after a terminal are **no longer delivered** —
  `sse::stream_hub` decides before allocating `seq`, so a rejected frame takes no sequence number, never enters the
  resume ring and is never broadcast (`stream_resume` therefore sees no gap). `RUN_ERROR → RUN_FINISHED`
  (cancel / conflict / failure teardown) and `tool_job_finished` are allow-listed.
  See **`docs/Turn布局设计.md` §16.5 E4**.
- **Server self-check (telemetry)**: dropped frames are counted as `event_after_terminal_count` / `repeated_terminal`;
  per-stream totals are logged as `terminal_order_summary` when the stream closes.
  `RUN_ERROR` followed by `RUN_FINISHED` does **not** count as a repeated terminal
  (tracked separately as `error_then_finished`). See **`docs/Turn布局设计.md` §16.6**.

### Tool calls

| Event | Meaning |
|-------|---------|
| `TOOL_CALL_START` | Tool declared (name + id). Optional CrabMate fields **`summary`** / **`argsPreview`** / **`arguments`** (same sources as the v1 `tool_call` frame; `arguments` may be omitted when `sse_tool_call_include_arguments` is off; **`summary` is omitted when it cannot be derived**, see "Tool summary invariant") — the frontend can render the argument summary right at START (e.g. the `run_command` command-line card) without waiting for `TOOL_CALL_RESULT` |
| `TOOL_CALL_ARGS` | Tool arguments |
| `TOOL_CALL_END` | Tool declaration end |
| `TOOL_CALL_RESULT` | Tool result (`metadata.partial` = `true` → output fragment) |

### Text messages (reserved)

`TEXT_MESSAGE_START` / `CONTENT` / `END`,
  `REASONING_MESSAGE_START` / `CONTENT` / `END` are standard AG-UI events recognised by the frontend parser but **not currently emitted by the
  backend**.

### CUSTOM extension events

CrabMate-specific events use `{"type":"CUSTOM","customType":"…","data":{…}}`:

| `customType` | Corresponding v1 event | Frontend callback |
|-------------|------------------------|-------------------|
| `tool_running` | `tool_running` | `on_tool_status` |
| `parsing_tool_calls` | `parsing_tool_calls` | `on_parsing_tool_calls` |
| `assistant_answer_phase` | `assistant_answer_phase` | `on_assistant_answer_phase` |
| `turn_segment_start/end` | `turn_segment_start/end` | `on_turn_segment_start/end` |
| `turn_tool_phase_end` | `turn_tool_phase_end` | `on_turn_tool_phase_end` |
| `workspace_changed` | `workspace_changed` | `on_workspace_changed` |
| `command_approval` | `command_approval_request` | `on_approval` |
| `clarification_questionnaire` | `clarification_questionnaire` | `on_clarification_questionnaire` |
| `thinking_trace` | `thinking_trace` | `on_thinking_trace` |
| `timeline_log` | `timeline_log` | `on_timeline_log` |
| `conversation_saved` | `conversation_saved` | `on_conversation_revision` (`data.revision`; optional **`data.tiktokenPromptTokens`** → status-bar context meter) |
| `plan_artifact` | `plan_artifact` | `data.planId` / `data.steps[]` / `data.revision` / `data.noTask` (`#1660`; camelCase in `data`, same semantics as the snake-case v1 `plan_artifact`) |
| `stream_draining` | `stream_draining` | `on_stream_draining` → Draining UI (keeps abort/resume; does not set `saw_stream_ended`) |
| `chat_ui_separator` | `chat_ui_separator` | Ignored |
| `sse_capabilities` | `sse_capabilities` | Ignored |
| `stream_heartbeat` | — (no v1 counterpart) | Ignored (idle heartbeat, `data:{}`; **no `id:`**, not in `stream_resume` replay, #1620) |

**`data` fields of `command_approval`** (camelCase keys;
  semantics identical to v1 `command_approval_request`. Public parse type **`cm_sse_protocol::CommandApprovalData`** — converted from the snake-face
  `CommandApprovalBody` via `From`; absent keys serialize as `null`, **not omitted**):

| Field | Type | Description |
|-------|------|-------------|
| `command` | string | Command name (argv0 such as `curl` when `run_command` is not allowlisted) |
| `args` | string | Argument string without argv0; empty when there are none |
| `allowlistKey` | string \| null | Key written to the permanent allowlist; absent defaults to `null` (key kept, not omitted) |

### State sync

| Event | Meaning |
|-------|---------|
| `STATE_SNAPSHOT` | Full turn state snapshot at tool-batch boundaries (minimal payload currently; extensible) |
| `STATE_DELTA` | State delta (reserved) |

### Switching mechanism

- `POST /chat/stream` body: optional `client_sse_protocol`; production default is **v2 (AG-UI)** with **`V2Encoder`**
- Web UI consumes via **`parser_v2.rs`**; V1-shaped classification (`classify_sse_control_outcome`) remains for non-Web consumers.
- Version constant: `SSE_PROTOCOL_VERSION=2`

### Golden test

AG-UI event classification by V2Parser is validated in `fixtures/sse_ag_ui_golden.jsonl`,
  driven by the `golden_ag_ui_v2_parser_matches_expected` test in Client `frontend/src/api/chat_stream/parser_v2.rs`.

## Contract tests (`crabmate_tool` history envelope)

- **`src/cm_tools/fixtures/tool_result_envelope_golden.jsonl`**: each line `description<TAB>single-line JSON` (`#` lines are comments);
  round-trip via **`tool_result::normalize_tool_message_content`** + **`NormalizedToolEnvelope::encode_to_message_line`**.
- **Rust**: `cargo test tool_result_envelope_golden`.

---

Maintainers: tables should match code; if they drift,
  treat **`protocol.rs` + Client `frontend/src/api/chat_stream/parser_v2.rs`** as authoritative and fix this doc.
