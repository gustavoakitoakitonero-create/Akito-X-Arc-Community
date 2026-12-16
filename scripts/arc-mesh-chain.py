# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline R32 depth views and bounded queue evidence. Does not infer GPU reads."""
from collections import Counter, defaultdict
from dataclasses import asdict, dataclass
from pathlib import Path
import argparse
import csv
import datetime
import html
import json
import re

BUILD = {
    '2dc602192abf6288': 'Init3x3', '42683eebec081520': 'InitCPU3x3',
    '82849f7a614208eb': 'Pyramid4', '823508a887296d8f': 'Pyramid1',
}
CULL = {
    '3b471c122be79b3e': 'Meshlets', '9f017d9011377efa': 'PreSkinned',
    'fc5e66f8f873d3bb': 'MeshletsPrev', '0452fc2d2e2fc4c3': 'PreSkinnedPrev',
    '764ca63daec9c616': 'Paraboloid', '87bf9e3f2bf2f052': 'PreSkinnedParaboloid',
    '4fb416369fc50b6e': 'BatchCS',
}
SLOT = re.compile(
    r'(\d+)=(\d+):(\d+@[a-f0-9]+):([su])41\.4:t(\d+)@(\d+|\?)'
    r'(?:<t\d+@\d+/\d+)?(?:\:m(\d+)\+(\d+)/(\d+)p(\d+)c([a-f0-9]+)r([01?]))?')
MAX = (1 << 64) - 1


@dataclass(frozen=True)
class View:
    window: int
    list_id: int
    epoch: int
    hash: str
    user: int
    slot: int
    word: int
    descriptor: str
    kind: str
    owner: int
    local_rev: str
    first: int | None
    count: int | None
    levels: int | None
    plane: int | None
    clamp_bits: str | None
    planned: str | None


@dataclass(frozen=True)
class Send:
    submission: int
    queue: int
    slot: int
    end: int
    waited: int | None
    done: int | None


def number(text):
    if text == 'None':
        return None
    m = re.fullmatch(r'Some\((\d+)\)', text)
    if not m or int(m[1]) >= MAX:
        raise ValueError('fence')
    return int(m[1])


def parse(lines):
    views, sends, landed = [], defaultdict(list), Counter()
    counts = Counter()
    for line in lines:
        if not any(tag in line for tag in ('Arc bound visibility table ', 'Arc visibility sent ',
                                           'Arc visibility landed ', 'Arc staged binding comparison ')):
            continue
        r = dict(re.findall(r'(\w+)="?(\w+\(\w+\)|\w+)', line.split(' slots=')[0]))
        try:
            key = int(r['list'])
            if 'Arc staged binding comparison ' in line:
                counts['binding_' + r['same']] += 1
                continue
            if 'Arc visibility sent ' in line or 'Arc visibility landed ' in line:
                sub, queue = int(r['submission']), int(r['queue'])
                if queue not in (0, 1) or not 0 < sub < MAX:
                    raise ValueError('order')
                if 'Arc visibility sent ' in line:
                    if not 0 < int(r['end']) < MAX:
                        raise ValueError('signal')
                    sends[key].append(Send(sub, queue, int(r['slot']), int(r['end']),
                                           number(r['waited']), number(r['done'])))
                else:
                    landed[key, sub, queue] += 1
                continue
            counts['tables'] += 1
            h = r['hash']
            if h not in BUILD and h not in CULL:
                continue
            counts['selected_tables'] += 1
            valid = 0
            for token in line.split(' slots=', 1)[1].split():
                m = SLOT.fullmatch(token)
                if not m:
                    if ':t' in token and '41.4:' in token:
                        counts['unparsed'] += 1
                    continue
                i, word, desc, kind, owner, rev, first, n, levels, plane, clamp, plan = m.groups()
                if not int(owner) or not int(word) or int(i) >= min(int(r['total']), int(r['inspected'])):
                    counts['unknown'] += 1
                    continue
                a, b, c, p = (int(t) if t is not None else None for t in (first, n, levels, plane))
                if a is not None and (not b or a + b > c or (kind == 'u' and b != 1)):
                    counts['invalid_range'] += 1
                    continue
                v = View(int(r['window']), key, int(r['epoch']), h, int(r['user']), int(i),
                         int(word), desc, kind, int(owner), rev, a, b, c, p, clamp, plan)
                views.append(v)
                valid += 1
            if not valid:
                counts['no_verified_r32'] += 1
        except (ValueError, IndexError, KeyError):
            counts['malformed'] += 1
    return views, sends, landed, counts


def relation(a, b, sends, landed):
    # Neither the record clock nor an alias revision orders different lists.
    x, y = sends.get(a.list_id, []), sends.get(b.list_id, [])
    if len(x) != 1 or len(y) != 1:
        return 'envio ausente ou ambíguo'
    x, y = x[0], y[0]
    for v, s in ((a, x), (b, y)):
        if landed[v.list_id, s.submission, s.queue] != 1:
            return 'conclusão ausente ou ambígua'
    if a.list_id == b.list_id:
        return 'mesma lista, verificar comandos'
    if x.queue == y.queue:
        if x.submission == y.submission and (x.slot == y.slot or x.end != y.end):
            return 'lote inconsistente'
        if x.submission != y.submission and ((x.submission < y.submission) != (x.end < y.end) or x.end == y.end):
            return 'sinal inconsistente'
        return ('mesma fila, pirâmide antes' if (x.submission, x.slot) < (y.submission, y.slot)
                else 'mesma fila, descarte antes')
    if x.submission >= y.submission:
        return 'outra fila, envio da pirâmide posterior ou ambíguo'
    if y.done is not None and y.done >= x.end:
        return 'outra fila, sinal já concluído'
    if y.waited is not None and y.waited >= x.end:
        return 'outra fila, espera cobre o sinal'
    return 'outra fila, dependência sem comprovação'


def overlap(a, b):
    if not a.owner or a.owner != b.owner:
        return 'outro recurso'
    if a.first is None or b.first is None:
        return 'nível desconhecido'
    if a.levels != b.levels:
        return 'forma divergente'
    if a.plane != b.plane or max(a.first, b.first) >= min(a.first + a.count, b.first + b.count):
        return 'vistas disjuntas'
    if '0' in (a.planned, b.planned):
        return 'fora do plano da CPU'
    return 'níveis em comum'


def analyze(lines):
    views, sends, landed, counts = parse(lines)
    producers = defaultdict(list)
    for i, v in enumerate(views):
        if v.hash in BUILD and v.kind == 'u':
            producers[v.window, v.owner].append((i, v))
    samples = []
    for i, v in enumerate(views):
        if v.hash not in CULL or v.kind != 's':
            continue
        for j, u in producers[v.window, v.owner]:
            samples.append(dict(window=v.window, producer=j, consumer=i, owner=v.owner,
                                levels=overlap(u, v), order=relation(u, v, sends, landed)))
    summary = dict(counts=counts, views=len(views), known_mip_ranges=sum(v.first is not None for v in views),
                   source_lists=len({v.list_id for v in views if v.hash in BUILD and v.kind == 'u'}),
                   cull_lists=len({v.list_id for v in views if v.hash in CULL and v.kind == 's'}),
                   cull_views=sum(v.hash in CULL and v.kind == 's' for v in views),
                   cull_owners=Counter(v.owner for v in views if v.hash in CULL and v.kind == 's'),
                   selected_programs=Counter((BUILD | CULL)[v.hash] for v in views),
                   candidates=len(samples), order=Counter(r['order'] for r in samples),
                   levels=Counter(r['levels'] for r in samples))
    records = [dict(index=i, **asdict(v)) for i, v in enumerate(views)]
    signals = [dict(list_id=k, **asdict(s), landed=landed[k, s.submission, s.queue])
               for k, entries in sends.items() for s in entries]
    return summary, records, samples, signals


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('session', type=Path)
    parser.add_argument('--output', type=Path)
    args = parser.parse_args()
    out = (args.output or args.session) / ('depth-chain-' + datetime.datetime.now().strftime('%Y%m%d-%H%M%S%f'))
    out.mkdir()
    print(out)
    body = ''
    try:
        with (args.session / 'core.log').open(encoding='utf8', errors='replace') as log:
            summary, records, samples, signals = analyze(log)
        raw = json.dumps(summary, indent=2, ensure_ascii=False)
        print(raw)
        (out/'summary.json').write_text(raw, encoding='utf8')
        body += f'<p>Origem <code>{html.escape(str(args.session))}</code>.</p>'
        body += (f"<p>Foram observadas {summary['source_lists']} listas com vistas de escrita da pirâmide e "
                 f"{summary['cull_lists']} listas com {summary['cull_views']} vistas de leitura de descarte. "
                 f"Há {summary['known_mip_ranges']} intervalos de mip conhecidos entre {summary['views']} vistas.</p>")
        for name, rows in (('views', records), ('pairs', samples), ('signals', signals)):
            if not rows:
                continue
            with (out/(name+'.csv')).open('w', encoding='utf-8-sig', newline='') as f:
                w = csv.DictWriter(f, fieldnames=rows[0].keys())
                w.writeheader()
                w.writerows(rows)
            body += f"<a href='{name}.csv'>{name}.csv</a> · "
        body += "<a href='summary.json'>Resumo</a>"
        if not summary['known_mip_ranges'] or not signals:
            body += '<p><strong>Sem cobertura para decidir a dependência por nível de profundidade.</strong></p>'
        body += ('<p>O cruzamento enumera combinações de vistas com mesmo dono e relógio de gravação. '
                 'A revisão é local a cada lista. Uma combinação não identifica o produtor efetivo, '
                 'a geração, o valor de profundidade ou uma instância descartada. O índice em pairs referencia '
                 'a coluna index de views. Não se infere uma barreira ausente de uma espera sem registro.</p>')
        body += '<pre>' + html.escape(raw) + '</pre>'
    except Exception as exc:
        body += '<p>Falha ' + html.escape(repr(exc)) + '</p>'
        raise
    finally:
        (out/'session-review.html').write_text(
            '<!doctype html><html lang=pt-BR><meta charset=utf-8><title>Pirâmide e visibilidade</title>'
            '<style>body{background:#102030;color:#edf3fc;margin:4vw auto;max-width:990px;font:17px/1.5 system-ui}'
            'a,h1{color:#91e8ce}pre,code{white-space:pre-wrap;overflow-wrap:anywhere}</style>'
            '<h1>Vistas da pirâmide e descarte de meshlets</h1>' + body + '</html>', encoding='utf8')


if __name__ == '__main__':
    main()

