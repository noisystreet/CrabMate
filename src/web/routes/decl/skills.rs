//! `skills` 组声明：`GET /skills`。
//!
//! 文案以 `docs/openapi.json` 快照为准：改描述后需重新 BLESS 快照。

use super::{HttpMethod, Override, RespBody, RespDecl, RouteDecl, SchemaDecl};

static SKILLS_DECLS: &[RouteDecl] = &[RouteDecl {
    path: "/skills",
    method: HttpMethod::Get,
    tag: "skills",
    summary: "列出当前工作区 skills（供 composer `/` 浮层）",
    description: Some(
        "列出当前工作区可用 skills 的 id / name / description / path，供 composer `/` 浮层；`skills_enabled` 为 false 时返回空列表。读取失败不报错，原因放在响应 `error` 字段。",
    ),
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
