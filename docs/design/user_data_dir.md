# 本机用户数据目录（`~/.local/share/crabmate`）设计

## 1. 背景与问题

**历史问题**（已解决）：早期 Web / Tauri 曾把用户级状态写在浏览器 **`localStorage`**（Tauri WebKit 按 `http://127.0.0.1:<port>` 分叉），
  导致跨端口不一致、难备份，且 CLI/TUI 无法读取。

**工作区内**数据（`conversations.db`、导出、历史路径名 **`tui_session.json`** 等）落在 **`<workspace>/.crabmate/`**，与本设计**互补**，不合并。
  旧同进程 REPL 曾写 **`repl_history.txt`**（D2.2 后不再写入）。

**用户级 Agent 配置 TOML**（与本目录分离）：默认 **`$XDG_CONFIG_HOME/crabmate/`**（**`CM_CRABMATE_CONFIG_DIR`**）。发现顺序为 cwd 本地覆盖 → XDG；
  桌面 deb 系统模板在 **`/etc/crabmate/`**；用户尚无 **`config.toml`** 时首次种子拷贝运行时子集到 XDG Config（**不覆盖**；含可选 **`skills/`**；
  日常只读用户副本，种子失败时桌面可只读回退 `/etc`）。
    用户级 skills 默认目录为 **`$XDG_CONFIG_HOME/crabmate/skills`**（与工作区 **`.crabmate/skills`**、系统 **`/etc/crabmate/skills`** 合并；
    与是否自动加载 XDG `config.toml` 无关，见 **`docs/配置说明.md`**）。

**可清理缓存**：默认 **`$XDG_CACHE_HOME/crabmate/`**（**`CM_CRABMATE_CACHE_DIR`**）；放可丢弃的下载物
（原 `fastembed/` ONNX 模型目录已随 #1634 移除）。**不要**把会话/密钥放进 cache。

**状态**：**已实现（P0–P4）**；Web 经 **`/user-data/*`** 读写 **`$XDG_DATA_HOME/crabmate`**（默认 **`~/.local/share/crabmate`**）。

---

## 2. 目标与非目标

### 2.1 目标

| 目标 | 说明 |
|------|------|
| **单一真源** | 用户级 UI 状态与 LLM 本机覆盖集中至 **`~/.local/share/crabmate`**（可配置根目录） |
| **三端共用** | Web、Tauri（经本机 `serve`）、CLI/TUI（Rust 直读或同一 HTTP API）共用同一套文件 |
| **可迁移** | （已移除）旧版 `localStorage` 导入；新装直接使用磁盘目录 |
| **安全分级** | 非机密进 JSON；密钥进**系统钥匙串**且 HTTP 不回传明文 |

### 2.2 非目标（本阶段不替代）

- **不**替代 `<workspace>/.crabmate/conversations.db`（服务端对话持久化，`conversation_id` 消息链）；
- **不**再维护同进程 REPL **`repl_history.txt`**（D2.2 已硬删；磁盘上旧文件可忽略）；
- **不**将大段对话正文迁入 home（仅侧栏会话元数据、草稿、绑定 id）；
- **不**使用 **`~/.cache/crabmate`** 存放需长期保留的会话与密钥（cache 语义可被系统清理）。

---

## 3. 目录布局

五个根统一由 **`src/cm_xdg.rs`** 解析（单点；`cm_config::xdg` 与 `user_data::path` 已改为转发层）：

| 用途 | 默认 | 覆盖 |
|------|------|------|
| 配置 | `$XDG_CONFIG_HOME/crabmate` | `CM_CRABMATE_CONFIG_DIR` |
| 缓存 | `$XDG_CACHE_HOME/crabmate` | `CM_CRABMATE_CACHE_DIR` |
| 数据 | `$XDG_DATA_HOME/crabmate` | `CM_CRABMATE_DATA_DIR`（旧名 `…_USER_DATA_DIR` 仍认） |
| 状态 | `$XDG_STATE_HOME/crabmate`（ctl 实例目录与日志） | `CM_CRABMATE_STATE_DIR` |
| 运行时 | `$XDG_RUNTIME_DIR/crabmate`（ctl socket） | `CM_CRABMATE_RUNTIME_DIR` |

两条 **spec 边界**（收敛前三个模块各写一份时都没做）：

- **绝对路径**：`XDG_*` / `CM_*` 里出现相对路径时**视为未设置**并 `warn` 一次。否则 ctl 起的
  serve（cwd 是实例专属目录）会在每个实例下各建一套目录，表现为「配置没生效」。
- **空串**等于未设置，并顺带 `trim`（手写 `export` 常带尾随空格）。

`HOME` 缺失时：serve / doctor 退到 cwd 相对路径并 `warn`（容器里宁可降级也别直接失败）；
**ctl 侧仍然硬失败**（`no_home`）——它的实例目录必须绝对可定位。

目录一律以 **`0700`** 创建并收紧（含已存在的），**实现单点** `cm_xdg::ensure_dir_0700`：
ctl 的 `create_dir_0700`、user_data 的 `ensure_tree` / `restrict_dir`、cache 子目录都走它
（已存在但收紧失败只 `warn`，不阻断启动）。`instances.toml` / `profiles.toml` 的 `0600`
只保护文件内容，父目录若可写就能 unlink 后重建，故 `check_private_file` 同时校验父目录写位。

```text
~/.local/share/crabmate/
├── meta.json                         # schema_version、migrated_from、updated_at_ms
├── prefs.json                        # 全局非机密偏好（见 §4.1）
├── llm_overrides.json                # LLM 非机密覆盖（见 §4.2）；可与 prefs 合并为一文件
├── mcp_servers.json                  # MCP stdio 多服务器（见 §4.5）；Web 设置 → MCP
├── global/
│   └── web_sessions.json             # 未设置 Web 工作区时的会话桶（现 agent-demo-sessions-v1）
└── workspaces/
    └── <ws_sha256>/                  # SHA256(hex)，与 frontend sessions_json_storage_key 一致
        ├── manifest.json             # workspace_root 规范绝对路径
        └── web_sessions.json         # 侧栏 ChatSession[] + active_session_id
```

机密（Web API Bearer / MCP Bearer）不入本目录，见 §4.6。

**`ws_sha256` 算法**：与 `frontend/src/storage.rs` 中 `normalize_workspace_partition_path` + SHA256 相同，
  便于从 `agent-demo-sessions-v1::ws::<hex>` 键名一对一迁移。

---

## 4. 文件 Schema

### 4.1 `meta.json`

```json
{
  "schema_version": 1,
  "migrated_from": ["localStorage", "tauri-webkit"],
  "updated_at_ms": 0
}
```

### 4.2 `prefs.json`（全局，非机密）

字段名与类型以 `src/user_data/types.rs` 的 `UserPrefs` 为准；下表只列语义需要解释的键（`bg_decor` /
`status_bar_visible` / `cm_role` / `session_mode` 等见代码，不逐条列）。

| 字段 | 历史 localStorage 键（参考） | 说明 |
|------|---------------------------|------|
| `last_workspace_root` | （计划键 `crabmate-last-workspace-root`） | 上次手动 `POST /workspace` 成功的规范路径（与 `recent_workspace_roots[0]` 同步）；供「最近的工作区」菜单；**启动时不**自动打开 |
| `recent_workspace_roots` | — | 最近打开的工作区根列表（**新在前**，最多 **10** 项）；Web/Tauri **「项目 → 最近的工作区」** 级联子菜单读取此列表 |
| `locale` | `crabmate-locale` | |
| `theme` | `crabmate-theme` | 含 **`system`**（跟随 OS；DOM 解析为 `dark`/`light`） |
| `side_panel_view` | `agent-demo-side-panel-view` | |
| `side_width` | `agent-demo-workspace-width` | |
| `editor_layout_mode` | `crabmate-editor-layout-mode` | |
| `timeline_panel_expanded` | `crabmate-timeline-panel-expanded` | |
| `sidebar_rail_collapsed` | `crabmate-sidebar-rail-collapsed` | |
| `session_ui_font` / `session_chat_font` / `session_chat_font_size` | `crabmate-session-*-font`（字号无历史键） | 会话模式 UI/聊天气泡字体族与聊天区字号（px） |
| `ide_editor_*` | `crabmate-ide-editor-*` | |
| `show_turn_context_inject` | — | 聊天主列是否展示本轮 `context_inject` / `context_trim` 旁注；缺省等同关（Client 侧 `frontend/src/user_prefs_sync.rs`） |

**不含**：`api_key`、完整 `web_api_bearer_token`（见 §4.4）。

### 4.3 `workspaces/<ws_sha256>/web_sessions.json`

与现 `SessionsFile` 同形（`frontend/src/storage.rs`）：

```json
{
  "schema_version": 1,
  "sessions": [],
  "active_session_id": "s_..."
}
```

每条 `ChatSession` 可含 `server_conversation_id`、`workspace_root`、草稿、`messages` 本地展示缓存等（字段保持与前端 serde 一致）。
  `layout_schema_version` 标识消息行投影版本：旧缓存缺省为 `1`，新建会话及 v2 流式投影写 `2`；v1 reader 可忽略该扩展字段。

### 4.4 `llm_overrides.json`（非机密 LLM 覆盖）

```json
{
  "schema_version": 1,
  "client_llm": {
    "api_base": "https://api.deepseek.com/v1",
    "model": "deepseek-chat",
    "temperature": null,
    "llm_context_tokens": null,
    "llm_thinking_mode": "server"
  },
  "executor_llm": {
    "api_base": "",
    "model": ""
  },
  "execution_mode": null,
  "saved_models": []
}
```

对应现 `frontend/src/api/client_llm_storage.rs` 中非密钥字段。

### 4.5 `mcp_servers.json`（MCP stdio 多服务器）

仅存本机 user-data（**不**写 TOML / 工作区）。`slug` 由 **`name` 自动生成**（小写字母数字与下划线；冲突时追加 `_2` 等），
  OpenAI 工具名为 `mcp__{slug}__{remote}`。

```json
{
  "schema_version": 1,
  "global_enabled": true,
  "tool_timeout_secs": 60,
  "servers": [
    {
      "id": "mcp_1730000000000",
      "name": "Filesystem",
      "slug": "filesystem",
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "/path"],
      "env": {},
      "cwd": null,
      "enabled": true,
      "created_at_ms": 0,
      "updated_at_ms": 0
    }
  ]
}
```

- **`command`**：可执行文件路径；若 **`args` / `env` / `cwd` 皆空**，则将 `command` 视为 legacy **整行**命令并按 shell 词法拆分（兼容旧的 `sh -c '…'` 落盘）。
- **`args` / `env` / `cwd`**：结构化启动；导入 MCP JSON 时原样写入，**不再**合成 `sh -c`。

本文件是 MCP 配置的**唯一来源**：不再从 TOML / `CM_MCP_COMMAND` 一次性导入（旧 **`toml_legacy_imported`** 字段已移除，磁盘上残留该键将被忽略）。HTTP：
  `GET/PUT /user-data/mcp-servers`（**GET 响应**不含启动明文，
  仅 `has_command` / `has_args` / `has_env` / `has_cwd` / `has_url` / `has_headers` / `has_bearer`）、`POST …/import`（JSON 解析并追加）、
    `PUT …/{id}/remote-auth`（Bearer → 系统钥匙串账户 `mcp_bearer_{id}`）、`GET …/status`（含 `transport`、连接失败时的 `last_error` / `last_error_kind`）、
  `POST …/{id}/probe`。

Web **设置 → MCP → 从 MCP JSON 导入**：粘贴含 **`mcpServers`** 的配置（可为整份 **`mcp.json`** 或其中一段），解析后追加到列表（`name` 取自键名；
  `command`/`args`/`env`/`cwd` **结构化落盘**，或仅 **`url`** 的远程条目；`slug` 仍于保存时由 `name` 生成）。
  含 `${env:…}` / `${workspaceFolder}` 等占位符时保留原文并提示手动改路径或环境变量。远程行可在设置页单独保存 Bearer（不经 GET 回显）。

### 4.6 系统钥匙串

持久密钥写入系统钥匙串（服务名 **`com.crabmate.credentials`**；macOS Keychain / Windows Credential Manager / Linux Secret Service）。账户名：

| 账户 | 内容 |
|------|------|
| `web_api_bearer` | 访问 `/chat`、`/user-data` 等的 CrabMate HTTP 鉴权（经 `/user-data/secrets` 或 CLI **`crabmate web-bearer set`**；**`serve`** 在 TOML/`CM_WEB_API_BEARER_TOKEN` 皆空时从此处回退加载） |
| `mcp_bearer_{id}` | 远程 MCP 的 `Authorization: Bearer`（按服务器 id；删除服务器时清除钥匙串条目） |

**已退役（模型密钥）**：`client_llm` / `executor_llm` / `saved_model_*` 不再读写。官方 Client 本机持钥并经请求体 **`client_llm.api_key`** 发送；
  `llm_overrides.json` 的 `saved_models` 仅保留端点元数据，剥离明文 `api_key` 且 **`has_api_key=false`**。

钥匙串是**唯一来源**：不再读写 **`$XDG_DATA_HOME/crabmate/secrets/<账户名>`** 明文文件（该子目录也不再创建）；磁盘上若仍残留旧文件，既不会被读入，也不提供回退。

**禁止**写入 `prefs.json` / `web_sessions.json` / 日志 / `doctor` 明文输出。

---

## 5. 与工作区 `.crabmate/` 的边界

| 数据 | 位置 | 三端 |
|------|------|------|
| 供应商对话消息链、`conversation_id` | `<workspace>/.crabmate/conversations.db` | Web `serve`、TUI（配置非空时）、**不**迁入 home |
| 导出 JSON/Markdown | `<workspace>/.crabmate/exports/` | Web / `save-session` |
| ~~REPL 行历史~~ | `<workspace>/.crabmate/repl_history.txt` | **historical**（D2.2 后不再写入；可忽略） |
| 会话文件（历史路径名） | `<workspace>/.crabmate/tui_session.json` | `save-session` / `tool-replay` 默认可读；官方终端为 Client **`crabmate-tui`** |
| 侧栏多会话、壳层偏好、本机 LLM 覆盖 | **`~/.local/share/crabmate`** | Web + Tauri + Client 读 |

---

## 6. 三端访问架构

```mermaid
flowchart TB
  subgraph disk ["~/.local/share/crabmate"]
    P[prefs.json]
    L[llm_overrides.json]
    W[workspaces/hash/web_sessions.json]
  end

  subgraph rust ["Rust user_data 模块"]
    IO[读写 + 文件锁 + schema 校验]
  end

  CLI[CLI / REPL / TUI]
  WEB[Web WASM]
  TAU[Tauri WebView]

  IO --> disk
  CLI --> IO
  WEB --> API["HTTP /user-data/*"]
  TAU --> API
  API --> IO
```

| 端 | 方式 | 说明 |
|----|------|------|
| **Web** | `GET/PUT /user-data/*` | WASM 无法直接读 `$HOME`；与现有 Bearer 鉴权一致 |
| **Tauri** | 同 Web（`serve` 动态 loopback URL，见 **`web_ready` JSON**） | 业务数据不再依赖 `com.crabmate.desktop/localstorage/` |
| **CLI** | `user_data` 直读；`doctor` 打印路径与 **web_api_bearer** 脱敏状态 | 启动**不**自动套用 `prefs.last_workspace_root`（须 `--workspace`）；模型密钥不读服务端钥匙串 |
| **TUI** | 直读 `prefs` + 可选 HTTP | 同 CLI：不自动打开上次工作区；会话链仍以 SQLite / `tui_session.json` 为主 |

---

## 7. HTTP API（草案）

挂载于受保护路由（与 `/chat`、`/workspace` 同级），前缀 **`/user-data`**：

| 方法 | 路径 | 作用 |
|------|------|------|
| `GET` | `/user-data/prefs` | 读 `prefs.json` |
| `PUT` | `/user-data/prefs` | 写回；可选 `If-Match` / revision |
| `GET` | `/user-data/llm-overrides` | 读 `llm_overrides.json`（响应头 `ETag`） |
| `PUT` | `/user-data/llm-overrides` | 写回非机密 LLM 字段（剥离 `saved_models[*].api_key`；可选 `If-Match` / revision） |
| `GET` | `/user-data/secrets/status` | `{ "web_api_bearer": … }`（模型槽已退役，见 `client_shell_split.md`） |
| `PUT` | `/user-data/secrets/web-api-bearer` | 写 Web API 共享密钥到系统钥匙串 |
| `GET` | `/user-data/workspaces/current/sessions` | 按当前 `workspace_override` 解析桶 |
| `PUT` | `/user-data/workspaces/current/sessions` | 写 `web_sessions.json` |
| `GET` | `/user-data/workspaces` | 列出 `manifest.json` |
**工作区未设置**：`current` 映射到 `global/web_sessions.json`。

### 7.1 乐观锁（`#1621` / `#1689`）

`prefs.json`、`llm_overrides.json`（`#1689`）与每个工作区桶的 `web_sessions.json` 都带 **`revision: u64`**
（旧文件读成 0，每次成功写 +1）。

- `GET` 回 **`ETag: "<revision>"`**，与 body 的 `revision` 同值（`/user-data/prefs`、`/user-data/llm-overrides`
  与 `.../current/sessions` 一致）；
- `PUT` 可带 **`If-Match: "<revision>"`**：与盘上不符 ⇒ **409 `USER_DATA_CONFLICT`** 且**不写盘**（先到者的改动不丢）；
  缺省 / `*` ⇒ 无条件写（旧 Client 行为不变）；弱 ETag / 列表 / 乱码 ⇒ **400 `INVALID_IF_MATCH`**；
- 写路径在**跨进程排他锁**（`flock`，锁文件 `<文件>.lock`）里做 read-compare-write —— 否则两个并发 PUT
  都读到同一个旧 `revision` 就双双写成功；
- 两种读法：`load_prefs`（**进程内稳定快照**，system prompt 的语言等按它取，不被别的进程在
  调用中途改掉）与 `load_prefs_fresh`（**直接读盘、不写缓存**）—— `GET /user-data/prefs`
  走后者，跨进程写后立刻看到新 `revision`（否则「冲突 → 重读 → 重试」会拿着旧值死循环）；
- 浏览器侧要 `Access-Control-Expose-Headers: etag` + 预检放行 `If-Match`（见 `cm_web_host::cors`）；
- **客户端义务**（Client 仓另开 issue）：读回 `ETag` / `revision` → 写时带 `If-Match` → 409 时重读并合并重试。
- `llm_overrides.json` 的读路径还会**清洗写回**旧的 `saved_models[*].api_key`：同样进锁，**内容变了才** +1
  `revision`（它也是一次写盘；不进锁 / 不抬版本就等于给「持旧视图的写者」开后门，`#1689`）；
- **不做部分更新**：`PUT` 仍是整份替换（`#1689` 里「缺席字段 = 不动」那条非阻塞问题，本契约不采纳）；
  挡住旧视图写者靠的是 `If-Match`，所以 Client 必须先 `GET` 拿 `ETag` 再写。

---

## 8. LLM 配置合并优先级（运行时）

对单次 `POST /chat` / `POST /chat/stream`：

**非密钥字段**（`api_base` / `model` / 上下文窗口等）：请求体优先；空缺由 **`llm_overrides.json`** 填补；再回落到 `AgentConfig` / TOML。

**`api_key`（对话回合）**：

1. 请求体 **`client_llm.api_key`**（官方 Client 本机存放并随请求发送；权威路径）  
2. 进程环境 **`API_KEY`**（可选回退，供运维 / `models` / `probe`）

服务端 **不再** 提供 `PUT /user-data/secrets/client-llm` / `executor-llm`，亦 **不再** 从钥匙串回填模型密钥。

---

## 9. 迁移（已废弃）

不再提供 `POST /user-data/migrate` 与 `localStorage` 回退；请直接使用 **`~/.local/share/crabmate`** 或设置 **`CM_CRABMATE_USER_DATA_DIR`**。

---

## 10. 安全与运维

- 创建目录 **`0700`**；密钥只写系统钥匙串，**不**落盘明文。
- API 与 `/chat` 相同 Bearer；日志禁止打印密钥与 `sessions` 全文。
- `GET` 类接口**不得**返回完整 `api_key`（允许 `has_key`、`key_suffix` 等脱敏字段）。
- 备份：复制 `~/.local/share/crabmate` 可备份侧栏会话与偏好；**系统钥匙串中的密钥需另行导出/备份**。勿将目录提交到 git 或公开网盘。
- 多 `serve` 实例：对 `web_sessions.json` 使用文件锁或单写者，避免并发写坏。

环境变量：

| 变量 | 说明 |
|------|------|
| `CM_CRABMATE_USER_DATA_DIR` | 覆盖本机用户数据根（绝对路径） |

---

## 11. 实现分期（建议）

| 阶段 | 内容 | 验收 |
|------|------|------|
| **P0** | Rust `user_data` 模块；`prefs` / `web_sessions` / `llm_overrides` 读写；`doctor` 显示路径 | 可手工编辑 JSON，CLI 可读 |
| **P1** | HTTP `/user-data/*`；Web 会话列表改 HTTP；`last_workspace_root` | Web + Tauri 共用；告别 Tauri localStorage 分叉 |
| **P2** | 壳层 prefs 迁出 `localStorage`；`migrate` 端点 | 主题/侧栏跨实例一致 |
| **P3** | 系统钥匙串 + 脱敏 API；CLI 读钥匙串；TUI 读 `prefs` | 三端 LLM URL/模型/密钥策略一致 |
| **P4** | OpenAPI、`docs/配置说明.md`、e2e 使用临时 `CM_CRABMATE_USER_DATA_DIR` | 可测、可文档化 |

实现位置：

- `src/user_data/`、`src/web/user_data/`、
  Client [`frontend/src/api/user_data.rs`](https://github.com/noisystreet/crabmate-client/blob/main/frontend/src/api/user_data.rs)、
  [`frontend/src/user_prefs_sync.rs`](https://github.com/noisystreet/crabmate-client/blob/main/frontend/src/user_prefs_sync.rs)

---

## 12. 与 Tauri 的关系（补充）

当前 Client 仓桌面壳（[`desktop-tauri`](https://github.com/noisystreet/crabmate-client/tree/main/desktop-tauri)）**不**再 spawn `serve`。
  请自行启动 **`crabmate serve`**（开发时 cwd 多为仓库根；`serve` **永不**托管 SPA，UI 由 Client 仓自行构建与托管）。
  壳通过连接页或 **`CM_DESKTOP_SERVE_URL`** 加载 WebView（**勿**假设固定端口如 3000，除非你自己用该端口启动）。
WebView 连上后，**用户级**状态应由 **`/user-data`** 读写，而非 `~/.local/share/com.crabmate.desktop/localstorage/`。

详见 Client [tauri_gui_mvp_design.md](https://github.com/noisystreet/crabmate-client/blob/main/docs/design/tauri_gui_mvp_design.md)（进程壳层；
  主仓本路径为指针）与 [`desktop-tauri/DEVELOPMENT.md`](https://github.com/noisystreet/crabmate-client/blob/main/desktop-tauri/DEVELOPMENT.md)
  （开发与故障排查）；本文件负责**数据落盘**。

---

## 13. 参考

- `frontend/src/storage.rs` — 会话分桶与 `ChatSession` 形状  
- `frontend/src/api/client_llm_storage.rs` — LLM 覆盖经 `/user-data/llm-overrides`  
- `docs/命令行与路由.md` — CLI 与 Web 会话持久对照  
- `docs/配置说明.md` — `API_KEY`、`client_llm`、鉴权  
- `AGENTS.md` → Repository engineering rules → Secrets & logging — 密钥与日志  
- `AGENTS.md` → Repository engineering rules → Chat / SSE contract (both ends) — HTTP 变更须同步前端  
