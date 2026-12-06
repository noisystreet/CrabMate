#!/usr/bin/env bash
# OpenAPI 规范级校验：把 `docs/openapi.json` 交给 openapi-spec-validator 做 OAS 3.0 结构校验。
#
# 为什么单独一道门禁：`cargo test --lib openapi` 里的自写断言只覆盖**我们想到的**不变量
# （受保护端点有 401、每个响应有 x-request-id、`$ref` 不带兄弟键……），而「这份文档作为
# 一份 OpenAPI 3.0 是否**合法**」需要外部校验器——例如 `{"type":"object","default":null}`
# 这种「default 不符合同级 type」的组合，自写断言不会穷举。本门禁首次接入当天就抓到一处
# 真实 INVALID（`ClarifyQuestionnaireAnswersBody.answers`），见 CHANGELOG。
#
# 校验对象是**提交进库的快照**：它已被 `web::openapi::tests::openapi_docs_snapshot_matches_spec`
# 钉死等于 `build_openapi_spec()` 的输出，因此校验该文件等价于校验运行期产物，
# 而且不必为了跑这道门禁先编译整个 crate。
#
# 依赖：python3 + 能安装 `openapi-spec-validator`。版本固定，避免上游新增规则静默改变门禁
# 语义（需要试新版本时用 `OPENAPI_SPEC_VALIDATOR_VERSION=…` 临时覆盖）。
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

SPEC="docs/openapi.json"
PINNED_VERSION="${OPENAPI_SPEC_VALIDATOR_VERSION:-0.9.0}"

if [ ! -f "$SPEC" ]; then
  echo "错误：找不到 $SPEC" >&2
  exit 1
fi

PYTHON="${PYTHON:-python3}"
if ! command -v "$PYTHON" >/dev/null 2>&1; then
  echo "错误：需要 python3 才能跑 OpenAPI 规范校验" >&2
  exit 1
fi

VENV="$(mktemp -d)"
cleanup() { rm -rf "$VENV"; }
trap cleanup EXIT

echo "[openapi-spec] 安装 openapi-spec-validator==$PINNED_VERSION（临时 venv）"
if ! "$PYTHON" -m venv "$VENV/venv"; then
  echo "错误：无法创建临时 venv。Ubuntu 上需先 apt install python3-venv。" >&2
  exit 1
fi
if ! "$VENV/venv/bin/pip" install --quiet --disable-pip-version-check --no-cache-dir \
  "openapi-spec-validator==$PINNED_VERSION"; then
  echo "错误：安装 openapi-spec-validator==$PINNED_VERSION 失败（需要能访问 PyPI）。" >&2
  echo "      离线环境请跳过本门禁；它只校验 docs/openapi.json 的规范合法性。" >&2
  exit 1
fi

echo "[openapi-spec] 校验 $SPEC"
"$VENV/venv/bin/python" - "$SPEC" <<'PY'
import json
import sys

from openapi_spec_validator import validate
from openapi_spec_validator.validation.exceptions import (
    OpenAPISpecValidatorError,
    OpenAPIValidationError,
)

path = sys.argv[1]
with open(path, encoding="utf-8") as fh:
    spec = json.load(fh)

# 两类异常都要接：结构非法抛 OpenAPIValidationError（jsonschema 系），
# 而「认不出 openapi/swagger 版本」等抛 OpenAPISpecValidatorError（另一条继承链），
# 只 catch 前者会让后者带着 traceback 冒出来，读起来像是脚本崩了而不是契约坏了。
try:
    validate(spec)
except (OpenAPIValidationError, OpenAPISpecValidatorError) as exc:
    print(
        f"[openapi-spec] INVALID: {path} 不是合法的 OpenAPI 3.0 文档",
        file=sys.stderr,
    )
    print(exc, file=sys.stderr)
    sys.exit(1)

print("[openapi-spec] ok：OAS 3.0 结构校验通过")
PY
