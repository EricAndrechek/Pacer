#!/usr/bin/env python3
"""What a change needs built and tested (`make verify-changed`, `make test-changed`).

    bin/dev-changed.py tests     the PacerCore test suites the change reaches
    bin/dev-changed.py build     whether the app build reads anything that changed

"The change" is every file that differs from the merge base with BASE (default
origin/main): commits, staged and unstaged edits, and untracked files.
`--files a b …` judges an explicit list instead (to check the rules against
past commits). Reasons go to stderr; the answer is one line on stdout.

`tests` prints ALL (run everything: the answer whenever it is unsure), NONE
(nothing a PacerCore test can see changed), or a `swift test --filter` pattern:

1. A changed test file selects the suites and free @Test functions it declares.
2. A changed Swift file under PacerCore (source or test helper) contributes the
   names it declares at the top level: types, extensions, functions, globals.
   Every file that mentions one of them is affected, and, one level further,
   every test file that mentions a name an affected *source* file declares.
   Those test files are selected.
3. Any other changed file (a fixture, a `bin/` script, the `site/public` feeds,
   `project.yml`, `App/Info.plist`, the skill's text) selects the test files
   that name its path, its file name or its folder: tests that read repo files.
4. Whenever anything is selected, a smoke set comes too (SMOKE).

It answers ALL when `Package.swift` or a bundled resource changed, when a
changed Swift file declares nothing it can follow, when more than MAX_CHANGED
Swift files changed, or when the selection is most of the suite anyway. It is a
heuristic for the inner loop: the full `make test` (the batch assembler, and CI
on both runners) stays the gate.

`build` prints YES or NO. NO only when every changed file is one the app build
provably never reads (docs, tests, research, the site, CI config, scripts the
build does not run); anything else, or anything unknown, is YES.
"""

from __future__ import annotations

import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TEST_ROOT = ROOT / "PacerCore" / "Tests"
SOURCE_ROOT = ROOT / "PacerCore" / "Sources"

# Fast, broad suites that come with every selection: what the app understands of the daemon's
# answers, how a view asks, what may be sent, and where updates come from.
SMOKE = {
    "PacerClientTests": ["RecordedAnswerTests"],
    "PacerFeedTests": ["ReadsTests", "MenuBarLineTests"],
    "PacerCoreTests": ["TelemetryConsentTests", "FeedLocationTests"],
}

MAX_CHANGED = 40          # more changed Swift files than this: run everything
MAX_FRACTION = 0.6        # a selection above this share of the suites: run everything

# Files the app build (`make verify`) never reads. Everything else counts as a
# build input, including anything not listed: unknown means build.
NOT_BUILD_PREFIXES = (
    "docs/", "research/", "site/", ".github/", ".claude/", ".config/", ".sourcekit-lsp/",
    "PacerCore/Tests/", "UpdateE2E/", "screenshots/", "core/",
)
NOT_BUILD_FILES = {".gitignore", ".worktreeinclude", "LICENSE", "README.md", "AGENTS.md", "CLAUDE.md"}
# Scripts under bin/ that a build does run (the rest are tools around it).
BUILD_SCRIPTS = {
    "bin/build-env.sh", "bin/build-git-info.sh", "bin/dev-seed-packages.sh", "bin/dev-generate.sh", "Package.resolved",
    "bin/build-pacerd.sh",
}

# Declarations at the top level only: a nested type is reached through its
# outer type's name, and following bare nested names (`Key`, `Model`, `State`)
# would select nearly everything.
MODS = r"(?:(?:public|internal|private|fileprivate|package|open|final|nonisolated|indirect)[ \t]+)*"
ATTRS = r"(?:@\w+(?:\([^\n]*\))?[ \t]*\n?)*"
DECL = re.compile(
    r"^" + ATTRS + MODS
    + r"(?:class|struct|enum|actor|protocol|extension|typealias|func|let|var)[ \t]+([A-Za-z_]\w*)",
    re.M,
)
# What a test file declares at the top level: suites (types, and extensions of
# suites declared elsewhere) and free @Test functions (id `<Target>.<name>()`).
SUITE = re.compile(r"^" + ATTRS + MODS + r"(?:struct|class|enum|actor)[ \t]+([A-Za-z_]\w*)", re.M)
EXTENSION = re.compile(r"^" + MODS + r"extension[ \t]+([A-Za-z_]\w*)", re.M)
TEST_START = re.compile(r"^@Test\b", re.M)
FUNC_NAME = re.compile(r"\bfunc[ \t]+([A-Za-z_]\w*)")
WORD = re.compile(r"[A-Za-z_]\w*")
# A comment line, or a trailing comment after code ("https://" in a string has
# no space before its slashes, so it stays).
COMMENT = re.compile(r"^[ \t]*//.*$|[ \t]+//.*$", re.M)
# Too common to follow: an extension of one of these reaches everything, so a
# file that declares only such names falls back to ALL.
GENERIC = {
    "Date", "String", "Int", "Double", "Array", "Dictionary", "Set", "URL", "Data",
    "Optional", "Collection", "Sequence", "View", "Error", "Bool", "Notification",
    "UserDefaults", "FileManager", "Task", "Result", "Decimal", "TimeInterval",
    "Calendar", "JSONDecoder", "JSONEncoder", "Character", "Substring", "Float",
}


def free_tests(src: str) -> set[str]:
    """Free `@Test` functions at the top level. The attribute may span several
    lines and be followed by others (`@MainActor`), so read on from each `@Test`
    line to the first `func`. A fixed look-ahead of one line missed those, and a
    new file holding only such tests selected nothing but the smoke set."""
    lines = src.split("\n")
    found: set[str] = set()
    for m in TEST_START.finditer(src):
        i = src.count("\n", 0, m.start())
        for line in lines[i:i + 40]:
            f = FUNC_NAME.search(line)
            if f:
                found.add(f.group(1))
                break
    return found


def say(msg: str) -> None:
    print(msg, file=sys.stderr)


def git(*args: str) -> list[str] | None:
    out = subprocess.run(["git", "-C", str(ROOT), *args], capture_output=True, text=True)
    if out.returncode != 0:
        return None
    return [l for l in out.stdout.splitlines() if l.strip()]


def changed_files(argv: list[str]) -> tuple[list[str] | None, str]:
    if "--files" in argv:
        return argv[argv.index("--files") + 1:], "the given files"
    base = os.environ.get("BASE") or "origin/main"
    mb = git("merge-base", base, "HEAD")
    if not mb:
        return None, base
    # Commits and working tree against the merge base; a rename as both of its
    # paths. If git cannot answer, the answer is "everything", never "nothing".
    diff = git("diff", "--name-only", "--no-renames", mb[0])
    untracked = git("ls-files", "--others", "--exclude-standard")
    if diff is None or untracked is None:
        return None, base
    return sorted(set(diff) | set(untracked)), base


def build(files: list[str]) -> str:
    inputs = [
        f for f in files
        if not (f.startswith(NOT_BUILD_PREFIXES) or f in NOT_BUILD_FILES
                or (f.startswith("bin/") and f not in BUILD_SCRIPTS))
    ]
    if not inputs:
        say("verify-changed: nothing the app build reads changed")
        return "NO"
    shown = ", ".join(inputs[:5]) + (f" and {len(inputs) - 5} more" if len(inputs) > 5 else "")
    say(f"verify-changed: build inputs changed: {shown}")
    return "YES"


def tests(files: list[str]) -> str:
    for f in files:
        if f == "PacerCore/Package.swift" or re.match(r"PacerCore/Sources/[^/]+/Resources/", f):
            say(f"test-changed: {f} changed; running everything")
            return "ALL"
    swift = [f for f in files if f.endswith(".swift") and f.startswith("PacerCore/")]
    other = [f for f in files if f not in swift]
    if len(swift) > MAX_CHANGED:
        say(f"test-changed: {len(swift)} Swift files changed (> {MAX_CHANGED}); running everything")
        return "ALL"

    test_files = sorted(TEST_ROOT.rglob("*.swift"))
    text: dict[Path, str] = {}
    words: dict[Path, set[str]] = {}
    for p in test_files + sorted(SOURCE_ROOT.rglob("*.swift")):
        t = p.read_text(encoding="utf-8", errors="replace")
        text[p], words[p] = t, set(WORD.findall(t))

    def declared(p: Path) -> set[str]:
        return {n for n in DECL.findall(text.get(p, "")) if n not in GENERIC and len(n) > 2}

    selected: set[Path] = set()
    reasons: list[str] = []
    for f in swift:                                                     # rules 1 and 2
        p = ROOT / f
        if not p.exists():
            # Deleted: whatever still used its names no longer compiles, and
            # the build says so. Nothing to follow.
            reasons.append(f"{f}: deleted")
            continue
        if p.is_relative_to(TEST_ROOT):
            selected.add(p)
        names = declared(p)
        if not names:
            say(f"test-changed: {f} declares nothing to follow; running everything")
            return "ALL"
        hits = {q for q, w in words.items() if q != p and w & names}
        second: set[str] = set()
        for q in hits:
            if q.is_relative_to(SOURCE_ROOT):
                second |= declared(q)
        second -= names
        if second:
            hits |= {q for q in test_files if words[q] & second}
        reached = {q for q in hits if q.is_relative_to(TEST_ROOT)}
        selected |= reached
        reasons.append(f"{f}: {len(reached)} test files reach it")

    # Rule 3 reads code only: a test that merely cites AGENTS.md in a comment
    # does not read it.
    code = {q: COMMENT.sub("", text[q]) for q in test_files}
    for f in other:                                                     # rule 3
        rel = Path(f)
        needles = {f}
        if len(rel.parts) > 2:
            needles.add(str(rel.parent))
        if rel.is_relative_to("PacerCore/Tests"):
            # A fixture is named by its file name, often without the
            # extension, or reached through its folder.
            needles |= {rel.name, rel.stem, rel.parent.name}
        needles = {n for n in needles if len(n) >= 6}
        named = {q for q in test_files if any(n in code[q] for n in needles)}
        selected |= named
        if named:
            reasons.append(f"{f}: {len(named)} test files name it")

    for r in reasons:
        say(f"  {r}")
    if not selected:
        say("test-changed: nothing a PacerCore test can see changed")
        return "NONE"

    by_target: dict[str, set[str]] = {}
    for p in selected:
        t = text[p]
        names = set(SUITE.findall(t)) | set(EXTENSION.findall(t)) | free_tests(t)
        if not names:
            # A selected test file whose tests cannot be named would run as
            # nothing but the smoke set: a silent miss. Never that.
            say(f"test-changed: {p.relative_to(ROOT)} selected but declares no suite or test "
                "function the filter can name; running everything")
            return "ALL"
        if names:
            by_target.setdefault(p.relative_to(TEST_ROOT).parts[0], set()).update(names)
    suites = set().union(*(SUITE.findall(text[p]) for p in test_files))
    chosen = set().union(*by_target.values()) if by_target else set()
    if len(chosen & suites) > MAX_FRACTION * len(suites):
        say(f"test-changed: {len(chosen & suites)} of {len(suites)} suites reached; running everything")
        return "ALL"

    for target, names in SMOKE.items():
        by_target.setdefault(target, set()).update(names)
    total = sum(len(v) for v in by_target.values())
    say(f"test-changed: {total} suites and test functions ({sum(map(len, SMOKE.values()))} of them smoke) "
        f"in {', '.join(sorted(by_target))}")
    # No `$` in the pattern: it passes through make. A suite's tests have ids
    # `<Target>.<Suite>/…`, a free function's `<Target>.<name>(…)`.
    return "|".join(
        f"{re.escape(target)}\\.({'|'.join(sorted(names))})(/|\\()"
        for target, names in sorted(by_target.items())
    )


def use_cwd_checkout() -> None:
    """Judge the checkout the command runs in, not the one holding this script.

    A script from the main checkout run inside a linked worktree used to read
    the main checkout's (unchanged) diff and answer NONE for a worktree full of
    changes. When the two differ, the working directory's checkout wins, loudly.
    """
    global ROOT, TEST_ROOT, SOURCE_ROOT
    out = subprocess.run(["git", "rev-parse", "--show-toplevel"], capture_output=True, text=True)
    if out.returncode != 0 or not out.stdout.strip():
        return
    cwd_root = Path(out.stdout.strip()).resolve()
    if cwd_root == ROOT:
        return
    say(f"dev-changed: using {cwd_root}, not {ROOT}")
    ROOT = cwd_root
    TEST_ROOT = ROOT / "PacerCore" / "Tests"
    SOURCE_ROOT = ROOT / "PacerCore" / "Sources"


def main(argv: list[str]) -> int:
    mode = argv[1] if len(argv) > 1 else ""
    if mode not in ("tests", "build"):
        say(__doc__ or "")
        return 64
    use_cwd_checkout()
    files, base = changed_files(argv)
    if files is None:
        say(f"dev-changed: no merge base with {base}; assuming everything changed")
        print("ALL" if mode == "tests" else "YES")
        return 0
    if not files:
        say(f"dev-changed: nothing changed since {base}")
        print("NONE" if mode == "tests" else "NO")
        return 0
    print(tests(files) if mode == "tests" else build(files))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
