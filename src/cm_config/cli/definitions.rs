//! `clap` 派生类型与解析后的中间结构（`ParsedCliArgs` 等在 `parse` 模块组装）。

use clap::{CommandFactory, Parser, Subcommand, ValueEnum};

/// 各子命令共用的全局选项（须写在子命令之前：crabmate --config x serve）。
#[derive(Parser, Debug, Clone, Default)]
pub struct GlobalOpts {
    /// 显式指定配置文件路径（覆盖默认的 cwd / XDG config.toml 搜索）
    #[arg(long, global = true)]
    pub config: Option<String>,

    /// 启动时指定初始工作区路径（覆盖配置中的 run_command_working_dir，仅当前进程生效）
    #[arg(long, global = true)]
    pub workspace: Option<String>,

    /// 禁用所有工具调用，仅作为普通 Chat 使用
    #[arg(long, global = true)]
    pub no_tools: bool,

    /// 模型上下文窗口 token 上限（输入+输出），覆盖配置 llm_context_tokens / CM_LLM_CONTEXT_TOKENS；省略则使用配置文件；0 视为不覆盖
    #[arg(long = "llm-context-tokens", global = true, value_name = "N")]
    pub llm_context_tokens: Option<u32>,

    /// 将日志追加写入指定文件（与 RUST_LOG 配合）。未设置 RUST_LOG 时，指定本选项会启用默认 info 级别写入，并同时输出到 stderr
    #[arg(long, global = true, value_name = "FILE")]
    pub log: Option<String>,
}

/// Web 服务
#[derive(Parser, Debug, Clone)]
pub struct ServeCmd {
    /// 监听端口（默认 8080）
    #[arg(long = "port", value_name = "PORT")]
    pub port: Option<u16>,

    /// 监听 IP（默认 127.0.0.1）；局域网可设 0.0.0.0
    #[arg(long, value_name = "ADDR")]
    pub host: Option<String>,

    /// 监听成功后向 stdout 输出一行 {"event":"web_ready",...} JSON；壳不再依赖，仅脚本/工具。
    /// 旧旗标名 --desktop-ready-json 已弃用（仍作别名接受）。
    #[arg(long = "web-ready-json", visible_alias = "desktop-ready-json")]
    pub web_ready_json: bool,

    /// 以待绑定工作区启动：不设初始工作区，等 client 通过 POST /workspace 绑定。
    /// 未绑定时工具调用一律拒绝（WORKSPACE_NOT_SET），避免静默落到配置的默认目录。
    /// 仅供 crabmatectl 起的实例使用；与 --workspace 互斥（同时给出无意义）。
    #[arg(long = "workspace-unset", conflicts_with = "workspace")]
    pub workspace_unset: bool,

    /// 跳过命令白名单（allowed_commands）：run_command 不再做命令名校验，一律放行。
    /// 仅供完全信任或已隔离（容器/专属主机）的环境使用；不影响工作区外路径审批与参数安全检查。
    #[arg(long = "yes")]
    pub yes: bool,
}

/// `serve` 默认端口（`crabmate serve` 不带参数时的 CLI 契约）。
pub const DEFAULT_SERVE_PORT: u16 = 8080;

impl ServeCmd {
    /// 实际监听端口：`--port`，未给出则 [`DEFAULT_SERVE_PORT`]。
    ///
    /// 派生量做成方法而不是 `ParsedCliArgs` 的字段（S5，见 #1295）：它是「我们怎么解释
    /// 参数」，不是「用户给了什么」；契约测试也能直接断言它。
    pub fn bind_port(&self) -> u16 {
        self.port.unwrap_or(DEFAULT_SERVE_PORT)
    }
}

/// `doctor` 的选项：默认只给**结论 + 关键行**（≤ 15 行）。
#[derive(Parser, Debug, Clone, Default)]
pub struct DoctorCmd {
    /// 输出机器可读 JSON（`schema` / `verdict` / `blocks`，键与 `--verbose` 的分块一一对应）
    #[arg(long)]
    pub json: bool,

    /// 展开全量诊断块（默认只给结论 + 关键行）
    #[arg(long)]
    pub verbose: bool,
}

/// `config` 的子命令；**不带子命令 = 原「配置检查」一行**（向后兼容）。
#[derive(Parser, Debug, Clone, Default)]
pub struct ConfigCmd {
    #[command(subcommand)]
    pub sub: Option<ConfigSubCmd>,
}

#[derive(Subcommand, Debug, Clone)]
pub enum ConfigSubCmd {
    /// 某个键「哪一层写过、写成什么、写在哪」（写入侧；语义见 docs/配置说明.md）
    Get(ConfigGetCmd),
    /// 受监视键的**生效值**与来源（与 `doctor` 的「配置层溯源」同源）
    Show(ConfigShowCmd),
}

#[derive(Parser, Debug, Clone)]
pub struct ConfigGetCmd {
    /// TOML 键名（平铺名，如 max_tokens；不写 agent. 前缀）
    pub key: String,
}

#[derive(Parser, Debug, Clone, Default)]
pub struct ConfigShowCmd {
    /// 生效值视图（默认即此，写出来只是显式）
    #[arg(long)]
    pub effective: bool,
    /// 机器可读 JSON（schema=crabmate.config.effective.v1）
    #[arg(long)]
    pub json: bool,
}

/// 批量测评
#[derive(Parser, Debug, Clone)]
pub struct BenchCmd {
    #[arg(long, value_name = "TYPE")]
    pub benchmark: Option<String>,

    #[arg(long, value_name = "FILE")]
    pub batch: Option<String>,

    #[arg(long, value_name = "FILE")]
    pub batch_output: Option<String>,

    #[arg(long, value_name = "SECS", default_value = "300")]
    pub task_timeout: u64,

    #[arg(long, value_name = "N", default_value = "0")]
    pub max_tool_rounds: usize,

    #[arg(long, value_name = "N", default_value = "1")]
    pub samples: usize,

    #[arg(long)]
    pub resume: bool,

    #[arg(long, value_name = "FILE")]
    pub bench_system_prompt: Option<String>,
}

/// Web API Bearer：写入/查询/清除系统钥匙串（与 Web「Web API 共享密钥」同源；不要求 API_KEY）
#[derive(Parser, Debug, Clone)]
#[command(name = "web-bearer")]
pub struct WebBearerCmd {
    #[command(subcommand)]
    pub sub: WebBearerSubCmd,
}

#[derive(Subcommand, Debug, Clone)]
pub enum WebBearerSubCmd {
    /// 是否已在系统钥匙串设置 Web API Bearer（不打印明文）
    Status,
    /// 写入系统钥匙串（与 CM_WEB_API_BEARER_TOKEN / TOML 为空时 serve 回退同源）
    Set(WebBearerSetCmd),
    /// 清除系统钥匙串中的 Web API Bearer
    Clear,
}

#[derive(Parser, Debug, Clone)]
pub struct WebBearerSetCmd {
    /// 共享密钥（会出现在 shell 历史 / ps；推荐改用 --stdin / --from-env，或无参数时交互隐藏输入）
    #[arg(value_name = "TOKEN")]
    pub token: Option<String>,

    /// 从标准输入读取密钥（一行；适合 printf '%s' "$TOKEN" | crabmate web-bearer set --stdin）
    #[arg(long)]
    pub stdin: bool,

    /// 从环境变量 CM_WEB_API_BEARER_TOKEN 读取并写入钥匙串（不经 argv）
    #[arg(long)]
    pub from_env: bool,
}

/// `web-bearer` 解析结果（供 `runtime` 执行；**不要**求 `API_KEY`）
#[derive(Debug, Clone)]
pub enum WebBearerCli {
    Status,
    /// `token` 仅在解析到位置参数时有值；`--stdin` / `--from-env` / 交互提示在运行时解析
    Set {
        token: Option<String>,
        stdin: bool,
        from_env: bool,
    },
    Clear,
}

/// MCP 运维子命令（只读列出本进程内 stdio 会话缓存）
#[derive(Parser, Debug, Clone)]
pub struct McpCmd {
    #[command(subcommand)]
    pub sub: McpSubCmd,
}

#[derive(Subcommand, Debug, Clone)]
pub enum McpSubCmd {
    /// 列出与当前配置指纹一致的已缓存 MCP 会话及合并后的 OpenAI 工具名
    List(McpListCmd),
    /// 在本进程 stdin/stdout 上运行 MCP server，暴露内置工具（不要求 API_KEY；无传输鉴权）
    Serve(McpServeCmd),
}

#[derive(Parser, Debug, Clone)]
pub struct McpListCmd {
    /// 按配置尝试建立一次 stdio 连接并刷新进程内缓存（排障用；会启动 user-data 中配置的子进程）
    #[arg(long)]
    pub probe: bool,
}

#[derive(Parser, Debug, Clone)]
pub struct McpServeCmd {
    /// 不向客户端列出任何工具（仍接受 tools/call，将返回未知工具）
    #[arg(long)]
    pub no_tools: bool,
    /// TCP 端口（默认 0 表示 stdio 模式）。设置后监听 TCP 连接而非 stdio。
    #[arg(long, default_value_t = 0)]
    pub port: u16,
}

/// 工作流作者层：YAML / Markdown → workflow.nodes 编译与校验（不要求 API_KEY）
#[derive(Parser, Debug, Clone)]
pub struct WorkflowCmd {
    #[command(subcommand)]
    pub sub: WorkflowSubCmd,
}

#[derive(Subcommand, Debug, Clone)]
pub enum WorkflowSubCmd {
    /// 编译作者层 YAML 为 workflow_execute JSON（stdout）
    Compile(WorkflowFileCmd),
    /// 编译并校验 DAG（拓扑层、工具参数 schema）
    Validate(WorkflowFileCmd),
    /// 编译并执行 DAG（与 Agent 调 workflow_execute + workflow_file 相同；不要求 API_KEY）
    Run(WorkflowFileCmd),
}

#[derive(Parser, Debug, Clone)]
pub struct WorkflowFileCmd {
    /// .yaml / .yml 或含 crabmate-workflow 代码块的 .md
    pub file: String,
    /// validate 时以 JSON 打印层与节点摘要
    #[arg(long)]
    pub json: bool,
}

/// `workflow validate|compile` 解析结果
#[derive(Debug, Clone)]
pub struct WorkflowFileCli {
    pub file: String,
    pub json: bool,
}

/// 动态工具模板与校验
#[derive(Parser, Debug, Clone)]
pub struct PluginCmd {
    #[command(subcommand)]
    pub sub: PluginSubCmd,
}

#[derive(Subcommand, Debug, Clone)]
pub enum PluginSubCmd {
    /// 生成 plugins/*.json 动态工具模板（名称须以 dyn__ 开头）
    Init(PluginInitCmd),
    /// 列出工作区 plugins/*.json 及校验状态
    List(PluginListCmd),
    /// 校验工作区 plugins/*.json 动态工具定义
    Validate(PluginValidateCmd),
}

#[derive(Parser, Debug, Clone)]
pub struct PluginInitCmd {
    /// 工具名（必须 dyn__ 前缀）
    #[arg(long, value_name = "NAME")]
    pub name: String,
    /// 工具描述
    #[arg(long, value_name = "TEXT")]
    pub description: Option<String>,
    /// 执行命令（须在 allowed_commands 白名单）
    #[arg(long, value_name = "CMD")]
    pub command: Option<String>,
    /// 固定命令参数（可重复）
    #[arg(long = "arg", value_name = "ARG")]
    pub args: Vec<String>,
    /// 是否在命令尾部追加原始 args_json
    #[arg(long, default_value_t = true)]
    pub pass_args_json: bool,
    /// 输出文件（默认 plugins/NAME.json，NAME 为工具名去掉 dyn__ 前缀）
    #[arg(long, value_name = "FILE")]
    pub output: Option<String>,
}

#[derive(Parser, Debug, Clone)]
pub struct PluginValidateCmd {
    /// 仅校验指定文件（默认扫描整个 plugins/*.json）
    #[arg(long, value_name = "FILE")]
    pub file: Option<String>,
    /// 以 JSON 输出结果（便于 CI 机器读取）
    #[arg(long)]
    pub json: bool,
    /// 以 JSONL 输出结果（每行一个对象，便于管道处理）
    #[arg(long)]
    pub jsonl: bool,
}

#[derive(Parser, Debug, Clone)]
pub struct PluginListCmd {
    /// 仅列出指定文件（默认扫描整个 plugins/*.json）
    #[arg(long, value_name = "FILE")]
    pub file: Option<String>,
    /// 以 JSON 输出结果（便于 CI 机器读取）
    #[arg(long)]
    pub json: bool,
    /// 以 JSONL 输出结果（每行一个对象，便于管道处理）
    #[arg(long)]
    pub jsonl: bool,
}

/// 将会话 JSON 导出为与 Web 一致的 chat_export_*.json / .md（不要求 API_KEY）
#[derive(Parser, Debug, Clone)]
pub struct SaveSessionCmd {
    /// 导出格式（默认两者皆写）
    #[arg(long, value_enum, default_value_t = SaveSessionFormat::Both)]
    pub format: SaveSessionFormat,

    /// JSON 信封 projection：raw（完整 Message，可 tool-replay）或 display（展示投影，不可直接 tool-replay）；默认 raw
    #[arg(long, value_enum, default_value_t = SaveSessionProjection::Raw)]
    pub projection: SaveSessionProjection,

    /// 会话文件（默认：工作区根下 .crabmate/tui_session.json）
    #[arg(long, value_name = "FILE")]
    pub session_file: Option<String>,
}

/// 回填会话库 layout_meta_json（#1338 E4/S3 前置；默认 dry-run，不写盘）
#[derive(Parser, Debug, Clone)]
pub struct BackfillLayoutCmd {
    /// 真正写盘（缺省只报告候选 / 可回填行数）
    #[arg(long)]
    pub apply: bool,

    /// 会话库路径（缺省取配置 conversation_store_sqlite_path；相对路径按当前工作目录解析，与 serve 一致）
    #[arg(long, value_name = "FILE")]
    pub db: Option<String>,
}

/// `save-session --format` 取值
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub enum SaveSessionFormat {
    /// 仅 JSON（ChatSessionFile v1，与前端导出同形）
    Json,
    /// 仅 Markdown
    Markdown,
    /// JSON + Markdown 各一份
    #[default]
    Both,
}

/// `save-session --projection` 取值（JSON 信封；Markdown 不受影响）
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub enum SaveSessionProjection {
    /// 完整 OpenAI 形 Message（默认；可 tool-replay）
    #[default]
    Raw,
    /// 展示投影瘦消息（对齐 Web/Tauri；不可直接 tool-replay）
    Display,
}

/// 解析后的 `save-session` 参数（供 `runtime::cli` 执行）
#[derive(Debug, Clone)]
pub struct SaveSessionCli {
    pub format: SaveSessionFormat,
    pub projection: SaveSessionProjection,
    pub session_file: Option<String>,
}

/// `tool-replay` 子命令解析结果（供 `runtime::cli` 执行）
#[derive(Debug, Clone)]
pub enum ToolReplayCli {
    /// 从会话 JSON 提取工具调用序列为 fixture
    Export {
        session_file: Option<String>,
        output: Option<String>,
        note: Option<String>,
    },
    /// 按 fixture 重放工具（不调用大模型）
    Run {
        fixture: String,
        compare_recorded: bool,
    },
}

/// 从 chat_export / tui_session.json 提取工具步骤为可重放 fixture，或重放 fixture（不要求 API_KEY）
#[derive(Parser, Debug, Clone)]
pub struct ToolReplayCmd {
    #[command(subcommand)]
    pub sub: ToolReplaySubCmd,
}

#[derive(Subcommand, Debug, Clone)]
pub enum ToolReplaySubCmd {
    /// 写入工作区根下 .crabmate/exports/tool_replay_*.json（或 --output）
    Export(ToolReplayExportCmd),
    /// 在当前工作区按配置执行 fixture 中每条工具（与对话路径相同 run_tool）
    Run(ToolReplayRunCmd),
}

#[derive(Parser, Debug, Clone)]
pub struct ToolReplayExportCmd {
    /// 会话 JSON（默认：工作区根下 .crabmate/tui_session.json；可与 save-session 导出文件相同）
    #[arg(long, value_name = "FILE")]
    pub session_file: Option<String>,

    /// 输出路径（默认：exports 目录下带时间戳文件名）
    #[arg(long, value_name = "FILE")]
    pub output: Option<String>,

    /// 写入 fixture 顶层的可选说明（供人读）
    #[arg(long, value_name = "TEXT")]
    pub note: Option<String>,
}

#[derive(Parser, Debug, Clone)]
pub struct ToolReplayRunCmd {
    /// tool-replay export 生成的 JSON
    #[arg(long, value_name = "FILE")]
    pub fixture: String,

    /// 若步骤含 recorded_output，与本次执行结果做字符串全等比较；有不一致则退出码 6
    #[arg(long)]
    pub compare_recorded: bool,
}

/// e2e 真实 LLM 端到端测试子命令。
#[derive(Parser, Debug, Clone)]
pub struct E2eCmd {
    /// e2e 模式：real（默认，调用真实 LLM）、record、replay
    #[arg(long, value_name = "MODE", default_value = "real")]
    pub mode: String,

    /// artifact 输出目录（默认 .crabmate/e2e_artifacts）
    #[arg(long = "output-dir", value_name = "DIR")]
    pub output_dir: Option<String>,

    /// 录制数据目录（默认 tests/fixtures/llm_recordings）
    #[arg(long = "recordings-dir", value_name = "DIR")]
    pub recordings_dir: Option<String>,

    /// 外部场景文件（JSON/YAML），不指定则使用预设场景
    #[arg(long = "scenarios-file", value_name = "FILE")]
    pub scenarios_file: Option<String>,

    /// 启用 LLM-as-Judge 评分（需额外 API 调用）
    #[arg(long)]
    pub judge: bool,
}

/// `e2e` 解析结果（供 `cli_run` 执行）。
#[derive(Debug, Clone)]
pub struct E2eCliArgs {
    pub mode: String,
    pub output_dir: Option<String>,
    pub recordings_dir: Option<String>,
    pub scenarios_file: Option<String>,
    pub judge: bool,
}

impl From<&E2eCmd> for E2eCliArgs {
    fn from(c: &E2eCmd) -> Self {
        Self {
            mode: c.mode.clone(),
            output_dir: c.output_dir.clone(),
            recordings_dir: c.recordings_dir.clone(),
            scenarios_file: c.scenarios_file.clone(),
            judge: c.judge,
        }
    }
}

// 顶层子命令分「日常」与「运维与开发」两层：clap 4 的子命令列表只有一个标题
// （`subcommand_help_heading`），不能按子命令分组；所以用 `display_order` 把日常项排在
// 前、运维项排在后，并在运维项的 about 上打 `【运维与开发】` 前缀。
// 这里故意用 `//` 而不是 `///`：clap derive 会把枚举的 doc 注释当 about 显示到 `--help` 顶部。
#[derive(Subcommand, Debug, Clone)]
pub enum Commands {
    /// 启动 HTTP API（纯 API，不托管 UI；默认端口 8080）
    #[command(display_order = 0)]
    Serve(ServeCmd),
    /// 配置与自检（不带子命令 = 配置检查；`get` / `show` 见 `crabmate config --help`）
    #[command(display_order = 1)]
    Config(ConfigCmd),
    /// 一页本地诊断（Rust/npm/前端路径、白名单条数等；人读，脱敏；不要求 API_KEY）
    #[command(display_order = 2)]
    Doctor(DoctorCmd),
    /// 设置/查询/清除 Web API Bearer（系统钥匙串；不要求 API_KEY）
    #[command(name = "web-bearer", display_order = 3)]
    WebBearer(WebBearerCmd),
    /// 列出兼容网关 GET …/models 的模型 id（llm_http_auth_mode=bearer 时需 API_KEY；部分网关无此端点）
    #[command(display_order = 4)]
    Models,
    /// 探测 api_base 上 models 端点连通性与 HTTP 状态（llm_http_auth_mode=bearer 时需 API_KEY）
    #[command(display_order = 5)]
    Probe,
    /// 从会话文件导出 JSON/Markdown 到工作区 .crabmate/exports/（与 Web 导出约定一致；不要求 API_KEY）
    #[command(
        name = "save-session",
        visible_alias = "export-session",
        display_order = 6
    )]
    SaveSession(SaveSessionCmd),
    /// 【运维与开发】批量 benchmark 测评（JSONL）
    #[command(display_order = 10)]
    Bench(BenchCmd),
    /// 【运维与开发】工具调用时间线导出与重放（fixture / 回归；不要求 API_KEY）
    #[command(name = "tool-replay", display_order = 11)]
    ToolReplay(ToolReplayCmd),
    /// 【运维与开发】从 SSE 事件录制文件回放 AG-UI 事件到 TurnLayout 投影（不要求 API_KEY）
    #[command(name = "sse-replay", display_order = 12)]
    SseReplay(SseReplayCmd),
    /// 【运维与开发】回填会话库 layout_meta_json（#1338 S3 前置；默认 dry-run，不要求 API_KEY）
    #[command(name = "backfill-layout", display_order = 13)]
    BackfillLayout(BackfillLayoutCmd),
    /// 【运维与开发】MCP stdio 客户端运维：列出本进程内已缓存会话（不要求 API_KEY）
    #[command(display_order = 14)]
    Mcp(McpCmd),
    /// 【运维与开发】动态工具模板与校验（工作区 plugins/*.json）
    #[command(display_order = 15)]
    Plugin(PluginCmd),
    /// 【运维与开发】工作流作者层 YAML/Markdown 编译与校验（不要求 API_KEY）
    #[command(display_order = 16)]
    Workflow(WorkflowCmd),
    /// 【运维与开发】真实 LLM e2e 端到端测试（需 API_KEY）
    #[command(display_order = 17)]
    E2e(E2eCmd),
}

impl Commands {
    /// 子命令的对外名字（与 clap `#[command(name = ...)]` 一致），供分派层拼错误信息。
    ///
    /// 穷尽 `match` 是刻意的：新增 `Commands` 变体时编译器会强制在这里补一行。
    pub fn name(&self) -> &'static str {
        match self {
            Commands::Serve(_) => "serve",
            Commands::Bench(_) => "bench",
            Commands::Config(_) => "config",
            Commands::Doctor(_) => "doctor",
            Commands::WebBearer(_) => "web-bearer",
            Commands::Models => "models",
            Commands::Probe => "probe",
            Commands::SaveSession(_) => "save-session",
            Commands::ToolReplay(_) => "tool-replay",
            Commands::SseReplay(_) => "sse-replay",
            Commands::BackfillLayout(_) => "backfill-layout",
            Commands::Mcp(_) => "mcp",
            Commands::Plugin(_) => "plugin",
            Commands::Workflow(_) => "workflow",
            Commands::E2e(_) => "e2e",
        }
    }
}

#[derive(Parser, Debug)]
#[command(
    name = "crabmate",
    version,
    about = "基于 OpenAI 兼容 chat/completions 的 Rust AI Agent；本仓以 serve 为执行权威。官方终端为 Client 仓 crabmate-tui",
    after_long_help = "官方对话请：crabmate serve + Client crabmate-tui / 桌面 / WASM。同进程 chat|repl|tui 入口已移除（见 docs/design/client_shell_split.md）。运维子命令与 SSE：docs/命令行与路由.md、docs/SSE协议.md。"
)]
pub struct RootCli {
    #[command(flatten)]
    pub global: GlobalOpts,

    /// 须显式子命令（如 serve、doctor）；无默认 repl
    #[command(subcommand)]
    pub command: Commands,
}

/// 与当前构建一致的根级 `clap::Command`，供 **`crabmate-gen-man`** 生成 `man/crabmate.1`（troff）。
pub fn root_clap_command_for_man_page() -> clap::Command {
    RootCli::command()
}

/// Benchmark 批量测评相关的 CLI 参数。
#[derive(Debug, Clone, Default)]
pub struct BenchmarkCliArgs {
    pub benchmark: Option<String>,
    pub batch: Option<String>,
    pub batch_output: Option<String>,
    pub task_timeout: u64,
    pub max_tool_rounds: usize,
    pub samples: usize,
    pub resume: bool,
    pub system_prompt_file: Option<String>,
}

impl From<&BenchCmd> for BenchmarkCliArgs {
    fn from(c: &BenchCmd) -> Self {
        Self {
            benchmark: c.benchmark.clone(),
            batch: c.batch.clone(),
            batch_output: c.batch_output.clone(),
            task_timeout: c.task_timeout,
            max_tool_rounds: c.max_tool_rounds,
            samples: c.samples,
            resume: c.resume,
            system_prompt_file: c.bench_system_prompt.clone(),
        }
    }
}

/// 解析后的全局选项（[`ParsedCliArgs::global`]）。
///
/// 与 clap 的 [`GlobalOpts`] 分开：这里是**清洗后**形态（`--log` 去空白、`--llm-context-tokens`
/// 的 `0` 折叠为 `None`），且不含任何子命令载荷——子命令原样留在 [`ParsedCliArgs::command`]。
#[derive(Debug, Clone, Default)]
pub struct CliGlobals {
    pub config_path: Option<String>,
    pub workspace: Option<String>,
    pub no_tools: bool,
    pub log_file: Option<String>,
    pub llm_context_tokens: Option<u32>,
}

/// [`parse_args`](super::parse::parse_args) 的返回值。
///
/// **子命令载荷原样保留在 [`Self::command`] 里**（S5，见 #1295）。早先这里把 14 个
/// [`Commands`] 变体拆成二十多个平铺 `Option<XxxCli>` 字段，`cli_run` 再用一串 `try_*`
/// 猜回「到底是哪个子命令」：那段往返会丢信息（字段与子命令的对应关系没有类型约束），
/// 加一个子命令要同时改 `Commands` / 本结构 / `EarlyCliDispatch` 三处。
///
/// 派生量（`serve` 的端口默认值、`CM_HTTP_HOST` 回退）不属于解析结果，下沉到对应
/// 子命令分支自己算，放在这里等于把「用户给了什么」和「我们怎么解释」混成一个字段。
#[derive(Debug, Clone)]
pub struct ParsedCliArgs {
    pub global: CliGlobals,
    pub command: Commands,
}

/// `plugin init` 解析结果（供 `runtime::cli` 执行）
#[derive(Debug, Clone)]
pub struct PluginInitCli {
    pub name: String,
    pub description: Option<String>,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub pass_args_json: bool,
    pub output: Option<String>,
}

/// `plugin validate` 解析结果（供 `runtime::cli` 执行）
#[derive(Debug, Clone)]
pub struct PluginValidateCli {
    pub file: Option<String>,
    pub json: bool,
    pub jsonl: bool,
}

/// `plugin list` 解析结果（供 `runtime::cli` 执行）
#[derive(Debug, Clone)]
pub struct PluginListCli {
    pub file: Option<String>,
    pub json: bool,
    pub jsonl: bool,
}

/// `sse-replay` 子命令：从 `sse-replay-events.jsonl` 回放 AG-UI 事件并投影为 Web 块布局行。
#[derive(Parser, Debug, Clone)]
pub struct SseReplayCmd {
    /// sse-replay-events.jsonl 文件路径
    pub file: String,

    /// 输出格式：rows（默认，投影行列表）或 canonical（canonical Turn 状态）
    #[arg(long, default_value = "rows")]
    pub format: String,

    /// 仅输出指定 job_id 的事件（0 表示全部）
    #[arg(long, default_value_t = 0)]
    pub job_id: u64,
}

/// `sse-replay` 解析结果（供 `runtime::cli` 执行；**不要**求 API_KEY）
#[derive(Debug, Clone)]
pub struct SseReplayCli {
    pub file: String,
    pub format: String,
    pub job_id: u64,
}
