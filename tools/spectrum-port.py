#!/usr/bin/env python3
"""Port Spectrum CSS's shipped stylesheets to .ccss, mechanically: a corpus written by others, to
measure the output's size on (CONTRIBUTING.md's contract line 3).

Input: the published packages, each `<npm>/<name>/package/dist/index.css` (flattened by Spectrum's
own build: imports and @extend resolved, nesting removed) and `<npm>/tokens/package/dist/css/
index.css`. Output: one .ccss per package under --out, and port-report.json.

Rules of the port, the same for every rule (nothing is written by hand):
  component   a class `spectrum-Foo` or `spectrum-Foo-bar` (an uppercase letter after `spectrum-`)
  modifier    `spectrum-Foo--m` is an option of component `spectrum-Foo`: `--sizeS` .. `--sizeXXXL`
              are options of one variant `size`; any other modifier is a boolean variant (its
              name in camelCase, option `true`). Everywhere a modifier class is written in a
              selector it is renamed to the class ccss gives that option (`spectrum-Foo--size-S`,
              `spectrum-Foo--quiet-true`).
  a selector  its first compound holding a component class is the root: the compounds before it
              become a context (`[dir="rtl"] &`), the root's modifiers pick the block (none: the
              component's own; one: that option's; two or more: an entry of @compound), and the
              rest is a nested rule under `&`. A selector with no component class, or with a
              type selector in its root compound, is kept as a top-level rule.
  at-rules    a rule under @media, @supports or @container goes where its selector puts it, under
              the same at-rules, outermost first.
  order       in each block, rules as the sheet has them. ccss ranks a component's rules of one
              specificity by block (its own before @variants, its options, @compound, its own
              after @variants) and then where they're written; the sheet by where they're written
              alone. So a rule of the component's own goes after @variants where a modifier rule
              before it in the sheet sets one of its properties (under the same at-rules and
              selector), and before them otherwise. Where modifier rules setting one of its
              properties come on both sides of it, ccss can't keep the sheet's order; the report
              counts those.
  dropped     vendor-prefixed properties and at-rules other than those
              above and a top-level @keyframes. Both are counted in the report.
The port is for bytes. Whether it draws what Spectrum draws isn't checked: specificity can differ
(a modifier `.spectrum-Foo.spectrum-Foo--quiet` is one class in ccss, `.spectrum-Foo--quiet-true`).

usage: python3 -I tools/spectrum-port.py --npm <dir of extracted packages> --out <dir>
"""
import argparse, collections, json, os, re, shutil, sys

COMP = re.compile(r'^spectrum-[A-Z]')
SIZE = re.compile(r'^size(XXS|XS|S|M|L|XL|XXL|XXXL)$')
VENDOR = re.compile(r'^-(webkit|moz|ms|o)-')


# ---------------------------------------------------------------- CSS text

def strip_comments(css):
    out, i, n = [], 0, len(css)
    while i < n:
        if css.startswith('/*', i):
            j = css.find('*/', i + 2)
            i = n if j < 0 else j + 2
            continue
        if css[i] in '"\'':
            q, j = css[i], i + 1
            while j < n and css[j] != q:
                j += 2 if css[j] == '\\' else 1
            out.append(css[i:j + 1])
            i = j + 1
            continue
        out.append(css[i])
        i += 1
    return ''.join(out)


def blocks(css):
    """Top-level items: ('stmt', text) or (prelude, body), brace- and string-aware."""
    out, i, n = [], 0, len(css)
    while i < n:
        while i < n and css[i] in ' \t\r\n':
            i += 1
        if i >= n:
            break
        j, depth, q, start = i, 0, None, -1
        while j < n:
            c = css[j]
            if q:
                if c == '\\':
                    j += 1
                elif c == q:
                    q = None
            elif c in '"\'':
                q = c
            elif c == '{':
                if depth == 0:
                    start = j
                depth += 1
            elif c == '}':
                depth -= 1
                if depth == 0:
                    break
            elif c == ';' and depth == 0:
                break
            j += 1
        if start < 0:
            out.append(('stmt', css[i:j + 1].strip()))
        else:
            out.append((css[i:start].strip(), css[start + 1:j]))
        i = j + 1
    return out


def split_at(s, seps):
    """Split s at top-level characters in seps (outside (), [] and strings)."""
    parts, depth, q, cur = [], 0, None, []
    for c in s:
        if q:
            cur.append(c)
            if c == q:
                q = None
            continue
        if c in '"\'':
            q = c
        elif c in '([':
            depth += 1
        elif c in ')]':
            depth -= 1
        elif depth == 0 and c in seps:
            parts.append(''.join(cur))
            cur = []
            continue
        cur.append(c)
    parts.append(''.join(cur))
    return parts


def decls(body):
    out = []
    for d in split_at(body, ';'):
        d = d.strip()
        if not d or ':' not in d:
            continue
        p, v = d.split(':', 1)
        out.append((p.strip(), v.strip()))
    return out


def complex_parts(sel):
    """`.a > .b:hover .c` -> [('', '.a'), ('>', '.b:hover'), (' ', '.c')]."""
    out, depth, q, cur, comb = [], 0, None, [], ''
    s = sel.strip()
    i = 0
    while i < len(s):
        c = s[i]
        if q:
            cur.append(c)
            if c == q:
                q = None
            i += 1
            continue
        if c in '"\'':
            q = c
        elif c in '([':
            depth += 1
        elif c in ')]':
            depth -= 1
        if depth == 0 and (c.isspace() or c in '>+~'):
            j = i
            while j < len(s) and (s[j].isspace() or s[j] in '>+~'):
                j += 1
            sym = s[i:j].strip() or ' '
            if cur:
                out.append((comb, ''.join(cur)))
                cur = []
            comb = sym
            i = j
            continue
        cur.append(c)
        i += 1
    if cur:
        out.append((comb, ''.join(cur)))
    return out


def simples(compound):
    """Split a compound selector into its simple selectors."""
    out, i, n = [], 0, len(compound)
    while i < n:
        c = compound[i]
        j = i + 1
        if c == '[':
            depth = 1
            while j < n and depth:
                depth += {'[': 1, ']': -1}.get(compound[j], 0)
                j += 1
        elif c == ':':
            if j < n and compound[j] == ':':
                j += 1
            while j < n and (compound[j].isalnum() or compound[j] in '-_'):
                j += 1
            if j < n and compound[j] == '(':
                depth = 1
                j += 1
                while j < n and depth:
                    depth += {'(': 1, ')': -1}.get(compound[j], 0)
                    j += 1
        else:
            while j < n and compound[j] not in '.#[:':
                if compound[j] == '\\':
                    j += 1
                j += 1
        out.append(compound[i:j])
        i = j
    return out


# ---------------------------------------------------------------- naming

def camel(s):
    return re.sub(r'-(\w)', lambda m: m.group(1).upper(), s)


def axis_option(mod):
    m = SIZE.match(mod)
    return ('size', m.group(1)) if m else (camel(mod), 'true')


def option_class(owner, mod):
    a, o = axis_option(mod)
    return f'{owner}--{a}-{o}'


def owner_mod(cls):
    if '--' in cls:
        o, m = cls.split('--', 1)
        return o, m
    return cls, None


RENAME = re.compile(r'\.(spectrum-[A-Z][\w-]*?)--([\w-]+)')


def rename(text):
    return RENAME.sub(lambda m: '.' + option_class(m.group(1), m.group(2)), text)


# ---------------------------------------------------------------- the model

class Comp:
    def __init__(self, name):
        self.name = name
        self.variants = collections.OrderedDict()        # axis -> option -> True, first-seen order
        self.compounds = []                              # ((axis, opt), ...) keys, first-seen order
        # [where, at, nested, decls, seq], in the sheet's order. where: 'base' (the component's
        # own rules; Port.order places each before or after @variants), ('opt', axis, option),
        # ('cmp', key)
        self.runs = []

    def option(self, mod):
        a, o = axis_option(mod)
        self.variants.setdefault(a, collections.OrderedDict()).setdefault(o, True)
        return a, o

    def add(self, where, at, nested, ds, seq):
        last = self.runs[-1] if self.runs else None
        if last and last[:3] == [where, at, nested]:
            last[3].extend(ds)                           # the next rule in the sheet: one block
        else:
            self.runs.append([where, at, nested, list(ds), seq])


class Port:
    def __init__(self):
        self.comps = collections.OrderedDict()     # name -> Comp, in first-seen order
        self.home = {}                             # component name -> package
        self.top = collections.defaultdict(list)   # package -> top-level text blocks
        self.n = collections.Counter()
        self.seq = 0                               # rules read, in the sheet's order

    def comp(self, name, pkg):
        if name not in self.comps:
            self.comps[name] = Comp(name)
            self.home[name] = pkg
        return self.comps[name]

    def rule(self, pkg, sel_list, body, at=()):
        ds = []
        for p, v in decls(body):
            if VENDOR.match(p):
                self.n['vendor declarations dropped'] += 1
                continue
            ds.append((p, v))
        if not ds:
            return
        self.seq += 1
        for sel in split_at(sel_list, ','):
            sel = sel.strip()
            if sel:
                self.place(pkg, sel, ds, at)

    def raw(self, pkg, sel, ds, at):
        text = f'{rename(sel)} {{\n' + ''.join(f'  {p}: {v};\n' for p, v in ds) + '}\n'
        for a in reversed(at):
            text = f'{a} {{\n' + text + '}\n'
        self.top[pkg].append(text)

    def place(self, pkg, sel, ds, at):
        parts = complex_parts(sel)
        root = None
        for i, (_, comp) in enumerate(parts):
            if any(s.startswith('.') and COMP.match(s[1:]) for s in simples(comp)):
                root = i
                break
        if root is None:
            self.n['top-level rules (no component class)'] += 1
            return self.raw(pkg, sel, ds, at)
        ss = simples(parts[root][1])
        if any(not s.startswith(('.', '[', ':', '#')) for s in ss):
            self.n['top-level rules (type selector in the root)'] += 1
            return self.raw(pkg, sel, ds, at)
        first = next(s[1:] for s in ss if s.startswith('.') and COMP.match(s[1:]))
        owner = owner_mod(first)[0]
        mods, others = [], []
        for s in ss:
            if s.startswith('.'):
                o, m = owner_mod(s[1:])
                if o == owner:
                    if m:
                        mods.append(m)
                    continue
            others.append(rename(s))
        join = lambda c: ' ' if c == ' ' else f' {c} '
        ctx = ''
        if root:
            ctx = rename(parts[0][1] + ''.join(join(c) + p for c, p in parts[1:root])) + join(parts[root][0])
        rest = ''.join(join(c) + rename(p) for c, p in parts[root + 1:])
        nested = (ctx + '&' + ''.join(others) + rest).strip()
        c = self.comp(owner, pkg)
        if at:
            self.n['rules under an at-rule, in their component'] += 1
        if not mods:
            where = 'base'
        elif len(mods) == 1:
            where = ('opt',) + c.option(mods[0])
        else:
            key = tuple(c.option(m) for m in mods)
            if key not in c.compounds:
                c.compounds.append(key)
            where = ('cmp', key)
            self.n['@compound rules'] += 1
        c.add(where, at, nested, ds, self.seq)

    def block(self, pkg, pre, body, at=()):
        """A top-level item or one inside at-rules (`at`, outermost first): an @media,
        @supports or @container block's rules keep its prelude, and one inside another both."""
        if pre == 'stmt':
            self.n['statements dropped'] += 1
        elif pre.startswith(('@media', '@supports', '@container')):
            prelude = re.sub(r'\s+', ' ', pre)
            for p2, b2 in blocks(body):
                self.block(pkg, p2, b2, at + (prelude,))
        elif pre.startswith('@keyframes') and not at:
            self.top[pkg].append(f'{pre} {{{body}}}\n')
        elif pre.startswith('@'):
            self.n[f'other at-rules dropped ({pre.split()[0]})'] += 1
        else:
            self.rule(pkg, pre, body, at)

    def sheet(self, pkg, css):
        for pre, body in blocks(strip_comments(css)):
            self.block(pkg, pre, body)

    def order(self):
        """Place each of a component's own rules before or after @variants. ccss ranks rules of
        one specificity by the block (the component's own before @variants, then its options,
        then @compound, then its own after @variants) and then where they're written; Spectrum's
        sheet by where they're written alone. A rule of the component's own goes after @variants
        where a modifier rule the sheet has before it sets one of its properties (under the same
        at-rules and selector), so that it still wins; before them otherwise. Counted: the rules
        whose order ccss can't keep, a modifier rule setting one of their properties on either
        side of them in the sheet."""
        for c in self.comps.values():
            mods = [r for r in c.runs if r[0] != 'base']
            for r in c.runs:
                if r[0] != 'base':
                    continue
                props = {p for p, _ in r[3]}
                side = {m[4] < r[4] for m in mods if m[1:3] == r[1:3] and props & {p for p, _ in m[3]}}
                r[0] = 'after' if True in side else 'before'
                if r[0] == 'after':
                    self.n["the component's own rules after @variants (a modifier rule before them sets a property of theirs)"] += 1
                if len(side) == 2:
                    self.n["the component's own rules between modifier rules setting a property of theirs (order not kept)"] += 1


# ---------------------------------------------------------------- emit

def emit_decls(ds, ind):
    return ''.join(f'{ind}{p}: {v};\n' for p, v in ds)


def emit_runs(runs, ind):
    """Runs (at-rules, nested selector, declarations) in the sheet's order: each under its
    at-rules, outermost first, then its nested selector (`&` for none)."""
    o = []
    for _, at, nested, ds, _ in runs:
        i = ind
        for a in at:
            o.append(f'{i}{a} {{\n')
            i += '  '
        if nested == '&':
            o.append(emit_decls(ds, i))
        else:
            o.append(f'{i}{nested} {{\n' + emit_decls(ds, i + '  ') + f'{i}}}\n')
        for _ in at:
            i = i[:-2]
            o.append(f'{i}}}\n')
    return ''.join(o)


def emit_comp(c):
    o = [f'.{c.name} {{\n', emit_runs([r for r in c.runs if r[0] == 'before'], '  ')]
    if c.variants:
        o.append('\n  @variants {\n')
        for a, opts in c.variants.items():
            o.append(f'    {a} {{\n')
            for name in opts:
                runs = [r for r in c.runs if r[0] == ('opt', a, name)]
                o.append(f'      {name} {{\n' + emit_runs(runs, '        ') + '      }\n')
            o.append('    }\n')
        if c.compounds:
            o.append('\n    @compound {\n')
            for key in c.compounds:
                head = ', '.join(f'{a}[{v}]' for a, v in key)
                runs = [r for r in c.runs if r[0] == ('cmp', key)]
                o.append(f'      {head} {{\n' + emit_runs(runs, '        ') + '      }\n')
            o.append('    }\n')
        o.append('  }\n')
    after = [r for r in c.runs if r[0] == 'after']
    if after:
        o.append('\n' + emit_runs(after, '  '))
    o.append('}\n')
    return ''.join(o)


# ---------------------------------------------------------------- the build's var() check

READS = re.compile(r'var\(\s*(--[A-Za-z0-9_-]+)')
SETS = re.compile(r'(?<![\w-])(--[A-Za-z0-9_-]+)\s*:')


def declare_unset(texts):
    """`texts` (a .ccss file's name: its text) with, at the top of each file, `@property --x {}`
    for each custom property the file reads with `var()` and no rule of the port sets.
    ccss refuses a `var()` naming a custom property no `.ccss` file or reference
    sheet declares, even with a fallback; an `@property` rule with no
    descriptors declares its name, and production leaves it out (dev writes
    it, outside the layers), so production's output doesn't change. Returns the texts and the
    names so declared."""
    set_ = {n for t in texts.values() for n in SETS.findall(t)}
    out, unset_all = {}, set()
    for f, t in texts.items():
        unset = sorted(set(READS.findall(t)) - set_)
        unset_all.update(unset)
        if unset:
            t = ('/* Read here and set by no rule of the port: declared for the var() check. */\n'
                 + ''.join('@property %s {}\n' % n for n in unset) + '\n' + t)
        out[f] = t
    return out, sorted(unset_all)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--npm', required=True)
    ap.add_argument('--out', required=True)
    a = ap.parse_args()
    pkgs = sorted(d for d in os.listdir(a.npm)
                  if os.path.exists(os.path.join(a.npm, d, 'package/dist/index.css')))
    port = Port()
    versions = {}
    for pkg in pkgs:
        versions[pkg] = json.load(open(os.path.join(a.npm, pkg, 'package/package.json')))['version']
        port.sheet(pkg, open(os.path.join(a.npm, pkg, 'package/dist/index.css')).read())
    tokens = os.path.join(a.npm, 'tokens/package/dist/css/index.css')
    versions['tokens'] = json.load(open(os.path.join(a.npm, 'tokens/package/package.json')))['version']
    port.sheet('tokens', open(tokens).read())

    port.order()
    shutil.rmtree(a.out, ignore_errors=True)
    os.makedirs(a.out)
    by_pkg = collections.defaultdict(list)
    for name, c in port.comps.items():
        by_pkg[port.home[name]].append(c)
    texts = {}
    for pkg in sorted(set(by_pkg) | set(port.top)):
        text = ''.join(emit_comp(c) + '\n' for c in by_pkg.get(pkg, []))
        text += '\n'.join(port.top.get(pkg, []))
        texts[pkg + '.ccss'] = text
    texts, unset = declare_unset(texts)
    port.n['custom properties read and set by no rule (declared)'] = len(unset)
    for fname, text in texts.items():
        with open(os.path.join(a.out, fname), 'w') as fh:
            fh.write(text)
    report = {'packages': versions, 'components': len(port.comps),
              'variants': sum(len(c.variants) for c in port.comps.values()),
              'options': sum(len(o) for c in port.comps.values() for o in c.variants.values()),
              'counts': dict(port.n)}
    with open(os.path.join(a.out, 'port-report.json'), 'w') as fh:
        json.dump(report, fh, indent=1)
    print(json.dumps({k: v for k, v in report.items() if k != 'packages'}, indent=1))


if __name__ == '__main__':
    main()
