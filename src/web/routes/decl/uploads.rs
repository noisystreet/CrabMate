//! `uploads` 组声明：`POST /upload`、`POST /uploads/delete`、`GET /uploads/{filename}`。
//!
//! 文案与原 `openapi_paths.rs` 的 `openapi_paths_fragment_chat_uploads` 手写片段逐字一致
//! —— `docs/openapi.json` 快照是判据。

use serde_json::{Value, json};

use super::{
    HttpMethod, MediaDecl, MediaTypeDecl, Override, ParamDecl, ParamLocation, RequestBody,
    RespBody, RespDecl, RouteDecl, SchemaDecl,
};

fn upload_request_content() -> Value {
    json!({
        "multipart/form-data": {
            "schema": {
                "type": "object",
                "properties": {
                    "file": { "type": "string", "format": "binary" }
                }
            }
        }
    })
}

/// `GET /uploads/{filename}`：按内容嗅探与扩展名给出的全部 media type。
static UPLOAD_BINARY_MEDIA: &[MediaTypeDecl] = &[
    MediaTypeDecl {
        media: "image/jpeg",
        schema: SchemaDecl::Binary,
    },
    MediaTypeDecl {
        media: "image/png",
        schema: SchemaDecl::Binary,
    },
    MediaTypeDecl {
        media: "image/gif",
        schema: SchemaDecl::Binary,
    },
    MediaTypeDecl {
        media: "image/webp",
        schema: SchemaDecl::Binary,
    },
    MediaTypeDecl {
        media: "audio/mpeg",
        schema: SchemaDecl::Binary,
    },
    MediaTypeDecl {
        media: "audio/wav",
        schema: SchemaDecl::Binary,
    },
    MediaTypeDecl {
        media: "audio/mp4",
        schema: SchemaDecl::Binary,
    },
    MediaTypeDecl {
        media: "audio/ogg",
        schema: SchemaDecl::Binary,
    },
    MediaTypeDecl {
        media: "video/mp4",
        schema: SchemaDecl::Binary,
    },
    MediaTypeDecl {
        media: "video/webm",
        schema: SchemaDecl::Binary,
    },
    MediaTypeDecl {
        media: "video/quicktime",
        schema: SchemaDecl::Binary,
    },
    MediaTypeDecl {
        media: "video/x-matroska",
        schema: SchemaDecl::Binary,
    },
    MediaTypeDecl {
        media: "application/octet-stream",
        schema: SchemaDecl::Binary,
    },
];

static UPLOAD_DECLS: &[RouteDecl] = &[
    RouteDecl {
        path: "/upload",
        method: HttpMethod::Post,
        tag: "uploads",
        summary: "multipart 文件上传",
        description: None,
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::ContentInline(upload_request_content),
        }),
        responses: &[
            RespDecl {
                status: "200",
                description: "上传结果",
                body: RespBody::Json(SchemaDecl::Ref("UploadResponseBody")),
            },
            RespDecl {
                status: "4XX",
                description: "multipart 解析失败、文件类型不支持或体积超限（JSON ApiError）",
                body: RespBody::Json(SchemaDecl::Ref("ApiError")),
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/uploads/{filename}",
        method: HttpMethod::Get,
        tag: "uploads",
        summary: "读取聊天附图字节（与其它受保护 API 同鉴权）",
        description: None,
        protected: true,
        params: &[ParamDecl {
            name: "filename",
            location: ParamLocation::Path,
            required: true,
            description: Some("单段文件名（与 POST /upload 返回的 /uploads/<filename> 一致）"),
            schema: SchemaDecl::Str,
        }],
        request: None,
        responses: &[
            RespDecl {
                status: "200",
                description: "文件字节；Content-Type 按内容嗅探与扩展名决定",
                body: RespBody::Media(UPLOAD_BINARY_MEDIA),
            },
            RespDecl {
                status: "400",
                description: "非法文件名",
                body: RespBody::None,
            },
            RespDecl {
                status: "404",
                description: "不存在或已过期",
                body: RespBody::None,
            },
        ],
        override_kind: Override::None,
    },
    RouteDecl {
        path: "/uploads/delete",
        method: HttpMethod::Post,
        tag: "uploads",
        summary: "按 URL 删除已上传文件",
        description: None,
        protected: true,
        params: &[],
        request: Some(RequestBody {
            required: true,
            media: MediaDecl::JsonRef("DeleteUploadsBody"),
        }),
        responses: &[RespDecl {
            status: "200",
            description: "删除结果",
            body: RespBody::Json(SchemaDecl::Ref("DeleteUploadsResponseBody")),
        }],
        override_kind: Override::None,
    },
];

pub(crate) fn decls() -> &'static [RouteDecl] {
    UPLOAD_DECLS
}
