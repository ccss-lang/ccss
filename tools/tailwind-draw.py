#!/usr/bin/env python3
"""Does a Tailwind port (tools/tailwind-port.mjs) draw what Tailwind draws? In headless Chrome,
each class list alone, as Tailwind's utilities on one page and as its ccss class's production
string (over the shared sheet) on another: every property the list sets, compared.

Each list is drawn at rest, in each state its rules name (pseudo-classes forced as attributes, as
cascade-check.py does; an attribute state such as `[data-state="checked"]` set; `group-*` states
on a `.group` parent), under a `.dark` parent alone and with each state, and with `dir="rtl"` where
it names one, at four window widths. Its parent is a 400 px box that is also a size container.
`@media (hover: hover)` is read as true on both pages, since headless Chrome has no hover pointer.
A list's nested rules (a child or descendant of it) aren't drawn; the run counts them.

usage: python3 -I tools/tailwind-draw.py --port <tailwind-port's --out> --ccss <bin> --out <dir>
           [--chrome google-chrome]
Exits 1 when any (list, case, width, property) differs, a custom property spelled apart aside.
"""
import argparse, collections, datetime, html, importlib.util, json, os, platform, re, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location('cascade_check', os.path.join(HERE, 'cascade-check.py'))
cc = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(cc)

WIDTHS = ['375,800', '800,900', '1100,900', '1600,900']

PAGE = '''<!doctype html><html><head><meta charset="utf-8">%SHEETS%</head><body>
<div id="root"></div><pre id="out"></pre><script>
const SPEC = %SPEC%;
const root = document.getElementById('root');
const made = SPEC.map(e => {
  const host = document.createElement('div');
  host.style.cssText = 'position:relative;contain:strict;width:400px;height:300px;container-type:size';
  if (e.host) host.className = e.host;
  for (const [k, v] of e.hostAttrs) host.setAttribute(k, v);
  const el = document.createElement('div');
  el.className = e.classes;
  for (const [k, v] of e.attrs) el.setAttribute(k, v);
  host.appendChild(el);
  root.appendChild(host);
  return [e, el];
});
const res = {};
for (const [e, el] of made) {
  const cs = getComputedStyle(el), r = {};
  for (const p of e.props) r[p] = cs.getPropertyValue(p).trim();
  res[e.key] = r;
}
document.getElementById('out').textContent = JSON.stringify(res);
</script></body></html>'''


def prep(css):
    # An escaped colon in a class name (Tailwind's `.hover\:bg-x`) is written `\3a ` first, which
    # CSS reads the same, so forcing states can't take it for a pseudo-class.
    css = css.replace('\\:', '\\3a ')
    return cc.force(re.sub(r'@media\s*\(\s*hover\s*:\s*hover\s*\)', '@media all', css))


def render(chrome, out, name, sheets, spec, size):
    page = PAGE.replace('%SHEETS%', ''.join(f'<style>{css}</style>' for css in sheets))
    page = page.replace('%SPEC%', json.dumps(spec).replace('</', '<\\/'))
    path = os.path.join(out, name + '.html')
    open(path, 'w').write(page)
    dom = subprocess.run([chrome, '--headless=new', '--disable-gpu', '--no-sandbox', f'--window-size={size}',
                          f'--user-data-dir={os.path.join(out, "chrome-profile")}', '--dump-dom',
                          'file://' + os.path.abspath(path)], capture_output=True, text=True, timeout=900).stdout
    m = re.search(r'<pre id="out">(.*?)</pre>', dom, re.S)
    if not m or not m.group(1).strip():
        sys.exit(f'{name}: the page produced no result ({path})')
    res = json.loads(html.unescape(m.group(1)))
    json.dump(res, open(os.path.join(out, name + '.json'), 'w'))
    return res


STATE = re.compile(r':(' + '|'.join(sorted(cc.FORCED + list(cc.OPPOSITE), key=len, reverse=True)) + r')(?![\w(-])')
ATTR = re.compile(r'\[([\w-]+)(?:="([^"]*)")?\]')


def cases(states):
    """(name, host classes, host attributes, element attributes) to draw a list in."""
    own, group, attrs = set(), set(), set()
    rtl = False
    for s in states:
        for m in re.finditer(r':is\(:where\(\.group\)((?::[\w-]+)+) \*\)', s):
            group.update(STATE.findall(m[1]))
        s2 = re.sub(r':is\(:where\(\.group\)[^)]*\*\)', '', s)
        own.update(STATE.findall(s2))
        attrs.update((a, v or '') for a, v in ATTR.findall(s2) if a != 'dir')
        rtl |= 'rtl' in s
    one = [('rest', '', [], [])]
    for st in sorted(own):
        name = cc.OPPOSITE.get(st, st)
        one.append((f':{st}', '', [], [(f'data-force-{name}', '')]))
    for a, v in sorted(attrs):
        one.append((f'[{a}]', '', [], [(a, v)]))
    for st in sorted(group):
        one.append((f'group:{st}', 'group', [(f'data-force-{cc.OPPOSITE.get(st, st)}', '')], []))
    out = list(one)
    if any('.dark' in s for s in states):
        out += [(f'dark {n}', ('dark ' + h).strip(), ha, ea) for n, h, ha, ea in one]
    if rtl:
        out.append(('rtl', '', [('dir', 'rtl')], []))
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--port', required=True)
    ap.add_argument('--ccss', required=True)
    ap.add_argument('--out', required=True)
    ap.add_argument('--chrome', default='google-chrome')
    a = ap.parse_args()
    port = os.path.abspath(a.port)
    out = os.path.abspath(a.out)
    os.makedirs(out, exist_ok=True)
    src = os.path.join(port, 'port', 'src')
    prod = os.path.join(port, 'port', 'prod')
    files = cc.build(os.path.abspath(a.ccss), src, prod, dev=False)
    by_class = {}
    for f in files:
        ts = open(os.path.join(prod, f[:-len('.ccss')]) + '.ts').read()
        by_class.update(dict(re.findall(r'export const (\w+)Styles\s*=\s*"([^"]*)"', ts)))
    lists = json.load(open(os.path.join(port, 'lists.json')))
    tw_sheets = [prep(open(os.path.join(port, 'tailwind.css')).read())]
    cc_sheets = [prep(open(os.path.join(port, 'shared.css')).read()), prep(cc.bundled(cc.css_files(prod, files)))]
    tw_spec, cc_spec = [], []
    for name, l in lists.items():
        for case, host, hattrs, eattrs in cases(l['states']):
            key = f'{name}|{case}'
            common = {'key': key, 'host': host, 'hostAttrs': hattrs, 'attrs': eattrs, 'props': l['props']}
            tw_spec.append({**common, 'classes': ' '.join(l['tokens'])})
            cc_spec.append({**common, 'classes': by_class[name]})
    differ = []
    for size in WIDTHS:
        t = render(a.chrome, out, f'tailwind-{size.replace(",", "x")}', tw_sheets, tw_spec, size)
        c = render(a.chrome, out, f'ccss-{size.replace(",", "x")}', cc_sheets, cc_spec, size)
        for e in tw_spec:
            for p in e['props']:
                if t[e['key']].get(p) != c[e['key']].get(p):
                    differ.append({'width': size, 'key': e['key'], 'prop': p, 'tailwind': t[e['key']].get(p),
                                   'ccss': c[e['key']].get(p), 'tokens': lists[e['key'].split('|')[0]]['tokens']})
    meta = {'date': datetime.datetime.now().astimezone().isoformat(timespec='seconds'), 'machine': platform.node(),
            'chrome': cc.sh([a.chrome, '--version']).strip(), 'ccss_sha256': cc.sh(['sha256sum', os.path.abspath(a.ccss)]).split()[0],
            'commit': subprocess.run(['git', 'describe', '--always', '--dirty'], capture_output=True, text=True, cwd=HERE).stdout.strip()}
    pairs = sum(len(e['props']) for e in tw_spec) * len(WIDTHS)
    # A custom property computes to its value as written, so one ccss minified (`.2s` for
    # `200ms`, `#0000001a` for `rgb(0 0 0 / 0.1)`) reads as different text with the same meaning;
    # what it draws is in the properties that read it, which are compared too.
    spelled = [d for d in differ if d['prop'].startswith('--')]
    differ = [d for d in differ if not d['prop'].startswith('--')]
    lists_differing = sorted({d['key'].split('|')[0] for d in differ})
    json.dump({'meta': meta, 'elements': len(tw_spec), 'pairs': pairs, 'differ': differ, 'custom_properties_spelled_apart': spelled,
               'nested_not_drawn': sorted(n for n, l in lists.items() if l['nested'])},
              open(os.path.join(out, 'report.json'), 'w'), indent=1)
    print(f"tailwind-draw {meta['date']} {meta['machine']}, {meta['chrome']}, harness at {meta['commit']}, ccss {meta['ccss_sha256'][:12]}")
    print(f"{len(lists)} lists, {len(tw_spec)} elements (list x case), {len(WIDTHS)} widths: {pairs:,} (element, width, property) pairs")
    print(f"lists with nested rules, not drawn there: {sum(l['nested'] for l in lists.values())}")
    print(f"custom properties written apart (the same value spelled two ways, not drawn): {len(spelled)} pairs,"
          f" {sorted(collections.Counter(d['prop'] for d in spelled))}")
    print(f"drawn properties that differ: {len(differ)} pairs, in {len(lists_differing)} lists")
    by = collections.Counter(d['prop'] for d in differ)
    if differ:
        print('  by property:', by.most_common(12))
        for d in differ[:12]:
            print(f"  {d['width']} {d['key']} {d['prop']}: tailwind {d['tailwind']!r}, ccss {d['ccss']!r}  ({' '.join(d['tokens'])[:100]})")
    sys.exit(1 if differ else 0)


if __name__ == '__main__':
    main()
