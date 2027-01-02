#!/usr/bin/env python3
"""Bootstrap's stylesheet as one .ccss file, for tools/size-check.py.

Most of Bootstrap's classes are utilities of `!important` declarations, which production leaves whole, so it
has little to share. A change that makes such a stylesheet bigger shows here, and not on the application or
on Spectrum CSS.

  1. A selector list is split: a selector that is one class, alone or in a state (`.btn`, `.btn:hover`,
     `.form-check-input:checked[type=checkbox]`), goes to that class.
  2. A rule in a top-level @media or @supports goes inside its class, in the same at-rule.
  3. Each class's rules keep Bootstrap's order, in one block where the class is first written.

Anything else (element selectors, `:root`, combinators, two classes in one selector) is written as it is,
where Bootstrap writes it. Each kind of change is counted and printed.

The port is for bytes, not for drawing: step 3 moves a class's later rules up to its first place, which can
change the winner where two classes on one element set one property (`moved earlier` counts them).

usage: python3 -I tools/bootstrap-port.py --npm <the extracted bootstrap package> --out <dir>
"""
import argparse
import os
import re

ap = argparse.ArgumentParser()
ap.add_argument("--npm", required=True)
ap.add_argument("--out", required=True)
args = ap.parse_args()
css = open(os.path.join(args.npm, "dist", "css", "bootstrap.css")).read()
css = re.sub(r"/\*.*?\*/", "", css, flags=re.S)
css = re.sub(r'@charset "UTF-8";\s*', "", css)

counts: dict[str, int] = {}


def count(what: str, n: int = 1) -> None:
    counts[what] = counts.get(what, 0) + n


def blocks(s: str):
    """Yield (prelude, body) for each top-level block of s; quotes and parentheses respected."""
    i, n = 0, len(s)
    while i < n:
        j, quote, paren = i, None, 0
        while j < n:
            c = s[j]
            if quote:
                if c == "\\":
                    j += 1
                elif c == quote:
                    quote = None
            elif c in "\"'":
                quote = c
            elif c == "(":
                paren += 1
            elif c == ")":
                paren -= 1
            elif c == "{" and not paren:
                break
            j += 1
        if j >= n:
            return
        depth, k, quote = 1, j + 1, None
        while depth:
            c = s[k]
            if quote:
                if c == "\\":
                    k += 1
                elif c == quote:
                    quote = None
            elif c in "\"'":
                quote = c
            elif c == "{":
                depth += 1
            elif c == "}":
                depth -= 1
            k += 1
        yield s[i:j].strip(), s[j + 1 : k - 1].strip()
        i = k


def split_list(sel: str) -> list[str]:
    """A selector list's selectors: split at commas outside parentheses and brackets."""
    out, depth, cur = [], 0, ""
    for c in sel:
        if c in "([":
            depth += 1
        elif c in ")]":
            depth -= 1
        if c == "," and not depth:
            out.append(cur.strip())
            cur = ""
        else:
            cur += c
    out.append(cur.strip())
    return out


# One class, then states: pseudo-classes and pseudo-elements (with arguments) and attributes.
ONE_CLASS = re.compile(r"^\.([A-Za-z_][\w-]*)((?::{1,2}[\w-]+(?:\([^()]*(?:\([^()]*\)[^()]*)*\))?|\[[^\]]+\])*)$")

items = []  # source order: ("class", name) at its first place, or ("global", ats, selector, body)
pieces: dict[str, list] = {}  # class -> [(ats, state, body, position)]
position = 0


def take(prelude: str, body: str, ats: tuple) -> None:
    global position
    if prelude.startswith("@media") or prelude.startswith("@supports"):
        for p, b in blocks(body):
            take(p, b, ats + (prelude,))
        return
    if prelude.startswith("@"):
        items.append(("global", ats, prelude, body))
        count("kept as is: other at-rules (@keyframes)")
        return
    sels = split_list(prelude)
    if len(sels) > 1:
        count("selector lists split", 1)
    rest = []
    for sel in sels:
        m = ONE_CLASS.match(sel)
        if not m:
            rest.append(sel)
            continue
        name, state = m.group(1), m.group(2)
        if name not in pieces:
            pieces[name] = []
            items.append(("class", name))
        position += 1
        pieces[name].append((ats, state, body, position))
        if ats:
            count("rules moved into their class's @media/@supports")
    if rest:
        position += 1
        items.append(("global", ats, ", ".join(rest), body))
        count("kept as is: rules with other selectors", len(rest))


for prelude, body in blocks(css):
    take(prelude, body, ())


def decls(body: str, indent: str) -> str:
    parts = [d.strip() for d in re.split(r";(?![^(]*\))", body) if d.strip()]
    return "".join(f"{indent}{d};\n" for d in parts)


def wrap(ats: tuple, inner: str, indent: str) -> str:
    """inner inside each at-rule of ats, outermost first."""
    for at in reversed(ats):
        inner = f"{indent}{at} {{\n" + "".join("  " + line + "\n" for line in inner.splitlines()) + f"{indent}}}\n"
    return inner


# Rules a class's later pieces jump over: written after another class's rule in Bootstrap, now
# folded up to the class's first place.
first_place = {name: ps[0][3] for name, ps in pieces.items()}
moved = sum(1 for name, ps in pieces.items() for p in ps[1:] if p[3] > first_place[name] + 1)
count("moved earlier (a later rule of the class, folded to its first place)", moved)
count("classes", len(pieces))

out = []
setp = set(re.findall(r"(--[\w-]+)\s*:", css))
read = set(re.findall(r"var\(\s*(--[\w-]+)", css))
unset = sorted(read - setp)
out += [f"@property {n};\n" for n in unset]
count("declared with @property: read by var(), set by no rule", len(unset))

for item in items:
    if item[0] == "global":
        _, ats, sel, body = item
        if sel.startswith("@"):
            rule = f"{sel} {{ {body} }}\n"
        else:
            rule = f"{sel} {{\n{decls(body, '  ')}}}\n"
        out.append(wrap(ats, rule, ""))
        continue
    name = item[1]
    block = ""
    for ats, state, body, _ in pieces[name]:
        inner = decls(body, "  ") if not state else f"&{state} {{\n{decls(body, '  ')}}}\n"
        block += wrap(ats, inner, "")
    block = "".join("  " + line + "\n" if line else "\n" for line in block.splitlines())
    out.append(f".{name} {{\n{block}}}\n")

os.makedirs(args.out, exist_ok=True)
open(os.path.join(args.out, "bootstrap.ccss"), "w").write("".join(out))
for what, n in counts.items():
    print(f"{n:6}  {what}")
