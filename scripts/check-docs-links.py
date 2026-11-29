#!/usr/bin/env python3
"""校验 docs/ 与根 README 中的相对 Markdown / 目录链接是否存在。

仅检查相对链接；以下情形跳过：http(s) / mailto / 锚点 / 以 `/` 开头的站点根路径。
判定规则：
- 以 `.md` 结尾：校验文件存在；
- 以 `/` 结尾：校验目录存在；
- 其余（图片等资源、无扩展名的占位示例）不检查。
代码围栏（``` / ~~~）内的内容不参与解析。
"""
import os
import re
import sys

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SCAN_DIRS = ["docs"]
# 根文档一并扫描：`AGENTS.md` 是 agent 契约，`README*` / `CHANGELOG` 是发布面，都会腐。
SCAN_ROOT_FILES = ["README.md", "README.zh.md", "CHANGELOG.md", "AGENTS.md"]
INLINE_LINK = re.compile(r"\[[^\]]*\]\(([^)]+)\)")
# 会被 docs 直接引用的源码/配置扩展名（`.rs` 是主要目标，其余顺带覆盖）。
SOURCE_SUFFIXES = (".rs", ".toml", ".json", ".yaml", ".yml", ".sh", ".py")
# 根文档（尤其 `AGENTS.md`）大量用行内 code span 写路径、而非 markdown 链接，
# 上面那趟 `INLINE_LINK` 完全覆盖不到——§4.6 的三个安全面入口因此长期指向已删除的
# `src/tools/*.rs`。所以对 code span 再跑一趟：只认「像仓库相对文件路径」的 token。
CODE_SPAN = re.compile(r"`([^`\n]+)`")
# 只对 AGENTS.md 生效：CHANGELOG 是历史记录，会故意提到已删除的文件。
CODE_SPAN_DOCS = ("AGENTS.md",)
CODE_SPAN_SUFFIXES = SOURCE_SUFFIXES + (".md", ".jsonl", ".txt", ".1")
# 明确不属于本仓的路径前缀（`frontend/` 在 Client 仓，见 AGENTS.md §4.8）。
CODE_SPAN_FOREIGN_PREFIXES = ("frontend/",)
# 含这些字符的是 glob / 命令行 / 占位符，不是可判定的路径。
CODE_SPAN_REJECT_CHARS = set("*?[]<>=(),;'\"|&$ ")


def iter_markdown_files():
    for d in SCAN_DIRS:
        for dp, _dn, fn in os.walk(os.path.join(REPO_ROOT, d)):
            for f in fn:
                if f.endswith(".md"):
                    yield os.path.join(dp, f)
    for f in SCAN_ROOT_FILES:
        p = os.path.join(REPO_ROOT, f)
        if os.path.exists(p):
            yield p


def visible_lines(text):
    """去掉代码围栏内容，保留行号对齐。"""
    out = []
    in_fence = False
    for line in text.splitlines():
        s = line.lstrip()
        if s.startswith("```") or s.startswith("~~~"):
            in_fence = not in_fence
            out.append("")
            continue
        out.append("" if in_fence else line)
    return out


def check_target(path, raw):
    """返回被引用的相对目标（若不存在），否则返回 None。"""
    t = raw.strip().strip("<>").strip()
    parts = t.split()
    if parts:
        t = parts[0]  # 去掉可选的 "title"
    if not t or t.startswith(("http://", "https://", "mailto:", "#", "/")):
        return None
    t = t.split("#", 1)[0]
    if not t:
        return None
    base = os.path.dirname(path)
    if t.endswith(".md"):
        if not os.path.isfile(os.path.normpath(os.path.join(base, t))):
            return t
    elif t.endswith("/"):
        if not os.path.isdir(os.path.normpath(os.path.join(base, t))):
            return t
    elif t.endswith(SOURCE_SUFFIXES):
        # 源码链接也要校验：文件改名/删除后，docs 里指向它的链接同样会变成死链。
        # 此前只校验 `.md` 与目录，源码链接从不检查（#1510 复盘发现的缺口）。
        if not os.path.isfile(os.path.normpath(os.path.join(base, t))):
            return t
    return None


def check_code_spans(path, lines):
    """校验行内 code span 中「像仓库相对文件路径」的 token 是否存在。"""
    broken = []
    for i, line in enumerate(lines, 1):
        for m in CODE_SPAN.finditer(line):
            t = m.group(1).strip()
            if "/" not in t or not t.endswith(CODE_SPAN_SUFFIXES):
                continue
            if t.startswith(("/", "~", ".")) or t.startswith(CODE_SPAN_FOREIGN_PREFIXES):
                continue
            if "::" in t or CODE_SPAN_REJECT_CHARS & set(t):
                continue
            if not os.path.isfile(os.path.normpath(os.path.join(REPO_ROOT, t))):
                broken.append(f"{os.path.relpath(path, REPO_ROOT)}:{i} -> {t} (code span)")
    return broken


def main():
    broken = []
    for path in iter_markdown_files():
        with open(path, encoding="utf-8") as fh:
            lines = visible_lines(fh.read())
        for i, line in enumerate(lines, 1):
            for m in INLINE_LINK.finditer(line):
                bad = check_target(path, m.group(1))
                if bad:
                    broken.append(f"{os.path.relpath(path, REPO_ROOT)}:{i} -> {bad}")
        if os.path.basename(path) in CODE_SPAN_DOCS:
            broken.extend(check_code_spans(path, lines))
    if broken:
        print("docs relative links broken:")
        for b in broken:
            print("  " + b)
        return 1
    print("docs relative links: OK")
    return 0


if __name__ == "__main__":
    sys.exit(main())
