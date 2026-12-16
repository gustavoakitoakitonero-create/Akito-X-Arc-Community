# SPDX-License-Identifier: GPL-3.0-or-later
from pathlib import Path
import unittest
import runpy

audit = runpy.run_path(str(Path(__file__).with_name('arc-mesh-chain.py')))['analyze']
head = 'Arc bound visibility table window=5135 list={} compute_queue=false epoch=1 hash="{}" user=5 base=10 total=6 inspected=6 slots= '
a = head.format(31, '823508a887296d8f') + '3=749237:285@1:u41.4:t4@9:m3+1/9p0c0r1'
b = head.format(12, '3b471c122be79b3e') + '2=740467:267@1:s41.4:t4@0:m0+4/9p0c0r1'
p = 'Arc visibility sent list=31 submission=5 queue=0 slot=3 end=17 waited=None done=None'
q = 'Arc visibility sent list=12 submission=6 queue=1 slot=2 end=9 waited=Some(17) done=Some(15)'
u = 'Arc visibility landed list=31 submission=5 queue=0'
v = 'Arc visibility landed list=12 submission=6 queue=1'


class Depth(unittest.TestCase):
    def compare(self, x=p, y=q, more=()):
        r = audit([b, a, x, v, y, u, *more])[2]
        self.assertEqual(len(r), 1)
        return r[0]['order']

    def test_cross_queue(self):
        self.assertIn('espera cobre', self.compare())
        self.assertIn('já concluído', self.compare(y=q.replace('Some(15)', 'Some(17)')))
        self.assertIn('sem comprovação', self.compare(y=q.replace('Some(17)', 'Some(16)')))
        self.assertIn('ausente', self.compare(y=q.replace('Some(17)', 'Some(18446744073709551615)')))

    def test_missing_ambiguous(self):
        self.assertIn('envio ausente', self.compare(more=[p]))
        self.assertIn('conclusão ausente', self.compare(more=[u]))
        self.assertIn('envio ausente', self.compare(x=''))
        self.assertIn('conclusão ausente', self.compare(x=p.replace('submission=5', 'submission=8')))

    def test_same_queue(self):
        def reason(sub, slot, end):
            new = f'list=12 submission={sub} queue=0'
            sent = f'Arc visibility sent {new} slot={slot} end={end} waited=None done=None'
            return audit([b, a, p, sent, u, 'Arc visibility landed '+new])[2][0]['order']
        self.assertIn('pirâmide antes', reason(5, 4, 17))
        self.assertIn('descarte antes', reason(5, 2, 17))
        self.assertIn('inconsistente', reason(5, 3, 17))
        self.assertIn('pirâmide antes', reason(6, 1, 18))
        self.assertIn('inconsistente', reason(6, 2, 16))

    def test_view_bounds_and_clock(self):
        for before, after in (('t4@', 't0@'), ('t4@', 't2@'), ('5135','5136'),
                              ('m0+4','m6+4'), ('m0+4','m1+0'), ('s41.4','s42.4')):
            self.assertEqual(audit([a,b.replace(before, after)])[2], [])
        self.assertEqual(len(audit([a,b])[2]), 1)
        for alt, expected in [('m1+2/9p0c0r1','disjuntas'), ('m0+4/9p1c0r1','disjuntas'),
                              ('m0+4/9p0c0r0','fora'), ('m0+4/9p0c0r1','comum')]:
            self.assertIn(expected,audit([a,b.replace('m0+4/9p0c0r1',alt)])[2][0]['levels'])

    def test_no_mips_in_legacy_log(self):
        summary, _, pairs, _ = audit([a.split(':m')[0], b.split(':m')[0]])
        self.assertEqual(summary['known_mip_ranges'], 0)
        self.assertIn('desconhecido', pairs[0]['levels'])
        self.assertIn('ausente', pairs[0]['order'])


if __name__ == '__main__':
    unittest.main()

