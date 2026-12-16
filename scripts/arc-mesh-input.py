# SPDX-License-Identifier: GPL-3.0-or-later
"""Join optional Arc MS inputs with completed, uncounted indirect dispatches."""
import argparse
import collections
import csv
import datetime
import html
import json
import re
import runpy
from pathlib import Path

groups = runpy.run_path(str(Path(__file__).with_name("arc-mesh-groups.py")))
FIELDS = "window list slot stage k x y z flags records size_pairs items block groups_needed result".split()


def collect(path):
    # Apply the same clock/list/slot, count, stride, XYZ and duplicate checks as before.
    fence = {tuple(row[1:4]): row[4:] for row in groups["dispatches"](path) if row[0] == "fence"}
    records = collections.defaultdict(list)
    with path.open(encoding="utf-8", errors="replace") as stream:
        for line in stream:
            if "Arc mesh inputs after fence " not in line:
                continue
            row = dict(re.findall(r'\b(window|list|slot|stage|k|flags|records|sizes|items|block)=(\[[^\]]*\]|\S+)', line))
            if all(x in row for x in FIELDS[:3]):
                records[tuple(row[x] for x in FIELDS[:3])].append(row)
    return records, fence


def option(raw):
    if raw == "None":
        return None
    m = re.fullmatch(r"Some\((\d+)\)", raw)
    if not m:
        raise ValueError("campo incompleto")
    return int(m[1])


def classify(x, y, z, k, flags, n, pairs, items, block):
    if not (x and y and z):
        return "", "sem grupos"
    if y != 1 or z != 1 or x > 65535:
        return "", "grade fora do modelo"
    if not (1 <= k <= 7 and 0 <= flags <= 3):
        raise ValueError("rota inválida")
    if (items is None) != (block is None) or (flags != 3 and items is not None):
        raise ValueError("total incompatível com a rota")
    if items is not None and not (0 <= items < 131072 and 0 <= block < 32768):
        raise ValueError("palavra de visibilidade inválida")
    if n is not None and not (0 <= n < 131072 and len(pairs) <= min(n, 6)):
        raise ValueError("cabeçalho inválido")
    if any(len(p) != 2 or any(not 1 <= q <= 128 for q in p) for p in pairs):
        raise ValueError("contagem inválida")
    tags = []
    if n is None:
        tags.append("sem cabeçalho")
    elif not n:
        tags.append("N zero")
    elif len(set(map(tuple, pairs))) > 1:
        tags.append("tamanhos distintos na amostra")
    needed = ""
    if flags != 3:
        tags.append("rota sem T")
    elif items is None:
        tags.append("T indisponível")
    else:
        needed = (items + (1 << k) - 1) >> k
        if block == 32767:
            tags.append("sentinela de lista")
        if x > needed:
            base = (x - 1) << k
            tags.append("última base acima de T" if base > items else "última base igual a T")
        elif x < needed:
            tags.append("X abaixo do modelo")
        else:
            tags.append("X compatível com T")
        if items and pairs:
            if any(not groups["counts"](k, 0, items, *p)[-1] for p in pairs):
                tags.append("capacidade potencial acima de 128")
    return needed, " · ".join(tags)


def audit(path):
    inputs, fence = collect(path)
    rejects = collections.Counter()
    result = []
    for key, entries in inputs.items():
        if len(entries) != 1 or key not in fence:
            rejects["sem par único"] += 1
            continue
        stage, exponent, x, y, z = fence[key]
        r = entries[0]
        if r.get("stage", "").strip('"') != stage or r.get("k") != exponent:
            rejects["programa ou expoente divergente"] += 1
            continue
        try:
            k, flags = int(exponent), int(r["flags"])
            n, items, block = (option(r[name]) for name in ("records", "items", "block"))
            pairs = json.loads(r["sizes"].replace("(", "[").replace(")", "]"))
            needed, verdict = classify(x, y, z, k, flags, n, pairs, items, block)
        except (ValueError, KeyError, TypeError):
            rejects["campos inconsistentes"] += 1
            continue
        result.append([*key, stage, k, x, y, z, flags, n, pairs, items, block, needed, verdict])
    return result, dict(rejects), sum(r[1] in set("1234567") for r in fence.values())


def main():
    p = argparse.ArgumentParser()
    p.add_argument("session", type=Path)
    args = p.parse_args()
    out = args.session / ("mesh-input-" + datetime.datetime.now().strftime("%Y%m%d-%H%M%S%f"))
    out.mkdir()
    print(out)
    body = ""
    try:
        rows, rejects, count = audit(args.session / "core.log")
        active = [r for r in rows if all(r[5:8])]
        totals = sum(r[11] is not None for r in active)
        both = sum(r[11] is not None and r[9] is not None for r in active)
        summary = dict(joined=len(rows), active=len(active), with_total=totals,
                       with_both=both, fence_packed=count, rejected=rejects,
                       verdicts=dict(collections.Counter(r[-1] for r in rows)))
        print(json.dumps(summary, ensure_ascii=False))
        (out / "summary.json").write_text(json.dumps(summary, indent=2, ensure_ascii=False), encoding="utf8")
        with (out / "dispatch.csv").open("w", encoding="utf-8-sig", newline="") as fp:
            w = csv.writer(fp)
            w.writerow(FIELDS)
            w.writerows(rows)
        body = (f"<p>{count} leituras de argumentos agrupados. {len(rows)} pares únicos, {len(active)} ativos, "
                f"{totals} com total T e {both} com T e cabeçalho. Exclusões {html.escape(str(rejects))}.</p>"
                '<p><a href="dispatch.csv">Todos os registros</a> · <a href="summary.json">Resumo</a></p>')
        if not active:
            body += "<p>Sem par ativo para avaliar as entradas. A ausência de dados é inconclusiva.</p>"
        body += "<table><tr><th>Janela<th>Lista<th>Slot<th>MS<th>k<th>X<th>Y<th>Z<th>Rota<th>N<th>V/P<th>T<th>Bloco<th>⌈T/2ᵏ⌉<th>Leitura</tr>"
        for row in rows:
            body += "<tr>" + "".join("<td>" + html.escape(str(v) if v is not None else "—") + "</td>" for v in row) + "</tr>"
        body += "</table>"
    except Exception as exc:
        body += "<p>Falha " + html.escape(repr(exc)) + "</p>"
        raise
    finally:
        (out / "session-review.html").write_text(
            '<!doctype html><html lang="pt-BR"><meta charset="utf-8"><title>Entradas de meshlets</title>'
            '<style>body{margin:3%;font:16px/1.55 system-ui;background:#102030;color:#dfebf5}a,h1,th{color:#72dbcb}'
            'td,th{font-size:14px;padding:6px;border-bottom:1px solid #567}table{border-collapse:collapse}</style>'
            '<h1>Entradas de meshlets agrupados</h1>' + body +
            '<p>Amostra anterior ao despacho, lida após a conclusão da fila. N é o campo de 17 bits do cabeçalho. '
            'V/P lista no máximo seis pares de contagens do início da vista. A rota 3 consulta T. A comparação com X '
            'supõe uma grade unidimensional. Os valores descrevem os recursos disponíveis para a execução. '
            'Faltam os índices escolhidos por cada thread para provar uma troca de objeto. '
            'As janelas indicam o momento de gravação da lista. A instrumentação interfere no tempo de quadro.</p></html>', encoding="utf8")


if __name__ == "__main__":
    main()
