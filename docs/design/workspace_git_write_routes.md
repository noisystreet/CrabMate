# #1658 实施方案：`POST /workspace/git/stage` 与 `POST /workspace/git/commit`

**状态**：已实施（与本文件同批提交）。
**契约真源**：[`docs/命令行与路由.md`](../命令行与路由.md) 的路由表 + [`docs/openapi.json`](../openapi.json)。

## 1. 背景与范围

`GET /workspace/git`（#1457 / #1498）已让 Client 显示「分支 + 脏计数 + 文件清单」。但**能看不能写**：
Client 里没有暂存 / 提交入口，用户看完改动还得切到终端自己 `git add` + `git commit`。

本设计补上这条受控写入口，只做两件事：**暂存**与**提交**。非目标见 §8。

## 2. 路由与字段

| 路由 | 请求体 | 200 响应 |
|---|---|---|
| `POST /workspace/git/stage` | `{paths?: [string], all?: bool}` | `{staged: [string], status: <GET /workspace/git 同形状>}` |
| `POST /workspace/git/commit` | `{message: string}` | `{oid, short_oid, status: <同上>}` |

- `paths` 与 `all` **显式二选一**：都给了 / 都没给 / `paths` 是空数组 → **400** `GIT_STAGE_REQUEST_INVALID`。
  服务端**不**猜「没说就是全部」——那等于替调用方决定提交范围。
- `paths` 里的字符串与 `GET /workspace/git?files=true` 的 `files[].path` **同一口径**（工作区根相对）。
- `all: true` = `git add -A -- .`，**cwd = 工作区根**，因此只覆盖工作区根子树（根外改动不捎带）。
- 两条路由的 `status` 都是**写后重新探测**的投影，与 `GET /workspace/git` 完全同形状且**恒带** `files`，
  并**回写投影缓存**——客户端紧接着的 `GET` 因此不会拿到 TTL（2 秒）内的旧值。
- `commit` 的 `message` 经 **stdin**（`git commit --file=- --cleanup=whitespace`）交给 git，
  不用 `-m`：message 以 `-` 开头时不会被当作选项，也不受 argv 长度上限约束。

## 3. 判据只有一份：与 `GET` 共用投影

「能不能提交」的三条（detached / 索引有冲突 / 没有已暂存）取自 `git_projection::probe` 的**同一份投影**
（`Projection` 字段放开到 `pub(crate)`），而不是另跑 `git diff --cached --quiet` 之类。

理由：两个面各写一套判据，迟早出现「UI 说 `staged=0`、`POST` 却提交成功」。
共用投影之后，`counts.staged == 0` 与 `GIT_COMMIT_NOTHING_STAGED` 是同一个事实的两种呈现。

提交前置**不走缓存**：handler 里新鲜探测一次（`fresh_projection`），提交前的状态在成功后本来就作废。

### 3.1 并发与「**不做**的防护」

- **没有 `expected_revision` 式 CAS**：提交的对象是「此刻索引里有什么」，由 git 自己作数。
  `GET /workspace/git` 的 2 秒缓存不参与判定（前置一律新鲜探测），因此不会出现「按缓存判、按磁盘做」。
  先暂存后提交之间若第三方动了索引，提交的就是索引当前内容——单用户本地工具的取舍，
  写进文档而不是假装有锁。
- **写后缓存回写在 `probe_lock` 里**：否则与并发 `GET` 交错时，对方那次「写前快照」的缓存写入可能
  落在我们的「写后快照」后面，把刚刷新的值盖回旧值（窗口 = TTL 2 秒，会自愈，但没必要留着）。

## 4. 错误码表

| 情形 | 状态 | 码 |
|---|---|---|
| `paths` / `all` 二选一被破坏、`paths` 空数组 | 400 | `GIT_STAGE_REQUEST_INVALID` |
| 路径含 U+FFFD（非 UTF-8 文件名的 lossy 结果，见 §7），或带**首尾空白** | 400 | `GIT_PATH_UNSUPPORTED` |
| 路径不合法（`..` / 绝对路径 / 反斜杠 / 空） | 400 | `WORKSPACE_PATH_INVALID` / `WORKSPACE_PATH_EMPTY` |
| 非 git 工作区 | 400 | `GIT_NOT_A_REPO` |
| 找不到 / 起不来 `git` | 400 | `GIT_UNAVAILABLE` |
| `git add` 非零退出 | 400 | `GIT_STAGE_FAILED`（片段见 §6） |
| `git add` 超时（60 秒） | 504 | `GIT_STAGE_TIMEOUT` |
| message 空白 / 纯空白 | 400 | `GIT_COMMIT_MESSAGE_EMPTY` |
| message 超 10000 字符 | 400 | `GIT_COMMIT_MESSAGE_TOO_LONG` |
| 没有任何已暂存内容 | 409 | `GIT_COMMIT_NOTHING_STAGED` |
| HEAD detached | 409 | `GIT_HEAD_DETACHED` |
| 索引有未解决冲突 | 409 | `GIT_INDEX_CONFLICTED` |
| merge / rebase / cherry-pick 等进行中 | 409 | `GIT_OPERATION_IN_PROGRESS` |
| git 身份不可用 | 409 | `GIT_IDENTITY_UNCONFIGURED` |
| `git commit` 非零退出且 HEAD 未动 | 409 | `GIT_COMMIT_FAILED` |
| `git commit` 非零退出但 HEAD 已动 | 409 | `GIT_COMMIT_UNKNOWN` |
| `git commit` 超时（300 秒） | 504 | `GIT_COMMIT_TIMEOUT` |
| 未设置工作区 | 400 | `WORKSPACE_NOT_SET` |
| 工作区根越界 / 不可用（码与 `GET` 的 `reason_code` 同源，文案**不含**绝对路径） | 400 | `WORKSPACE_OUT_OF_ROOTS` |
| 起不来子进程等**服务端侧**失败 | 500 | `GIT_WRITE_FAILED` |

issue 验收要求「四种必须互不相同」的是 `GIT_COMMIT_MESSAGE_EMPTY` / `GIT_COMMIT_NOTHING_STAGED` /
`GIT_IDENTITY_UNCONFIGURED` / `GIT_HEAD_DETACHED`：四个码、三种状态（400 + 三个 409），各有自己的文案。

补的两类（`GIT_INDEX_CONFLICTED` / `GIT_OPERATION_IN_PROGRESS`）issue 没点名，但**不拦就会出事故**：
带冲突提交会失败在难懂的地方，merge 中途提交会产出不是用户想要的 merge commit。

**顺序固定**：detached → 冲突 → 没暂存 → 身份 → 进行中的操作。四种验收情形各自单独可复现。

## 5. 权限与「不做成工具」

- 权限与既有工作区写路由同档：**受保护 API 的 Bearer + 路径沙箱**，**不**看 `permission_level`
  ——那是 agent 回合的工具面（`PUT /workspace/file/raw`、`POST /workspace/changelog/restore` 先例）。
- **不**暴露成 Server 工具：写侧 git 工具此前已按「薄封装收敛」降级为 `run_command`
  （失败则重新长出两份 git 写实现）。issue 允许「工具 or 专用路由」二选一，这里选**专用路由**。
- `--no-verify` **永不使用**：钩子必须跑，失败要能被看见（见 §6）。

## 6. 钩子与超时：诚实的三态

`git commit` 非零退出后**不能**一律说「没提交」——HEAD 动没动才是判据（`classify_commit_failure`）：

| HEAD | 结论 | 码 |
|---|---|---|
| 没动 | 确定未产生新提交 | `GIT_COMMIT_FAILED`（409） |
| 动了 | 可能已产生（如 post-commit 类钩子报错） | `GIT_COMMIT_UNKNOWN`（409） |
| 超时 | 结果未知（子进程仍在跑） | `GIT_COMMIT_TIMEOUT`（504） |

三种都带**截断后的 git / 钩子输出片段**（stdout + stderr，先 stderr，按字符截到 800），
放在 `ApiError.details[]` 里 `code = GIT_OUTPUT` 那一条的 `message`；`message` 本身保持面向用户的
笼统文案（AGENTS §4.5：不把 argv / stderr 原文塞进用户文案）。

超时预算：`git add` 60 秒、`git commit` **300 秒**。后者不是拍脑袋——本仓自己的 pre-commit 钩子会跑
clippy / cargo doc / 多条棘轮，冷启动分钟级很正常；再大就变成「挂死的钩子永久占住请求」。
常量（不是配置键）：加配置键要连带 `docs/配置说明.md` 与热重载，超出本 issue 范围。

超时后 `spawn_blocking` 里的子进程仍在跑（Rust 不能取消阻塞任务）——所以超时必须是「结果未知」，
**不**写成「已提交」，由 Client 重读 `GET /workspace/git` 自证。

## 7. 前置与遗留：#1498 的非 UTF-8 路径

`GET /workspace/git?files=true` 对非 UTF-8 文件名只做 **lossy** 解码（`-z` 下路径是任意字节），
呈现为含 U+FFFD 的字符串。把这种字符串回写给 git，可能命中**另一个**文件。

本轮的处理是**拒绝**：写路径上含 U+FFFD 的 `paths` 一律 **400** `GIT_PATH_UNSUPPORTED`
（`docs/待办清单.md` 的 `/workspace/git` 非 UTF-8 条目已注明这一点）。

同一类还有**首尾空白**：`" a.txt"` 与 `"a.txt"` 是两个不同的文件，`trim` 之后会静默命中另一个，
所以带首尾空白的路径同样 **400** `GIT_PATH_UNSUPPORTED`（**不** trim 回写；空 / 纯空白仍走
`WORKSPACE_PATH_EMPTY`——那是「没给路径」，与「路径带空白」分开报）。

真正的修法是 byte-exact 表示（`Vec<u8>` / `OsString` 一路不丢字节）——那要动契约（`path` 字段的
类型与 JSON 表达）与 Client 侧解析，属独立条目，本 issue 不做。

## 8. 非目标

与 issue 一致：不做还原 / 回滚（已有 `POST /workspace/changelog/restore` 那条「不碰 git」的路）、
不做开 PR、不做切分支 / `fetch` / `push` / rebase、不做 diff / hunk 展示。
也不碰 `/workspace/changelog`：**会话改动集**与**未提交改动**是两个概念，本 issue 只碰后者。

## 9. 对照 issue 验收

| 验收 | 落点 |
|---|---|
| 改 1 个文件 → 暂存后 `staged` +1；提交后 `git log -1` 是新 commit、工作区干净 | `handlers_git_write_http_tests.rs` 的 `stage_by_path_updates_staged_count_and_files` / `commit_creates_new_commit_and_reports_oid` |
| message 空白 / 无已暂存 / 缺 identity / detached 四种互不相同 | 同名四例：`commit_blank_message_is_400_message_empty`、`commit_nothing_staged_is_409`、`commit_missing_identity_is_409`、`commit_detached_head_is_409` |
| 必然失败的 pre-commit 钩子：失败可展示且重读 status 仍在 | `commit_failing_hook_is_reported_and_changes_survive` + `git_write_tests.rs` 的 `failing_pre_commit_hook_blocks_commit` |
| 单测覆盖分支 | `src/web/workspace/git_write.rs`（纯函数）+ `git_write_tests.rs`（真仓库）+ 两个 HTTP 冒烟文件；「不替你暂存」由 `commit_rejects_unknown_fields_and_commits_nothing` 钉在契约上，首尾空白由 `stage_rejects_whitespace_padded_path` 钉住 |
| 路径表文档同步、契约打 `client-contract-v*` | `docs/命令行与路由.md`、`docs/en/CLI.md`、`docs/开发文档.md`、`README.md` + `README.zh.md`、`docs/openapi.json`；契约版本按发布流程打（`docs/发布流程.md`） |
