# #1656 实施方案：结构化会话 changelog（`files` 上限 + 单路径 diff）

**状态**：已实施（与本文件同批提交）。
**契约真源**：[`docs/命令行与路由.md`](../命令行与路由.md) 的路由表 + [`docs/openapi.json`](../openapi.json)。

## 1. 起点：一半已经落地

`#1655` 给 `GET /workspace/changelog` 加了**结构化 `files`**（`path` + `status` = `added` / `modified` /
`deleted` / `unchanged` + `hunk_count`）与 `revision`。所以 #1656 的验收里这几条本来就已成立：

- 「1 增 1 改 1 删 → 恰好 3 条、类型对得上」——`files` 就在。
- 「不依赖正文解析」——`files` 与 `markdown` 出自同一次加锁读取，但结构独立。
- 「revision / 指纹」——已有（还是 `POST /workspace/changelog/restore` 的 CAS 基准）。
- 「删除项标明」——`status = deleted`。
- 「只读」——是。

**本轮补的是剩下两条**：**条数上限 + 截断标志**，以及 **unified diff**。

## 2. 片 1：`files` 的条数上限与截断标志

`GET /workspace/changelog` 响应**加字段、不改形状**（`files` 已经是数组，不能动成对象）：

| 字段 | 含义 |
|---|---|
| `files_total` | **全量**条数（`files` 只是它的前 `files_limit` 条） |
| `files_limit` | 本次生效的条数上限，回显给 UI 写「仅显示前 N 条」 |
| `files_truncated` | `files.len() < files_total` |

- 常量 `CHANGELOG_FILES_LIMIT = 500`（`cm_api_contract::workspace`）。与
  `git_projection::MAX_LISTED_FILES` **同值但各自命名**：口径不同（那边是 porcelain 记录的未提交
  改动、这边是会话变更集），共用一个常量会让「改一个顺手改了另一个」。
- **`files_limit` 与 markdown 的字符预算互不裁剪**：`markdown` 仍按
  `session_workspace_changelist_max_chars`（默认 12000 **字符**）裁，`files` 只按**条数**裁。
  `markdown` 被裁到几乎为空时 `files` 仍完整，反之亦然（契约字段 doc + decl + 两个单测钉住）。
- **先截断、再算 `hunk_count`**：那是逐文件 `TextDiff`，第 501 条之后列表根本不展示，算它纯属浪费。
  副作用是语义性的、也是想要的：被截掉的条目**不带** hunk 数，客户端不会据此发起越界的 hunk 还原。
- 顺序 = 首次触碰顺序 → 「前 N 条」是确定的（不像 `/workspace/git?files=true` 那样还得按 path 排序）。

## 3. 片 2：`GET /workspace/changelog/diff`（按需，不是把 diff 塞进列表）

issue 允许「可选 unified diff」或「可按需请求单文件 diff」二选一。选**按需**：

- 默认 markdown 预算只有 12000 字符（且按 `len()/2` 估算），全量带 diff 塞不下几个文件 ——
  「一次带全量」等于给一个形同虚设的字段。
- 500 条 × 单文件 6000 字符上限的最坏值能到 3 MB，列表请求不该背这个。
- 交互上 Client 是「点开某个文件才要 diff」。

请求/响应：

```
GET /workspace/changelog/diff?conversation_id=<可选>&path=<必填>
200 {revision, path, status, hunk_count, diff, diff_truncated}
```

- `diff` 与 markdown 里那块**同一个生成器**：`changelist::unified_diff_for(path, baseline, current)`
  → `(text, truncated)`，内部 `TextDiff::from_lines(...).unified_diff().context_radius(3)` +
  `a/<path>` / `b/<path>` 头。`format_changelist_diff_block` 现在只是给它套 markdown 外壳。
  于是「未截断时 `diff` 的 `@@` 段数 == 列表的 `hunk_count`」**由构造保证**（单测 + HTTP 冒烟钉住，
  单测还对**改动间距 0..12 行**逐一验过：`context_radius(3)` 与 `grouped_ops(3)` 的分组规则一致）。
  **截断时这条不成立**：`diff` 只到第 6000 个字符，`@@` 可能少于 `hunk_count`（后者按**全文**算）——
  客户端别拿截断 diff 的段数去对齐 `hunks` 还原的下标。`unchanged`（净差异为零）的路径没有 hunk：
  `diff` 只剩头、`@@` 段数 0。
- 上限 `UNIFIED_DIFF_MAX_CHARS = 6000`（原 `MAX_UNIFIED_BLOCK_CHARS` 局部常量，提到 `pub`）。
  截断时返回**前缀**并置 `diff_truncated`，**不**把截断藏进文案（markdown 里那句
  「该文件 diff 已截断」是给人读的外壳，不是机器判据）。
- `path` **不 trim、不 reject unsafe**：这个端点只做一次 map 查表（key 是写工具给的路径），
  **不做路径解析**，所以没有越界面。空串 → 400 `WORKSPACE_PATH_EMPTY`；查不到 → 404
  `CHANGELOG_PATH_NOT_FOUND`；`" a.txt"` 也是 404（不当成 `a.txt`）。
  **`path` 缺省**（DTO 里 `#[serde(default)]`，与 `/workspace/file/raw` 同一写法）也走同一个
  400 `WORKSPACE_PATH_EMPTY`——不落进 axum 的纯文本 400，Client 拿到的始终是 `ApiError` 形状。
  另外：被 `files_limit` 截掉的条目**仍可单独取 diff**（按 path 查表，不受条数上限约束）。
- `revision` 与 `GET /workspace/changelog` 同口径：客户端可判断「这份 diff 是不是我刚拉的列表那一版」。
- 权限与既有工作区**读**路由同档（Bearer + 路径沙箱），不看 `permission_level`。
- 错误用 4XX（不是 `GET /workspace/changelog` 那种 200 + `error` 的历史形状），与同族的
  `POST /workspace/changelog/restore` 一致。

不为它加「一次带全量 diff」的 query 开关：那等于把 §2 的条数上限再复制一份到字符维度，
收益低（见上），且多一套截断语义要维护。

## 4. 与注入模型那份的关系（issue 第 6 条）

**同源**：`GET /workspace/changelog` 的 `markdown`、`files`，`GET /workspace/changelog/diff` 的
`diff`，以及注入模型的 `session_workspace_changelist` 正文，全部来自**同一个**
`WorkspaceChangelist`（`cm_tool_fs/changelist.rs`）的「会话内首次触碰基线」快照；`markdown` 与
注入正文甚至是同一个 `format_inner`。差别只在**预算**（注入 / markdown 是字符，`files` 是条数）。

## 5. 不做 / 已知取舍

- 不做 `only=changed` 之类过滤：`unchanged`（净差异为零，如还原回基线后）仍占 `files` 的名额。
- 不改 `markdown` 正文语义（issue 非目标）。
- 不做客户端启发式（`crabmate-client` 的 `frontend/src/domain/changelist.rs` 可在 Client 侧落地后整体删除
  —— 那是可核对点，不是本仓的活）。
- 大文件的 diff **计算**没短路：`hunk_count` 与 `diff` 都是现算（受 §2 的条数上限约束）。
- `files` 的条目类型仍只有四种；issue 里「未知类型可留空」没有出现（`ChangelistEntryState` 穷举）。

## 6. 对照 issue 验收

| 验收 | 落点 |
|---|---|
| 1 增 1 改 1 删 → 恰好 3 条、类型一致 | `handlers_changelist_read_http_tests.rs::changelog_files_are_structured_with_limit_meta`（另有 `#1655` 已有的 `changelog_files_is_structured_and_independent_of_markdown_budget` 钉死整份 `files` JSON） |
| 改正文措辞后结构化数据不变 | 结构只来自 registry（`#1655` 的既有用例），本轮 `files_are_not_cropped_by_the_markdown_budget` 补上「markdown 被裁、`files` 不受影响」 |
| 超上限有截断标志 | `changelog_files_truncated_over_limit_is_flagged`（501 条 → `files.len() == 500`、`files_total == 501`、`files_truncated == true`）+ `snapshot_entries_respects_limit_and_reports_total`（limit 0 / 2 / 3 三档） |
| 删除项可识别为「不可打开」 | `status = deleted`（既有）+ `diff_works_for_added_and_deleted_paths`（删/增两种形态都能取 diff） |
| 单测 + 路径表文档同步 + 契约 tag | `changelist_tests.rs` 三个新用例、两个 HTTP 冒烟文件；`docs/命令行与路由.md` / `docs/en/CLI.md` / `docs/开发文档.md` / `README.md`(+zh) / `docs/openapi.json`；`client-contract-v*` 按 `docs/发布流程.md` 在发版时打 |
