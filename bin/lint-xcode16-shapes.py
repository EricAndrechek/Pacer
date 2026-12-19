#!/usr/bin/env python3
"""lint-xcode16-shapes.py — flag expressions Xcode 16's type checker rejects.

CI's macos-15 runner builds with Xcode 16, whose type checker gives up
("unable to type-check this expression in reasonable time") on shapes the
newer compilers on this Mac accept. A local build proves nothing about them
(#580: three CI failures in two days, each green locally), so this is a cheap
text check for the shapes that failed:

  ascii-chain        One statement with >= 5 `UInt8(ascii:` occurrences: a guard
                     chaining eight comparisons (JSONLParser.swift, 2026-12-06).
                     Compare against named `let` constants instead.
  literal-fallbacks  An array literal of >= 8 elements, most of them holding a
                     `??` fallback or a string interpolation, inside a closure
                     (ArchiveRestoreTests, 2026-12-06). Give the closure a typed
                     signature or build the array with typed locals.
  utf8-closure       A closure passed to withUTF8 / withUnsafeBytes /
                     withUnsafeBufferPointer / withContiguousStorageIfAvailable
                     with more than 10 statements, one of them a chain of >= 6 arithmetic
                     operators: its body is type-checked with
                     the enclosing expression. Move it into a named function.
  range-map          A `(a..<b).map { … }` closure that calls a function with
                     >= 5 arguments, uses `$0` in >= 3 places and has a ternary:
                     an untyped closure building one big expression
                     (`fx.turn(Double(60 + $0 * 10), …)`). Use a typed for loop.
  int-arith-array    An array literal beside `==` or `!=` with an element that is
                     whole-number arithmetic (`[3600, 86_400 + 1800]`), no
                     decimal and no `as [T]`: Xcode 16 makes it [Int] and fails
                     to compare it with a [TimeInterval] (MetricKitCPUClassifier-
                     Tests, 2026-12-17; an error, not a timeout). Write decimals
                     (`86_400.0 + 1800.0`) or add `as [TimeInterval]`.

It is text, not a compiler, and tuned so the tree is clean. A site that is
fine for a reason the lint cannot see carries a marker, on the line where the
finding starts or the line directly above it:

    // lint:allow <rule> <why it is fine here>

The reason is required; a marker without one is itself a finding.

Usage: bin/lint-xcode16-shapes.py [file ...]  (default: every Swift source and test)
       bin/lint-xcode16-shapes.py --self-test
Exit:  0 clean, 1 findings.
"""
import os
import re
import sys

ROOTS = ["App", "Widgets", "CLI", "Relauncher", "UpdateE2E", "PacerCore/Sources", "PacerCore/Tests"]

ASCII_MIN = 5
LITERAL_MIN = 8
CLOSURE_STATEMENTS_MAX = 10
CALL_ARGS_MIN = 5
DOLLAR_ZERO_MIN = 3
ARITH_MIN = 6
ARITH = re.compile(r"(?<![-+*/=<>!&|.])[-+*/%](?![>=+*/.&|-])")
CLOSURE_WITH = re.compile(r"\.(withUTF8|withUnsafeBytes|withUnsafeBufferPointer|withContiguousStorageIfAvailable)\s*(\([^()]*\))?\s*\{")
RANGE_MAP = re.compile(r"\(\s*[^()\n]*\.\.[.<][^()\n]*\)\s*\.map\s*\{")
INT_ARITH = re.compile(r"\d[\d_]*(\s*[-+*/%]\s*\d[\d_]*)+")


def blank(src):
    """`src` with comments and string contents made spaces, same length, same
    newlines. A string holding an interpolation keeps a `\\I` at its start so
    the literal rule can still see it."""
    out = []
    i, n = 0, len(src)
    while i < n:
        ch = src[i]
        two = src[i:i + 2]
        if two == "//":
            j = src.find("\n", i)
            j = n if j < 0 else j
            out.append(" " * (j - i)); i = j
        elif two == "/*":
            depth, j = 1, i + 2
            while j < n and depth:
                if src.startswith("/*", j): depth += 1; j += 2
                elif src.startswith("*/", j): depth -= 1; j += 2
                else: j += 1
            out.append("".join(c if c == "\n" else " " for c in src[i:j])); i = j
        elif ch == '"':
            multi = src.startswith('"""', i)
            q = '"""' if multi else '"'
            j = i + len(q)
            while j < n and not src.startswith(q, j):
                j += 2 if src[j] == "\\" else 1
            j = min(n, j + len(q))
            body = src[i + len(q):j - len(q)]
            fill = "".join(c if c == "\n" else " " for c in body)
            if "\\(" in body:
                fill = "\\I" + fill[2:] if len(fill) >= 2 else fill
            out.append(q + fill + q); i = j
        else:
            out.append(ch); i += 1
    return "".join(out)


def line_of(src, pos):
    return src.count("\n", 0, pos) + 1


def match_close(code, open_pos, o, c):
    depth = 0
    for k in range(open_pos, len(code)):
        if code[k] == o: depth += 1
        elif code[k] == c:
            depth -= 1
            if depth == 0: return k
    return -1


def split_top(text, sep=","):
    """Split on `sep` at bracket depth 0."""
    parts, depth, cur = [], 0, []
    for ch in text:
        if ch in "([{": depth += 1
        elif ch in ")]}": depth -= 1
        if ch == sep and depth == 0:
            parts.append("".join(cur)); cur = []
        else:
            cur.append(ch)
    parts.append("".join(cur))
    return [p for p in parts if p.strip()]


CONT_START = re.compile(r"^\s*(&&|\|\||\?|:|\.|\+|-|\*|/|==|!=|<|>|\?\?|as\b)")
CONT_END = re.compile(r"(&&|\|\||,|\+|-|\*|/|\?\?|=|\?|:|\()\s*$")


def statements(code, base_line=1):
    """(line, text) of each statement: ends at `;`, at a newline outside
    brackets that is no continuation, and at braces."""
    out, cur, start, depth, line = [], [], None, 0, base_line
    lines = code.split("\n")
    for idx, ln in enumerate(lines):
        line = base_line + idx
        piece = ""
        for ch in ln:
            if ch in "([": depth += 1
            elif ch in ")]": depth = max(0, depth - 1)
            if depth == 0 and ch in "{};":
                piece += " "
                if "".join(cur).strip() or piece.strip():
                    cur.append(piece)
                if "".join(cur).strip(): out.append((start or line, "".join(cur)))
                cur, start, piece = [], None, ""
                continue
            piece += ch
        if piece.strip():
            if start is None: start = line
            cur.append(piece + " ")
        nxt = lines[idx + 1] if idx + 1 < len(lines) else ""
        if depth == 0 and cur and not CONT_START.match(nxt) and not CONT_END.search(ln):
            out.append((start, "".join(cur))); cur, start = [], None
    if "".join(cur).strip(): out.append((start or line, "".join(cur)))
    return out


def flatten(body):
    """`body` with the inside of every nested brace pair blanked, so only the
    closure's own top-level statements are left (a loop is one statement)."""
    out, depth = [], 0
    for ch in body:
        if ch == "{":
            depth += 1
            out.append(" " if depth > 1 else ch)
        elif ch == "}":
            out.append(" " if depth > 1 else ch)
            depth -= 1
        else:
            out.append(ch if depth == 0 or ch == "\n" else " ")
    return "".join(out)


def check_file(path):
    with open(path, encoding="utf-8", errors="replace") as fh:
        src = fh.read()
    code = blank(src)
    raw_lines = src.split("\n")
    finds = []  # (line, rule, msg)

    # ascii-chain
    for ln, text in statements(code):
        if text.count("UInt8(ascii:") >= ASCII_MIN:
            finds.append((ln, "ascii-chain",
                          f"{text.count('UInt8(ascii:')} `UInt8(ascii:` in one statement: Xcode 16 times out type-checking it. Compare against named UInt8 constants"))

    # literal-fallbacks
    for m in re.finditer(r"\[", code):
        p = m.start()
        before = code[:p].rstrip()
        # a subscript follows an identifier, `)`, `]` or `?`/`!`; a literal follows an operator or keyword
        if before and (before[-1].isalnum() or before[-1] in "_)]?!") and not re.search(r"\b(return|in|else|case|try|await)$", before):
            continue
        e = match_close(code, p, "[", "]")
        if e < 0: continue
        elems = split_top(code[p + 1:e])
        if len(elems) < LITERAL_MIN or ":" in split_top(elems[0], ":")[0] and len(split_top(elems[0], ":")) > 1 and False:
            continue
        heavy = sum(1 for el in elems if "??" in el or "\\I" in el)
        if heavy * 2 <= len(elems):
            continue
        # inside a closure: an enclosing unmatched `{` whose header is a closure
        depth, k, in_closure = 0, p - 1, False
        while k >= 0:
            ch = code[k]
            if ch == "}": depth += 1
            elif ch == "{":
                if depth == 0:
                    head = code[max(0, k - 80):k]
                    body_head = code[k:p]
                    if re.search(r"\bin\b", body_head.split("\n")[0]) or re.search(r"\.\w+\s*(\([^()]*\))?\s*$", head):
                        in_closure = True
                        break
                else:
                    depth -= 1
            k -= 1
        if in_closure:
            finds.append((line_of(code, p), "literal-fallbacks",
                          f"{len(elems)}-element array literal, {heavy} with `??` or interpolation, inside a closure: Xcode 16 times out. Type the closure or build it from typed locals"))

    # utf8-closure
    for m in CLOSURE_WITH.finditer(code):
        o = m.end() - 1
        e = match_close(code, o, "{", "}")
        if e < 0: continue
        body = code[o + 1:e]
        stmts = statements(flatten(body))
        n = len(stmts)
        # Length alone is no risk (the numeric kernels run to 30 statements of
        # plain lets and compile fine); it is a long body that also builds one
        # arithmetic-heavy expression, as the failing timestamp parser did.
        heavy = max((len(ARITH.findall(t)) for _, t in stmts), default=0)
        if n > CLOSURE_STATEMENTS_MAX and heavy >= ARITH_MIN:
            finds.append((line_of(code, m.start()), "utf8-closure",
                          f"`.{m.group(1)}` closure of {n} statements with a {heavy}-operator expression is type-checked with its enclosing expression. Move the body into a named function"))

    # range-map
    for m in RANGE_MAP.finditer(code):
        o = m.end() - 1
        e = match_close(code, o, "{", "}")
        if e < 0: continue
        body = code[o + 1:e]
        if body.count("$0") < DOLLAR_ZERO_MIN or not re.search(r"\s\?\s", body):
            continue
        widest = 0
        for c in re.finditer(r"[A-Za-z_][A-Za-z0-9_]*\s*\(", body):
            ce = match_close(body, c.end() - 1, "(", ")")
            if ce > 0:
                widest = max(widest, len(split_top(body[c.end():ce])))
        if widest >= CALL_ARGS_MIN:
            finds.append((line_of(code, m.start()), "range-map",
                          f"`(range).map` closure calling a {widest}-argument function with {body.count('$0')} uses of `$0` and a ternary: Xcode 16 times out. Use a typed for loop"))

    # int-arith-array
    for m in re.finditer(r"\[", code):
        p = m.start()
        before = code[:p].rstrip()
        if before and (before[-1].isalnum() or before[-1] in "_)]?!") and not re.search(r"\b(return|in|else|case|try|await)$", before):
            continue
        e = match_close(code, p, "[", "]")
        if e < 0: continue
        after = code[e + 1:].lstrip()
        if not (re.search(r"[=!]=$", before) or re.match(r"[=!]=(?!=)", after)) or re.match(r"as\b", after):
            continue
        elems = [el.strip() for el in split_top(code[p + 1:e])]
        if any(len(split_top(el, ":")) > 1 for el in elems) or any(re.search(r"\d\.\d|\bas\b", el) for el in elems):
            continue
        arith = next((el for el in elems if INT_ARITH.fullmatch(el.replace("(", "").replace(")", "").strip())), None)
        if arith:
            finds.append((line_of(code, p), "int-arith-array",
                          f"array literal compared with `==` holds whole-number arithmetic (`{arith}`): Xcode 16 makes it [Int] and fails against a [Double]. Write decimals or add `as [TimeInterval]`"))

    # markers
    result = []
    for i, ln in enumerate(raw_lines, 1):
        if re.search(r"lint:allow [a-z0-9-]+[ \t]*$", ln):
            result.append((path, i, "allow-without-reason", "a lint:allow marker needs a reason after the rule", ln.strip()))

    def allowed(rule, ln):
        pat = re.compile(r"lint:allow " + rule + r"[ \t]+[^ \t]")
        here = raw_lines[ln - 1] if ln - 1 < len(raw_lines) else ""
        prev = raw_lines[ln - 2] if ln >= 2 else ""
        return bool(pat.search(here) or pat.search(prev))

    for ln, rule, msg in sorted(set(finds)):
        if not allowed(rule, ln):
            result.append((path, ln, rule, msg, raw_lines[ln - 1].strip()))
    return sorted(result, key=lambda r: (r[1], r[2]))


FIXTURE = r'''func ascii(_ b: UInt8) -> Bool {
    guard b == UInt8(ascii: "a") || b == UInt8(ascii: "b") || b == UInt8(ascii: "c") || b == UInt8(ascii: "d") || b == UInt8(ascii: "e") else { return false }
    guard b == UInt8(ascii: "a") || b == UInt8(ascii: "b") || b == UInt8(ascii: "c") || b == UInt8(ascii: "d") else { return false }
    let a = UInt8(ascii: "a")
    let b2 = UInt8(ascii: "b")
    let c = UInt8(ascii: "c")
    let d = UInt8(ascii: "d")
    let e = UInt8(ascii: "e")
    // lint:allow ascii-chain the fixture says so
    guard b == UInt8(ascii: "a") || b == UInt8(ascii: "b") || b == UInt8(ascii: "c") || b == UInt8(ascii: "d") || b == UInt8(ascii: "e") else { return false }
    return true
}
func lit() {
    let rows = items.map { it in
        [it.a ?? "", "\(it.b)", it.c ?? "", "\(it.d)", it.e ?? "", "\(it.f)", it.g ?? "", "\(it.h)"]
    }
    let top = [x ?? "", "\(y)", z ?? "", "\(w)", x ?? "", "\(y)", z ?? "", "\(w)"]
    let few = items.map { it in [it.a ?? "", "\(it.b)", it.c ?? ""] }
    let plain = items.map { it in [1, 2, 3, 4, 5, 6, 7, 8, 9] }
    let sub = items.map { it in table[it.a ?? 0, it.b ?? 1] }
}
func utf8() {
    s.withUTF8 { b -> Int64? in
        let a = 1
        let b1 = 2
        let c = 3
        let d = 4
        let e = 5
        let f = 6
        let g = 7
        let h = 8
        let i = 9
        let j = 10
        let k = 11
        let t = Int64(((a * 24 + b1) * 60 + c) * 60000 + d * 1000 + e / 2 + f - g)
        return nil
    }
    s.withUTF8 { b in
        let a = 1
        return parse(b)
    }
    // lint:allow utf8-closure the fixture says so
    s.withUnsafeBytes { b in
        let a = 1; let b1 = 2; let c = 3; let d = 4; let e = 5; let f = 6
        let g = 7; let h = 8; let i = 9; let j = 10; let k = 11
        let t = Int64(((a * 24 + b1) * 60 + c) * 60000 + d * 1000 + e / 2 + f - g)
    }
}
func range() {
    let a = (0..<100).map { fx.turn(Double(60 + $0 * 10), 1, 2, output: Int64($0), account: $0.isMultiple(of: 3) ? 1 : 2) }
    let b = (0..<100).map { fx.turn(Double(60 + $0 * 10), 1, 2, output: Int64($0), account: $0 % 2) }
    let c = (0..<100).map { fx.turn(1, 2, output: Int64($0), account: $0.isMultiple(of: 3) ? 1 : 2) }
    let d = (0..<100).map { Double($0) }
    // lint:allow range-map the fixture says so
    let e = (0..<100).map { fx.turn(Double(60 + $0 * 10), 1, 2, output: Int64($0), account: $0.isMultiple(of: 3) ? 1 : 2) }
    // lint:allow range-map
}
func nearMiss() {
    s.withUTF8 { b in
        let a = 1; let b1 = 2; let c = 3; let d = 4; let e = 5; let f = 6
        let g = 7; let h = 8; let i = 9; let j = 10; let k = 11
        return b.count + a
    }
}
func arith() {
    #expect(spans.map { $0.from.timeIntervalSince(start) } == [3600, 86_400 + 1800])
    #expect(spans.map { $0.from.timeIntervalSince(start) } == [3600.0, 86_400.0 + 1800.0])
    #expect(await rig.run(hours: 48) == [0, 24 * 3600] as [TimeInterval])
    #expect(uses.map(\.at) == [now.addingTimeInterval(10 * 60)])
    #expect([2 * 3, 4] == counts)
    #expect(days == ["2026-11-14", "2026-11-15"])
    // lint:allow int-arith-array the counts are Int
    #expect(counts == [2 * 3, 4])
    let table = [60 * 60: "hour"]
    let sizes = [4 * 1024, 8 * 1024]
}
'''
# The line and rule of every finding in FIXTURE.
EXPECTED = ["2 ascii-chain", "15 literal-fallbacks", "23 utf8-closure", "50 range-map", "56 allow-without-reason",
            "66 int-arith-array", "70 int-arith-array"]


def self_test():
    import tempfile
    with tempfile.TemporaryDirectory() as d:
        p = os.path.join(d, "Fixture.swift")
        with open(p, "w") as fh: fh.write(FIXTURE)
        actual = [f"{ln} {rule}" for _, ln, rule, _, _ in check_file(p)]
    if actual == EXPECTED:
        print("lint-xcode16-shapes self-test: ok"); return 0
    print("lint-xcode16-shapes self-test FAILED")
    print("expected:", EXPECTED); print("actual:  ", actual)
    return 1


def main(argv):
    if argv[1:2] == ["--self-test"]:
        return self_test()
    os.chdir(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
    files = argv[1:]
    if not files:
        for root in ROOTS:
            for dp, _, fns in os.walk(root):
                files += [os.path.join(dp, f) for f in fns if f.endswith(".swift")]
        files.sort()
    n = 0
    for f in files:
        for path, ln, rule, msg, text in check_file(f):
            print(f"{path}:{ln}: [{rule}] {msg}\n    {text}"); n += 1
    print(f"lint-xcode16-shapes: {n} finding(s)", file=sys.stderr)
    return 1 if n else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
