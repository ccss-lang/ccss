#!/usr/bin/env python3
"""Spectrum 2 against ccss on Spectrum 2's own design: bytes, and whether the port draws the same.

CONTRIBUTING.md's contract lines 1 and 2. Written to choose the output production ships, so beside
the compiler's builds it measures prototypes made here from them (short names, grouping into
utility classes, linting, a chain per property); line 1 holds the production build to one of these.

1. Spectrum 2's dist is bundled to one sheet (esbuild) and ported by s2-port.py three times:
   theme colors written in place as light-dark() (as Spectrum 2 ships them); as theme variables,
   one per declaration (as @inject mints them); and as theme variables, one per light/dark pair
   (as a design system's tokens name them).
2. Each port is built by ccss (dev and production) and measured as CSS plus every byte of
   JavaScript that picks classes: the generated modules and the runtime, bundled and minified.
   Call sites are left out on both sides. Rows:
     compiler: production build, as shipped (in every run, --quick too)
     compiler today: one class per component (the dev build)
     atomic, as shipped, nested rules in variants fixed
         for a compiler whose production resolver leaves out a class that the production CSS
         names (a rule nested in a variant then never applies): this row adds those classes.
         The compiler's resolver has them, so the row is the production build's
     one class per component, short names
     atomic, one sheet, short names
     grouped, short names          the design under test
     prototype: each declaration once   (+ grouped)
         from the dev build: every rule on its own element becomes one class per declaration,
         written once, in layers taken from the order the dev build gives each pair of
         declarations that can meet on one element; a declaration that would sit both above and
         below another is written again, per component, then per slot
     floor: every declaration once, order not kept   (+ grouped)
         the same classes written once each in one layer: the bytes no atomic output can go
         under with these strings; it draws wrongly
   "Short names": classes, layer names and theme variables renamed to the shortest names,
   most-used first. "Grouped": size-check's prototype (atoms with the same set of class strings
   merged into one class). All but the first three rows are prototypes over the compiler's
   output; its own short names, grouping and chains are in the first.
3. Spectrum 2's side: its sheet with each rule once (what an app's bundler would ship), minus the
   rules no style's classes hold, plus its style functions, static class strings and mergeStyles.
4. The drawing check: for every style and a spread of prop combinations (none, each option, each
   pair, random), the winning declaration for every (at-rule, selector after the class, property)
   is worked out on both sides from their own sheets and cascade layers, and compared; theme
   variables are substituted with their light and dark values. Spectrum 2's classes come from its
   style function read by s2-port.py (not run); ccss's come from its generated resolvers, run in
   node. Values are compared minified and without whitespace. Each row is also compared with the
   dev build case by case: a difference there is the compiler's or a prototype's, not the port's.
   Keys a later else-branch sets that an earlier one doesn't are counted apart: Spectrum 2 drops
   them when both conditions hold, and ccss has no way to say "unless".

Usage: s2-check.py --s2 <package dir> --esbuild <bin> --ccss <bin> --runtime <runtime index.ts>
                   --out <work dir>
"""
import argparse, collections, datetime, gzip, importlib.util, json, os, platform, random, re
import shutil, subprocess, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, file))
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


sc = load('size_check', 'size-check.py')
vc = load('variant_check', 'variant-check.py')
sp = load('s2_port', 's2-port.py')
sl = load('s2_libs', 's2-libs.py')
cc = sc.cc
ESBUILD = None


def gz(b):
    return len(gzip.compress(b if isinstance(b, bytes) else b.encode(), 9, mtime=0))


def esb(args, **kw):
    r = subprocess.run([ESBUILD] + args + ['--log-level=error'], capture_output=True, text=True, **kw)
    if r.returncode:
        sys.exit(f'esbuild failed: {r.stderr[:800]}')
    return r.stdout


# ---------------------------------------------------------------- Spectrum 2's side

def bundle_s2(pkg, work):
    os.makedirs(work, exist_ok=True)
    entry = os.path.join(work, 'entry.mjs')
    open(entry, 'w').write(f"export * from '{os.path.join(pkg, 'dist/exports/index.mjs')}';\n")
    out = os.path.join(work, 'bundle')
    shutil.rmtree(out, ignore_errors=True)
    loaders = [f'--loader:.{x}=empty' for x in ('svg', 'png', 'gif', 'jpg', 'woff', 'woff2', 'ttf')]
    esb([entry, '--bundle', '--minify', '--format=esm', '--packages=external', '--outdir=' + out,
         '--define:process.env.NODE_ENV="production"'] + loaders)
    return os.path.join(out, 'entry.css'), os.path.join(out, 'entry.js')


def s2_js(pkg, ref, work):
    """Spectrum 2's class-choosing JS: its style functions and static class strings, and the
    mergeStyles runtime its components import, bundled and minified as one module."""
    entry = os.path.join(work, 's2-js-entry.mjs')
    styles = open(os.path.join(ref, 's2-styles.js')).read()
    runtime = os.path.join(pkg, 'icons', 'runtime.mjs')
    uses_runtime = subprocess.run(['grep', '-rl', 'icons/runtime.mjs', os.path.join(pkg, 'dist', 'private')],
                                  capture_output=True, text=True).stdout.split()
    head = f"import {{mergeStyles}} from '{runtime}';\nglobalThis.__m = mergeStyles;\n" if uses_runtime else ''
    open(entry, 'w').write(head + styles)
    js = esb([entry, '--bundle', '--minify', '--format=esm', '--packages=external'])
    return js, len(uses_runtime)


# ---------------------------------------------------------------- the features, as prototypes

A = 'abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ'
B = A + '0123456789_-'


def short_names(taken):
    i = 0
    while True:
        n, s = i, A[i % 52]
        n //= 52
        while n:
            n -= 1
            s += B[n % 64]
            n //= 64
        i += 1
        if s not in taken:
            yield s


LAYER = re.compile(r'@layer\s+([^{;]+)')
CLASS = re.compile(r'\.(-?[A-Za-z_][\w-]*)')
TVAR = re.compile(r'--t-[\w-]+')


def short(css, strings):
    """Classes (most used first), layer names (segment by segment, so nesting is kept) and theme
    variables renamed short. Returns (css, token map for strings)."""
    use = collections.Counter(t for s in strings for t in s.split())
    taken = set(CLASS.findall(css)) - set(use)
    gen = short_names(taken)
    m = {t: next(gen) for t, _ in use.most_common()}
    css = CLASS.sub(lambda x: '.' + m.get(x.group(1), x.group(1)), css)
    segs = collections.Counter()
    for names in LAYER.findall(css):
        for n in names.split(','):
            segs.update(s for s in n.strip().split('.') if s)
    gen = short_names(set())
    sm = {s: next(gen) for s, _ in segs.most_common()}
    css = LAYER.sub(lambda x: '@layer ' + ','.join('.'.join(sm.get(s, s) for s in n.strip().split('.'))
                                                   for n in x.group(1).split(',')), css)
    tv = collections.Counter(TVAR.findall(css))
    if tv:
        others = set(re.findall(r'--[\w-]+', css)) - set(tv)
        gen = short_names({o[2:] for o in others})
        vm = {v: '--' + next(gen) for v, _ in tv.most_common()}
        css = TVAR.sub(lambda x: vm[x.group(0)], css)
    return css, m


SDECL = re.compile(r'(export const \w+Styles\s*=\s*")([^"]*)(")')
OBJ = re.compile(r'(export const _\w+ = \{)(.*?)(\n\};)', re.S)
INNER = re.compile(r'(:\s*")([^"]*)(")')


WHEN = re.compile(r'(when:\s*\{[^}]*\})')
ARR = re.compile(r'(\[\s*")([^"]*)(")')        # a class string opening an `unless` group


def class_strings(out, files):
    """The class strings the TS modules hold, in path order. Like size-check's ts_strings, but a
    compound's `when` holds option values, not classes: those are left out."""
    strs = []
    for f in files:
        ts = open(os.path.join(out, f[:-len('.ccss')]) + '.ts').read()
        strs += [m.group(2) for m in SDECL.finditer(ts)]
        for m in OBJ.finditer(ts):
            b = WHEN.sub('', m.group(2))
            strs += [n.group(2) for n in INNER.finditer(b)] + [n.group(2) for n in ARR.finditer(b)]
            strs += [x.group(2) for c_ in CHAIN_SEC.finditer(b) for x in STR.finditer(c_.group(2)) if x.group(2)]
    return strs


def rewrite_ts(ts, f):
    """The module with every class string (as class_strings reads them) mapped by f."""
    ts = SDECL.sub(lambda m: m.group(1) + f(m.group(2)) + m.group(3), ts)

    def body(b):
        parts = WHEN.split(b)
        sub = lambda n: n.group(1) + f(n.group(2)) + n.group(3)
        chain = lambda m: m.group(1) + STR.sub(sub, m.group(2)) + m.group(3)
        return ''.join(p if i % 2 else CHAIN_SEC.sub(chain, ARR.sub(sub, INNER.sub(sub, p)))
                       for i, p in enumerate(parts))
    return OBJ.sub(lambda m: m.group(1) + body(m.group(2)) + m.group(3), ts)


def with_markers(dev_dir, prod_dir, files, prod_mods, prod_css):
    """Production modules with the classes a rule nested in a variant needs: each production string
    gets the dev classes at its place that the production CSS names and it lacks (none, from a
    compiler whose resolver adds them). Returns (modules, strings, classes added)."""
    needed = set(CLASS.findall(prod_css))
    mods, strs, added = {}, [], set()
    for f in files:
        pairs = iter(zip(class_strings(dev_dir, [f]), class_strings(prod_dir, [f])))

        def fx(s):
            d, p = next(pairs)
            assert p == s, (f, p, s)
            extra = [t for t in d.split() if t in needed and t not in p.split()]
            added.update(extra)
            out = ' '.join(p.split() + extra)
            strs.append(out)
            return out
        mods[f] = rewrite_ts(prod_mods[f], fx)
    return mods, strs, len(added)


def tokmap(m):
    return lambda s: ' '.join(m.get(t, t) for t in s.split())


# ---------------------------------------------------------------- the drawing check

def css_index(css):
    rules, order, _ = sp.flatten(css)
    idx, theme = collections.defaultdict(list), {'light': {}, 'dark': {}}
    for r in rules:
        for sel in r['sels']:
            t = re.fullmatch(r':root\[data-theme-scheme=["\']?(\w+)["\']?\]', sel.strip())
            if t:
                theme.setdefault(t.group(1), {}).update(dict(r['decls']))
                continue
            lc = sp.lead_classes(sel)
            if not lc:
                continue
            cls, rest = lc
            idx[cls[0]].append((frozenset(cls[1:]), r['at'], rest, order.key(r['layer']),
                                len(cls), r['idx'], r['decls']))
    return idx, theme


def state_lead(states):
    """The data-attribute states the port writes first after a class, and the guards after them
    (the port's, or the compiler's: an item may name an option's class, `.btn--tone-quiet[data-
    pressed]`, and an `!important` declaration's guard is wrapped in `:where()`), as one pattern."""
    if not states:
        return None
    one = r'\[data-(?:' + '|'.join(re.escape(x) for x in sorted(states.values(), key=len, reverse=True)) + r')\]'
    item = r'(?:\.[\w-]+)?' + one
    nots = r':not\(' + item + r'(?:,' + item + r')*\)'
    return re.compile(r'(?:' + one + r'|' + nots + r'|:where\(' + nots + r'\))+')


def matched(idx, classes, attrs=frozenset(), lead=None):
    """The declarations that reach an element with these classes (and data attributes), as
    [(at-rules, selector after the class, property, value, rank)], in source order. A state the
    element carries is taken out of the selector, so the rule competes with the one Spectrum 2
    adds by class; its attributes count in specificity."""
    out, cs = [], set(classes)
    for c in cs:
        for need, at, rest, lkey, spec, i, ds in idx.get(c, ()):
            if not need <= cs:
                continue
            n = 0
            m = lead.match(rest) if lead else None
            if m:
                seg = m.group(0)
                present = set(re.findall(r'\[data-([\w-]+)\]', re.sub(r':not\([^)]*\)', '', seg)))
                # a guard item holds where its state does and the element carries the class it
                # names; a guard adds the specificity of its most specific item, none in :where()
                excluded, n = False, len(present)
                for where, body in re.findall(r'(:where\()?:not\(([^)]*)\)', seg):
                    items = [(re.match(r'\.([\w-]+)', it), re.search(r'\[data-([\w-]+)\]', it).group(1))
                             for it in body.split(',')]
                    excluded |= any(x in attrs and (not k or k.group(1) in cs) for k, x in items)
                    n += 0 if where else max(1 + bool(k) for k, _ in items)
                if not present <= attrs or excluded:
                    continue
                rest = rest[m.end():]
            out.extend((at, rest, p, v, (lkey, spec + n, i)) for p, v in ds)
    return out


def drawn_in(rules, envs, envkey, ranks=None):
    """Per (environment, selector after the class, property), the value that wins where exactly
    the environment's at-rules hold: a rule under fewer at-rules competes there too, by layer,
    specificity and order, as in the browser. With `ranks`, a dict, each key's rank goes in it."""
    best = {}
    for env in envs:
        ek = tuple(sorted(env))
        for at, rest, p, v, rank in rules:
            if not envkey(at) <= env:
                continue
            k = (ek, rest, p)
            if k not in best or rank >= best[k][0]:      # in one rule, the last one wins
                best[k] = (rank, v)
    if ranks is not None:
        ranks.update((k, r) for k, (r, _) in best.items())
    return {k: v for k, (_, v) in best.items()}


def lang_groups(rest):
    """A selector tail made only of language conditions (`:lang(ja)`, `:is(:lang(ja),:lang(ko))`,
    one after another) as a list of sets of ranges, each to be met; [] for no condition; None
    for any other tail."""
    groups = []
    while rest:
        m = re.match(r':lang\(([^()]*)\)', rest) or re.match(r':is\(((?::lang\([^()]*\),?)+)\)', rest)
        if not m:
            return None
        body = m.group(1) if m.group(0).startswith(':lang') else ','.join(re.findall(r':lang\(([^()]*)\)', m.group(1)))
        groups.append({x.strip().strip('"\'').lower() for x in body.split(',')})
        rest = rest[m.end():]
    return groups


def lang_meets(groups, lang):
    return all(any(lang == b or lang.startswith(b + '-') for b in g) for g in groups)


def lang_winner(drawn, ranks, ek, p, lang):
    """The key whose value an element of language `lang` gets, among the keys of environment
    `ek` and property `p` that are language conditions or none, by rank; None if none applies."""
    best = None
    for k in drawn:
        if k[0] == ek and k[2] == p:
            g = lang_groups(k[1])
            if g is not None and lang_meets(g, lang) and (best is None or ranks.get(k, ()) >= ranks.get(best, ())):
                best = k
    return best


def never_drawn(k, na, ra, nb, rb):
    """A language-conditioned key Spectrum 2 has and ccss lacks, where no element draws a
    different value for it: for each language it covers, where Spectrum 2's own value for the
    key wins, ccss draws that value too (by another rule, a covering range or a compound). A
    rule that never wins in either build isn't a difference."""
    g = lang_groups(k[1])
    if not g:
        return False
    for lang in {x for h in g for x in h if lang_meets(g, x)}:
        if lang_winner(na, ra, k[0], k[2], lang) == k:
            w = lang_winner(nb, rb, k[0], k[2], lang)
            if w is None or nb[w] != na[k]:
                return False
    return True


LIB_ROWS = ('StyleX', 'Panda')


def unwrap_is(rest):
    return re.sub(r'^:is\(([^,()]*(?:\([^()]*\)[^,()]*)*)\)$', r'\1', rest)


def plain_equiv(d):
    """What a library row draws, without what draws nothing different: `unset`, and a value under
    a condition (:lang(ja)) that the same environment's unconditioned value already gives. The
    libraries write these where CSS needs them to undo an earlier rule; Spectrum 2's side gets the
    same treatment. `/**/` is an empty value, and `:is(x)` of one compound selector is x."""
    d = {(ek, unwrap_is(rest), p): ('' if v.strip() == '/**/' else v) for (ek, rest, p), v in d.items()}
    return {(ek, rest, p): v for (ek, rest, p), v in d.items()
            if v != 'unset' and not (rest and not rest.startswith('::') and d.get((ek, '', p)) == v)}


def subst(v, theme):
    return re.sub(r'var\((--[\w-]+)\)', lambda m: theme.get(m.group(1), m.group(0)), v)


class Norm:
    """esbuild-minified forms of values, selectors-after-the-class and at-rule preludes."""
    def __init__(self):
        self.v, self.s, self.a = {}, {}, {}

    def run(self, values, suffixes, ats):
        values = [x for x in values if x not in self.v]
        if values:
            css = ''.join(f'.v{i}{{{p}:{v}}}' for i, (p, v) in enumerate(values))
            got = {}
            for pre, body in sp.blocks(esb(['--minify', '--loader=css'], input=css)):
                for sel in pre.split(','):
                    m = re.fullmatch(r'\.v(\d+)', sel.strip())
                    if m:
                        ds = sp.decls(body)
                        if ds:
                            got[int(m.group(1))] = ds[-1][1]
            for i, pv in enumerate(values):
                v = got.get(i, pv[1])
                v = re.sub(r'\s*([,()])\s*', r'\1', v)   # esbuild leaves custom properties as written
                self.v[pv] = re.sub(r'\s+', ' ', v).strip()
        suffixes = [x for x in suffixes if x not in self.s]
        if suffixes:
            css = ''.join(f'.s{i}{x}{{color:red}}\n' for i, x in enumerate(suffixes))
            out = esb(['--minify', '--loader=css'], input=css)
            got = {}
            for pre, _ in sp.blocks(out):
                for sel in sp.split_top(pre):
                    m = re.match(r'\.s(\d+)(.*)', sel.strip(), re.S)
                    if m:
                        got[int(m.group(1))] = m.group(2)
            for i, x in enumerate(suffixes):
                self.s[x] = got.get(i, re.sub(r'\s+', '', x))
        for at in ats:
            for x in at:
                if x not in self.a:
                    out = esb(['--minify', '--loader=css'], input=x + '{.a{color:red}}')
                    a_ = out.split('{', 1)[0].strip() if '{' in out else re.sub(r'\s+', '', x)
                    # one media feature, two spellings: (min-width:X) is (width>=X)
                    a_ = re.sub(r'\(\s*(min|max)-(width|height)\s*:\s*([^()]+?)\s*\)',
                                lambda m: f"({m.group(2)}{'>=' if m.group(1) == 'min' else '<='}{m.group(3)})", a_)
                    self.a[x] = a_

    def key(self, k):
        at, rest, p = k
        # the port wraps what ccss can't hold at the top level in a verbatim `@media all`
        return (tuple(re.sub(r'\s+', '', self.a.get(x, x)) for x in at if re.sub(r'\s+', '', x) != '@mediaall'),
                self.s.get(rest, rest), p)

    def val(self, p, v):
        """The value without whitespace: minifiers disagree on `3 / 2` and `"a" "b"`, and no two
        values in this corpus differ only in whitespace. A `transform-origin` is read as the
        point it names: lightningcss writes `center` as `50%`, esbuild keeps it."""
        v = self.v.get((p, v), v)
        if p == 'transform-origin':
            v = origin(v)
        return re.sub(r'\s+', '', v)


def origin(v):
    """A `transform-origin` as `x y [z]` in percentages where a keyword names one: `center` and
    `50%` are one point, as are `top left` and `0% 0%`. A value it can't read is kept."""
    kw = {'left': '0%', 'center': '50%', 'right': '100%', 'top': '0%', 'bottom': '100%'}
    t = v.split()
    if not t or len(t) > 3 or any('(' in x for x in t):
        return v
    if len(t) == 1:
        t = ['center', t[0]] if t[0] in ('top', 'bottom') else [t[0], 'center']
    x, y, z = t[0], t[1], t[2:]
    if x in ('top', 'bottom') or y in ('left', 'right'):
        x, y = y, x
    zero = lambda a: '0%' if a in ('0', '0px') else a
    z = [a for a in z if a not in ('0', '0px')]
    return ' '.join([zero(kw.get(x, x)), zero(kw.get(y, y))] + z)


def make_cases(axes, rng, n_random=12, max_pairs=200):
    """Prop sets as {variant: ccss option}."""
    items = [(a, o) for a, opts in axes.items() for o in opts]
    out = [{}] + [{a: v} for a, v in items]
    pairs = [(x, y) for i, x in enumerate(items) for y in items[i + 1:] if x[0] != y[0]]
    if len(pairs) > max_pairs:
        pairs = rng.sample(pairs, max_pairs)
    out += [{x[0]: x[1], y[0]: y[1]} for x, y in pairs]
    for _ in range(n_random if axes else 0):
        c = {}
        for a, opts in axes.items():
            v = rng.choice(opts + [None])
            if v is not None:
                c[a] = v
        out.append(c)
    seen, uniq = set(), []
    for c in out:
        k = json.dumps(c, sort_keys=True)
        if k not in seen:
            seen.add(k)
            uniq.append(c)
    return uniq


def camel(name):
    parts = name.split('-')
    return parts[0] + ''.join(p[:1].upper() + p[1:] for p in parts[1:])


def run_resolvers(work, mods, runtime, calls):
    """Class strings from ccss's generated modules for calls [(file, export, props)], run in node."""
    shutil.rmtree(work, ignore_errors=True)
    os.makedirs(work)
    shutil.copy(runtime, os.path.join(work, 'runtime.ts'))
    files = sorted(mods)
    for i, f in enumerate(files):
        ts = re.sub(r'(?m)^import "[^"]+\.ccss";\n', '', mods[f]).replace('from "@ccss-lang/runtime"', 'from "./runtime.ts"')
        open(os.path.join(work, f'm{i}.ts'), 'w').write(ts)
    open(os.path.join(work, 'entry.ts'), 'w').write(
        ''.join(f'import * as m{i} from "./m{i}.ts";\n' for i in range(len(files))) +
        'globalThis.__mods = {' + ','.join(f'{json.dumps(f)}: m{i}' for i, f in enumerate(files)) + '};\n')
    esb([os.path.join(work, 'entry.ts'), '--bundle', '--format=esm', '--outfile=' + os.path.join(work, 'test.mjs')])
    json.dump(calls, open(os.path.join(work, 'calls.json'), 'w'))
    script = ("const fs=require('fs');import(process.argv[1]).then(()=>{"
              "const calls=JSON.parse(fs.readFileSync(process.argv[2]));"
              "const out=calls.map(([f,e,p])=>{const m=globalThis.__mods[f];const x=m&&m[e];"
              "return x===undefined?null:(typeof x==='function'?x(p):x);});"
              "fs.writeFileSync(process.argv[3],JSON.stringify(out));});")
    r = subprocess.run(['node', '-e', script, os.path.join(work, 'test.mjs'), os.path.join(work, 'calls.json'),
                        os.path.join(work, 'out.json')], capture_output=True, text=True)
    if r.returncode:
        sys.exit('node failed: ' + r.stderr[:800])
    return json.load(open(os.path.join(work, 'out.json')))


def check(styles, s2_idx, outputs, runtime, work, theme_mode, seed=1, states=None):
    """outputs: {label: (css, mods)}. Returns per-label results. states: {prop: data attribute}
    for a port that writes those props as state blocks; a case sets the attribute when it sets
    the prop."""
    rng = random.Random(seed)
    states = states or {}
    lead = state_lead(states)
    cases = [(s, c) for s in styles for c in make_cases(s['axes'], rng)]
    s2_m = [matched(s2_idx, sp.evaluate(s['tree'], {a: s['values'][a][o] for a, o in c.items()}, []))
            for s, c in cases]
    results, drawn = {}, {}
    norm = Norm()

    def envkey(at):
        """At-rules as the set an environment holds: esbuild's form, no whitespace, no `@media all`."""
        return frozenset(x for x in (re.sub(r'\s+', '', norm.a.get(a_, a_)) for a_ in at) if x != '@mediaall')
    for label, (css, mods, *rt) in outputs.items():
        t0 = time.time()
        idx, theme = css_index(css)
        exports = {}
        for f, ts in mods.items():
            for e in re.findall(r'export const (\w+Styles)\b', ts):
                exports[e] = f
        calls, missing = [], 0
        for s, c in cases:
            e = camel(s['comp']) + 'Styles'
            if e not in exports:
                missing += 1
            calls.append((exports.get(e, ''), e, {a: True if o == 'true' else o for a, o in c.items()}))
        got = run_resolvers(os.path.join(work, 'run-' + re.sub(r'\W+', '-', label)), mods, rt[0] if rt else runtime, calls)
        schemes = ['light', 'dark'] if theme_mode != 'inplace' else [None]
        cms = []
        for (s, c), cls in zip(cases, got):
            attrs = frozenset(states[a] for a, o in c.items() if a in states and o == 'true')
            cms.append(matched(idx, (cls or '').split(), attrs, lead))
        norm.run([], [], sorted({r[0] for rs in (s2_m, cms) for rules in rs for r in rules} |
                                {tuple(at) for s_ in styles for at, _, _ in s_['unless']}))
        pairs, pair_ranks = [], []
        for (s, c), sm, cm in zip(cases, s2_m, cms):
            # each side drawn with no at-rule holding, and with each at-rule set either side uses
            envs = {frozenset()} | {envkey(r[0]) for r in sm} | {envkey(r[0]) for r in cm}
            sr, cr = {}, {}
            se, ce = drawn_in(sm, envs, envkey, sr), drawn_in(cm, envs, envkey, cr)
            if label.startswith(LIB_ROWS):
                sr = {(ek, unwrap_is(r_), p): v for (ek, r_, p), v in sr.items()}
                cr = {(ek, unwrap_is(r_), p): v for (ek, r_, p), v in cr.items()}
            for sch in schemes:
                if sch:
                    w = 0 if sch == 'light' else 1
                    a = {k: sp.light_dark(v, w) for k, v in se.items()}
                    b = {k: subst(v, theme.get(sch, {})) for k, v in ce.items()}
                else:
                    a, b = se, ce
                if label.startswith(LIB_ROWS):
                    a, b = plain_equiv(a), plain_equiv(b)
                pairs.append((s, c, sch, a, b))
                pair_ranks.append((sr, cr))
        vals, sufs, ats = set(), set(), set()
        for _, _, _, a, b in pairs:
            for d in (a, b):
                for (at, rest, p), v in d.items():
                    vals.add((p, v))
                    sufs.add(rest)
                    ats.add(at)
        for s_ in styles:
            for at, rest, p in s_['unless']:
                sufs.add(rest)
                ats.add(tuple(at))
        norm.run(sorted(vals), sorted(sufs), sorted(ats))
        unless = {s_['comp']: {norm.key((tuple(sorted(envkey(tuple(at)))), rest, p)) for at, rest, p in s_['unless']}
                  for s_ in styles}
        unless_pe = {c_: {(a_, unwrap_is(r_), p_) for a_, r_, p_ in ks} for c_, ks in unless.items()}
        if label.startswith(LIB_ROWS):
            unless = unless_pe
        bad_cases, real_cases, kinds, examples, ex_comps = 0, 0, collections.Counter(), collections.defaultdict(list), set()
        plain_cases = 0
        drawn[label] = []
        differing = []  # every case counted in cases_differing_otherwise, for comparing two runs
        dead_keys, dead_cases = 0, 0
        for (s, c, sch, a, b), (sr, cr) in zip(pairs, pair_ranks):
            na = {norm.key(k): norm.val(k[2], v) for k, v in a.items()}
            nb = {norm.key(k): norm.val(k[2], v) for k, v in b.items()}
            ra, rb = {}, {}
            for raw, norm_ in ((sr, ra), (cr, rb)):
                for k, r_ in raw.items():
                    nk = norm.key(k)
                    if nk not in norm_ or r_ > norm_[nk]:
                        norm_[nk] = r_
            drawn[label].append((nb, rb))
            dead = {k for k in na if k not in nb and never_drawn(k, na, ra, nb, rb)}
            dead_pe = {(ek, unwrap_is(r_), p) for ek, r_, p in dead}
            dead_keys += len(dead)
            pa, pb = plain_equiv(na), plain_equiv(nb)
            u_ = unless_pe.get(s['comp'], ())
            # keys Spectrum 2 drops ("unless") left out on both sides: normalizing can drop ccss's
            plain_cases += any(pa.get(k) != pb.get(k) and k not in u_ and k not in dead_pe for k in set(pa) | set(pb))
            if not any(na.get(k) != nb.get(k) for k in set(na) | set(nb) if k not in dead):
                dead_cases += na != nb
                continue
            bad_cases += 1
            real = False
            for k in set(na) | set(nb):
                if na.get(k) != nb.get(k) and k not in dead:
                    kind = 'missing in ccss' if k not in nb else 'only in ccss' if k not in na else 'different value'
                    if kind != 'missing in ccss' and k in unless.get(s['comp'], ()):
                        kind = 'kept where Spectrum 2 drops it (no "unless" in ccss)'
                    else:
                        real = True
                    kinds[kind] += 1
                    if len(examples[kind]) < 15 and (s['comp'], kind) not in ex_comps:
                        ex_comps.add((s['comp'], kind))
                        examples[kind].append({'comp': s['comp'], 'props': c, 'scheme': sch, 'key': list(k),
                                               's2': na.get(k), 'ccss': nb.get(k)})
            real_cases += real
            if real:
                differing.append({'comp': s['comp'], 'props': c, 'scheme': sch,
                                  'keys': [[list(k), na.get(k), nb.get(k)] for k in sorted(set(na) | set(nb), key=repr)
                                           if na.get(k) != nb.get(k) and k not in dead]})
        with open(os.path.join(work, 'differing-' + re.sub(r'\W+', '-', label).strip('-') + '.json'), 'w') as f:
            json.dump(differing, f)
        print(f'[check {os.path.basename(work)}] {time.time() - t0:7.1f}s {label}', file=sys.stderr, flush=True)
        results[label] = {'cases': len(pairs), 'cases_differing': bad_cases, 'cases_differing_otherwise': real_cases,
                          'cases_differing_otherwise_drawn_alike_removed': plain_cases,
                          'differences': dict(kinds),
                          'keys_missing_that_draw_nothing_different': dead_keys,
                          'cases_differing_only_by_those': dead_cases,
                          'resolvers_missing': missing, 'examples': examples}
    # the same cases against what the dev build draws: differences here are the compiler's or a
    # prototype's, not the port's
    dev = drawn.get(DEV_ROW)
    for label in outputs:
        if dev is None or label == DEV_ROW:
            continue
        diff, covered, ex = 0, 0, []
        for (s, c, sch, _, _), (d, dr), (r, rr) in zip(pairs, dev, drawn[label]):
            if d == r:
                continue
            de, re_ = {k[0] for k in d}, {k[0] for k in r}
            ks = [k for k in set(d) | set(r) if drawn_at(d, dr, de, k) != drawn_at(r, rr, re_, k)]
            if not ks:
                continue                         # drawn alike in every environment either names
            real = [k for k in ks if not lang_covered(k, d, r)]
            if not real:
                covered += 1                     # the check keys rules by selector, not by language
                continue
            diff += 1
            if len(ex) < 12:
                k = real[0]
                ex.append({'comp': s['comp'], 'props': c, 'scheme': sch, 'key': list(k),
                           'dev': drawn_at(d, dr, de, k), 'this': drawn_at(r, rr, re_, k)})
        results[label]['cases_differing_from_dev'] = diff
        results[label]['cases_differing_only_where_a_language_range_covers'] = covered
        results[label]['examples_from_dev'] = ex
    return results


DEV_ROW = 'compiler today: one class per component'
PROD_ROW = 'compiler: production build, as shipped'


def without_rules(css, pattern):
    """`css` without the style rules whose selector matches `pattern`, and how many."""
    rx, n = re.compile(pattern), 0

    def drop(m):
        nonlocal n
        if m.group(1).startswith('@') or not rx.search(m.group(1)):
            return m.group(0)
        n += 1
        return ''
    return re.sub(r'([^{};]*)\{([^{}]*)\}', drop, css), n


def drawn_at(m, ranks, envs, k):
    """What a build draws for key `k` (environment, selector after the class, property), from its
    drawn map `m`, the keys' `ranks` and `envs`, the environments `m` was drawn in. drawn_in draws a
    build only in the environments its own rules and Spectrum 2's are under, so a build that dropped
    a rule which never wins (production drops an `@media` rule that a variant written after it
    overrides; dev keeps it) has no keys in that environment, though the element is drawn there all
    the same: by the winner, by rank as drawn_in picks it, among the build's environments inside
    `k`'s, since each of the build's rules that holds in `k`'s environment is under one of them."""
    if k[0] in envs:
        return m.get(k)
    inside = [(ranks.get(x, ()), m[x]) for x in ((e, k[1], k[2]) for e in envs if set(e) < set(k[0])) if x in m]
    return max(inside, key=lambda t: t[0])[1] if inside else None


def lang_covered(k, d, r):
    """A rule on some languages present in dev and absent here, where this build applies a rule
    for the same at-rules and property on a language range covering them (`:lang(zh)` covering
    `:lang(zh-HK)`): the build dropped it because the covering rule outranks it, which the
    check, keyed by selector, can't see. The browser draws the same."""
    at, rest, p = k
    if k not in d or k in r:
        return False
    lx = langs(rest)
    if not lx:
        return False
    for at2, rest2, p2 in r:
        if at2 == at and p2 == p and rest2 != rest:
            ly = langs(rest2)
            if ly and all(any(a == b or a.startswith(b + '-') for b in ly) for a in lx):
                return True
    return False


# ---------------------------------------------------------------- prototype: each declaration once

OBJ_FULL = re.compile(r'export const _(\w+) = (\{.*?\n\});', re.S)
STATIC_EXPORT = re.compile(r'export const (\w+)Styles\s*=\s*"([^"]*)";')


def resolvers(mods):
    """Each module's exports in document order, as size-check reads their strings: static ones,
    then the resolver objects. [(file, [(export, slot, conditions, string)])]"""
    out = []
    for f, ts in mods.items():
        slots = [(m.group(1), 'base', {}, m.group(2)) for m in STATIC_EXPORT.finditer(ts)]
        for m in OBJ_FULL.finditer(ts):
            j = re.sub(r'([{,]\s*)("?)([\w$-]+)\2\s*:', r'\1"\3":', m.group(2))
            o = json.loads(re.sub(r',(\s*[}\]])', r'\1', j))
            e = m.group(1)
            if 'base' in o:
                slots.append((e, 'base', {}, o['base']))
            for axis, opts in o.get('variants', {}).items():
                for opt, cls in opts.items():
                    slots.append((e, f'v:{axis}={opt}', {axis: opt}, cls))
            for i, c in enumerate(o.get('compound', [])):
                slots.append((e, f'x{i}', c['when'], c['add']))
        out.append((f, slots))
    return out


def same_element(rest):
    """A selector tail that still selects the element its classes are on."""
    t = rest
    while True:
        u = re.sub(r'\([^()]*\)', '', t)
        if u == t:
            break
        t = u
    return not re.search(r'[\s>+~.&*]', t)


def spec_of(rest):
    t = re.sub(r'::[\w-]+(\([^)]*\))?', '', rest)
    return len(re.findall(r'(?<!:):(?!:)|\[', t))


def b62(n, width=6):
    A = '0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ'
    s = ''
    for _ in range(width):
        s = A[n % 62] + s
        n //= 62
    return s


def tarjan(nodes, edges):
    """Strongly connected components with more than one node."""
    index, low, on, stack, out, n = {}, {}, set(), [], [], [0]
    for root in nodes:
        if root in index:
            continue
        work = [(root, iter(edges.get(root, ())))]
        index[root] = low[root] = n[0]; n[0] += 1; stack.append(root); on.add(root)
        while work:
            v, it = work[-1]
            for w in it:
                if w not in index:
                    index[w] = low[w] = n[0]; n[0] += 1; stack.append(w); on.add(w)
                    work.append((w, iter(edges.get(w, ()))))
                    break
                if w in on:
                    low[v] = min(low[v], index[w])
            else:
                work.pop()
                if work:
                    low[work[-1][0]] = min(low[work[-1][0]], low[v])
                if low[v] == index[v]:
                    comp = []
                    while True:
                        w = stack.pop(); on.discard(w); comp.append(w)
                        if w == v:
                            break
                    if len(comp) > 1:
                        out.append(comp)
    return out


def collect(dev_css, dev_mods):
    """The dev build read for the prototypes below: each resolver's slots (base, options,
    compounds) and, per export, every declaration its rules set on the element itself, with the
    rank the dev build's cascade gives it. Rules reaching other elements are kept as written."""
    rules, order, others = sp.flatten(dev_css)
    mods_slots = resolvers(dev_mods)
    holders = collections.defaultdict(list)      # class -> [(export, slot)]
    slot_tokens, base_tokens, conds = {}, {}, {}
    for f, slots in mods_slots:
        for e, sl, cond, cls in slots:
            toks = set(cls.split())
            slot_tokens[(e, sl)] = toks
            conds[(e, sl)] = cond
            if sl == 'base':
                base_tokens[e] = toks
            for t in toks:
                holders[t].append((e, sl))
    identity = set().union(*base_tokens.values())

    kept = []                                    # (rule, selectors kept)
    entries = collections.defaultdict(list)      # export -> [(slot, atom, conflict, rank)]
    for r in rules:
        keep = []
        for sel in r['sels']:
            lc = sp.lead_classes(sel)
            if not lc or not same_element(lc[1]):
                keep.append(sel)
                continue
            cls, rest = lc
            markers = [c for c in cls if c not in identity]
            ids = [c for c in cls if c in identity]
            if len(markers) > 1 or (not markers and len(ids) != 1):
                keep.append(sel)
                continue
            t = markers[0] if markers else ids[0]
            targets = holders.get(t, [])
            if not targets or not all(set(cls) <= slot_tokens[es] | base_tokens.get(es[0], set())
                                      for es in targets):
                keep.append(sel)
                continue
            pe = (re.findall(r'::[\w-]+', rest) or [''])[0]
            rank = (order.key(r['layer']), len(cls) + spec_of(rest), r['idx'])
            for p, v in r['decls']:
                atom = (r['at'], rest, p, v)
                for e, sl in targets:
                    entries[e].append((sl, atom, (r['at'], pe, p), rank))
        if keep:
            kept.append((r, keep))

    def meet(a, b):
        ca, cb = conds[a], conds[b]
        return all(ca[k] == cb[k] for k in ca.keys() & cb.keys())

    kept_classes = set()
    for r, sels in kept:
        for sel in sels:
            kept_classes.update(CLASS.findall(sel))
    return {'order': order, 'others': others, 'mods_slots': mods_slots, 'conds': conds, 'kept': kept,
            'entries': entries, 'kept_classes': kept_classes, 'meet': meet}


def once(dev_css, dev_mods):
    """Prototype of what Spectrum 2's macro does, from the dev build: every rule on the element its
    classes select becomes one class per declaration, written once for the whole sheet, and the
    layers come from the order the dev build gives each pair of declarations that can meet on one
    element and set one property (a declaration that would have to sit both above and below
    another is written again, per component, then per slot). Rules reaching other elements stay
    as they are. Returns (css, modules, strings, stats)."""
    c = collect(dev_css, dev_mods)
    order, others, mods_slots, conds = c['order'], c['others'], c['mods_slots'], c['conds']
    kept, entries, kept_classes = c['kept'], c['entries'], c['kept_classes']
    meet = c['meet']

    level = collections.Counter()                # atom -> 0 shared, 1 per export, 2 per slot
    def node(atom, e, sl):
        return (atom,) + ((e,) if level[atom] >= 1 else ()) + ((sl,) if level[atom] >= 2 else ())

    while True:
        edges = collections.defaultdict(set)
        nodes = set()
        for e, es in entries.items():
            best = {}
            for sl, atom, conf, rank in es:
                k = (sl, atom)
                if k not in best or rank > best[k][1]:
                    best[k] = (conf, rank)
            by_conf = collections.defaultdict(list)
            for (sl, atom), (conf, rank) in best.items():
                nodes.add(node(atom, e, sl))
                by_conf[conf].append((rank, sl, atom))
            for lst in by_conf.values():
                lst.sort()
                for i in range(len(lst)):
                    for j in range(i + 1, len(lst)):
                        (_, s1, a1), (_, s2, a2) = lst[i], lst[j]
                        if meet((e, s1), (e, s2)):
                            n1, n2 = node(a1, e, s1), node(a2, e, s2)
                            if n1 != n2:
                                edges[n1].add(n2)
        cyc = tarjan(sorted(nodes, key=repr), edges)
        if not cyc:
            break
        bumped = False
        for comp in cyc:
            for n_ in comp:
                if level[n_[0]] < 2:
                    level[n_[0]] += 1
                    bumped = True
        if not bumped:
            sys.exit(f'once: a cycle no split removes ({len(cyc)} components)')

    indeg = collections.Counter()
    for a_, bs in edges.items():
        for b_ in bs:
            indeg[b_] += 1
    depth = {n_: 0 for n_ in nodes}
    queue = [n_ for n_ in nodes if not indeg[n_]]
    while queue:
        v = queue.pop()
        for w in edges.get(v, ()):
            depth[w] = max(depth[w], depth[v] + 1)
            indeg[w] -= 1
            if not indeg[w]:
                queue.append(w)
    names = {n_: 'u-' + b62(i) for i, n_ in enumerate(sorted(nodes, key=repr))}
    n_layers = max(depth.values(), default=-1) + 1

    # what each slot now holds
    new = {}
    for e, es in entries.items():
        for sl, atom, _, _ in es:
            new.setdefault((e, sl), []).append(names[node(atom, e, sl)])
    # the floor: every distinct declaration once, in one layer (it draws wrongly: order not kept)
    atoms_once = sorted({n_[0] for n_ in nodes}, key=repr)
    fnames = {a_: 'u-' + b62(i) for i, a_ in enumerate(atoms_once)}
    fnew = {}
    for e, es in entries.items():
        for sl, atom, _, _ in es:
            fnew.setdefault((e, sl), []).append(fnames[atom])

    def strings_mods(table):
        strings, mods = [], {}
        for f, slots in mods_slots:
            it = iter(slots)

            def fx(s_, it=it):
                e, sl, _, cls = next(it)
                assert cls == s_, (f, cls, s_)
                toks = list(dict.fromkeys(table.get((e, sl), [])))
                toks += [t for t in cls.split() if t in kept_classes]
                out = ' '.join(toks)
                strings.append(out)
                return out
            mods[f] = rewrite_ts(dev_mods[f], fx)
        return strings, mods
    strings, mods = strings_mods(new)
    fstrings, fmods = strings_mods(fnew)

    # the sheet
    def paths(prefix=()):
        for name, _ in sorted(order.kids.get(prefix, {}).items(), key=lambda kv: kv[1]):
            p = prefix + (name,)
            yield p
            yield from paths(p)
    dev_layers = ['.'.join(p) for p in paths()]
    atom_layers = [f'ccss.o.l{d}' for d in range(n_layers)]
    at_ = next((i for i, p in enumerate(dev_layers) if p.startswith('ccss.') and not p.startswith('ccss.c0')),
               len(dev_layers))
    stmt = '@layer ' + ','.join(dev_layers[:at_] + atom_layers + dev_layers[at_:]) + ';\n'

    def wrap(at, inner):
        for a in reversed(at):
            inner = a + '{' + inner + '}'
        return inner
    by_layer = collections.defaultdict(list)
    for n_ in sorted(nodes, key=lambda n_: (depth[n_], repr(n_))):
        at, rest, p, v = n_[0]
        by_layer[depth[n_]].append(wrap(at, f'.{names[n_]}{rest}{{{p}:{v}}}'))
    css = stmt + ''.join(others)
    for d in range(n_layers):
        css += f'@layer ccss.o.l{d}{{' + '\n'.join(by_layer[d]) + '}\n'
    kept_css = ''
    for r, sels in kept:
        body = wrap(r['at'], ','.join(sels) + '{' + ';'.join(f'{p}:{v}' for p, v in r['decls']) + '}')
        kept_css += (f'@layer {".".join(r["layer"])}{{{body}}}\n' if r['layer'] else body + '\n')
    css += kept_css
    fcss = ('@layer ' + ','.join(dev_layers[:at_] + ['ccss.o'] + dev_layers[at_:]) + ';\n' + ''.join(others)
            + '@layer ccss.o{' + '\n'.join(wrap(a_[0], f'.{fnames[a_]}{a_[1]}{{{a_[2]}:{a_[3]}}}')
                                            for a_ in atoms_once) + '}\n' + kept_css)
    stats = {'atoms': len(nodes), 'distinct_declarations': len({n_[0] for n_ in nodes}),
             'declarations_written_again': {'per component': sum(1 for a_, l in level.items() if l == 1),
                                            'per slot': sum(1 for a_, l in level.items() if l == 2)},
             'layers': n_layers, 'rules_kept_as_written': len(kept)}
    return css, mods, strings, stats, (fcss, fmods, fstrings)


UNLESS_RUNTIME = """
    const u = (def as any).unless as (string | number)[][] | undefined;
    if (u) {
      const val = (k: string) => {
        const raw = p[k];
        return typeof raw === "boolean" ? String(raw) : raw;
      };
      const on: boolean[] = [true];
      if (def.variants) for (const [k, g] of Object.entries(def.variants)) for (const o in g) on.push(val(k) === o);
      if (def.compound) for (const c of def.compound) on.push(Object.entries(c.when).every(([k, v]) => val(k) === v));
      for (const [cls, from, ...drop] of u) if (on[from as number] && !drop.some((d) => on[d as number])) classes.push(cls as string);
    }

"""


def unless_runtime(runtime, path):
    """The runtime with the prototype's `unless` groups: classes a slot adds unless a later slot
    that overrides them is on."""
    src = open(runtime).read()
    mark = '    for (const extra of extras) {'
    assert src.count(mark) == 1
    open(path, 'w').write(src.replace(mark, UNLESS_RUNTIME + mark))
    return path


def strings_of(mods):
    strs = []
    for f in sorted(mods):
        ts = mods[f]
        strs += [m.group(2) for m in SDECL.finditer(ts)]
        for m in OBJ.finditer(ts):
            b = WHEN.sub('', m.group(2))
            strs += [n.group(2) for n in INNER.finditer(b)] + [n.group(2) for n in ARR.finditer(b)]
            strs += [x.group(2) for c_ in CHAIN_SEC.finditer(b) for x in STR.finditer(c_.group(2)) if x.group(2)]
    return strs


def winners(dev_css, dev_mods):
    """Prototype of a fix: break class lists into smaller groups, down to single atomic classes, and
    apply only the ones that matter. The compiler's prune (atomize.rs) already drops an atom a later
    one overrides within one fixed class list; this carries it across the slots props choose. For
    two declarations of one property that can meet on one element, the dev build's cascade says
    which wins. Where the winner applies wherever the loser does (no at-rule or state the loser
    lacks), the loser goes into a group the resolver adds unless the winner's slot is on (or never,
    in one slot). Otherwise both can apply (the winner only on hover, say), and the winner must sit
    in a later layer: those pairs, across every component, give the layers; a cycle is broken as in
    once(). Every declaration is then one class, written once unless a cycle split it.
    Returns (css, modules, strings, stats)."""
    c = collect(dev_css, dev_mods)
    order, others, mods_slots = c['order'], c['others'], c['mods_slots']
    kept, entries, kept_classes, meet = c['kept'], c['entries'], c['kept_classes'], c['meet']

    def cond_part(rest):
        return re.sub(r'::[\w-]+(\([^)]*\))?', '', rest)

    def general(y, x):
        return set(y[0]) <= set(x[0]) and cond_part(y[1]) in ('', cond_part(x[1]))

    drop = collections.defaultdict(set)          # (export, slot, atom) -> slots that drop it ('*': always)
    pairs = []                                   # (export, slot, atom below, slot, atom above)
    placed = set()
    for e, es in entries.items():
        best = {}
        for sl, atom, _, rank in es:
            if (sl, atom) not in best or rank > best[(sl, atom)]:
                best[(sl, atom)] = rank
        by_prop = collections.defaultdict(list)
        for (sl, atom), rank in best.items():
            placed.add((e, sl, atom))
            by_prop[((re.findall(r'::[\w-]+', atom[1]) or [''])[0], atom[2])].append((rank, sl, atom))
        for lst in by_prop.values():
            lst.sort()
            for i in range(len(lst)):
                for j in range(i + 1, len(lst)):
                    (_, sx, ax), (_, sy, ay) = lst[i], lst[j]
                    if ax == ay or not meet((e, sx), (e, sy)):
                        continue
                    if general(ay, ax):
                        drop[(e, sx, ax)].add('*' if sx == sy else sy)
                    else:
                        pairs.append((e, sx, ax, sy, ay))
    live = {k for k in placed if '*' not in drop.get(k, ())}

    # A cycle is broken by giving a declaration its own class only where the cycle runs: in the
    # components whose pairs make it, then in the slots of one component.
    own_export = collections.defaultdict(set)    # atom -> exports with their own copy
    own_slot = set()                             # (atom, export) split per slot
    def node(atom, e, sl):
        if (atom, e) in own_slot:
            return (atom, e, sl)
        return (atom, e) if e in own_export[atom] else (atom,)

    while True:
        nodes = {node(a_, e, sl) for e, sl, a_ in live}
        edges, made = collections.defaultdict(set), []
        for e, sx, ax, sy, ay in pairs:
            if (e, sx, ax) in live and (e, sy, ay) in live:
                n1, n2 = node(ax, e, sx), node(ay, e, sy)
                if n1 != n2:
                    edges[n1].add(n2)
                    made.append((n1, n2, e))
        cyc = tarjan(sorted(nodes, key=repr), edges)
        if not cyc:
            break
        bumped = False
        where = {}
        for i, comp in enumerate(cyc):
            for n_ in comp:
                where[n_] = i
        exports_of = collections.defaultdict(set)
        for n1, n2, e in made:
            if n1 in where and where.get(n2) == where[n1]:
                exports_of[n1].add(e)
                exports_of[n2].add(e)
        for comp in cyc:
            for n_ in comp:
                exports = exports_of[n_]
                if len(n_) == 1:
                    new = exports - own_export[n_[0]]
                    if new:
                        own_export[n_[0]] |= new
                        bumped = True
                elif len(n_) == 2 and (n_[0], n_[1]) not in own_slot:
                    own_slot.add((n_[0], n_[1]))
                    bumped = True
        if not bumped:
            sys.exit(f'winners: a cycle no split removes ({len(cyc)} components)')
    indeg = collections.Counter(b_ for bs in edges.values() for b_ in bs)
    depth = {n_: 0 for n_ in nodes}
    queue = [n_ for n_ in nodes if not indeg[n_]]
    while queue:
        v = queue.pop()
        for w in edges.get(v, ()):
            depth[w] = max(depth[w], depth[v] + 1)
            indeg[w] -= 1
            if not indeg[w]:
                queue.append(w)
    names = {n_: 'u-' + b62(i) for i, n_ in enumerate(sorted(nodes, key=repr))}
    n_layers = max(depth.values(), default=-1) + 1

    slot_index = {}
    for f, slots in mods_slots:
        per = collections.defaultdict(list)
        for e, sl, _, _ in slots:
            per[e].append(sl)
        for e, sls in per.items():
            opts = [x for x in sls if x.startswith('v:')]
            comps = [x for x in sls if x.startswith('x')]
            for i, x in enumerate(['base'] + opts + comps):
                slot_index[(e, x)] = i
    plain = collections.defaultdict(list)        # (export, slot) -> classes always added with it
    groups = collections.defaultdict(lambda: collections.defaultdict(list))   # export -> (slot, droppers) -> classes
    for e, sl, a_ in sorted(live, key=repr):
        d = drop.get((e, sl, a_))
        if d:
            groups[e][(sl, tuple(sorted(d)))].append(names[node(a_, e, sl)])
        else:
            plain[(e, sl)].append(names[node(a_, e, sl)])
    mods = {}
    for f, slots in mods_slots:
        it = iter(slots)

        def fx(s_, it=it):
            e, sl, _, cls = next(it)
            assert cls == s_, (f, cls, s_)
            return ' '.join(list(dict.fromkeys(plain.get((e, sl), []))) +
                            [t for t in cls.split() if t in kept_classes])
        ts = rewrite_ts(dev_mods[f], fx)
        for e in dict.fromkeys(e for e, _, _, _ in slots):
            if not groups.get(e):
                continue
            items = ''.join(f'    ["{" ".join(dict.fromkeys(cl))}", {slot_index[(e, sl)]}, '
                            + ', '.join(str(slot_index[(e, x)]) for x in d) + '],\n'
                            for (sl, d), cl in groups[e].items())
            m = re.search(r'(export const _' + e + r' = \{.*?)(\n\};)', ts, re.S)
            assert m, (f, e)
            ts = ts[:m.end(1)] + '\n  unless: [\n' + items + '  ],' + ts[m.end(1):]
        mods[f] = ts

    dev_paths = []
    def paths(prefix=()):
        for name, _ in sorted(order.kids.get(prefix, {}).items(), key=lambda kv: kv[1]):
            yield prefix + (name,)
            yield from paths(prefix + (name,))
    dev_layers = ['.'.join(p_) for p_ in paths()]
    at_ = next((i for i, p_ in enumerate(dev_layers) if p_.startswith('ccss.') and not p_.startswith('ccss.c0')),
               len(dev_layers))

    def wrap(at, inner):
        for a in reversed(at):
            inner = a + '{' + inner + '}'
        return inner
    by_layer = collections.defaultdict(list)
    for n_ in sorted(nodes, key=lambda n_: (depth[n_], repr(n_))):
        at, rest, p_, v = n_[0]
        by_layer[depth[n_]].append(wrap(at, f'.{names[n_]}{rest}{{{p_}:{v}}}'))
    css = ('@layer ' + ','.join(dev_layers[:at_] + [f'ccss.o.l{d}' for d in range(n_layers)] + dev_layers[at_:])
           + ';\n' + ''.join(others))
    for d in range(n_layers):
        css += f'@layer ccss.o.l{d}{{' + '\n'.join(by_layer[d]) + '}\n'
    for r, sels in kept:
        body = wrap(r['at'], ','.join(sels) + '{' + ';'.join(f'{p_}:{v}' for p_, v in r['decls']) + '}')
        css += (f'@layer {".".join(r["layer"])}{{{body}}}\n' if r['layer'] else body + '\n')
    stats = {'classes': len(nodes), 'distinct_declarations': len({n_[0] for n_ in nodes}), 'layers': n_layers,
             'dropped_always': sum(1 for k in placed if '*' in drop.get(k, ())),
             'groups_added_unless': sum(len(g) for g in groups.values()),
             'copies': {'per component': sum(len(v) for v in own_export.values()), 'per slot': len(own_slot)}}
    return css, mods, strings_of(mods), stats


CHAIN_RUNTIME = """
    const ch = (def as any).chain as (number | string)[][] | undefined;
    if (ch) {
      const val = (k: string) => {
        const raw = p[k];
        return typeof raw === "boolean" ? String(raw) : raw;
      };
      const on: boolean[] = [true];
      if (def.variants) for (const [k, g] of Object.entries(def.variants)) for (const o in g) on.push(val(k) === o);
      if (def.compound) for (const c of def.compound) on.push(Object.entries(c.when).every(([k, v]) => val(k) === v));
      for (const c of ch) {
        let w = "";
        for (let i = 0; i < c.length; i += 2) if (on[c[i] as number]) w = c[i + 1] as string;
        if (w) classes.push(w);
      }
    }

"""
CHAIN_SEC = re.compile(r'(chain: \[\n)(.*?)(\n  \],)', re.S)
STR = re.compile(r'(")([^"]*)(")')


LANGS = re.compile(r'(?::is\()?((?::lang\([^()]*\),?)+)\)?')


def langs(rest):
    """The languages of a selector tail made only of :lang() (or :is() of them), else None."""
    m = LANGS.fullmatch(cond_of(rest))
    if not m:
        return None
    return {x.strip().lower() for x in re.findall(r':lang\(([^()]*)\)', m.group(1)) for x in x.split(',')}


def cond_of(rest):
    return re.sub(r'::[\w-]+(\([^)]*\))?', '', rest)


def exclusive(r1, r2):
    """Two selector tails no element matches at once: languages with different primary subtags
    (`ar`, `he`). Any two of one primary subtag may overlap (`zh` covers `zh-hant`, and :lang's
    extended filtering lets `zh-CN` match `zh-Hans-CN`)."""
    l1, l2 = langs(r1), langs(r2)
    if not l1 or not l2:
        return False
    return not ({x.split('-')[0] for x in l1} & {x.split('-')[0] for x in l2})


def chain_runtime(runtime, path):
    src = open(runtime).read()
    if 'def.chain' in src:  # the runtime reads chains itself (the compiler's chain plan)
        shutil.copy(runtime, path)
        return path
    mark = '    for (const extra of extras) {'
    assert src.count(mark) == 1
    open(path, 'w').write(src.replace(mark, CHAIN_RUNTIME + mark))
    return path


def chains(dev_css, dev_mods, at_last=False):
    """Prototype of the choice written as Spectrum 2's functions write it: per property, one chain
    of (slot, classes) entries in the order the dev build's cascade ranks them, and the resolver
    adds the last entry whose slot is on. A declaration of the property under a broader condition
    (no at-rule or state the chain's lacks) that outranks some entries becomes an empty entry: when
    its slot is on, the chain adds nothing. Each declaration is named once. Entries that never win
    (a later one is on whenever they are) are dropped, a chain of one entry is a plain class in
    its slot, and chains of one shape (the same slots in the same order) share one list. Pairs
    that can still both apply (one under a state or a media query the other lacks) get layers; a
    cycle among them is broken by splitting one declaration at a time, where the cycle runs.
    With `at_last`, a declaration under an at-rule outranks every one of its property outside
    at-rules (as Spectrum 2's layers give it), whatever the dev build's ranks say.
    Returns (css, modules, strings, stats)."""
    c = collect(dev_css, dev_mods)
    order, others, mods_slots, conds = c['order'], c['others'], c['mods_slots'], c['conds']
    kept, entries, kept_classes, meet = c['kept'], c['entries'], c['kept_classes'], c['meet']

    def cond_part(rest):
        return re.sub(r'::[\w-]+(\([^)]*\))?', '', rest)

    def general(y, x):
        """y applies wherever x does: no at-rule x lacks, and no condition, x's condition, or a
        language range covering every language of x's (`zh` covers `zh-HK`)."""
        if not set(y[0]) <= set(x[0]):
            return False
        if cond_part(y[1]) in ('', cond_part(x[1])):
            return True
        ly, lx = langs(y[1]), langs(x[1])
        return bool(ly and lx and all(any(a == b_ or a.startswith(b_ + '-') for b_ in ly) for a in lx))

    def implies(si, sj, e):
        ci, cj = conds[(e, si)], conds[(e, sj)]
        return all(ci.get(k) == v for k, v in cj.items())

    CUT = None
    n_exclusive = 0
    chain_of = {}                                # (export, key) -> [(rank, slot, atom|CUT)]
    pairs = []
    for e, es in entries.items():
        best = {}
        for sl, atom, _, rank in es:
            if (sl, atom) not in best or rank > best[(sl, atom)]:
                best[(sl, atom)] = rank
        by_key, by_prop = collections.defaultdict(list), collections.defaultdict(list)
        for (sl, atom), rank in best.items():
            by_key[atom[:3]].append((rank, sl, atom))
            by_prop[((re.findall(r'::[\w-]+', atom[1]) or [''])[0], atom[2])].append((rank, sl, atom))
        cuts = collections.defaultdict(dict)
        for lst in by_prop.values():
            lst.sort(key=(lambda t: (bool(t[2][0]), t)) if at_last else None)
            for i in range(len(lst)):
                for j in range(i + 1, len(lst)):
                    (rx, sx, ax), (ry, sy, ay) = lst[i], lst[j]
                    if ax[:3] == ay[:3] or not meet((e, sx), (e, sy)):
                        continue
                    if general(ay, ax):
                        k = ax[:3]
                        cuts[k][sy] = max(cuts[k].get(sy, ry), ry)
                    elif ax[0] == ay[0] and exclusive(ax[1], ay[1]):
                        n_exclusive += 1         # never on one element together: no order needed
                    else:
                        pairs.append((e, sx, ax, sy, ay))
        for k, lst in by_key.items():
            ch = sorted(lst + [(r, sy, CUT) for sy, r in cuts.get(k, {}).items()], key=lambda t: t[0])
            live = []
            for i, (r, sl, a_) in enumerate(ch):
                if any(implies(sl, s2, e) for _, s2, _ in ch[i + 1:]):
                    continue                     # a later entry is on whenever this one is
                live.append((sl, a_))
            while live and live[0][1] is CUT:
                live.pop(0)
            if live:
                chain_of[(e, k)] = live

    alive = {(e, sl, a_) for (e, _), ch in chain_of.items() for sl, a_ in ch if a_ is not CUT}
    own_export, own_slot = collections.defaultdict(set), set()

    def node(atom, e, sl):
        if (atom, e) in own_slot:
            return (atom, e, sl)
        return (atom, e) if e in own_export[atom] else (atom,)

    def kind(atom, sl):
        a = ('at-rule ' if atom[0] else '') + ('state' if cond_part(atom[1]) else 'plain')
        return f"{a} ({'base' if sl == 'base' else 'option' if sl.startswith('v:') else 'compound'})"
    copy_kinds = collections.Counter()           # what each copy was made for: lower -> higher

    first_cycles = None
    for _ in range(5000):
        nodes = {node(a_, e, sl) for e, sl, a_ in alive}
        edges, made = collections.defaultdict(set), []
        for e, sx, ax, sy, ay in pairs:
            if (e, sx, ax) in alive and (e, sy, ay) in alive:
                n1, n2 = node(ax, e, sx), node(ay, e, sy)
                if n1 != n2:
                    edges[n1].add(n2)
                    made.append((n1, n2, e, f'{kind(ax, sx)} -> {kind(ay, sy)}'))
        cyc = tarjan(sorted(nodes, key=repr), edges)
        if first_cycles is None:
            first_cycles = {'components': len(cyc), 'sizes': sorted((len(x) for x in cyc), reverse=True)[:10],
                            'pairs_kind': collections.Counter(), 'examples': []}
            inside = {n_: i for i, comp in enumerate(cyc) for n_ in comp}
            for n1, n2, e, _ in made:
                if n1 in inside and inside.get(n2) == inside[n1]:
                    (a1, r1, p1, _), (a2, r2, p2, _) = n1[0], n2[0]
                    first_cycles['pairs_kind'][f'{p1} | {"".join(a1) or "-"} {r1 or "-"} -> {"".join(a2) or "-"} {r2 or "-"}'] += 1
                    if len(first_cycles['examples']) < 12:
                        first_cycles['examples'].append([e, list(n1[0]), list(n2[0])])
            first_cycles['pairs_kind'] = first_cycles['pairs_kind'].most_common(25)
        if not cyc:
            break
        # The order most components agree on (by pairwise votes) is kept; a component whose pair
        # runs against it gets its own copy of the later declaration, then per slot.
        where = {n_: i for i, comp in enumerate(cyc) for n_ in comp}
        votes = collections.Counter()
        inner = [(n1, n2, e, k) for n1, n2, e, k in made if n1 in where and where.get(n2) == where[n1]]
        for n1, n2, e, _ in inner:
            votes[(n1, n2)] += 1
        pos = {}
        for comp in cyc:
            score = {n_: sum(votes[(n_, m)] - votes[(m, n_)] for m in comp) for n_ in comp}
            for i, n_ in enumerate(sorted(comp, key=lambda n_: (-score[n_], repr(n_)))):
                pos[n_] = i
        bumped = False
        for n1, n2, e, k in inner:
            if pos[n1] > pos[n2]:
                atom = n2[0]
                if len(n2) == 1 and e not in own_export[atom]:
                    own_export[atom].add(e)
                    bumped = True
                    copy_kinds[k + ', per component'] += 1
                elif len(n2) == 2 and (atom, e) not in own_slot:
                    own_slot.add((atom, e))
                    bumped = True
                    copy_kinds[k + ', per slot'] += 1
        if not bumped:
            # every later end is split as far as it goes: split the earlier end instead
            for n1, n2, e, k in inner:
                if pos[n1] > pos[n2]:
                    atom = n1[0]
                    if len(n1) == 1 and e not in own_export[atom]:
                        own_export[atom].add(e)
                        bumped = True
                        copy_kinds[k + ', per component (earlier end)'] += 1
                    elif len(n1) == 2 and (atom, e) not in own_slot:
                        own_slot.add((atom, e))
                        bumped = True
                        copy_kinds[k + ', per slot (earlier end)'] += 1
        if not bumped:
            sys.exit('chains: a cycle no split removes')
    else:
        sys.exit('chains: cycles not broken in 5000 rounds')
    indeg = collections.Counter(b_ for bs in edges.values() for b_ in bs)
    depth = {n_: 0 for n_ in nodes}
    queue = [n_ for n_ in nodes if not indeg[n_]]
    while queue:
        v = queue.pop()
        for w in edges.get(v, ()):
            depth[w] = max(depth[w], depth[v] + 1)
            indeg[w] -= 1
            if not indeg[w]:
                queue.append(w)
    names = {n_: 'u-' + b62(i) for i, n_ in enumerate(sorted(nodes, key=repr))}
    n_layers = max(depth.values(), default=-1) + 1

    slot_index = {}
    for f, slots in mods_slots:
        per = collections.defaultdict(list)
        for e, sl, _, _ in slots:
            per[e].append(sl)
        for e, sls in per.items():
            for i, x in enumerate(['base'] + [x for x in sls if x.startswith('v:')] + [x for x in sls if x.startswith('x')]):
                slot_index[(e, x)] = i
    plain = collections.defaultdict(list)
    shapes = collections.defaultdict(dict)      # export -> shape -> [classes per entry]
    n_chains = 0
    for (e, k), ch in sorted(chain_of.items(), key=repr):
        if len(ch) == 1:
            sl, a_ = ch[0]
            plain[(e, sl)].append(names[node(a_, e, sl)])
            continue
        n_chains += 1
        shape = tuple((sl, a_ is CUT) for sl, a_ in ch)
        cl = shapes[e].setdefault(shape, [[] for _ in ch])
        for i, (sl, a_) in enumerate(ch):
            if a_ is not CUT:
                cl[i].append(names[node(a_, e, sl)])
    mods = {}
    for f, slots in mods_slots:
        it = iter(slots)

        def fx(s_, it=it):
            e, sl, _, cls = next(it)
            assert cls == s_, (f, cls, s_)
            return ' '.join(list(dict.fromkeys(plain.get((e, sl), []))) +
                            [t for t in cls.split() if t in kept_classes])
        ts = rewrite_ts(dev_mods[f], fx)
        for e in dict.fromkeys(e for e, _, _, _ in slots):
            if not shapes.get(e):
                continue
            items = ''.join('    [' + ', '.join(f'{slot_index[(e, sl)]}, "{" ".join(dict.fromkeys(cl[i]))}"'
                                                for i, (sl, _) in enumerate(shape)) + '],\n'
                            for shape, cl in shapes[e].items())
            m = re.search(r'(export const _' + e + r' = \{.*?)(\n\};)', ts, re.S)
            assert m, (f, e)
            ts = ts[:m.end(1)] + '\n  chain: [\n' + items.rstrip('\n') + '\n  ],' + ts[m.end(1):]
        mods[f] = ts

    def paths(prefix=()):
        for name, _ in sorted(order.kids.get(prefix, {}).items(), key=lambda kv: kv[1]):
            yield prefix + (name,)
            yield from paths(prefix + (name,))
    dev_layers = ['.'.join(p_) for p_ in paths()]
    at_ = next((i for i, p_ in enumerate(dev_layers) if p_.startswith('ccss.') and not p_.startswith('ccss.c0')),
               len(dev_layers))

    def wrap(at, inner):
        for a in reversed(at):
            inner = a + '{' + inner + '}'
        return inner
    by_layer = collections.defaultdict(list)
    for n_ in sorted(nodes, key=lambda n_: (depth[n_], repr(n_))):
        at, rest, p_, v = n_[0]
        by_layer[depth[n_]].append(wrap(at, f'.{names[n_]}{rest}{{{p_}:{v}}}'))
    css = ('@layer ' + ','.join(dev_layers[:at_] + [f'ccss.o.l{d}' for d in range(n_layers)] + dev_layers[at_:])
           + ';\n' + ''.join(others))
    for d in range(n_layers):
        css += f'@layer ccss.o.l{d}{{' + '\n'.join(by_layer[d]) + '}\n'
    for r, sels in kept:
        body = wrap(r['at'], ','.join(sels) + '{' + ';'.join(f'{p_}:{v}' for p_, v in r['decls']) + '}')
        css += (f'@layer {".".join(r["layer"])}{{{body}}}\n' if r['layer'] else body + '\n')
    stats = {'classes': len(nodes), 'distinct_declarations': len({n_[0] for n_ in nodes}), 'layers': n_layers,
             'chains': n_chains, 'chain_lists_after_sharing': sum(len(v) for v in shapes.values()),
             'copies': {'per component': sum(len(v) for v in own_export.values()), 'per slot': len(own_slot)},
             'copies_by_kind': copy_kinds.most_common(),
             'pairs_ordered_by_layers': len(pairs), 'pairs_exclusive': n_exclusive, 'first_cycles': first_cycles}
    return css, mods, strings_of(mods), stats


# ---------------------------------------------------------------- one theme mode

def port_args(mode):
    """A mode's theme and the port's --states: `states` moves every state react-aria-components
    sets as a data attribute, `st-only-isA,isB` only those, `st-but-isA,isB` all but those; with
    `states-g`, `sg-only-...` and `sg-but-...`, a state's else-branches are written with :not().
    The theme modes, with every state a variant, leave out priorities across at-rules."""
    if mode in ('states', 'states-g'):
        return 'inplace', ['--states', 'all'] + (['--state-guards'] if mode == 'states-g' else [])
    if mode == 'states-b':   # a port written for G3's B (one state order per component)
        return 'inplace', ['--states', 'all', '--state-rank', 'component']
    if mode == 'states-gx':  # states-g with its :not() left out: the compiler generates the guards
        return 'inplace', ['--states', 'all', '--state-guards', '--no-guard-text']
    if mode == 'states-gy':  # and each guarded block before the blocks of the states it was guarded by
        return 'inplace', ['--states', 'all', '--state-guards', '--no-guard-text', '--guard-order']
    for pre, g in (('st-', []), ('sg-', ['--state-guards'])):
        if mode.startswith(pre + 'only-'):
            return 'inplace', ['--states', mode[len(pre + 'only-'):]] + g
        if mode.startswith(pre + 'but-'):
            return 'inplace', ['--states', 'all-' + mode[len(pre + 'but-'):]] + g
    return mode, ['--no-cross-at']


def measure_mode(a, mode, entry_css, work, runtime):
    """mode: a theme (inplace, vars, tokens), or one of port_args's state modes (in place). With
    --quick, only the dev and production builds and the chain rows."""
    corpus = os.path.join(work, mode)
    theme, extra = port_args(mode)
    t0 = time.time()

    def stage(name):
        print(f'[{mode}] {time.time() - t0:7.1f}s {name}', file=sys.stderr, flush=True)
    stage('port')
    r = subprocess.run([sys.executable, os.path.join(HERE, 's2-port.py'), '--pkg', a.s2, '--css', entry_css,
                        '--out', corpus, '--theme', theme] + extra, capture_output=True, text=True)
    if r.returncode:
        sys.exit('port failed: ' + r.stderr[-2000:])
    port = json.load(open(corpus + '-port.json'))
    ref = corpus + '-s2-ref'
    stage('dev build')
    files = cc.build(a.ccss, corpus, os.path.join(work, mode + '-dev'), dev=True)
    dev_sheets = cc.css_files(os.path.join(work, mode + '-dev'), files)
    dev_mods = vc.modules(os.path.join(work, mode + '-dev'), files)
    dev_strings = class_strings(os.path.join(work, mode + '-dev'), files)
    dev_css = ''.join(c for _, c in dev_sheets)
    outputs = collections.OrderedDict()
    n_markers = n_atoms = n_groups = once_stats = winners_stats = None
    # The compiler's own production build, in every run: the row each change to it is measured by.
    stage('production build')
    cc.build(a.ccss, corpus, os.path.join(work, mode + '-prod'), dev=False)
    prod_sheets = cc.css_files(os.path.join(work, mode + '-prod'), files)
    prod_mods = vc.modules(os.path.join(work, mode + '-prod'), files)
    prod_strings = class_strings(os.path.join(work, mode + '-prod'), files)
    prod_css = cc.bundled(prod_sheets)
    if a.fault:
        prod_css, n = without_rules(prod_css, a.fault)
        print(f'[{mode}] --fault: {n} production rules dropped', file=sys.stderr, flush=True)
        if not n:
            sys.exit(f'--fault {a.fault!r} matched no production rule')
    outputs[PROD_ROW] = (prod_css, prod_mods)
    if not a.quick:
        prod_mods, prod_strings, n_markers = with_markers(os.path.join(work, mode + '-dev'),
                                                          os.path.join(work, mode + '-prod'), files, prod_mods, prod_css)
        prod_one = sc.one_sheet(prod_sheets)
        outputs['atomic, as shipped, nested rules in variants fixed'] = (prod_css, prod_mods)
    outputs['compiler today: one class per component'] = (dev_css, dev_mods)
    if not a.quick:
        c, m = short(dev_css, dev_strings)
        outputs['one class per component, short names'] = (c, {f: rewrite_ts(t, tokmap(m)) for f, t in dev_mods.items()})
        c, m = short(prod_one, prod_strings)
        outputs['atomic, one sheet, short names'] = (c, {f: rewrite_ts(t, tokmap(m)) for f, t in prod_mods.items()})
        g, gs, n_atoms, n_groups = sc.grouped(prod_one, prod_strings)
        gmap = dict(zip(prod_strings, gs))
        g_mods = {f: rewrite_ts(t, lambda s: gmap.get(s, s)) for f, t in prod_mods.items()}
        c, m = short(g, gs)
        outputs['grouped, short names'] = (c, {f: rewrite_ts(t, tokmap(m)) for f, t in g_mods.items()})
        o_css, o_mods, o_strings, once_stats, (f_css, f_mods, f_strings) = once(dev_css, dev_mods)
        o_css = sc.minify(o_css)
        c, m = short(o_css, o_strings)
        outputs['prototype: each declaration once, short names'] = (c, {f: rewrite_ts(t, tokmap(m)) for f, t in o_mods.items()})
        g, gs, _, _ = sc.grouped(o_css, o_strings)
        gmap = dict(zip(o_strings, gs))
        og_mods = {f: rewrite_ts(t, lambda s: gmap.get(s, s)) for f, t in o_mods.items()}
        c, m = short(g, gs)
        outputs['prototype: each declaration once, grouped, short names'] = (c, {f: rewrite_ts(t, tokmap(m)) for f, t in og_mods.items()})
        f_css = sc.minify(f_css)
        c, m = short(f_css, f_strings)
        outputs['floor: every declaration once, order not kept, short names'] = (c, {f: rewrite_ts(t, tokmap(m)) for f, t in f_mods.items()})
        g, gs, _, _ = sc.grouped(f_css, f_strings)
        gmap = dict(zip(f_strings, gs))
        fg_mods = {f: rewrite_ts(t, lambda s: gmap.get(s, s)) for f, t in f_mods.items()}
        c, m = short(g, gs)
        outputs['floor, grouped, short names'] = (c, {f: rewrite_ts(t, tokmap(m)) for f, t in fg_mods.items()})
        w_css, w_mods, w_strings, winners_stats = winners(dev_css, dev_mods)
        w_rt = unless_runtime(runtime, os.path.join(work, mode + '-runtime-unless.ts'))
        w_css = sc.minify(w_css)
        c, m = short(w_css, w_strings)
        outputs['prototype: only the winning atoms applied, short names'] = (c, {f: rewrite_ts(t, tokmap(m)) for f, t in w_mods.items()}, w_rt)
        g, gs, _, _ = sc.grouped(w_css, w_strings)
        gmap = dict(zip(w_strings, gs))
        wg_mods = {f: rewrite_ts(t, lambda s: gmap.get(s, s)) for f, t in w_mods.items()}
        c, m = short(g, gs)
        outputs['prototype: only the winning atoms applied, grouped, short names'] = (c, {f: rewrite_ts(t, tokmap(m)) for f, t in wg_mods.items()}, w_rt)
    stage('chains')
    k_css, k_mods, k_strings, chains_stats = chains(dev_css, dev_mods)
    k_rt = chain_runtime(runtime, os.path.join(work, mode + '-runtime-chain.ts'))
    k_css = sc.minify(k_css)
    c, m = short(k_css, k_strings)
    outputs['prototype: one chain per property, short names'] = (c, {f: rewrite_ts(t, tokmap(m)) for f, t in k_mods.items()}, k_rt)
    g, gs, _, _ = sc.grouped(k_css, k_strings)
    gmap = dict(zip(k_strings, gs))
    kg_mods = {f: rewrite_ts(t, lambda s: gmap.get(s, s)) for f, t in k_mods.items()}
    c, m = short(g, gs)
    outputs['prototype: one chain per property, grouped, short names'] = (c, {f: rewrite_ts(t, tokmap(m)) for f, t in kg_mods.items()}, k_rt)
    if a.at_last:
        stage('chains, at-rules last')
        l_css, l_mods, l_strings, chains_stats['at_last'] = chains(dev_css, dev_mods, at_last=True)
        l_css = sc.minify(l_css)
        c, m = short(l_css, l_strings)
        outputs['prototype: chains, at-rules last, short names'] = (c, {f: rewrite_ts(t, tokmap(m)) for f, t in l_mods.items()}, k_rt)
        g, gs, _, _ = sc.grouped(l_css, l_strings)
        gmap = dict(zip(l_strings, gs))
        lg_mods = {f: rewrite_ts(t, lambda s: gmap.get(s, s)) for f, t in l_mods.items()}
        c, m = short(g, gs)
        outputs['prototype: chains, at-rules last, grouped, short names'] = (c, {f: rewrite_ts(t, tokmap(m)) for f, t in lg_mods.items()}, k_rt)

    lib_counts = None
    if a.libs and not port['report'].get('states'):
        stage('libs')
        lr, lib_counts = sl.lib_rows(sys.modules[__name__], port['styles'],
                                     open(os.path.join(corpus + '-s2-ref', 's2-kept.css')).read(),
                                     a.libs, os.path.join(work, 'libs', mode), ESBUILD)
        outputs.update(lr)
    stage('rows')
    rows = collections.OrderedDict()
    rowdir = os.path.join(work, 'rows', mode)
    os.makedirs(rowdir, exist_ok=True)
    for label, (css, mods, *rt) in outputs.items():
        slug = re.sub(r'\W+', '-', label).strip('-')
        css_min = sc.minify(css)
        js = vc.bundle(ESBUILD, os.path.join(work, 'js', mode, slug), mods, rt[0] if rt else runtime)
        open(os.path.join(rowdir, slug + '.css'), 'w').write(css_min)
        open(os.path.join(rowdir, slug + '.js'), 'w').write(js)
        rows[label] = {'css_min': len(css_min), 'css_gz': gz(css_min), 'js_min': len(js), 'js_gz': gz(js),
                       'total_gz': gz(css_min) + gz(js), 'files': [os.path.join(rowdir, slug + '.css'),
                                                                   os.path.join(rowdir, slug + '.js')]}
    # Lint: in this port every theme variable is one a theme sets and one that varies.
    lint = {}
    if theme != 'inplace':
        light, dark = css_index(dev_css)[1].get('light', {}), css_index(dev_css)[1].get('dark', {})
        used = set(re.findall(r'var\((--t-[\w-]+)\)', dev_css))
        lint = {'theme_vars': len(light), 'set_alike_in_both_themes': sum(1 for k in light if light[k] == dark.get(k)),
                'never_used': sum(1 for k in light if k not in used), 'used_but_unset': len(used - set(light))}

    s2_rules, _, _ = sp.flatten(open(os.path.join(ref, 's2-kept.css')).read())
    s2_idx, _ = css_index(open(os.path.join(ref, 's2-kept.css')).read())
    stage('check')
    chk = check(port['styles'], s2_idx, outputs, runtime, os.path.join(work, 'check', mode), theme,
                states=port['report'].get('states'))
    return {'port': port['report'], 'variant_classes_added': n_markers, 'once': once_stats,
            'winners': winners_stats, 'chains': chains_stats, 'libs': lib_counts, 'rows': rows, 'lint': lint, 'check': chk,
            'grouping': {'atoms': n_atoms, 'groups': n_groups}}, ref


def brotli_sizes(files):
    script = ("const fs=require('fs'),z=require('zlib');const o={};for(const f of process.argv.slice(1))"
              "o[f]=z.brotliCompressSync(fs.readFileSync(f),{params:{[z.constants.BROTLI_PARAM_QUALITY]:11,"
              "[z.constants.BROTLI_PARAM_SIZE_HINT]:fs.statSync(f).size}}).length;"
              "process.stdout.write(JSON.stringify(o));")
    return json.loads(subprocess.run(['node', '-e', script] + files, capture_output=True, text=True,
                                     check=True).stdout)


def main():
    global ESBUILD
    ap = argparse.ArgumentParser()
    ap.add_argument('--s2', required=True)
    ap.add_argument('--esbuild', required=True)
    ap.add_argument('--ccss', required=True)
    ap.add_argument('--runtime', required=True)
    ap.add_argument('--out', required=True)
    ap.add_argument('--modes', default='inplace,vars,tokens,states',
                    help='theme modes to port and measure; `states` is in place with data-attribute states '
                         '(and see port_args for one state set per mode)')
    ap.add_argument('--quick', action='store_true', help='only the dev and production builds and the chain rows')
    ap.add_argument('--fault', help="a known-bad run: drop the production row's rules whose selector matches this "
                                    "regex, to see the check count what that changes")
    ap.add_argument('--jobs', type=int, default=1, help='modes measured at once')
    ap.add_argument('--at-last', action='store_true',
                    help='also the chain rows with at-rule declarations ranked after plain ones in each '
                         'property (as Spectrum 2\'s layers rank them), whatever the dev build says')
    ap.add_argument('--libs', help='a folder with StyleX and Panda installed (s2-libs.py): their rows, '
                                   'for modes with states as props')
    a = ap.parse_args()
    ESBUILD = sc.ESBUILD = vc.sc.ESBUILD = os.path.abspath(a.esbuild)
    a.s2, a.ccss = os.path.abspath(a.s2), os.path.abspath(a.ccss)
    a.libs = a.libs and os.path.abspath(a.libs)
    runtime = os.path.abspath(a.runtime)
    work = os.path.abspath(a.out)
    shutil.rmtree(work, ignore_errors=True)
    os.makedirs(work)
    meta = {
        'date': datetime.datetime.now().astimezone().isoformat(timespec='seconds'),
        'machine': platform.node(), 'kernel': platform.release(),
        'ccss': a.ccss, 'ccss_sha256': cc.sh(['sha256sum', a.ccss]).split()[0],
        'esbuild': cc.sh([ESBUILD, '--version']).strip(), 'node': cc.sh(['node', '--version']).strip(),
        's2': json.load(open(os.path.join(a.s2, 'package.json')))['version'],
        'commit': subprocess.run(['git', 'describe', '--always', '--dirty'], capture_output=True,
                                 text=True, cwd=HERE).stdout.strip(),
    }
    entry_css, _ = bundle_s2(a.s2, os.path.join(work, 's2'))
    modes, ref = {}, None
    names = a.modes.split(';') if ';' in a.modes else a.modes.split(',')
    if a.jobs > 1:
        import concurrent.futures
        with concurrent.futures.ProcessPoolExecutor(a.jobs) as ex:
            futs = {m: ex.submit(measure_mode, a, m, entry_css, work, runtime) for m in names}
            for m in names:
                modes[m], ref = futs[m].result()
    else:
        for mode in names:
            modes[mode], ref = measure_mode(a, mode, entry_css, work, runtime)

    s2_css = sc.minify(sc.one_sheet([('s2', open(os.path.join(ref, 's2-kept.css')).read())]))
    js, runtime_importers = s2_js(a.s2, ref, work)
    dropped = open(os.path.join(ref, 's2-dropped.css')).read()
    os.makedirs(os.path.join(work, 'rows'), exist_ok=True)
    open(os.path.join(work, 'rows', 's2.css'), 'w').write(s2_css)
    open(os.path.join(work, 'rows', 's2.js'), 'w').write(js)
    s2 = {'css_min': len(s2_css), 'css_gz': gz(s2_css), 'js_min': len(js), 'js_gz': gz(js),
          'total_gz': gz(s2_css) + gz(js), 'mergeStyles_importers': runtime_importers,
          'left_out_of_both_gz': gz(dropped),
          'files': [os.path.join(work, 'rows', 's2.css'), os.path.join(work, 'rows', 's2.js')]}
    files = s2['files'] + [f for m in modes.values() for r in m['rows'].values() for f in r['files']]
    br = brotli_sizes(files)
    for r in [s2] + [r for m in modes.values() for r in m['rows'].values()]:
        r['css_br'], r['js_br'] = br[r['files'][0]], br[r['files'][1]]
        r['total_br'] = r['css_br'] + r['js_br']
    report = {'meta': meta, 's2': s2, 'modes': modes}
    json.dump(report, open(os.path.join(work, 'report.json'), 'w'), indent=1)

    print(f"Spectrum 2 {meta['s2']} on {meta['machine']}, ccss {meta['ccss_sha256'][:12]}, esbuild {meta['esbuild']}")
    print(f"{'':48} {'CSS gz':>8} {'JS gz':>8} {'total gz':>9} {'total br':>9}")
    print(f"{'Spectrum 2, as an app ships it':48} {s2['css_gz']:>8,} {s2['js_gz']:>8,} {s2['total_gz']:>9,} {s2['total_br']:>9,}")
    for mode, m in modes.items():
        print(f'ccss port, theme {mode}:')
        for label, r in m['rows'].items():
            print(f"  {label:46} {r['css_gz']:>8,} {r['js_gz']:>8,} {r['total_gz']:>9,} {r['total_br']:>9,}")
        print('  drawing check:', {k: (v['cases'], v['cases_differing'], v['differences'], v['resolvers_missing'])
                                   for k, v in m['check'].items()})
        print('  port:', m['port'])
        if m['lint']:
            print('  lint:', m['lint'])


if __name__ == '__main__':
    main()
