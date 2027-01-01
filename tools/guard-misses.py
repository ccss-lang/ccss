#!/usr/bin/env python3
"""What the compiler's generated guards miss on Spectrum 2, against the port's hand-written ones:
the test of whether guards can be generated accurately.

Reads the cases s2-check counted as unlike Spectrum 2 (`check/<mode>/differing-<row>.json`) for
three runs: states-g (the port's guards), states-gx compiled with generated guards, and states-gx
with none. For each case unlike Spectrum 2 with generated guards but like it with the
port's, it reads the port's guard-free text (states-gx) for where Spectrum 2's value is written:

- 0 or 1 state on: no guard can matter; a `:not()`-only block, stripped, applies always;
- Spectrum 2 removes the declaration: only a `:not()` can say "nothing here under this state";
- written only in another at-rule context or at top level: no guard across contexts (G4);
- written in the case's context only in a multi-state block (G2), or only as a plain declaration;
- written in the case's context: the order read from the port decides.

A block counts only where it applies (its states all on). Values are compared without whitespace.

usage: python3 -I tools/guard-misses.py --g <differing.json> --generated <differing.json>
           --none <differing.json> --port <states-gx port dir>
"""
import argparse, collections, importlib.util, json, os, re

HERE = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location('s2_port', os.path.join(HERE, 's2-port.py'))
sp = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(sp)


def load(f):
    return {(d['comp'], json.dumps(d['props'], sort_keys=True), d['scheme']): d for d in json.load(open(f))}


def norm(v):
    return re.sub(r'\s+', '', v or '').lower()


def port_blocks(portdir):
    """comp -> [(at-rules, state selector, list kind, property, value)] from the port's text."""
    blocks = collections.defaultdict(list)
    for f in sorted(os.listdir(portdir)):
        if not f.endswith('.ccss'):
            continue
        stack, comp = [], None
        for line in open(os.path.join(portdir, f)):
            t = line.strip()
            if t.endswith('{'):
                pre = t[:-1].strip()
                if not stack and pre.startswith('.'):
                    comp = pre[1:]
                stack.append(pre)
            elif t == '}':
                stack.pop()
            elif ':' in t and t.endswith(';') and comp and stack:
                p, v = t[:-1].split(':', 1)
                at = tuple(re.sub(r'\s+', '', s) for s in stack
                           if s.startswith('@') and not s.startswith(('@variants', '@compound')))
                st = ''.join(s for s in stack if s.startswith('&'))
                kind = ('compound' if any(s.startswith('@compound') for s in stack)
                        else 'option' if any(s.startswith('@variants') for s in stack) else 'base')
                blocks[comp].append((at, st, kind, p.strip(), norm(v)))
    return blocks


def on_states(props):
    return sorted(a for a, o in props.items() if sp.state_attr(a) and o == 'true')


def where(case, blocks):
    """Where each differing key's Spectrum 2 value is written, one label per key."""
    attrs = {sp.state_attr(a) for a in on_states(case['props'])}
    applies = lambda b: set(re.findall(r'\[data-([\w-]+)\]', b[1])) <= attrs
    out = []
    for (at, _, prop), s2v, _ in case['keys']:
        at = tuple(re.sub(r'\s+', '', a) for a in at)
        if s2v is None:
            out.append('S2 removes the declaration (only a :not() says so)')
            continue
        hits = [b for b in blocks[case['comp']] if b[3] == prop and b[4] == norm(s2v) and applies(b)]
        here = [b for b in hits if b[0] == at]
        if not hits:
            out.append("S2's value not written where the case's states apply")
        elif not here:
            out.append('written only in another at-rule context or at top level (G4)')
        elif all(b[1] == '' for b in here):
            out.append('written in its context only as a plain declaration (a stripped :not()-only block)')
        elif all(b[2] == 'compound' for b in here):
            out.append('written in its context in a @compound only (G4)')
        elif all(b[1].count('[data-') >= 2 for b in here):
            out.append('written in its context in a multi-state block only (G2)')
        else:
            out.append('written in its context: the order read from the port decides')
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--g', required=True, help="states-g's differing cases (the port's guards)")
    ap.add_argument('--generated', required=True, help="states-gx's, compiled with generated guards")
    ap.add_argument('--none', required=True, help="states-gx's, compiled without guards (step 1)")
    ap.add_argument('--port', required=True, help="the states-gx port text (a directory of .ccss)")
    a = ap.parse_args()
    g, gen, none = load(a.g), load(a.generated), load(a.none)
    blocks = port_blocks(a.port)
    miss = sorted(set(gen) - set(g))
    print(f'unlike S2: port guards {len(g)}, generated {len(gen)}, none {len(none)}; generated fixes '
          f'{len(set(none) - set(gen))} and breaks {len(set(gen) - set(none))} against none')
    print(f'unlike S2 with generated guards, like S2 with the port\'s: {len(miss)} (the reverse: {len(set(g) - set(gen))})')

    per_case, per_key, comps = collections.Counter(), collections.Counter(), collections.defaultdict(collections.Counter)
    for k in miss:
        d = gen[k]
        if len(on_states(d['props'])) < 2:
            label = '0 or 1 state on: no guard can matter (a stripped :not()-only block applies always)'
            per_case[label] += 1
            comps[label][d['comp']] += 1
            continue
        labels = set(where(d, blocks))
        for label in labels:
            per_key[label] += 1
            comps[label][d['comp']] += 1
        beyond = any(x.startswith(('S2 removes', 'written only in another')) or 'G4' in x for x in labels)
        per_case['2+ states on, some key beyond block order (S2 removes it, or G4)' if beyond
                 else '2+ states on, every key written in its context (the order, G2)'] += 1
    print('\neach case once:')
    for label, n in per_case.most_common():
        print(f'  {n:4}  {label}')
    print('\n2+ states on, by key (a case can count under several):')
    for label, n in per_key.most_common():
        print(f'  {n:4}  {label}\n        ' + ', '.join(f'{c} {m}' for c, m in comps[label].most_common(8)))


if __name__ == '__main__':
    main()
