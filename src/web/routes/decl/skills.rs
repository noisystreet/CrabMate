//! `skills` 组声明：`GET /skills`。
//!
//! 文案与原 `openapi_paths_skills.rs` 手写片段逐字一致 —— `docs/openapi.json` 快照是判据。

use super::{HttpMethod, Override, RespBody, RespDecl, RouteDecl, SchemaDecl};

static SKILLS_DECLS: &[RouteDecl] = &[RouteDecl {
    path: "/skills",
    method: HttpMethod::Get,
    tag: "skills",
    summary: "列出当前工作区 skills（供 composer `/` 浮层）",
    description: None,
    protected: true,
    params: &[],
    request: None,
    responses: &[RespDecl {
        status: "200",
        description: "skills 目录 JSON",
        body: RespBody::Json(SchemaDecl::Ref("SkillsListResponse")),
    }],
    override_kind: Override::None,
}];

pub(crate) fn decls() -> &'static [RouteDecl] {
    SKILLS_DECLS
}
