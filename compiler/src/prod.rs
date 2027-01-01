//! The production output of a whole tree: one chain plan over every file (see
//! [`crate::chains`]), short names, and one stylesheet with every rule once. Per-file sheets
//! would repeat shared rules in every file, and grouping and short names only pay in one sheet.
//!
//! - **Names.** Every class the resolvers hold (atoms, and the component classes rules name) is
//!   renamed by use, most used first, shortest first, after a prefix the build sets, so two
//!   sheets built apart can't collide on one page (`ccss.json`'s `prefix`, which may be empty
//!   where no other build's classes share the page). Every layer is renamed to a short name one
//!   level under the top layer ([`Options::top_layer`]), and the layer order lists them in the
//!   rank the tree of long names gave them ([`flat_layers`]).
//! - **The sheet.** Its parts: the atoms, one sheet per set of files that use them
//!   (`ccss.<hash>.css`), and each file's own rules (its slice). A bundler that imports, for
//!   each module it holds, its atom sheets and its slice writes every rule once, and only the
//!   rules of the modules it holds. `ccss.css` holds every part once, for a page built without
//!   one.
//! - **The layer order** (`ccss.layers.css`) starts every part, so it holds whichever sheet a
//!   page loads first: a route's chunk, a library's sheet. A later copy declares nothing new;
//!   the Vite plugin keeps one per emitted file.
//!
//! - **Groups**. Atoms that every class string holding one also holds are on an
//!   element together or not at all: one name serves them, and its rules hold their
//!   declarations, one rule per layer, at-rules and selector (see [`group`]).
//!
//! A file compiled alone keeps hashed names and a sheet of its own (see
//! [`crate::tsgen::emit_utilities_css`]); this module is for the whole-tree build.

use crate::atomize::{anchor_named, states_naming_classes, AtomizedComponent, AtomizedDocument, UtilityClass};
use crate::compile::{compile_css, CompileOptions};
use crate::kept::{Kept, KeptRule};
use crate::layers::{AtomLayer, LayerKey};
use crate::tsgen::{chain_atom_css, FileCss, ListNames};
use indexmap::IndexMap;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

/// One file, atomized, before the whole-tree plan.
pub struct Prepared {
    /// The source path, for messages and for naming its atom sheets.
    pub path: String,
    pub doc: AtomizedDocument,
    /// The classes each of its components' lists holds in dev.
    pub names: Vec<ListNames>,
    /// Its rules other than atoms.
    pub css: FileCss,
    /// Those of them the chain plan orders the atoms against ([`crate::tsgen::kept_rules`]).
    pub kept: Vec<KeptRule>,
    /// Atoms its lists name from files it composes (only those: see [`needed`]).
    pub registry: HashMap<String, UtilityClass>,
}

/// The atoms `doc`'s lists name that it doesn't hold, from `registry` (the project's, in
/// global mode): what a file brings to the whole-tree build besides its own document.
pub fn needed(doc: &AtomizedDocument, registry: &HashMap<Arc<str>, Arc<UtilityClass>>) -> HashMap<String, UtilityClass> {
    let mut out = HashMap::new();
    for c in &doc.components {
        for t in tokens(c) {
            if doc.utilities.contains_key(t) || out.contains_key(t) {
                continue;
            }
            if let Some(u) = registry.get(t) {
                out.insert(t.to_string(), UtilityClass::clone(u));
            }
        }
    }
    out
}

pub struct Options {
    /// Starts every class name; empty for none.
    pub prefix: String,
    /// Names the top layer, under which every ccss layer is one level down: the prefix, or with
    /// none, the prefix a build gets by default ([`default_prefix`]), so two packages built apart
    /// keep their layers apart even where their class names may meet.
    pub top_layer: String,
    /// The classes the app puts together, the winner first ([`crate::uses`]), by scoped name.
    pub over: Vec<(String, String)>,
}

/// The prefix of a build that doesn't set one: two characters hashed from `name` (the
/// package's), a letter first, so two packages built apart don't share names unless they're
/// told to. A constant lead (`_`) would separate nothing and cost a byte a name: on a port of
/// Spectrum 2, against a bare `_`, `_` and two hashed characters cost +734 B gzip, two alone +373.
pub fn default_prefix(name: &str) -> String {
    let h = seahash::hash(name.as_bytes()) as usize;
    let mut s = String::new();
    s.push(FIRST[h % FIRST.len()] as char);
    s.push(REST[(h / FIRST.len()) % REST.len()] as char);
    s
}

/// The name [`default_prefix`] hashes for a tree under `root`: the `name` of the nearest
/// `package.json` at or above it, else the folder's own name.
pub fn package_name(root: &std::path::Path) -> String {
    let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let folder = || root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    crate::paths::package(&root).map_or_else(folder, |package| package.name.clone())
}

/// A prefix starts class names and may name the top layer, so it's empty or an identifier: a
/// letter or `_`, then letters, digits, `_` or `-`. The error says the rule.
pub fn check_prefix(prefix: &str) -> Result<(), String> {
    let mut chars = prefix.chars();
    let ok = match chars.next() {
        None => true,
        Some(c) => (c.is_ascii_alphabetic() || c == '_') && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
    };
    if ok {
        Ok(())
    } else {
        Err(format!("{prefix:?}: a prefix is empty, or a letter or `_` then letters, digits, `_` or `-`"))
    }
}

/// One file's output.
pub struct FileOut {
    /// Its components, with chains and short names, for its module.
    pub components: Vec<AtomizedComponent>,
    /// Its own rules, minified.
    pub slice: String,
    /// The atom sheets it needs before its slice, in order.
    pub sheets: Vec<String>,
}

#[derive(Debug, Default, Clone)]
pub struct Stats {
    pub classes: usize,
    pub layers: usize,
    pub atom_sheets: usize,
    /// Groups of two or more atoms, and the atoms in them.
    pub groups: usize,
    pub grouped_atoms: usize,
}

pub struct Output {
    pub files: Vec<FileOut>,
    /// The shared sheets, by file name, minified.
    pub shared: Vec<(String, String)>,
    /// Every part once, the layer order first: per file its atom sheets not yet written and its
    /// slice.
    pub whole: String,
    /// Each short class name's source name (`ccss.names.json`): for tools and debugging, not
    /// for a page.
    pub names: BTreeMap<String, String>,
    pub stats: Stats,
}

/// The name of the sheet with the layer order.
pub const LAYERS: &str = "ccss.layers.css";
/// The name of the sheet with every part once.
pub const WHOLE: &str = "ccss.css";
/// The name of the map from short class names to source names.
pub const NAMES: &str = "ccss.names.json";

const FIRST: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
const REST: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-";

/// The `i`th short name: one character, then two, … After a prefix, the first character can be
/// any of [`REST`] (the prefix already starts the identifier), else a letter.
fn short_name(prefix: &str, i: usize) -> String {
    let first = if prefix.is_empty() { FIRST } else { REST };
    let mut s = String::from(prefix);
    s.push(first[i % first.len()] as char);
    let mut n = i / first.len();
    while n > 0 {
        n -= 1;
        s.push(REST[n % REST.len()] as char);
        n /= REST.len();
    }
    s
}

/// Names for `uses`, most used first, skipping `taken`. Ties go in `uses`' order, the order the
/// classes are first used in: a string's names then mostly follow the strings before it, which
/// gzip shortens, where ties by name (a hash, for an atom) look random to it. Renaming a build's
/// output in this order saved 1,227 B gzip of class strings and sheet on the Bootstrap 5.3.9
/// port, and 543 on Spectrum CSS's.
fn short_names(prefix: &str, uses: &IndexMap<String, usize>, taken: &HashSet<String>) -> HashMap<String, String> {
    let mut order: Vec<(&String, &usize)> = uses.iter().collect();
    order.sort_by(|a, b| b.1.cmp(a.1));
    let mut out = HashMap::new();
    let mut i = 0;
    for (name, _) in order {
        let short = loop {
            let s = short_name(prefix, i);
            i += 1;
            if !taken.contains(&s) {
                break s;
            }
        };
        out.insert(name.clone(), short);
    }
    out
}

// ── Reading CSS ──────────────────────────────────────────────────────────────

/// The end of a quoted string starting at `i` (its quote), past its closing quote.
pub(crate) fn string_end(b: &[u8], i: usize) -> usize {
    let q = b[i];
    let mut j = i + 1;
    while j < b.len() {
        match b[j] {
            b'\\' => j += 2,
            c if c == q => return j + 1,
            _ => j += 1,
        }
    }
    b.len()
}

/// The end of a comment starting at `i`, past its `*/`.
pub(crate) fn comment_end(css: &str, i: usize) -> usize {
    css[i + 2..].find("*/").map_or(css.len(), |e| i + 2 + e + 2)
}

/// From `i`, the text up to the first `{`, `;` or `}` outside brackets, strings and comments:
/// (its end, the byte found or 0 at the end).
pub(crate) fn prelude_end(css: &str, mut i: usize) -> (usize, u8) {
    let b = css.as_bytes();
    let mut depth = 0i32;
    while i < b.len() {
        match b[i] {
            b'"' | b'\'' => {
                i = string_end(b, i);
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = comment_end(css, i);
                continue;
            }
            b'\\' => {
                i += 2;
                continue;
            }
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth -= 1,
            c @ (b'{' | b';' | b'}') if depth <= 0 => return (i, c),
            _ => {}
        }
        i += 1;
    }
    (b.len(), 0)
}

/// The end of the block whose `{` is at `i`, past its `}`.
pub(crate) fn block_end(css: &str, i: usize) -> usize {
    let b = css.as_bytes();
    let mut depth = 0;
    let mut j = i;
    while j < b.len() {
        match b[j] {
            b'"' | b'\'' => {
                j = string_end(b, j);
                continue;
            }
            b'/' if b.get(j + 1) == Some(&b'*') => {
                j = comment_end(css, j);
                continue;
            }
            b'\\' => {
                j += 2;
                continue;
            }
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return j + 1;
                }
            }
            _ => {}
        }
        j += 1;
    }
    b.len()
}

pub(crate) fn ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_' || !c.is_ascii()
}

/// A selector with its classes renamed by `class` (strings, attribute selectors and comments kept).
pub(crate) fn rename_selector(sel: &str, class: &mut dyn FnMut(&str) -> Option<String>) -> String {
    let b = sel.as_bytes();
    let mut out = String::with_capacity(sel.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'"' | b'\'' => {
                let e = string_end(b, i);
                out.push_str(&sel[i..e]);
                i = e;
            }
            b'[' => {
                // an attribute selector: to its `]`, past strings
                let mut j = i + 1;
                while j < b.len() && b[j] != b']' {
                    j = if b[j] == b'"' || b[j] == b'\'' { string_end(b, j) } else { j + 1 };
                }
                let e = (j + 1).min(b.len());
                out.push_str(&sel[i..e]);
                i = e;
            }
            b'\\' => {
                let e = (i + 2).min(b.len());
                out.push_str(&sel[i..e]);
                i = e;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let e = comment_end(sel, i);
                out.push_str(&sel[i..e]);
                i = e;
            }
            b'.' if sel[i + 1..].chars().next().is_some_and(|c| c.is_alphabetic() || c == '_' || c == '-' || c == '\\' || !c.is_ascii()) => {
                let mut j = i + 1;
                while j < b.len() {
                    if b[j] == b'\\' {
                        j += 2;
                        continue;
                    }
                    let c = sel[j..].chars().next().unwrap();
                    if !ident_char(c) {
                        break;
                    }
                    j += c.len_utf8();
                }
                let j = j.min(b.len());
                let name = &sel[i + 1..j];
                out.push('.');
                match class(name) {
                    Some(n) => out.push_str(&n),
                    None => out.push_str(name),
                }
                i = j;
            }
            _ => {
                let c = sel[i..].chars().next().unwrap();
                out.push(c);
                i += c.len_utf8();
            }
        }
    }
    out
}

/// `@layer ccss.a.b, c` with each name under `ccss` renamed whole by `layer`. Other names are an
/// author's, which other sheets may name too: they're kept.
fn rename_layers(prelude: &str, layer: &mut dyn FnMut(&str) -> Option<String>) -> String {
    let Some(names) = prelude.trim_start().strip_prefix("@layer") else { return prelude.to_string() };
    let renamed: Vec<String> = names
        .split(',')
        .map(|n| {
            let n = n.trim();
            if n.split('.').next() != Some("ccss") {
                return n.to_string();
            }
            layer(n).unwrap_or_else(|| n.to_string())
        })
        .collect();
    format!("@layer {}", renamed.join(","))
}

pub(crate) const GROUPING: &[&str] = &["media", "supports", "container", "layer", "scope", "document", "starting-style"];

/// `css` with the classes of its style rules' selectors renamed by `class`, and its layer names
/// by `layer`. Declarations, at-rule conditions and `@keyframes` are kept as written.
pub fn rename(css: &str, class: &mut dyn FnMut(&str) -> Option<String>, layer: &mut dyn FnMut(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(css.len());
    rename_in(css, 0, css.len(), false, class, layer, &mut out);
    out
}

fn rename_in(
    css: &str,
    mut i: usize,
    end: usize,
    in_rule: bool,
    class: &mut dyn FnMut(&str) -> Option<String>,
    layer: &mut dyn FnMut(&str) -> Option<String>,
    out: &mut String,
) {
    while i < end {
        let (p, term) = prelude_end(css, i);
        let p = p.min(end);
        let prelude = &css[i..p];
        let head = prelude.trim_start();
        match term {
            b'{' if p < end => {
                let close = block_end(css, p).min(end);
                if let Some(at) = head.strip_prefix('@') {
                    let name: String = at.chars().take_while(|c| ident_char(*c)).collect();
                    if GROUPING.contains(&name.as_str()) {
                        out.push_str(&css[i..i + (prelude.len() - head.len())]);
                        out.push_str(&if name == "layer" { rename_layers(head, layer) + " " } else { head.to_string() });
                        out.push('{');
                        rename_in(css, p + 1, close - 1, false, class, layer, out);
                        out.push('}');
                    } else {
                        out.push_str(&css[i..close]);
                    }
                } else if in_rule && head.starts_with("--") {
                    // a custom property whose value holds a block
                    out.push_str(&css[i..close]);
                } else {
                    out.push_str(&rename_selector(prelude, class));
                    out.push('{');
                    rename_in(css, p + 1, close - 1, true, class, layer, out);
                    out.push('}');
                }
                i = close;
            }
            b';' if p < end => {
                if !in_rule && head.starts_with("@layer") {
                    out.push_str(&css[i..i + (prelude.len() - head.len())]);
                    out.push_str(&rename_layers(head, layer));
                } else {
                    out.push_str(prelude);
                }
                out.push(';');
                i = p + 1;
            }
            _ => {
                // the last declaration of a block, or text after the last rule
                out.push_str(&css[i..end.max(i)]);
                i = end;
            }
        }
    }
}

/// The classes in `css`'s selectors.
pub fn selector_classes(css: &str) -> HashSet<String> {
    let mut found = HashSet::new();
    rename(css, &mut |c| {
        found.insert(c.to_string());
        None
    }, &mut |_| None);
    found
}

/// One name for each layer under `ccss` that `parts` name, `<top>.<short>`, one level under the
/// top layer: a block opens with `@layer Ow.b{` where `Ow.f.e.c.d.a.g` named every level of the
/// tree. A name is shorter the more often the parts write it. Renaming a build's shipped sheets
/// so saved 1,256 B gzip on the Spectrum CSS port, and 189 on an
/// application of 213 files.
///
/// With the map, the new names in the order the cascade ranks the old: `parts[0]`, the layer
/// order, declares the tree, siblings as they first appear, and a layer's own rules rank after
/// its sublayers'. The order statement must list every one of them, a parent with rules of its
/// own too: the tree's statement lists only the deepest layers, each of which declares its parents,
/// which a flat name doesn't.
fn flat_layers(parts: &[&str], top: &str) -> (HashMap<String, String>, Vec<String>) {
    #[derive(Default)]
    struct Node {
        children: IndexMap<String, Node>,
        named: bool,
    }
    let mut root = Node::default();
    let mut uses: IndexMap<String, usize> = IndexMap::new();
    for css in parts {
        rename(css, &mut |_| None, &mut |full| {
            *uses.entry(full.to_string()).or_default() += 1;
            None
        });
    }
    for full in uses.keys() {
        let mut node = &mut root;
        for seg in full.split('.') {
            node = node.children.entry(seg.to_string()).or_default();
        }
        node.named = true;
    }
    fn walk(node: &Node, path: &str, out: &mut Vec<String>) {
        for (seg, child) in &node.children {
            walk(child, &if path.is_empty() { seg.clone() } else { format!("{path}.{seg}") }, out);
        }
        if node.named {
            out.push(path.to_string());
        }
    }
    let mut ranked = Vec::new();
    walk(&root, "", &mut ranked);
    // Most written first; ties in rank order.
    let mut by_use: IndexMap<String, usize> = IndexMap::new();
    for full in ranked.iter().filter(|f| f.as_str() != "ccss") {
        by_use.insert(full.clone(), uses[full]);
    }
    let mut out: HashMap<String, String> =
        short_names("", &by_use, &HashSet::new()).into_iter().map(|(full, short)| (full, format!("{top}.{short}"))).collect();
    let ranked = ranked.iter().filter_map(|full| out.get(full).cloned()).collect();
    out.insert("ccss".to_string(), top.to_string());
    (out, ranked)
}

// ── The whole tree ───────────────────────────────────────────────────────────

/// The tokens of a component's class lists, each once per list it's in.
pub(crate) fn tokens(c: &AtomizedComponent) -> Vec<&str> {
    let mut out: Vec<&str> = c.base_classes.iter().map(String::as_str).collect();
    for opts in c.variants.values() {
        for list in opts.values() {
            out.extend(list.iter().map(String::as_str));
        }
    }
    for x in &c.compound_variants {
        out.extend(x.class_refs.iter().map(String::as_str));
    }
    for ch in &c.chain {
        for (_, classes) in ch {
            out.extend(classes.split_whitespace());
        }
    }
    out
}

/// A component's class strings: each slot list (base, options, compounds) and each chain entry.
fn strings(c: &AtomizedComponent) -> Vec<Vec<&str>> {
    let mut out: Vec<Vec<&str>> = vec![c.base_classes.iter().map(String::as_str).collect()];
    for opts in c.variants.values() {
        for list in opts.values() {
            out.push(list.iter().map(String::as_str).collect());
        }
    }
    for x in &c.compound_variants {
        out.push(x.class_refs.iter().map(String::as_str).collect());
    }
    for ch in &c.chain {
        for (_, classes) in ch {
            out.push(classes.split_whitespace().collect());
        }
    }
    out
}

/// Grouping: chain atoms with one signature, the set of class strings holding them, are on an
/// element together or not at all, so the first one's name serves them all
/// (tools/size-check.py's `grouped()` works it out apart). Every string is rewritten with it,
/// once. Members in one layer with one selector and at-rules can't overlap (the plan puts atoms
/// that overlap and can meet in different layers), so their declarations share a rule in any
/// order.
/// Returns each group's members, the first first, by its name.
fn group(all: &mut AtomizedDocument) -> HashMap<String, Vec<String>> {
    let mut sig: IndexMap<String, BTreeSet<usize>> = IndexMap::new();
    let mut n = 0;
    for c in &all.components {
        for s in strings(c) {
            for t in s {
                if all.chain_atoms.contains_key(t) {
                    sig.entry(t.to_string()).or_default().insert(n);
                }
            }
            n += 1;
        }
    }
    let mut by_sig: IndexMap<BTreeSet<usize>, Vec<String>> = IndexMap::new();
    for (t, s) in sig {
        by_sig.entry(s).or_default().push(t);
    }
    let mut map: HashMap<String, String> = HashMap::new();
    let mut groups = HashMap::new();
    for members in by_sig.into_values().filter(|m| m.len() > 1) {
        for m in &members[1..] {
            map.insert(m.clone(), members[0].clone());
        }
        groups.insert(members[0].clone(), members);
    }
    if map.is_empty() {
        return groups;
    }
    let rewrite = |list: &mut Vec<String>| {
        let mut seen = HashSet::new();
        list.retain_mut(|t| {
            if let Some(g) = map.get(t.as_str()) {
                *t = g.clone();
            }
            seen.insert(t.clone())
        });
    };
    for c in &mut all.components {
        rewrite(&mut c.base_classes);
        for opts in c.variants.values_mut() {
            for list in opts.values_mut() {
                rewrite(list);
            }
        }
        for x in &mut c.compound_variants {
            rewrite(&mut x.class_refs);
        }
        for ch in &mut c.chain {
            for (_, classes) in ch.iter_mut() {
                let mut v: Vec<String> = classes.split_whitespace().map(String::from).collect();
                rewrite(&mut v);
                *classes = v.join(" ");
            }
        }
    }
    groups
}

/// A group's rules (see [`group`]) by layer: one per at-rules and selector, holding its members'
/// declarations in their order.
fn group_rules(name: &str, members: &[String], atoms: &IndexMap<String, crate::chains::PlanAtom>) -> Vec<(AtomLayer, String)> {
    let mut rules: IndexMap<(AtomLayer, Vec<String>, String), Vec<String>> = IndexMap::new();
    for m in members {
        let a = &atoms[m];
        rules
            .entry((a.layer, a.decl.at.clone(), a.decl.rest.clone()))
            .or_default()
            .push(format!("{}: {}", a.decl.key, a.decl.value));
    }
    rules
        .into_iter()
        .map(|((d, at, rest), decls)| (d, crate::tsgen::wrap_at(&at, &format!(".{name}{rest} {{ {}; }}\n", decls.join("; ")))))
        .collect()
}

fn rename_component(c: &mut AtomizedComponent, map: &HashMap<String, String>) {
    let r = |s: &mut String| {
        if let Some(n) = map.get(s.as_str()) {
            *s = n.clone();
        }
    };
    c.base_classes.iter_mut().for_each(r);
    for opts in c.variants.values_mut() {
        for list in opts.values_mut() {
            list.iter_mut().for_each(r);
        }
    }
    for x in &mut c.compound_variants {
        x.class_refs.iter_mut().for_each(r);
    }
    for ch in &mut c.chain {
        for (_, classes) in ch.iter_mut() {
            *classes = classes.split_whitespace().map(|t| map.get(t).map_or(t, String::as_str)).collect::<Vec<_>>().join(" ");
        }
    }
}

fn minify(css: &str, what: &str) -> Result<String, String> {
    compile_css(css, CompileOptions { minify: true, targets: None })
        .map(|r| r.css)
        .map_err(|e| format!("{what}: CSS compile error: {e}"))
}

/// The production output of `files`, built together.
pub fn build(files: Vec<Prepared>, opts: &Options) -> Result<Output, String> {
    // One document: every file's components, in order, and every atom any of them names.
    let mut all = AtomizedDocument {
        utilities: IndexMap::new(),
        components: Vec::new(),
        nested_css_rules: Vec::new(),
        chain_atoms: IndexMap::new(),
        left_out: Default::default(),
    };
    let mut counts = Vec::new();
    let mut paths = Vec::new();
    let mut csses = Vec::new();
    let mut names = Vec::new();
    let mut kept = Vec::new();
    let mut registry: HashMap<String, UtilityClass> = HashMap::new();
    for f in files {
        counts.push(f.doc.components.len());
        paths.push(f.path);
        csses.push(f.css);
        kept.extend(f.kept);
        for (k, v) in f.doc.utilities {
            all.utilities.entry(k).or_insert(v);
        }
        all.components.extend(f.doc.components);
        names.extend(f.names);
        registry.extend(f.registry);
    }
    for (k, v) in registry {
        all.utilities.entry(k).or_insert(v);
    }

    // Each file's own rules, with long names, and the classes they and the atoms' states name,
    // whichever file has them.
    let mut keys: BTreeSet<LayerKey> = BTreeSet::new();
    let mut slices = Vec::new();
    for css in &csses {
        keys.extend(css.layered.keys().copied());
        let mut s = css.head.clone();
        for (key, body) in &css.layered {
            s.push_str(&format!("@layer {} {{\n{}}}\n", key.name(), body));
        }
        s.push_str(&css.important);
        slices.push(s);
    }
    let mut named: HashSet<String> = slices.iter().flat_map(|s| selector_classes(s)).collect();
    named.extend(states_naming_classes(&all.components, &all.utilities).into_iter().flat_map(|s| selector_classes(&format!("{s}{{}}"))));
    anchor_named(&mut all.components, &names, &|class| named.contains(class));

    let index: HashMap<&str, usize> = all.components.iter().enumerate().map(|(i, c)| (c.scoped_name.as_str(), i)).collect();
    let at = |name: &String| index.get(name.as_str()).copied();
    let over: Vec<(usize, usize)> = opts.over.iter().filter_map(|(a, b)| Some((at(a)?, at(b)?))).collect();
    let plan = crate::chains::plan(&all, None, &Kept::new(&kept, &names, true), &over)?;
    crate::chains::apply(&mut all, plan);
    let grouped = group(&mut all);

    // Each file's components, and the atoms they use.
    let mut comps: Vec<Vec<AtomizedComponent>> = Vec::new();
    let mut rest = all.components.into_iter();
    for n in &counts {
        comps.push(rest.by_ref().take(*n).collect());
    }
    let is_atom = |t: &str| all.chain_atoms.contains_key(t) || all.utilities.contains_key(t);
    let mut users: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    let mut uses: IndexMap<String, usize> = IndexMap::new();
    for (fi, cs) in comps.iter().enumerate() {
        for c in cs {
            for t in tokens(c) {
                *uses.entry(t.to_string()).or_default() += 1;
                if is_atom(t) {
                    users.entry(t.to_string()).or_default().insert(fi);
                }
            }
        }
    }

    // The other parts, with long names: the layer order and the atom sheets.
    let order = crate::layers::statement_with_atoms(&keys, all.chain_atoms.values().map(|a| a.layer));
    let mut groups: BTreeMap<Vec<usize>, Vec<&str>> = BTreeMap::new();
    for (atom, fs) in &users {
        groups.entry(fs.iter().copied().collect()).or_default().push(atom);
    }
    let group_css = |atoms: &[&str]| -> String {
        let mut by_layer: BTreeMap<AtomLayer, String> = BTreeMap::new();
        for a in atoms {
            if let Some(members) = grouped.get(*a) {
                for (layer, rule) in group_rules(a, members, &all.chain_atoms) {
                    by_layer.entry(layer).or_default().push_str(&rule);
                }
            } else if let Some(atom) = all.chain_atoms.get(*a) {
                by_layer.entry(atom.layer).or_default().push_str(&chain_atom_css(a, atom));
            }
        }
        let mut s = String::new();
        for (layer, body) in &by_layer {
            s.push_str(&format!("@layer {} {{\n{body}}}\n", layer.name()));
        }
        s
    };
    let group_list: Vec<(Vec<usize>, String, String)> = groups
        .iter()
        .map(|(fs, atoms)| {
            let key: Vec<&str> = fs.iter().map(|f| paths[*f].as_str()).collect();
            let hash = crate::atomize::encode_name(seahash::hash(key.join("\n").as_bytes()));
            (fs.clone(), format!("ccss.{}.css", &hash[2..]), group_css(atoms))
        })
        .collect();

    // Short names: the classes the lists hold and this build's CSS defines (an atom, or a class
    // its rules name), by use, after the prefix. A class defined elsewhere (a component composed
    // from a file outside the build, whose rules are in that file's own sheet) keeps its name,
    // and so does every class the rules name that the lists don't; no short name is one of those.
    for (_, _, css) in &group_list {
        named.extend(selector_classes(css));
    }
    uses.retain(|t, _| is_atom(t) || named.contains(t));
    let mut taken = named;
    taken.retain(|c| !uses.contains_key(c));
    for c in &comps {
        for t in c.iter().flat_map(tokens) {
            if !uses.contains_key(t) {
                taken.insert(t.to_string());
            }
        }
    }
    let classes = short_names(&opts.prefix, &uses, &taken);
    let parts: Vec<&str> = std::iter::once(order.as_str())
        .chain(slices.iter().map(String::as_str))
        .chain(group_list.iter().map(|g| g.2.as_str()))
        .collect();
    let (layer_names, ranked) = flat_layers(&parts, &opts.top_layer);
    let rename_all = |css: &str| {
        rename(css, &mut |c| classes.get(c).cloned(), &mut |s| layer_names.get(s).cloned())
    };

    // Every part starts with the layer order (see the module's notes); `whole` holds it once.
    // The app's layer first, as the tree's statement has it, then every flat layer by rank.
    let order = if ranked.is_empty() {
        order
    } else {
        let names: Vec<String> = crate::layers::app_layer().map(str::to_string).into_iter().chain(ranked).collect();
        format!("@layer {};\n", names.join(","))
    };
    let order_min = minify(&order, LAYERS)?;
    let mut shared = vec![(LAYERS.to_string(), order_min.clone())];
    let mut group_body = Vec::new();
    let mut group_of: HashMap<usize, Vec<usize>> = HashMap::new();
    for (gi, (fs, name, css)) in group_list.iter().enumerate() {
        let body = minify(&rename_all(css), name)?;
        shared.push((name.clone(), format!("{order_min}{body}")));
        group_body.push(body);
        for f in fs {
            group_of.entry(*f).or_default().push(gi);
        }
    }
    let mut out_files = Vec::new();
    let mut whole = order_min.clone();
    let mut written: HashSet<usize> = HashSet::new();
    for (fi, (mut cs, slice)) in comps.into_iter().zip(slices).enumerate() {
        for c in &mut cs {
            rename_component(c, &classes);
        }
        let body = minify(&rename_all(&slice), &paths[fi])?;
        let mut sheets = Vec::new();
        for gi in group_of.get(&fi).map(Vec::as_slice).unwrap_or(&[]) {
            sheets.push(shared[gi + 1].0.clone());
            if written.insert(*gi) {
                whole.push_str(&group_body[*gi]);
            }
        }
        whole.push_str(&body);
        let slice = if body.is_empty() { body } else { format!("{order_min}{body}") };
        out_files.push(FileOut { components: cs, slice, sheets });
    }
    let stats = Stats {
        classes: classes.len(),
        layers: layer_names.len(),
        atom_sheets: group_list.len(),
        groups: grouped.len(),
        grouped_atoms: grouped.values().map(Vec::len).sum(),
    };
    let names = classes.into_iter().map(|(long, short)| (short, long)).collect();
    Ok(Output { files: out_files, shared, whole, names, stats })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_names_run_one_character_then_two() {
        assert_eq!(short_name("", 0), "a");
        assert_eq!(short_name("", 51), "Z");
        assert_eq!(short_name("", 52), "aa");
        assert_eq!(short_name("_", 0), "_a");
        assert_eq!(short_name("_", 63), "_-");
        assert_eq!(short_name("_", 64), "_aa");
        let uses = IndexMap::from([("x".to_string(), 1), ("y".to_string(), 5)]);
        let names = short_names("", &uses, &HashSet::from(["a".to_string()]));
        assert_eq!((names["y"].as_str(), names["x"].as_str()), ("b", "c"));
    }

    #[test]
    fn only_selectors_and_layer_names_are_renamed() {
        let css = "@layer ccss.c0,ccss.o.l0;\n@media (min-width: 40.5em) { .btn:not(.btn-q[data-x=\".btn\"]) > .icon { background: url(a.btn.png); } }\n\
                   @layer ccss.o.l0 { .u-1::before { content: \".btn\"; } }\n@keyframes spin { from { opacity: .5 } }\n.btn { --x: { a: b }; color: red }";
        let classes = HashMap::from([("btn".to_string(), "_a".to_string()), ("u-1".to_string(), "_b".to_string())]);
        let layers = HashMap::from([("ccss.c0".to_string(), "_.b".to_string()), ("ccss.o.l0".to_string(), "_.a".to_string())]);
        let out = rename(css, &mut |c| classes.get(c).cloned(), &mut |s| layers.get(s).cloned());
        assert!(out.contains("@layer _.b,_.a;"), "{out}");
        assert!(out.contains("._a:not(.btn-q[data-x=\".btn\"]) > .icon { background: url(a.btn.png); }"), "{out}");
        assert!(out.contains("@layer _.a {"), "{out}");
        assert!(out.contains("._b::before { content: \".btn\"; }"), "{out}");
        assert!(out.contains("@keyframes spin { from { opacity: .5 } }"), "{out}");
        assert!(out.contains("._a { --x: { a: b }; color: red }"), "{out}");
        assert_eq!(selector_classes(css), HashSet::from(["btn".into(), "btn-q".into(), "icon".into(), "u-1".into()]));
    }

    #[test]
    fn a_comment_in_a_selector_hides_no_class_after_it() {
        let css = ".btn /* it's .btn [ */ .icon, /* \" */ .btn { color: red }";
        let out = rename(css, &mut |c| Some(format!("_{c}")), &mut |_| None);
        assert_eq!(out, "._btn /* it's .btn [ */ ._icon, /* \" */ ._btn { color: red }");
        assert_eq!(selector_classes(css), HashSet::from(["btn".into(), "icon".into()]));
    }

    #[test]
    fn an_authors_layers_keep_their_names() {
        let css = "@layer reset, ccss.c0;\n@layer reset { .a { color: red } }\n@layer ccss.c0 { .a { color: blue } }";
        let layers = HashMap::from([("ccss.c0".to_string(), "_.a".to_string()), ("reset".to_string(), "b".to_string())]);
        let out = rename(css, &mut |_| None, &mut |s| layers.get(s).cloned());
        assert!(out.contains("@layer reset,_.a;"), "{out}");
        assert!(out.contains("@layer reset {"), "{out}");
        assert!(out.contains("@layer _.a {"), "{out}");
    }

    #[test]
    fn a_default_prefix_is_an_identifier_hashed_from_the_name() {
        let (a, b) = (default_prefix("@acme/ui"), default_prefix("acme-app"));
        assert_eq!(a.len(), 2);
        assert!(a.as_bytes()[0].is_ascii_alphabetic());
        assert_ne!(a, b);
        assert_eq!(a, default_prefix("@acme/ui"));
        assert!(check_prefix(&a).is_ok() && check_prefix(&b).is_ok());
    }

    #[test]
    fn a_prefix_is_empty_or_an_identifier() {
        for good in ["", "_", "lib-a_"] {
            assert!(check_prefix(good).is_ok(), "{good}");
        }
        for bad in ["-x", "1x", "a b", "a.b"] {
            assert!(check_prefix(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn flat_layers_keep_the_trees_rank_order() {
        let order = "@layer base,ccss.c0,ccss.c1.x,ccss.c1.y,ccss.c2;\n";
        let part = "@layer ccss.c1 { .a { color: red } }\n@layer ccss.c1.y { .b { color: red } }\n@layer ccss.c1.y { .c { color: red } }";
        let (map, ranked) = flat_layers(&[order, part], "T");
        // The most written first; ties in rank order.
        let names = ["ccss.c1.y", "ccss.c0", "ccss.c1.x", "ccss.c1", "ccss.c2"].map(|full| map[full].as_str());
        assert_eq!(names, ["T.a", "T.b", "T.c", "T.d", "T.e"]);
        // `ccss.c1`'s own rules rank after its sublayers', and its flat name must be declared there.
        assert_eq!(ranked, ["T.b", "T.c", "T.a", "T.d", "T.e"]);
        assert_eq!((map["ccss"].as_str(), map.get("base")), ("T", None));
    }
}
