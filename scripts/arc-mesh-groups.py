# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline checks of synthetic packed outputs and optional QA dispatch logs.

No GPU data is read. Reproduce only the arithmetic being investigated.
Never infer a per-lane header or a visibility entry from XYZ or the packing exponent.
"""
import argparse
import csv
import datetime
import html
import json
import re
from collections import Counter
from pathlib import Path

MASK = (1 << 32) - 1
PROGRAMS = {"3a087a87f2a2ad3c", "8f690b0f5dbbce02", "f9fd1dbc92f328cf", "55157e536826fe12"}


def decode(header):
    return 1 + (header & 127), 1 + ((header >> 7) & 127)


def counts(k, group, total, v, p):
    """Check bounds before subtraction. Only model k>0 in this function."""
    if not (1 <= k <= 7 and 0 <= group < 65535 and 0 <= total < 1 << 17):
        raise ValueError("packed case outside the audited domain")
    base = group << k
    n = (min(base + (1 << k), total) - base) & MASK
    rv, rp = (n * v) & MASK, (n * p) & MASK
    valid = base < total and 1 <= rv <= 128 and 1 <= rp <= 128
    return base, n, rv, rp, valid


def require(cond, message):
    if not cond:
        raise ValueError(message)


def boundary_checks():
    # Independent reference: build chunks by partition, not by shift/subtract.
    checks = Counter()
    for k in range(1, 8):
        width = 2 ** k
        totals = {0, 1, width - 1, width, width + 1, 2 * width - 1,
                  31, 32, 33, 63, 64, 65, 95, 96, 97, 127, 128, 129, 131071}
        for total in sorted(totals):
            groups, partial = divmod(total, width)
            for group in sorted({0, max(0, groups - 1), groups, groups + 1, groups + 2}):
                if group >= 65535:
                    continue
                expected = width if group < groups else partial if group == groups else 0
                for header in range(1 << 14):
                    v, p = decode(header)
                    b, n, rv, rp, ok = counts(k, group, total, v, p)
                    require(ok == (0 < expected * v <= 128 and 0 < expected * p <= 128), "capacity")
                    if b > total:
                        require(n > 128 and not ok, "underflow")
                        checks["past_total"] += 1
                    elif b == total:
                        require(n == 0 and not ok, "zero")
                        checks["at_total"] += 1
                    else:
                        require((n, rv, rp) == (expected, expected*v, expected*p), "count")
                        checks["full" if n == width else "partial"] += 1
                        if not ok:
                            checks["over_capacity"] += 1
    return dict(checks)


def ownership(bad_block=None, wave=32):
    # 31 visible instances of a four-vertex, two-face template. The second
    # lookup uses a permuted visibility list. Source IDs need not be contiguous.
    # In one block an injected secondary header reports three vertices.
    # Local triangle 0 remains valid for either header.
    n, v0, p0 = 31, 4, 2
    visible = [(i*13 + 5) % n for i in range(n)]
    headers = {item: 3 | (1 << 7) for item in visible}
    if bad_block is not None:
        headers[visible[bad_block]] = 2 | (1 << 7)
    def size(t):
        return decode(headers[visible[min(n-1, t//v0)]])
    # Model a fully participating wave with contiguous flat IDs. A result
    # here is not evidence of the execution mask in a translated program.
    leaders = [counts(5, 0, n, *size(i))[2:4] for i in range(0, 128, wave)]
    vertices = {}
    for t in range(n * v0):
        v1, _ = size(t)
        qv = t // v0
        local = t - v1*qv
        if 0 <= local < v1 and t < leaders[t//wave][0]:
            vertices[t] = (visible[qv], local)
    rows = []
    for t in range(n * p0):
        v1, p1 = size(t)
        qp = t // p0
        local = t - p1 * qp
        tri = (0, 1, 2) if local == 0 else (2, 1, 3)
        if max(tri) >= v1 or not 0 <= local < p1 or t >= leaders[t//wave][1]:
            continue
        for corner in tri:
            target = qp * v1 + corner
            slot = vertices.get(target)
            if slot is None:
                status = "unwritten"
            elif target >= leaders[t//wave][0]:
                status = "past_count"
            elif slot[0] != visible[qp]:
                status = "other_owner"
            elif slot[1] != corner:
                status = "other_corner"
            else:
                status = "ok"
            rows.append([wave, bad_block, t, qp, visible[qp], v1, p1, corner,
                         target, slot[0] if slot else None, leaders[t//wave][0], status])
    return leaders, rows


def dispatches(log):
    before, after, ambiguous, direct = {}, {}, set(), []
    with log.open(encoding="utf-8", errors="replace") as stream:
        for line in stream:
            raw = "Arc visibility arguments after fence " in line
            landed = "Arc args landed " in line
            indirect = "Arc indirect mesh packing " in line
            recorded = indirect or "Arc direct mesh packing " in line
            if not recorded and not ((raw or landed) and "kind=10 " in line):
                continue
            row = dict(re.findall(r'\b(window|list|slot|epoch|stage|stride|args|enabled|words|counted|count|raw|pack_k|groups)=(\[[\d, ]+\]|\S+)', line))
            if recorded:
                # tracing uses Debug for CPU stage names and Display on readback.
                stage = row.get("stage", "")
                if re.fullmatch(r'"[0-9a-f]{16}"', stage):
                    stage = stage[1:-1]
                if stage in PROGRAMS:
                    row["stage"] = stage
                    row["cpu_source"] = "indirect_record" if indirect else "direct_record"
                    direct.append(row)
                continue
            key = tuple(row[f] for f in ("window", "list", "slot"))
            target = before if raw else after
            if key in target:
                ambiguous.add(key)
            target[key] = row
    entries = []
    for key, b in after.items():
        if b.get("stage") not in PROGRAMS:
            continue
        a = before.get(key)
        if (key in ambiguous or not a or a.get("stride") != "12"
                or a.get("count") != "None" or b.get("counted") != "false"
                or b.get("enabled") != "true" or a.get("enabled") != "true"):
            continue
        xyz = [int(i) for i in b["words"].split(",")]
        require(len(xyz) == 3 and xyz == json.loads(a["raw"]), "XYZ samples differ")
        entries.append(["fence", *key, b["stage"], a.get("pack_k", "?"), *xyz])
    for row in direct:
        k = re.fullmatch(r"Some\(([0-7])\)", row.get("pack_k", ""))
        dims = ["", "", ""] if row["cpu_source"] == "indirect_record" else [int(row["groups"]),1,1]
        entries.append([row["cpu_source"], row["window"],row["list"],row["epoch"],
                        row["stage"], k[1] if k else "?", *dims])
    return entries


def write(out, file, fields, rows):
    with (out/file).open("w", newline="", encoding="utf-8") as fp:
        w = csv.writer(fp)
        w.writerow(fields.split())
        w.writerows(rows)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("root", type=Path)
    parser.add_argument("--log", type=Path)
    args = parser.parse_args()
    out = args.root / ("mesh-groups-" + datetime.datetime.now().strftime("%Y%m%d-%H%M%S%f"))
    out.mkdir(parents=True)
    print(out)
    report = []
    links = []
    status = "FALHA"
    try:
        if args.log:
            entries = dispatches(args.log)
            write(out, "dispatches.csv", "evidence window list slot_or_epoch mesh k x y z", entries)
            links.append("dispatches.csv")
            report.append("Os registros da CPU são independentes das leituras após a fence. Não somar as duas populações. Nos indiretos da CPU, XYZ não está disponível. Leituras indiretas exigem correspondência após a fence. Apenas despachos ativos, sem contador, entram nas leituras. O valor ? indica constante desconhecida.")
            groups = Counter((r[0], r[4], r[5], "sem XYZ" if r[0]=="indirect_record" else "vazio" if 0 in r[6:] else "não vazio") for r in entries)
            report.extend(f"{key} = {value}" for key, value in sorted(groups.items()))
            report.append("Registros elegíveis = " + str(len(entries)))
            status = "COLETA" if entries else "SEM AMOSTRA"
        else:
            checks = boundary_checks()
            report.append("Casos sintéticos nos limites de agrupamento. over_capacity é um subconjunto dos grupos completos e parciais.")
            report.append(json.dumps(checks, indent=2))
            rows = []
            for wave in (16, 32, 64):
                for block in (None, 8, 9):
                    leaders, part = ownership(block, wave)
                    counter = Counter(row[-1] for row in part)
                    if block is None:
                        require(counter == {"ok": 186}, "homogeneous")
                    else:
                        require(counter["other_owner"] > 0, "injection missed")
                    if block == 9:
                        require(len(set(leaders)) == 1 and any(r[2] == 36 and r[8] == 54 and r[-1] == "other_owner" for r in part), "equal counts control")
                    rows.extend(part)
                    report.append(f"Onda {wave} · bloco alterado {block} · contagens {leaders} · {dict(counter)}")
            write(out, "corners.csv", "wave changed_block thread qP expected_id V1 P1 local_corner index read_id V_limit result", rows)
            links.append("corners.csv")
            report.append("Modelo de 31 instâncias com IDs permutados. A alteração de V1 em um bloco simula um cabeçalho incoerente. O controle do bloco 9 mantém as contagens dos líderes iguais e troca a autoria no índice 54. O modelo só avalia cantos emitidos com índices locais válidos.")
            status = "APROVADO"
    except Exception as exc:
        report.append(repr(exc))
        raise
    finally:
        body = html.escape("\n".join(report))
        print("\n".join(report))
        nav = " · ".join(f'<a href="{file}">{file}</a>' for file in links)
        (out/"session-review.html").write_text(
            f'<!doctype html><html lang="pt-BR"><meta charset="utf-8"><title>Grupos · {status}</title>'
            '<style>body{font:16px/1.5 Segoe UI;background:#101c2d;color:#e5edf8;margin:4vw}a,h1{color:#8ee2d8}pre{white-space:pre-wrap}</style>'
            f'<h1>Meshlets agrupados · {status}</h1><p>{nav}</p><pre>{body}</pre>'
            '<p>k = 0 indica a variante sem agrupamento. Para k positivo, cada grupo começa em G × 2ᵏ. '
            'Se a base ultrapassa o total, a subtração sem sinal volta a valores altos. '
            'A proteção posterior das contagens inválidas continua presente. '
            'Esta análise não demonstra divergência dos cabeçalhos na cena. '
            'Confrontar os dois cabeçalhos, a lista visível e os cantos do mesmo despacho.</p></html>', encoding="utf-8")


if __name__ == "__main__":
    main()
