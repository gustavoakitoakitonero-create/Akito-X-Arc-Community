# SPDX-License-Identifier: GPL-3.0-or-later
from pathlib import Path
import runpy
import tempfile
import unittest

api = runpy.run_path(str(Path(__file__).with_name("arc-mesh-groups.py")))
counts = api["counts"]
testlog = api["dispatches"]
before = ("Arc visibility arguments after fence window=7959 list=305 slot=2 kind=10 "
          "count=None raw=[12, 1, 1] enabled=true sampled=true context=cq=false "
          "epoch=7 args=113+64 stride=12 ctr=None uses=6 writes=8 seq=12 pack_k=5 root=abcdef")
after = ("Arc args landed window=7959 list=305 slot=2 kind=10 rect=None stage=3a087a87f2a2ad3c "
         "counted=false enabled=true words=12,1,1 pipeline=[mesh 3a087a87f2a2ad3c, pixel 89069e131eabee03]")
direct = "Arc direct mesh packing window=7959 list=305 epoch=8 groups=1 stage=55157e536826fe12 pack_k=Some(0)"


def parse(*lines):
    with tempfile.TemporaryDirectory() as tmp:
        f = Path(tmp) / "samples.log"
        f.write_text("\n".join(lines), "utf-8")
        return testlog(f)


class Packed(unittest.TestCase):
    def test_exponent_and_partial(self):
        self.assertEqual(counts(5, 2, 95, 4, 2), (64, 31, 124, 62, True))
        self.assertEqual(counts(5, 2, 96, 4, 2), (64, 32, 128, 64, True))
        self.assertFalse(counts(5, 3, 95, 4, 2)[4])
        self.assertFalse(counts(5, 3, 96, 4, 2)[4])
        self.assertFalse(counts(5, 0, 0, 4, 2)[4])
        self.assertFalse(counts(5, 0, 32, 5, 2)[4])
        for k in (0, 8):
            with self.assertRaises(ValueError):
                counts(k, 0, 1, 4, 2)

    def test_ownership_despite_equal_counts(self):
        clean, control = api["ownership"]()
        injected, rows = api["ownership"](9)
        self.assertEqual(clean, injected)
        self.assertTrue(all(r[-1] == "ok" for r in control))
        self.assertEqual(sum(r[-1] == "other_owner" for r in rows), 6)
        self.assertEqual(sum(r[-1] == "unwritten" for r in rows), 6)

    def test_cpu_and_fence_are_separate(self):
        found = parse(before, direct, after)
        self.assertEqual(found, [
            ["fence", "7959", "305", "2", "3a087a87f2a2ad3c", "5", 12, 1, 1],
            ["direct_record", "7959", "305", "8", "55157e536826fe12", "0", 1, 1, 1]
        ])
        self.assertEqual(parse(before.replace(" pack_k=5", ""), after)[0][5], "?")
        self.assertEqual(parse(direct.replace("Some(0)", "None"))[0][5], "?")

    def test_cpu_observation_without_argument_read(self):
        msg = direct.replace("Arc direct", "Arc indirect").replace(" groups=1","").replace("Some(0)","Some(5)")
        self.assertEqual(parse(msg),[["indirect_record","7959","305","8","55157e536826fe12","5","","",""]])
        self.assertEqual(parse(msg.replace("Some(5)", "None"))[0][5], "?")

    def test_tracing_stage_strings(self):
        recorded = ('Arc indirect mesh packing window=3538 list=49693 epoch=13 '
                    'stage="8f690b0f5dbbce02" pack_k=Some(1)')
        self.assertEqual(parse(recorded), [
            ["indirect_record", "3538", "49693", "13", "8f690b0f5dbbce02", "1", "", "", ""]])
        self.assertEqual(parse(direct.replace("55157e536826fe12", '"55157e536826fe12"')), parse(direct))
        self.assertEqual(parse(recorded.replace('" pack_k', ' pack_k')), [])
        self.assertEqual(parse(recorded.replace("8f690b0f5dbbce02", "9b330a4c15bc3e97")), [])

    def test_partial_or_ambiguous(self):
        for lines in [(before,), (after,), (before, before, after), (before, after, after),
                      (before, after.replace("list=305","list=306")),
                      (before, after.replace("counted=false","counted=true")),
                      (before, after.replace("enabled=true","enabled=false")),
                      (before, after.replace("3a087a87f2a2ad3c","9b330a4c15bc3e97"))]:
            self.assertEqual(parse(*lines), [])
        with self.assertRaises(ValueError):
            parse(before, after.replace("words=12", "words=13"))


if __name__ == "__main__":
    unittest.main(verbosity=2)
