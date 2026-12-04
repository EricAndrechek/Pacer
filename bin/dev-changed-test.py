#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///
"""Tests for bin/dev-changed.py (`make test-changed`). Stdlib unittest, offline.

    python3 -I bin/dev-changed-test.py        # or: make test-dev-changed

Each case builds a throwaway git repo shaped like Pacer's, makes a LINKED
WORKTREE of it (where the builders work), changes files there and asks the
script what to run. The question every case answers: does a new or renamed
suite reach the `swift test --filter` pattern, in a worktree, whether its files
are untracked, staged or committed?
"""

import importlib.util
import re
import subprocess
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("dev_changed", HERE / "dev-changed.py")
dc = importlib.util.module_from_spec(spec)
spec.loader.exec_module(dc)

TESTS = "PacerCore/Tests/PacerCoreTests"
SRC = "PacerCore/Sources/PacerCore"


def git(cwd: Path, *args: str) -> None:
    subprocess.run(
        ["git", "-C", str(cwd), "-c", "user.email=t@example.com", "-c", "user.name=t", *args],
        check=True, capture_output=True,
    )


def write(root: Path, rel: str, body: str) -> None:
    f = root / rel
    f.parent.mkdir(parents=True, exist_ok=True)
    f.write_text(body)


class Case(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        base = Path(self._tmp.name).resolve()
        main = base / "main"
        main.mkdir()
        git(main, "init", "-q", "-b", "main")
        write(main, "PacerCore/Package.swift", "// package\n")
        # Enough unrelated suites that one more is not "most of the suite".
        for i in range(10):
            write(main, f"{SRC}/Thing{i}.swift", f"struct Thing{i} {{}}\n")
            write(main, f"{TESTS}/Thing{i}Tests.swift",
                  f"import Testing\n@Suite struct Thing{i}Tests {{ @Test func works() {{ _ = Thing{i}() }} }}\n")
        for n in ("JSONLScannerFixtureTests", "PriceLedgerTests", "EntityNumberingTests", "FeedLocationTests"):
            write(main, f"{TESTS}/{n}.swift", f"import Testing\n@Suite struct {n} {{ @Test func ok() {{}} }}\n")
        git(main, "add", "-A")
        git(main, "commit", "-q", "-m", "base")
        # `origin/main` for the script's merge base.
        git(main, "update-ref", "refs/remotes/origin/main", "HEAD")
        self.wt = base / "wt"
        git(main, "worktree", "add", "-q", "-b", "feature", str(self.wt))
        dc.ROOT = self.wt
        dc.TEST_ROOT = self.wt / "PacerCore" / "Tests"
        dc.SOURCE_ROOT = self.wt / "PacerCore" / "Sources"

    def decide(self) -> str:
        files, _ = dc.changed_files(["tests"])
        self.assertIsNotNone(files)
        return dc.tests(files)

    def assertSelects(self, pattern: str, *names: str) -> None:
        self.assertNotIn(pattern, ("ALL", "NONE"))
        for n in names:
            self.assertTrue(re.search(pattern, f"PacerCoreTests.{n}/aTest()"), f"{n} not in {pattern}")


class NewSuites(Case):
    LOCALE_SRC = "enum LocaleFields { static func language(_ s: String?) -> String { s ?? \"other\" } }\n"
    LOCALE_TEST = ("import Testing\n@testable import PacerCore\n"
                   "@Suite struct LocaleFieldsTests {\n    @Test func a() { _ = LocaleFields.language(nil) }\n}\n")

    def test_untracked_new_test_and_source(self) -> None:
        write(self.wt, f"{SRC}/Telemetry/LocaleFields.swift", self.LOCALE_SRC)
        write(self.wt, f"{TESTS}/LocaleFieldsTests.swift", self.LOCALE_TEST)
        self.assertSelects(self.decide(), "LocaleFieldsTests", "PriceLedgerTests")

    def test_committed_new_test_and_source(self) -> None:
        write(self.wt, f"{SRC}/Telemetry/LocaleFields.swift", self.LOCALE_SRC)
        write(self.wt, f"{TESTS}/LocaleFieldsTests.swift", self.LOCALE_TEST)
        git(self.wt, "add", "-A")
        git(self.wt, "commit", "-q", "-m", "locale")
        self.assertSelects(self.decide(), "LocaleFieldsTests")

    def test_new_test_file_alone(self) -> None:
        write(self.wt, f"{TESTS}/OnlyTests.swift",
              "import Testing\n@Suite(\"Display name\", .serialized)\nstruct OnlyTests { @Test func a() {} }\n")
        self.assertSelects(self.decide(), "OnlyTests")

    def test_new_source_named_only_by_a_new_test(self) -> None:
        # The source is untracked too and nothing else mentions it.
        write(self.wt, f"{SRC}/Brand.swift", "struct BrandNew {}\n")
        write(self.wt, f"{TESTS}/BrandNewChecks.swift",
              "import Testing\n@testable import PacerCore\n@Suite struct BrandNewChecks { @Test func a() { _ = BrandNew() } }\n")
        self.assertSelects(self.decide(), "BrandNewChecks")

    def test_new_file_of_free_tests_with_stacked_attributes(self) -> None:
        # Attribute over several lines, then another attribute, then the func:
        # this shape used to name nothing, so only the smoke set ran.
        write(self.wt, f"{TESTS}/FreeTests.swift",
              "import Testing\n@Test(\n    \"multi\",\n    arguments: [1,\n      2]\n)\n@MainActor\n"
              "func freeStacked(x: Int) {}\n")
        self.assertSelects(self.decide().replace("(/|\\()", "(/|\\()"), "freeStacked")

    def test_selected_test_file_naming_nothing_runs_everything(self) -> None:
        write(self.wt, f"{TESTS}/Opaque.swift", "import Testing\n// helpers only\n")
        self.assertEqual(self.decide(), "ALL")


class Renames(Case):
    def test_renamed_test_selects_the_new_suite_name(self) -> None:
        git(self.wt, "mv", f"{TESTS}/Thing3Tests.swift", f"{TESTS}/Thing3RenamedTests.swift")
        f = self.wt / TESTS / "Thing3RenamedTests.swift"
        f.write_text(f.read_text().replace("Thing3Tests", "Thing3RenamedTests"))
        self.assertSelects(self.decide(), "Thing3RenamedTests")

    def test_renamed_test_not_yet_staged(self) -> None:
        (self.wt / TESTS / "Thing4Tests.swift").rename(self.wt / TESTS / "Thing4MovedTests.swift")
        f = self.wt / TESTS / "Thing4MovedTests.swift"
        f.write_text(f.read_text().replace("Thing4Tests", "Thing4MovedTests"))
        self.assertSelects(self.decide(), "Thing4MovedTests")


class OtherCheckoutsScript(Case):
    def test_main_checkouts_script_run_from_a_worktree(self) -> None:
        # The script lives in the main checkout; the change is in the worktree.
        main = self.wt.parent / "main"
        script = main / "bin" / "dev-changed.py"
        script.parent.mkdir()
        script.write_text((HERE / "dev-changed.py").read_text())
        write(self.wt, f"{TESTS}/FreshTests.swift",
              "import Testing\n@Suite struct FreshTests { @Test func a() {} }\n")
        r = subprocess.run(["python3", "-I", str(script), "tests"], cwd=self.wt,
                           capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("using", r.stderr)
        self.assertIn(str(main), r.stderr)
        self.assertNotIn(r.stdout.strip(), ("NONE", "ALL", ""))
        self.assertIn("FreshTests", r.stdout)


class Quiet(Case):
    def test_nothing_changed(self) -> None:
        files, _ = dc.changed_files(["tests"])
        self.assertEqual(files, [])


if __name__ == "__main__":
    unittest.main()
