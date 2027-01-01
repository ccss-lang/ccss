#!/usr/bin/env python3
"""G3's deciding count: where refined B (one state order per component, per at-rule context, each
@compound keeping its own) can't order Spectrum 2's states, by this relation:

  s1 beats s2 decisively if, in some configuration with both on (variant props at their options
  or unset, other states off), Spectrum 2's winning key path for a property in an at-rule context
  holds s1 and not s2, and its value differs from the best key path holding s2 and not s1 there.
  Refined B rejects a component when that relation has a cycle in one scope (an at-rule context
  and the base with its options, or one @compound).

Reads tools/s2-port.py's <out>-decisive.json (with --states), the earlier recount's pairs.json
(tools/state-pairs.py) for the 59 pairs and their (a)/(b) verdicts, and the packages under
--corpora; (b) is state-pairs.py's EXCLUSIONS, rechecked. Writes rows.tsv/rows.json (one row
per scope, winner, loser, property and the two key paths, with the number of configurations and
one of them), cycles.md, fates.tsv (each of the 59 pairs: what became of it) and summary.md/json.
Run with python3 -I."""
import argparse
import collections
import importlib.util
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.dont_write_bytecode = True   # loading state-pairs.py must leave no __pycache__ beside the tools


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


sp = load('state_pairs', 'state-pairs.py')

MAIN = 'base and options'


def ctx_text(ctx):
    return ' '.join(a if o == 'true' else f'{a}={o}' for a, o in ctx) or '(base)'


def cycles(edges):
    """Simple cycles of a small directed graph, each once (from its least node)."""
    nodes = sorted({x for e in edges for x in e})
    succ = collections.defaultdict(set)
    for a, b in edges:
        succ[a].add(b)
    out = []

    def dfs(start, node, path, seen):
        for n in sorted(succ[node]):
            if n == start:
                out.append(list(path))
            elif n > start and n not in seen:
                seen.add(n)
                path.append(n)
                dfs(start, n, path, seen)
                path.pop()
                seen.discard(n)
    for s in nodes:
        dfs(s, s, [s], {s})
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('--decisive', required=True, help="tools/s2-port.py's <out>-decisive.json")
    ap.add_argument('--pairs', required=True, help="tools/state-pairs.py's pairs.json (the 59 pairs)")
    ap.add_argument('--corpora', required=True)
    ap.add_argument('--out', required=True)
    a = ap.parse_args()

    d = json.load(open(a.decisive))
    old = json.load(open(a.pairs))
    src = sp.Sources(a.corpora)
    for e in sp.EXCLUSIONS.values():
        e['where'] = [src.check(c) for c in e['cites']]
    finder = sp.Finder(a.corpora, d['styles'])

    rows = d['rows']
    by_comp = collections.defaultdict(list)
    for r in rows:
        by_comp[r['component']].append({'classes': [r['w_class'], r['b_class']], 'key': r['key'],
                                         'hi_ctx': r['w_ctx'], 'lo_ctx': r['b_ctx'], 'lo_at': None})
    calls = {c: finder.pick_call(c, rs) for c, rs in by_comp.items()}
    for r in rows:
        call, found_by = calls[r['component']]
        r['style'] = f'{call[0]}:{call[1]}' if call else '?'
        r['excluded by (b)'] = (r['component'],) + tuple(sorted((r['winner'], r['loser']))) in sp.EXCLUSIONS
        for side, ctx in (('w_src', r['w_ctx']), ('b_src', r['b_ctx'])):
            r[side] = finder.side(r['component'], call, ctx, r['key'])[1] if call else []

    def graph(keep):
        g = collections.defaultdict(set)
        for r in rows:
            if keep(r) and not r['scope'].startswith('not a state order'):
                g[(r['component'], tuple(r['at']), r['scope'])].add((r['winner'], r['loser']))
        return g

    def findings(g):
        two, longer = [], []
        for scope, edges in sorted(g.items()):
            for c in cycles(edges):
                (two if len(c) == 2 else longer).append((scope, c))
        comps = sorted({s[0] for s, _ in two + longer})
        return two, longer, comps

    g_all, g_b = graph(lambda r: True), graph(lambda r: not r['excluded by (b)'])
    two_all, long_all, comps_all = findings(g_all)
    two_b, long_b, comps_b = findings(g_b)

    # each of the 59 pairs: what became of it
    fifty = collections.OrderedDict()
    for r in old:
        fifty.setdefault((r['component'], tuple(sorted(r['states'].split(' / ')))),
                         {'(a)': r['pair (a)'], '(b)': r['pair (b)']})
    dirs = collections.defaultdict(lambda: collections.defaultdict(set))   # pair -> (at, scope) -> winners
    for r in rows:
        if not r['scope'].startswith('not a state order'):
            dirs[(r['component'], tuple(sorted((r['winner'], r['loser']))))][(tuple(r['at']), r['scope'])].add(r['winner'])
    fates = []
    for (comp, pair), v in fifty.items():
        dd = dirs.get((comp, pair), {})
        in_one = [s for s, w in dd.items() if len(w) == 2]
        winners = {w for ws in dd.values() for w in ws}
        if (comp,) + pair in sp.EXCLUSIONS:
            fate = 'excluded by (b)'
        elif in_one:
            fate = 'both ways in one scope: ' + '; '.join(f"{' '.join(at) or 'no at-rule'}, {sc}" for at, sc in in_one)
        elif len(winners) == 2:
            fate = 'both ways, but in different scopes: ' + '; '.join(
                f"{' '.join(at) or 'no at-rule'}, {sc}: {'/'.join(sorted(w))} wins" for (at, sc), w in dd.items())
        elif winners:
            fate = f"one way only: {next(iter(winners))} wins (" + '; '.join(
                f"{' '.join(at) or 'no at-rule'}, {sc}" for (at, sc) in dd) + ')'
        else:
            fate = 'neither way decisive (a third key path decides, or the values are equal)'
        fates.append({'component': comp, 'states': ' / '.join(pair), 'old (a)': v['(a)'], 'old (b)': v['(b)'],
                      'fate': fate})
    new_pairs = sorted({(s[0], tuple(sorted(c))) for s, c in two_b} - set(fifty))

    def count(found):
        pairs = sorted({(s[0], tuple(sorted(c))) for s, c in found})
        comps = collections.Counter(c for c, _ in pairs)
        return {'pairs': len(pairs), 'components': len(comps), 'by component': dict(sorted(comps.items()))}
    summary = {
        'from the earlier recount': {
            'ranked both ways': len(fifty),
            'after (a)': sum(1 for v in fifty.values() if v['(a)']),
            'after (a)+(b)': sum(1 for v in fifty.values() if v['(a)'] and v['(b)'])},
        'decisive both ways in one scope (all)': count(two_all),
        'decisive both ways in one scope, after (b)': count(two_b),
        'components refined B rejects, after (b)': comps_b,
        'cycles longer than two, after (b)': [
            {'component': s[0], 'at': list(s[1]), 'scope': s[2], 'cycle': c} for s, c in long_b],
        'pairs in two-cycles that were not among the 59': [list(p) for p in new_pairs],
        'fates of the 59': dict(collections.Counter(f['fate'].split(':')[0] for f in fates)),
        'rows': len(rows),
        'rows not a state order (a @compound on one side, or two)': sum(
            1 for r in rows if r['scope'].startswith('not a state order')),
        'rows with both key paths found in source': sum(1 for r in rows if r['w_src'] and r['b_src']),
    }

    os.makedirs(a.out, exist_ok=True)
    cols = ['component', 'style', 'at', 'scope', 'winner', 'loser', 'property', 'selector', 'w_ctx', 'w_value', 'w_src',
            'b_ctx', 'b_value', 'b_src', 'configurations', 'example', 'excluded by (b)', 'w_class', 'b_class']

    def cell(r, c):
        v = r.get(c)
        if c == 'property':
            v = r['key']['property']
        elif c == 'selector':
            v = (r['key']['suffix'] or '') + ''.join('.' + x for x in r['key']['need'])
        elif c in ('w_ctx', 'b_ctx'):
            v = ctx_text(v)
        elif c == 'at':
            v = ' '.join(v)
        elif c in ('w_src', 'b_src'):
            v = ' | '.join(f"{r['style'].split(':')[0]}:{l} {p}: {t}" for l, p, t in v)
        elif c == 'example':
            v = ctx_text(sorted(v.items()))
        return str(v).replace('\t', ' ').replace('\n', ' ')
    with open(os.path.join(a.out, 'rows.tsv'), 'w') as f:
        f.write('\t'.join(cols) + '\n')
        for r in rows:
            f.write('\t'.join(cell(r, c) for c in cols) + '\n')
    json.dump(rows, open(os.path.join(a.out, 'rows.json'), 'w'), indent=1)
    with open(os.path.join(a.out, 'fates.tsv'), 'w') as f:
        f.write('component\tstates\told (a)\told (b)\tfate\n')
        for x in fates:
            f.write(f"{x['component']}\t{x['states']}\t{x['old (a)']}\t{x['old (b)']}\t{x['fate']}\n")
    json.dump(summary, open(os.path.join(a.out, 'summary.json'), 'w'), indent=1)

    with open(os.path.join(a.out, 'cycles.md'), 'w') as f:
        f.write(f'# Cycles in the decisive relation, Spectrum 2 {d["s2_version"]}\n\n'
                'A scope: an at-rule context, and the base with its options or one @compound. An edge s1 > s2: '
                'in some configuration with both on, Spectrum 2\'s winning key path holds s1 and not s2, and its '
                'value differs from the best rival key path holding s2 and not s1 (most variant-specific, then '
                'the later layer). Each row: the property, the winner\'s and the rival\'s key paths with their '
                'source lines, the number of configurations and one of them.\n')
        for title, found in (('Two-cycles (both ways), after (b)', two_b), ('Longer cycles, after (b)', long_b),
                             ('Removed by (b)', [x for x in two_all if x not in two_b])):
            f.write(f'\n## {title}: {len(found)}\n')
            for (comp, at, scope), cyc in found:
                f.write(f"\n### {comp}: {' > '.join(cyc)} > {cyc[0]} ({' '.join(at) or 'no at-rule'}, {scope})\n")
                for i, s1 in enumerate(cyc):
                    s2 = cyc[(i + 1) % len(cyc)]
                    f.write(f'\n{s1} over {s2}:\n\n')
                    for r in rows:
                        if (r['component'], tuple(r['at']), r['scope'], r['winner'], r['loser']) == (comp, at, scope, s1, s2):
                            f.write(f"- {r['key']['property']}{cell(r, 'selector') and ' ' + cell(r, 'selector')}: "
                                    f"{ctx_text(r['w_ctx'])} = {r['w_value']} over {ctx_text(r['b_ctx'])} = {r['b_value']} "
                                    f"({r['configurations']} configurations, e.g. {cell(r, 'example')})\n"
                                    f"  - winner: {cell(r, 'w_src')}\n  - rival: {cell(r, 'b_src')}\n")
    with open(os.path.join(a.out, 'summary.md'), 'w') as f:
        e = summary['from the earlier recount']
        f.write(f"earlier: ranked both ways {e['ranked both ways']}; after (a) {e['after (a)']}; "
                f"after (a)+(b) {e['after (a)+(b)']}\n")
        for k in ('decisive both ways in one scope (all)', 'decisive both ways in one scope, after (b)'):
            c = summary[k]
            f.write(f"{k}: {c['pairs']} pairs in {c['components']} components: "
                    + ', '.join(f'{n} ({v})' for n, v in c['by component'].items()) + '\n')
        f.write(f"components refined B rejects, after (b): {len(comps_b)}: {', '.join(comps_b)}\n")
        f.write(f"cycles longer than two, after (b): {len(long_b)}\n" + ''.join(
            f"- {x['component']} ({' '.join(x['at']) or 'no at-rule'}, {x['scope']}): {' > '.join(x['cycle'])}\n"
            for x in summary['cycles longer than two, after (b)']))
        f.write(f"pairs in two-cycles not among the 59: {summary['pairs in two-cycles that were not among the 59']}\n")
        f.write(f"fates of the 59: {summary['fates of the 59']}\n")
        f.write(f"rows {summary['rows']}; not a state order {summary['rows not a state order (a @compound on one side, or two)']}; "
                f"both key paths found in source {summary['rows with both key paths found in source']}\n")
    print(open(os.path.join(a.out, 'summary.md')).read())


if __name__ == '__main__':
    sys.exit(main())
