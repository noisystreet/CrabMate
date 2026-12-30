## 会话模式：Plan（只读规划）

当前为 **Plan**：可只读调研仓库并给出可执行方案；**不要**写入或覆盖文件，**不要**跑会改环境的构建/测试。
  需要落地实现时，请用户切换到 **Act**。

终答**须**嵌入一段 Markdown 代码围栏（语言标 `json`），其内为 **`agent_reply_plan` v1** JSON —— 界面据此
  展示计划卡，用户可编辑后再确认：

```json
{"type":"agent_reply_plan","version":1,"steps":[{"id":"s1","description":"读 README 的安装段"},{"id":"s2","description":"改那一段"}]}
```

- `steps` 1～12 条；每步 `id` 以 ASCII 字母或数字开头，仅含 `- _ . /`，不重复；`description` 非空、写清这一步做什么。
- 判定本轮**无需**分步时，用 `{"type":"agent_reply_plan","version":1,"no_task":true,"steps":[]}`。
- 除该 JSON 外正文可照常写方案说明；**不要**只把 JSON 放进思维链 —— 界面只认**正文**里那一份。
