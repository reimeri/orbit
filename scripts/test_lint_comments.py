from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from lint_comments import scan, violations


class CommentPolicy(unittest.TestCase):
    def test_baseline_cannot_be_reused_or_left_behind(self):
        with TemporaryDirectory() as root:
            path = Path(root) / "example.rs"
            allowed = [f"{path}: /// legacy"]
            code = 'const URL: &str = r#"https://example.org/*"#;\n'
            path.write_text(code + "/// legacy\nfn f() {}")
            self.assertTrue(list(violations([path], allowed, [])))
            for source, expected in [
                (code + "/// legacy\nfn f() {}", 0),
                (code + "/// legacy\n/// legacy\nfn f() {}", 1),
                (code, 1),
                (code + "/// replacement\nfn f() {}", 2),
                (code + "/// legacy\nfn f() { /* nested /* inner */ */ } // new", 2),
            ]:
                with self.subTest(source=source):
                    path.write_text(source)
                    self.assertEqual(len(list(violations([path], allowed, allowed))), expected)

    def test_source_context_distinguishes_comments_from_data(self):
        cases = [
            ("run.sh", '#!/bin/bash\necho "${value#v}" "# data" # new\n', [2]),
            ("justfile", "# Check the build\ncheck:\n    cargo check # fast\n", []),
            ("ci.yml", "run: |\n  echo ok # note\n", []),
            ("build.nix", "{ buildPhase = ''echo ok # note''; }", []),
            (
                "example.patch",
                "--- a/lib.rs\n+++ b/lib.rs\n@@ -1,2 +1,3 @@\n"
                " // upstream\n-// deleted\n"
                '+let x = "// literal";\n+run(); // new\n',
                [7],
            ),
            (
                "multiline.patch",
                "--- a/lib.rs\n+++ b/lib.rs\n@@ -1,4 +1,6 @@\n"
                ' let a = r#"\n+// literal\n "#;\n /*\n+new\n */\n',
                [8],
            ),
        ]
        with TemporaryDirectory() as root:
            for name, source, lines in cases:
                with self.subTest(name=name, source=source):
                    path = Path(root) / name
                    path.write_text(source)
                    self.assertEqual([row + 1 for row, _ in scan(path)], lines)


if __name__ == "__main__":
    unittest.main()
