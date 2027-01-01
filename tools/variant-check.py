#!/usr/bin/env python3
"""A prototype measurement, not a check: what CCSS's variants cost in bytes and time, and what a
lint of @inject would win back. The question it answers: whether variants make the output bigger,
if only by their function calls.

JS rows: every generated TS module of the dev build bundled by esbuild (--bundle --minify, ESM)
with the real runtime (packages/runtime/src/index.ts), each *Styles export used once; gzip -9.
  as emitted       each resolver `(p, ...e) => createResolver(_x)(p, ...e)`, as the compiler
                   writes it: every call makes the resolver again
  created once     `/* @__PURE__ */ createResolver(_x)`: one resolver per component, made at load
  derived names    `derive("button", base, exceptions)`: the runtime builds `button--size-sm`
                   from the props, so only options that are not exactly that name are listed (a
                   prototype runtime, DERIVE below; the props typed as the compiler types them)
  data attributes  no resolver and no runtime: each component is one class string, each variant
                   an attribute the app sets (data-size="sm"); the variant rules' selectors become
                   `.button[data-size="sm"]` and an option's composed classes are copied under it
CSS rows: the dev build as it is, with variants as attributes, and with @inject linted at two
levels (size-check.py without_inject: 'dead' drops variables no theme sets; 'dead+fixed' also
writes in place those that never vary).
Call sites: each resolver call in the app (--app); bytes of its arguments each way, minified,
counted by hand-rule (an estimate: the app is not rebuilt).
Time: ns per call in node, median of 9 runs of 200,000 calls, each way, on the components with
variants and the props the app passes most.

usage: python3 -I tools/variant-check.py --ccss <bin> --src <dir> --out <dir> --esbuild <bin>
           --runtime packages/runtime/src/index.ts [--app <app source dir>]
"""
import argparse, collections, datetime, importlib.util, json, os, platform, re, shutil, statistics
import subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location('size_check', os.path.join(HERE, 'size-check.py'))
sc = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(sc)
cc = sc.cc

RESOLVER = re.compile(r'export const (\w+)Styles = \(props\?: (\w+), \.\.\.extras: ClassValue\[\]\) => '
                      r'createResolver\((_\w+)\)\(props, \.\.\.extras\);')
DEF = re.compile(r'export const (_\w+) = (\{.*?\n\});\n', re.S)


def kebab(s):
    return re.sub(r'([a-z0-9])([A-Z])', r'\1-\2', s).lower()


def parse_def(text):
    """The `_x = {...}` object literal the compiler writes, as a dict (it is JSON but for quotes)."""
    j = re.sub(r'(?m)^(\s*)(\w+):', r'\1"\2":', text)
    j = re.sub(r',(\s*[}\]])', r'\1', j)
    return json.loads(j)


def modules(dev, files):
    return {f: open(os.path.join(dev, f[:-len('.ccss')]) + '.ts').read() for f in files}


def as_emitted(ts):
    return ts


def created_once(ts):
    return RESOLVER.sub(lambda m: f'export const {m.group(1)}Styles = /* @__PURE__ */ '
                                  f'createResolver<{m.group(2)}>({m.group(3)});', ts)


def data_attrs(ts, info):
    """Each resolver replaced by its component's class string; records what the CSS must change."""
    defs = {m.group(1): parse_def(m.group(2)) for m in DEF.finditer(ts)}
    def sub(m):
        d = defs[m.group(3)]
        opts = [(v, o, s) for v, os_ in d.get('variants', {}).items() for o, s in os_.items()]
        if d.get('compound'):
            sys.exit('compound variants are not handled')
        name = opts[0][2].split()[-1].split('--')[0] if opts else ''
        base = d.get('base') or name
        if not base.split() or base.split()[-1] != name:
            base = (base + ' ' + name).strip()
        for v, o, s in opts:
            info.append({'class': s.split()[-1], 'composed': s.split()[:-1],
                         'attr': f'{name}[data-{kebab(v)}="{o}"]'})
        return f'export const {m.group(1)}Styles = "{base}";'
    out = RESOLVER.sub(sub, ts)
    out = DEF.sub('', out)
    out = re.sub(r'import \{ createResolver, type ClassValue \} from "@ccss-lang/runtime";\n', '', out)
    return out


DERIVE = r'''
export function derive(n: string, b: string, x?: Record<string, string>) {
  return (p?: Record<string, unknown>, ...e: unknown[]): string => {
    const out: string[] = b ? [b] : [];
    if (p) for (const k in p) {
      const v = p[k];
      if (v == null) continue;
      const key = k + "-" + v, c = x && x[key];
      if (c !== undefined) { if (c) out.push(c); }
      else if (v !== false) out.push(n + "--" + key);
    }
    for (const c of e) if (c) out.push(c as string);
    return out.join(" ");
  };
}
'''


def derived(ts, misses):
    """Each resolver as `derive(name, base, exceptions)`: the runtime builds `name--variant-option`
    itself; only an option whose string is not exactly that (composed classes) is listed."""
    defs = {m.group(1): parse_def(m.group(2)) for m in DEF.finditer(ts)}
    def sub(m):
        d = defs[m.group(3)]
        opts = [(v, o, s) for v, os_ in d.get('variants', {}).items() for o, s in os_.items()]
        name = opts[0][2].split()[-1].split('--')[0] if opts else ''
        x = {f'{v}-{o}': s for v, o, s in opts if s != f'{name}--{v}-{o}' or o == 'false'}
        misses.extend(x.values())
        xs = (', ' + json.dumps(x, separators=(',', ':'))) if x else ''
        return (f'export const {m.group(1)}Styles: (props?: {m.group(2)}, ...extras: ClassValue[]) => string = '
                f'/* @__PURE__ */ derive("{name}", "{d.get("base", "")}"{xs}) as any;')
    out = RESOLVER.sub(sub, ts)
    out = DEF.sub('', out)
    return out.replace('import { createResolver, type ClassValue } from "@ccss-lang/runtime";',
                       'import { derive, type ClassValue } from "@ccss-lang/runtime";')


def bundle(esbuild, work, mods, runtime):
    """Minified ESM bundle of every module, each *Styles export used once. Returns the JS."""
    shutil.rmtree(work, ignore_errors=True)
    os.makedirs(work)
    with open(os.path.join(work, 'runtime.ts'), 'w') as fh:
        fh.write(open(runtime).read() + DERIVE)
    lines, uses = [], []
    for i, (f, ts) in enumerate(sorted(mods.items())):
        ts = re.sub(r'(?m)^import "[^"]+\.ccss";\n', '', ts)
        ts = ts.replace('from "@ccss-lang/runtime"', 'from "./runtime.ts"')
        with open(os.path.join(work, f'm{i}.ts'), 'w') as fh:
            fh.write(ts)
        for n in re.findall(r'export const (\w+Styles)\b', ts):
            lines.append(f'import {{ {n} as s{len(uses)} }} from "./m{i}.ts";')
            uses.append(f's{len(uses)}')
    with open(os.path.join(work, 'entry.ts'), 'w') as fh:
        fh.write('\n'.join(lines) + f'\nglobalThis.__ccss = [{", ".join(uses)}];\n')
    r = subprocess.run([esbuild, 'entry.ts', '--bundle', '--minify', '--format=esm', '--log-level=error'],
                       cwd=work, capture_output=True, text=True)
    if r.returncode:
        sys.exit(f'esbuild failed: {r.stderr[:600]}')
    return r.stdout


def css_with_attrs(dev_sheets, info):
    """The dev CSS with each variant class turned into its attribute selector; an option's composed
    classes' rules copied under the attribute selector (they can no longer ride in the string)."""
    idx = sc.rules_by_head(dev_sheets)
    swap = {i['class']: i['attr'] for i in info}
    pat = re.compile(r'\.(' + '|'.join(map(re.escape, sorted(swap, key=len, reverse=True))) + r')(?![\w-])')
    copies = collections.defaultdict(dict)
    for i in info:
        for t in i['composed']:
            for item in idx.get(t, []):
                c = sc.retarget(item, t, i['attr'])
                if c:
                    copies[i['class']][c] = None
    out = []
    for _, css in dev_sheets:
        for cls, rules in copies.items():
            m = re.search(r'(?m)^\.' + re.escape(cls) + r'(?![\w-])[^{]*\{', css)
            if m:
                css = css[:m.start()] + ''.join(rules) + css[m.start():]
        out.append(pat.sub(lambda m: '.' + swap[m.group(1)], css))
    return ''.join(out), sum(map(len, copies.values()))


def call_sites(app, names):
    """Each `nameStyles(...)` call in the app's TS/TSX: its argument text."""
    sites = []
    pat = re.compile(r'\b(' + '|'.join(map(re.escape, names)) + r')\(')
    for d, _, fs in os.walk(app):
        if 'node_modules' in d:
            continue
        for f in fs:
            if not f.endswith(('.ts', '.tsx')) or f.endswith('.d.ts') or '.ccss' in f:
                continue
            text = open(os.path.join(d, f), errors='replace').read()
            for m in pat.finditer(text):
                i, depth = m.end(), 1
                while i < len(text) and depth:
                    depth += {'(': 1, ')': -1}.get(text[i], 0)
                    i += 1
                sites.append({'file': os.path.relpath(os.path.join(d, f), app), 'name': m.group(1),
                              'args': text[m.end():i - 1]})
    return sites


def site_bytes(args):
    """Minified bytes of a call's arguments each way, by hand-rule: class `f({k:e,...},x)`;
    attributes `f,"data-k":e,...` (+ a join for extra classes). Values count 1 byte each, as a
    minifier's renamed locals would; literals keep their length."""
    a = args.strip()
    props, extras = a, ''
    if a.startswith('{'):
        depth = 0
        for i, ch in enumerate(a):
            depth += {'{': 1, '}': -1}.get(ch, 0)
            if depth == 0:
                props, extras = a[1:i], a[i + 1:].lstrip(', \n')
                break
    else:
        props, extras = '', a
    pairs = []
    for p in [p.strip() for p in re.split(r',(?![^{(\[]*[})\]])', props) if p.strip()]:
        if ':' in p:
            k, v = p.split(':', 1)
            v = v.strip()
            vb = len(v) if re.fullmatch(r'"[^"]*"|\'[^\']*\'|true|false|\d+', v) else 1
        else:
            k, vb = p, 1
        pairs.append((k.strip(), vb))
    nx = len([x for x in re.split(r',(?![^{(\[]*[})\]])', extras) if x.strip()]) if extras else 0
    klass = 1 + 2 + sum(len(k) + 1 + vb for k, vb in pairs) + max(0, len(pairs) - 1) + 1 + 2 * nx
    attrs = 1 + sum(1 + len(f'"data-{kebab(k)}"') + 1 + vb for k, vb in pairs) + (6 * nx if nx else 0)
    return klass, attrs, len(pairs), nx


BENCH = r'''
import { createResolver, derive } from "./runtime.ts";
const defs = __DEFS__;
const calls = __CALLS__;
const emitted = defs.map(d => (p, ...e) => createResolver(d)(p, ...e));
const once = defs.map(d => createResolver(d));
const strings = defs.map(d => d.base);
const derived = __DERIVED__.map(([n, b, x]) => derive(n, b, x));
const N = 200000, R = 9;
function run(kind) {
  const out = [];
  for (let r = 0; r < R; r++) {
    let sink = 0;
    const t0 = process.hrtime.bigint();
    for (let i = 0; i < N; i++) {
      const [j, p] = calls[i % calls.length];
      if (kind === 'emitted') sink += emitted[j](p).length;
      else if (kind === 'once') sink += once[j](p).length;
      else if (kind === 'derived') sink += derived[j](p).length;
      else { const s = strings[j]; const a = {}; for (const k in p) a['data-' + k] = String(p[k]); sink += s.length + Object.keys(a).length; }
    }
    out.push(Number(process.hrtime.bigint() - t0) / N);
    globalThis.__sink = sink;
  }
  return out;
}
let mismatches = 0;
defs.forEach((d, j) => {
  for (const [v, opts] of Object.entries(d.variants || {}))
    for (const o of Object.keys(opts)) {
      const val = o === 'true' ? true : o === 'false' ? false : o;
      const a = once[j]({ [v]: val }).split(' ').sort().join(' ');
      const b = derived[j]({ [v]: val }).split(' ').sort().join(' ');
      if (a !== b) { mismatches++; console.error(j, v, o, a, '|', b); }
    }
});
const res = { mismatches };
for (const k of ['emitted', 'once', 'derived', 'attrs', 'emitted', 'once', 'derived', 'attrs']) res[k] = run(k);
console.log(JSON.stringify(res));
'''


def bench(esbuild, work, runtime, defs, calls):
    os.makedirs(work, exist_ok=True)
    with open(os.path.join(work, 'runtime.ts'), 'w') as fh:
        fh.write(open(runtime).read() + DERIVE)
    der = []
    for d in defs:
        opts = [(v, o, s) for v, os_ in d.get('variants', {}).items() for o, s in os_.items()]
        name = opts[0][2].split()[-1].split('--')[0] if opts else ''
        der.append([name, d.get('base', ''),
                    {f'{v}-{o}': s for v, o, s in opts if s != f'{name}--{v}-{o}' or o == 'false'}])
    src = (BENCH.replace('__DEFS__', json.dumps(defs)).replace('__CALLS__', json.dumps(calls))
           .replace('__DERIVED__', json.dumps(der)))
    with open(os.path.join(work, 'bench.ts'), 'w') as fh:
        fh.write(src)
    subprocess.run([esbuild, 'bench.ts', '--bundle', '--platform=node', '--format=esm',
                    '--outfile=bench.mjs', '--log-level=error'], cwd=work, check=True)
    r = subprocess.run(['node', 'bench.mjs'], cwd=work, capture_output=True, text=True, check=True)
    return json.loads(r.stdout)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--ccss', required=True)
    ap.add_argument('--src', required=True)
    ap.add_argument('--out', required=True)
    ap.add_argument('--esbuild', required=True)
    ap.add_argument('--runtime', required=True)
    ap.add_argument('--app')
    a = ap.parse_args()
    esbuild, runtime = os.path.abspath(a.esbuild), os.path.abspath(a.runtime)
    sc.ESBUILD = esbuild
    out = os.path.abspath(a.out)
    shutil.rmtree(out, ignore_errors=True)
    os.makedirs(out)
    ccss = os.path.abspath(a.ccss)
    meta = {
        'date': datetime.datetime.now().astimezone().isoformat(timespec='seconds'),
        'machine': platform.node(), 'kernel': platform.release(),
        'ccss': ccss, 'ccss_sha256': cc.sh(['sha256sum', ccss]).split()[0],
        'esbuild': cc.sh([esbuild, '--version']).strip(), 'node': cc.sh(['node', '--version']).strip(),
        'src': os.path.abspath(a.src), 'app': a.app and os.path.abspath(a.app),
        'commit': subprocess.run(['git', 'describe', '--always', '--dirty'], capture_output=True,
                                 text=True, cwd=HERE).stdout.strip(),
    }
    dev = os.path.join(out, 'dev')
    files = cc.build(ccss, a.src, dev, dev=True)
    mods = modules(dev, files)
    dev_sheets = cc.css_files(dev, files)
    n_resolvers = sum(len(RESOLVER.findall(t)) for t in mods.values())
    n_static = sum(len(re.findall(r'export const \w+Styles = "', t)) for t in mods.values())
    if n_resolvers != sum(t.count('createResolver(_') for t in mods.values()):
        sys.exit('a resolver did not match the pattern: the compiler output changed')

    info, misses = [], []
    attr_mods = {f: data_attrs(t, info) for f, t in mods.items()}
    js = {
        'as emitted': bundle(esbuild, os.path.join(out, 'js-emitted'), mods, runtime),
        'created once': bundle(esbuild, os.path.join(out, 'js-once'), {f: created_once(t) for f, t in mods.items()}, runtime),
        'derived names': bundle(esbuild, os.path.join(out, 'js-derived'), {f: derived(t, misses) for f, t in mods.items()}, runtime),
        'data attributes': bundle(esbuild, os.path.join(out, 'js-attrs'), attr_mods, runtime),
    }
    runtime_js = subprocess.run([esbuild, runtime, '--minify', '--format=esm', '--log-level=error'],
                                capture_output=True, text=True, check=True).stdout
    js_rows = {k: {'js_min': len(v), 'js_gz': sc.gz(v)} for k, v in js.items()}
    js_rows['runtime alone'] = {'js_min': len(runtime_js), 'js_gz': sc.gz(runtime_js)}

    css_dev = ''.join(c for _, c in dev_sheets)
    css_attr, n_copied = css_with_attrs(dev_sheets, info)
    css_rows = {'dev build': sc.row(css_dev, []), 'variants as data attributes': sc.row(css_attr, [])}
    for k in css_rows:
        css_rows[k] = {x: css_rows[k][x] for x in ('css_min', 'css_gz')}

    # @inject linted
    stripped_src = os.path.join(out, 'src-no-inject')
    sc.strip_inject(a.src, stripped_src)
    cc.build(ccss, stripped_src, os.path.join(out, 'dev-no-inject'), dev=True)
    injected = sc.injected_decls(dev_sheets, cc.css_files(os.path.join(out, 'dev-no-inject'), files))
    for label, lint in (('@inject, lint drops dead variables', 'dead'),
                        ('@inject, lint also writes fixed values in place', 'dead+fixed'),
                        ('no @inject, written by hand', None)):
        css, counts = sc.without_inject(dev_sheets, injected, lint=lint)
        r = sc.row(css, [])
        css_rows[label] = {'css_min': r['css_min'], 'css_gz': r['css_gz']}
    inject_counts = counts

    sites = []
    if a.app:
        names = [m.group(1) + 'Styles' for t in mods.values() for m in RESOLVER.finditer(t)]
        for s in call_sites(a.app, names):
            k, at, n, nx = site_bytes(s['args'])
            s.update({'class_bytes': k, 'attr_bytes': at, 'props': n, 'extras': nx})
            sites.append(s)

    # time: every component with variants, each called with the props its first app call passes
    defs, calls, names = [], [], []
    for t in mods.values():
        d = {m.group(1): parse_def(m.group(2)) for m in DEF.finditer(t)}
        for m in RESOLVER.finditer(t):
            names.append(m.group(1) + 'Styles')
            defs.append(d[m.group(3)])
    for j, d in enumerate(defs):
        p = {v: next(iter(o)) for v, o in d.get('variants', {}).items()}
        calls.append([j, p])
    timing = bench(esbuild, os.path.join(out, 'bench'), runtime, defs, calls)
    if timing.pop('mismatches'):
        sys.exit('derived names gave a different class string than the resolver')
    left = [i['class'] for i in info if re.search(r'\.' + re.escape(i['class']) + r'(?![\w-])', css_attr)]
    if left:
        sys.exit(f'variant classes left in the attribute CSS: {left[:5]}')
    med = {k: statistics.median(v) for k, v in timing.items()}

    report = {'meta': meta, 'resolvers': n_resolvers, 'static_strings': n_static,
              'variant_options': len(info), 'derived_exceptions': misses, 'composed_rules_copied': n_copied,
              'js': js_rows, 'css': css_rows, 'inject': inject_counts,
              'call_sites': sites, 'ns_per_call_raw': timing, 'ns_per_call_median': med}
    with open(os.path.join(out, 'report.json'), 'w') as fh:
        json.dump(report, fh, indent=1)

    print(f"{meta['machine']} {meta['date']} ccss {meta['ccss_sha256'][:12]} tools {meta['commit']}")
    print(f'{n_resolvers} resolvers, {len(info)} variant options, {n_static} static class strings')
    print('JS, minified / gzip:')
    for k, v in js_rows.items():
        print(f"  {k:32} {v['js_min']:8,} {v['js_gz']:8,}")
    print('CSS, minified / gzip:')
    for k, v in css_rows.items():
        print(f"  {k:48} {v['css_min']:8,} {v['css_gz']:8,}")
    if sites:
        print(f"call sites: {len(sites)}, argument bytes class {sum(s['class_bytes'] for s in sites)}"
              f" vs attributes {sum(s['attr_bytes'] for s in sites)} (minified, estimate)")
    print('ns per call, median of 9:', {k: round(v, 1) for k, v in med.items()})


if __name__ == '__main__':
    main()
