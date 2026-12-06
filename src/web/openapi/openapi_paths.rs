//! OpenAPI `paths` 对象（由 `openapi::build_openapi_spec` 组装）；全部由 `routes/decl` 声明表渲染。

use serde_json::Value;

use super::fragment_merge::merge_object_fragments;

pub(super) fn openapi_paths_value() -> Value {
    // 全部已挂载 operation 均由声明表（`web/routes/decl`）生成（issue #1382 / #1562）。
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
            super::route_render::render_route_decls(crate::web::routes::decl::user_data_decls()),
        ],
    )
}
