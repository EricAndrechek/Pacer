#!/usr/bin/env python3
"""Fixture test for export_swift.py and compare.py. Run: python3 -I test_parity.py"""
import io
import os
import sqlite3
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import compare  # noqa: E402
import export_swift  # noqa: E402

# 2026-01-02T03:04:05.678Z as seconds since 2001-01-01.
T = 1767323045.678 - 978307200
SCHEMA = ("CREATE TABLE ZTOKENSAMPLE (ZDEDUPKEY, ZSAMPLEDAT, ZMODEL, ZINPUTTOKENS, "
          "ZOUTPUTTOKENS, ZCACHEREADTOKENS, ZCACHECREATION5MTOKENS, "
          "ZCACHECREATION1HTOKENS, ZTHINKINGTOKENS, ZSESSIONID)")
ROWS = [
    ("msg_acme1:req_1", T, "claude-acme-1", 10, 20, 30, 40, 50, 7, "sess-a"),
    ("msg_acme2:req_2", T + 60, "claude-acme-1", 1, 2, 3, 4, 5, None, "sess-a"),
    (None, T + 86400, "claude-globex-2", 5, 5, 5, 5, 5, None, "sess-b"),
]


def make_store(d, name, rows):
    p = os.path.join(d, name)
    db = sqlite3.connect(p)
    db.execute(SCHEMA)
    db.executemany("INSERT INTO ZTOKENSAMPLE VALUES (?,?,?,?,?,?,?,?,?,?)", rows)
    db.commit()
    db.close()
    return p


class Parity(unittest.TestCase):
    def setUp(self):
        self.d = tempfile.mkdtemp()

    def run_export(self, name, rows):
        out = os.path.join(self.d, name + ".tsv")
        export_swift.export(make_store(self.d, name + ".sqlite", rows), out)
        return out

    def cmp(self, a, b):
        buf = io.StringIO()
        return compare.compare(a, b, buf), buf.getvalue()

    def test_export_format(self):
        out = self.run_export("a", ROWS)
        with open(out) as f:
            lines = f.read().splitlines()
        r = [l.split("\t") for l in lines if l.startswith("R\t")]
        self.assertEqual(r[0][1:], ["msg_acme1:req_1", "1767323045678", "claude-acme-1",
                                    "10", "20", "30", "40", "50", "7", "-", "sess-a"])
        self.assertEqual(r[1][9], "-")  # thinking not reported stays "-"
        self.assertTrue(any(l.startswith("R\tnokey:sess-b:") for l in lines))
        d = [l.split("\t") for l in lines if l.startswith("D\t")]
        self.assertEqual(d[0], ["D", "2026-01-02", "claude-acme-1", "2", "11", "22", "33", "44", "55", "7"])

    def test_identical(self):
        a = self.run_export("a", ROWS)
        b = self.run_export("b", ROWS)
        code, text = self.cmp(a, b)
        self.assertEqual(code, 0, text)

    def test_unknown_finished_is_not_a_difference(self):
        a = self.run_export("a", ROWS)
        for mark, other, want in (("-", "1", 0), ("0", "1", 1)):
            paths = []
            for name, value in (("x", mark), ("y", other)):
                paths.append(os.path.join(self.d, name + mark + ".tsv"))
                with open(a) as f, open(paths[-1], "w") as g:
                    for line in f:
                        p = line.split("\t")
                        if p[0] == "R":
                            p[9 + 1] = value
                        g.write("\t".join(p))
            code, text = self.cmp(*paths)
            self.assertEqual(code, want, text)

    def test_differences_are_counted_and_private(self):
        a = self.run_export("a", ROWS)
        changed = [ROWS[0][:3] + (11,) + ROWS[0][4:], ROWS[2]]  # drop row 2, change input
        b = self.run_export("b", changed)
        code, text = self.cmp(a, b)
        self.assertEqual(code, 1)
        self.assertIn("missing in B (only in A): 1", text)
        self.assertIn("field differs: input: 1", text)
        self.assertIn("daily field differs: rows", text)
        for secret in ("msg_acme", "sess-a", "claude-acme", self.d):
            self.assertNotIn(secret, text)


if __name__ == "__main__":
    unittest.main()
