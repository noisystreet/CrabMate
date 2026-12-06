//! 测试用 Web 服务器启动器（仅在 `feature = "web"` 时编译）。
//!
//! 集成测试通过 `start_test_serve` 快速启动一个随机端口的 axum 实例，避免重复
//! 构造 `AppState` 的样板代码。支持注入自定义 LLM 后端（e2e 录制/回放）。

#![cfg(feature = "web")]

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use tokio::sync::oneshot;

use crate::chat_job_queue::{ChatJobQueue, WebChatQueueDeps};
use crate::config::SharedAgentConfig;
use crate::http_client::build_shared_api_client;
use crate::llm::ChatCompletionsBackend;
use crate::process_handles::ProcessHandles;
use crate::sse::SseStreamHub;
use crate::web::{self, AppState};

/// 测试用服务器句柄。
pub struct TestServeHandle {
    pub base_url: String,
    /// 与本实例队列同一句柄；crate 内 HTTP 冒烟读取。
    #[allow(dead_code)]
    pub(crate) chat_queue: ChatJobQueue,
    /// 本实例附图目录（进程内 `GET /uploads` / `POST /upload`）。
    pub uploads_dir: std::path::PathBuf,
    /// 持有后端引用以防过早 drop（`&'static` 引用安全，但保留引用可验证所有权的逻辑关联）。
    #[allow(dead_code)]
    pub(crate) llm_backend: Option<&'static (dyn ChatCompletionsBackend + 'static)>,
    /// 本实例的 `AppState`：供 crate 内 HTTP 冒烟直接造前置数据（不必依赖 E2E 夹具开关）。
    #[allow(dead_code)]
    pub(crate) state: Arc<AppState>,
    pub(crate) _shutdown_tx: oneshot::Sender<()>,
    _uploads_keep: tempfile::TempDir,
}

/// 启动测试用 axum Web 服务器（随机端口），返回 [`TestServeHandle`]。
///
/// `llm_backend` 为 e2e 录制/回放注入的后端；`None` 使用默认 HTTP 后端。
///
/// 构建最小化 `AppState` + `build_app`，跳过定时任务与鉴权中间件。
/// 调用方可在测试结束时 drop `handle`（触发 graceful shutdown）。
///
/// 库内轻量 HTTP 样例见 `src/web/workspace/handlers_file_raw_http_tests.rs`
///（环回客户端须 `reqwest` `.no_proxy()`，避免 `HTTP_PROXY` 劫持）。
///
/// # Panics
///
/// 若加载默认配置 / 绑定端口失败则 panic（测试应快速失败）。
pub async fn start_test_serve(
    llm_backend: Option<&'static (dyn ChatCompletionsBackend + 'static)>,
) -> TestServeHandle {
    let cfg = crate::config::load_config(None).expect("默认配置加载失败");
    start_test_serve_with_config(cfg, llm_backend).await
}

/// 同 `start_test_serve`，但由调用方注入已改好的配置（如定向覆盖单个开关的 handler 测试）。
pub async fn start_test_serve_with_config(
    cfg: crate::config::AgentConfig,
    llm_backend: Option<&'static (dyn ChatCompletionsBackend + 'static)>,
) -> TestServeHandle {
    let cfg_holder: SharedAgentConfig = Arc::new(tokio::sync::RwLock::new(cfg));
    let client = build_shared_api_client(&cfg_holder.read().await.llm_http_retry)
        .expect("构建 HTTP 客户端失败");
    let tools = crate::build_tools();
    let api_key = std::env::var("API_KEY").unwrap_or_default();
    let uploads_keep = tempfile::tempdir().expect("test uploads dir");
    let uploads_dir = uploads_keep.path().to_path_buf();
    {
        let mut g = cfg_holder.write().await;
        g.chat_uploads_dir = Some(uploads_dir.clone());
    }

    let (cq_conc, cq_pending) = {
        let g = cfg_holder.read().await;
        (
            g.chat_queues_cache.chat_queue_max_concurrent,
            g.chat_queues_cache.chat_queue_max_pending,
        )
    };
    let chat_queue = ChatJobQueue::new(cq_conc, cq_pending);

    let api_key: Arc<str> = Arc::from(api_key);
    let sse_stream_hub = Arc::new(SseStreamHub::new());
    let tool_job_registry = {
        let g = cfg_holder.read().await;
        crate::jobs::tool_jobs::registry_from_config(&g)
    };
    // 后台任务 TTL 清理定时器（终态过期 → 轮询 410）。
    crate::jobs::tool_jobs::spawn_cleanup_task(
        Arc::clone(&tool_job_registry),
        std::time::Duration::from_secs(60),
    );
    let chat_queue_job_deps = Arc::new(WebChatQueueDeps {
        cfg: Arc::clone(&cfg_holder),
        api_key: api_key.to_string(),
        client: client.clone(),
        tools: tools.clone(),
        chat_queue: chat_queue.clone(),
        long_term_memory: None,
        sse_stream_hub: Arc::clone(&sse_stream_hub),
        llm_backend,
        turn_runner: crate::default_turn_engine(),
    });

    let state = Arc::new(AppState {
        http: web::AppStateHttpCore {
            cfg: Arc::clone(&cfg_holder),
            config_path_for_reload: None,
            api_key,
            client,
            tools,
            workspace_override: Arc::new(tokio::sync::RwLock::new(None)),
            uploads_dir: uploads_dir.clone(),
            workspace_git_cache: Arc::new(web::WorkspaceGitCache::default()),
            run_epoch: std::sync::Arc::new(std::sync::Mutex::new(
                crate::cm_agent::run_epoch::RunEpoch::new(),
            )),
        },
        chat: web::AppStateChatRuntime {
            chat_queue: chat_queue.clone(),
            chat_queue_job_deps,
        },
        conversation: web::AppStateConversationRuntime {
            conversation_backing: Arc::new(tokio::sync::RwLock::new(
                crate::cm_session_store::ConversationBacking::memory_default(),
            )),
            conversation_id_counter: Arc::new(AtomicU64::new(1)),
            cfg: Arc::clone(&cfg_holder),
        },
        aux: web::AppStateWebAux {
            approval_sessions: Arc::new(tokio::sync::RwLock::new(HashMap::new())),
            long_term_memory: None,
            llm_models_health_cache: Arc::new(std::sync::Mutex::new(None)),
            tiktoken_baseline_cache: Arc::new(std::sync::Mutex::new(None)),
            sse_stream_hub,
            chat_rate_limiter: std::sync::Arc::new(
                crate::web::chat_rate_limit::ChatRateLimiter::default(),
            ),
            process_handles: ProcessHandles::default_arc_process_handles(),
            async_chat_jobs: Arc::new(tokio::sync::RwLock::new(HashMap::new())),
            tool_job_registry,
        },
    });

    let app = web::server::build_app(
        Arc::clone(&state),
        false,      /* web_api_bearer_layer_enabled */
        Vec::new(), /* cors_allowed_origins */
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定测试端口失败");
    let addr = listener.local_addr().expect("获取监听地址失败");
    let base_url = format!("http://{}", addr);

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .with_graceful_shutdown(async {
            let _ = shutdown_rx.await;
        })
        .await
        .ok();
    });

    TestServeHandle {
        base_url,
        chat_queue: chat_queue.clone(),
        uploads_dir,
        llm_backend,
        state,
        _shutdown_tx: shutdown_tx,
        _uploads_keep: uploads_keep,
    }
}
