#!/usr/bin/env python3
"""Spectrum 2 (@react-spectrum/s2) ported to ccss, mechanically, from its published package.

The corpus of CONTRIBUTING.md's contract lines 1 and 2: Spectrum 2's own styles compiled by
ccss, so ccss's output and Spectrum 2's can be weighed on one design. Spectrum 2 writes styles with
a build-time macro; the package ships what the macro made: atomic CSS (one declaration per class)
and, per style, either a static class string or a function from props to class names. Both are read
here, not run.

Each style becomes one ccss component:
  - the classes a style always adds are its base;
  - `if (props.x)` becomes a boolean variant `x` with option `true`, `if (props.x === "v")` an
    option `v` of variant `x`; a branch inside a branch becomes a @compound;
  - an `else` adds nothing: its classes go where the chain stands, and the branches override them
    in ccss's cascade. Of two branches of one chain on different variants, the first wins in
    Spectrum 2 (else if); the port orders variants so it wins in ccss too, or, where no order
    serves every chain, adds the pair as a @compound. Where two branches of different chains set
    one property, Spectrum 2's cascade layers decide, and the port does the same for that
    property. A key a later branch sets and an earlier one doesn't is dropped in Spectrum 2 when
    both conditions hold; ccss can't say "unless", so it stays, and the port lists those keys;
  - an option whose value isn't a ccss name as written (`40`, `1/2`) is renamed (`_40`, `_1_2`);
    the report keeps the values;
  - a class's CSS (its rules in Spectrum 2's sheet, with their at-rules and the selector after the
    class) is copied into the block: plain declarations as they are, `&:hover` and other simple
    pseudo-classes as ccss state blocks, other selectors (`:is(:lang(ja))`, `:has(...)`) as
    nested rules, `@media`, `@supports` and `@container` as at-rule blocks in the base, the
    variant option or the @compound.
A custom property a style reads with var() and no rule of the port sets (Provider.css's
`--s2-scale` and `--s2-font-size-base`, set on `:root` outside any style; `--s2-font-family-sans`,
left for the app to set) is declared at the top of the file that reads it with an `@property` rule
with no descriptors, which production leaves out: a var() naming a property declared nowhere is a
build error. The report counts them.
What ccss can't hold yet stays as a top-level rule on the dev class names (as the Spectrum CSS port
did): a selector that needs another of the component's classes (a class chain). In a production
build the resolver adds the classes those rules name.

States (--states): Spectrum 2 passes an element's interaction states to its style functions as
props (`isHovered`, `isPressed`, `isFocusVisible`, ...), and the function picks classes in JS. The
react-aria-components elements Spectrum 2 renders also carry those states as data attributes
(`data-hovered`, ...). With --states, a boolean prop `isX` whose attribute `data-x` appears in
react-aria-components 1.23.0 (RAC_STATE_ATTRS, read from its dist) becomes a ccss state block
`&[data-x]` instead of a variant, so the resolver no longer chooses it. The port assumes the
attribute is on the element the style is applied to; for a style on an inner element it would be on
an ancestor, and the selector would be `[data-x] &`, the same size. Specificity, not the if/else
chain, then decides between two states: the port orders the state blocks in each variant block
so that a winner comes later, and copies a winner that specificity or order can't make win into
the rule of both, as it does for variants. With --state-guards, a branch after a state's branch is
written with that state absent (`&[data-hovered]:not([data-pressed])`), as the if/else reads:
the two rules never match together and need no order. With --no-guard-text as well, every block
stays where --state-guards puts it but the :not() is left out, for comparing the guards the compiler
generates from block order with the port's; with --guard-order too, each block a guard was written for
comes before the blocks of the states that guard named, the order an author writes for generated
guards (--state-guards alone leaves a guarded block's place free: its guard decides). --states takes `all`, `all-isA,isB` or `isA,isB`.

Priority copies: a copy matters only where the loser sets the property to another value under
at-rules that hold wherever the winner's rule does; whatever beats the winner must beat its copy
too (carried until nothing changes). Where a rule under more at-rules (forced colors) ranks above
another in Spectrum 2's layers, the same copies apply across at-rules; --no-cross-at leaves that
out, since with every state a variant the copies multiply past what the prototypes finish. Two
placements are compared only where both can apply: a chain takes a branch only where none of its
earlier branches' conditions hold, so the classes of an `else` after `size === "L"`, though written
in the base, never compete with the `size` `L` option's (`untaken`).

Theme: Spectrum 2 writes a themed color as `light-dark(light, dark)`. With --theme inplace the port
keeps it; with --theme vars each such declaration becomes `var(--t-...)`, named the way @inject
names its variables (component, variant, option, property, state); with --theme tokens one
variable stands for each light/dark pair, as a design system's tokens would. theme.ccss sets them
under @scheme[light] and @scheme[dark]. (@inject itself takes no custom properties and no @compound, and
Spectrum 2 themes both, so the port writes what @inject would make.)

Rules of Spectrum 2's sheet that belong to no style's classes (@font-face, @keyframes, the page's
own rules) are left out of both sides and reported.

Usage: s2-port.py --pkg <@react-spectrum/s2 package dir> --css <its dist bundled to one sheet>
                  --out <corpus dir> --theme inplace|vars|tokens
Writes the corpus (.ccss), port.json (styles, decision trees, counts) and s2-ref/ (Spectrum 2's
side: s2.css, its class rules each once, and s2-styles.js, its style functions and static strings).
"""
import argparse, collections, itertools, json, os, re, shutil, sys

# ---------------------------------------------------------------- CSS parsing


def strip_comments(css):
    return re.sub(r'/\*.*?\*/', '', css, flags=re.S)


def blocks(css):
    """Top-level items of a CSS text: ('stmt', text) or (prelude, body)."""
    out, i, n = [], 0, len(css)
    while i < n:
        while i < n and css[i] in ' \t\r\n':
            i += 1
        if i >= n:
            break
        j, q = i, None
        while j < n:
            c = css[j]
            if q:
                if c == '\\':
                    j += 1
                elif c == q:
                    q = None
            elif c in '"\'':
                q = c
            elif c == ';':
                out.append(('stmt', css[i:j + 1].strip()))
                i = j + 1
                break
            elif c == '{':
                depth, k, q2 = 1, j + 1, None
                while k < n and depth:
                    d = css[k]
                    if q2:
                        if d == '\\':
                            k += 1
                        elif d == q2:
                            q2 = None
                    elif d in '"\'':
                        q2 = d
                    elif d == '{':
                        depth += 1
                    elif d == '}':
                        depth -= 1
                    k += 1
                out.append((css[i:j].strip(), css[j + 1:k - 1]))
                i = k
                break
            j += 1
        else:
            tail = css[i:].strip()
            if tail:
                out.append(('stmt', tail))
            break
    return out


def split_top(s, sep=','):
    """Split at `sep` outside parentheses, brackets and strings."""
    out, depth, q, cur = [], 0, None, []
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
        elif c == sep and depth == 0:
            out.append(''.join(cur))
            cur = []
            continue
        cur.append(c)
    out.append(''.join(cur))
    return out


def decls(body):
    """(property, value) pairs of a declaration list (nested rules skipped by the caller)."""
    out = []
    for d in split_top(body, ';'):
        d = d.strip()
        if not d or ':' not in d:
            continue
        p, v = d.split(':', 1)
        out.append((p.strip(), v.strip()))
    return out


class LayerOrder:
    """Cascade-layer order: sibling layers by first appearance; a rule directly in a layer beats
    the rules in its sub-layers; unlayered beats layered."""
    INF = 1 << 30

    def __init__(self):
        self.kids = {(): {}}

    def add(self, path):
        for k in range(len(path)):
            parent = tuple(path[:k])
            sib = self.kids.setdefault(parent, {})
            if path[k] not in sib:
                sib[path[k]] = len(sib)
            self.kids.setdefault(tuple(path[:k + 1]), {})

    def key(self, path):
        if path is None:
            return (self.INF,)
        self.add(path)
        return tuple(self.kids[tuple(path[:k])][path[k]] for k in range(len(path))) + (self.INF,)


def flatten(css, order=None):
    """Every style rule of a sheet with nesting resolved: dicts with layer (path tuple or None),
    at (tuple of at-rule preludes), sel (selector), decls, idx (source position). Also returns
    the LayerOrder and the items no style rule holds (@font-face, @keyframes, @property)."""
    order = order or LayerOrder()
    rules, others = [], []

    def walk(text, layer, at, parent):
        for pre, body in blocks(text):
            if pre == 'stmt':
                if body.startswith('@layer'):
                    for nm in body[len('@layer'):].rstrip(';').split(','):
                        nm = nm.strip()
                        if nm:
                            order.add((layer or ()) + tuple(nm.split('.')))
                continue
            if pre.startswith('@layer'):
                nm = pre[len('@layer'):].strip()
                path = (layer or ()) + (tuple(nm.split('.')) if nm else ('<anon>',))
                order.add(path)
                walk(body, path, at, parent)
            elif pre.startswith(('@media', '@supports', '@container')):
                walk(body, layer, at + (re.sub(r'\s+', ' ', pre),), parent)
            elif pre.startswith('@'):
                others.append(pre + '{' + body + '}')
            else:
                sels = [s.strip() for s in split_top(pre)]
                if parent is not None:
                    full = []
                    for p in parent:
                        for s in sels:
                            full.append(s.replace('&', p) if '&' in s else p + ' ' + s)
                    sels = full
                flat = re.sub(r'\{[^{}]*\}', '', body)
                while re.search(r'\{[^{}]*\}', flat):
                    flat = re.sub(r'[^;{}]*\{[^{}]*\}', '', flat)
                ds = decls(flat)
                if ds:
                    rules.append({'layer': layer, 'at': at, 'sels': sels, 'decls': ds, 'idx': len(rules)})
                inner = [(p, b) for p, b in blocks(body) if p != 'stmt']
                if inner:
                    walk('\n'.join(p + '{' + b + '}' for p, b in inner), layer, at, sels)

    walk(strip_comments(css), None, (), None)
    return rules, order, others


LEAD = re.compile(r'((?:\.[A-Za-z_-][\w-]*)+)(.*)', re.S)


def lead_classes(sel):
    """(classes the selector's first compound requires, the rest), or None if it doesn't start
    with a class."""
    m = LEAD.fullmatch(sel.strip())
    if not m:
        return None
    return [c for c in m.group(1).split('.') if c], m.group(2)


# ---------------------------------------------------------------- Spectrum 2's style functions

COND = re.compile(r'props\.(\w+)(?:\s*===\s*("(?:[^"\\]|\\.)*"))?')
ADD = re.compile(r"rules\s*\+=\s*'\s*([^'\s]+)\s*';")
NOOP = [re.compile(x) for x in (
    r'let\s[^;]*;', r';', r'rules\s*\+=\s*p\[0\];', r'\w+\s*=\s*true;', r'return\s+rules;?',
    r"rules\s*\+=\s*\(String\(overrides[^\n]*")]


class FnParser:
    """The statements Spectrum 2's macro emits, as its bundler printed them: blocks, `if (...)`
    with or without braces and `else`, `rules += ' class';`, and the override preamble."""
    def __init__(self, s):
        self.s, self.i = s, 0

    def ws(self):
        while True:
            m = re.compile(r'\s+|//[^\n]*|/\*.*?\*/', re.S).match(self.s, self.i)
            if not m or m.end() == self.i:
                return
            self.i = m.end()

    def parens(self):
        depth, q, i = 1, None, self.i
        while depth:
            c = self.s[i]
            if q:
                if c == '\\':
                    i += 1
                elif c == q:
                    q = None
            elif c in '"\'':
                q = c
            elif c == '(':
                depth += 1
            elif c == ')':
                depth -= 1
            i += 1
        text, self.i = self.s[self.i:i - 1], i
        return text

    def items(self):
        out = []
        while True:
            self.ws()
            if self.i >= len(self.s) or self.s[self.i] == '}':
                return out
            out.append(self.stmt())

    def stmt(self):
        self.ws()
        s, i = self.s, self.i
        if s.startswith('{', i):
            self.i += 1
            items = self.items()
            if not s.startswith('}', self.i):
                raise ValueError('unclosed block')
            self.i += 1
            return ('block', items)
        m = re.compile(r'if\s*\(').match(s, i)
        if m:
            self.i = m.end()
            cond = self.parens().strip()
            then = self.stmt()
            self.ws()
            m2 = re.compile(r'else\b').match(s, self.i)
            els = None
            if m2:
                self.i = m2.end()
                els = self.stmt()
            return ('if', cond, then, els)
        m = re.compile(r'for\s*\(').match(s, i)
        if m:
            self.i = m.end()
            self.parens()
            self.stmt()
            return ('noop',)
        m = ADD.match(s, i)
        if m:
            self.i = m.end()
            return ('add', m.group(1))
        for p in NOOP:
            m = p.match(s, i)
            if m:
                self.i = m.end()
                return ('noop',)
        raise ValueError('unparsed: ' + s[i:i + 80])


def cond_of(text):
    """(prop, value or True) for a props condition, 'guard' for an override flag, else None."""
    if re.fullmatch(r'!\w+', text):
        return 'guard'
    m = COND.fullmatch(text)
    if not m:
        return None
    return (m.group(1), json.loads(m.group(2)) if m.group(2) else True)


def to_tree(stmts):
    node = []
    for st in stmts:
        if st[0] == 'add':
            node.append(('add', st[1]))
        elif st[0] == 'block':
            node.extend(to_tree(st[1]))
        elif st[0] == 'if':
            c = cond_of(st[1])
            if c is None:
                raise ValueError('condition: ' + st[1])
            if c == 'guard':
                node.extend(to_tree([st[2]]))
                continue
            chain, cur = [], st
            while True:
                chain.append((cond_of(cur[1]), to_tree([cur[2]])))
                e = cur[3]
                if e is None:
                    break
                if e[0] == 'if' and cond_of(e[1]) not in (None, 'guard'):
                    cur = e
                    continue
                chain.append((None, to_tree([e])))
                break
            node.append(('chain', chain))
    return node


def find_close(s, i):
    """Index just past the block whose '{' is at s[i]; aware of strings, templates, comments."""
    stack, i = ['{'], i + 1
    while stack:
        c, top = s[i], stack[-1]
        if top == '`':
            if c == '\\':
                i += 1
            elif c == '`':
                stack.pop()
            elif c == '$' and s[i + 1] == '{':
                stack.append('{')
                i += 1
        elif top in '\'"':
            if c == '\\':
                i += 1
            elif c == top:
                stack.pop()
        elif top == '/':
            if c == '\\':
                i += 1
            elif c == '/':
                stack.pop()
        else:
            if c == '/' and s[i + 1] == '/':
                i = s.index('\n', i)
                continue
            if c == '/' and s[i + 1] == '*':
                i = s.index('*/', i) + 2
                continue
            if c == '/' and s[i - 1] in '(,=:[!&|?{};\n ':
                stack.append('/')
            elif c in '\'"`({[':
                stack.append(c)
            elif c in ')}]':
                stack.pop()
        i += 1
    return i


def parse_fn(src):
    """A style function's decision tree: a node is a list of items, ('add', class) or
    ('chain', [(condition or None, node), ...]); a condition is (prop, value or True)."""
    body = src[src.index('{') + 1:src.rindex('}')]
    guards = len(re.findall(r'if \(!\w+\) rules', body))
    p = FnParser(body)
    stmts = p.items()
    p.ws()
    if p.i != len(body):
        raise ValueError('trailing: ' + body[p.i:p.i + 80])
    adds = len(re.findall(r"rules \+= '", src))
    return to_tree(stmts), adds, guards


def count_adds(node):
    n = 0
    for it in node:
        if it[0] == 'add':
            n += 1
        else:
            n += sum(count_adds(b) for _, b in it[1])
    return n


def evaluate_ctx(node, props, ctx=(), out=None):
    """evaluate(), with each class's key path: the conditions of the branches taken to it, as a
    sorted tuple of (prop, option) like the port's contexts."""
    out = [] if out is None else out
    for it in node:
        if it[0] == 'add':
            out.append((it[1], ctx))
            continue
        for cond, branch in it[1]:
            if cond is None:
                evaluate_ctx(branch, props, ctx, out)
                break
            axis, val = cond
            if (props.get(axis) == val) if val is not True else bool(props.get(axis)):
                c2 = ctx if any(a == axis for a, _ in ctx) else tuple(sorted(ctx + ((axis, opt_name(val)),)))
                evaluate_ctx(branch, props, c2, out)
                break
    return out


def evaluate(node, props, out):
    """The classes a parsed style function adds for props (Spectrum 2's own semantics)."""
    for it in node:
        if it[0] == 'add':
            out.append(it[1])
            continue
        for cond, branch in it[1]:
            if cond is None or (props.get(cond[0]) == cond[1] if cond[1] is not True
                                else bool(props.get(cond[0]))):
                evaluate(branch, props, out)
                break
    return out


STATIC = re.compile(r'"(\s?[A-Za-z_-][\w-]*(?:\s[A-Za-z_-][\w-]*)*)"')


def extract(pkg):
    """Every style in dist/private: (module, name, kind, source)."""
    styles = []
    root = os.path.join(pkg, 'dist', 'private')
    for d, _, fs in sorted(os.walk(root)):
        for f in sorted(fs):
            if not f.endswith('.mjs'):
                continue
            path = os.path.join(d, f)
            mod = os.path.relpath(path, root)[:-len('.mjs')]
            s = open(path).read()
            spans = []
            for m in re.finditer(r'function anonymous\(', s):
                b = s.index('{', m.end())
                e = find_close(s, b)
                pre = s[max(0, m.start() - 120):m.start()]
                v = re.search(r'\$var\$(\w+)\s*=\s*$', pre)
                styles.append((mod, v.group(1) if v else None, 'fn', s[m.start():e]))
                spans.append((m.start(), e))
            for m in STATIC.finditer(s):
                if any(a <= m.start() < b for a, b in spans):
                    continue
                pre = s[max(0, m.start() - 120):m.start()]
                v = re.search(r'\$var\$(\w+)\s*=\s*$', pre)
                styles.append((mod, v.group(1) if v else None, 'static', m.group(0)))
    return styles


# ---------------------------------------------------------------- light-dark()

def light_dark(v, which):
    """v with every light-dark(a, b) replaced by a (which=0) or b (which=1)."""
    out, i = [], 0
    while True:
        j = v.find('light-dark(', i)
        if j < 0:
            out.append(v[i:])
            return ''.join(out)
        out.append(v[i:j])
        k, depth = j + len('light-dark('), 1
        start = k
        while depth:
            if v[k] == '(':
                depth += 1
            elif v[k] == ')':
                depth -= 1
            k += 1
        args = split_top(v[start:k - 1])
        out.append(light_dark(args[which].strip(), which))
        i = k


# ---------------------------------------------------------------- the port

SIMPLE_STATE = re.compile(r'(?::{1,2}[A-Za-z_][\w-]*|\[[^\]]+\])+')
IDENT = re.compile(r'[A-Za-z_][\w-]*')


def kebab(s):
    s = re.sub(r'([a-z0-9])([A-Z])', r'\1-\2', s)
    return re.sub(r'[^A-Za-z0-9-]+', '-', s).strip('-').lower()


# Boolean data attributes react-aria-components 1.23.0 sets on its elements (dist/private/*.mjs).
RAC_STATE_ATTRS = {
    'allows-dragging', 'allows-removing', 'allows-sorting', 'completed', 'current', 'current-ancestor',
    'disabled', 'dragging', 'drop-target', 'empty', 'entering', 'exiting', 'expanded', 'focus-visible',
    'focus-visible-within', 'focus-within', 'focused', 'has-child-items', 'has-descendants',
    'has-submenu', 'hovered', 'indeterminate', 'inert', 'invalid', 'open', 'outside-month',
    'outside-visible-range', 'pending', 'placeholder', 'pressed', 'readonly', 'required', 'resizing',
    'selected', 'selection-end', 'selection-start', 'today', 'unavailable',
}


def state_attr(prop):
    """`isFocusVisible` -> `focus-visible`, when react-aria-components sets that attribute."""
    if not re.fullmatch(r'is[A-Z]\w*', prop):
        return None
    k = kebab(prop[2:])
    for cand in (k, k.replace('-', '')):
        if cand in RAC_STATE_ATTRS:
            return cand
    return None


def compatible(a, b):
    """Two contexts that can hold together: no variant at two options."""
    A = dict(a)
    return not any(x in A and A[x] != v for x, v in b)


def state_filter(spec):
    """--states: None (none), `all`, `all-isA,isB` (all but those), or `isA,isB` (only those)."""
    if not spec:
        return lambda prop: False
    if spec == 'all':
        return lambda prop: True
    if spec.startswith('all-'):
        but = set(spec[4:].split(','))
        return lambda prop: prop not in but
    only = set(spec.split(','))
    return lambda prop: prop in only


def opt_name(v):
    """The ccss option for a prop value: a ccss name (letters, digits, `-`, `_`, not starting
    with a digit or `-`); other characters are written as `_`."""
    if v is True:
        return 'true'
    o = re.sub(r'[^A-Za-z0-9_-]', '_', v)
    return '_' + o if not o or not IDENT.fullmatch(o) else o


def untaken(comp, path, ctx):
    """Whether a placement on `path` ((chain, branch) pairs) can't apply together with context
    `ctx`: a chain takes a branch only where none of its earlier branches' conditions hold, and
    `ctx` holds one. An `else` branch's classes stand in the base, so its context alone doesn't
    say that `size` is neither `L` nor `S`."""
    on = dict(ctx)
    for chain, bi in path:
        if any(c is not None and on.get(c[0]) == c[1] for c in comp.chain_conds[chain][:bi]):
            return True
    return False


class Comp:
    def __init__(self, name):
        self.name = name
        self.blocks = collections.OrderedDict()   # ctx (tuple of (axis, opt)) -> [rule]
        self.axes = collections.OrderedDict()     # axis -> [options]
        self.beats = set()                        # (ctx_hi, ctx_lo) priority pairs
        self.values = {}                          # axis -> {option: the prop value}
        self.placements = []                      # (ctx, tree path, rule)
        self.chains = 0
        self.chain_conds = {}                     # chain -> each branch's (axis, option), None for else
        self.chain_beats = set()
        self.chain_props = collections.defaultdict(set)   # (hi, lo) -> properties the chain decides
        self.beat_rows = collections.defaultdict(list)    # (hi, lo) -> how Spectrum 2 ranks them, per key
                                                  # (single-state pairs of the base and options only)
        self.only = {}                            # (hi, lo) -> properties, for layer-decided pairs
        self.only_at = collections.defaultdict(dict)   # (hi, lo) -> {property: at-rules of hi's rule}


class Port:
    def __init__(self, s2_rules, order, theme, states=None, guards=False, cross_at=True, rank_b=False,
                 guard_text=True, guard_order=False):
        self.order, self.theme, self.guards, self.cross_at = order, theme, guards, cross_at
        self.guard_text, self.guard_order = guard_text, guard_order
        self.rank_b = rank_b
        self.design_cols = collections.defaultdict(list)   # (component, state pair) -> columns it counts in
        self.design_rows = []
        self.decisive_rows = []
        self.want_state = state_filter(states)
        self.states, self.state_map = {}, {}
        self.token_names = {}
        self.by_class = collections.defaultdict(list)
        self.dropped_values = collections.Counter()
        seen = set()
        for r in s2_rules:
            for sel in r['sels']:
                lc = lead_classes(sel)
                if not lc:
                    continue
                cls, rest = lc
                ds = list(r['decls'])
                if not ds:
                    continue
                key = (tuple(cls), rest, r['layer'], r['at'], tuple(ds))
                if key in seen:
                    continue
                seen.add(key)
                rule = {'need': cls[1:], 'suffix': rest, 'layer': r['layer'], 'at': r['at'],
                        'decls': ds, 'lkey': order.key(r['layer']), 'idx': r['idx'], 'cls': cls[0]}
                self.by_class[cls[0]].append(rule)
        self.n = collections.Counter()
        self.theme_vals = {'light': collections.OrderedDict(), 'dark': collections.OrderedDict()}
        self.raw = collections.defaultdict(list)   # file -> top-level rules
        self.missing = collections.Counter()
        self.names = set()

    def comp_name(self, mod, var, i):
        base = kebab(os.path.basename(mod)) + '-' + (kebab(var) if var else f's{i}')
        name, k = base, 2
        while name in self.names:
            name, k = f'{base}-{k}', k + 1
        self.names.add(name)
        return name

    def place(self, comp, ctx, classes, path):
        for c in classes:
            rules = self.by_class.get(c)
            if not rules:
                self.missing[c] += 1
                continue
            for r in rules:
                comp.blocks.setdefault(ctx, []).append(r)
                comp.placements.append((ctx, path, r))

    def walk(self, comp, node, ctx, path=()):
        """Place a node's classes at ctx (a sorted tuple of (variant, option)); returns the
        contexts it placed classes at. Records, for every chain, that each branch (and all inside
        it) beats everything inside the branches after it, on the properties the branch sets."""
        placed = set()
        here = [it[1] for it in node if it[0] == 'add']
        if here:
            self.place(comp, ctx, here, path)
            placed.add(ctx)
        for it in node:
            if it[0] != 'chain':
                continue
            comp.chains += 1
            chain = comp.chains
            comp.chain_conds[chain] = [None if cond is None or opt_name(cond[1]) is None else (cond[0], opt_name(cond[1]))
                                       for cond, _ in it[1]]
            earlier = []
            guard = ()       # with --state-guards: the earlier branches' states, as absent
            for bi, (cond, sub) in enumerate(it[1]):
                bpath = path + ((chain, bi),)
                start = len(comp.placements)
                here_ctx = tuple(sorted(ctx + guard))
                if cond is None:
                    inner = self.walk(comp, sub, here_ctx, bpath)
                else:
                    axis, val = cond
                    opt = opt_name(val)
                    if opt is None:
                        self.n['options not an ident (dropped)'] += 1
                        self.dropped_values[f'{axis}={val}'] += 1
                        continue
                    fixed = dict(here_ctx).get(axis)
                    if fixed is not None:
                        if fixed != opt:
                            self.n['branches that cannot be taken (dropped)'] += 1
                            continue
                        inner = self.walk(comp, sub, here_ctx, bpath)
                        self.beat(comp, earlier, inner, self.branch_vals(comp, start), cond)
                        placed |= inner
                        break
                    comp.axes.setdefault(axis, [])
                    if opt not in comp.axes[axis]:
                        comp.axes[axis].append(opt)
                        comp.values.setdefault(axis, {})[opt] = val
                        if opt != 'true' and opt != val:
                            self.n['options renamed (not a ccss name as written)'] += 1
                    c2 = tuple(sorted(here_ctx + ((axis, opt),)))
                    inner = self.walk(comp, sub, c2, bpath)
                    if not inner:
                        self.n['empty branches (cannot hold back later ones)'] += 1
                    if self.guards and self.want_state(axis) and state_attr(axis):
                        guard += ((axis, 'not'),)
                        self.n['state guards (a later branch written as :not)'] += 1
                cur = self.branch_vals(comp, start)
                self.beat(comp, earlier, inner, cur, cond)
                bp = collections.defaultdict(set)
                for c, _, r in comp.placements[start:]:
                    bp[c].update(p for p, _ in r['decls'])
                earlier.append((bp, cur, cond))
                placed |= inner
        return placed

    @staticmethod
    def branch_vals(comp, start):
        """A branch's declarations: ctx -> {(at-rules, selector tail, classes, property): (value,
        Spectrum 2's class)}."""
        out = collections.defaultdict(dict)
        for c, _, r in comp.placements[start:]:
            for p, v in r['decls']:
                out[c][(r['at'], r['suffix'], tuple(r['need']), p)] = (v, r['cls'])
        return out

    def s2_value(self, comp, hi, lo, key):
        """Spectrum 2's own value for a key with exactly hi's and lo's conditions on (its style
        function run on those props; the later layer wins among the rules that apply)."""
        props = {a: True if o == 'true' else comp.values.get(a, {}).get(o, o) for a, o in hi + lo}
        at, sfx, need, p = key
        best = None
        for c in evaluate(comp.tree, props, []):
            for r in self.by_class.get(c, ()):
                if r['suffix'] == sfx and tuple(r['need']) == tuple(need) and set(r['at']) <= set(at):
                    for p2, v in r['decls']:
                        if p2 == p and (best is None or (r['lkey'], r['idx']) > best[0]):
                            best = ((r['lkey'], r['idx']), v)
        return None if best is None else best[1]

    def decisive(self, comp):
        """G3's decisive relation. For every configuration (each variant prop at each of
        its options or unset), every two states s1, s2 on (the others off), each property
        and each at-rule context X: Spectrum 2's winner in X (its function run on those
        props; across at-rules the later layer wins) must lie in X and hold exactly one
        of the two states, say s1. The best rival is the placement in X whose
        conditions hold, with s2 and without s1 (the most variant-specific, then the later layer).
        If their values differ, s1 beats s2 decisively there. The scope is the base and its options
        when neither has two variant conditions, else the @compound both are in; a @compound on one
        side only (or two different ones) ranks by block, not by state, and is recorded apart."""
        is_state = lambda a: bool(state_attr(a)) and self.want_state(a)
        states = [a for a in comp.axes if is_state(a)]
        if len(states) < 2:
            return
        variants = [a for a in comp.axes if not is_state(a)]
        by_key = collections.defaultdict(list)
        for ctx, path, r in comp.placements:
            for p, v in r['decls']:
                by_key[(r['suffix'], tuple(r['need']), p)].append(
                    (dict(ctx), tuple(r['at']), (r['lkey'], r['idx']), v, ctx, r['cls']))
        contexts = {k: {e[1] for e in lst} for k, lst in by_key.items()}
        pval = lambda a, o: True if o == 'true' else comp.values.get(a, {}).get(o, o)
        var_part = lambda ctx: tuple(x for x in ctx if not is_state(x[0]))
        found = {}
        for combo in itertools.product(*[[None] + list(comp.axes[a]) for a in variants]):
            V = {a: o for a, o in zip(variants, combo) if o is not None}
            base = {a: pval(a, o) for a, o in V.items()}
            for s1, s2 in itertools.combinations(states, 2):
                props = dict(base)
                props[s1] = props[s2] = True
                applied = collections.defaultdict(list)
                for cls, ctx in evaluate_ctx(comp.tree, props):
                    for r in self.by_class.get(cls, ()):
                        for p, v in r['decls']:
                            applied[(r['suffix'], tuple(r['need']), p)].append(
                                (tuple(r['at']), (r['lkey'], r['idx']), v, ctx, cls))
                for k, ents in applied.items():
                    for X in sorted(contexts.get(k, ())):
                        app = [e for e in ents if set(e[0]) <= set(X)]
                        if not app:
                            continue
                        w = max(app, key=lambda e: e[1])
                        if w[0] != X:
                            continue
                        wc = dict(w[3])
                        h1, h2 = wc.get(s1) == 'true', wc.get(s2) == 'true'
                        if h1 == h2:
                            continue
                        win, lose = (s1, s2) if h1 else (s2, s1)
                        rivals = [e for e in by_key[k] if e[1] == X and e[0].get(lose) == 'true' and win not in e[0]
                                  and all(o == 'true' if a in (s1, s2) else (not is_state(a) and V.get(a) == o)
                                          for a, o in e[0].items())]
                        if not rivals:
                            continue
                        b = max(rivals, key=lambda e: (len(var_part(e[4])), e[2]))
                        if b[3] == w[2]:
                            continue
                        vw, vb = var_part(w[3]), var_part(b[4])
                        if len(vw) <= 1 and len(vb) <= 1:
                            scope = 'base and options'
                        elif len(vw) >= 2 and vw == vb:
                            scope = '@compound ' + ' '.join(a if o == 'true' else f'{a}={o}' for a, o in vw)
                        elif len(vw) >= 2 and len(vb) <= 1:
                            scope = 'not a state order: the winner is a @compound (ranks after options anyway)'
                        elif len(vw) <= 1:
                            scope = 'not a state order: the rival is a @compound (it wins in ccss by block)'
                        else:
                            scope = 'not a state order: two different @compounds'
                        key = (X, scope, win, lose, k, w[3], b[4])
                        if key not in found:
                            found[key] = {'component': comp.name, 'at': list(X), 'scope': scope, 'winner': win,
                                          'loser': lose, 'key': {'at': list(X), 'suffix': k[0], 'need': list(k[1]),
                                                                 'property': k[2]},
                                          'w_ctx': [list(x) for x in w[3]], 'w_value': w[2], 'w_class': w[4],
                                          'b_ctx': [list(x) for x in b[4]], 'b_value': b[3], 'b_class': b[5],
                                          'configurations': 0, 'example': dict(V)}
                        found[key]['configurations'] += 1
        self.decisive_rows.extend(found.values())
        self.n['decisive: components with an edge'] += bool(found)

    def design_pair(self, hi, lo):
        """Two contexts of one state each, in the base or one option, that can apply together:
        the pairs G3's B would order once per component."""
        # (by the axes themselves: self.states is the component's only once emit sets it)
        def split(ctx):
            st = tuple(x for x in ctx if state_attr(x[0]) and self.want_state(x[0]))
            return len(ctx) - len(st), st
        (vh, sh), (vl, sl) = split(hi), split(lo)
        return vh <= 1 and vl <= 1 and len(sh) == 1 and len(sl) == 1 and sh != sl and compatible(hi, lo)

    def beat(self, comp, earlier, inner, cur, cond):
        """An earlier branch of a chain beats a later one, on the properties it sets. For the
        design count, a row per key both set (or one row saying they set none in common)."""
        for bp, bv, bcond in earlier:
            for h, props in bp.items():
                for l in inner:
                    comp.beats.add((h, l))
                    comp.chain_beats.add((h, l))
                    comp.chain_props[(h, l)] |= props
                    if not self.design_pair(h, l):
                        continue
                    hv, lv = bv.get(h, {}), cur.get(l, {})
                    common = [k for k in hv if k in lv]
                    for k in common:
                        comp.beat_rows[(h, l)].append({
                            'how': 'chain', 'key': k, 'hi': hv[k][0], 'lo': lv[k][0],
                            'classes': [hv[k][1], lv[k][1]], 'branches': [bcond, cond]})
                    if not common:
                        comp.beat_rows[(h, l)].append({
                            'how': 'chain', 'key': None, 'hi': None, 'lo': None, 'classes': None,
                            'branches': [bcond, cond], 'hi_props': sorted(props)})

    def themed(self, comp, ctx, prop, value, state):
        if self.theme == 'inplace' or 'light-dark(' not in value:
            return value
        pair = (light_dark(value, 0), light_dark(value, 1))
        if self.theme == 'tokens':
            # one variable per light/dark pair, as a design system's tokens name them
            name = self.token_names.get(pair)
            if name is None:
                name = self.token_names[pair] = f'--t-{len(self.token_names)}'
        else:
            # one variable per declaration, as @inject mints them
            parts = [comp.name] + [f'{a}-{o}' for a, o in ctx] + [prop.lstrip('-')] + ([state] if state else [])
            base = '--t-' + kebab('-'.join(parts))
            name, k = base, 2
            while name in self.theme_vals['light']:
                name, k = f'{base}-{k}', k + 1
        self.theme_vals['light'][name], self.theme_vals['dark'][name] = pair
        self.n[f'themed declarations ({self.theme})'] += 1
        return f'var({name})'

    # ------------------------------------------------------------ emit

    def layer_pairs(self, comp):
        """Where two placements that can apply together set one property (same at-rules and
        selector), Spectrum 2's layers decide; record that the winner's context beats the
        loser's, for that property only. Placements in different branches of one chain never
        apply together in Spectrum 2: the chain decides those. Also returns the keys a later
        branch sets that an earlier one doesn't (Spectrum 2 drops them when both conditions hold;
        ccss has no way to say "unless")."""
        by_key = collections.defaultdict(list)
        for ctx, path, r in comp.placements:
            for p, v in r['decls']:
                by_key[(r['at'], r['suffix'], tuple(r['need']), p)].append(
                    (ctx, dict(path), (r['lkey'], r['idx']), v, r['cls']))
        for key, lst in by_key.items():
            for i in range(len(lst)):
                for j in range(i + 1, len(lst)):
                    (c1, p1, k1, v1, s1), (c2, p2, k2, v2, s2) = lst[i], lst[j]
                    if c1 == c2 or any(c in p2 and p2[c] != b for c, b in p1.items()):
                        continue
                    if untaken(comp, p1.items(), c2) or untaken(comp, p2.items(), c1):
                        self.n['placement pairs never together (an earlier branch holds)'] += 1
                        continue
                    d1, d2 = dict(c1), dict(c2)
                    if any(a in d1 and d1[a] != v for a, v in d2.items()):
                        continue
                    hi, lo = (c1, c2) if k1 > k2 else (c2, c1)
                    if self.design_pair(hi, lo):
                        w = [(v1, s1, k1), (v2, s2, k2)]
                        if k1 < k2:
                            w.reverse()
                        comp.beat_rows[(hi, lo)].append({
                            'how': 'layers', 'key': key, 'hi': w[0][0], 'lo': w[1][0],
                            'classes': [w[0][1], w[1][1]], 'layers': [repr(w[0][2]), repr(w[1][2])]})
                    comp.beats.add((hi, lo))
                    comp.only.setdefault((hi, lo), set()).add(key[3])
                    comp.only_at[(hi, lo)].setdefault(key[3], set()).add(key[0])
        # Under different at-rules, two placements both apply where both at-rules hold (forced
        # colors and a hover state): Spectrum 2's layers decide there too.
        # Only where the rule under more at-rules ranks higher: the other way, it already loses.
        by_prop = collections.defaultdict(lambda: collections.defaultdict(dict))
        val = {}
        for ctx, path, r in comp.placements:
            for p, v in r['decls']:
                by_prop[(r['suffix'], tuple(r['need']), p)][r['at']][(ctx, tuple(path))] = (r['lkey'], r['idx'])
                val[(r['at'], r['suffix'], tuple(r['need']), p, ctx, tuple(path))] = (v, r['cls'])
        for (sfx, need, p), by_at in by_prop.items():
            if len(by_at) < 2 or not self.cross_at:
                continue
            for a1, l1 in by_at.items():
                for a2, l2 in by_at.items():
                    if not set(a2) < set(a1):
                        continue
                    for (c1, p1), k1 in l1.items():
                        d1 = dict(p1)
                        for (c2, p2), k2 in l2.items():
                            if c1 == c2 or k1 <= k2 or (c1, c2) in comp.beats and p in comp.only.get((c1, c2), ()):
                                continue
                            if any(c in d1 and d1[c] != b for c, b in p2) or not compatible(c1, c2):
                                continue
                            if untaken(comp, p1, c2) or untaken(comp, p2, c1):
                                self.n['placement pairs never together (an earlier branch holds)'] += 1
                                continue
                            comp.beats.add((c1, c2))
                            comp.only.setdefault((c1, c2), set()).add(p)
                            comp.only_at[(c1, c2)].setdefault(p, set()).add(a1)
                            if self.design_pair(c1, c2):
                                (hv, hs), (lv, ls) = val[(a1, sfx, need, p, c1, p1)], val[(a2, sfx, need, p, c2, p2)]
                                comp.beat_rows[(c1, c2)].append({
                                    'how': 'across at-rules', 'key': (a1, sfx, need, p), 'lo_at': a2,
                                    'hi': hv, 'lo': lv, 'classes': [hs, ls], 'layers': [repr(k1), repr(k2)]})
                            self.n['priority pairs across at-rules'] += 1
        branch_keys = collections.defaultdict(set)
        for ctx, path, r in comp.placements:
            for c, b in path:
                branch_keys[(c, b)].update((r['at'], r['suffix'], p) for p, _ in r['decls'])
        unless = set()
        for (c, b), keys in branch_keys.items():
            for (c2, b2), keys2 in branch_keys.items():
                if c2 == c and b2 > b:
                    unless |= keys2 - keys
        return unless

    def resolve(self, comp):
        """Variants ordered so that a branch that wins in Spectrum 2 comes later in ccss; for the
        pairs no order serves (a later or equal-sized @compound, two variants in a cycle), the
        winner's classes are copied into the @compound of both."""
        after = collections.defaultdict(set)
        for hi, lo in sorted(comp.beats):
            if len(hi) == 1 and len(lo) == 1 and hi[0][0] != lo[0][0]:
                after[hi[0][0]].add(lo[0][0])
        axes, done, order = [a for a in comp.axes if a not in self.states], set(), []
        while len(order) < len(axes):
            ready = [a for a in axes if a not in done and after[a] <= done]
            if not ready:
                ready = [next(a for a in axes if a not in done)]
                self.n['variant orders with a cycle'] += 1
            order.append(ready[0])
            done.add(ready[0])
        pos = {a: i for i, a in enumerate(order)}
        sorder = self.state_order(comp)
        fixes = []
        for hi, lo in sorted(comp.beats):
            if hi == lo or not compatible(hi, lo):
                continue
            if not self.natural(hi, lo, pos, sorder):
                fixes.append((hi, lo))
        return order, fixes, sorder, pos

    def natural(self, hi, lo, pos, sorder):
        """Does hi's rule win over lo's in the dev build without a copy?"""
        (vh, sh), (vl, sl) = self.split(hi), self.split(lo)
        if sh or sl:
            return self.strength(hi, pos, sorder) > self.strength(lo, pos, sorder)
        if len(hi) > len(lo):
            return True
        return len(hi) == 1 and len(lo) == 1 and pos[hi[0][0]] > pos[lo[0][0]]

    def fix_props(self, comp, hi, lo):
        """The properties hi beats lo on (None: all)."""
        props = comp.only.get((hi, lo))
        if (hi, lo) in comp.chain_beats:
            # only what the chain decides: a branch's context also holds other chains' rules
            props = (props or set()) | comp.chain_props[(hi, lo)]
        return props

    def split(self, ctx):
        """A context's variant part and its state part."""
        return (tuple(x for x in ctx if x[0] not in self.states),
                tuple(x for x in ctx if x[0] in self.states))

    def state_order(self, comp):
        """In each variant block, its state blocks in an order where a winner comes after the
        state blocks of its size it beats (specificity decides between sizes)."""
        if not self.states:
            return {}
        # How often Spectrum 2's own design ranks two states both ways in one component: one
        # state beating another (for some property, under some variant) and losing to it
        # elsewhere. G3's B is a compile error there; refined, it ranks per at-rule context and
        # leaves @compound blocks their own order, so only the base and its options count, and
        # a direction from a condition chain (not one carried across at-rules) is "plain".
        # dirs[pair][first state wins?] -> [(from a condition chain?, (hi, lo))]
        dirs = collections.defaultdict(lambda: collections.defaultdict(list))
        for hi, lo in sorted(comp.beats):
            if self.design_pair(hi, lo):
                sh, sl = self.split(hi)[1], self.split(lo)[1]
                pair = tuple(sorted((sh, sl)))
                dirs[pair][sh == pair[0]].append((hi, lo))
        self.n['design: state pairs ranked (base and options)'] += len(dirs)
        decides = lambda r: r['key'] is not None and r['hi'] != r['lo']
        tests = {
            'ranked both ways': lambda r: True,
            '... both ways from condition chains': lambda r: r['how'] == 'chain',
            '(a) both ways, each deciding a value': decides,
            '(a) both ways from condition chains, each deciding a value':
                lambda r: r['how'] == 'chain' and decides(r),
        }
        for col, keep in tests.items():
            found = [pair for pair, d in dirs.items()
                     if all(any(keep(r) for ev in d.get(w, ()) for r in comp.beat_rows[ev]) for w in (True, False))]
            if found:
                self.n[f'design: {col}: state pairs'] += len(found)
                self.n[f'design: {col}: components'] += 1
            for pair in found:
                self.design_cols[(comp.name, pair)].append(col)
        # every row behind a pair ranked both ways, for checking against Spectrum 2's source
        for pair, d in dirs.items():
            if len(d) < 2:
                continue
            for w in (True, False):
                for hi, lo in d[w]:
                    for r in comp.beat_rows[(hi, lo)]:
                        k = r['key']
                        self.design_rows.append(dict(r, component=comp.name,
                            both_on=None if k is None else self.s2_value(comp, hi, lo, k),
                            pair=[s[0][0] for s in pair], winner=(pair[0] if w else pair[1])[0][0],
                            hi_ctx=[list(x) for x in hi], lo_ctx=[list(x) for x in lo],
                            key=None if k is None else {'at': list(k[0]), 'suffix': k[1],
                                                         'need': list(k[2]), 'property': k[3]},
                            lo_at=list(r['lo_at']) if 'lo_at' in r else None,
                            columns=self.design_cols[(comp.name, pair)]))
        groups, after = collections.defaultdict(set), collections.defaultdict(set)
        # under --state-rank component (G3's B): the base and its options share one order,
        # read from every block of theirs; each @compound keeps its own
        shared = lambda v: () if self.rank_b and len(v) <= 1 else v
        for ctx in comp.blocks:
            v, st = self.split(ctx)
            if st:
                groups[shared(v)].add(st)
        for hi, lo in sorted(comp.beats):
            (vh, sh), (vl, sl) = self.split(hi), self.split(lo)
            if self.rank_b and len(vh) <= 1 and len(vl) <= 1 and sh and sl and sh != sl \
                    and len(sh) == len(sl) and compatible(hi, lo):
                after[((), sh)].add(sl)
            elif vh == vl and sh and sl and sh != sl and len(sh) == len(sl) and compatible(hi, lo):
                after[(shared(vh), sh)].add(sl)
        if self.guard_order:
            return self.text_order(comp, groups, after)
        out = {}
        for v, ss in groups.items():
            ss, done, seq = sorted(ss), set(), []
            while len(seq) < len(ss):
                ready = [x for x in ss if x not in done and (after[(v, x)] & set(ss)) <= done]
                if not ready:
                    ready = [next(x for x in ss if x not in done)]
                    self.n['state orders with a cycle'] += 1
                seq.append(ready[0])
                done.add(ready[0])
            out[v] = {x: i for i, x in enumerate(seq)}
        if self.rank_b and () in out:
            for ctx in comp.blocks:
                v = self.split(ctx)[0]
                if len(v) == 1:
                    out[v] = out[()]
        return out

    def text_order(self, comp, groups, after):
        """--guard-order: the order of the blocks as written without guard text, one block per
        selector (its positive states): a block before every block holding a state one of its
        parts was guarded against (unless a block naming both covers what that part sets), and a
        winner after the blocks it beats. Each guarded state set gets its written block's place."""
        text = lambda st: tuple((x, o) for x, o in st if o != 'not')
        out = {}
        for v, ss in groups.items():
            ts = sorted({text(st) for st in ss} - {()})
            edges = collections.defaultdict(set)
            for st in ss:
                for a in sorted({x for x, o in st if o == 'not'}):
                    if self.covered(comp, v, st, a):
                        continue
                    for t in ts:
                        if t != text(st) and text(st) and any(x == a for x, _ in t):
                            edges[t].add(text(st))
            for st in ss:
                for lo in after[(v, st)]:
                    if text(st) and text(lo) and text(st) != text(lo):
                        edges[text(st)].add(text(lo))
            done, seq = set(), []
            while len(seq) < len(ts):
                ready = [t for t in ts if t not in done and (edges[t] & set(ts)) <= done]
                if not ready:
                    ready = [next(t for t in ts if t not in done)]
                    self.n['guard-order: written orders with a cycle'] += 1
                seq.append(ready[0])
                done.add(ready[0])
            idx = {t: i for i, t in enumerate(seq)}
            out[v] = {st: idx.get(text(st), -1) for st in ss}
            out[v].update(idx)
        return out

    def covered(self, comp, v, st, a):
        """Does a block of v naming st's states and `a` set every (at-rule, property) st's sets?"""
        def props(ctx):
            return {(tuple(r['at']), p) for r in comp.blocks.get(ctx, []) for p, _ in r['decls']}
        pos = {x for x, o in st if o != 'not'} | {a}
        mine = set()
        for ctx in comp.blocks:
            v2, st2 = self.split(ctx)
            if v2 == v and st2 == st:
                mine |= props(ctx)
        for ctx in comp.blocks:
            v2, st2 = self.split(ctx)
            if v2 == v and st2 != st and pos <= {x for x, o in st2 if o != 'not'} and mine <= props(ctx):
                return True
        return False

    def strength(self, ctx, pos, sorder):
        """Where a context's rules stand in the dev build's cascade: specificity, then the block
        (base, option, @compound, top-level rule), then the state block's place in it."""
        v, st = self.split(ctx)
        raw = len(v) >= 2 and st
        n_st = sum(1 for _, o in st if o != 'not') + (1 if any(o == 'not' for _, o in st) else 0)
        spec = len(v) + n_st if raw else 1 + n_st
        if not v:
            blk = (0,)
        elif len(v) == 1:
            blk = (1, pos[v[0][0]])
        else:
            blk = (3 if raw else 2, len(v), tuple(pos[a] for a, _ in v))
        so = sorder.get(v, {})
        srank = so.get(st, len(so)) + 1 if st else 0
        if self.rank_b:
            # B: in the base and its options the state's rank decides before the block;
            # a @compound's rules rank after them (more conditions, as G2's superset rule)
            return (spec, 1, blk, srank) if len(v) >= 2 else (spec, 0, srank, blk)
        return (spec, blk, srank)

    def dev_class(self, comp, ctx):
        if not ctx:
            return '.' + comp.name
        return ''.join(f'.{comp.name}--{a}-{o}' for a, o in ctx)

    def decl_lines(self, comp, ctx, ds, ind, state=''):
        return ''.join(f'{ind}{p}: {self.themed(comp, ctx, p, v, state)};\n' for p, v in ds)

    def emit(self, comp, fname):
        self.states = {a: state_attr(a) for a in comp.axes if state_attr(a) and self.want_state(a)}
        self.state_map.update(self.states)
        for a in self.states:
            self.n['state props written as data attributes'] += 1
        ax_order, fixes, sorder, pos = self.resolve(comp)
        winners_of = collections.defaultdict(set)
        for h, l in sorted(comp.beats):
            winners_of[l].add(h)
        queue = collections.deque((hi, lo, self.fix_props(comp, hi, lo)) for hi, lo in fixes)
        steps = 0
        while queue:
            hi, lo, props = queue.popleft()
            steps += 1
            if steps > 50000:
                self.n['components whose priority copies did not settle'] += 1
                break
            key = tuple(sorted(set(hi) | set(lo)))
            rank = 2 if key == lo else 0     # after lo's own rules, or before a deeper branch's
            # a copy matters only where lo sets the property to another value on the same
            # selector, under at-rules that hold wherever hi's rule's do
            lo_vals = collections.defaultdict(list)
            for r in comp.blocks.get(lo, []):
                for p, v in r['decls']:
                    lo_vals[(r['suffix'], tuple(r['need']), p)].append((set(r['at']), v))
            chain_p = comp.chain_props.get((hi, lo), set())
            ats = comp.only_at.get((hi, lo), {})
            copied, copied_at = set(), set()
            for r in list(comp.blocks.get(hi, [])):
                sel = (r['suffix'], tuple(r['need']))
                ds = [(p, v) for p, v in r['decls'] if (props is None or p in props)
                      and (p in chain_p or p not in ats or r['at'] in ats[p])
                      and any(a2 <= set(r['at']) and v2 != v for a2, v2 in lo_vals.get(sel + (p,), ()))]
                if ds:
                    comp.blocks.setdefault(key, []).append(dict(r, rank=rank, decls=ds))
                    copied.update(p for p, _ in ds)
                    copied_at.update((r['at'], p) for p, _ in ds)
            self.n['priority pairs written as @compound'] += 1
            if not copied or key == hi:
                continue
            # what beats hi must beat its copy too, where it sets the property under the same
            # at-rules (a forced-colors copy isn't beaten by what beats hi's plain rule)
            for x in sorted(winners_of[hi]):
                if x == key or not compatible(x, key):
                    continue
                pair = (x, key)
                x_at = {(r['at'], p) for r in comp.blocks.get(x, []) for p, _ in r['decls']}
                same = {p for a_, p in copied_at if (a_, p) in x_at}
                xp = self.fix_props(comp, x, hi)
                xp = same if xp is None else xp & same
                old = self.fix_props(comp, x, key) if pair in comp.beats else set()
                if old is None:
                    continue
                xp -= old
                if not xp:
                    continue
                comp.beats.add(pair)
                comp.only[pair] = (comp.only.get(pair) or set()) | xp
                for p_ in sorted(xp):
                    if p_ in comp.only_at.get((x, hi), {}) and p_ not in comp.chain_props.get((x, hi), set()):
                        comp.only_at[pair].setdefault(p_, set()).update(comp.only_at[(x, hi)][p_])
                winners_of[key].add(x)
                self.n['priority pairs carried to a copy'] += 1
                if not self.natural(x, key, pos, sorder):
                    queue.append((x, key, xp))

        def sort_rules(rs):
            return sorted(rs, key=lambda r: (r.get('srank', 0), r.get('rank', 1), r['lkey'], r['idx']))

        blocks = comp.blocks
        if self.states:
            # a state goes into the selector after its variant block's class
            blocks = collections.OrderedDict()
            for ctx, rs in comp.blocks.items():
                v, st = self.split(ctx)
                if st:
                    attrs = ''.join(f'[data-{self.states[a]}]' for a, o in st if o != 'not')
                    nots = [f'[data-{self.states[a]}]' for a, o in st if o == 'not']
                    if nots and self.guard_text:
                        attrs += ':not(' + ','.join(nots) + ')'
                    so = sorder.get(v, {})
                    srank = so.get(st, len(so)) + 1
                    if self.guard_order and st not in so:
                        # a copy made after the order was read: its written block's place, or
                        # just before the first block of a state its guard names
                        t = tuple((x, o) for x, o in st if o != 'not')
                        named = {x for x, o in st if o == 'not' and not self.covered(comp, v, st, x)}
                        before = [i for s2, i in so.items() if any(x in named and o != 'not' for x, o in s2)]
                        if t in so:
                            srank = so[t] + 1
                        elif before:
                            srank = min(before) + 0.5
                    rs = [dict(r, suffix=attrs + r['suffix'], srank=srank) for r in rs]
                    self.n['state blocks from props'] += 1
                blocks.setdefault(v, []).extend(rs)

        o = [f'.{comp.name} {{\n']
        variants = collections.OrderedDict((a, collections.OrderedDict((o, []) for o in comp.axes[a]))
                                           for a in ax_order)
        compounds = []
        for ctx, rs in blocks.items():
            rs = sort_rules(rs)
            if len(ctx) == 0:
                o.append(self.block_body(comp, ctx, rs, '  ', fname, 'a base'))
            elif len(ctx) == 1:
                a, opt = ctx[0]
                variants[a].setdefault(opt, []).extend(rs)
            else:
                compounds.append((ctx, rs))
        if any(variants.values()) or compounds:
            o.append('\n  @variants {\n')
            for a, opts in variants.items():
                if not opts:
                    continue
                o.append(f'    {a} {{\n')
                for opt, rs in opts.items():
                    if not rs:
                        self.n['empty variant options (named only by @compound)'] += 1
                    o.append(f'      {opt} {{\n')
                    o.append(self.block_body(comp, ((a, opt),), sort_rules(rs), '        ', fname, 'a variant option'))
                    o.append('      }\n')
                o.append('    }\n')
            if compounds:
                o.append('\n    @compound {\n')
                compounds.sort(key=lambda x: (len(x[0]), [pos.get(a, 0) for a, _ in x[0]]))
                for ctx, rs in compounds:
                    body = self.block_body(comp, ctx, rs, '        ', fname, 'a @compound')
                    if body.strip():
                        head = ', '.join(f'{a}[{v}]' for a, v in sorted(ctx, key=lambda x: pos.get(x[0], 0)))
                        o.append(f'      {head} {{\n{body.lstrip(chr(10))}      }}\n')
                        self.n['@compound blocks'] += 1
                o.append('    }\n')
            o.append('  }\n')
        o.append('}\n')
        return ''.join(o)

    def block_body(self, comp, ctx, rs, ind, fname, where):
        # rules by their at-rules (outermost first), each group in the order it first appears;
        # the at-rule blocks come last in the block, so they rank after its other rules of their
        # specificity (ccss ranks rules where they're written)
        by_at = collections.OrderedDict({(): []})
        for r in rs:
            if r['need']:
                self.raw_rule(comp, ctx, r, fname, 'class chain')
                continue
            if not all(a.startswith(('@media', '@supports', '@container')) for a in r['at']):
                self.raw_rule(comp, ctx, r, fname, 'at-rule the compiler does not hold (' +
                              ', '.join(a.split('(')[0].split()[0] for a in r['at']) + ')')
                continue
            by_at.setdefault(tuple(r['at']), []).append(r)
        o = []
        for at, rr in by_at.items():
            if not at:
                o.append(self.rules_body(comp, ctx, rr, ind))
                continue
            o.append('\n')
            for i, a in enumerate(at):
                o.append(f'{ind}{"  " * i}{a} {{\n')
            o.append(self.rules_body(comp, ctx, rr, ind + '  ' * len(at)).lstrip('\n'))
            for i in reversed(range(len(at))):
                o.append(f'{ind}{"  " * i}}}\n')
            self.n[f'at-rule blocks in {where}'] += 1
        return ''.join(o)

    def rules_body(self, comp, ctx, rs, ind):
        flat, states = [], collections.OrderedDict()
        for r in rs:
            # a leading space is a descendant combinator: keep it
            suffix = (' ' if r['suffix'][:1].isspace() else '') + r['suffix'].strip()
            if not suffix:
                flat.append(r)
            else:
                states.setdefault(suffix, []).append(r)
        o = [''.join(self.decl_lines(comp, ctx, r['decls'], ind) for r in flat)]
        for suffix, rr in states.items():
            state = kebab(re.sub(r'[^\w-]+', '-', suffix))[:40]
            o.append(f'\n{ind}&{suffix} {{\n')
            o.append(''.join(self.decl_lines(comp, ctx, r['decls'], ind + '  ', state) for r in rr))
            o.append(f'{ind}}}\n')
            self.n['state blocks' if SIMPLE_STATE.fullmatch(suffix) else 'nested rules'] += 1
        return ''.join(o)

    def raw_rule(self, comp, ctx, r, fname, why):
        sel = self.dev_class(comp, ctx) + ''.join('.' + c for c in r['need']) + r['suffix']
        body = ''.join(f'{p}: {self.themed(comp, ctx, p, v, "raw")}; ' for p, v in r['decls'])
        text = sel + ' { ' + body + '}'
        for a in reversed(r['at']):
            text = f'{a} {{ {text} }}'
        self.raw[fname].append(text)
        self.n['top-level rules: ' + why] += 1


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
    ap.add_argument('--pkg', required=True)
    ap.add_argument('--css', required=True, help="Spectrum 2's dist bundled to one sheet")
    ap.add_argument('--out', required=True)
    ap.add_argument('--theme', choices=['inplace', 'vars', 'tokens'], required=True)
    ap.add_argument('--no-cross-at', action='store_true',
                    help='leave out priorities across at-rules (forced colors over a variant); with every '
                         'state a variant, the copies they need multiply past what the prototypes finish')
    ap.add_argument('--state-rank', choices=['block', 'component'], default='block',
                    help="block: a state block ranks within its block (ccss today, G3's A); component: one "
                         "state order per component, holding in its variant options (G3's B), each "
                         "@compound keeping its own; for measuring a port written for B")
    ap.add_argument('--state-guards', action='store_true',
                    help="write a state's else-branches with :not() instead of ordering and copies")
    ap.add_argument('--no-guard-text', action='store_true',
                    help="with --state-guards: leave the :not() out, every block where it was (the compiler's "
                         "generated guards against the port's)")
    ap.add_argument('--guard-order', action='store_true',
                    help="with --no-guard-text: each block a guard was written for before the blocks of the "
                         "states that guard named")
    ap.add_argument('--states', nargs='?', const='all', default=None,
                    help='props react-aria-components also sets as data attributes become state blocks: '
                         '`all` (the default), `all-isA,isB` or `isA,isB`')
    a = ap.parse_args()

    version = json.load(open(os.path.join(a.pkg, 'package.json')))['version']
    postfix = re.sub(r'[0.]', '', version)   # style-macro.ts: class names end with the version
    s2_css = open(a.css).read()
    rules, order, others = flatten(s2_css)
    styles = extract(a.pkg)
    port = Port(rules, order, a.theme, a.states, a.state_guards, not a.no_cross_at, a.state_rank == 'component',
                not a.no_guard_text, a.guard_order)

    out_styles, comps_by_file = [], collections.defaultdict(list)
    used = set()
    for i, (mod, var, kind, src) in enumerate(styles):
        if kind == 'fn':
            try:
                tree, adds, guards = parse_fn(src)
            except (ValueError, IndexError) as e:
                port.n['functions not parsed'] += 1
                print(f'not parsed: {mod} {var}: {e}', file=sys.stderr)
                continue
            if count_adds(tree) != adds:
                port.n['functions whose adds were miscounted'] += 1
            port.n['override guards read as no override'] += guards
        else:
            toks = json.loads(src).split()
            if not toks or not all(t in port.by_class and t.endswith(postfix) for t in toks):
                if any(t in port.by_class for t in toks):
                    port.n['strings naming some classes but not all (skipped)'] += 1
                continue
            tree = [('add', t) for t in toks]
        name = port.comp_name(mod, var, i)
        comp = Comp(name)
        comp.tree = tree
        port.walk(comp, tree, ())
        unless = port.layer_pairs(comp)
        port.decisive(comp)
        fname = kebab(os.path.basename(mod)) + '.ccss'
        comps_by_file[fname].append(comp)
        used |= set(evaluate_all_classes(tree))
        out_styles.append({'id': i, 'module': mod, 'var': var, 'kind': kind, 'comp': name,
                           'file': fname, 'tree': tree, 'source': src,
                           'axes': {k: v for k, v in comp.axes.items()}, 'values': comp.values,
                           'unless': [[list(a), sfx, p] for a, sfx, p in sorted(unless)]})
        port.n['styles: ' + kind] += 1

    texts = {}
    for fname, comps in comps_by_file.items():
        text = ''.join(port.emit(c, fname) + '\n' for c in comps)
        if port.raw.get(fname):
            text += '\n' + '\n'.join(port.raw[fname]) + '\n'
        texts[fname] = text
    if a.theme != 'inplace':
        texts['theme.ccss'] = ''.join(
            f'@scheme[{scheme}] {{\n' + ''.join(f'  {k}: {v};\n' for k, v in port.theme_vals[scheme].items()) + '}\n\n'
            for scheme in ('light', 'dark'))
    texts, unset = declare_unset(texts)
    port.n['custom properties read and set by no rule (declared)'] = len(unset)
    shutil.rmtree(a.out, ignore_errors=True)
    os.makedirs(a.out)
    for fname, text in texts.items():
        open(os.path.join(a.out, fname), 'w').write(text)

    # Spectrum 2's side: its sheet, each rule once, without the rules no style's classes hold.
    ref = os.path.join(a.out, '..', os.path.basename(a.out.rstrip('/')) + '-s2-ref')
    shutil.rmtree(ref, ignore_errors=True)
    os.makedirs(ref)
    kept, dropped = filter_sheet(s2_css, used)
    open(os.path.join(ref, 's2-kept.css'), 'w').write(kept)
    open(os.path.join(ref, 's2-dropped.css'), 'w').write(dropped)
    open(os.path.join(ref, 's2-styles.js'), 'w').write(
        'globalThis.__s2 = [\n' + ',\n'.join(s['source'] for s in out_styles) + '\n];\n')
    report = {'s2_version': version, 'theme': a.theme, 'states': port.state_map, 'styles': len(out_styles),
              'components': sum(len(v) for v in comps_by_file.values()), 'files': len(comps_by_file),
              'counts': dict(sorted(port.n.items())),
              'classes_missing_from_css': sum(port.missing.values()),
              'classes_used': len(used), 'theme_vars': len(port.theme_vals['light']),
              'option_values_dropped': dict(port.dropped_values.most_common(20))}
    json.dump({'report': report, 'styles': out_styles}, open(os.path.join(a.out, '..',
              os.path.basename(a.out.rstrip('/')) + '-port.json'), 'w'))
    # the state pairs Spectrum 2 ranks both ways, row by row (tools/state-pairs.py reads it)
    json.dump({'s2_version': version, 'counts': {k: v for k, v in report['counts'].items() if k.startswith('design')},
               'styles': [{k: s[k] for k in ('id', 'module', 'var', 'comp', 'axes', 'values')} for s in out_styles],
               'rows': port.design_rows},
              open(os.path.join(a.out, '..', os.path.basename(a.out.rstrip('/')) + '-design-pairs.json'), 'w'))
    # G3's decisive relation, row by row (tools/state-cycles.py reads it)
    json.dump({'s2_version': version, 'styles': [{k: s[k] for k in ('id', 'module', 'var', 'comp', 'axes', 'values')}
                                                 for s in out_styles],
               'rows': port.decisive_rows},
              open(os.path.join(a.out, '..', os.path.basename(a.out.rstrip('/')) + '-decisive.json'), 'w'))
    print(json.dumps(report, indent=1))


def evaluate_all_classes(node):
    for it in node:
        if it[0] == 'add':
            yield it[1]
        else:
            for _, b in it[1]:
                yield from evaluate_all_classes(b)


def filter_sheet(css, used):
    """The sheet without the style rules none of whose selectors start with a used class, and
    without @font-face/@keyframes/@property; returns (kept, dropped)."""
    dropped = []

    def keep(text, nested=False):
        out = []
        for pre, body in blocks(text):
            if pre == 'stmt':
                out.append(body)
            elif pre.startswith(('@layer', '@media', '@supports', '@container')):
                inner = keep(body, nested)
                if inner.strip():
                    out.append(pre + '{' + inner + '}')
            elif pre.startswith('@'):
                dropped.append(pre + '{' + body + '}')
            else:
                sels = [s.strip() for s in split_top(pre)]
                ok = any((lc := lead_classes(s)) and lc[0][0] in used for s in sels)
                (out if ok else dropped).append(pre + '{' + body + '}')
        return '\n'.join(out)

    return keep(strip_comments(css)), '\n'.join(dropped)


if __name__ == '__main__':
    main()
