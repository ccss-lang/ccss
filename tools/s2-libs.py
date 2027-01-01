"""StyleX and Panda on Spectrum 2's styles, for s2-check.py --libs.

Each library gets the same styles, written the way that library is written, from Spectrum 2's
style functions as s2-port.py reads them (not from the ccss port):

- A style function is a list of if/else chains. Chains that set the same CSS property form a group;
  each way through a group's chains (a leaf: the props it needs, the classes it adds) becomes one
  unit, its declarations Spectrum 2's own winners for those classes, per at-rule and selector
  (forced colors in a higher layer, :lang(), ::placeholder). A leaf that sets a property an
  earlier-applied leaf of its group also sets, and the leaf doesn't, unsets it (null in StyleX,
  `unset` in CSS), as the if/else does.
- Units with the same props across groups are written once: a StyleX namespace, a Panda variant
  (one prop) or compound variant (several). They're applied so that a leaf the if/else would pick
  over another comes later: StyleX by argument order (the last style wins a property, all its
  conditions with it), Panda by its layers (base < variants < compound variants) and the order of
  variants and compound variants in the recipe. Where one order can't serve two groups, the units
  are written apart per group.
- Interaction states are props, as Spectrum 2 has them (states in JS).

StyleX 0.19.2 (@stylexjs/babel-plugin, production options, rules collected with
processStylexRules) and Panda 2.6.0 (config recipes, hash: true, staticCss for every variant) build
from a folder holding their packages (--libs).
"""
import collections, json, os, re, shutil, subprocess, sys

PSEUDO_ELEMENTS = {'::placeholder', '::before', '::after', ':before', ':after', '::selection',
                   '::marker', '::backdrop', '::-webkit-scrollbar'}


def item_leaves(item):
    """[(conds, classes)] of one chain or add, highest priority first."""
    if item[0] == 'add':
        return [((), [item[1]])]
    out, has_else = [], False
    for cond, node in item[1]:
        c = (tuple(cond),) if cond else ()
        has_else |= cond is None
        out += [(c + cs, ks) for cs, ks in node_leaves(node)]
    if not has_else:
        out.append(((), []))
    return out


def node_leaves(node):
    """Joint leaves of a list of items; the one the if/else picks is the first whose conds hold."""
    adds = [it[1] for it in node if it[0] == 'add']
    combos = [((), list(adds), 0)]
    for it in node:
        if it[0] != 'chain':
            continue
        ls = item_leaves(it)
        combos = [(c0 + c1, k0 + k1, s0 + i) for c0, k0, s0 in combos for i, (c1, k1) in enumerate(ls)]
    combos.sort(key=lambda x: x[2])
    return [(tuple(dict.fromkeys(c)), k) for c, k, _ in combos]


def sat(s, cond):
    """The options of an axis for which Spectrum 2's condition holds, or None if never."""
    prop, val = cond
    opts = s['axes'].get(prop)
    if not opts:
        return None
    vals = s['values'][prop]
    got = frozenset(o for o in opts if (bool(vals[o]) if val is True else vals[o] == val))
    return got or None


def conj_of(s, conds):
    out = {}
    for c in conds:
        o = sat(s, c)
        if o is None:
            return None
        out[c[0]] = out[c[0]] & o if c[0] in out else o
        if not out[c[0]]:
            return None
    return frozenset(out.items())


def implies(a, b):
    """Every case where conj a holds, b holds."""
    da = dict(a)
    return all(k in da and da[k] <= v for k, v in b)


def compatible(a, b):
    da = dict(a)
    return all(not (k in da and not (da[k] & v)) for k, v in b)


def split_rest(rest):
    """(pseudo-element, condition) of a selector after the class; None if it reaches another
    element (a combinator outside parentheses)."""
    depth, top = 0, []
    for ch in rest:
        depth += ch == '('
        depth -= ch == ')'
        top.append(ch if depth == 0 else '_')
    t = ''.join(top)
    if re.search(r'\s|>|\+|~', t):
        return None
    for pe in sorted(PSEUDO_ELEMENTS, key=len, reverse=True):
        if rest.endswith(pe):
            return ('::' + pe.lstrip(':'), rest[:-len(pe)])
    return ('', rest)


class Units:
    """Per style: its units [(conj, group, rank, decls)], decls {(pe, prop): {(at, cond): value}}."""
    def __init__(self, ck, idx):
        self.ck, self.idx = ck, idx
        self.n = collections.Counter()

    def props_of(self, item):
        ps = set()
        for c in self.ck.sp.evaluate_all_classes([item]):
            for need, at, rest, lk, spec, i, ds in self.idx.get(c, ()):
                ps |= {p for p, _ in ds}
        return ps

    def of(self, s):
        items = s['tree']
        parent = list(range(len(items)))

        def find(i):
            while parent[i] != i:
                i = parent[i]
            return i
        owner = {}
        for i, it in enumerate(items):
            for p in self.props_of(it):
                if p in owner:
                    parent[find(i)] = find(owner[p])
                else:
                    owner[p] = i
        groups = collections.defaultdict(list)
        for i in range(len(items)):
            groups[find(i)].append(items[i])
        units = []
        for g, (_, its) in enumerate(sorted(groups.items())):
            leaves = node_leaves(its)
            seen = set()
            ranked = []
            for rank, (conds, classes) in enumerate(leaves):
                cj = conj_of(s, conds)
                if cj is None:
                    self.n['leaves that never hold'] += 1
                    continue
                if any(implies(cj, c2) for c2 in seen):
                    # whenever this leaf holds, one the if/else tries first holds too
                    self.n['leaves a leaf tried first always takes'] += 1
                    continue
                seen.add(cj)
                ranked.append((cj, rank, self.decls(classes)))
            # applied lowest priority first
            ranked.reverse()
            for k, (cj, rank, ds) in enumerate(ranked):
                units.append({'conj': cj, 'group': g, 'order': k, 'decls': ds})
            self.n['groups'] += 1
        self.null_out(units)
        return units

    def decls(self, classes):
        rules = self.ck.matched(self.idx, classes)
        envs = {frozenset()} | {frozenset(r[0]) for r in rules}
        drawn = self.ck.drawn_in(rules, envs, frozenset)
        out = collections.defaultdict(dict)
        for (ek, rest, p), v in drawn.items():
            sr = split_rest(rest)
            if sr is None:
                self.n['declarations on another element (left out)'] += 1
                continue
            pe, cond = sr
            out[(pe, p)][(ek, cond)] = v
        # an at-rule value the rule outside it gives anyway is drawn there without being written
        for k, d in out.items():
            for (ek, cond) in list(d):
                if ek and d.get(((), cond)) == d[(ek, cond)]:
                    del d[(ek, cond)]
        return dict(out)

    def null_out(self, units):
        """A unit that doesn't set a property a compatible unit applied before it in its group
        sets gets None for it: the if/else picks this leaf, and it sets nothing there."""
        by_g = collections.defaultdict(list)
        for u in units:
            by_g[u['group']].append(u)
        for us in by_g.values():
            us.sort(key=lambda u: u['order'])
            for j, u in enumerate(us):
                for lo in us[:j]:
                    if not compatible(lo['conj'], u['conj']):
                        continue
                    for k, d in lo['decls'].items():
                        if k not in u['decls']:
                            u['decls'][k] = None
                            self.n['unset where the if/else sets nothing'] += 1


# ---------------------------------------------------------------- ordering

def tarjan(nodes, edges):
    index, low, on, st, out, n = {}, {}, set(), [], [], [0]
    for v0 in nodes:
        if v0 in index:
            continue
        work = [(v0, iter(edges.get(v0, ())))]
        index[v0] = low[v0] = n[0]
        n[0] += 1
        st.append(v0)
        on.add(v0)
        while work:
            v, it = work[-1]
            w = next(it, None)
            if w is not None:
                if w not in index:
                    index[w] = low[w] = n[0]
                    n[0] += 1
                    st.append(w)
                    on.add(w)
                    work.append((w, iter(edges.get(w, ()))))
                elif w in on:
                    low[v] = min(low[v], index[w])
                continue
            work.pop()
            if work:
                low[work[-1][0]] = min(low[work[-1][0]], low[v])
            if low[v] == index[v]:
                comp = []
                while True:
                    w = st.pop()
                    on.discard(w)
                    comp.append(w)
                    if w == v:
                        break
                out.append(comp)
    return out


def must_follow(units, slot_of):
    """Edges slot(a) -> slot(b): b must be applied after a."""
    edges = collections.defaultdict(set)
    by_g = collections.defaultdict(list)
    for u in units:
        by_g[u['group']].append(u)
    for us in by_g.values():
        us.sort(key=lambda u: u['order'])
        for i, a in enumerate(us):
            for b in us[i + 1:]:
                if compatible(a['conj'], b['conj']) and slot_of(a) != slot_of(b):
                    edges[slot_of(a)].add(slot_of(b))
    return edges


def ordered_slots(units, n):
    """Slots (conj, group or None) in an order every group's if/else agrees with: slots merged
    across groups, split per group where the merge makes a cycle."""
    split = set()

    def slot_of(u):
        return (u['conj'], u['group'] if u['conj'] in split else None)
    while True:
        slots = list(dict.fromkeys(slot_of(u) for u in units))
        edges = must_follow(units, slot_of)
        cyc = [c for c in tarjan(slots, edges) if len(c) > 1]
        if not cyc:
            break
        for c in cyc:
            for cj, g in c:
                if g is None:
                    split.add(cj)
        n['slots split per group (one order serves no merge)'] += sum(len(c) for c in cyc)
        if all(g is not None for c in cyc for _, g in c):
            sys.exit('libs: a cycle within one group')
    # topological order, stable on the first appearance
    indeg = {s: 0 for s in slots}
    for a, bs in edges.items():
        for b in bs:
            indeg[b] += 1
    first = {s: i for i, s in enumerate(slots)}
    ready = sorted([s for s in slots if not indeg[s]], key=lambda s: (len(s[0]), first[s]))
    out = []
    while ready:
        s = ready.pop(0)
        out.append(s)
        for b in sorted(edges.get(s, ()), key=lambda s: first[s]):
            indeg[b] -= 1
            if not indeg[b]:
                ready.append(b)
        ready.sort(key=lambda s: (len(s[0]), first[s]))
    return out, slot_of


# ---------------------------------------------------------------- StyleX

def camel_prop(p):
    if p.startswith('--'):
        return p
    p = re.sub(r'^-(webkit|moz|ms)-', lambda m: m.group(1).capitalize() + '-', p)
    return re.sub(r'-(\w)', lambda m: m.group(1).upper(), p)


def at_key(at):
    a = re.sub(r'^(@[\w-]+)\s*', r'\1 ', at)
    a = re.sub(r'\)\s*and\s*\(', ') and (', a)
    a = re.sub(r'\(\s*([\w-]+)\s*:\s*', r'(\1: ', a)
    return a


def cond_key(cond):
    return cond if cond.startswith(':') else ':is(' + cond + ')'


def stylex_value(d, n):
    """A StyleX conditional value from {(at-rules, condition): value}. StyleX 0.19.2 fails on an
    empty value (Spectrum 2's `--lightningcss-light:` for dark mode) and on a space: it gets a
    comment, `/**/`, which CSS drops, leaving the empty value."""
    if d is None:
        return None
    if any(v == '' for v in d.values()):
        n['empty values written as /**/ (StyleX fails on them)'] += 1
        d = {k: ('/**/' if v == '' else v) for k, v in d.items()}
    top = {'default': d.get(((), ''))}
    for (ek, c), v in d.items():
        if not ek and c:
            top[cond_key(c)] = v
    for (ek, c), v in d.items():
        if not ek:
            continue
        node = top
        for a in ek:
            k = at_key(a)
            if not isinstance(node.get(k), dict):
                node[k] = {'default': node.get(k)} if k in node else {'default': None}
            node = node[k]
        if c:
            node[cond_key(c)] = v
        else:
            node['default'] = v
    return top['default'] if len(top) == 1 else top


def js_cond(s, cj):
    parts = []
    for prop, opts in sorted(cj):
        axis = s['axes'][prop]
        if set(opts) == set(axis):
            parts.append(f'p.{prop}')
        elif len(opts) == 1:
            o = next(iter(opts))
            parts.append(f'p.{prop}' if axis == ['true'] else f'p.{prop}==={json.dumps(o)}')
        else:
            parts.append('(' + '||'.join(f'p.{prop}==={json.dumps(o)}' for o in sorted(opts)) + ')')
    return '&&'.join(parts)


def short_key(i):
    a = 'abcdefghijklmnopqrstuvwxyz'
    s = ''
    i += 1
    while i:
        i, r = divmod(i - 1, 26)
        s = a[r] + s
    return s


def stylex_module(styles_units, ck):
    out = ["import * as stylex from '@stylexjs/stylex';"]
    n = collections.Counter()
    for k, (s, units) in enumerate(styles_units):
        order, slot_of = ordered_slots(units, n)
        ns = collections.OrderedDict((sl, {}) for sl in order)
        for u in units:
            body = ns[slot_of(u)]
            for (pe, p), d in u['decls'].items():
                tgt = body.setdefault(pe, {}) if pe else body
                tgt[camel_prop(p)] = stylex_value(d, n)
        names = {sl: short_key(i) for i, sl in enumerate(order)}
        obj = {names[sl]: b for sl, b in ns.items()}
        out.append(f'const s{k} = stylex.create({json.dumps(obj, ensure_ascii=False)});')
        args = []
        for sl in order:
            c = js_cond(s, sl[0])
            args.append(f's{k}.{names[sl]}' if not c else f'{c}&&s{k}.{names[sl]}')
        name = ck.camel(s['comp']) + 'Styles'
        if any(sl[0] for sl in order):
            out.append(f'export const {name} = (p) => stylex.props({", ".join(args)}).className;')
        else:
            out.append(f'export const {name} = stylex.props({", ".join(args)}).className;')
        n['namespaces'] += len(order)
    return '\n'.join(out) + '\n', n


# ---------------------------------------------------------------- Panda

def panda_css(d_by_key, n):
    """A Panda style object from {(pe, prop): {(at-rules, condition): value} or None}. Panda 2.6.0
    drops an empty value (Spectrum 2's `--lightningcss-light:` for dark mode): it gets `/**/`."""
    obj = {}
    for (pe, p), d in d_by_key.items():
        base = obj.setdefault('&' + pe, {}) if pe else obj
        if d is None:
            d = {((), ''): 'unset'}
        for (ek, c), v in d.items():
            node = base
            for a in ek:
                node = node.setdefault(at_key(a), {})
            if c:
                node = node.setdefault('&' + c, {})
            if v == '':
                n['empty values written as /**/ (Panda drops them)'] += 1
                v = '/**/'
            node[camel_prop(p)] = 'unset' if v is None else v
    return obj


def cascade_copies(units, n):
    """In CSS a later rule replaces an earlier one only for the selector and at-rules it names, and
    Panda writes a class's @media rules after every class's plain rules: where a compatible unit
    applied before sets a property under a condition (:lang(ja)) or an at-rule and this one
    doesn't, this one repeats the value it draws there (or unsets it), as StyleX's whole-property
    replacement does by itself."""
    by_g = collections.defaultdict(list)
    for u in units:
        by_g[u['group']].append(u)
    for us in by_g.values():
        us.sort(key=lambda u: u['order'])
        for j, u in enumerate(us):
            for lo in us[:j]:
                if not compatible(lo['conj'], u['conj']):
                    continue
                for k, dlo in lo['decls'].items():
                    if dlo is None or k not in u['decls']:
                        continue
                    if u['decls'][k] is None:
                        u['decls'][k] = {((), ''): None}
                    du = u['decls'][k]
                    if ((), '') in dlo and ((), '') not in du:
                        du[((), '')] = None
                        n['unset where an earlier unit sets the property outside any condition'] += 1
                    for (ek, c) in dlo:
                        if (ek or c) and (ek, c) not in du:
                            v = next((du[x] for x in ((ek, ''), ((), c), ((), '')) if x in du and x != (ek, c)), None)
                            du[(ek, c)] = v
                            n['copies under a condition or at-rule an earlier unit names'] += 1


def meet(a, b):
    d = dict(a)
    for k, v in b:
        d[k] = d[k] & v if k in d else v
        if not d[k]:
            return None
    return frozenset(d.items())


def panda_compounds(units, n, rounds=12):
    """Compound variants in an order every group agrees with. Panda names a compound by its
    conditions and writes one class where those conditions first appear, so a compound can't be
    written apart per group: where one order serves no two groups, the unit the if/else picks
    when both hold is copied into a compound over both conditions, after both."""
    units = list(units)
    for _ in range(rounds):
        stuck = 0
        slots = list(dict.fromkeys(u['conj'] for u in units))
        edges = must_follow(units, lambda u: u['conj'])
        first = {sl: i for i, sl in enumerate(slots)}
        indeg, hard = {sl: 0 for sl in slots}, {sl: 0 for sl in slots}
        for a, bs in edges.items():
            for b in bs:
                indeg[b] += 1
                hard[b] += implies(b, a)       # a copy can't put a superset after its subset
        order, left = [], set(slots)
        while left:
            ready = [sl for sl in left if not indeg[sl]] or \
                [min((sl for sl in left if not hard[sl]), key=lambda sl: (len(sl), indeg[sl], first[sl]))]
            sl = min(ready, key=lambda sl: (len(sl), first[sl]))
            order.append(sl)
            left.discard(sl)
            for b in edges.get(sl, ()):
                indeg[b] -= 1
                hard[b] -= implies(b, sl)
        pos = {sl: i for i, sl in enumerate(order)}
        by_g = collections.defaultdict(list)
        for u in units:
            by_g[u['group']].append(u)
        have = {(u['group'], u['conj']) for u in units}
        new = []
        for g, us in by_g.items():
            us.sort(key=lambda u: u['order'])
            for i, lo in enumerate(us):
                for hi in us[i + 1:]:
                    if pos[lo['conj']] < pos[hi['conj']] or lo['conj'] == hi['conj']:
                        continue
                    cj = meet(lo['conj'], hi['conj'])
                    if cj is None or (g, cj) in have:
                        if cj is not None and cj in (lo['conj'], hi['conj']):
                            stuck += 1
                        continue
                    have.add((g, cj))
                    new.append({'conj': cj, 'group': g, 'order': hi['order'] + 0.5, 'decls': hi['decls']})
        if not new:
            n['compound pairs left out of order (a copy would be one of them)'] += stuck
            return order, units
        n['compounds copied where one order serves no two groups'] += len(new)
        units += new
    n['compound orders left unsettled'] += 1
    return order, units


def panda_recipe(s, units, rid, n):
    """A config recipe: base, variants (one prop, one option) in an order every group agrees with,
    compound variants for the rest, each in an order every group agrees with."""
    units = [dict(u, decls={k: (dict(d) if d is not None else None) for k, d in u['decls'].items()})
             for u in units]
    cascade_copies(units, n)
    variant = {}
    for u in units:
        cj = u['conj']
        if len(cj) == 1 and len(next(iter(cj))[1]) == 1:
            variant[cj] = True
    while True:
        def place(u):
            cj = u['conj']
            if not cj:
                return (0, None)
            if variant.get(cj):
                return (1, next(iter(cj))[0])
            return (2, cj)
        moved = False
        by_g = collections.defaultdict(list)
        for u in units:
            by_g[u['group']].append(u)
        axis_edges = collections.defaultdict(set)
        for us in by_g.values():
            us.sort(key=lambda u: u['order'])
            for i, a in enumerate(us):
                for b in us[i + 1:]:
                    if not compatible(a['conj'], b['conj']):
                        continue
                    pa, pb = place(a), place(b)
                    if pa[0] > pb[0]:            # b must follow a, but sits in a lower layer
                        if pb[0] == 1:
                            variant[b['conj']] = False
                            moved = True
                    elif pa[0] == pb[0] == 1 and pa[1] != pb[1]:
                        axis_edges[pa[1]].add(pb[1])
        axes = list(dict.fromkeys(place(u)[1] for u in units if place(u)[0] == 1))
        for c in tarjan(axes, axis_edges):
            if len(c) > 1:
                for u in units:
                    if place(u)[0] == 1 and place(u)[1] in c:
                        variant[u['conj']] = False
                moved = True
        if not moved:
            break
    n['variant options moved to compound variants (order)'] += sum(1 for v in variant.values() if not v)
    # axis order
    indeg = {a: 0 for a in axes}
    for a, bs in axis_edges.items():
        for b in bs:
            if b in indeg and a in indeg:
                indeg[b] += 1
    ready, axis_order = [a for a in axes if not indeg[a]], []
    while ready:
        a = ready.pop(0)
        axis_order.append(a)
        for b in axis_edges.get(a, ()):
            if b in indeg:
                indeg[b] -= 1
                if not indeg[b]:
                    ready.append(b)
    base, variants, compound_units = {}, collections.OrderedDict((a, {}) for a in axis_order), []
    for u in units:
        pl = place(u)
        if pl[0] == 0:
            base.update(u['decls'])
        elif pl[0] == 1:
            (prop, opts), = u['conj']
            variants[prop].setdefault(next(iter(opts)), {}).update(u['decls'])
        else:
            compound_units.append(u)
    order, compound_units = panda_compounds(compound_units, n)
    merged = collections.OrderedDict((sl, {}) for sl in order)
    for u in compound_units:
        merged[u['conj']].update(u['decls'])
    # every prop a compound names is a variant, so the recipe splits it from the rest
    for sl in order:
        for prop, _ in sl:
            variants.setdefault(prop, {})
    rec = {'className': rid}
    if base:
        rec['base'] = panda_css(base, n)
    if variants:
        rec['variants'] = {a: {o: panda_css(d, n) for o, d in opts.items()} for a, opts in variants.items()}
        for a, opts in rec['variants'].items():
            for o in s['axes'].get(a, []):
                opts.setdefault(o, {})
    if order:
        cvs = []
        for sl in order:
            cv = {}
            for prop, opts in sorted(sl):
                os_ = sorted(opts)
                cv[prop] = (True if os_ == ['true'] else os_[0]) if len(os_) == 1 else \
                    [True if o == 'true' else o for o in os_]
            cv['css'] = panda_css(merged[sl], n)
            cvs.append(cv)
        rec['compoundVariants'] = cvs
    n['compound variants'] += len(order)
    return rec


# ---------------------------------------------------------------- builds

STYLEX_BUILD = r'''
import { createRequire } from 'module';
import fs from 'fs';
import path from 'path';
const [libs, src, out, merge] = process.argv.slice(2);
const require = createRequire(path.join(libs, 'package.json'));
const babel = require('@babel/core');
const plugin = require('@stylexjs/babel-plugin');
const rules = [], failed = [];
fs.mkdirSync(out, { recursive: true });
for (const f of fs.readdirSync(src).sort()) {
  const code = fs.readFileSync(path.join(src, f), 'utf8');
  let r;
  try {
    r = babel.transformSync(code, { filename: path.join(src, f), babelrc: false, configFile: false,
      plugins: [[plugin, { dev: false, test: false, runtimeInjection: false, treeshakeCompensation: false,
        enableInlinedConditionalMerge: merge === 'merge',
        unstable_moduleResolution: { type: 'commonJS', rootDir: src } }]] });
  } catch (e) {
    failed.push(f + ': ' + String(e.message).slice(0, 700));
    continue;
  }
  fs.writeFileSync(path.join(out, f), r.code);
  rules.push(...r.metadata.stylex);
}
if (failed.length) { console.error(failed.join('\n---\n')); process.exit(1); }
fs.writeFileSync(path.join(out, 'stylex.css'), plugin.processStylexRules(rules, { useLayers: false }));
fs.writeFileSync(path.join(out, 'stylex-layers.css'), plugin.processStylexRules(rules, { useLayers: true }));
'''


def esb(esbuild, args, cwd=None):
    r = subprocess.run([esbuild] + args, capture_output=True, text=True, cwd=cwd)
    if r.returncode:
        sys.exit('esbuild failed: ' + r.stderr[:1500])
    return r.stdout


def build_stylex(libs, work, esbuild, mod_src, merge=True):
    src, out = os.path.join(work, 'src'), os.path.join(work, 'out')
    shutil.rmtree(work, ignore_errors=True)
    os.makedirs(src)
    for f, t in mod_src.items():
        open(os.path.join(src, f), 'w').write(t)
    script = os.path.join(work, 'build.mjs')
    open(script, 'w').write(STYLEX_BUILD)
    r = subprocess.run(['node', script, libs, src, out, 'merge' if merge else 'runtime'], capture_output=True, text=True)
    if r.returncode:
        sys.exit('stylex build failed: ' + r.stderr[-3000:])
    entry = os.path.join(work, 'rt-entry.mjs')
    open(entry, 'w').write(f"export * from {json.dumps(os.path.join(libs, 'node_modules/@stylexjs/stylex/lib/es/stylex.mjs'))};\n")
    runtime = os.path.join(work, 'stylex-runtime.mjs')
    esb(esbuild, [entry, '--bundle', '--format=esm', '--outfile=' + runtime, '--log-level=error'])
    mods = {}
    for f in mod_src:
        t = open(os.path.join(out, f)).read()
        mods[f] = re.sub(r'''from ['"]@stylexjs/stylex['"]''', 'from "@ccss-lang/runtime"', t)
    return open(os.path.join(out, 'stylex-layers.css')).read(), open(os.path.join(out, 'stylex.css')).read(), mods, runtime


def build_panda(libs, work, esbuild, recipes, exports):
    shutil.rmtree(work, ignore_errors=True)
    os.makedirs(os.path.join(work, 'src'))
    os.symlink(os.path.join(libs, 'node_modules'), os.path.join(work, 'node_modules'))
    open(os.path.join(work, 'src', 'index.js'), 'w').write('export {}\n')
    cfg = {'preflight': False, 'include': ['./src/**/*.js'], 'outdir': 'styled-system', 'hash': True,
           'minify': True, 'staticCss': {'recipes': '*'}, 'theme': {'recipes': recipes}}
    open(os.path.join(work, 'panda.config.mjs'), 'w').write(
        "import { defineConfig } from '@pandacss/dev'\nexport default defineConfig(" + json.dumps(cfg, ensure_ascii=False) + ')\n')
    bin_ = os.path.join(work, 'node_modules', '@pandacss', 'dev', 'bin.js')
    for cmd in (['codegen'], ['cssgen', '--outfile', 'out.css']):
        r = subprocess.run(['node', bin_] + cmd, cwd=work, capture_output=True, text=True)
        if r.returncode:
            sys.exit('panda failed: ' + (r.stdout + r.stderr)[-3000:])
    entry = os.path.join(work, 'rt-entry.mjs')
    open(entry, 'w').write("export * from './styled-system/recipes/index.js';\n")
    runtime = os.path.join(work, 'panda-runtime.mjs')
    esb(esbuild, [entry, '--bundle', '--format=esm', '--outfile=' + runtime, '--log-level=error'])
    mods = {}
    for f, pairs in exports.items():
        mods[f] = ''.join(f'import {{ {rid} }} from "@ccss-lang/runtime";\nexport const {name} = {rid};\n'
                          for name, rid in pairs)
    return open(os.path.join(work, 'out.css')).read(), mods, runtime


def lib_rows(ck, styles, s2_css, libs, work, esbuild):
    """{label: (css, mods, runtime)} for StyleX and Panda, and their counts."""
    idx, _ = ck.css_index(s2_css)
    U = Units(ck, idx)
    su = [(s, U.of(s)) for s in styles]
    counts = {'units': dict(U.n)}
    by_file = collections.defaultdict(list)
    for s, us in su:
        by_file[s['file'].replace('.ccss', '.js')].append((s, us))
    # StyleX
    src, nx = {}, collections.Counter()
    for f, xs in by_file.items():
        t, n = stylex_module(xs, ck)
        src[f] = t
        nx.update(n)
    sx_css, sx_css_nolayers, sx_mods, sx_rt = build_stylex(libs, os.path.join(work, 'stylex'), esbuild, src)
    _, _, sx_mods_rt, _ = build_stylex(libs, os.path.join(work, 'stylex-rt'), esbuild, src, merge=False)
    counts['stylex'] = dict(nx)
    counts['stylex_css_without_layers_bytes'] = len(sx_css_nolayers)
    counts['stylex_css_without_layers_gz_unminified'] = len(__import__('gzip').compress(sx_css_nolayers.encode(), 9))
    counts['stylex_css_with_layers_gz_unminified'] = len(__import__('gzip').compress(sx_css.encode(), 9))
    # Panda
    recipes, exports, npd = {}, collections.defaultdict(list), collections.Counter()
    for k, (s, us) in enumerate(su):
        rid = 'r' + format(k, 'x')
        recipes[rid] = panda_recipe(s, us, rid, npd)
        exports[s['file'].replace('.ccss', '.js')].append((ck.camel(s['comp']) + 'Styles', rid))
    pd_css, pd_mods, pd_rt = build_panda(libs, os.path.join(work, 'panda'), esbuild, recipes, exports)
    counts['panda'] = dict(npd)
    rows = collections.OrderedDict()
    rows['StyleX 0.19.2: namespaces applied in JS, @layer'] = (sx_css, sx_mods, sx_rt)
    rows['StyleX 0.19.2, no precomputed props tables'] = (sx_css, sx_mods_rt, sx_rt)
    rows['Panda 2.6.0: config recipes, hashed names'] = (pd_css, pd_mods, pd_rt)
    return rows, counts
