#!/usr/bin/env python3
"""G3's recount, row by row: the state pairs Spectrum 2's design ranks both ways in one component
(base and options, one state each), with each value's line in Spectrum 2's source and two filters:

  (a) for the property in question, the two states set different values (equal values: the order
      decides nothing);
  (b) the two states can be on together. A pair fails (b) only where the source shows they can't:
      EXCLUSIONS below, each line checked against the downloaded sources when this runs.

Reads tools/s2-port.py's <out>-design-pairs.json (run with --states) and the packages under
--corpora (s2-1.9.0, rac-1.23.0); writes pairs.tsv (one row per pair, property and ranking),
pairs.md (each pair, both orders, by line) and summary.json/summary.md. Run with python3 -I: it
reads the packages and never imports from them.

Lines: Spectrum 2's dist/private/<module>.css.map points every rule at its style() call; the
call's object is parsed here, and a value's line is the line of the key that holds it, found by
its condition path (the row's variant option and state, `forcedColors` for forced colors) and
property. Custom properties are renamed in dist (`--iconPrimary` is written `--g`), so for them
every custom property with a value at that path is a candidate, narrowed to the ones that hold
across the component's rows."""
import argparse
import bisect
import collections
import json
import os
import re
import sys

B64 = {c: i for i, c in enumerate('ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/')}

S2 = 's2-1.9.0/package'
RA = 'rac-1.23.0/react-aria-3.54.0/package'
RAC = 'rac-1.23.0/react-aria-components-1.23.0/package'

# A citation: (package, file in the package, source inside a .map or None, line, text the line holds)
USE_HOVER = [
    (RA, 'dist/private/interactions/useHover.mjs.map', 'useHover.ts', 114, 'isDisabled ||'),
    (RA, 'dist/private/interactions/useHover.mjs.map', 'useHover.ts', 237, 'if (isDisabled) {'),
    (RA, 'dist/private/interactions/useHover.mjs.map', 'useHover.ts', 238, 'triggerHoverEnd('),
]
RAC_BUTTON = [
    (RAC, 'dist/private/Button.mjs.map', 'src/Button.tsx', 124, 'isDisabled: props.isDisabled || isPending'),
    (RAC, 'dist/private/Button.mjs.map', 'src/Button.tsx', 131, 'isDisabled: props.isDisabled || false'),
]
ONE_RENDER = ("useHover ends a hover in an effect after the render where isDisabled turns on "
              "(useHover.ts:234-241), so that one render has both")
EXCLUSIONS = {
    ('calendar-cell-inner-styles', 'isDisabled', 'isHovered'): {
        'why': 'the cell\'s hover is off while it is disabled; its style gets that cell\'s render props',
        'cites': USE_HOVER + [
            (RAC, 'dist/private/Calendar.mjs.map', 'src/Calendar.tsx', 713,
             'isDisabled: states.isDisabled || states.isUnavailable'),
            (RAC, 'dist/private/Calendar.mjs.map', 'src/Calendar.tsx', 736, '...states'),
            (S2, 'src/Calendar.tsx', None, 713, 'className={cellInnerStyles({'),
            (S2, 'src/Calendar.tsx', None, 714, '...renderProps!'),
        ]},
    ('combo-box-input-button', 'isDisabled', 'isHovered'): {
        'why': "react-aria-components' Button turns hover off when disabled; the style gets its render props",
        'cites': USE_HOVER + RAC_BUTTON + [
            (S2, 'src/ComboBox.tsx', None, 39, "import {Button, ButtonRenderProps} from 'react-aria-components/Button'"),
            (S2, 'src/ComboBox.tsx', None, 736, 'inputButton({'),
            (S2, 'src/ComboBox.tsx', None, 737, '...renderProps'),
        ]},
    ('date-picker-input-button', 'isDisabled', 'isHovered'): {
        'why': "react-aria-components' Button turns hover off when disabled; the style gets its render props",
        'cites': USE_HOVER + RAC_BUTTON + [
            (S2, 'src/DatePicker.tsx', None, 19, "import {Button, ButtonRenderProps} from 'react-aria-components/Button'"),
            (S2, 'src/DatePicker.tsx', None, 339, 'inputButton({'),
            (S2, 'src/DatePicker.tsx', None, 340, '...renderProps'),
        ]},
    ('number-field-input-button', 'isDisabled', 'isHovered'): {
        'why': 'StepButton passes its props (isDisabled among them) to useHover and the same isDisabled to the style',
        'cites': USE_HOVER + [
            (S2, 'src/NumberField.tsx', None, 337, 'useHover(props)'),
            (S2, 'src/NumberField.tsx', None, 345, 'isDisabled: props.isDisabled || false'),
            (S2, 'src/NumberField.tsx', None, 277, 'inputButton({'),
            (S2, 'src/NumberField.tsx', None, 290, 'inputButton({'),
        ]},
}
# Pairs that pass (b) where the source shows them together (the rest pass for want of an exclusion).
TOGETHER = {
    ('button-button', 'isDisabled', 'isHovered'): {
        'why': 'the style\'s isHovered includes an open overlay and its isDisabled a visible progress '
               'circle (isPending for 1 s), neither tied to the other',
        'cites': [(S2, 'src/Button.tsx', None, 436, 'isHovered: renderProps.isHovered || overlayTriggerState?.isOpen'),
                  (S2, 'src/Button.tsx', None, 437, 'isDisabled: renderProps.isDisabled || isProgressVisible')]},
    ('breadcrumbs-link-styles', 'isCurrent', 'isDisabled'): {
        'why': 'the current breadcrumb is always disabled',
        'cites': [(RAC, 'dist/private/Breadcrumbs.mjs.map', 'src/Breadcrumbs.tsx', 153,
                   'values: {isDisabled: isDisabled || isCurrent, isCurrent}')]},
}


# style/spectrum-theme.ts:241-250: baseColor(c) is {default: c, isHovered: c:hovered, ...}
BASE_COLOR = re.compile(r'baseColor\((.+)\)')
BASE_COLOR_KEYS = ('default', 'isHovered', 'isFocusVisible', 'isPressed')


def vlq(seg):
    vals, shift, acc = [], 0, 0
    for ch in seg:
        d = B64[ch]
        acc += (d & 31) << shift
        if d & 32:
            shift += 5
        else:
            vals.append(-(acc >> 1) if acc & 1 else acc >> 1)
            acc = shift = 0
    return vals


def map_lines(mappings):
    """Per generated line, its first segment's (source, line, column), all 0-based."""
    src = line = col = 0
    out = []
    for gl in mappings.split(';'):
        first = None
        for seg in gl.split(','):
            if not seg:
                continue
            v = vlq(seg)
            if len(v) >= 4:
                src, line, col = src + v[1], line + v[2], col + v[3]
                if first is None:
                    first = (src, line, col)
        out.append(first)
    return out


class Sources:
    def __init__(self, root):
        self.root = root
        self.cache = {}

    def text(self, pkg, path, inner=None):
        k = (pkg, path, inner)
        if k not in self.cache:
            full = os.path.join(self.root, pkg, path)
            if inner is None:
                self.cache[k] = open(full).read()
            else:
                m = json.load(open(full))
                hits = [c for n, c in zip(m['sources'], m['sourcesContent']) if n.endswith(inner)]
                if len(hits) != 1:
                    raise SystemExit(f'{full}: {len(hits)} sources end with {inner}')
                self.cache[k] = hits[0]
        return self.cache[k]

    def check(self, cite):
        pkg, path, inner, line, want = cite
        got = self.text(pkg, path, inner).split('\n')[line - 1]
        if want not in got:
            raise SystemExit(f'citation does not hold: {pkg}/{path} {inner or ""}:{line} has {got.strip()!r}, '
                             f'not {want!r}')
        name = f'{pkg.split("/")[-2] if pkg.endswith("/package") else pkg}'
        return f'{name} {inner or path}:{line}'


class StyleCalls:
    """Spectrum 2's class -> its style() call (source file in the package, line, column)."""

    def __init__(self, s2):
        self.s2 = s2
        self.by_module = {}

    def module(self, mod):
        if mod not in self.by_module:
            css = os.path.join(self.s2, 'dist', 'private', mod + '.css')
            out = {}
            if os.path.exists(css + '.map'):
                m = json.load(open(css + '.map'))
                gen = map_lines(m['mappings'])
                for i, text in enumerate(open(css).read().split('\n')):
                    if i >= len(gen) or not gen[i]:
                        continue
                    s, l, c = gen[i]
                    name = m['sources'][s]
                    if '/s2/src/' not in name:
                        continue
                    for cls in re.findall(r'\.(-?[_A-Za-z][\w-]*)', text):
                        out.setdefault(cls, ('src/' + name.split('/s2/src/', 1)[1], l + 1, c))
            self.by_module[mod] = out
        return self.by_module[mod]


class ObjParser:
    """The keys of a style() call's first argument: (path, line, value text), spreads kept."""

    def __init__(self, text):
        self.s = text
        self.starts = [0] + [i + 1 for i, c in enumerate(text) if c == '\n']

    def line(self, i):
        return bisect.bisect_right(self.starts, i)

    def ws(self, i):
        s = self.s
        while i < len(s):
            if s[i].isspace():
                i += 1
            elif s.startswith('//', i):
                i = s.find('\n', i)
                i = len(s) if i < 0 else i
            elif s.startswith('/*', i):
                i = s.index('*/', i) + 2
            else:
                break
        return i

    def string(self, i):
        s, q = self.s, self.s[i]
        i += 1
        while s[i] != q:
            if s[i] == '\\':
                i += 2
                continue
            if q == '`' and s.startswith('${', i):
                i = self.value(i + 2) + 1
                continue
            i += 1
        return i + 1

    def value(self, i):
        """The end of a value: the `,` or closing bracket at its depth."""
        s, depth = self.s, 0
        while i < len(s):
            c = s[i]
            if c in '\'"`':
                i = self.string(i)
                continue
            if s.startswith('//', i) or s.startswith('/*', i):
                i = self.ws(i)
                continue
            if c in '([{':
                depth += 1
            elif c in ')]}':
                if depth == 0:
                    return i
                depth -= 1
            elif c == ',' and depth == 0:
                return i
            i += 1
        return i

    def call(self, pos):
        """The leaves of the object literal a style call at pos takes first."""
        s = self.s
        m = re.compile(r'[\w$.]+').match(s, pos)
        i = self.ws(m.end() if m else pos)
        if s[i] == '<':
            depth = 0
            while True:
                if s[i] == '<':
                    depth += 1
                elif s[i] == '>' and s[i - 1] != '=':
                    depth -= 1
                    if depth == 0:
                        break
                i += 1
            i = self.ws(i + 1)
        if s[i] != '(':
            return []
        i = self.ws(i + 1)
        leaves = []
        if s[i] == '{':
            self.obj(i, [], leaves)
        return leaves

    def obj(self, i, path, leaves):
        s = self.s
        i += 1
        while True:
            i = self.ws(i)
            if s[i] == '}':
                return i + 1
            if s.startswith('...', i):
                e = self.value(i + 3)
                text = ' '.join(s[i + 3:e].split())
                if BASE_COLOR.fullmatch(text):
                    leaves.extend({'path': path + [k], 'line': self.line(i), 'value': f'...{text} ({k})'}
                                  for k in BASE_COLOR_KEYS)
                else:
                    leaves.append({'path': path, 'line': self.line(i), 'spread': text})
                i = e
            else:
                if s[i] in '\'"':
                    j = self.string(i)
                    key = s[i + 1:j - 1]
                elif s[i] == '[':
                    j = self.value(i + 1) + 1
                    key = s[i:j]
                else:
                    m = re.compile(r'[\w$-]+').match(s, i)
                    key, j = m.group(), m.end()
                kline = self.line(i)
                j = self.ws(j)
                if s[j] == ':':
                    j = self.ws(j + 1)
                    if s[j] == '{':
                        i = self.obj(j, path + [key], leaves)
                    else:
                        e = self.value(j)
                        text = ' '.join(s[j:e].split())
                        if BASE_COLOR.fullmatch(text):
                            leaves.extend({'path': path + [key, k], 'line': kline, 'value': f'{text} ({k})'}
                                          for k in BASE_COLOR_KEYS)
                        else:
                            leaves.append({'path': path + [key], 'line': kline, 'value': text})
                        i = e
                else:
                    leaves.append({'path': path + [key], 'line': kline, 'value': key})
                    i = j
            i = self.ws(i)
            if s[i] == ',':
                i += 1


def kebab(s):
    return s if s.startswith('--') else re.sub(r'([a-z0-9])([A-Z])', r'\1-\2', s).lower()


def conditions(rest, axes, values):
    """A key path below a property: its conditions {(axis, option)} and whether forced colors."""
    cs, forced, i = set(), False, 0
    while i < len(rest):
        k = rest[i]
        if k == 'default':
            i += 1
        elif k == 'forcedColors':
            forced, i = True, i + 1
        elif k in axes:
            opts = {v: o for o, v in values.get(k, {}).items()}
            if i + 1 < len(rest) and rest[i + 1] in opts:
                cs.add((k, opts[rest[i + 1]]))
                i += 2
            elif i + 1 < len(rest) and rest[i + 1] in axes.get(k, ()):
                cs.add((k, rest[i + 1]))
                i += 2
            else:
                cs.add((k, 'true'))
                i += 1
        else:
            cs.add((k, '?'))
            i += 1
    return cs, forced


class Finder:
    def __init__(self, root, styles):
        self.root = root
        self.calls = StyleCalls(os.path.join(root, S2))
        self.style_of = {s['comp']: s for s in styles}
        self.leaves = {}
        self.texts = {}

    def call_of(self, comp, classes):
        mod = self.style_of[comp]['module']
        found = {self.calls.module(mod).get(c) for c in classes if c}
        found.discard(None)
        return sorted(found)

    def parser(self, path):
        if path not in self.texts:
            self.texts[path] = ObjParser(open(os.path.join(self.root, S2, path)).read())
        return self.texts[path]

    def pick_call(self, comp, rows):
        """The style() call a component came from. The CSS map can't say: Spectrum 2 writes a class
        once per module, mapped to one of the calls that use it. So: the call assigned to the
        component's variable, else the call in its file whose keys hold the most of its rows."""
        files = {c[0] for r in rows for c in self.call_of(comp, r['classes'] or [])}
        if len(files) != 1:
            return None, f'source file not found ({sorted(files)})'
        path = files.pop()
        p = self.parser(path)
        var = self.style_of[comp]['var']
        if var:
            m = re.search(r'\b' + re.escape(var) + r'\s*=\s*(style)\s*[<(]', p.s)
            if m:
                i = m.start(1)
                line = p.line(i)
                return (path, line, i - p.starts[line - 1]), f'assigned to {var}'
        best = None
        for m in re.finditer(r'\bstyle\s*(?=[<(])', p.s):
            line = p.line(m.start())
            call = (path, line, m.start() - p.starts[line - 1])
            score = 0
            for r in rows:
                if r['key'] is None:
                    continue
                lo_key = dict(r['key'], at=r['lo_at']) if r['lo_at'] is not None else r['key']
                score += sum(not how.startswith('not found') for how in (
                    self.side(comp, call, r['hi_ctx'], r['key'])[0], self.side(comp, call, r['lo_ctx'], lo_key)[0]))
            if best is None or score > best[0]:
                best = (score, call)
        if not best or not best[0]:
            return None, 'no style call in the file holds its rows'
        return best[1], f'the call in the file holding most rows ({best[0]} values)'

    def comp_leaves(self, call):
        if call not in self.leaves:
            path, line, col = call
            p = self.parser(path)
            self.leaves[call] = self.expand(p.call(p.starts[line - 1] + col), p)
        return self.leaves[call]

    def expand(self, leaves, p, depth=0):
        """A value or spread naming an object literal in the same file (`value: rowBackgroundColor`,
        `...controlStyle`) gives that object's keys, under the leaf's path."""
        out = []
        for lf in leaves:
            ident = lf.get('spread') or lf.get('value')
            if depth < 3 and ident and re.fullmatch(r'[A-Za-z_$][\w$]*', ident):
                m = re.search(r'\b(?:const|let|var)\s+' + re.escape(ident) + r'\s*(?::[^=;]+)?=\s*\{', p.s)
                if m:
                    sub = []
                    p.obj(m.end() - 1, lf['path'], sub)
                    for x in sub:
                        x.setdefault('via', f'{ident} = {{ at line {p.line(m.start())}, used at line {lf["line"]}')
                    out.extend(self.expand(sub, p, depth + 1))
                    continue
            out.append(lf)
        return out

    def side(self, comp, call, ctx, key):
        """The source keys holding a side's value: [(line, path, text)], and how it was matched."""
        st = self.style_of[comp]
        axes, values = st['axes'], st['values']
        want = {tuple(x) for x in ctx}
        forced = any('forced-colors' in a for a in key['at'])
        prop, hits, spreads = key['property'], [], []
        named = any('spread' not in lf and lf['path'][0] == prop for lf in self.comp_leaves(call))
        for lf in self.comp_leaves(call):
            if 'spread' in lf:
                spreads.append(lf)
                continue
            top, rest = lf['path'][0], lf['path'][1:]
            if top.startswith('--'):
                if rest[:1] == ['type']:
                    continue
                rest = rest[1:] if rest[:1] == ['value'] else rest
            if conditions(rest, axes, values) != (want, forced):
                continue
            if top == prop:
                hits.append(('exact', lf))
            elif named:
                continue
            elif top.startswith('--') and prop.startswith('--'):
                hits.append(('custom', lf))
            elif prop.startswith('--'):
                # dist renames a property the macro holds in a variable (`self(backgroundColor)`,
                # spectrum-theme.ts:753, is written `--g`): any key at the path is a candidate
                hits.append(('renamed', lf))
            elif kebab(top) == prop:
                hits.append(('exact', lf))
            elif not top.startswith('--') and not prop.startswith('--') and \
                    (prop.startswith(kebab(top).split('-')[0]) or kebab(top).startswith(prop.split('-')[0])):
                hits.append(('loose', lf))
        exact = next(([h for h in hits if h[0] == k] for k in ('exact', 'custom', 'renamed', 'loose')
                      if any(h[0] == k for h in hits)), [])
        how = exact[0][0] if exact else 'not found'
        out = [(lf['line'], '.'.join(lf['path']) + (f" (via {lf['via']})" if 'via' in lf else ''), lf['value'])
               for _, lf in exact]
        if not out:
            out = [(lf['line'], '...' + lf['spread'] + (' in ' + '.'.join(lf['path']) if lf['path'] else ''), '')
                   for lf in spreads]
            how = 'not found; spreads' if out else 'not found'
        return how, out


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('--pairs', required=True, help="tools/s2-port.py's <out>-design-pairs.json")
    ap.add_argument('--corpora', required=True, help='the folder holding s2-1.9.0 and rac-1.23.0')
    ap.add_argument('--out', required=True)
    a = ap.parse_args()

    d = json.load(open(a.pairs))
    src = Sources(a.corpora)
    finder = Finder(a.corpora, d['styles'])
    for table in (EXCLUSIONS, TOGETHER):
        for k, e in table.items():
            e['where'] = [src.check(c) for c in e['cites']]

    by_comp = collections.defaultdict(list)
    for r in d['rows']:
        by_comp[r['component']].append(r)
    comp_call = {c: finder.pick_call(c, rs) for c, rs in by_comp.items()}
    rows = []
    for r in d['rows']:
        comp, key = r['component'], r['key']
        classes = r['classes'] or []
        call, found_by = comp_call[comp]
        pk = (comp,) + tuple(sorted(r['pair']))
        loser = r['pair'][1] if r['winner'] == r['pair'][0] else r['pair'][0]
        row = {
            'component': comp, 'style': f'{call[0]}:{call[1]}' if call else '?', 'style found by': found_by,
            'states': ' / '.join(r['pair']), 'winner': r['winner'], 'loser': loser,
            'how': r['how'],
            'hi_ctx': ' '.join(a_ if o == 'true' else f'{a_}={o}' for a_, o in r['hi_ctx']),
            'lo_ctx': ' '.join(a_ if o == 'true' else f'{a_}={o}' for a_, o in r['lo_ctx']),
            'property': '-' if key is None else key['property'],
            'at': '' if key is None else ' '.join(key['at']),
            'lo_at': ' '.join(r['lo_at'] or []),
            'selector': '' if key is None else (key['suffix'] or '') + ''.join('.' + c for c in key['need']),
            'hi_value': r['hi'], 'lo_value': r['lo'],
            'classes': ' > '.join(classes),
            'branches': r.get('branches'), 'layers': r.get('layers'),
            'row (a)': key is not None and r['hi'] != r['lo'],
            'both on: Spectrum 2 gives': r['both_on'],
            'row shown': key is not None and r['both_on'] == r['hi'],
            'pair columns': r['columns'],
        }
        if key is None:
            row['hi_src'] = row['lo_src'] = []
            row['match'] = 'no property set by both (' + ', '.join(r.get('hi_props', [])) + ' by the winner)'
        elif call is None:
            row['hi_src'] = row['lo_src'] = []
            row['match'] = 'style call not found'
        else:
            lo_key = dict(key, at=r['lo_at']) if r['lo_at'] is not None else key
            hm, row['hi_src'] = finder.side(comp, call, r['hi_ctx'], key)
            lm, row['lo_src'] = finder.side(comp, call, r['lo_ctx'], lo_key)
            row['sides'] = [hm, lm]
            row['match'] = hm if hm == lm else f'{hm} / {lm}'
        both = 'ranked both ways' in r['columns']
        a_ok = '(a) both ways, each deciding a value' in r['columns']
        ex = EXCLUSIONS.get(pk)
        row['pair (a)'] = a_ok
        row['pair (b)'] = ex is None
        row['(b) source'] = ('; '.join(ex['where']) + ' — ' + ex['why'] + '; ' + ONE_RENDER) if ex else \
            ('; '.join(TOGETHER[pk]['where']) + ' — together: ' + TOGETHER[pk]['why']) if pk in TOGETHER else \
            'no exclusion found'
        row['pair survives'] = both and a_ok and ex is None
        rows.append(row)

    # custom properties: narrow the candidates to the keys that hold across the component's rows
    cands = collections.defaultdict(lambda: None)
    for row in rows:
        if not row['property'].startswith('--'):
            continue
        for side, how in zip(('hi_src', 'lo_src'), row.get('sides', ())):
            if how in ('custom', 'renamed'):
                ks = {p.split('.')[0] for _, p, _ in row[side]}
                k = (row['component'], row['property'])
                cands[k] = ks if cands[k] is None else (cands[k] & ks or cands[k])
    for row in rows:
        k = (row['component'], row['property'])
        if cands[k]:
            for side in ('hi_src', 'lo_src'):
                kept = [x for x in row[side] if x[1].split('.')[0] in cands[k]]
                row[side] = kept or row[side]
            row['match'] += f" (dist renames {row['property']}; source key {' or '.join(sorted(cands[k]))})"

    for row in rows:
        hl = [l for l, _, _ in row['hi_src']]
        ll = [l for l, _, _ in row['lo_src']]
        row['order in source'] = ('' if row['how'] != 'chain' or len(hl) != 1 or len(ll) != 1 else
                                  'winner later' if hl[0] > ll[0] else 'winner earlier' if hl[0] < ll[0] else
                                  'same line (a helper\'s keys)')

    # the counts, from the rows (and checked against the port's)
    pairs = collections.OrderedDict()
    for row in rows:
        pk = (row['component'], row['states'])
        p = pairs.setdefault(pk, {'columns': row['pair columns'], 'a': row['pair (a)'], 'b': row['pair (b)'],
                                  'b_source': row['(b) source'], 'rows': []})
        p['rows'].append(row)
    # extra, beyond (a) and (b): each order shown, i.e. a row deciding a value where Spectrum 2,
    # with exactly the two contexts' conditions on, gives the winner's value (not a third
    # context's, which then wins over both and leaves their order unseen)
    for (c, s), p in pairs.items():
        p['shown'] = all(any(r['row (a)'] and r['row shown'] for r in p['rows'] if r['winner'] == w)
                         for w in s.split(' / '))
    for row in rows:
        row['pair (a)+shown'] = pairs[(row['component'], row['states'])]['shown']

    def count(keep):
        sel = [k for k, p in pairs.items() if keep(p)]
        comps = collections.Counter(c for c, _ in sel)
        return {'state pairs': len(sel), 'components': len(comps),
                'by component': dict(sorted(comps.items()))}
    chain = lambda p: '... both ways from condition chains' in p['columns']
    chain_a = lambda p: '(a) both ways from condition chains, each deciding a value' in p['columns']
    summary = {
        's2_version': d['s2_version'],
        'all ranked both ways': count(lambda p: True),
        'after (a)': count(lambda p: p['a']),
        'after (a)+(b)': count(lambda p: p['a'] and p['b']),
        'extra: after (a)+(b), each order shown with both on': count(lambda p: p['a'] and p['b'] and p['shown']),
        'condition chains only: ranked both ways': count(chain),
        'condition chains only: after (a)': count(chain_a),
        'condition chains only: after (a)+(b)': count(lambda p: chain_a(p) and p['b']),
        'extra: chains only, after (a)+(b), each order shown with both on': count(
            lambda p: p['b'] and p['shown'] and all(any(r['row (a)'] and r['row shown'] and r['how'] == 'chain'
                                                       for r in p['rows'] if r['winner'] == w)
                                                   for w in {r['winner'] for r in p['rows']})),
        'failing (b)': [{'component': c, 'states': s, 'source': p['b_source']}
                        for (c, s), p in pairs.items() if p['a'] and not p['b']],
        'style calls': {c: (f'{v[0][0]}:{v[0][1]}' if v[0] else None, v[1]) for c, v in comp_call.items()},
        'rows': len(rows),
        'rows with both values found in source': sum(1 for r in rows if r['hi_src'] and r['lo_src']
                                                      and not r['match'].startswith('not found')),
        'rows not matched': collections.Counter(r['match'].split(' (')[0] for r in rows
                                                if not (r['hi_src'] and r['lo_src'])),
        'chain rows, winner later in source / earlier': [
            sum(1 for r in rows if r['order in source'] == 'winner later'),
            sum(1 for r in rows if r['order in source'] == 'winner earlier')],
        'port counts': d['counts'],
    }
    for (c, s), p in pairs.items():
        mine = all(any(r['row (a)'] for r in p['rows'] if r['winner'] == w) for w in s.split(' / '))
        if mine != p['a']:
            raise SystemExit(f'(a) for {c} {s}: {mine} from the rows, {p["a"]} in the port')
    pc = d['counts']
    for mine, theirs in (('all ranked both ways', 'design: ranked both ways: state pairs'),
                         ('after (a)', 'design: (a) both ways, each deciding a value: state pairs')):
        if summary[mine]['state pairs'] != pc.get(theirs, 0):
            raise SystemExit(f'{mine}: {summary[mine]["state pairs"]} rows-side vs {pc.get(theirs)} in the port')

    os.makedirs(a.out, exist_ok=True)
    cols = ['component', 'style', 'style found by', 'states', 'winner', 'loser', 'property', 'at', 'lo_at', 'selector',
            'hi_ctx', 'hi_value', 'hi_src', 'lo_ctx', 'lo_value', 'lo_src', 'how', 'order in source', 'where',
            'row (a)', 'pair (a)', 'pair (b)', 'pair survives', '(b) source',
            'both on: Spectrum 2 gives', 'row shown', 'pair (a)+shown', 'match', 'classes']

    def where(r):
        if r['how'] == 'chain':
            return 'chain: branch ' + ' wins over branch '.join(
                'default' if b is None else (b[0] if b[1] is True else f'{b[0]}={b[1]}') for b in r['branches']) + \
                ' (the compiled function tests it first)'
        return f"{r['how']}: Spectrum 2 layer {r['layers'][0]} over {r['layers'][1]}"

    def fmt(v):
        if isinstance(v, list):
            return ' | '.join(f'{r["style"].split(":")[0]}:{l} {p}: {t}' if t else f'{r["style"].split(":")[0]}:{l} {p}'
                              for l, p, t in v)
        return '' if v is None else str(v).replace('\t', ' ').replace('\n', ' ')
    with open(os.path.join(a.out, 'pairs.tsv'), 'w') as f:
        f.write('\t'.join(cols) + '\n')
        for r in rows:
            r['where'] = where(r)
            f.write('\t'.join(fmt(r[c]) for c in cols) + '\n')
    json.dump(rows, open(os.path.join(a.out, 'pairs.json'), 'w'), indent=1)
    json.dump(summary, open(os.path.join(a.out, 'summary.json'), 'w'), indent=1)

    with open(os.path.join(a.out, 'pairs.md'), 'w') as f:
        f.write(f'# State pairs Spectrum 2 {d["s2_version"]} ranks both ways (base and options)\n\n'
                'Each pair: its verdicts, then the rows for each order. A row: the property (at-rules, '
                'selector), the winner\'s and loser\'s values and source lines, and how Spectrum 2 ranks '
                'them (a condition chain: of one object\'s keys the later in the source wins, the compiled function '
                'testing it first; across at-rules: the later Spectrum 2 layer wins). "With both on": Spectrum 2\'s '
                'own value with exactly the two contexts\' conditions on; where it isn\'t the winner\'s, a third, '
                'more specific context decides and this order is never seen (an extra column, beyond (a) and (b)).\n')
        for (comp, states), p in pairs.items():
            f.write(f'\n## {comp}: {states}\n\n(a) {"yes" if p["a"] else "no"}; (b) {"yes" if p["b"] else "no"}: '
                    f'{p["b_source"]}; extra, each order shown with both on: {"yes" if p["shown"] else "no"}\n')
            for w in sorted({r['winner'] for r in p['rows']}):
                f.write(f'\n{w} wins:\n\n')
                for r in p['rows']:
                    if r['winner'] != w:
                        continue
                    f.write(f"- {r['property']} {r['at']} {r['selector']}".rstrip() +
                            f" [{r['hi_ctx']} over {r['lo_ctx']}; {r['where']}]: {r['hi_value']} over {r['lo_value']}"
                            f"{'' if r['row (a)'] else ' (equal or not both set)'}; with both on Spectrum 2 gives "
                            f"{r['both on: Spectrum 2 gives']}{'' if r['row shown'] else ' (not the winner: unseen)'}\n"
                            f"  - winner: {fmt(r['hi_src']) or r['match']}\n  - loser: {fmt(r['lo_src']) or r['match']}\n")
    with open(os.path.join(a.out, 'summary.md'), 'w') as f:
        for k in ('all ranked both ways', 'after (a)', 'after (a)+(b)', 'condition chains only: ranked both ways',
                  'condition chains only: after (a)', 'condition chains only: after (a)+(b)',
                  'extra: after (a)+(b), each order shown with both on',
                  'extra: chains only, after (a)+(b), each order shown with both on'):
            c = summary[k]
            f.write(f"{k}: {c['state pairs']} pairs in {c['components']} components: "
                    + ', '.join(f'{n} ({v})' for n, v in c['by component'].items()) + '\n')
        f.write('\nfailing (b):\n' + ''.join(f"- {x['component']} {x['states']}: {x['source']}\n"
                                              for x in summary['failing (b)']))
        f.write(f"\nrows {summary['rows']}; both values found in source {summary['rows with both values found in source']}; "
                f"not matched {dict(summary['rows not matched'])}; chain rows with the winner later/earlier in "
                f"source {summary['chain rows, winner later in source / earlier']}\n")
    print(open(os.path.join(a.out, 'summary.md')).read())


if __name__ == '__main__':
    sys.exit(main())
