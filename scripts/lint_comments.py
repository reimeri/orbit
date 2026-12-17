from collections import Counter
from functools import cache
from importlib import import_module
from pathlib import Path
import re
import subprocess
import sys

from tree_sitter import Language, Parser, Query, QueryCursor


LANGUAGES = {
    ".rs": "rust", ".wgsl": "rust",
    ".c": "c", ".h": "cpp", ".cc": "cpp", ".cpp": "cpp", ".hpp": "cpp",
    ".js": "javascript", ".mjs": "javascript", ".py": "python",
    ".sh": "bash", ".bash": "bash", "AppRun": "bash",
}
BASELINE = Path("scripts/comment-baseline.txt")


@cache
def grammar(name):
    language = Language(import_module(f"tree_sitter_{name}").language())
    query = {
        "rust": "[(line_comment) (block_comment)] @comment",
        "javascript": "[(comment) (html_comment)] @comment",
    }.get(name, "(comment) @comment")
    return Parser(language), Query(language, query)


def comments(language, source):
    parser, query = grammar(language)
    nodes = QueryCursor(query).captures(parser.parse(source).root_node)
    for node in nodes.get("comment", []):
        if language in ("bash", "python") and node.start_byte == 0 and node.text.startswith(b"#!"):
            continue
        yield node.start_point.row, node.text.rstrip(b"\r\n")


def patch_comments(source):
    lines = iter(enumerate(source.splitlines(keepends=True)))
    language = None
    for _, line in lines:
        if line.startswith(b"+++ "):
            path = Path(line.split()[1].decode())
            language = LANGUAGES.get(path.suffix)
            continue
        header = re.match(rb"@@ -[0-9,]+ [+][0-9]+(?:,([0-9]+))? @@", line)
        if not header:
            continue
        body = []
        additions = {}
        count = int(header[1] or 1)
        while len(body) < count:
            number, content = next(lines)
            if content.startswith(b"+"):
                additions[len(body)] = number
            elif not content.startswith(b" "):
                continue
            body.append(content[1:])
        if language:
            for row, text in comments(language, b"".join(body)):
                for offset, part in enumerate(text.splitlines(), row):
                    if offset in additions:
                        yield additions[offset], part


def scan(path):
    if path.suffix == ".patch":
        yield from patch_comments(path.read_bytes())
    elif language := LANGUAGES.get(path.name) or LANGUAGES.get(path.suffix):
        yield from comments(language, path.read_bytes())


def violations(paths, baseline, previous):
    allowed = Counter(baseline)
    for key in (allowed - Counter(previous)).elements():
        yield f"{BASELINE}: new exception: {key}"
    for path in paths:
        if not path.is_file():
            continue
        for row, text in sorted(scan(path)):
            key = f"{path}: {text.decode()}"
            if allowed[key]:
                allowed[key] -= 1
            else:
                yield f"{path}:{row + 1}: comments are banned; record decisions in docs/adr/"
    for key in allowed.elements():
        yield f"{BASELINE}: remove obsolete exception: {key}"


if __name__ == "__main__":
    base = sys.argv[1] if len(sys.argv) > 1 else "HEAD"
    baseline = BASELINE.read_text().splitlines()
    if subprocess.check_output(["git", "ls-tree", base, "--", BASELINE]):
        previous = subprocess.check_output(["git", "show", f"{base}:{BASELINE}"]).decode().splitlines()
    else:
        previous = baseline
    files = subprocess.check_output(["git", "ls-files", "-coz", "--exclude-standard"])
    paths = map(Path, files.decode().split("\0"))
    errors = list(violations(paths, baseline, previous))
    for error in errors:
        print(error, file=sys.stderr)
    sys.exit(bool(errors))
