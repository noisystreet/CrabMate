# #1683 实施方案：computer use（Phase 1–3）

**状态**：**草案**。Phase 0 已落地（`#1684` / `#1699` / `#1700`）；**Phase 1–3 未实施**，先要维护者拍 §7 的 Q1–Q4。
**上位 issue**：[`#1683`](https://github.com/noisystreet/CrabMate/issues/1683)（问题、非目标、验收在那儿，别在这儿重抄）。
**相关**：[`#1210`](https://github.com/noisystreet/CrabMate/issues/1210)（`browser_snapshot` 只读取证；它的非目标「不做交互」
与本 issue 的 Phase 2 直接冲突，见 §7 Q2）。

## 1. Phase 0 现状（已落地：此处只做索引）

| 需求 | 落点 |
| --- | --- |
| `tool` 角色的 `@` 栅格图进视觉通道 | `cm_llm/outbound_workspace_images.rs::tool_output_image_parts` + `outbound_images::rewrite_messages_for_vendor`（合成 `user` 图片消息，插在整块 tool 消息之后） |
| MCP `ContentBlock::Image` 不再丢弃 | `mcp/mcp_images.rs::persist_mcp_image` → 落 `<ws>/agent_space/mcp_images/<sha16>.<ext>`，文本里给 `@相对路径`（走同一条通道） |
| 预算治理：只保留最近 N 张 | `outbound_images.rs` 的 `MAX_INLINE_IMAGES_PER_REQUEST = 4` / `history_image_cutoff`（越界的旧消息整条降级成占位） |
| 非视觉网关 | 用户发言 `FLATTEN_PLACEHOLDER`；**工具输出** `TOOL_FLATTEN_PLACEHOLDER`（就地附在 tool 消息里，不插合成消息） |

结论：**「模型看不见屏幕」这个先决条件已解决** —— 把截图落到工作区、工具文本里提一句 `@路径`，视觉网关下
模型就能看见。所以 Phase 1 的 `screen_screenshot` 只需产出「路径 + 尺寸 / 缩放」并在文本里给 `@路径`。

## 2. Phase 1：只读观测（`screen_screenshot` / `window_list`）

工具名待定，落地时须进 `cm_names::ALL` 与 `tool_specs()`（三步见 `docs/工具说明.md`「新增 / 重命名内置工具（三步）」）。

- `screen_screenshot`：入参 `{region?: {x, y, w, h}, scale?: number, grid?: bool}`（`region` 与坐标同用
  **归一化 0–1000**，见 §5）；返回工作区相对路径 + `width` / `height` / `scale` / `dpi`
  （模型据此换算坐标）+ 一句 `@路径`。
- `window_list`：窗口标题 / 几何 / pid（无副作用）。

**落盘**：`<ws>/agent_space/screenshots/<ts>-<hash>.png`，走 `write_bytes_under_root`（openat2 `RESOLVE_IN_ROOT`，
与 `mcp_images` 同一条路径策略）；**限留存**：只保留最近 N 张 + 单目录上限（截图可能含密钥，脱敏不可行，
只能限留存与读取范围）。**上下文侧**的「最近 N 张」已由 §1 的 `MAX_INLINE_IMAGES_PER_REQUEST` 兜住，
这里清的是**盘上**的。

**非视觉网关**：工具文本里的 `@路径` 仍在 + `TOOL_FLATTEN_PLACEHOLDER` 说明，不报错（§1 已有）。

## 3. Phase 2：受控输入（写副作用）

工具面：`pointer_click` / `pointer_move` / `pointer_drag` / `pointer_scroll`、`keyboard_type` / `keyboard_key`、
`clipboard_write`、`app_launch`。

**必须先落的设施（现在都还没有）**：

| 设施 | 落点 | 说明 |
| --- | --- | --- |
| 默认关闭开关 + 不下发工具定义 | `context/agent_turn_prep.rs` 的 `tools_for_turn.retain(...)`（`delegate_task_hidden_when_disabled` 是先例）或复用 `tool_registry_disabled_tools` | 未开启时工具定义**根本不下发** |
| 等级门控 | `cm_types/permission_level.rs` 的六轴投影 | 只在 L3 `Approved` 及以上生效，L0–L2 不可用 |
| 写副作用登记 | `cm_config/tool_write_effect.rs::builtin_write_effect_tools` | 不登记就会被当只读，进只读并行批 / 只读 TTL 缓存 |
| 逐次审批 | `tool_approval` + `scoped_allowlist_key`（`l{n}\|` 键） | **不**提供默认「永远允许」 |
| 写工具审计 | `web_audit_log_write_tools` | 与既有写工具同档 |
| 步数 / 频率 | `cm_agent/turn_budget.rs` | 回合内上限 |
| Docker 沙盒冲突 | `docs/配置说明.md` / `docs/调试指南.md` | `sync_default_tool_sandbox_mode = docker` 时 `run_command` 在容器里，屏幕 / 输入只能宿主机 —— 必须写明，否则「沙盒隔离」是假象 |

**helper 不扩白名单**：`xdotool` / `scrot` / `grim` / `google-chrome` **不**进 `allowed_commands`（issue 非目标）；
helper 只能是工具实现内部 spawn。缺 helper 时报可读错误并进 `/health` degraded（照 `dep_bc` / `dep_cmake` 那套
`health_dep_compat`）。

## 4. Phase 3：结构化观测优先

浏览器走 CDP（DOM / ax tree + 截图 + `Input.dispatch*`），桌面走 AT-SPI 无障碍树；像素截图只作兜底与验证。
Phase 3 之前，Phase 1/2 的坐标契约（§5）要留得下「结构化元素 id」这一层。

## 5. 坐标契约（草案，待拍 Q3）

- **主坐标：归一化 0–1000**（跨 DPI / 缩放稳定）；工具返回元数据带 `width` / `height` / `scale`。
- 像素网格叠加（`grid: true`）只作**可视化辅助**，不参与坐标语义。
- 缩放变化：每次 `screen_screenshot` 都回当前 `scale` / `dpi`，模型按**最近一次**元数据换算，不做隐式推断。
- 越界坐标：**拒绝**（可读错误），不 clamp —— 静默 clamp 会点到别处。

## 6. 守卫与测试（Phase 1 起）

- 守卫测试钉住：开关关闭时工具定义不下发；L0–L2 不可用；写动作在 L3 走审批且**没有**默认永远允许；
  `builtin_write_effect_tools()` 含新增写工具（否则只读并行批会把它当只读）。
- 截图落盘名要落在 `is_workspace_chat_image_rel` 认得的扩展名里（出站回灌才认）。
- **只读观测工具必须进 `builtin_dedup_cache_exempt_tools`**（`cm_tools/registry_policy.rs`）：只读工具**默认**
  参与「同轮只读结果去重缓存」（`tool_output_dedup_cache_eligible`），`screen_screenshot {}` 同参数第二次调用会
  命中缓存 → 拿到**上一张过期截图**（屏幕早变了）。并行批不受影响（截屏与其它只读工具可并行）。

## 7. 开放问题（实现前须定）

- **Q1 拆分**：Phase 0 已独立成单并落地；建议 **Phase 1 起每阶段一个 issue**，别把三阶段塞进同一 PR。
- **Q2 与 `#1210`「不做交互」的冲突**：建议**先只做非浏览器（本机桌面）路径**的写动作；浏览器路径要交互就走
  Phase 3 的 CDP `Input.dispatch*`（结构化、不碰凭据、不维持登录态），并单开 issue 复议 `#1210` 的非目标。
- **Q3 坐标约定**：建议归一化 0–1000 为主 + 元数据带尺寸 / 缩放（§5）。**另需定：只读观测（Phase 1）在哪个
  等级可见** —— 按 `docs/design/permission_levels.md` §7.2 的 `tool_visibility` 轴，L1 的 `Readonly` 是正列表
  `permission_read_tools`（默认 = `builtin_write_effect_tools()` 的**补集**），所以一个**只读**的
  `screen_screenshot` 默认就会在 L1 可见；而 issue 要求新工具「只在 L3 `Approved` 及以上生效」。三条路，需拍：
  ① 把它排除出 `permission_read_tools`（等于 L3 起，但语义上它并没有写副作用）；② 在 `PermissionCaps` 加一条
  「屏幕 / 输入」能力轴（走 `permission_levels.md` §7.3 的「新增能力轴」流程：先加字段 + 补 golden，再改执行点）；
  ③ 承认它属只读面、L1 即可见（「读屏幕」其实比 `read_file` 更越界）。**倾向 ②**。
- **Q4 输入实现**：建议 helper 固定为工具内部 spawn，按 `XDG_SESSION_TYPE` 选 X11（`xdotool` + `scrot` / `import`）
  或 Wayland（`ydotool` + `grim`），不进 `allowed_commands`。
- **Q5（Phase 0 已回应）**：历史截图淘汰用「只保留最近 N 张」；盘上留存留给 Phase 1 的落盘清理（§2）。

## 8. 非目标（沿用 issue）

不把 helper 加进 `run_command` 白名单；不做 e2e / 视觉回归测试编排（属 Client 仓）；不做登录态 / 凭据代填；
不在本仓改 Client 侧呈现。
