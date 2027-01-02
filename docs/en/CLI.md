**Languages / 语言:** [中文](../命令行与路由.md) · English (this page)

# CLI and subcommands

Help: `crabmate --help`, `crabmate help`,
  `crabmate help <subcommand>` (same as `--help`). Root **after_help** cross-references **`docs/命令行契约.md`** and **`docs/SSE协议.md`**. **Global
  options** go **before** the subcommand: `--config`, `--workspace`, `--no-tools`, `--llm-context-tokens`,
  `--log`. An explicit subcommand is required (e.g. `serve`); bare `cargo run` no longer defaults into dialogue.

**Official terminal**: Client **`crabmate-tui`** (HTTP/SSE to this repo’s **`serve`**;
  LLM keys on the client). In-process **`chat` / `repl` / `tui` are hard-deleted** (D2.1 entry + D2.2
  implementation—[`design/client_shell_split.md`](../design/client_shell_split.md) §2.5).

**Script contract** (exit codes, `tool-replay`; legacy `chat --output json` shape is historical only): [`CLI_CONTRACT.md`](CLI_CONTRACT.md).

**Language of CLI output**: **`--help`, `doctor`, `config get/show`, error messages and logs are Chinese** — the CLI is not
localized (no English help). This page (and `docs/en/` in general) describes **behaviour**; the Chinese docs are the
fuller reference.

## Man page (troff / `man`)

- **Source tree**: Pre-generated **`man/crabmate.1`** and **`man/crabmatectl.1`** (troff), both aligned with the current `clap` definitions;
  the **Debian `.deb`** installs them to **`/usr/share/man/man1/`** (see root `Cargo.toml` `[package.metadata.deb] assets`).
- **Regenerate** (after adding/removing subcommands or global flags): `cargo run --features gen-man --bin crabmate-gen-man`,
  then commit the updated `man/crabmate.1` **and** `man/crabmatectl.1` (one run writes both;
  the second page comes from the same clap definition as the `crabmatectl` binary).
- **Version bumps**: do **not** edit the version strings by hand — `make set-version VERSION=X.Y.Z[-pre]` (`scripts/set-version.sh`)
  rewrites `[package] version`, re-resolves `Cargo.lock`, regenerates `docs/openapi.json` and both man pages,
  and prints the `CHANGELOG.md` heading skeleton; `scripts/check-version-sync.sh` (pre-commit + `ci.yml`) asserts all four stay equal (#1269).
- **Granularity (important)**: these are **single pages** — top-level options and subcommand names only (**not** each subcommand's own flags;
  use `crabmatectl start --help`,
  since `-h` is always newer than the man page). Changing a subcommand's flags therefore needs **no** regeneration and produces **no** diff;
  only top-level options or subcommand additions/removals change the output.
- **`cargo install crabmate`** (crates.io **stable `0.8.0`**, default **`server`**; git tag **`v0.8.0`** matches this package):
  does **not** install man into `MANPATH` by default;
  copy `man/crabmate.1` and `man/crabmatectl.1` to `.../share/man/man1/` and run `mandb` (distro-dependent),
  or prefer **`cargo deb`** / distro packages.

## Subcommand overview

| Subcommand | Description |
|------------|-------------|
| `serve` | HTTP API (always API-only, never hosts a SPA; port **8080**). With **`bearer`**, may **start without `API_KEY`** (the chat key lives on the Client as `client_llm`); Web API shared secret / bind gates / insecure-switch conditions: see **Common options** below and **`docs/en/CONFIGURATION.md`**. |
| `bench` | Batch eval: `--benchmark`, `--batch`, etc. |
| `config` | Config + **`API_KEY`** status self-check; subcommands **`get <key>`** (which layer wrote that key, what value, where) and **`show --effective [--json]`** (effective values + provenance of the watched keys, #1640 — same source as `doctor`'s config-layer block). No subcommand = the original single check line |
| `doctor` | Local diagnostics (**no** `API_KEY`): **conclusion first, ≤ 15 lines** by default (`--verbose` = every block, `--json` = machine-readable, #1639); includes the **two-gate context comparison** (token `trigger` vs message-count equivalent, which fires first, #1342) and **conversation-layout coverage** (legacy-row ratio). |
| `web-bearer` | **`status` / `set` / `clear`**: system keyring Web API shared secret (same slot as Web **`/user-data/secrets/web-api-bearer`**; **no** `API_KEY`). Prefer **`set --stdin`**, **`set --from-env`** (reads **`CM_WEB_API_BEARER_TOKEN`**), or interactive hidden prompt (no args); a positional `TOKEN` lands in shell history/`ps` (compat only). When TOML / **`CM_WEB_API_BEARER_TOKEN`** are empty, **`serve`** loads from here; toggling empty↔non-empty still requires a **`serve` restart** to mount/unmount the auth middleware. Browsers must still save the **same** string under **Settings → Web API shared secret**. |
| `models` | `GET …/models` (needs `API_KEY`). |
| `probe` | Probe models endpoint (needs `API_KEY`). |
| `save-session` | Export JSON/Markdown from session file to workspace **`.crabmate/exports/`** (same shape as Web; **no** `API_KEY`). `--format json|markdown|both` (default `both`), optional `--session-file`. Alias **`export-session`**. |
| `tool-replay` | Extract **tool-call timeline** from session JSON as fixture, or **replay tools** from fixture via `run_tool` (**no** LLM; **no** `API_KEY`). See “Tool replay fixture” below. |
| `sse-replay` | Replay AG-UI events from a **`sse-replay-events.jsonl`** recording and project them into Web block-layout rows (**no** `API_KEY`). **`--format`** takes `rows` (default, projected rows) or `canonical` (canonical Turn state); **`--job_id N`** limits output to one job (`0` = all). |
| `mcp list` | Read-only list of in-process MCP sessions from user-data `mcp_servers.json` (stdio / remote) and merged OpenAI tool names (**no** `API_KEY`). If no chat has run yet, **`mcp list --probe`** tries one connection. |
| `plugin init` | Generate a dynamic tool template under workspace **`plugins/*.json`** (name must use `dyn__` prefix); default output path is `plugins/<name-without-prefix>.json`. |
| `plugin list` | List dynamic tool files, tool names, commands, and validation status (OK/FAIL); use `--json` for structured output, or `--jsonl` for line-oriented pipelines. |
| `plugin validate` | Validate dynamic tool definitions (scan `plugins/*.json` by default, or a single file via `--file`); checks JSON shape and whether `command` is in `allowed_commands`; use `--json` for structured output, or `--jsonl` for line-oriented pipelines. |
| `workflow compile` | Compile **`workflow_spec` v2** YAML (or a `.md` containing a `` ```crabmate-workflow `` block) into the `{"workflow":{…,"nodes":[…]}}` JSON used by **`workflow_execute`**, printing it to stdout (**no** `API_KEY`). Tutorial: **`docs/工作流编写教程.md`**; examples: **`examples/workflows/`**. |
| `workflow validate` | Same compile, then author-level JSON Schema + DAG topology and tool-argument validation; human-readable summary by default, `--json` emits `author_spec_version`, `author_mode` and the layer table. |
| `workflow run` | Compile and **run** a workspace workflow file (equivalent to Agent `workflow_execute` + **`workflow_file`**; **no** `API_KEY`). E.g. `cargo run -- workflow run examples/workflows/ci.yaml`. |
| `mcp serve` | Run an **MCP server** on **stdin/stdout** (default) or **TCP port** (`--port N`), exposing CrabMate built-in tools (`tools/list` / `tools/call` → **`tools::run_tool`**; **no** `API_KEY`). Working directory follows global **`--workspace`** / config **`run_command_working_dir`**. JSON-RPC uses **stdout** (stdio mode) or TCP stream; use **stderr** for human messages. **`--no-tools`**: advertise an empty tool list. **`--port`**: TCP port number (default `0` for stdio mode), binds `127.0.0.1`. **No transport auth**: trusted local or SSH-tunnel integration only; same capability as `run_command` allowlist, workspace path rules. TCP mode enables remote development via SSH port forwarding. |
| `e2e` | Real-LLM end-to-end tests: run preset scenarios and produce a structured report (needs `API_KEY`). **`--mode real` / `record` / `replay`** (default `real`), **`--output-dir DIR`**, **`--recordings-dir DIR`**. See [`docs/真实LLM-E2E.md`](../真实LLM-E2E.md). |

## Log levels

Without `RUST_LOG`: `serve` defaults to **info**; `bench` / `config` / `mcp` / `web-bearer` / `save-session` (and alias `export-session`)
  / `tool-replay` / `plugin` / `workflow` / `doctor` and other subcommands default to **warn**. Use `RUST_LOG` or `--log <FILE>`.

## Message pipeline debug logs

With `RUST_LOG=crabmate=debug`, each model call prints **`message_pipeline session_sync`** summary; finer:
  `RUST_LOG=crabmate::message_pipeline=trace`. Cumulative hits: **`GET /status`**; implementation: `src/agent/message_pipeline/`.

## Legacy usage

**Removed**: legacy flat flags without a subcommand (**`--serve`**, **`--dry-run`**, **`--benchmark` / `--batch` / `--resume`**, etc.)
  are **no longer** mapped to subcommands—write **`serve` / `config` / `bench`** explicitly,
  otherwise clap reports a missing subcommand. Bare argv / **`--query`** / **`--stdin`** are likewise **no longer** mapped to `chat` or
  default-inserted as `repl`.

The only remaining argv normalization is the **`help` subcommand**: `crabmate help` → root `--help`;
  `crabmate help <known-subcommand>` → that subcommand's `--help` (see `tests/fixtures/cli/help_normalize.json`).

## Common options

| Option | Description |
|--------|-------------|
| `--config <path>` | Config file (prefer before subcommand) |
| `--host <ADDR>` | With `serve` |
| `--port <PORT>` | With `serve`: listen port (default 8080). **The positional `PORT` was removed** (#1638); `--port 0` picks an OS-assigned free port, and the startup log / **`--web-ready-json`** **`port`/`url`** use **`local_addr()`** after bind |
| `--web-ready-json` | With `serve`: after listen succeeds, print one **`web_ready`** JSON line to **stdout** (`{"event":"web_ready","host":"…","port":…,"url":"http://…/","auth_enabled":…,"instance_id":…}`; **`instance_id`** comes from **`CM_INSTANCE_ID`** and is `null` when unset) for scripts/tools; the desktop shell **no longer** depends on it |
| `--desktop-ready-json` | **Legacy alias** of `--web-ready-json` (still accepted, deprecated; the primary name switched in #1638) |
| `--yes` | With `serve`: skip the command allowlist (`allowed_commands` → `*`), so **`run_command` no longer checks the command name** and allows everything. Trusted/isolated (container or dedicated host) environments only; does **not** affect workspace-external path approval or argument safety checks |
| `--workspace <path>` | Override initial workspace |
| `--no-tools` | Disable tools |
| `--llm-context-tokens <N>` | Override **`[agent] llm_context_tokens`** / **`CM_LLM_CONTEXT_TOKENS`** (`0` = do not override) |
| `--log <FILE>` | Log file + stderr mirror |
| `--verbose` | With `doctor`: print **every** block (default is conclusion + key lines only, ≤ 15 lines) |
| `--json` | With `doctor` / `config show`: **single-line** machine-readable JSON. `doctor`: `schema`=`crabmate.doctor.v1`, `verdict`, `blocks` (keys match the `--verbose` blocks 1:1); `config show --effective`: `schema`=`crabmate.config.effective.v1`, `keys[]`. Secrets are only "set / unset". `--json` wins when combined with `--verbose` |

> **`config`**: no subcommand = the config check line. The bare **`--dry-run`** was removed along with the flat flags,
> and `config --dry-run` is no longer accepted. Subcommands (#1640): **`config get <key>`** (which layer wrote it, what
> value, where) and **`config show --effective [--json]`** (effective values + provenance of the watched keys).
> `config get` reports the **written** value, not a `finalize()`-derived one — see **`docs/en/CONFIGURATION.md`**.

> **Removed (D2.1)**: global **`--agent-role`**,
> and chat/repl-only **`--query` / `--stdin` / `--output` / `--no-stream`**. Use Client **`crabmate-tui`** or Web;
> roles via request body / Web **`agent_role`**.

## Benchmark (`bench`)

Planning for benchmark features and testing: **`docs/基准测试规划.md`** (kept separate from general CLI product notes).

| Option | Description |
|--------|-------------|
| `--benchmark <TYPE>` | `swe_bench`, `gaia`, `human_eval`, `generic` |
| `--batch <FILE>` | Input JSONL (`human_eval` rows need `humaneval_test` and `entry_point`; see **`docs/基准测试规划.md`** §5) |
| `--batch-output <FILE>` | Default `benchmark_results.jsonl` |
| `--task-timeout <SECS>` | `0` = no limit |
| `--max-tool-rounds <N>` | `0` = **no** round cap (**does not** disable tools); use global **`--no-tools`** to disable |
| `--resume` | Skip existing `instance_id` |
| `--bench-system-prompt <FILE>` | Override system |

HumanEval adapter prepends a “complete the function body, do not ask” instruction and a system suffix. Convert the official JSONL, run `bench`,
  then score with Python 3 (**executes model-generated code** — sandbox if needed). Prefer global **`--no-tools`** (`--max-tool-rounds 0` is not
  enough):

```bash
python3 scripts/humaneval_official_to_crabmate_jsonl.py --input HumanEval.jsonl --output tasks.jsonl
cargo run -- --no-tools bench --benchmark human_eval --batch tasks.jsonl --batch-output results.jsonl
python3 scripts/humaneval_score_benchmark_results.py --tasks tasks.jsonl --results results.jsonl
```

## Examples

```bash
cargo run -- serve
cargo run -- --config /path/to/my.toml serve
RUST_LOG=debug cargo run -- --log /tmp/crabmate.log serve
cargo run -- serve --port 3000
cargo run -- --workspace /path/to/project serve --port 8080
cargo run -- serve --host 0.0.0.0            # mind auth & safety
cargo run -- serve --host 127.0.0.1 --port 0 --web-ready-json   # optional: print web_ready for scripts (legacy alias: --desktop-ready-json)
cargo run -- --no-tools serve
cargo run -- bench --benchmark swe_bench --batch tasks.jsonl --batch-output results.jsonl --task-timeout 600
cargo run -- config
cargo run -- doctor                              # conclusion first, ≤ 15 lines
cargo run -- doctor --verbose                    # every block
cargo run -- doctor --json | jq .verdict         # machine-readable (schema=crabmate.doctor.v1)
cargo run -- save-session
cargo run -- save-session --format json --workspace /path/to/proj
```

## `save-session`

Reads **`<workspace>/.crabmate/tui_session.json`** by default (`--workspace` and global `--config` before subcommand),
  writes timestamped **`chat_export_*.json`** / **`chat_export_*.md`** under **`<workspace>/.crabmate/exports/`** (schema / Markdown titles shared via
  **`src/cm_chat_export`**). JSON envelope (**required** fields): `schema` (`crabmate.chat_session`),
  `schema_version` (currently **`2.0.0`**), **`projection`** (**`raw`**: full OpenAI-shaped `Message` from CLI/`save-session`/session files;
    **`display`**: ops display projection — **not** valid **`tool-replay`** input), `version`,
  `messages`. Markdown / `display` **tool sections** use envelope summaries or truncated raw text and are **not** guaranteed to match Web tool cards
    character-for-character (pixel tool cards live in Client `crabmate-tool-card`). Legacy JSON missing envelope keys is **rejected**. See
    `src/cm_chat_export`, `src/cm_runtime/chat_export.rs`,
  Client `frontend/src/session_export.rs`. Each stdout line is the absolute path of a written file for scripts.

## `tool-replay` (tool timeline fixture)

Reproduce **tool call order and arguments** from a chat, or **regression-compare** outputs vs recorded `tool` messages.

- **`export`**: Scan **`ChatSessionFile`** (same shape as `save-session` / Web export) for `assistant.tool_calls` and following `role=tool` messages;
  write **`tool_replay_YYYYMMDD_HHMMSS.json`** to **`.crabmate/exports/`** (or `--output`). Top-level: `version`, `source: "crabmate-tool-replay"`,
  optional `note`, **`steps`** (`name`, `arguments`, `tool_call_id`, optional **`recorded_output`**).
- **`run`**: For each `step`, call **`tools::run_tool`** on the current workspace (**real** execution:
  `run_command` / `http_fetch` still obey config and allowlist;
  **no** terminal approval UI—non-whitelist `run_command` fails). With `--compare-recorded`, string equality vs `recorded_output`;
  mismatch → exit code **6**.

```bash
crabmate save-session --format json --workspace /path/to/proj   # get chat_export_*.json
crabmate tool-replay export --session-file /path/to/chat_export_20260101_120000.json --note "bug repro"
crabmate tool-replay run --fixture /path/to/proj/.crabmate/exports/tool_replay_20260101_120500.json
crabmate tool-replay run --fixture ./fixture.json --compare-recorded   # CI regression
```

**Safety**: Same trust model as a normal agent turn; use only in **trusted workspaces**; do not run untrusted session fixtures against sensitive directories.

## In-process dialogue entry (removed)

**D2.1**: **`crabmate chat` / `repl` / `tui`** and legacy maps (`--query`, default `repl`, etc.) are **removed from clap**. Official terminal:
  Client **`crabmate-tui`** (HTTP/SSE → **`serve`**); Web / Desktop still use **`POST /chat`** / **`/chat/stream`**.

Still available in this repo:

- **`save-session`** (alias **`export-session`**): export disk session files to **`.crabmate/exports/`** (same shape as Web).
- **`tool-replay`**: extract/replay tool timelines from session JSON (**no** LLM).
- **`bench`**: batch evaluation.
- Web session persistence, approval (SSE + **`POST /chat/approval`**), export: see HTTP routes and Client UI below.

Exit-code constants remain in **`src/runtime/cli_exit.rs`** / [`CLI_CONTRACT.md`](CLI_CONTRACT.md) (mainly **`tool-replay`** today). In-process
  **`runtime/cli/{chat,repl}`** and **`runtime/tui`** were removed in **D2.2**; use Client **`crabmate-tui`**.

Hot reload for **`serve`**: **`POST /config/reload`** (see **`docs/en/CONFIGURATION.md`**).

## Frontend build and Web

Business UI lives in [crabmate-client](https://github.com/noisystreet/crabmate-client) (clone as a sibling first):

```bash
cd "$CRABMATE_CLIENT_DIR" && make frontend
```

`serve` is **always API-only** and never hosts a SPA; browser UIs are hosted from the Client repo (its dev flow or any static server)
  and connect to `serve` over **CORS** (extra Origins: **`CM_WEB_CORS_ALLOWED_ORIGINS`**). **`/`** is 404 while APIs (e.g. **`/health`**) work.

## Main HTTP routes (`serve`)

### HTTP auth matrix

Matches **`src/web/server.rs`**. When **`web_api_bearer_token` / `CM_WEB_API_BEARER_TOKEN`** is non-empty at startup,
  protected routes get the Bearer layer (`Authorization: Bearer` **or** `X-API-Key`). Empty secret → no layer (trusted environments only).

| Class | Paths | Bearer layer | Notes |
|-------|-------|--------------|-------|
| Protected API | `/chat*`, `/conversation/*`, `/workspace*`, `/skills`, `/tasks`, `/github/*`, `/config/*`, `/user-data/*`, `/upload`, `GET /uploads/{filename}`, `/uploads/delete` | **Yes** (if token non-empty at start) | See configuration docs |
| Public system | `GET /health`, `GET /status` | **No** | **Not** behind Bearer even when configured; isolate via bind/`127.0.0.1`/firewall/proxy |
| Spec / shell | `GET /openapi.json`, `GET /web-ui` | **No** | |
| Static | `/`, SPA | **No** | |
| E2E | `/e2e/...` | Conditional | **`CM_E2E_FIXTURES=1` only** |

Every `build_app` response includes **`x-request-id`** (echo inbound if valid, else generate). Prefer the response header for correlation;
  **4xx/5xx** JSON **`ApiError.request_id`** matches the header (middleware fills when missing). See **`docs/en/CLI_CONTRACT.md`**.

| Method | Path | Description |
|--------|------|-------------|
| GET | `/openapi.json` | OpenAPI 3.0 spec (`application/json`); aligns with routes below; SSE line semantics in **`docs/SSE协议.md`** |
| GET | `/` | Frontend |
| POST | `/config/reload` | Hot-reload in-memory `AgentConfig` (not SQLite path); body `{}` ok; see **`docs/配置说明.md`** |
| POST | `/config/session/conversation-store` | Switch Web session backing for **this `serve` process** only: **`{"sqlite":true}`** opens SQLite from configured **`conversation_store_sqlite_path`**; **`{"sqlite":false}`** uses **in-memory** storage (**does not** rewrite config files; **restart `serve`** still follows TOML). Same auth as **`/config/reload`**. Success body **`ok`**, **`message`**; failure **400** `SESSION_STORE_SWITCH_FAILED` (e.g. SQLite requested but path empty). |
| POST | `/chat` | JSON chat; optional `conversation_id`, `agent_role` (new server-side session only), `temperature`, `seed`, `seed_policy`. Built-in commands (short-circuited: no model call, not persisted): **`/skills`** / **`/skills list`** returns the skills list (with the **`/<id>`** invocation hint; relative `skills_dir` resolved against the current workspace); **`/btw <question>`** runs a **side question** — answers using the current session context but is **not written to conversation history** and does not grow context, and the model is given **no tools**. It shares the **`chat_queue_max_concurrent`** limit and fails fast with **503 `QUEUE_FULL`** when saturated (no queuing/waiting); the reply is prefixed with a "side question · not saved" marker; the request's **`image_urls`** and clarification answers are honored; **`@` / `file:///`** workspace file references are expanded exactly like a normal turn (a "select a workspace first" hint is returned when none is set); **`/btw`** with no question returns usage. A plain **`/<skill-id> [task]`** message force-injects that skill (failure **`SKILL_INVOKE_FAILED`**). |
| POST | `/chat/stream` | SSE; each event has **`id:`**; headers **`x-conversation-id`**, **`x-stream-job-id`**; optional JSON **`stream_resume`** (`job_id`, `after_seq`) and **`Last-Event-ID`** for reconnect; **410** `STREAM_JOB_GONE` if the job is gone; optional `approval_session_id`, `agent_role` (same). Built-in **`/skills`** / **`/skills list`** and **`/btw <question>`** (side question: not persisted, no tools) return text as a single SSE event; **`/<skill-id> [task]`** force-injects the skill then streams a normal turn. |
| POST | `/chat/stream/{job_id}/cancel` | Cancel an in-flight SSE turn (`job_id` = **`x-stream-job-id`**). Sets the cooperative cancel flag and cancels that turn’s background **`run_command`** jobs. **200** `{ cancelled, background_tools_cancelled }`; **410** `STREAM_JOB_GONE` if the job is gone (same code as **`stream_resume`**; distinguish by route). **Aborting the SSE connection alone does not cancel** (so `stream_resume` can work). |
| POST | `/chat/approval` | Approval: `approval_session_id`, `decision` |
| POST | `/chat/branch` | Branch/truncate: JSON `conversation_id`, `before_user_ordinal` (0-based plain user index), `expected_revision`; server truncates **before** that user message (same as Web “regenerate from here”: resend the user text via `/chat/stream`). Requires persisted conversation and matching `revision` |
| GET | `/conversation/messages` | Read persisted canonical session: query **`conversation_id`**; optional **`limit`** / **`before_index`**; optional **`include_archive`** (**`true`** returns the conversation's already-archived (moved-out-of-canonical) original text in the response **`archive`** field; default **`false`** omits it to keep the body small and stay compatible with old Clients). Response includes **`revision`**, **`title`** (the **effective** title: the explicit one if written, otherwise derived from the first **real** user message — skipping long-term-memory/changelist/first-turn-context injections; whitespace collapsed, truncated to **200** chars; omitted when `title_source == none`, the placeholder is up to the Client) and **`title_source`** (`explicit` / `derived` / `none`; same computation as `PATCH /conversation/{conversation_id}`, so TUI / Web / Desktop read the same string), visible **`messages`**, optional **`archive`** (non-empty only when **`include_archive=true`**; same snapshot row shape as `messages`; always empty on the memory backend, which has no archive), paging fields, optional **`active_agent_role`**, optional **`tiktoken_prompt_tokens`** (legacy pair plus safe-input/component/provider-usage soft fields), optional **`context_artifacts`** (`ModelContextView` replay recipes), and the session-scoped **`layout`** (always present; **`null`** = not persisted). Hidden artifacts are not returned as chat rows; canonical history remains complete. **404** `CONVERSATION_NOT_FOUND` |
| DELETE | `/conversation/{conversation_id}` | Delete a persisted conversation; **idempotent**: **204** whether it exists, is missing, or has expired; invalid `conversation_id` (empty / too long / bad chars) → **400** `INVALID_CONVERSATION_ID`. Server-side record only—does **not** cascade to the Client sidebar index (Client maintains it) |
| PATCH | `/conversation/{conversation_id}` | **Conversation metadata** idle-time writer (currently `title` only; protected, same path as `DELETE`). Body **`{title}`** with **three states**: a string sets the explicit title (`trim`med, then validated — empty / whitespace-only / newline or control chars / over **200 chars** (counted in `char`) → **400** `INVALID_CONVERSATION_TITLE`); **`null`** clears the explicit title and falls back to the derived one (first **real** user message); a **missing field** → **400** `EMPTY_CONVERSATION_TITLE_PATCH` (no guessing: an empty string is **not** "clear"). Same **narrow-column write** as `POST /conversation/state`: never touches messages, never bumps `revision` (renaming cannot turn an in-flight turn's save into `CONVERSATION_CONFLICT`), and the turn-end save cannot overwrite the title; re-writing the same name is idempotent. **200** echoes the **effective** title plus **`title_source`** (`explicit` / `derived` / `none`), identical to `GET /conversation/messages`. Errors: **400** `INVALID_CONVERSATION_ID` / `INVALID_CONVERSATION_TITLE` / `EMPTY_CONVERSATION_TITLE_PATCH`, **404** `CONVERSATION_NOT_FOUND` (no upsert), **500** `CONVERSATION_STORE_ERROR`. **The title is server-authoritative** (the Client sidebar row's `title` becomes a cache: rows bound to a `server_conversation_id` take this endpoint / `GET /conversation/messages`, unbound rows or a 404 fall back to the local value) |
| POST | `/upload` | Multipart upload (protected); returns file URL list (`UploadResponseBody`). Files live beside the session SQLite (`chat_uploads/` next to `conversations.db`; **not** switched by `POST /workspace`). Session still stores **`/uploads/<filename>`** |
| GET | `/uploads/{filename}` | Chat attachment bytes (same auth as other protected APIs; Client fetches with Bearer into a `blob:` URL). Missing → **404** |
| POST | `/uploads/delete` | Delete uploaded files by URL list; JSON **`urls`** (only `/uploads/<filename>` shapes) |
| GET | `/tasks` | Sidebar tasks for current workspace (**in-process memory**, not on-disk workspace files); protected |
| POST | `/tasks` | Replace task list and echo (refreshes **`updated_at`**); protected |
| GET | `/status` | Backend status. With **`?view=shell`** returns `StatusShellView`, which now also carries **`permission_level_default`** and **`permission_level_max`** (two scalars only; the six-axis projection lives on `GET /permission`) |
| GET | `/permission` | **Permission-level projection** (read-only, protected; data source for the Client level selector). Optional **`agent_role`** (role cap; unknown → **400** `INVALID_AGENT_ROLE`) and **`conversation_id`** (missing/expired → **404** `CONVERSATION_NOT_FOUND`; invalid → **400** `INVALID_CONVERSATION_ID`). Response `PermissionView`: `level`, `level_source` (`config` / `persisted`), `ceiling`, `ceiling_source` (`config` / `derived_loopback` / `derived_non_loopback`), `available`, `clamped_by` (`ceiling` / `role` / `session_mode`), `caps` (six axes, same serialization as `self_config_info`'s `permission` section). There is deliberately **no** endpoint that writes `permission_level_max` |
| POST | `/conversation/state` | **Idle-time session intent writer** (protected; design §16.1.1). Body `{conversation_id, permission_level?, session_mode?, agent_role?}` — `conversation_id` required (missing/empty → **400** `INVALID_CONVERSATION_ID`, not axum's 422), at least one of the other three. Writes only the `active_*` intent columns: never touches messages, never bumps `revision`, never changes `updated_at_unix`, so an in-flight turn's CAS save cannot become `CONVERSATION_CONFLICT`; turn-end saves likewise rewrite only the fields that request asked for. Values above the ceiling are accepted as intent and clamped by the per-turn min chain (`clamped_by` explains). Errors: **400** `INVALID_PERMISSION_LEVEL` / `INVALID_SESSION_MODE` / `INVALID_AGENT_ROLE` / `EMPTY_CONVERSATION_STATE_PATCH`, **404** `CONVERSATION_NOT_FOUND` (no upsert), **500** `CONVERSATION_STORE_ERROR` on storage failure. Response echoes the written `active_*` plus the same `PermissionView` |
| GET | `/workspace` | Workspace list |
| POST | `/workspace` | Set Web workspace root: JSON `{"path":"/abs/dir"}` or project-pool mode `{"project":"my-app"}`; omit `path` or use empty string to reset to default (`run_command_working_dir`); path must exist and lie under `workspace_allowed_roots` |
| GET | `/workspace/projects` | Whether the project pool is enabled and the list of project names (`enabled`, `pool_path`, `projects`); `enabled=false` when `web_workspace_pool` is unset |
| POST | `/workspace/projects` | Open or create a named project workspace: JSON `{"name":"my-app","create":true}`; on success switches the current session workspace and returns `path` |
| GET | `/workspace/pick` | Legacy stub: always `{"path":null}`; Web **File** menu opens the project picker when `web_workspace_pool` is set, otherwise browser `prompt` for an absolute path; Tauri uses a native folder dialog |
| GET | `/workspace/profile` | Project profile Markdown (pulled on demand by the Web sidebar; **not part of first-turn context injection**; gated by `project_profile_inject_enabled` and `project_profile_inject_max_chars` — an empty body is returned when the flag is off or the cap is `0`) |
| GET | `/workspace/git` | Read-only git status projection for the current workspace (branch + dirty summary + optional file list). Always **200**; availability is in **`state`** (`ok` / `not_a_repo` / `git_unavailable` / `failed`, the last with a **`reason_code`**). **`head.kind`** is `branch` or `detached` — a detached HEAD has **no** `name` key (never an empty branch name); `oid` is always present (`null` on a repo with no commits). **`dirty`** means "uncommitted changes under the current workspace root" and does **not** claim the whole repository is clean: everything is cropped to the workspace root, so records outside it are dropped. `counts` is per-category (`staged` / `unstaged` / `untracked` / `conflicted` / `total`) — one file can be both staged and unstaged, and an untracked directory is folded into one `kind=dir` entry. **`files=true`** adds **`files`** (`items` / `truncated` / `limit`=500): one entry per porcelain v2 record, **`path`** is workspace-root-relative and **never quoted or escaped** (`newdir/` → `newdir` + `kind=dir`; the root itself → `.`), and the four booleans map 1:1 onto `counts` (`items.len() == counts.total` whenever `truncated` is false). When **`truncated`** is true, `items` holds only the first `limit` records while `counts.total` stays the full count. **`untracked_mode`** echoes the counting mode (always `folded` today). The cache keeps the **full** list and `files` is stripped on the way out, so a request without the flag never poisons a later `?files=true`. Server caches for **2 s** (`source` = `probe` / `cache` / `stale_cache`); **`refresh=true`** skips the cache read but still writes it. Deliberately **stricter** than the tool-card preview, which falls back to raw text: `--porcelain=v2 --branch -z` only, with `core.quotePath` / `status.renames` / `core.fileMode` pinned, and the crop comes from `rev-parse --show-prefix` — no human-readable/locale parsing |
| POST | `/workspace/git/stage` | **Stage (`git add`)** (protected). Body **`{paths?, all?}`** — **pick exactly one**: `paths` = workspace-root-relative paths (same shape as `files[].path` in `GET /workspace/git?files=true`), or `all: true` = `git add -A -- .` (cwd = workspace root, so **only** that subtree). Both / neither / empty `paths` → **400** `GIT_STAGE_REQUEST_INVALID`; each path first goes through the existing workspace path rules (`WORKSPACE_PATH_INVALID` / `WORKSPACE_PATH_EMPTY`), and a path containing **U+FFFD** or **leading/trailing whitespace** → **400** `GIT_PATH_UNSUPPORTED` (non-UTF-8 filenames are only lossy-decoded, and trimming a padded path would hit a *different* file — neither is ever written back: stage those in a terminal); not a repo → **400** `GIT_NOT_A_REPO`; git missing → **400** `GIT_UNAVAILABLE`; non-zero `git add` → **400** `GIT_STAGE_FAILED`; timeout (60 s) → **504** `GIT_STAGE_TIMEOUT` (**unknown outcome** — re-read `GET /workspace/git` to confirm). Workspace unset → **400** `WORKSPACE_NOT_SET`; workspace root outside the allowed roots / unusable → **400** `WORKSPACE_OUT_OF_ROOTS` (same code as the `GET` `reason_code`, message carries no absolute paths). **200** `{staged, status}`: `staged` = the pathspec actually handed to `git add` (always `["."]` for `all`), `status` = a **post-stage** re-probe in exactly the `GET /workspace/git` shape, **always including** `files`, and it also writes the projection cache. Same permission tier as the other workspace write routes (Bearer + path sandbox); it does **not** consult `permission_level`. Design: `docs/design/workspace_git_write_routes.md` |
| POST | `/workspace/git/commit` | **Commit (`git commit`)** of what is already staged (protected). Body **`{message}`** (required; trimmed only at both ends, fed to git over **stdin** as `git commit --file=- --cleanup=whitespace`). Never an empty commit, never an implicit `add -A`, never a synthesized identity, never a commit on a detached HEAD, and `--no-verify` is **never** used. Four **distinct** refusals: blank / whitespace-only → **400** `GIT_COMMIT_MESSAGE_EMPTY` (> 10000 chars → **400** `GIT_COMMIT_MESSAGE_TOO_LONG`); nothing staged → **409** `GIT_COMMIT_NOTHING_STAGED` (same projection as `GET /workspace/git`); git identity unusable (judged by `git var GIT_AUTHOR_IDENT`) → **409** `GIT_IDENTITY_UNCONFIGURED`; detached HEAD → **409** `GIT_HEAD_DETACHED`. Plus: unmerged index → **409** `GIT_INDEX_CONFLICTED`; merge / rebase / cherry-pick in progress → **409** `GIT_OPERATION_IN_PROGRESS` (the marker file is named in the message). On non-zero `git commit` the outcome depends on whether HEAD moved: **unchanged** → **409** `GIT_COMMIT_FAILED` (definitely not committed); **moved** → **409** `GIT_COMMIT_UNKNOWN` (may have committed) — both carry a truncated git / hook output snippet (≤ 800 chars) in `details[]` under `code = GIT_OUTPUT`; timeout (300 s) → **504** `GIT_COMMIT_TIMEOUT` (**unknown outcome**; re-read `GET /workspace/git` — a timeout is never reported as committed). Workspace unset → **400** `WORKSPACE_NOT_SET`; workspace root outside the allowed roots / unusable → **400** `WORKSPACE_OUT_OF_ROOTS` (message carries no absolute paths). **200** `{oid, short_oid, status}`: `oid` / `short_oid` identify the new commit, `status` is a **post-commit** re-probe (with `files`, cache refreshed). Same permission tier as above. Design: `docs/design/workspace_git_write_routes.md` |
| GET | `/workspace/changelog` | Session workspace changelist (optional `conversation_id` query; same body as **`session_workspace_changelist`** model injection, read-only). Response carries `revision` + `markdown` + **`files`** (a **structured** projection: path + `status` = `added` / `modified` / `deleted` / `unchanged` + **`hunk_count`** (number of `@@` hunks in the current diff = the index range accepted by `hunks` restore; always `0` unless `modified`), in first-touch order; read together with `markdown` in one lock, and **not** subject to the `session_workspace_changelist_max_chars` markdown budget; `files` is bounded **by count** (`files_limit` = 500) instead, and the two budgets never crop each other: **never a silent truncation** — `files_total` is the full count and `files_truncated` = `files.len() < files_total` (dropped entries don't even get a `hunk_count`). Per-path unified diff comes from `GET /workspace/changelog/diff` (on demand) |
| GET | `/workspace/changelog/diff` | **Per-path unified diff (on demand, read-only, protected)**: `?path=<p>` (required, the `files[].path` string) + optional `conversation_id`. **200** `{revision, path, status, hunk_count, diff, diff_truncated}`. `diff` comes from the **same generator** as the markdown block (`unified_diff_for`: `context_radius(3)` + `a/<path>` / `b/<path>` headers), so its `@@` count **equals** `hunk_count` when **not truncated** (the index range accepted by `hunks` restore); the cap is **6000 chars** and truncation sets `diff_truncated` (a prefix is returned, never an empty string) — when truncated, `@@` may be **fewer** than `hunk_count` (the latter is computed over the whole file), so don't align `hunks` indices against a truncated diff. **`path` is neither trimmed nor normalized** (the changelist key is the path the write tool reported — `" a.txt"` and `"a.txt"` are two files): a miss → **404** `CHANGELOG_PATH_NOT_FOUND`, missing or empty → **400** `WORKSPACE_PATH_EMPTY`; the endpoint only does a map lookup and **no path resolution** (no traversal surface, and entries dropped by `files_limit` can still be fetched individually). `revision` has the same meaning as in `GET /workspace/changelog` (tells you whether this diff matches the list you just fetched). Other errors: **400** `INVALID_CONVERSATION_ID` / `WORKSPACE_CHANGELIST_DISABLED`. Same permission tier as the other workspace read routes (Bearer + path sandbox); it does **not** consult `permission_level`. Design: `docs/design/workspace_changelist_structured.md` |
| POST | `/workspace/changelog/restore` | **Restore the changelist's paths back to their first-touch-in-session baseline** (protected; does not touch git — works in non-git workspaces too). Body **`{conversation_id?, expected_revision, paths? | hunks?}`** — two granularities, **pick one** (both → **400**): **`paths`** = whole files (default all; every path must be in the changelist); **`hunks`** = `[{path, indices}]` (indices come from `files[i].hunk_count`, same grouping as the `@@` blocks in `markdown`; **only `modified`** files; out-of-range / non-modified / empty `hunks` / empty `indices` → 400; repeating a path unions its indices; the result is a **mixed** file, `current` follows it and the response reports it in **`hunks_restored`**). `expected_revision` must be the `revision` returned by `GET /workspace/changelog`, otherwise **409** `CHANGELIST_REVISION_MISMATCH` (also when the changelist advances during validation). Semantics: no `baseline` (file created in session) → **delete** it; no `current` (deleted in session) → write the baseline back; disk already equals baseline → `skipped` (idempotent). **All-or-nothing**: disk is checked per path first (must equal the recorded `current`, or already equal `baseline`); any mismatch → **409** `RESTORE_CONFLICT` (conflicting paths named in the message) and **not a single file is written**. **200** `{revision, restored[], deleted[], skipped[], hunks_restored[], residual?}` (`revision` bumps once only when something actually changed; `residual` = paths still dirty in the workspace that are **not** in the changelist, best effort, key omitted for non-git workspaces — it only says "the workspace is still dirty", **not** "you are back to the pre-session state": changes made by `run_command` etc. never enter the changelist). **Only changelist paths are restored.** The changelist is **persisted with the session store** (`crabmate_changelist` table, same DB as `conversation_store_sqlite_path`, same TTL pruning), so restoring still works after `serve` restarts; the in-memory backend does not persist. Same permission tier as the existing workspace write routes (Bearer + path sandbox); it does **not** consult `permission_level` (that governs agent-turn tools). Other errors: **400** `INVALID_CONVERSATION_ID` / `INVALID_RESTORE_PATHS` (unknown path, non-modified hunk target, out-of-range index, both modes given) / `WORKSPACE_CHANGELIST_DISABLED` / `WORKSPACE_UNAVAILABLE`; **500** `RESTORE_WRITE_FAILED` / `RESTORE_DELETE_FAILED` (writes already applied are not rolled back) |
| POST | `/workspace/search` | In-workspace text search; JSON **`pattern`** (required), optional **`path`**, **`max_results`**, **`case_insensitive`**, **`ignore_hidden`** (see OpenAPI **`WorkspaceSearchBody`**); response **`output`**, may stay **200** with **`error`** on tool failure |
| GET | `/workspace/file/raw` | Raw **image bytes** in the workspace (`path` relative; **png/jpg/jpeg/webp/gif** only, no svg; 8 MiB cap; same auth as other protected APIs). Used so chat Markdown `![alt](plots/a.png)` can be fetched with Bearer and shown as a `blob:` URL. Do **not** copy workspace files onto `/uploads` |
| GET | `/workspace/file/download` | Raw **file bytes** of any type including PDF (`path` query; **16 MiB** cap, same as `PUT /workspace/file/raw`; `Content-Type: application/octet-stream`). Used by Client **Save to this device**. Do **not** use `GET /workspace/file/raw` (image allowlist returns **415** `WORKSPACE_IMAGE_UNSUPPORTED`) or `GET /workspace/file` (UTF-8 JSON; binary decode fails) |
| GET | `/workspace/dir/archive` | Zip a workspace **directory** (`path` relative; omit/empty = workspace root; **no** symlink follow; **16 MiB** uncompressed, **256** files, depth **24**). `Content-Type: application/zip`. For saving a folder; single files still use **`GET /workspace/file/download`**. **No feature gate** (compiled with **`web`**; only needs the `zip` crate) — the **`archive-tools`** feature gates the *model tools* `archive_pack` / `archive_unpack` / `archive_list` only (**off by default**) |
| POST | `/workspace/file/move` | Move/rename a regular **file** (JSON `from`, `to`; optional `overwrite`, `conversation_id`). **204** on success; **409** `WORKSPACE_FILE_EXISTS` without `overwrite`. Records the session changelist like **`move_file`** when enabled. Directories are not supported |
| PUT | `/workspace/file/raw` | Write **raw bytes** (`path` query required; optional `create_only` / `update_only`; any type, **16 MiB** cap and the same HTTP body limit on this route, not the ~220 MiB protected-API default; same as JSON `POST /workspace/file`). **204** on success; **409** `WORKSPACE_FILE_EXISTS` when `create_only` and the file exists. Used by Client OS-file drop onto the workspace tree; do **not** use chat `POST /upload` |
| GET | `/workspace/file` | Read file in workspace (`path` required; optional **`encoding`**, same as `read_file`, default UTF-8 strict; 1 MiB cap) |
| POST | `/workspace/file` | Write file (JSON `path`, `content`; optional **`create_only`** / **`update_only`**) |
| DELETE | `/workspace/file` | Delete file: `path` single file (not directories); or `paths` batch (**comma-separated** relative paths, **up to 32**; rejects the whole batch if any path is invalid, no partial delete from validation; delete phase continues on per-file failure and reports `deleted` / `failed`; use single `path` for names containing commas) |
| POST | `/workspace/dir` | Create dir (JSON **`path`**, optional **`parents`**); or delete dir (JSON **`delete=true`**, **`confirm=true`**, optional **`recursive=true`**, same as **`DELETE`**; frontend falls back to **`POST`** on 404/405) |
| DELETE | `/workspace/dir` | Delete directory (`path` query required; **`confirm=true`** required; non-empty dirs need **`recursive=true`**) |
| GET | `/health` | Health (workspace writable, optional CLI deps; **not** failed for missing process `API_KEY`; Client supplies `client_llm.api_key`) |
| GET | `/user-data/prefs` | Local user preferences JSON (`~/.local/share/crabmate/prefs.json`; see **`docs/design/user_data_dir.md`**). Response header **`ETag: "<revision>"`** carries the same value as the body's `revision` (optimistic locking, #1621). Cross-origin reads need CORS to expose **`etag`** |
| PUT | `/user-data/prefs` | Write back preferences (204, `ETag` = the new revision). Optional **`If-Match: "<revision>"`** for a conditional write: mismatch → **409 `USER_DATA_CONFLICT`** and **nothing written**; absent / `*` = unconditional (old clients unchanged); malformed → 400 `INVALID_IF_MATCH` (#1621). Cross-origin writes need the CORS preflight to allow **`If-Match`** |
| GET | `/user-data/llm-overrides` | Non-secret LLM overrides (response header **`ETag: "<revision>"`** matches the body's `revision`; optimistic locking, #1689) |
| PUT | `/user-data/llm-overrides` | Write back non-secret LLM overrides (204, `ETag` = the new revision). Optional **`If-Match: "<revision>"`** conditional write (same as prefs: 409 `USER_DATA_CONFLICT` / 400 `INVALID_IF_MATCH`, #1689); absent / `*` = unconditional; `saved_models[*].api_key` is stripped before writing |
| GET | `/user-data/secrets/status` | Redacted secret-slot status (no plaintext; `web_api_bearer`) |
| PUT | `/user-data/secrets/web-api-bearer` | Write the Bearer for accessing this service (204; `token` or `api_key` field) |
| GET | `/user-data/workspaces` | Bucketed workspace list |
| GET | `/user-data/workspaces/current/sessions` | Sidebar sessions JSON under the current `POST /workspace` workspace (response header **`ETag: "<revision>"`**, body carries `revision`) |
| PUT | `/user-data/workspaces/current/sessions` | Write sidebar sessions (204, `ETag`). Optional **`If-Match: "<revision>"`** conditional write (same as prefs: 409 `USER_DATA_CONFLICT` / 400 `INVALID_IF_MATCH`, #1621) |
| GET | `/user-data/mcp-servers` | Multi-server MCP config (`mcp_servers.json`; **no** launch plaintext returned—only `has_command` / `has_args` / `has_env` / `has_cwd` / `has_url` / `has_headers` / `has_bearer`; see §4.5) |
| PUT | `/user-data/mcp-servers` | Write back MCP config (204; `slug` recomputed after normalization; empty `command` keeps the on-disk value) |
| POST | `/user-data/mcp-servers/import` | Parse MCP JSON (`mcpServers`) and append to disk; response includes public fields and `warnings` |
| GET | `/user-data/mcp-servers/status` | Per-server connection/tool-list status (includes `transport`, `last_error` / `last_error_kind`; opens no new connections) |
| PUT | `/user-data/mcp-servers/{id}/remote-auth` | Set or clear a remote MCP Bearer (body `{ "bearer_token": "…" }`; empty string clears; stored in the system keyring account `mcp_bearer_{id}`; 204) |
| POST | `/user-data/mcp-servers/{id}/probe` | Probe one server (refreshes the in-process cache) |
| POST | `/user-data/mcp-servers/probe-all` | Probe every enabled server |

Env var **`CM_CRABMATE_USER_DATA_DIR`** overrides the local data root. `cargo run -- doctor` prints paths and a secrets summary.

SSE control-plane fields: **`docs/SSE协议.md`**.

## One-shot packaging (tar.gz + optional .deb)

Default is **server-only** (**no** frontend):

```bash
make package           # tar.gz + optional .deb → dist/
make package-tar       # tar.gz only
make package-deb       # .deb only (Linux + cargo-deb)
# equivalent: ./scripts/package-release.sh --skip-frontend
```

Artifacts land in **`dist/`** at the repo root: a **`tar.gz`** is always produced (unless **`--skip-tar`**);
  **`.deb`** is copied from **`target/debian/`** only on **Linux** with **`cargo-deb`** installed (use **`--skip-deb`** to skip). Run
  **`./scripts/package-release.sh --help`** for all flags.

## Debian `.deb` package

```bash
cargo install cargo-deb
make package-deb
# or: cargo build --release && cargo deb
sudo dpkg -i dist/crabmate_*.deb   # or target/debian/crabmate_*.deb
```

Server **`make package*`** / `.deb` is **server-only** (no UI). Runtime is always API-only and never hosts a SPA;
  browser UIs are hosted from the Client repo and connect over **CORS** (**`CM_WEB_CORS_ALLOWED_ORIGINS`**).

After install:
  `export API_KEY=… && crabmate serve` (API-only). Package includes **`/usr/share/man/man1/crabmate.1`** and **`/usr/share/man/man1/crabmatectl.1`**
  (`man crabmate` / `man crabmatectl` if **`MANPATH`** includes `/usr/share/man`).

### systemd (`.deb` / tarball)

- **`.deb`**: installs **`/usr/lib/systemd/system/crabmate.service`**, **`/etc/crabmate/config.toml`** (path anchor),
  **`/etc/crabmate/config/prompts/`**, and **`crabmate.env.example`**;
  `postinst` creates system user **`crabmate`** and **`/var/lib/crabmate`**. **Does not** `enable` / `start` by default.
- **Defaults**: **`127.0.0.1:8080`**; unit uses **`--config /etc/crabmate/config.toml`**. Always API-only (no SPA);
  **`/`** is 404 while APIs (e.g. **`/health`**) work.
- **Environment file**: **`KEY=value` only** (no **`export`**); set **`API_KEY`**, and extend **`PATH`** if the system user needs cargo/rustc.
- Before enabling:

```bash
sudo cp /etc/crabmate/crabmate.env.example /etc/crabmate/crabmate.env
sudo chmod 600 /etc/crabmate/crabmate.env   # fill placeholders
sudo systemctl daemon-reload
sudo systemctl enable --now crabmate.service
sudo systemctl status crabmate.service
```

- **tar.gz**: ships **`systemd/`**, **`systemd-user/`** and **`etc/crabmate/`** (`config.toml`, prompts,
  env example). Copy **`etc/crabmate`** to **`/etc/crabmate`**, the unit under **`/usr/lib/systemd/system/`** (adjust `ExecStart` if needed),
  and **`systemd-user/crabmate-supervise.service`** under **`/usr/lib/systemd/user/`** if you want the multi-instance supervisor. Broader
    reverse-proxy notes: **[docs/个人VPS部署指南.md](../个人VPS部署指南.md)**.
- **User-level unit** (**no root**, containers, throwaway machines): **`/usr/lib/systemd/user/crabmate-supervise.service`** (`.deb`)
  or **`systemd-user/`** (tarball)
  runs **`crabmatectl supervise --from-config --watch --restart on-failure`** plus
  **`--socket %t/crabmate/ctl.sock`** (the socket TUI / Desktop use to add or soft-delete lanes)
  over **multiple** instances — this is the path for hosts where the
    system unit above does not apply. `systemctl --user enable --now` starts it;
  add `loginctl enable-linger "$USER"` to keep it alive while logged out. **`instances.toml`** (and any referenced **`profiles.toml`**)
    must be **`0600`** — ctl refuses wider permissions by design. It lives outside **`systemd/`** on purpose:
    that directory is globbed into **system** units,
  where a `%h` / `default.target` unit would be wrong.
- The user unit is **`Type=notify`**: `crabmatectl` sends **`READY=1`** — plus a `STATUS=` line naming the
  instances that came up, or the ones that did not — only **after the first reconcile round**, so
  `systemctl --user start` returns when instances are actually reachable rather than when the ctl process
  merely exists. With **`NOTIFY_SOCKET` unset** (running `supervise --watch` by hand) every send is a silent
  no-op, so nothing changes outside systemd; systemd's abstract-namespace address (`@/…/notify`) is supported.
  The unit also pins **`TimeoutStartSec=300`**, because the first round is serial and each step may wait
  `--timeout` (10s by default).

Preview from tree: `man -l man/crabmate.1` / `man -l man/crabmatectl.1` (paths relative to repo root).
