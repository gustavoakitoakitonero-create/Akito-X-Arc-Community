# SPDX-License-Identifier: GPL-3.0-or-later
import runpy
import tempfile
import unittest
from pathlib import Path

m = runpy.run_path(str(Path(__file__).with_name("arc-mesh-input.py")))
stage = "55157e536826fe12"
key = 'window=5006 list=941795 slot=4 '
bound = ('Arc mesh inputs after fence ' + key + 'stage="' + stage + '" k=3 flags=3 '
         'layout=Plan { header: 3, selector: 32, total: 58, delta: Some(4) } '
         'entries=[Some(77777), None, Some(55)] header=Some((2, 512, 96, 96)) '
         'total=Some((1, 4, 8, 4)) records=Some(2) sizes=[(4, 2), (3, 1)] items=Some(5) block=Some(0)\n')
raw = ('Arc visibility arguments after fence ' + key + 'kind=10 count=None raw=[1, 1, 1] '
       'enabled=true sampled=false context=cq=false epoch=12 args=1+112 stride=12 pack_k=3\n')
landed = ('Arc args landed ' + key + 'kind=10 rect=None stage=' + stage + ' counted=false enabled=true words=1,1,1 pipeline=mesh\n')


class MeshInput(unittest.TestCase):
    def audit(self, text):
        with tempfile.TemporaryDirectory() as path:
            log = Path(path) / "test.log"
            log.write_text(text, encoding="utf8")
            return m["audit"](log)

    def test_old_log(self):
        self.assertEqual(self.audit(raw + landed), ([], {}, 1))

    def test_unique_pair(self):
        rows, rejected, count = self.audit(bound + raw + landed)
        self.assertEqual((rejected, count), ({}, 1))
        self.assertEqual(rows[0][9:14], [2, [[4, 2], [3, 1]], 5, 0, 1])
        self.assertIn("distintos", rows[0][-1])
        self.assertIn("compatível", rows[0][-1])

    def test_ambiguity(self):
        for text in (bound*2 + raw + landed, bound + raw*2 + landed,
                     bound.replace('k=3', 'k=4') + raw + landed, bound + raw,
                     bound + raw + landed.replace("slot=4", "slot=5"),
                     bound + raw.replace("count=None", "count=Some(1)") + landed,
                     bound.replace("flags=3", "flags=1") + raw + landed):
            rows, rejected, _ = self.audit(text)
            self.assertFalse(rows)
            self.assertEqual(sum(rejected.values()), 1)

    def test_boundaries(self):
        def verdict(x, total, block=3):
            return m["classify"](x, 1, 1, 3, 3, 1, [(20, 16)], total, block)[1]
        self.assertIn("igual", verdict(2, 8))
        self.assertIn("acima de T", verdict(2, 7))
        self.assertIn("capacidade", verdict(1, 8))
        self.assertIn("sentinela", verdict(1, 1, 32767))
        self.assertIn("indisponível", verdict(2, None, None))
        self.assertIn("sem grupos", verdict(0, 1))
        self.assertIn("rota sem T", m["classify"](1,1,1,3,2,None,[],None,None)[1])


if __name__ == "__main__":
    unittest.main()
