#!/usr/bin/env python3
"""State cases drawn beside the sheet they were ported from: which compiler draws what the original
draws. For guard G3's A/B cases, where its two candidate rules draw differently: a state block in a
variant option against another state's block in the base, both states on. (A) lets the option's
block win, as the layers do; (B) ranks the states by one order per component, read from the order
its blocks are written in.

Each case is drawn at rest, in each state alone and in both, in headless Chrome: once with the
original sheets and the original classes, and once per compiler with its dev build of the ccss port
and the port's classes. States are forced as tools/cascade-check.py forces them (`:active` ->
`[data-force-active]`, in every sheet alike). Each custom property some sheet declares gets one
filler value, the same in every drawing, so two drawings computing one value took it from the same
declaration; one no sheet declares outside @media/@supports/@container (a hook such as
`--mod-picker-background-color`, or `--highcontrast-...` declared under forced-colors) stays
undefined, so a `var()` falls back as it does on a page.

usage: python3 -I tools/state-cases.py --cases <json> --src <ccss port> --original <css> [...]
           --ccss <label>=<binary> [...] --out <dir> [--chrome google-chrome]
cases: [{"name": ..., "original": [classes], "ccss": [classes], "states": [":active", ":disabled"],
         "props": [...], "tag": "button"}]
"""
import argparse, datetime, importlib.util, itertools, json, os, platform, shutil, sys

HERE = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location('cascade_check', os.path.join(HERE, 'cascade-check.py'))
cc = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(cc)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--cases', required=True)
    ap.add_argument('--src', required=True)
    ap.add_argument('--original', nargs='+', required=True)
    ap.add_argument('--ccss', nargs='+', required=True, help='label=binary, one per compiler')
    ap.add_argument('--out', required=True)
    ap.add_argument('--chrome', default='google-chrome')
    a = ap.parse_args()
    out = os.path.abspath(a.out)
    shutil.rmtree(out, ignore_errors=True)
    os.makedirs(out)
    cases = json.load(open(a.cases))

    drawings = {'original': cc.forced([(p, open(p).read()) for p in a.original])}
    meta = {'date': datetime.datetime.now().astimezone().isoformat(timespec='seconds'), 'machine': platform.node(),
            'chrome': cc.sh([a.chrome, '--version']).strip(), 'original': a.original, 'src': os.path.abspath(a.src),
            'ccss': {}}
    for spec in a.ccss:
        label, binary = spec.split('=', 1)
        binary = os.path.abspath(binary)
        meta['ccss'][label] = {'binary': binary, 'sha256': cc.sh(['sha256sum', binary]).split()[0]}
        files = cc.build(binary, a.src, os.path.join(out, label), dev=True)
        drawings[label] = cc.forced(cc.css_files(os.path.join(out, label), files))
    # one filler per custom property, from every sheet's uses, so each drawing fills alike
    uses = cc.declared_uses([s for sheets in drawings.values() for s in sheets])

    def elements(which):
        els = []
        for c in cases:
            for n in range(len(c['states']) + 1):
                for on in itertools.combinations(c['states'], n):
                    els.append({'key': f"{c['name']} {' '.join(on) or 'at rest'}", 'tag': c.get('tag', 'div'),
                                'classes': c[which], 'attrs': [[f'data-force-{s[1:]}', ''] for s in on],
                                'props': c['props']})
        return els

    got = {label: cc.render(a.chrome, out, f'cases-{label}', sheets,
                            {'uses': uses, 'elements': elements('original' if label == 'original' else 'ccss')})
           for label, sheets in drawings.items()}
    labels = [l for l in drawings if l != 'original']
    rows = []
    print(f"state-cases {meta['date']} {meta['machine']}, {meta['chrome']}; "
          + ', '.join(f"{l} {m['sha256'][:12]}" for l, m in meta['ccss'].items()))
    for key in got['original']:
        for p in got['original'][key]:
            o = got['original'][key][p]
            vals = {l: got[l][key][p] for l in labels}
            row = {'element': key, 'property': p, 'original': o, **vals,
                   'match': [l for l in labels if cc.norm(vals[l]) == cc.norm(o)]}
            rows.append(row)
            mark = ', '.join(f"{l} {'=' if l in row['match'] else '!='}" for l in labels)
            print(f"  {key:60} {p:40} original {o:28} {mark}"
                  + ''.join(f"  [{l}: {vals[l]}]" for l in labels if l not in row['match']))
    json.dump({'meta': meta, 'cases': cases, 'rows': rows}, open(os.path.join(out, 'report.json'), 'w'), indent=1)
    print(f'  raw results: {out}/report.json')


if __name__ == '__main__':
    main()
