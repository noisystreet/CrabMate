**Languages / 语言:** English (this page) · [中文](README.zh.md)

# CrabMate

<p align="center">
  <img src="crabmate.svg" alt="CrabMate Logo" width="240" />
</p>

<p align="center">
  <a href="https://github.com/noisystreet/CrabMate/actions/workflows/ci.yml"><img
    src="https://github.com/noisystreet/CrabMate/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI" /></a>
  <a href="https://github.com/noisystreet/CrabMate/actions/workflows/dependency-security.yml"><img
    src="https://github.com/noisystreet/CrabMate/actions/workflows/dependency-security.yml/badge.svg?branch=main" alt="Dependency security" /></a>
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/rust-1.88%2B-orange?logo=rust" alt="Rust 1.88+" /></a>
  <a href="https://crates.io/crates/crabmate"><img src="https://img.shields.io/crates/v/crabmate.svg" alt="crates.io" /></a>
  <a href="https://github.com/noisystreet/CrabMate/blob/main/LICENSE"><img src="https://img.shields.io/github/license/noisystreet/CrabMate" alt="License" /></a>
</p>

**CrabMate** is a Rust AI agent that speaks **OpenAI-compatible** `chat/completions` to DeepSeek, MiniMax, Zhipu GLM, Moonshot Kimi, or a local Ollama.

This repo is the **Server**: HTTP **`serve`** (always API-only — it never hosts a SPA), the `protocol` contracts, and ops CLIs. The official **Web UI,
  Desktop/Android, and terminal (`crabmate-tui`)** live in **[`crabmate-client`](https://github.com/noisystreet/crabmate-client)
  ** (build and run steps live in its own README); in-process `repl` / `chat` / `tui` were removed ([ADR](docs/design/client_shell_split.md)).

## Contents

- [CrabMate](#crabmate)
  - [Contents](#contents)
  - [Overview](#overview)
  - [Quick start](#quick-start)
  - [Common subcommands](#common-subcommands)
  - [Backend models](#backend-models)
  - [Deployment and security](#deployment-and-security)
  - [Install and release artifacts](#install-and-release-artifacts)
  - [Documentation](#documentation)

## Overview

- **Chat and tools**: OpenAI-compatible `chat/completions`; built-in workspace file tools, **`run_command`** (allowlist only), HTTP,
  **web search** (default local **worbrow** browser, no API key; optional Brave/Tavily),
  and workspace **code search** (keyword + optional semantic). **`delegate_task`** dispatches a bounded read-only sub-agent
  (on by default; set `subagent_enabled = false` to hide it). Full list and semantics: [docs/en/TOOLS.md](docs/en/TOOLS.md).
- **Act turn constraints**: each Act turn starts with one short tool-less call that decides whether the user asked for **read-only**
  this turn (e.g. 「别动代码，先分析」). A `true` verdict narrows the whole turn to `review_readonly` — the tool list is filtered
  and writes / command execution are denied at execution time. **Fail-open**: disabled / call error / cancelled / unparsable →
  no constraint. Toggle **`CM_TURN_EXECUTION_CONSTRAINT_JUDGE_ENABLED`** / `turn_execution_constraint_judge_enabled` (default on);
  Ask/Plan skip it. One extra LLM call per Act turn — [docs/en/CONFIGURATION.md](docs/en/CONFIGURATION.md).
- **Sessions**: **`serve`** persists conversations under **`<workspace>/.crabmate/conversations.db`** by default; retention, deletion,
  and export are configurable — [docs/en/CONFIGURATION.md](docs/en/CONFIGURATION.md), [docs/en/CLI.md](docs/en/CLI.md).
- **Client UI**: built and hosted by **[`crabmate-client`](https://github.com/noisystreet/crabmate-client)**; browser UIs connect over CORS. Sessions,
  workspace picker / project pool, editor and PR views, terminal-style chat stream, Ask/Plan/Act, and settings.
- **Advanced (opt-in)**: staged planning, clarification UI, **`thinking_trace`**, long-term memory, living docs, **MCP**,
  workspace **`plugins/*.json`** — [docs/en/CONFIGURATION.md](docs/en/CONFIGURATION.md).

## Quick start

Requires **Rust 1.88+** (edition 2024).

```bash
# Backend (API-only)
cargo build
./target/debug/crabmate serve            # default 127.0.0.1:8080; or: API_KEY=… ./target/debug/crabmate serve

# Client UI (separate repo) — point this at your crabmate-client checkout
export CRABMATE_CLIENT_DIR=/path/to/crabmate-client
cd "$CRABMATE_CLIENT_DIR" && make frontend   # then point it at http://127.0.0.1:8080/ + Bearer
```

Prefer the Makefile: **`make help`**, **`make backend`** (`cargo build -p crabmate`), **`make package`** (server-only tar.gz + optional `.deb` → `dist/`).

## Common subcommands

With no subcommand, clap requires an explicit command (e.g. **`serve`**). Prefer **`serve`** + Client **`crabmate-tui`**. Common globals:
  **`--config`**, **`--workspace`**, **`--no-tools`**, **`--llm-context-tokens`**, **`--log`** (see **`crabmate --help`**).

| Subcommand | Summary |
| --- | --- |
| **`serve`** | HTTP API (**always API-only**, no SPA). UI is hosted by the Client repo and connects via CORS. Default port **8080**, bind **127.0.0.1**. **`--workspace-unset`** starts with a *pending* workspace (the client binds it later via **`POST /workspace`**; tool calls answer **`WORKSPACE_NOT_SET`** until then); **`crabmatectl`** emits it when a declaration omits `workspace`. |
| **`doctor`** | One-page local diagnostics (**no** `API_KEY`), **conclusion first, ≤ 15 lines** by default (`--verbose` full blocks, `--json` machine-readable, #1639); incl. conversation-layout coverage (unusable rows: missing / corrupt / v1). |
| **`config`** | Load config and self-check; **`config get <key>`** (which layer wrote that key, what value, where) and **`config show --effective [--json]`** (effective values + provenance, #1640). |
| **`models`** / **`probe`** | Probe **`GET …/models`** on **`api_base`**; **`bearer`** usually needs env **`API_KEY`**. |
| **`save-session`** | Export session file to **`<workspace>/.crabmate/exports/`** (alias **`export-session`**). |
| **`bench`** | Batch evaluation (JSONL): [benchmark/README.md](benchmark/README.md), [docs/基准测试规划.md](docs/基准测试规划.md). |
| **`mcp`** | **`mcp list`** / **`mcp list --probe`**; **`mcp serve`** exposes built-in tools over stdio (**no** transport auth). |
| **`plugin`** | **`init`** / **`list`** / **`validate`**: workspace **`plugins/*.json`** (**`dyn__`** prefix). |
| **`workflow`** | **`compile`** / **`validate`** / **`run`**: workspace YAML/Markdown workflows (**no** `API_KEY`); [docs/工作流编写教程.md](docs/工作流编写教程.md). |
| **`tool-replay`** | Export or replay tool fixtures (**no** `API_KEY`; trusted workspace only). |
| **`crabmatectl`** | **Separate binary** (**Linux-only**, **no** `API_KEY`), not a `crabmate` subcommand: local multi-instance **`serve`** supervisor — `start` / `stop` / `restart` / `run` / `list` / `status` / `logs` / `prune` / `supervise`. Each instance gets its own cwd, conversation DB and port from the **8080-8089** pool; state lives under **`$XDG_STATE_HOME/crabmate/instances/`**. **`up --all`** starts everything the declaration asks for and **reclaims nothing** (stopping is `supervise`'s job alone); `supervise --from-config --watch` converges from **`instances.toml`** (pass a **`<name>`** to scope that convergence to one declared instance); add **`--socket`** for a **local unix-socket control plane** (`add` / `remove` / `list` / `disable` / `enable`, `0600`, same user only, no TCP; `add` may omit `workspace` — the instance is then created **pending**, bound later via `POST /workspace`, `WORKSPACE_NOT_SET` until then) so a UI can add or soft-delete instances without spawning processes; add **`--restart on-failure`** for a health sweep that restarts crashed instances on a persisted exponential backoff (**`--health-interval`** / **`--backoff-initial`** / **`--backoff-max`**; default `never`). Ships with a **`man crabmatectl`** page (generated from the same clap definition). Needs a sibling `crabmate` (or `CRABMATECTL_BIN`). See [docs/命令行与路由.md](docs/命令行与路由.md). |

Full flags, HTTP routes, **`man crabmate`**: [docs/en/CLI.md](docs/en/CLI.md).

## Backend models

`POST {api_base}/chat/completions` (OpenAI-compatible). Under **`[agent]`** set **`api_base`**, **`model`**,
  **`max_tokens`** (embedded default **16384**), **`llm_http_auth_mode`**; with **`bearer`**,
  use env **`API_KEY`**—**never** commit real keys ([docs/en/CONFIGURATION.md](docs/en/CONFIGURATION.md)).

| Scenario | Notes |
| --- | --- |
| **DeepSeek** | `api_base`: `https://api.deepseek.com/v1`; common `model` ids in **`config/llm_vendors.toml`** (`deepseek-flash`, `deepseek-v4-pro`). `deepseek-flash` (V4.1) understands images natively, so attachments are inlined as `data:` on the wire; `deepseek-v4-pro` does not. [Platform](https://platform.deepseek.com/) · [API](https://api-docs.deepseek.com/api/create-chat-completion) |
| **MiniMax** | `api_base`: `https://api.minimaxi.com/v1` (intl. `https://api.minimax.io/v1`); `model` e.g. `MiniMax-M3`. [CONFIGURATION](docs/en/CONFIGURATION.md) · [Vendor OpenAI-compatible API](https://platform.minimax.io/docs/api-reference/text-openai-api) |
| **Zhipu GLM** | `api_base`: `https://open.bigmodel.cn/api/paas/v4`; `model` e.g. `glm-5.3`. [CONFIGURATION](docs/en/CONFIGURATION.md) · [GLM-5.3](https://docs.bigmodel.cn/cn/guide/models/text/glm-5.3) |
| **Moonshot Kimi** | `api_base`: `https://api.moonshot.cn/v1`; `model` e.g. `kimi-k3`. [CONFIGURATION](docs/en/CONFIGURATION.md) · [Kimi Chat API](https://platform.moonshot.cn/docs/api/chat) |
| **Local Ollama** | `llm_http_auth_mode = "none"`; `api_base` e.g. `http://127.0.0.1:11434/v1`; **`API_KEY`** optional. |

Local checks: **`crabmate doctor`** (no `API_KEY`), **`probe`** / **`models`**. Vendor knobs:
  [docs/en/CONFIGURATION.md](docs/en/CONFIGURATION.md). **Vendor behavior is defined by provider docs.**
An unknown config key reports the **nearest known key** (`did you mean model?`); set **`CM_VERBOSE=1`** to also dump
  the raw serde text with the full candidate list.

## Deployment and security

- **Listen**: default **`127.0.0.1`**; **`0.0.0.0`** needs a **`web_api_bearer_token`** or an explicit insecure switch.
- **Web API auth**: embedded default **`web_api_require_bearer = false`** — **`serve`** may start without a shared secret; when a token is set,
  send **`Authorization: Bearer …`** or **`X-API-Key: …`**. Configure it via **`CM_WEB_API_BEARER_TOKEN`** / **`web_api_bearer_token`** /
    **`crabmate web-bearer set`**. Browsers must save the **same** value under **Settings → Web API shared secret** (`localStorage`
    **`crabmate-api-bearer-token`**)
  — **not** the LLM **`API_KEY`**. Prefer **`web_api_require_bearer = true`** on exposed networks.
- **CORS**: official shell Origins are allowed by default; add extra browser Origins with **`CM_WEB_CORS_ALLOWED_ORIGINS`**.
- **Chat rate limit (optional)**: **`web_chat_rate_limit_per_minute`** (default **`0` = off**) rate-limits
  **`POST /chat`** and **`POST /chat/stream`** in-process. Over-limit returns **`429`** with `code: "RATE_LIMITED"`
  and `Retry-After` (HTTP JSON, not SSE `data:`). **`web_chat_rate_limit_key`** selects `ip` (default) or `bearer`;
  with `web_audit_trust_x_forwarded_for` on, IP uses the **rightmost** `X-Forwarded-For` hop (client-spoofed left-hand
  values cannot rotate buckets); `bearer` with the single shared token is effectively a global quota.
  **`web_chat_rate_limit_burst`** sets the bucket capacity. State is process-local and resets on restart.
- **Permission levels**: **`permission_level`** ∈ `chat` / `read` / `workspace` / `approved` (**default**)
  / `unrestricted`. The ceiling **`permission_level_max`** is **derived from the bind address** when unset (loopback → `unrestricted`,
  non-loopback → `approved`) and frozen at startup;
  **`POST /config/reload` can only lower it**. Non-loopback `unrestricted` additionally requires
    **`allow_unrestricted_permission_for_non_loopback = true`**, otherwise **`serve` refuses to start**. Types, config keys,
    the six-axis projection and the **tool-visibility / early-deny / command-deny** wiring for `chat` / `read` are in place (S1 + S2),
  and the **path / network / command-allowlist** wiring plus the L2 hard-deny / L4 pass-through gates landed with **S3**,
    so every level now really narrows the executable surface. **`AllowAlways` approvals are level-scoped** (S4, keys look like `l3|git`):
    a key minted in an `approved` session no longer auto-approves anything in a `workspace` session. **S4 is complete**:
  the `unrestricted` audit trail (`ApprovalPolicy::AuditOnly`)
    now emits structured `tracing` events under `target: "permission_audit"` (`permission_level` / `permission_axis` / `permission_decision` / `tool` /
    `detail`) — direct level-based allows are logged **only** at L4,
    while level denials and human approvals are always logged. The session-level **write** path also landed (**S5b**):
  **`POST /chat` / `/chat/stream` / `/chat/async`** accept an optional **`permission_level`**,
    which is stored as the conversation's **intent** (`active_permission_level`) and re-clamped by the min chain every turn,
    and **`GET /conversation/messages`** returns both `active_permission_level` (intent)
    and `effective_permission_level` (after ceiling / role / `ask`·`plan` clamps)
  . The read-only selector projection is live as **`GET /permission`** (Bearer-protected; optional **`?agent_role=`** and **`?conversation_id=`**),
    returning `level` / `level_source` / `ceiling` / `ceiling_source` / `available` / `clamped_by` / `caps`. **S6** adds the idle-time write path:
  **`POST /conversation/state`** takes optional **`permission_level`** / **`session_mode`** / **`agent_role`** and updates only the conversation's
    `active_*` intent columns — it never touches messages and never bumps `revision`,
    so an in-flight turn's compare-and-swap save cannot degrade into `CONVERSATION_CONFLICT`;
    turn-end saves likewise rewrite only the fields that request asked for,
  so they cannot clobber a level switched while idle. Values above the ceiling are accepted as intent and clamped by the same per-turn min chain
    (`clamped_by` explains it);
    a missing conversation returns **404** (no upsert). See [docs/design/permission_levels.md](docs/design/permission_levels.md) (§16.1.1).
- **`http_fetch` / `http_request`**:
  embedded default **`http_fetch_allowed_prefixes = ["*"]`** — any **http/https** URL skips prefix approval (still rejects `file:` etc.). On
  multi-tenant or non-loopback listen, set concrete prefixes or **`[]`**.
- **LLM API Key**: the Client stores keys locally and sends **`client_llm.api_key`**; env **`API_KEY`** remains an optional **`serve`** / ops fallback.
- **Personal VPS (TLS reverse proxy)**: [docs/个人VPS部署指南.md](docs/个人VPS部署指南.md) (Chinese).

Details: [docs/en/CONFIGURATION.md](docs/en/CONFIGURATION.md). Debug / **`GET /web-ui`**: [docs/en/DEBUG.md](docs/en/DEBUG.md).

## Install and release artifacts

| Method | Command / notes |
| --- | --- |
| **Install to PATH** | **`cargo install crabmate`** (crates.io **latest stable**, default feature **`server`**; released as git tag **`vX.Y.Z`**). Does **not** ship **man**; install **[man/crabmate.1](man/crabmate.1)** / **[man/crabmatectl.1](man/crabmatectl.1)** manually if needed. |
| **Tarball / .deb** | **`make package`** (or **`./scripts/package-release.sh`**) → **`dist/`** (binary, `config/`, **`man/`** (`crabmate.1` + `crabmatectl.1`), **`systemd/`** (system-level), **`systemd-user/`** (user-unit example), **`etc/crabmate/`**; **server-only, no UI**). Tar only: **`make package-tar`**; deb only: **`make package-deb`** (needs **`cargo-deb`**). |
| **Desktop / APK** | **Only** the Client repo ([`crabmate-client`](https://github.com/noisystreet/crabmate-client)). |
| **Bump version** | **`make set-version VERSION=X.Y.Z[-pre]`** — rewrites `[package] version`, re-resolves `Cargo.lock`, regenerates `docs/openapi.json` and both `man/*.1`, then prints the `CHANGELOG.md` heading + link-reference skeleton (prose stays manual). Writes files only: no commit, no tag, no push. Guarded by `scripts/check-version-sync.sh` in pre-commit and CI. |
| **Regenerate man** | **`cargo run --features gen-man --bin crabmate-gen-man`** (version bumps go through `make set-version` instead). |

Versioning / semver surface: [docs/design/crates_io_single_package.md](docs/design/crates_io_single_package.md). Compat matrix:
  [docs/design/client_compat_matrix.md](docs/design/client_compat_matrix.md).

## Documentation

| Document | Contents |
| --- | --- |
| [docs/en/CONFIGURATION.md](docs/en/CONFIGURATION.md) | Env vars, `CM_*`, Web/TOML |
| [docs/en/TOOLS.md](docs/en/TOOLS.md) | Built-in tools and examples |
| [docs/en/CLI.md](docs/en/CLI.md) | Subcommands, HTTP routes, packaging |
| [docs/en/SSE_PROTOCOL.md](docs/en/SSE_PROTOCOL.md) | `/chat/stream` control JSON |
| [docs/en/DEVELOPMENT.md](docs/en/DEVELOPMENT.md) | Architecture overview, main modules |
| [docs/en/TESTING.md](docs/en/TESTING.md) | Tests, pre-commit, audits |
| [docs/工作流编写教程.md](docs/工作流编写教程.md) | Workflow YAML/steps (Chinese) |
| [CHANGELOG.md](CHANGELOG.md) | Release notes (Keep a Changelog) |

Full bilingual map: [docs/中英文文档对照.md](docs/中英文文档对照.md). Design docs: [docs/design/README.md](docs/design/README.md).

Development: default Cargo feature **`server`**; opt-in **`project_metrics`**, **`docker_sandbox`**,
  **`gen-man`** (see root **`Cargo.toml`** **`[features]`** and [AGENTS.md](AGENTS.md)). fmt / clippy / test / pre-commit / SSE / E2E:
  [docs/en/TESTING.md](docs/en/TESTING.md).
