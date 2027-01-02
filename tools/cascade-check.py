#!/usr/bin/env python3
"""Cascade check, in headless Chrome: four lines, 1 to 3 of them CONTRIBUTING.md's contract line 3.

  1. Production draws what dev draws. Every class list an element can carry (a static class, a
     variant class's base, its base and one option), at rest and in each `[data-*]`/`[aria-*]`
     state its rules name: computed style under the production build equals the dev build's.
  2. No style depends on which CSS loaded first. The production build's per-file sheets in
     --orders random orders: computed style is the same in every order.
  3. Every media query takes effect when it matches. Each `@media` rule in the dev output whose
     selector names a component, checked in both builds: where the query matches, each of its
     declarations is what the element computes.
  4. The dev build draws one thing whatever loads first: its per-file sheets in the same orders as
     line 2. Two components a composer holds whose rules tie go to the one listed later in its
     `@compose`, as in production, so line 1 has one dev answer to match everywhere.

Custom properties are given a unique value each (of the type CSS.supports accepts in the most of
its uses), so two declarations that both say `var(--x)` and `var(--y)` can't hide which one won. With
--fill declared, only those some sheet declares outside @media/@supports/@container: an undefined
hook (`var(--mod-x, var(--spectrum-x))`, `--highcontrast-x` declared under forced-colors) then falls
back as on a page, and a state that changes only the fallback shows.
The ones no value fits in every use are listed in each run: those it can't see.
Where the project's ccss.json has `"inline": "injected"`, a variable that dev reads and production
has no mention of is one production wrote out as its value, so it's given that value, the one every
theme in the dev build sets it to. It's an error if they set it to more than one, or none does.
State pseudo-classes (:hover, :focus-visible, :disabled, ...) can't be set from --dump-dom, so every
sheet is rewritten alike before it's drawn: each one becomes an attribute an element can carry
(`:hover` -> `[data-force-hover]`; an opposite, `:enabled`, becomes `:not([data-force-disabled])`), in
rule selectors only (at-rule preludes such as `@media (hover:hover)` keep theirs). A forced state holds
on any element, a span as well as a button, alike in both builds.

With --app-css <file>, the app's own sheet (resets, a library's CSS) is shuffled with the others in
lines 2 and 4, which then compare every order against a reference where the sheet sits in the app's
layer (--app-layer, default `base`), declared before everything: what an app writes in
`@layer base { … }` must sit under every ccss rule whatever loads first. With --tag, elements are
drawn as that tag (`button`, which a reset names) instead of `div`.

Not a line: with --before <binary>, an earlier compiler's dev build is drawn on the same elements
and the (element, property) pairs it draws differently from this one's dev build are listed: what a
change to the compiler changes in what an author sees.

usage: python3 -I tools/cascade-check.py --ccss <binary> --src <dir with .ccss files> --out <dir>
       [--orders 20] [--seed 1] [--chrome google-chrome] [--before <binary>]
       [--app-css <file> [--app-layer base]] [--tag <element>]
Exits non-zero if any line misses. Keeps every page and raw result under --out.
"""
import argparse, datetime, json, os, platform, random, re, shutil, subprocess, sys

# State pseudo-classes forced as attributes (see the docstring), and the opposites written as their
# pair's negation so the two stay exclusive.
FORCED = ['focus-visible', 'focus-within', 'focus', 'hover', 'active', 'disabled', 'checked', 'indeterminate',
          'invalid', 'user-invalid', 'placeholder-shown', 'read-only', 'required', 'open', 'popover-open', 'target']
OPPOSITE = {'enabled': 'disabled', 'valid': 'invalid', 'user-valid': 'user-invalid', 'read-write': 'read-only',
            'optional': 'required'}
PSEUDO = re.compile(r'(?<!:):(' + '|'.join(sorted(FORCED + list(OPPOSITE), key=len, reverse=True)) + r')(?![\w(-])')


def force(css):
    """A sheet with its state pseudo-classes written as attributes, in rule selectors only."""
    def sel(m):
        return f':not([data-force-{OPPOSITE[m[1]]}])' if m[1] in OPPOSITE else f'[data-force-{m[1]}]'
    return re.sub(r'([^{};]*)\{', lambda m: (m[1] if m[1].lstrip().startswith('@') else PSEUDO.sub(sel, m[1])) + '{', css)


def forced(sheets):
    return [(f, force(css)) for f, css in sheets]

SH = {
    'margin': ['margin-top', 'margin-right', 'margin-bottom', 'margin-left'],
    'padding': ['padding-top', 'padding-right', 'padding-bottom', 'padding-left'],
    'inset': ['top', 'right', 'bottom', 'left'],
    'border': ['border-top-width', 'border-top-style', 'border-top-color', 'border-right-width',
               'border-right-style', 'border-right-color', 'border-bottom-width',
               'border-bottom-style', 'border-bottom-color', 'border-left-width',
               'border-left-style', 'border-left-color'],
    'border-width': ['border-top-width', 'border-right-width', 'border-bottom-width', 'border-left-width'],
    'border-color': ['border-top-color', 'border-right-color', 'border-bottom-color', 'border-left-color'],
    'border-style': ['border-top-style', 'border-right-style', 'border-bottom-style', 'border-left-style'],
    'border-top': ['border-top-width', 'border-top-style', 'border-top-color'],
    'border-right': ['border-right-width', 'border-right-style', 'border-right-color'],
    'border-bottom': ['border-bottom-width', 'border-bottom-style', 'border-bottom-color'],
    'border-left': ['border-left-width', 'border-left-style', 'border-left-color'],
    'border-radius': ['border-top-left-radius', 'border-top-right-radius',
                      'border-bottom-right-radius', 'border-bottom-left-radius'],
    'background': ['background-color', 'background-image', 'background-position', 'background-size',
                   'background-repeat', 'background-origin', 'background-clip', 'background-attachment'],
    'font': ['font-style', 'font-variant', 'font-weight', 'font-stretch', 'font-size', 'line-height', 'font-family'],
    'transition': ['transition-property', 'transition-duration', 'transition-timing-function', 'transition-delay'],
    'animation': ['animation-name', 'animation-duration', 'animation-timing-function', 'animation-delay',
                  'animation-iteration-count', 'animation-direction', 'animation-fill-mode'],
    'outline': ['outline-color', 'outline-style', 'outline-width'],
    'flex': ['flex-grow', 'flex-shrink', 'flex-basis'],
    'flex-flow': ['flex-direction', 'flex-wrap'],
    'gap': ['row-gap', 'column-gap'],
    'overflow': ['overflow-x', 'overflow-y'],
    'place-items': ['align-items', 'justify-items'],
    'place-content': ['align-content', 'justify-content'],
    'place-self': ['align-self', 'justify-self'],
    'text-decoration': ['text-decoration-line', 'text-decoration-style', 'text-decoration-color'],
    'grid-template': ['grid-template-rows', 'grid-template-columns', 'grid-template-areas'],
    'grid-area': ['grid-row-start', 'grid-column-start', 'grid-row-end', 'grid-column-end'],
    'grid-row': ['grid-row-start', 'grid-row-end'],
    'grid-column': ['grid-column-start', 'grid-column-end'],
    'list-style': ['list-style-type', 'list-style-position', 'list-style-image'],
}


def _color(m):
    s = m.group(0)
    if s.startswith('#'):
        h = s[1:]
        if len(h) in (3, 4):
            h = ''.join(c * 2 for c in h)
        r, g, b = (int(h[i:i + 2], 16) for i in (0, 2, 4))
        a = int(h[6:8], 16) / 255 if len(h) == 8 else 1.0
    else:
        xs = re.findall(r'[\d.]+%?', s)
        r, g, b = (round(float(x.rstrip('%')) * (2.55 if x.endswith('%') else 1)) for x in xs[:3])
        a = (float(xs[3].rstrip('%')) / (100 if xs[3].endswith('%') else 1)) if len(xs) > 3 else 1.0
    return f'rgba({r},{g},{b},{a:.2f})'


# a number and its unit, not inside a name (`h1`, `--duration-100`)
NUMBER = re.compile(r'(?<![\w.])(?<![\w-]-)(\d*\.\d+|\d+)(ms|s|[a-zA-Z]+|%)?(?![\w.%])')


def _number(m):
    x, unit = float(m[1]), (m[2] or '')
    if unit.lower() == 'ms':
        x, unit = x / 1000, 's'
    if x == 0 and unit.lower() in ('px', '%', 'em', 'rem'):
        unit = ''
    n = f'{round(x, 6):.6f}'.rstrip('0').rstrip('.')
    return (n[1:] if n.startswith('0.') else n) + unit


def norm(v):
    """A value as the minifier and the browser may spell it differently, made comparable:
    whitespace, colours (#rgb[a], rgb()/rgba(), a percentage alpha), times (130ms = .13s),
    numbers to 6 decimals without a leading zero (0.88888889 = .888889), zero lengths."""
    v = ' '.join(v.split()).replace('( ', '(').replace(' )', ')')
    v = re.sub(r'#[0-9a-fA-F]{3,8}\b|rgba?\([^()]*\)', _color, v)
    v = NUMBER.sub(_number, v)
    return v.replace(', ', ',').replace(' / ', '/').lower()


def sh(cmd, **kw):
    return subprocess.run(cmd, check=True, capture_output=True, text=True, **kw).stdout


def build(ccss, src, out, dev):
    """Whole-program build of every .ccss under src into out (mirroring the tree)."""
    files = sorted(os.path.relpath(os.path.join(d, f), src)
                   for d, _, fs in os.walk(src) for f in fs if f.endswith('.ccss'))
    jobs = ''.join(f'{f}\t{os.path.join(out, os.path.dirname(f))}\n' for f in files)
    # A production build writes its shared sheets (the layer order, the atom sheets, ccss.css)
    # at the output's root.
    args = [ccss, '--build', '--src-dir', '.'] + (['--dev'] if dev else ['--sheet-out', os.path.abspath(out)])
    res = subprocess.run(args, input=jobs, cwd=src, capture_output=True, text=True)
    bad = [l for l in res.stdout.splitlines() if l.startswith(('FAILED', 'ERR'))]
    if res.returncode or bad:
        sys.exit(f'build failed ({"dev" if dev else "prod"}): {res.stderr[:400]} {bad[:3]}')
    return files


LAYERS = 'ccss.layers.css'


ORDER = re.compile(r'@layer [^;{}]+;')


def bundled(sheets):
    """The sheets as one file, as a bundle ships them: every part of a whole-tree production build
    starts with the layer order, and the Vite plugin keeps one copy per emitted file, and joins
    the blocks of one layer that meet where two parts do (layer_blocks_joined)."""
    seen, out = set(), []
    for _, css in sheets:
        m = ORDER.match(css)
        if m and m.group(0) in seen:
            css = css[m.end():]
        elif m:
            seen.add(m.group(0))
        out.append(css)
    return layer_blocks_joined(''.join(out))


def top_level_end(css, i):
    """The end of the top-level item of `css` at `i`, a statement, a block or a comment: past its
    `;`, its `}` or its `*/`."""
    if css.startswith('/*', i):
        e = css.find('*/', i + 2)
        return len(css) if e < 0 else e + 2
    depth = 0
    while i < len(css):
        c = css[i]
        if c in '"\'':
            j = i + 1
            while j < len(css) and css[j] != c:
                j += 2 if css[j] == '\\' else 1
            i = j + 1
            continue
        if css.startswith('/*', i):
            e = css.find('*/', i + 2)
            i = len(css) if e < 0 else e + 2
            continue
        if c == '\\':
            i += 2
            continue
        if c == '{':
            depth += 1
        elif c == '}':
            depth -= 1
            if depth == 0:
                return i + 1
        elif c == ';' and depth == 0:
            return i + 1
        i += 1
    return len(css)


LAYER_BLOCK = re.compile(r'@layer\s+([^{};]+?)\s*\{')


def layer_blocks_joined(css):
    """`css` with each run of top-level `@layer <name> { … }` blocks of one name, with nothing but
    white space between them, as one block, as the Vite plugin writes each emitted file
    (`layerBlocksJoined`). An anonymous `@layer { … }` is a new layer each time, and is kept."""
    out, open_, i = [], None, 0
    while i < len(css):
        start = i
        while start < len(css) and css[start].isspace():
            start += 1
        if start == len(css):
            break
        end = top_level_end(css, start)
        item = css[start:end]
        m = LAYER_BLOCK.match(item)
        name = re.sub(r'\s+', '', m.group(1)) if m else None
        if name is not None and name == open_:
            out.append(item[m.end():-1])
        else:
            if open_ is not None:
                out.append('}')
            out.append(css[i:start])
            if name is not None and item.endswith('}'):
                out.append(item[:-1])
                open_ = name
            else:
                out.append(item)
                open_ = None
        i = end
    if open_ is not None:
        out.append('}')
    return ''.join(out) + css[i:]


# An `@property` rule that registers nothing, as the dev build writes it, outside the layers: with
# no descriptors (`@property --x {}`), or with only a `syntax` of `*` and an `inherits` of `true`,
# one per line (the compiler's `CssRule::registers_nothing`). Production leaves it out, so nothing
# measured holds it.
BARE_PROPERTY = re.compile(
    r"""^@property\b[^{};]*\{(?:\n  (?:syntax: *(?:"\s*\*\s*"|'\s*\*\s*')|inherits: *true) *;)*\n?\}\n""",
    re.M | re.I)


def css_files(out, files):
    """Each file's CSS, dependencies before dependents (the order its TS imports them). From a
    whole-tree production build, the parts a bundler imports, in that order: the layer order,
    then per file the atom sheets it's the first to need (its `.sheets.json`) and its own rules.
    Each part starts with the layer order itself. A dev build's `@property` rules that register
    nothing are left out (BARE_PROPERTY): a per-component output that shipped would leave them out
    too."""
    deps, text = {}, {}
    for f in files:
        stem = os.path.join(out, f[:-len('.ccss')])
        text[f] = BARE_PROPERTY.sub('', open(stem + '.utilities.css').read())
        ts = open(stem + '.ts').read()
        deps[f] = [os.path.normpath(os.path.join(os.path.dirname(f), m))
                   for m in re.findall(r'^import "([^"]+\.ccss)";', ts, re.M)]
    order, seen = [], set()
    def visit(f):
        if f in seen or f not in text:
            return
        seen.add(f)
        for d in deps[f]:
            visit(d)
        order.append(f)
    for f in files:
        visit(f)
    if not os.path.exists(os.path.join(out, LAYERS)):
        return [(f, text[f]) for f in order]
    parts, seen = [(LAYERS, open(os.path.join(out, LAYERS)).read())], {LAYERS}
    for f in order:
        for sheet in json.load(open(os.path.join(out, f[:-len('.ccss')]) + '.sheets.json')):
            name = os.path.basename(sheet)
            if name not in seen:
                seen.add(name)
                parts.append((name, open(sheet).read()))
        parts.append((f, text[f]))
    return parts


def js_order(keys):
    """The order a JS object iterates its keys: integer-like ones ascending, then as written."""
    ints = sorted((int(k), k) for k in keys if re.fullmatch(r'0|[1-9]\d*', k) and int(k) < 2**32 - 1)
    return [k for _, k in ints] + [k for k in keys if k not in {k_ for _, k_ in ints}]


def chained(body, on):
    """The classes a def's `chain` lists add (the runtime's rule: per list, the last entry whose
    slot is on), for the slots in `on`."""
    out = []
    cm = re.search(r'\n  chain: \[\n(.*?)\n  \],', body, re.S)
    for line in (cm.group(1).splitlines() if cm else []):
        items = re.findall(r'(\d+), "([^"]*)"', line)
        w = ''
        for slot, cls in items:
            if int(slot) in on:
                w = cls
        out += w.split()
    return out


def units(out, files):
    """(key, class list) for every class list an element can carry, keyed alike in both builds:
    the base, and the base with each option, with what the def's chains add."""
    result = []
    for f in files:
        ts = open(os.path.join(out, f[:-len('.ccss')]) + '.ts').read()
        for name, s in re.findall(r'export const (\w+Styles)\s*=\s*"([^"]*)"', ts):
            result.append((f'{f}:{name}', s.split()))
        for m in re.finditer(r'export const (_\w+) = \{(.*?)\n\};', ts, re.S):
            name, body = m.groups()
            b = re.search(r'base:\s*"([^"]*)"', body)
            base = b.group(1).split() if b else []
            result.append((f'{f}:{name}', base + chained(body, {0})))
            vm = re.search(r'variants:\s*\{(.*?)\n  \},', body, re.S)
            groups = []
            if vm:
                for g in re.finditer(r'["\']?([\w-]+)["\']?:\s*\{([^{}]*)\}', vm.group(1)):
                    groups.append((g.group(1), dict(re.findall(r'["\']?([\w-]+)["\']?:\s*"([^"]*)"', g.group(2)))))
            slot = 1
            for gname, opts in sorted(groups, key=lambda g: js_order([x for x, _ in groups]).index(g[0])):
                for o in js_order(list(opts)):
                    result.append((f'{f}:{name}.{gname}={o}', base + opts[o].split() + chained(body, {0, slot})))
                    slot += 1
    return result


def rules_of(css):
    """(media, selector, declarations) for every style rule, with @media unwrapped."""
    out, pos = [], 0
    while pos < len(css):
        m = re.compile(r'\s*@(media|layer|supports)([^{;]*)\{').match(css, pos)
        if m:
            d, j = 1, m.end()
            while d and j < len(css):
                d += {'{': 1, '}': -1}.get(css[j], 0)
                j += 1
            inner = rules_of(css[m.end():j - 1])
            media = m.group(2).strip() if m.group(1) == 'media' else ''
            out += [(media or im, s, b) for im, s, b in inner]
            pos = j
            continue
        m = re.compile(r'\s*@[^{;]*;').match(css, pos)
        if m:
            pos = m.end()
            continue
        m = re.compile(r'\s*(@keyframes[^{]*\{(?:[^{}]*\{[^}]*\})*\s*\})').match(css, pos)
        if m:
            pos = m.end()
            continue
        m = re.compile(r'\s*([^{}@]+)\{([^}]*)\}').match(css, pos)
        if m:
            for sel in m.group(1).split(','):
                out.append(('', ' '.join(sel.split()), m.group(2)))
            pos = m.end()
            continue
        pos += 1
    return out


def decls(body):
    """(property, value) pairs, splitting on ; outside brackets."""
    out, depth, cur = [], 0, ''
    for ch in body + ';':
        if ch in '([':
            depth += 1
        elif ch in ')]':
            depth -= 1
        if ch == ';' and depth == 0:
            if ':' in cur:
                k, v = cur.split(':', 1)
                out.append((k.strip().lower(), v.replace('!important', '').strip()))
            cur = ''
        else:
            cur += ch
    return out


def elements(unit_list, prod_rules, dev_class_lists):
    """Elements to render: each class list at rest and in the attribute states its rules name."""
    by_class = {}
    for media, sel, body in prod_rules:
        # a state rule may carry a guard (`.a[data-x]:not([data-y])`, `:where(:not(…))` on an
        # !important one, an item naming an option's class): its states are rendered too
        m = re.fullmatch(r'\.([\w-]+)((?:\[[^\]]+\])*)(?:(?::where\()?:not\(([^()]*)\)\)?)?', sel)
        if m and not media:
            guard = re.findall(r'\[[^\]]+\]', m.group(3) or '')
            by_class.setdefault(m.group(1), []).append((m.group(2), [k for k, _ in decls(body)], guard))
    els = []
    for key, classes in unit_list:
        if key not in dev_class_lists:
            continue
        props, states = set(), set()
        for c in classes:
            for suffix, ks, guard in by_class.get(c, []):
                props.update(ks)
                if suffix:
                    states.add(suffix)
                states.update(guard)
        if not props:
            continue
        expanded = sorted(set(p for k in props for p in ([k] + SH.get(k, []))))
        attr_sets = [[]] + [[s] for s in sorted(states)]
        if len(states) > 1:
            attr_sets.append(sorted(states))
        for attrs in attr_sets:
            parsed = []
            for s in attrs:
                for a in re.findall(r'\[([\w-]+)(?:="?([^"\]]*)"?)?\]', s):
                    parsed.append([a[0], a[1]])
            els.append({'key': key + ''.join(attrs), 'prod': classes, 'dev': dev_class_lists[key],
                        'attrs': parsed, 'props': expanded})
    return els


PAGE = r'''<!doctype html><html><head><meta charset="utf-8">%SHEETS%</head><body><div id="root"></div>
<pre id="out"></pre><pre id="blind"></pre><script>
const SPEC = %SPEC%;
function replaceVars(v, pick) {
  let out = '', i = 0;
  while (i < v.length) {
    const j = v.indexOf('var(', i);
    if (j < 0) { out += v.slice(i); break; }
    out += v.slice(i, j);
    let d = 1, k = j + 4;
    while (k < v.length && d) { if (v[k] === '(') d++; else if (v[k] === ')') d--; k++; }
    const name = (v.slice(j + 4, k - 1).split(',')[0] || '').trim();
    out += pick(name);
    i = k;
  }
  return out;
}
// A colour of its own for each index up to 65,536 (red alone repeats every 256).
const rgb = i => `rgb(${(i * 37) % 256} ${(i * 91) % 256} ${(Math.floor(i / 256) * 97 + i * 53 + 7) % 256})`;
const TYPES = [
  rgb,
  i => `${i + 1}.25px`, i => `${i + 1}ms`, i => `${i + 1}.5`, i => `${i + 1}.5%`, i => `${i + 1}deg`,
  i => `${i + 1}`, i => `0 0 ${i + 1}px ${rgb(i)}`, i => `blur(${i + 1}px)`, i => `v${i}`,
];
const names = [...new Set(SPEC.uses.map(u => u.name))];
const type = Object.fromEntries(names.map(n => [n, 0]));
const idx = Object.fromEntries(names.map((n, i) => [n, i]));
const value = n => n in SPEC.own ? SPEC.own[n] : (n in type ? TYPES[type[n]](idx[n]) : '0');
for (let pass = 0; pass < 3; pass++) {
  for (const n of names) {
    const uses = SPEC.uses.filter(u => u.name === n && !u.prop.startsWith('--'));
    // The type valid in the most of its uses: one use beside a variable no type fits yet
    // must not leave it with a value valid nowhere.
    let best = 0, most = -1;
    for (let t = 0; t < TYPES.length; t++) {
      type[n] = t;
      const ok = uses.filter(u => CSS.supports(u.prop, replaceVars(u.value, value))).length;
      if (ok > most) [best, most] = [t, ok];
      if (ok === uses.length) break;
    }
    type[n] = best;
  }
}
const fill = document.createElement('style');
fill.textContent = ':root:root:root:root{' + names.map(n => `${n}:${value(n)}`).join(';') + '}';
document.head.appendChild(fill);
const root = document.getElementById('root');
const made = SPEC.elements.map(e => {
  const host = document.createElement('div');
  // Each element in a box of its own, so a used value (top: auto, a percentage) can't depend on
  // what the elements before it drew.
  host.style.cssText = 'position:relative;contain:strict;width:400px;height:300px';
  const el = document.createElement(e.tag || 'div');
  el.className = e.classes.join(' ');
  for (const [k, v] of e.attrs) el.setAttribute(k, v);
  host.appendChild(el);
  let child = null;
  if (e.child) { child = document.createElement(e.child.tag); if (e.child.classes) child.className = e.child.classes.join(' '); el.appendChild(child); }
  root.appendChild(host);
  let twin = null;
  if (e.expect) {
    const h2 = host.cloneNode(true); root.appendChild(h2);
    twin = e.child ? h2.firstChild.firstChild : h2.firstChild;
    // As written: the twin has the element's classes, so a var() resolves as it does in the
    // rule, to a value the element's own rules may set (Spectrum CSS's tray sets the custom
    // property its landscape rule reads); the root's filler would be another value.
    for (const [p, v] of e.expect) twin.style.setProperty(p, v);
  }
  return [e, e.child ? child : el, twin];
});
const res = {};
for (const [e, el, twin] of made) {
  const cs = getComputedStyle(el), r = {};
  for (const p of e.props) r[p] = cs.getPropertyValue(p);
  if (twin) {
    const tw = getComputedStyle(twin), want = {};
    for (const p of e.props) want[p] = tw.getPropertyValue(p);
    res[e.key] = { got: r, want, media: matchMedia(e.media).matches };
  } else res[e.key] = r;
}
// The variables no filler type fits in every use: a conflict between two of them can be
// invisible (both invalid, both computing to the same fallback), so the run reports them.
document.getElementById('out').textContent = JSON.stringify(res);
document.getElementById('blind').textContent = JSON.stringify(names.filter(n =>
  !SPEC.uses.filter(u => u.name === n && !u.prop.startsWith('--')).every(u => CSS.supports(u.prop, replaceVars(u.value, value)))));
</script></body></html>'''


BLIND = set()  # custom properties some page couldn't give a value valid in all their uses


def render(chrome, out, name, sheets, spec, size='1200,900'):
    page = PAGE.replace('%SHEETS%', ''.join(
        f'<style data-file="{f}">{css}</style>' for f, css in sheets))
    page = page.replace('%SPEC%', json.dumps(spec).replace('</', '<\\/'))
    path = os.path.join(out, name + '.html')
    open(path, 'w').write(page)
    dom = subprocess.run([chrome, '--headless=new', '--disable-gpu', '--no-sandbox',
                          '--force-prefers-reduced-motion', f'--window-size={size}',
                          f'--user-data-dir={os.path.join(out, "chrome-profile")}',
                          '--dump-dom', 'file://' + os.path.abspath(path)],
                         capture_output=True, text=True, timeout=600).stdout
    m = re.search(r'<pre id="out">(.*?)</pre>', dom, re.S)
    if not m or not m.group(1).strip():
        sys.exit(f'{name}: the page produced no result ({path})')
    import html
    res = json.loads(html.unescape(m.group(1)))
    json.dump(res, open(os.path.join(out, name + '.json'), 'w'), indent=0)
    b = re.search(r'<pre id="blind">(.*?)</pre>', dom, re.S)
    BLIND.update(json.loads(html.unescape(b.group(1))) if b and b.group(1).strip() else [])
    return res


def declared_unconditionally(css):
    """The custom properties a sheet declares outside @media, @supports and @container (a hook
    such as --highcontrast-x, declared under forced-colors only, is undefined on a page)."""
    out, stack, start = set(), [], 0
    for m in re.finditer(r'[{};]', css):
        chunk = css[start:m.start()]
        start = m.end()
        if m[0] == '{':
            stack.append(bool(re.match(r'\s*@(media|supports|container)\b', chunk)))
        elif m[0] == '}':
            if not any(stack):
                d = re.match(r'\s*(--[\w-]+)\s*:', chunk)
                if d:
                    out.add(d[1])
            if stack:
                stack.pop()
        elif not any(stack):
            d = re.match(r'\s*(--[\w-]+)\s*:', chunk)
            if d:
                out.add(d[1])
    return out


def declared_uses(sheets):
    """var_uses(), kept to the custom properties some sheet declares unconditionally."""
    declared = set().union(*(declared_unconditionally(css) for _, css in sheets))
    return [u for u in var_uses(sheets) if u['name'] in declared]


def written_out(src, prod_sheets, dev_sheets):
    """The variables production wrote out as their values (ccss.json's "inline"), each with the value
    the dev build's themes set it to."""
    config = os.path.join(src, 'ccss.json')
    if not os.path.exists(config) or json.load(open(config)).get('inline', 'none') == 'none':
        return {}
    named = set(re.findall(r'--[\w-]+', ''.join(css for _, css in prod_sheets)))
    gone = {u['name'] for u in var_uses(dev_sheets)} - named
    values = {n: set() for n in gone}
    for _, css in dev_sheets:
        for _, _, body in rules_of(css):
            for k, v in decls(body):
                if k in gone:
                    values[k].add(v)
    apart = {n: sorted(v) for n, v in values.items() if len(v) != 1}
    if apart:
        sys.exit(f'production wrote out {len(apart)} variables the themes set to no one value: {dict(list(apart.items())[:5])}')
    return {n: v.pop() for n, v in values.items()}


def var_uses(sheets):
    uses, seen = [], set()
    for _, css in sheets:
        for _, _, body in rules_of(css):
            for k, v in decls(body):
                for n in re.findall(r'var\(\s*(--[\w-]+)', v):
                    if (n, k, v) not in seen:
                        seen.add((n, k, v))
                        uses.append({'name': n, 'prop': k, 'value': v})
    return uses


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--ccss', required=True)
    ap.add_argument('--src', required=True)
    ap.add_argument('--out', required=True)
    ap.add_argument('--orders', type=int, default=20)
    ap.add_argument('--seed', type=int, default=1)
    ap.add_argument('--chrome', default='google-chrome')
    ap.add_argument('--before', help="an earlier compiler, whose dev build is drawn on the same elements")
    ap.add_argument('--app-css', help="the app's own sheet, shuffled with ccss's in lines 2 and 4")
    ap.add_argument('--app-layer', default='base', help="the layer the app's sheet belongs under ccss's in")
    ap.add_argument('--tag', help='draw each element as this tag (default div)')
    ap.add_argument('--fill', choices=['all', 'declared'], default='all',
                    help='which custom properties get a filler value: all used, or only those some sheet declares')
    a = ap.parse_args()
    out = os.path.abspath(a.out)
    shutil.rmtree(out, ignore_errors=True)
    os.makedirs(out)
    ccss = os.path.abspath(a.ccss)
    meta = {
        'date': datetime.datetime.now().astimezone().isoformat(timespec='seconds'),
        'machine': platform.node(), 'kernel': platform.release(),
        'cpu': next((l.split(':', 1)[1].strip() for l in open('/proc/cpuinfo') if l.startswith('model name')), ''),
        'ccss': ccss, 'ccss_sha256': sh(['sha256sum', ccss]).split()[0],
        'chrome': sh([a.chrome, '--version']).strip(), 'src': os.path.abspath(a.src),
        'commit': subprocess.run(['git', 'describe', '--always', '--dirty'], capture_output=True, text=True,
                                 cwd=os.path.dirname(os.path.abspath(__file__))).stdout.strip(),
    }
    files = build(ccss, a.src, os.path.join(out, 'prod'), dev=False)
    build(ccss, a.src, os.path.join(out, 'dev'), dev=True)
    prod_sheets = forced(css_files(os.path.join(out, 'prod'), files))
    dev_sheets = forced(css_files(os.path.join(out, 'dev'), files))
    prod_units = units(os.path.join(out, 'prod'), files)
    dev_units = dict(units(os.path.join(out, 'dev'), files))
    prod_rules = [r for _, css in prod_sheets for r in rules_of(css)]
    els = elements(prod_units, prod_rules, dev_units)
    uses = (declared_uses if a.fill == 'declared' else var_uses)(prod_sheets + dev_sheets)
    own = written_out(a.src, prod_sheets, dev_sheets)
    meta.update(files=len(files), written_out=len(own), class_lists=len(prod_units), elements=len(els), vars=len(set(u['name'] for u in uses)),
                fill=a.fill, app_css=a.app_css and os.path.abspath(a.app_css), tag=a.tag)
    app = None
    if a.app_css:
        # an @import is fetched by a page; this one is drawn offline
        imp = r'''@import\s+(?:url\((?:"[^"]*"|'[^']*'|[^)]*)\)|"[^"]*"|'[^']*')[^;]*;'''
        app = forced([('app', re.sub(imp, '', open(a.app_css).read()))])[0]

    def spec(which):
        return {'uses': uses, 'own': own, 'elements': [{'key': e['key'], 'classes': e[which], 'attrs': e['attrs'],
                                            'props': e['props'], **({'tag': a.tag} if a.tag else {})} for e in els]}

    # Line 1: production against dev.
    prod = render(a.chrome, out, 'line1-prod', prod_sheets, spec('prod'))
    dev = render(a.chrome, out, 'line1-dev', dev_sheets, spec('dev'))
    diff1 = [(k, p, dev[k][p], prod[k][p]) for k in dev for p in dev[k] if norm(prod[k][p]) != norm(dev[k][p])]

    # Not a line: the earlier compiler's dev build on the same elements (dev class names don't
    # depend on the compiler's version).
    before = []
    if a.before:
        bb = os.path.abspath(a.before)
        meta['before'], meta['before_sha256'] = bb, sh(['sha256sum', bb]).split()[0]
        build(bb, a.src, os.path.join(out, 'before-dev'), dev=True)
        old = render(a.chrome, out, 'before-dev', forced(css_files(os.path.join(out, 'before-dev'), files)), spec('dev'))
        before = [(k, p, old[k][p], dev[k][p]) for k in dev for p in dev[k] if norm(old[k][p]) != norm(dev[k][p])]

    # Line 2: production, sheets shuffled. Line 4: the dev build shuffled the same way, which
    # has one answer too since `@compose` ties go to the target listed later, in dev as in
    # production, so line 1 leaves nothing out.
    def shuffled_runs(name, sheets, which, base):
        rng = random.Random(a.seed)
        vary = {}
        for i in range(a.orders):
            # Every sheet, the layer order's too: a route's chunk can load before the one that
            # holds it (every part starts with the order, so whichever loads first holds it).
            order = list(sheets)
            rng.shuffle(order)
            res = render(a.chrome, out, f'{name}-order{i:02}', order, spec(which))
            for k in res:
                for p in res[k]:
                    if norm(res[k][p]) != norm(base[k][p]):
                        vary.setdefault((k, p), set()).update({base[k][p], res[k][p]})
        return vary
    if app:
        # the reference: the app's sheet in its layer, declared before every other
        ref = [('app-order', f'@layer {a.app_layer};'), ('app-ref', f'@layer {a.app_layer}{{{app[1]}}}')]
        varying = shuffled_runs('line2', prod_sheets + [app], 'prod', render(a.chrome, out, 'line2-ref', ref + prod_sheets, spec('prod')))
        dev_varying = shuffled_runs('dev', dev_sheets + [app], 'dev', render(a.chrome, out, 'dev-ref', ref + dev_sheets, spec('dev')))
    else:
        varying = shuffled_runs('line2', prod_sheets, 'prod', prod)
        dev_varying = shuffled_runs('dev', dev_sheets, 'dev', dev)
    ambiguous = [d for d in diff1 if (d[0], d[1]) in dev_varying]

    # Line 3: every @media rule naming a component, in both builds.
    class_unit = {}
    for key, classes in dev_units.items():
        if '.' in key.split(':', 1)[1] or '[' in key:
            continue
        for c in classes:
            class_unit.setdefault(c, key)
    prod_by_key = dict(prod_units)
    # Each build is checked against its own declarations: the minifier may
    # rewrite a value into an equivalent one the browser reports differently
    # (`linear-gradient(0deg, a 0%, b 62%)` as `linear-gradient(b 38%, a 100%)`).
    # A whole-tree production build renames classes: its rules are matched by their source names.
    names_file = os.path.join(out, 'prod', 'ccss.names.json')
    names = json.load(open(names_file)) if os.path.exists(names_file) else {}
    prod_media = {}
    for f, css in prod_sheets:
        for media, sel, body in rules_of(css):
            sel = re.sub(r'\.(-?[A-Za-z_][\w-]*)', lambda m: '.' + names.get(m[1], m[1]), sel)
            if media:
                ds = decls(body)
                prod_media.setdefault((sel, tuple(k for k, _ in ds)), []).append(ds)
    checks, skipped = [], []
    for f, css in dev_sheets:
        for media, sel, body in rules_of(css):
            if not media or 'prefers-reduced-motion: no-preference' in media:
                continue
            m = re.fullmatch(r'((?:\.[\w-]+)+)(?: ([a-z]+|\.[\w-]+))?', sel)
            lead = re.findall(r'\.([\w-]+)', m.group(1)) if m else []
            if not m or not all(c in class_unit for c in lead):
                skipped.append(f'{f} @media {media} {{ {sel} }}')
                continue
            key = class_unit[lead[0]]
            child = m.group(2)
            ds = decls(body)
            expect = [(k, v) for k, v in ds]
            same = prod_media.get((sel, tuple(k for k, _ in ds))) or [ds]
            props = sorted(set(p for k, _ in ds for p in ([k] + SH.get(k, []))))
            checks.append({'key': f'{f} @media {media} {{ {sel} }}', 'unit': key, 'media': media,
                           'child': child, 'expect': expect, 'expect_prod': same.pop(0) if len(same) > 1 else same[0],
                           'props': props})
    misses3 = {}
    for which, units_of in (('dev', dev_units), ('prod', prod_by_key)):
        for size in ('420,860', '1600,900'):
            elist = []
            for c in checks:
                ch = None
                if c['child']:
                    ch = {'tag': 'span'} if c['child'].startswith('.') else {'tag': c['child']}
                    if c['child'].startswith('.'):
                        ck = class_unit.get(c['child'][1:])
                        if not ck:
                            continue
                        ch['classes'] = units_of[ck]
                elist.append({'key': c['key'], 'classes': units_of[c['unit']], 'attrs': [], 'props': c['props'],
                              'child': ch, 'expect': c['expect_prod'] if which == 'prod' else c['expect'],
                              'media': c['media']})
            sheets = prod_sheets if which == 'prod' else dev_sheets
            res = render(a.chrome, out, f'line3-{which}-{size.replace(",", "x")}', sheets,
                         {'uses': uses, 'own': own, 'elements': elist}, size=size)
            for k, r in res.items():
                if r['media'] and any(norm(r['got'][p]) != norm(r['want'][p]) for p in r['want']):
                    misses3.setdefault(k, set()).add(which)

    lines = [
        ('1', 'production draws what dev draws: (element, property) pairs that differ', len(diff1), 0),
        ('2', f'no style depends on sheet order{", the app's sheet under ccss's" if app else ""}: (element, property) pairs'
              f' varying over {a.orders} orders', len(varying), 0),
        ('3', 'every media query takes effect: @media rules that miss, in either build', len(misses3), 0),
        ('4', f'dev draws one thing in every sheet order{", the app's sheet under ccss's" if app else ""}: (element, property)'
              f' pairs varying over {a.orders} orders',
         len(dev_varying), 0),
    ]
    report = {'meta': meta, 'lines': [{'line': n, 'what': w, 'measured': v, 'required': r, 'pass': v <= r} for n, w, v, r in lines],
              'line1_diffs': [{'element': k, 'property': p, 'dev': d, 'prod': q} for k, p, d, q in diff1],
              'dev_order_dependent': [{'element': k, 'property': p, 'values': sorted(v)} for (k, p), v in sorted(dev_varying.items())],
              'line1_where_dev_varies': [{'element': k, 'property': p, 'dev': d, 'prod': q} for k, p, d, q in ambiguous],
              'line2_varying': [{'element': k, 'property': p, 'values': sorted(v)} for (k, p), v in sorted(varying.items())],
              'line3_misses': [{'rule': k, 'builds': sorted(v)} for k, v in sorted(misses3.items())],
              'before_diffs': [{'element': k, 'property': p, 'before': o, 'dev': d} for k, p, o, d in before],
              'line3_checked': len(checks), 'line3_skipped': skipped, 'untyped_vars': sorted(BLIND)}
    json.dump(report, open(os.path.join(out, 'report.json'), 'w'), indent=1)
    print(f"cascade-check {meta['date']} {meta['machine']} ({meta['cpu']}, {meta['kernel']}), harness at {meta['commit']},"
          f" ccss {meta['ccss_sha256'][:12]}, {meta['chrome']}")
    print(f"corpus {meta['src']}: {meta['files']} files, {meta['class_lists']} class lists, {meta['elements']} elements, {meta['vars']} custom properties"
          + (f", {meta['written_out']} written out as their values" if meta['written_out'] else ''))
    for n, w, v, r in lines:
        print(f"  line {n}: {w}: {v} (required {r}) {'PASS' if v <= r else 'FAIL'}")
    print(f"  line 3 covered {len(checks)} @media rules, skipped {len(skipped)} (selectors it can't build an element for:"
          f" {'; '.join(skipped) or 'none'})")
    elements_dev = sorted(set(k.split('[')[0] for k, _ in dev_varying))
    if dev_varying:
        print(f"  line 4's pairs are on {len(elements_dev)} class lists: {', '.join(elements_dev)};"
              f" production differs from dev's first order on {len(ambiguous)} of them (counted in line 1)")
    if app and varying:
        at_rest = {(k.split('[')[0], p) for k, p in varying}
        by_prop = {}
        for _, p in at_rest:
            by_prop[p] = by_prop.get(p, 0) + 1
        print(f"  line 2's pairs are {len(at_rest)} (class list, property) pairs on {len(set(k for k, _ in at_rest))} class lists;"
              f" by property: {', '.join(f'{p} {n}' for p, n in sorted(by_prop.items(), key=lambda x: -x[1]))}")
    print(f"  not covered: {len(BLIND)} of {meta['vars']} custom properties have no filler value valid in every use"
          f" (a conflict between two of them can compute alike in both builds){': ' + ', '.join(sorted(BLIND)) if BLIND else ''}")
    if a.before:
        print(f"  not a line: against {meta['before_sha256'][:12]}'s dev build, (element, property) pairs drawn"
              f" differently: {len(before)}")
        for k, p, o, d in before[:20]:
            print(f"    {k} {p}: {o} -> {d}")
    print(f"  raw results: {out}/report.json")
    sys.exit(0 if all(v <= r for _, _, v, r in lines) else 1)


if __name__ == '__main__':
    main()
