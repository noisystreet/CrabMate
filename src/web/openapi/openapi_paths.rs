//! OpenAPI `paths` 对象（由 `openapi::build_openapi_spec` 组装）；声明表渲染 + 剩余手写片段合并。

use serde_json::Value;

use super::fragment_merge::merge_object_fragments;
use super::{openapi_paths_user_data, openapi_paths_user_data_mcp};

pub(super) fn openapi_paths_value() -> Value {
    // 大部分分组已迁入声明表（`web/routes/decl`），由渲染器生成；
    // 剩余 user_data 分组仍是手写片段，按 `routes/` 逐批迁移（issue #1382）。
    merge_object_fragments(
        "openapi path",
        "OpenAPI path",
        &[
            super::route_render::render_route_decls(crate::web::routes::decl::system_decls()),
            super::route_render::render_route_decls(crate::web::routes::decl::chat_decls()),
            super::route_render::render_route_decls(crate::web::routes::decl::uploads_decls()),
            super::route_render::render_route_decls(crate::web::routes::decl::workspace_decls()),
            super::route_render::render_route_decls(crate::web::routes::decl::skills_decls()),
            super::route_render::render_route_decls(crate::web::routes::decl::github_decls()),
            super::route_render::render_route_decls(crate::web::routes::decl::tasks_decls()),
            super::route_render::render_route_decls(crate::web::routes::decl::config_decls()),
            super::route_render::render_route_decls(crate::web::routes::decl::memory_decls()),
            super::route_render::render_route_decls(crate::web::routes::decl::tool_job_decls()),
            super::route_render::render_route_decls(crate::web::routes::decl::tools_decls()),
            openapi_paths_user_data::openapi_paths_fragment_user_data(),
            openapi_paths_user_data_mcp::openapi_paths_fragment_user_data_mcp(),
        ],
    )
}
