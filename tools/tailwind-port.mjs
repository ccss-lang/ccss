#!/usr/bin/env node
// A Tailwind v4 project's class lists ported to ccss, mechanically, to compare what each ships.
//
// Each class list the project writes (a `class` attribute's text, a string in it, a `class:`
// directive, a string given to tv(), clsx() or the like, or a string that is all Tailwind
// utilities) becomes one ccss class. Its body is the CSS Tailwind writes for each utility, in
// Tailwind's own order (the design system's class order), as state blocks, nested rules and
// at-rules relative to the class. A utility with a rule ccss can't express here (an at-rule other
// than @media, @supports and @container, or a selector that isn't the class, the class in a state,
// or a descendant or child of it) isn't converted: it stays in the class string as written, and
// its CSS stays Tailwind's. Every other rule Tailwind writes (the theme's variables, the base
// layer, @property rules, the project's own CSS) is the shared sheet both sides ship.
//
// Writes into --out:
//   tailwind.css     Tailwind's build for the candidates the port found, unminified
//   shared.css       that build without the converted utilities' rules
//   names.css        every custom property the utilities read, for ccss.json's references only
//   port/            the ccss project: one .ccss file per source file, ccss.json
//   occurrences.json each class list as written: file, text, the list's class, tokens kept as is
//   report.json      counts
//
// usage: node tools/tailwind-port.mjs --tools <dir with tailwindcss, @tailwindcss/node, svelte>
//            --entry <the project's Tailwind css> --src <label>=<dir> [--src ...] --out <dir>
//            [--skip <regex of paths to leave out>]

import { createRequire } from 'node:module';
import fs from 'node:fs';
import path from 'node:path';

const args = process.argv.slice(2);
const opt = { src: [] };
for (let i = 0; i < args.length; i += 2) {
  const k = args[i].replace(/^--/, '');
  if (k === 'src') opt.src.push(args[i + 1]);
  else opt[k] = args[i + 1];
}
for (const k of ['tools', 'entry', 'out']) if (!opt[k]) throw new Error(`--${k} is required`);
const req = createRequire(path.join(path.resolve(opt.tools), 'package.json'));
const { compile, __unstable__loadDesignSystem } = req('@tailwindcss/node');
const { parse } = req('svelte/compiler');
const skip = opt.skip ? new RegExp(opt.skip) : /(\.spec|\.test)\.[jt]s$|\.d\.ts$|\/test\//;

const entryCss = fs.readFileSync(opt.entry, 'utf8');
const base = path.dirname(path.resolve(opt.entry));
const ds = await __unstable__loadDesignSystem(entryCss, { base });

// ── Reading the sources ──────────────────────────────────────────────────────────────────────

const CLASS_NAME = /class/i;
const HELPERS = new Set(['tv', 'twMerge', 'twJoin', 'clsx', 'cn', 'cleanClass', 'cva', 'classNames']);

function files() {
  const out = [];
  for (const spec of opt.src) {
    const [label, dir] = spec.split('=');
    const walk = (d) => {
      for (const e of fs.readdirSync(d, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
        const p = path.join(d, e.name);
        if (e.isDirectory()) walk(p);
        else if (/\.(svelte|ts|js)$/.test(e.name) && !skip.test(p)) out.push({ label, root: dir, file: p, rel: path.join(label, path.relative(dir, p)) });
      }
    };
    walk(dir);
  }
  return out;
}

// The string pieces of a JS expression: [{ text, dynamicLeft, dynamicRight }]; a template
// literal's chunks touch its ${} on a side.
function pieces(node, out = [], seen = new Set()) {
  if (!node || typeof node !== 'object' || seen.has(node)) return out;
  seen.add(node);
  if (node.type === 'Literal' && typeof node.value === 'string') {
    out.push({ node, parts: [{ text: node.value, left: false, right: false }] });
    return out;
  }
  if (node.type === 'TemplateLiteral') {
    const qs = node.quasis;
    out.push({ node, parts: qs.map((q, i) => ({ text: q.value.cooked ?? q.value.raw, left: i > 0, right: i < qs.length - 1 })) });
    for (const e of node.expressions) pieces(e, out, seen);
    return out;
  }
  for (const k in node) {
    if (k === 'parent' || k === 'loc' || k === 'metadata') continue;
    const v = node[k];
    if (Array.isArray(v)) v.forEach((x) => pieces(x, out, seen));
    else if (v && typeof v === 'object') pieces(v, out, seen);
  }
  return out;
}

// Tokens of the pieces: whole ones, and those cut by a ${} (dynamic: a class built at runtime).
function tokensOf(parts) {
  const whole = [];
  let dynamic = 0;
  for (const p of parts) {
    const toks = p.text.split(/\s+/);
    toks.forEach((t, i) => {
      if (!t) return;
      const cutLeft = i === 0 && p.left && !/^\s/.test(p.text);
      const cutRight = i === toks.length - 1 && p.right && !/\s$/.test(p.text);
      if (cutLeft || cutRight) dynamic++;
      else whole.push(t);
    });
  }
  return { whole, dynamic };
}

const sites = []; // { rel, kind, text, tokens, dynamic }
const seenNodes = new Set();
function addPieces(rel, kind, expr) {
  for (const { node, parts } of pieces(expr)) {
    if (seenNodes.has(node)) continue;
    seenNodes.add(node);
    const { whole, dynamic } = tokensOf(parts);
    if (whole.length || dynamic) sites.push({ rel, kind, text: parts.map((p) => p.text).join('${}'), tokens: whole, dynamic });
  }
}

function name(n) {
  if (!n) return '';
  if (n.type === 'Identifier') return n.name;
  if (n.type === 'Literal') return String(n.value);
  if (n.type === 'MemberExpression') return name(n.property);
  return '';
}

// Scripts: helper calls, and values of names with "class" in them, are class lists; any other
// string is one when it reads as utilities (decided once the design system has seen its tokens).
const loose = []; // { rel, node }
function script(rel, ast) {
  const visit = (n, seen = new Set()) => {
    if (!n || typeof n !== 'object' || seen.has(n)) return;
    seen.add(n);
    if (n.type === 'CallExpression' && HELPERS.has(name(n.callee))) addPieces(rel, 'helper', n.arguments);
    if (n.type === 'Property' && CLASS_NAME.test(name(n.key))) addPieces(rel, 'class-named', n.value);
    if (n.type === 'VariableDeclarator' && CLASS_NAME.test(name(n.id))) addPieces(rel, 'class-named', n.init);
    if (n.type === 'AssignmentExpression' && CLASS_NAME.test(name(n.left))) addPieces(rel, 'class-named', n.right);
    if (n.type === 'AssignmentPattern' && CLASS_NAME.test(name(n.left))) addPieces(rel, 'class-named', n.right);
    if ((n.type === 'Literal' && typeof n.value === 'string') || n.type === 'TemplateLiteral') loose.push({ rel, node: n });
    for (const k in n) {
      if (k === 'parent' || k === 'loc' || k === 'metadata') continue;
      const v = n[k];
      if (Array.isArray(v)) v.forEach((x) => visit(x, seen));
      else if (v && typeof v === 'object') visit(v, seen);
    }
  };
  visit(ast);
}

function markup(rel, frag) {
  const visit = (n, seen = new Set()) => {
    if (!n || typeof n !== 'object' || seen.has(n)) return;
    seen.add(n);
    if (n.type === 'Attribute' && CLASS_NAME.test(n.name) && n.value !== true) {
      const vals = Array.isArray(n.value) ? n.value : [n.value];
      const text = vals.filter((v) => v.type === 'Text').map((v) => v.data).join(' ');
      const { whole } = tokensOf([{ text, left: false, right: false }]);
      if (whole.length) sites.push({ rel, kind: 'attribute', text: text.trim(), tokens: whole, dynamic: 0 });
      for (const v of vals) if (v.type === 'ExpressionTag') addPieces(rel, 'attribute', v.expression);
    }
    if (n.type === 'ClassDirective') sites.push({ rel, kind: 'directive', text: n.name, tokens: [n.name], dynamic: 0 });
    if (n.type === 'ExpressionTag' || n.type === 'Attribute') script(rel, n.expression ?? (Array.isArray(n.value) ? n.value : null));
    for (const k in n) {
      if (k === 'parent' || k === 'loc' || k === 'metadata') continue;
      const v = n[k];
      if (Array.isArray(v)) v.forEach((x) => visit(x, seen));
      else if (v && typeof v === 'object') visit(v, seen);
    }
  };
  visit(frag);
}

const parseErrors = [];
for (const f of files()) {
  const src = fs.readFileSync(f.file, 'utf8');
  try {
    if (f.file.endsWith('.svelte')) {
      const ast = parse(src, { modern: true });
      if (ast.instance) script(f.rel, ast.instance.content);
      if (ast.module) script(f.rel, ast.module.content);
      markup(f.rel, ast.fragment);
    } else {
      const ast = parse(`<script lang="ts">${src}</script>`, { modern: true });
      script(f.rel, ast.instance.content);
    }
  } catch (e) {
    parseErrors.push(`${f.rel}: ${String(e.message).slice(0, 120)}`);
  }
}

// ── Tailwind's CSS for each token ────────────────────────────────────────────────────────────

const allTokens = new Set(sites.flatMap((s) => s.tokens));
for (const { node } of loose) {
  for (const { parts } of pieces(node)) for (const t of tokensOf(parts).whole) allTokens.add(t);
}
const tokenList = [...allTokens];
const cssOf = new Map();
ds.candidatesToCss(tokenList).forEach((c, i) => cssOf.set(tokenList[i], c));
const isTw = (t) => cssOf.get(t) != null;

// A loose string is a class list when every token is a utility and it isn't one bare word
// (`hidden`, `fixed` and `block` are also English and CSS values).
for (const { rel, node } of loose) {
  if (seenNodes.has(node)) continue;
  for (const { parts } of pieces(node)) {
    const { whole, dynamic } = tokensOf(parts);
    if (!whole.length || !whole.every(isTw)) continue;
    if (whole.length === 1 && !/[-:\[]/.test(whole[0])) continue;
    seenNodes.add(node);
    sites.push({ rel, kind: 'loose', text: parts.map((p) => p.text).join('${}'), tokens: whole, dynamic });
  }
}

// ── CSS, parsed and flattened ────────────────────────────────────────────────────────────────

// A tree of { at, sel, decls: [[prop, value]], kids } from CSS text with nesting.
function parseCss(css) {
  css = css.replace(/\/\*[\s\S]*?\*\//g, '');
  let i = 0;
  const block = () => {
    const items = [];
    let buf = '';
    while (i < css.length) {
      const c = css[i];
      if (c === '"' || c === "'") {
        const j = css.indexOf(c, i + 1);
        let k = j;
        while (k > 0 && css[k - 1] === '\\') k = css.indexOf(c, k + 1);
        buf += css.slice(i, k + 1);
        i = k + 1;
        continue;
      }
      if (c === '(') {
        let d = 0, j = i;
        for (; j < css.length; j++) {
          if (css[j] === '(') d++;
          else if (css[j] === ')' && --d === 0) break;
        }
        buf += css.slice(i, j + 1);
        i = j + 1;
        continue;
      }
      if (c === '{') {
        i++;
        const head = buf.trim();
        buf = '';
        const kids = block();
        items.push(head.startsWith('@') ? { at: head, kids } : { sel: head, kids });
        continue;
      }
      if (c === '}') {
        i++;
        if (buf.trim()) items.push(decl(buf));
        return items;
      }
      if (c === ';') {
        i++;
        if (buf.trim()) items.push(buf.trim().startsWith('@') ? { at: buf.trim(), kids: null } : decl(buf));
        buf = '';
        continue;
      }
      buf += c;
      i++;
    }
    if (buf.trim()) items.push(decl(buf));
    return items;
  };
  const decl = (s) => {
    s = s.trim();
    const k = s.indexOf(':');
    return { prop: s.slice(0, k).trim(), value: s.slice(k + 1).trim() };
  };
  return block();
}

function splitTop(sel) {
  const out = [];
  let d = 0, buf = '';
  for (const c of sel) {
    if (c === '(' || c === '[') d++;
    if (c === ')' || c === ']') d--;
    if (c === ',' && d === 0) { out.push(buf.trim()); buf = ''; } else buf += c;
  }
  out.push(buf.trim());
  return out;
}

function resolve(parent, sel) {
  if (!parent) return sel;
  return splitTop(sel).map((s) => (s.includes('&') ? s.replaceAll('&', parent.length > 1 && splitTop(parent).length > 1 ? `:is(${parent})` : parent) : `${parent} ${s}`)).join(', ');
}

// [{ ats: [...], sel, decls }] in order; @property and other at-rules without a selector context
// come back as { raw }.
function flatten(items, ats = [], sel = null, out = []) {
  let run = null;
  for (const it of items) {
    if (it.prop !== undefined) {
      if (!run) { run = { ats, sel, decls: [] }; out.push(run); }
      run.decls.push([it.prop, it.value]);
      continue;
    }
    run = null;
    if (it.at !== undefined) {
      if (it.kids && /^@(media|supports|container|layer|starting-style)\b/.test(it.at)) flatten(it.kids, [...ats, it.at], sel, out);
      else out.push({ raw: it, ats, sel });
    } else flatten(it.kids, ats, resolve(sel, it.sel), out);
  }
  return out;
}

function serialize(items, ind = '') {
  let s = '';
  for (const it of items) {
    if (it.prop !== undefined) s += `${ind}${it.prop}: ${it.value};\n`;
    else if (it.at !== undefined && !it.kids) s += `${ind}${it.at};\n`;
    else s += `${ind}${it.at ?? it.sel} {\n${serialize(it.kids, ind + '  ')}${ind}}\n`;
  }
  return s;
}

// CSS.escape, as Tailwind escapes a candidate into its class selector.
function escape(v) {
  let r = '';
  for (let i = 0; i < v.length; i++) {
    const c = v.charCodeAt(i);
    const ch = v[i];
    if (c === 0) r += '�';
    else if ((c >= 1 && c <= 31) || c === 127 || (i === 0 && c >= 48 && c <= 57) || (i === 1 && c >= 48 && c <= 57 && v.charCodeAt(0) === 45)) r += `\\${c.toString(16)} `;
    else if (i === 0 && v.length === 1 && c === 45) r += `\\${ch}`;
    else if (c >= 128 || c === 45 || c === 95 || (c >= 48 && c <= 57) || (c >= 65 && c <= 90) || (c >= 97 && c <= 122)) r += ch;
    else r += `\\${ch}`;
  }
  return r;
}

// A rule's selector relative to the class: '' for the class itself, '&…' for a state,
// '> …' or '… ' for a child or descendant; null where ccss can't write it here.
function relative(sel, cls) {
  if (splitTop(sel).length > 1) return null;
  const at = sel.indexOf(cls);
  if (at < 0) return null;
  const after = sel.slice(at + cls.length);
  if (/^[\w-]/.test(after)) return null; // a longer class name
  if (at === 0) {
    if (after === '') return '';
    let d = 0;
    for (let i = 0; i < after.length; i++) {
      const c = after[i];
      if (c === '(' || c === '[') d++;
      else if (c === ')' || c === ']') d--;
      else if (d === 0 && /[\s>+~]/.test(c)) {
        const state = after.slice(0, i);
        const rest = after.slice(i).trim();
        if (state.includes('&')) return null;
        return state ? `&${state} ${/^[>+~]/.test(rest) ? rest : rest}` : rest;
      }
    }
    return `&${after}`;
  }
  const m = sel.match(/^:(is|where)\((.*)\)$/);
  if (m && m[2].startsWith(cls)) {
    const inner = m[2].slice(cls.length);
    if (/^\s*[>+~ ]/.test(inner) && !/^[\w-]/.test(inner)) return inner.trim();
  }
  return null;
}

// Tailwind's build for every utility the lists hold: each utility's rules are taken from it, so
// the port carries what the build writes (its @supports fallbacks included), not the design
// system's bare rule.
const usedTw = [...new Set(sites.flatMap((s) => s.tokens.filter(isTw)))];
const compiler = await compile(entryCss, { base, onDependency() {} });
const full = compiler.build(usedTw);
const builtRules = flatten(parseCss(full)).filter((r) => r.sel);
const ownedBy = (sel, cls) => splitTop(sel).every((part) => {
  const k = part.indexOf(cls);
  return k >= 0 && !/^[\w-]/.test(part.slice(k + cls.length));
});
const rulesOf = new Map(usedTw.map((t) => [t, []]));
const byClass = new Map(usedTw.map((t) => ['.' + escape(t), t]));
for (const r of builtRules) {
  for (const m of r.sel.matchAll(/\.(?:\\[0-9a-fA-F]{1,6}\s?|\\.|[\w-])+/g)) {
    const t = byClass.get(m[0]);
    if (t !== undefined && ownedBy(r.sel, m[0])) { rulesOf.get(t).push({ ...r, ats: r.ats.filter((a) => !/^@layer\b/.test(a)) }); break; }
  }
}

const CCSS_AT = /^@(media|supports|container)\b/;
// The ccss body for a utility, or null with why.
function convert(token) {
  const cls = '.' + escape(token);
  const rules = rulesOf.get(token);
  if (!rules.length) return { why: 'no rule in the build' };
  const blocks = [];
  for (const r of rules) {
    if (r.raw) {
      if (/^@property\b/.test(r.raw.at)) continue; // shared: Tailwind writes them in the build too
      return { why: `at-rule ${r.raw.at.split(/[\s{]/)[0]}` };
    }
    if (r.ats.some((a) => !CCSS_AT.test(a))) return { why: `at-rule ${r.ats.find((a) => !CCSS_AT.test(a)).split(/[\s(]/)[0]}` };
    const rel = relative(r.sel, cls);
    if (rel === null) return { why: 'selector' };
    blocks.push({ ats: r.ats, rel, decls: r.decls });
  }
  return { blocks };
}

function bodyOf(blocks) {
  let s = '';
  for (const b of blocks) {
    let inner = b.decls.map(([p, v]) => `${p}: ${v};`).join(' ');
    if (b.rel) inner = `${b.rel} { ${inner} }`;
    for (const a of [...b.ats].reverse()) inner = `${a} { ${inner} }`;
    s += `  ${inner}\n`;
  }
  return s;
}

// ── The lists ────────────────────────────────────────────────────────────────────────────────

const conv = new Map();
const why = {};
for (const t of usedTw) {
  const c = convert(t);
  conv.set(t, c);
  if (c.why) why[c.why] = (why[c.why] ?? 0) + 1;
}
const converted = (t) => isTw(t) && conv.get(t).blocks;

const order = (toks) => {
  const o = ds.getClassOrder(toks);
  return o.slice().sort((a, b) => (a[1] === null ? 1 : b[1] === null ? -1 : a[1] < b[1] ? -1 : a[1] > b[1] ? 1 : 0)).map((x) => x[0]);
};

const lists = new Map(); // key -> { name, file, tokens }
const occurrences = [];
const byFile = new Map();
sites.sort((a, b) => (a.rel < b.rel ? -1 : a.rel > b.rel ? 1 : 0));
for (const s of sites) {
  const conv = [...new Set(s.tokens.filter(converted))];
  const kept = s.tokens.filter((t) => !converted(t));
  let list = null;
  if (conv.length) {
    const toks = order(conv);
    const key = toks.join(' ');
    if (!lists.has(key)) {
      const nm = `t${lists.size.toString(36)}`;
      lists.set(key, { name: nm, file: s.rel, tokens: toks });
      if (!byFile.has(s.rel)) byFile.set(s.rel, []);
      byFile.get(s.rel).push(key);
    }
    list = lists.get(key).name;
  }
  occurrences.push({ file: s.rel, kind: s.kind, text: s.text, list, kept, dynamic: s.dynamic });
}

// ── Writing ──────────────────────────────────────────────────────────────────────────────────

const out = path.resolve(opt.out);
fs.rmSync(path.join(out, 'port'), { recursive: true, force: true });
fs.mkdirSync(path.join(out, 'port', 'src'), { recursive: true });

// Tailwind's build for every utility the lists hold (converted or not).
fs.writeFileSync(path.join(out, 'tailwind.css'), full);

// The shared sheet: the build without the converted utilities' rules.
const convClasses = [...new Set(usedTw.filter(converted).map((t) => '.' + escape(t)))];
const owned = (sel) => splitTop(sel).every((part) => convClasses.some((c) => {
  const k = part.indexOf(c);
  return k >= 0 && !/^[\w-]/.test(part.slice(k + c.length));
}));
// At-rules whose bodies are declarations, kept whole.
const WHOLE = /^@(font-face|keyframes|property|page|counter-style|font-feature-values)\b/;
function strip(items, parent = null) {
  const keep = [];
  for (const it of items) {
    if (it.prop !== undefined || (it.at !== undefined && !it.kids)) { keep.push(it); continue; }
    if (it.at !== undefined) {
      if (WHOLE.test(it.at)) { keep.push(it); continue; }
      const kids = strip(it.kids, parent);
      if (kids.length) keep.push({ ...it, kids });
      continue;
    }
    const sel = resolve(parent, it.sel);
    if (owned(sel)) continue;
    keep.push({ ...it, kids: strip(it.kids, sel) });
  }
  return keep;
}
const shared = serialize(strip(parseCss(full)));
fs.writeFileSync(path.join(out, 'shared.css'), shared);

// Every custom property a converted utility reads: declared for ccss's check, never written.
const vars = new Set();
for (const t of usedTw.filter(converted)) for (const r of rulesOf.get(t)) for (const [, v] of r.decls) for (const m of v.matchAll(/var\((--[\w-]+)/g)) vars.add(m[1]);
fs.writeFileSync(path.join(out, 'names.css'), `:root {\n${[...vars].sort().map((v) => `  ${v}: initial;`).join('\n')}\n}\n`);

for (const [rel, keys] of byFile) {
  const p = path.join(out, 'port', 'src', rel.replace(/\.(svelte|ts|js)$/, (m) => `_${m.slice(1)}.ccss`));
  fs.mkdirSync(path.dirname(p), { recursive: true });
  let s = `// ${rel}: its class lists, ported from Tailwind by tools/tailwind-port.mjs\n`;
  for (const k of keys) {
    const l = lists.get(k);
    s += `\n// ${k}\n.${l.name} {\n${l.tokens.map((t) => bodyOf(conv.get(t).blocks)).join('')}}\n`;
  }
  fs.writeFileSync(p, s);
}
fs.writeFileSync(path.join(out, 'port', 'src', 'ccss.json'), JSON.stringify({ references: ['../../shared.css', '../../names.css'] }, null, 2) + '\n');
fs.writeFileSync(path.join(out, 'occurrences.json'), JSON.stringify(occurrences));
// For the drawing check: what each list sets, and the selectors it adds to the class.
const listInfo = (l) => {
  const blocks = l.tokens.flatMap((t) => conv.get(t).blocks);
  return {
    file: l.file, tokens: l.tokens,
    props: [...new Set(blocks.filter((b) => !b.rel || b.rel.startsWith('&')).flatMap((b) => b.decls.map(([p]) => p)))],
    states: [...new Set(blocks.map((b) => b.rel).filter((r) => r && r.startsWith('&')))],
    nested: blocks.some((b) => b.rel && !b.rel.startsWith('&')),
    at: [...new Set(blocks.flatMap((b) => b.ats))],
  };
};
fs.writeFileSync(path.join(out, 'lists.json'), JSON.stringify(Object.fromEntries([...lists].map(([k, l]) => [l.name, listInfo(l)]))));

const count = (f) => occurrences.filter(f).length;
const report = {
  files: files().length,
  parse_errors: parseErrors,
  occurrences: occurrences.length,
  occurrences_by_kind: Object.fromEntries(['attribute', 'directive', 'helper', 'class-named', 'loose'].map((k) => [k, count((o) => o.kind === k)])),
  occurrences_with_a_list: count((o) => o.list),
  dynamic_tokens: occurrences.reduce((n, o) => n + o.dynamic, 0),
  distinct_lists: lists.size,
  tokens_distinct: allTokens.size,
  utilities_used: usedTw.length,
  utilities_converted: usedTw.filter(converted).length,
  utilities_not_converted_why: why,
  not_converted: usedTw.filter((t) => !converted(t)).slice(0, 80),
  kept_tokens_not_utilities: [...new Set(occurrences.flatMap((o) => o.kept.filter((t) => !isTw(t))))].length,
  custom_properties_read: vars.size,
};
fs.writeFileSync(path.join(out, 'report.json'), JSON.stringify(report, null, 1));
console.log(JSON.stringify({ ...report, not_converted: report.not_converted.slice(0, 20), parse_errors: parseErrors.slice(0, 5) }, null, 1));
