#!/usr/bin/env python3
"""How often a design ranks two states differently within one component.

For the choice of guard G3's rule: (A) a variant's state block wins over the base's, as the
layers alone give it; (B) one state rank per component, read from the order its blocks write
them, holding inside variants too, two blocks writing two states in different orders being a
compile error.

Reads .ccss files (a directory, recursively) and, per component, every block that holds state
blocks: the base, each variant option, each @compound, and each at-rule block inside any of
them. A block that writes two single-state blocks (`&:hover`, `&[data-pressed]`) ranks them:
the later wins where both match. A pair *matters* in a block when both state blocks set one
property to different values. Blocks naming more than one state (`&[data-a][data-b]`) win by
specificity (G2) and rank nothing here; pseudo-elements (the legacy one-colon `:before` too)
aren't states; two states that can't both hold (`:lang(ja)` and `:lang(ko)`, `:dir(ltr)` and
`:dir(rtl)`) need no rank. Class states (`&.is-selected`) are nested rules in ccss, outside a
state rank, and aren't counted.

Reports, per corpus:
  - pairs ranked: (component, two states) ranked in at least one block where it matters;
  - conflicts: such pairs ranked one way in one block and the other way in another, where it
    matters in both (B's compile error), and as written (any two blocks, matters or not); split
    by whether an at-rule block (`@media (forced-colors: active)`) is one of the two sides;
  - A/B differ: a state block in the base against another state's block in a variant option or
    @compound, setting one property to different values: under A the variant's wins; under B
    the component's rank decides, so they draw differently where the rank puts the base's
    state above; where no block ranks the two, B has no rank to read (counted apart).
  - the same for B refined: one rank per at-rule context (G4 leaves at-rules unguarded), and a
    @compound's states ranking after its options' (more conditions, as G2's superset rule
    ranks them), so a @compound's order needn't agree with its options'. Its A/B count
    compares plain blocks only: the base's states against a variant option's.
The A/B counts read the corpus as written for A; a corpus written for B would differ.
"""
import argparse
import collections
import json
import os
import re
import sys

STATE_PART = re.compile(r':(?!:)[\w-]+(?:\([^()]*(?:\([^()]*\)[^()]*)*\))?|\[[^\]]+\]')
LEGACY_ELEMENTS = (':before', ':after', ':first-line', ':first-letter')


def exclusive(a, b):
    """Two states that can't both hold: one language or one direction each."""
    return any(a.startswith(f) and b.startswith(f) for f in (':lang(', ':dir('))


def strip_comments(s):
    out, i, n = [], 0, len(s)
    while i < n:
        c = s[i]
        if c in '"\'':
            j = i + 1
            while j < n and s[j] != c:
                j += 2 if s[j] == '\\' else 1
            out.append(s[i:j + 1])
            i = j + 1
        elif s.startswith('/*', i):
            j = s.find('*/', i + 2)
            i = n if j < 0 else j + 2
        elif s.startswith('//', i) and (i == 0 or s[i - 1] != ':'):   # not `url(http://…)`
            j = s.find('\n', i)
            i = n if j < 0 else j
        else:
            out.append(c)
            i += 1
    return ''.join(out)


def items(s):
    """Top-level items of a block body: ('decl', text) or ('block', prelude, body)."""
    out, i, n, start, depth = [], 0, len(s), 0, 0
    pre = None
    while i < n:
        c = s[i]
        if c in '"\'':
            j = i + 1
            while j < n and s[j] != c:
                j += 2 if s[j] == '\\' else 1
            i = j + 1
            continue
        if c == '(':
            depth += 1
        elif c == ')':
            depth -= 1
        elif c == ';' and depth == 0:
            t = s[start:i].strip()
            if t:
                out.append(('decl', t))
            start = i + 1
        elif c == '{' and depth == 0:
            pre = s[start:i].strip()
            k, lvl = i + 1, 1
            while k < n and lvl:
                if s[k] in '"\'':
                    q = s[k]
                    k += 1
                    while k < n and s[k] != q:
                        k += 2 if s[k] == '\\' else 1
                elif s[k] == '{':
                    lvl += 1
                elif s[k] == '}':
                    lvl -= 1
                k += 1
            out.append(('block', pre, s[i + 1:k - 1]))
            i = start = k
            continue
        i += 1
    t = s[start:].strip()
    if t:
        out.append(('decl', t))
    return out


def decl(t):
    if ':' not in t:
        return None
    k, v = t.split(':', 1)
    k = k.strip()
    if not re.fullmatch(r'-{0,2}[A-Za-z_][\w-]*', k):
        return None
    return k, v.replace('!important', '').strip()


def state_parts(prelude):
    """The state parts of a state block's selector, or None if it isn't one."""
    sel = prelude.strip()
    sel = sel[1:] if sel.startswith('&') else sel
    if not sel or '::' in sel or ',' in sel:
        return None
    parts = STATE_PART.findall(sel)
    if ''.join(parts) != sel or any(p in LEGACY_ELEMENTS for p in parts):
        return None
    return tuple(parts)


class Block:
    def __init__(self, comp, kind, where, at=()):
        self.comp, self.kind, self.where = comp, kind, where   # kind: base | option | compound
        self.at = at                                            # its at-rules, outermost first
        self.states = []                                        # [(parts, {prop: value})]


def walk_component(name, body, blocks, comps, kind='base', where='base'):
    comps.add(name)
    blk = Block(name, kind, where)
    blocks.append(blk)
    for it in items(body):
        if it[0] == 'decl':
            continue
        _, pre, inner = it
        if pre.startswith('@variants'):
            for ax in items(inner):
                if ax[0] != 'block':
                    continue
                if ax[1].startswith('@compound'):
                    for i, cx in enumerate(x for x in items(ax[2]) if x[0] == 'block'):
                        walk_block(name, cx[2], blocks, comps, 'compound', f'@compound {cx[1]}')
                    continue
                for opt in items(ax[2]):
                    if opt[0] == 'block':
                        walk_block(name, opt[2], blocks, comps, 'option', f'{ax[1]}[{opt[1].rstrip(":").strip()}]')
        elif pre.startswith(('@media', '@supports', '@container')):
            walk_block(name, inner, blocks, comps, kind, f'{where} {pre}', (pre,))
        elif pre.startswith('@'):
            continue
        elif (st := state_parts(pre)) is not None:
            blk.states.append((st, props_of(inner)))
        elif re.fullmatch(r'[.#][A-Za-z_][\w-]*', pre):
            walk_component(f'{name}-{pre[1:]}', inner, blocks, comps)


def walk_block(name, body, blocks, comps, kind, where, at=()):
    """A variant option, @compound or at-rule block: its state blocks, and its at-rule blocks
    as blocks of their own."""
    blk = Block(name, kind, where, at)
    blocks.append(blk)
    for it in items(body):
        if it[0] != 'block':
            continue
        _, pre, inner = it
        if pre.startswith(('@media', '@supports', '@container')):
            walk_block(name, inner, blocks, comps, kind, f'{where} {pre}', at + (pre,))
        elif (st := state_parts(pre)) is not None:
            blk.states.append((st, props_of(inner)))


def props_of(body):
    out = {}
    for it in items(body):
        if it[0] == 'decl' and (d := decl(it[1])):
            out[d[0]] = d[1]
    return out


def differ(pa, pb):
    return sorted(p for p in pa.keys() & pb.keys() if pa[p] != pb[p])


def measure(root):
    blocks, comps, files = [], set(), 0
    for dp, _, fs in os.walk(root):
        for f in sorted(fs):
            if not f.endswith('.ccss'):
                continue
            files += 1
            src = strip_comments(open(os.path.join(dp, f), encoding='utf-8').read())
            stem = os.path.relpath(os.path.join(dp, f), root)
            for it in items(src):
                if it[0] == 'block' and re.fullmatch(r'[.#][A-Za-z_][\w-]*', it[1]):
                    walk_component(f'{stem}:{it[1][1:]}', it[2], blocks, comps)
    by_comp = collections.defaultdict(list)
    for b in blocks:
        by_comp[b.comp].append(b)

    r = collections.Counter(files=files, components=len(comps))
    examples = collections.defaultdict(list)
    for comp, bs in by_comp.items():
        if any(b.states for b in bs):
            r['components with state blocks'] += 1
        # (a, b) -> [(block, a wins?, properties it matters for)] over single-state blocks
        ranks = collections.defaultdict(list)
        for b in bs:
            singles = [(st[0], ps) for st, ps in b.states if len(st) == 1]
            if len(singles) >= 2:
                r['blocks ranking two or more states'] += 1
            for i, (sa, pa) in enumerate(singles):
                for sb, pb in singles[i + 1:]:
                    if sa == sb or exclusive(sa[0], sb[0]):
                        continue
                    a, c = sorted((sa, sb))
                    # later one wins; refined B ranks per (at-rules, @compound or not)
                    ranks[(a, c)].append((b.where, sb == a, differ(pa, pb), (b.at, b.kind == 'compound')))
        rank, rank_main = {}, {}
        for pair, rs4 in ranks.items():
            rs = [x[:3] for x in rs4]
            mattering = [x for x in rs if x[2]]
            ways = {w for _, w, _ in rs}
            ways_m = {w for _, w, _ in mattering}
            by_scope = collections.defaultdict(set)
            for where, w, ps, scope in rs4:
                if ps:
                    by_scope[scope].add(w)
            split = [scope for scope, ws in by_scope.items() if len(ws) > 1]
            if split:
                r['refined B: conflicts that matter'] += 1
                for at, cx in split:
                    r['refined B:   ... ' + ('in @compound blocks' if cx else 'in an at-rule context' if at
                                             else 'in the base and options, outside at-rules')] += 1
                if len(examples['refined conflict']) < 12:
                    examples['refined conflict'].append({'component': comp, 'states': pair, 'blocks': [
                        {'block': where, 'wins': pair[0] if aw else pair[1], 'properties': ps[:4]}
                        for where, aw, ps, scope in rs4 if ps and scope in split]})
            if len(by_scope.get(((), False), ())) == 1:
                rank_main[pair] = next(iter(by_scope[((), False)]))
            if mattering:
                r['pairs ranked (component, two states), where it matters'] += 1
            if len(ways) > 1:
                r['conflicts as written (two blocks, opposite orders)'] += 1
            if len(ways_m) > 1:
                r['conflicts that matter (opposite orders, each deciding a property)'] += 1
                plain = {w for where, w, _ in mattering if not any(k in where for k in ('@media', '@supports', '@container'))}
                if len(plain) > 1:
                    r['  ... both orders written outside at-rule blocks'] += 1
                else:
                    r['  ... one order only inside at-rule blocks (forced colors)'] += 1
                if len(examples['conflict']) < 12:
                    examples['conflict'].append({'component': comp, 'states': pair, 'blocks': [
                        {'block': w, 'wins': pair[0] if aw else pair[1], 'properties': ps[:4]} for w, aw, ps in mattering]})
            if len(ways_m) == 1:
                rank[pair] = next(iter(ways_m))
            elif len(ways) == 1 and not mattering:
                rank[pair] = next(iter(ways))
        if any(len({w for _, w, ps, _ in rs if ps}) > 1 for rs in ranks.values()):
            r['components with a conflict that matters'] += 1
        # A against B: a base state block against another state's block in a variant or compound
        base = [s for b in bs if b.kind == 'base' and ' @' not in b.where for s in b.states if len(s[0]) == 1]
        for b in bs:
            if b.kind == 'base':
                continue
            for st, pv in b.states:
                if len(st) != 1:
                    continue
                for sb, pb in base:
                    if sb == st or exclusive(sb[0], st[0]):
                        continue
                    ps = differ(pv, pb)
                    if not ps:
                        continue
                    a, c = sorted((sb[0], st[0]))
                    r['base state vs a variant\'s state, one property set differently'] += 1
                    w = rank.get((a, c))
                    if w is None:
                        r['  ... no block ranks the two (B has no rank to read)'] += 1
                    elif (w and sb[0] == a) or (not w and sb[0] == c):
                        r['  ... the rank puts the base\'s state above (A and B draw differently)'] += 1
                        if len(examples['a/b differ']) < 12:
                            examples['a/b differ'].append({'component': comp, 'block': b.where, 'variant state': st[0],
                                                           'base state': sb[0], 'properties': ps[:4]})
                    else:
                        r['  ... the rank puts the variant\'s state above (A and B agree)'] += 1
        # refined B against A: plain blocks only, the base's states against an option's
        plain_base = [s for b in bs if b.kind == 'base' and not b.at for s in b.states if len(s[0]) == 1]
        for b in bs:
            if b.kind != 'option' or b.at:
                continue
            for st, pv in b.states:
                if len(st) != 1:
                    continue
                for sb, pb in plain_base:
                    if sb == st or exclusive(sb[0], st[0]) or not differ(pv, pb):
                        continue
                    a, c = sorted((sb[0], st[0]))
                    r['refined B: base state vs an option\'s state, one property set differently'] += 1
                    w = rank_main.get((a, c))
                    if w is None:
                        r['refined B:   ... no block ranks the two'] += 1
                    elif (w and sb[0] == a) or (not w and sb[0] == c):
                        r['refined B:   ... the rank puts the base\'s state above (A and B draw differently)'] += 1
                    else:
                        r['refined B:   ... the rank puts the option\'s state above (A and B agree)'] += 1
    return dict(r), dict(examples)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    ap.add_argument('corpus', nargs='+', help='NAME=DIR: a directory of .ccss files')
    ap.add_argument('--json', help='write the report here')
    a = ap.parse_args()
    report = {}
    for spec in a.corpus:
        name, root = spec.split('=', 1)
        counts, examples = measure(root)
        report[name] = {'counts': counts, 'examples': examples}
        print(name)
        for k, v in counts.items():
            print(f'  {k:72} {v:>6}')
    if a.json:
        with open(a.json, 'w') as f:
            json.dump(report, f, indent=1)


if __name__ == '__main__':
    sys.exit(main())
