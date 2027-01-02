#!/usr/bin/env python3
"""What each output CCSS could ship costs in bytes (CSS plus class strings in JS, gzip -9), over a
corpus: which output production should ship.

Rows, each one stylesheet of the whole corpus plus the class strings the generated TS holds:
  per-component   the dev build: a class per component, @compose as extra classes in the string
  per-component, short names   the same, each class renamed to the shortest name, most-used
                  first (the reference of CONTRIBUTING.md's contract line 3: production's bytes
                  are no more than these)
  atomic, as shipped   production's per-file sheets, concatenated
  atomic, one sheet    every production rule once, one @layer statement, one block per layer
  grouped (prototype)  atoms that always appear together merged into one class, per layer
  floor                each distinct declaration once, with no selectors and no class strings
  ..., then csso       with --csso: the row's esbuild output run through csso (restructuring on),
                       the established optimizer that merges rules sharing declarations
Counterfactuals, what an author would write without the construct (from the dev build):
  no @compose   the composed rules copied into each composer (kept, or dropped when the app
                never names the composed class)
  no @inject    the minted variables removed: a value set alike in every variant of its axis is
                written in place, the others become one override rule per theme block
A growth curve repeats line 3's two rows on random parts of the component sheets, each part built on its
own (with every theme sheet, and the sheets its components import). A custom property declared outside the
part is declared in a sheet of its own by `@property --name;`, which writes no CSS.

Everything is minified by esbuild, then gzip -9 (zlib, no header time). Class strings are each
static class, each variant base and each option string, and each chain entry's classes (the
production resolver's), joined by newlines in path order.

Exits 1 when CONTRIBUTING.md's contract line 3 misses: "atomic, as shipped" over "per-component,
short names" by more than --within per cent (0 unless given). Exits 1 before measuring when the dev build
gives a class no name: the rows per component would be too small, and production would look too big.

usage: python3 -I tools/size-check.py --ccss <bin> --src <dir> --out <dir> --esbuild <bin>
           [--app <app source dir>] [--seeds 7] [--within 0] [--csso <node_modules/csso>]
"""
import argparse, collections, datetime, gzip, hashlib, importlib.util, json, os, platform, random
import re, shutil, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location('cascade_check', os.path.join(HERE, 'cascade-check.py'))
cc = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(cc)


def gz(s):
    return len(gzip.compress(s.encode(), 9, mtime=0))


ESBUILD = None


def minify(css):
    r = subprocess.run([ESBUILD, '--minify', '--loader=css', '--log-level=error'], input=css,
                       capture_output=True, text=True)
    if r.returncode:
        sys.exit(f'esbuild failed: {r.stderr[:400]}')
    return r.stdout


# ---------------------------------------------------------------- parsing compiler output

def split_top(css):
    """Top-level items: ('stmt', text) for an at-statement ending in `;`, else (prelude, body)."""
    out, i, n = [], 0, len(css)
    while i < n:
        while i < n and css[i] in ' \t\r\n':
            i += 1
        if i >= n:
            break
        j, depth, q, opened = i, 0, None, -1
        while j < n:
            c = css[j]
            if q:
                if c == '\\':
                    j += 2
                    continue
                if c == q:
                    q = None
            elif c in '"\'':
                q = c
            elif c == '/' and css.startswith('/*', j):
                k = css.find('*/', j + 2)
                j = k + 2 if k >= 0 else n
                continue
            elif c == ';' and depth == 0:
                out.append(('stmt', css[i:j + 1].strip()))
                break
            elif c == '{':
                if depth == 0:
                    opened = j
                depth += 1
            elif c == '}':
                depth -= 1
                if depth == 0:
                    out.append((css[i:opened].strip(), css[opened + 1:j]))
                    break
            j += 1
        else:
            break
        i = j + 1
    return out


def one_sheet(sheets):
    """Every file's CSS as one sheet with each rule once: one @layer statement naming every layer
    in first appearance, the unlayered rules that open files, each layer's rules in one block,
    then the unlayered rules that close files (!important)."""
    names, head, tail, layers = {}, {}, {}, {}
    for _, css in sheets:
        layered = False
        for pre, body in split_top(css):
            if pre == 'stmt':
                if body.startswith('@layer'):
                    for nm in body[len('@layer'):].rstrip(';').split(','):
                        names[nm.strip()] = None
                else:
                    head[body] = None
            elif pre.startswith('@layer'):
                layered = True
                bucket = layers.setdefault(pre[len('@layer'):].strip(), {})
                for p2, b2 in split_top(body):
                    bucket[b2 if p2 == 'stmt' else p2 + '{' + b2 + '}'] = None
            else:
                (tail if layered else head)[pre + '{' + body + '}'] = None
    out = ['@layer ' + ','.join(names) + ';'] if names else []
    out += list(head)
    for n in list(names) + [n for n in layers if n not in names]:
        if n in layers:
            out.append(f'@layer {n}{{' + '\n'.join(layers[n]) + '}')
    out += list(tail)
    return '\n'.join(out) + '\n'


def ts_strings(out, files):
    """The class strings the TS modules hold, in path order."""
    strs = []
    for f in files:
        ts = open(os.path.join(out, f[:-len('.ccss')]) + '.ts').read()
        strs += re.findall(r'export const \w+Styles\s*=\s*"([^"]*)"', ts)
        for m in re.finditer(r'export const _\w+ = \{(.*?)\n\};', ts, re.S):
            body = re.sub(r'\n  chain: \[\n.*?\n  \],', '', m.group(1), flags=re.S)
            strs += re.findall(r':\s*"([^"]*)"', body)
            for ch in re.finditer(r'\n  chain: \[\n(.*?)\n  \],', m.group(1), re.S):
                strs += re.findall(r'"([^"]*)"', ch.group(1))
    return strs


FIRST = 'abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ'
REST = FIRST + '0123456789_-'


def short_name(i):
    s = FIRST[i % 52]
    i //= 52
    while i:
        i -= 1
        s += REST[i % 64]
        i //= 64
    return s


def shorten(css, strings):
    """Every class the strings hold renamed to the shortest name, most-used first, in the CSS
    and the strings alike: hashed names (`u-` and six random characters) are text gzip can't
    shorten, and hid grouping's win."""
    use = collections.Counter(t for s in strings for t in s.split())
    m = {t: short_name(i) for i, (t, _) in enumerate(use.most_common())}
    css = re.sub(r'\.(-?[A-Za-z_][\w-]*)', lambda x: '.' + m.get(x.group(1), x.group(1)), css)
    return css, [' '.join(m[t] for t in s.split()) for s in strings]


def unnamed(out, files):
    """The classes whose own name isn't in their class list, in a dev build, which always puts it there."""
    bad = []
    for f in files:
        ts = open(os.path.join(out, f[:-len('.ccss')]) + '.ts').read()
        bad += [f'{f}: {n}' for n in re.findall(r'export const (\w+Styles)\s*=\s*""', ts)]
        bad += [f'{f}: {n}' for n in re.findall(r'export const (_\w+) = \{\s*base:\s*""', ts)]
    return bad


def part_rows(ccss, src, files, out):
    """Line 3's two rows for these sheets of src alone, built in out."""
    shutil.rmtree(out, ignore_errors=True)
    part = os.path.join(out, 'src')
    for f in files:
        os.makedirs(os.path.dirname(os.path.join(part, f)), exist_ok=True)
        shutil.copy(os.path.join(src, f), os.path.join(part, f))
    if os.path.exists(os.path.join(src, 'ccss.json')):
        shutil.copy(os.path.join(src, 'ccss.json'), part)
    missing, jobs = set(), ''.join(f'{f}\t{out}/check\n' for f in files)
    while True:
        res = subprocess.run([ccss, '--build', '--src-dir', '.', '--dev'], input=jobs, cwd=part, capture_output=True, text=True)
        new = set(re.findall(r'unknown custom property `(--[\w-]+)`', res.stdout)) - missing
        if not new:
            break
        missing |= new
        with open(os.path.join(part, 'declared-elsewhere.ccss'), 'w') as f:
            f.write(''.join(f'@property {n};\n' for n in sorted(missing)))
    built = cc.build(ccss, part, os.path.join(out, 'prod'), dev=False)
    cc.build(ccss, part, os.path.join(out, 'dev'), dev=True)
    dev = ''.join(c for _, c in cc.css_files(os.path.join(out, 'dev'), built))
    return (row(*shorten(dev, ts_strings(os.path.join(out, 'dev'), built))),
            row(cc.bundled(cc.css_files(os.path.join(out, 'prod'), built)), ts_strings(os.path.join(out, 'prod'), built)))


def ts_deps(out, files):
    deps = {}
    for f in files:
        ts = open(os.path.join(out, f[:-len('.ccss')]) + '.ts').read()
        deps[f] = [os.path.normpath(os.path.join(os.path.dirname(f), m))
                   for m in re.findall(r'^import "([^"]+\.ccss)";', ts, re.M)]
    return deps


# ---------------------------------------------------------------- the rows

CSSO = None
CSSO_JS = ("const {minify}=require(process.argv[1]);let s='';process.stdin.setEncoding('utf8');"
           "process.stdin.on('data',d=>s+=d).on('end',()=>process.stdout.write(minify(s).css))")


def csso(css):
    """csso's own minify (restructuring on, its default) over esbuild's output."""
    r = subprocess.run(['node', '-e', CSSO_JS, CSSO], input=css, capture_output=True, text=True)
    if r.returncode:
        sys.exit(f'csso failed: {r.stderr[:400]}')
    return r.stdout


def row(css, strings, then_csso=False):
    m = minify(css)
    if then_csso:
        m = csso(m)
    s = '\n'.join(strings)
    return {'css_min': len(m), 'css_gz': gz(m), 'strings_raw': len(s), 'strings_gz': gz(s),
            'total_gz': gz(m) + gz(s)}


ATOM = re.compile(r'\.(u-[A-Za-z0-9]{6})([^,]*)')


def grouped(prod_sheet, strings, across_layers=True):
    """Prototype: atoms with one signature (the set of class strings holding them) and one layer
    merged into one class. Returns (css, strings, atoms, groups)."""
    sig = collections.defaultdict(set)
    for i, s in enumerate(strings):
        for c in s.split():
            sig[c].add(i)
    atom_rules = collections.defaultdict(list)  # (layer, atom) -> [(suffix, body)]
    rebuilt, groups = [], {}

    def take(layer, items):
        kept = []
        for pre, body in items:
            m = ATOM.fullmatch(pre) if pre != 'stmt' else None
            if m:
                atom_rules[(layer, m.group(1))].append((m.group(2), body))
            else:
                kept.append(body if pre == 'stmt' else pre + '{' + body + '}')
        return kept

    top = split_top(prod_sheet)
    layer_kept, order = {}, []
    for pre, body in top:
        if pre != 'stmt' and pre.startswith('@layer'):
            name = pre[len('@layer'):].strip()
            layer_kept[name] = take(name, split_top(body))
            order.append(('layer', name))
        elif pre != 'stmt' and ATOM.fullmatch(pre):
            take(None, [(pre, body)])
            order.append(('atom', (pre, body)))
        else:
            order.append(('raw', body if pre == 'stmt' else pre + '{' + body + '}'))
    # One class per signature (the set of class strings holding the atom). Its rules stay
    # where the cascade needs them: one rule per (layer, state) under the one name, so the
    # class strings shrink even where the CSS has to repeat the selector.
    by_group = collections.defaultdict(list)
    for (layer, atom), rules in atom_rules.items():
        by_group[frozenset(sig.get(atom, {-1})) if across_layers else (layer, frozenset(sig.get(atom, {-1})))].append((layer, atom))
    rename, group_css = {}, collections.defaultdict(list)
    for key, members in by_group.items():
        name = 'g-' + hashlib.sha1(','.join(sorted(a for _, a in members)).encode()).hexdigest()[:6]
        merged = collections.OrderedDict()
        for layer, a in members:
            rename[a] = name
            for suffix, body in atom_rules[(layer, a)]:
                merged.setdefault((layer, suffix), []).append(body.strip().rstrip(';'))
        for (layer, suffix), bodies in merged.items():
            group_css[layer].append(f'.{name}{suffix}{{' + ';'.join(bodies) + '}')
        groups[name] = len(members)
    out, done_unlayered = [], False
    for kind, v in order:
        if kind == 'layer':
            out.append(f'@layer {v}{{' + '\n'.join(layer_kept[v] + group_css.get(v, [])) + '}')
        elif kind == 'atom':
            if not done_unlayered:
                out += group_css.get(None, [])
                done_unlayered = True
        else:
            out.append(v)
    new_strings = []
    for s in strings:
        seen, cls = set(), []
        for c in s.split():
            t = rename.get(c, c)
            if t not in seen:
                seen.add(t)
                cls.append(t)
        new_strings.append(' '.join(cls))
    return '\n'.join(out) + '\n', new_strings, len(atom_rules), len(groups)


def floor(min_css):
    decls = set()
    for body in re.findall(r'\{([^{}]*)\}', min_css):
        for d in body.split(';'):
            d = d.strip()
            if ':' in d:
                decls.add(d)
    return ';'.join(sorted(decls))


# ---------------------------------------------------------------- @compose counterfactual

def retarget(item, target, composer):
    """A copy of the rule `item` (prelude, body) for `composer`, keeping only the selectors that
    start with `.target`; None if it has none. @media blocks are walked one level."""
    pre, body = item
    if pre == 'stmt':
        return None
    if pre.startswith('@media'):
        inner = [retarget(i, target, composer) for i in split_top(body)]
        inner = [i for i in inner if i]
        return f'{pre}{{' + ''.join(inner) + '}' if inner else None
    if pre.startswith('@'):
        return None
    head = re.compile(r'^\.' + re.escape(target) + r'(?![\w-])')
    sels = [s.strip() for s in pre.split(',')]
    kept = [head.sub('.' + composer, s) for s in sels if head.match(s)]
    return ', '.join(kept) + ' {' + body + '}\n' if kept else None


def rules_by_head(dev_sheets):
    """class -> the rule items (anywhere in the dev build) whose selectors start with that class."""
    idx = collections.defaultdict(list)
    def visit(items):
        for pre, body in items:
            if pre == 'stmt':
                continue
            if pre.startswith('@layer'):
                visit(split_top(body))
                continue
            heads = set()
            if pre.startswith('@media'):
                for p2, _ in split_top(body):
                    heads |= set(re.findall(r'(?:^|,)\s*\.([\w-]+)', p2))
            elif not pre.startswith('@'):
                heads |= set(re.findall(r'(?:^|,)\s*\.([\w-]+)', pre))
            for h in heads:
                idx[h].append((pre, body))
    for _, css in dev_sheets:
        visit(split_top(css))
    return idx


def without_compose(dev_sheets, strings, app_names):
    """The dev build with each composed class's rules copied into its composers. Returns
    (css kept-targets, css dropped-targets, strings, copies, targets, dropped)."""
    idx = rules_by_head(dev_sheets)
    copies = collections.defaultdict(dict)  # composer -> copied rule texts, each once
    targets = set()
    new_strings = []
    for s in strings:
        cls = s.split()
        if len(cls) > 1 and all(not c.startswith('u-') for c in cls):
            composer = cls[-1]
            for t in cls[:-1]:
                targets.add(t)
                for item in idx.get(t, []):
                    c = retarget(item, t, composer)
                    if c:
                        copies[composer][c] = None
            new_strings.append(composer)
        else:
            new_strings.append(s)
    dropped = {t for t in targets if t not in app_names}
    def emit(drop):
        out = []
        for _, css in dev_sheets:
            text = css
            for composer, rules in copies.items():
                m = re.search(r'(?m)^\.' + re.escape(composer) + r'(?![\w-])[^{]*\{', text)
                if m:
                    text = text[:m.start()] + ''.join(rules) + text[m.start():]
            if drop:
                text = drop_rules(text, drop)
            out.append(text)
        return ''.join(out)
    return emit(set()), emit(dropped), new_strings, sum(map(len, copies.values())), targets, dropped


def drop_rules(css, classes):
    def keep_sel(s):
        m = re.match(r'\s*\.([\w-]+)', s)
        return not (m and m.group(1) in classes)
    def walk(items):
        out = []
        for pre, body in items:
            if pre == 'stmt':
                out.append(body)
            elif pre.startswith('@layer') or pre.startswith('@media'):
                inner = walk(split_top(body))
                if inner.strip():
                    out.append(pre + '{' + inner + '}')
            elif pre.startswith('@'):
                out.append(pre + '{' + body + '}')
            else:
                sels = [s for s in pre.split(',') if keep_sel(s)]
                if sels:
                    out.append(','.join(sels) + '{' + body + '}')
        return '\n'.join(out)
    return walk(split_top(css)) + '\n'


# ---------------------------------------------------------------- @inject counterfactual

def strip_inject(src_dir, dst_dir):
    """A copy of the corpus with every @inject block removed."""
    shutil.rmtree(dst_dir, ignore_errors=True)
    shutil.copytree(src_dir, dst_dir)
    n = 0
    for d, _, fs in os.walk(dst_dir):
        for f in fs:
            if f.endswith('.ccss'):
                p = os.path.join(d, f)
                t = open(p).read()
                t2, k = re.subn(r'@inject\s*\{[^{}]*\}', '', t)
                if k:
                    open(p, 'w').write(t2)
                    n += k
    return n


DECL = re.compile(r'([\w-]+)\s*:\s*var\((--[\w-]+)\)\s*;?')


def injected_decls(dev_sheets, stripped_sheets):
    """(selector, property, minted name) for each declaration @inject wrote: present in the dev
    build, absent from the build of the corpus without @inject."""
    def decls(sheets):
        found = collections.Counter()
        def walk(items, media=''):
            for pre, body in items:
                if pre == 'stmt':
                    continue
                if pre.startswith('@layer'):
                    walk(split_top(body), media)
                elif pre.startswith('@media'):
                    walk(split_top(body), pre)
                elif not pre.startswith('@'):
                    for prop, name in DECL.findall(body):
                        found[(media, pre.strip(), prop, name)] += 1
        for _, css in sheets:
            walk(split_top(css))
        return found
    a, b = decls(dev_sheets), decls(stripped_sheets)
    return [k for k in a if k not in b]


THEME = re.compile(r':root\[data-theme-([\w-]+)="([^"]*)"\]')


def without_inject(dev_sheets, injected, lint=None):
    """The dev build with the minted variables gone. Returns (css, counts).
    lint='dead' drops only the variables no theme sets; lint='dead+fixed' also writes in place
    those that never vary; the variables that do vary stay as @inject made them."""
    minted = {name: (media, sel, prop) for media, sel, prop, name in injected}
    # Each minted name's value per theme block, and in `:root` (@constants): a theme block's
    # value, `unset` included, wins over the `:root` one in its variant.
    values = collections.defaultdict(dict)   # name -> {(axis, variant): value}
    root = {}                                # name -> value in :root
    variants = collections.defaultdict(set)  # axis -> variants
    for _, css in dev_sheets:
        for pre, body in split_top(css):
            if pre == 'stmt':
                continue
            m = THEME.fullmatch(pre.strip())
            if m:
                variants[m.group(1)].add(m.group(2))
            elif pre.strip() != ':root':
                continue
            for name, val in re.findall(r'(--[\w-]+)\s*:\s*([^;]*);', body):
                if name in minted:
                    if m:
                        values[name][(m.group(1), m.group(2))] = val.strip()
                    else:
                        root[name] = val.strip()
    valid = lambda v: v is not None and v not in ('unset', '')
    direct, base, override, dead = {}, {}, collections.defaultdict(list), set()
    for name, (media, sel, prop) in minted.items():
        vals, r = values.get(name, {}), root.get(name)
        axes = {a for a, _ in vals}
        if len(axes) > 1:
            effective = dict(vals)
        else:
            effective = {(a, v): vals.get((a, v), r) for a in axes for v in variants[a]}
        if not effective:
            if valid(r):
                direct[name] = r
            else:
                dead.add(name)
            continue
        if not any(valid(v) for v in effective.values()):
            dead.add(name)
        elif all(valid(v) for v in effective.values()) and len(set(effective.values())) == 1:
            direct[name] = next(iter(effective.values()))
        else:
            b = r if valid(r) else None
            if b:
                base[name] = b
            for key, v in effective.items():
                if v != b:
                    override[key].append((media, sel, prop, v if valid(v) else 'unset'))
    counts = {'minted': len(minted), 'direct': len(direct), 'base_plus_overrides': len(base), 'dead': len(dead),
              'override_decls': sum(map(len, override.values())), 'theme_blocks': len(override)}
    gone = set(minted)
    if lint == 'dead':
        gone, direct, base, override = set(dead), {}, {}, {}
    elif lint == 'dead+fixed':
        gone, base, override = dead | set(direct), {}, {}
    out, emitted = [], set()
    for f, css in dev_sheets:
        text = css
        def fix_body(body):
            def sub(m):
                prop, name = m.group(1), m.group(2)
                if name in minted and name not in gone:
                    return m.group(0)
                if name in direct:
                    return f'{prop}: {direct[name]};'
                if name in base:
                    return f'{prop}: {base[name]};'
                if name in minted:
                    return ''
                return m.group(0)
            return DECL.sub(sub, body)
        parts = []
        for pre, body in split_top(text):
            if pre == 'stmt':
                parts.append(body)
                continue
            m = THEME.fullmatch(pre.strip())
            if pre.strip() == ':root':
                kept = re.sub(r'(--[\w-]+)\s*:\s*[^;]*;',
                              lambda d: '' if d.group(1) in gone else d.group(0), body)
                parts.append(pre + '{' + kept + '}')
            elif m:
                kept = re.sub(r'(--[\w-]+)\s*:\s*[^;]*;',
                              lambda d: '' if d.group(1) in gone else d.group(0), body)
                parts.append(pre + '{' + kept + '}')
                rules = collections.defaultdict(list)
                key = (m.group(1), m.group(2))
                todo = [] if key in emitted else override.get(key, [])
                emitted.add(key)
                for media, sel, prop, v in todo:
                    rules[(media, sel)].append(f'{prop}: {v}')
                for (media, sel), ds in rules.items():
                    scoped = ', '.join(f'{pre.strip()} {s.strip()}' for s in sel.split(','))
                    rule = scoped + ' {' + '; '.join(ds) + '}'
                    parts.append(f'{media}{{{rule}}}' if media else rule)
            elif pre.startswith('@layer') or pre.startswith('@media'):
                inner = []
                for p2, b2 in split_top(body):
                    if p2 == 'stmt':
                        inner.append(b2)
                    elif p2.startswith('@media'):
                        inner.append(p2 + '{' + ''.join(q + '{' + fix_body(r) + '}' for q, r in split_top(b2)) + '}')
                    else:
                        inner.append(p2 + '{' + fix_body(b2) + '}')
                parts.append(pre + '{' + '\n'.join(inner) + '}')
            else:
                parts.append(pre + '{' + (body if pre.startswith('@') else fix_body(body)) + '}')
        out.append('\n'.join(parts) + '\n')
    return ''.join(out), counts


# ---------------------------------------------------------------- main

def main():
    global ESBUILD
    ap = argparse.ArgumentParser()
    ap.add_argument('--ccss', required=True)
    ap.add_argument('--src', required=True)
    ap.add_argument('--out', required=True)
    ap.add_argument('--esbuild', required=True)
    ap.add_argument('--app', help="the app's own source (.ts/.tsx), to see which composed classes it names")
    ap.add_argument('--seeds', type=int, default=7, help='random parts of each size in the growth curve')
    ap.add_argument('--within', type=float, default=0, metavar='PCT',
                    help='how far over a class per component production may be, in per cent (default 0)')
    ap.add_argument('--csso', help='the csso package directory, to add rows run through it')
    a = ap.parse_args()
    ESBUILD = os.path.abspath(a.esbuild)
    out = os.path.abspath(a.out)
    shutil.rmtree(out, ignore_errors=True)
    os.makedirs(out)
    ccss = os.path.abspath(a.ccss)
    meta = {
        'date': datetime.datetime.now().astimezone().isoformat(timespec='seconds'),
        'machine': platform.node(), 'kernel': platform.release(),
        'ccss': ccss, 'ccss_sha256': cc.sh(['sha256sum', ccss]).split()[0],
        'esbuild': cc.sh([ESBUILD, '--version']).strip(), 'src': os.path.abspath(a.src),
        'csso': a.csso and json.load(open(os.path.join(a.csso, 'package.json')))['version'],
        'commit': subprocess.run(['git', 'describe', '--always', '--dirty'], capture_output=True,
                                 text=True, cwd=HERE).stdout.strip(),
    }
    files = cc.build(ccss, a.src, os.path.join(out, 'prod'), dev=False)
    cc.build(ccss, a.src, os.path.join(out, 'dev'), dev=True)
    prod_sheets = cc.css_files(os.path.join(out, 'prod'), files)
    dev_sheets = cc.css_files(os.path.join(out, 'dev'), files)
    prod_strings = ts_strings(os.path.join(out, 'prod'), files)
    dev_strings = ts_strings(os.path.join(out, 'dev'), files)
    if bad := unnamed(os.path.join(out, 'dev'), files):
        sys.exit(f"{len(bad)} classes have no name in the dev build, so a class per component can't be measured: "
                 f"{', '.join(bad[:5])}{', …' if len(bad) > 5 else ''}")

    rows = {}
    rows['per-component'] = row(''.join(c for _, c in dev_sheets), dev_strings)
    rows['per-component, short names'] = row(*shorten(''.join(c for _, c in dev_sheets), dev_strings))
    rows['atomic, as shipped'] = row(cc.bundled(prod_sheets), prod_strings)
    prod_one = one_sheet(prod_sheets)
    rows['atomic, one sheet'] = row(prod_one, prod_strings)
    gcss, gstrings, n_atoms, n_groups = grouped(prod_one, prod_strings)
    rows['grouped (prototype)'] = row(gcss, gstrings)
    g1, g1s, _, n_groups_per_layer = grouped(prod_one, prod_strings, across_layers=False)
    rows['grouped, one class per layer'] = row(g1, g1s)
    if a.csso:
        global CSSO
        CSSO = os.path.abspath(a.csso)
        rows['per-component, then csso'] = row(''.join(c for _, c in dev_sheets), dev_strings, True)
        rows['atomic, one sheet, then csso'] = row(prod_one, prod_strings, True)
        rows['grouped (prototype), then csso'] = row(gcss, gstrings, True)
    fl = floor(minify(''.join(c for _, c in dev_sheets)))
    rows['floor'] = {'css_min': len(fl), 'css_gz': gz(fl), 'strings_raw': 0, 'strings_gz': 0, 'total_gz': gz(fl)}
    theme_files = [f for f in files if not ts_strings(os.path.join(out, 'dev'), [f])]
    themes_only = ''.join(c for f, c in dev_sheets if f in theme_files)
    meta['theme_sheets'] = len(theme_files)
    meta['theme_css'] = row(themes_only, [])

    # @compose
    app_names = set()
    if a.app:
        names = {}
        for f in files:
            ts = open(os.path.join(out, 'dev', f[:-len('.ccss')]) + '.ts').read()
            for n, s in re.findall(r'export const (\w+Styles)\s*=\s*"([^"]*)"', ts):
                if s.split():
                    names.setdefault(s.split()[-1], set()).add(n)
            for n in re.findall(r'export const (\w+Styles) = \(', ts):
                base = re.search(r'export const _' + re.escape(n[0].lower() + n[1:-len('Styles')]) + r' = \{\s*base:\s*"([^"]*)"', ts)
                if base and base.group(1).split():
                    names.setdefault(base.group(1).split()[-1], set()).add(n)
        app_text = []
        for d, _, fs in os.walk(a.app):
            if 'node_modules' in d:
                continue
            for f in fs:
                if f.endswith(('.ts', '.tsx')) and not f.endswith('.d.ts'):
                    app_text.append(open(os.path.join(d, f), errors='replace').read())
        app_text = '\n'.join(app_text)
        for cls, ns in names.items():
            if any(re.search(r'\b' + n + r'\b', app_text) for n in ns):
                app_names.add(cls)
    keep_css, drop_css, nc_strings, n_copies, targets, dropped = without_compose(dev_sheets, dev_strings, app_names if a.app else set(targets_all(dev_strings)))
    rows['no @compose, targets kept'] = row(keep_css, nc_strings)
    rows['no @compose, unnamed targets dropped'] = row(drop_css, nc_strings)
    compose_info = {'copied_rules': n_copies, 'targets': len(targets),
                    'targets_the_app_names': len(targets - dropped), 'targets_dropped': len(dropped),
                    'app_checked': bool(a.app)}

    # @inject
    stripped_src = os.path.join(out, 'src-no-inject')
    n_blocks = strip_inject(a.src, stripped_src)
    cc.build(ccss, stripped_src, os.path.join(out, 'dev-no-inject'), dev=True)
    stripped_sheets = cc.css_files(os.path.join(out, 'dev-no-inject'), files)
    injected = injected_decls(dev_sheets, stripped_sheets)
    ni_css, inject_info = without_inject(dev_sheets, injected)
    inject_info['inject_blocks'] = n_blocks
    rows['no @inject, written by hand'] = row(ni_css, dev_strings)

    # growth curve
    deps = ts_deps(os.path.join(out, 'dev'), files)
    comp_files = [f for f in files if f not in theme_files]
    curve = []
    for seed in range(1, a.seeds + 1 if len(comp_files) > 1 else 1):
        shuffled = comp_files[:]
        random.Random(seed).shuffle(shuffled)
        for frac in (0.05, 0.1, 0.2, 0.3, 0.5, 0.75):
            pick = set(shuffled[:max(1, round(frac * len(comp_files)))])
            stack = list(pick)
            while stack:
                for d in deps.get(stack.pop(), []):
                    if d not in pick and d in deps:
                        pick.add(d)
                        stack.append(d)
            ref, got = part_rows(ccss, a.src, sorted(pick | set(theme_files)), os.path.join(out, 'part'))
            curve.append({'seed': seed, 'fraction': frac, 'files': len(pick),
                          'per-component, short names': ref, 'atomic, as shipped': got})
    shutil.rmtree(os.path.join(out, 'part'), ignore_errors=True)

    report = {'meta': meta, 'rows': rows, 'grouping': {'atoms': n_atoms, 'groups': n_groups, 'groups_per_layer': n_groups_per_layer},
              'compose': compose_info, 'inject': inject_info, 'curve': curve}
    json.dump(report, open(os.path.join(out, 'report.json'), 'w'), indent=1)
    print(f"size-check {meta['date']} {meta['machine']} ({meta['kernel']}), harness at {meta['commit']},"
          f" ccss {meta['ccss_sha256'][:12]}, esbuild {meta['esbuild']}")
    print(f"corpus {meta['src']}: {len(files)} sheets ({len(theme_files)} theme/token only),"
          f" {len(dev_strings)} class strings")
    print(f"{'':42} {'CSS min':>9} {'CSS gz':>8} {'strings gz':>11} {'total gz':>9}")
    for k, r in rows.items():
        print(f"{k:42} {r['css_min']:>9,} {r['css_gz']:>8,} {r['strings_gz']:>11,} {r['total_gz']:>9,}")
    t = meta['theme_css']
    print(f"{'(of which theme/token sheets)':42} {t['css_min']:>9,} {t['css_gz']:>8,}")
    print(f"grouping: {n_atoms} atoms -> {n_groups} classes ({n_groups_per_layer} when each class keeps to one layer)")
    print(f"@compose: {compose_info}")
    print(f"@inject: {inject_info}")
    for frac in sorted({c['fraction'] for c in curve}):
        part = [c for c in curve if c['fraction'] == frac]
        n = [c['files'] for c in part]
        css, total = (sorted(c['atomic, as shipped'][k] / c['per-component, short names'][k] - 1 for c in part)
                      for k in ('css_gz', 'total_gz'))
        print(f"parts of {min(n)} to {max(n)} component sheets, as shipped against per-component with short names:"
              f" CSS {css[len(css) // 2]:+.1%}, total {total[len(total) // 2]:+.1%} ({total[-1]:+.1%} to {total[0]:+.1%})")
    print(f"raw results: {out}/report.json")
    got, ref = rows['atomic, as shipped']['total_gz'], rows['per-component, short names']['total_gz']
    print(f"line 3: atomic, as shipped {got:,} B gzip against per-component with short names {ref:,}"
          f" ({(got - ref) / ref:+.1%}, at most {a.within:+g}%) {'PASS' if got <= ref * (1 + a.within / 100) else 'FAIL'}")
    if got > ref * (1 + a.within / 100):
        sys.exit(1)


def targets_all(strings):
    return {c for s in strings for c in s.split()[:-1]}


if __name__ == '__main__':
    main()
