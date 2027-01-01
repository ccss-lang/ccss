//! Where each rule sits in the cascade CCSS defines, written as `@layer` names.
//!
//! The dev build is the reference: one rule per component block, so the cascade
//! settles a conflict by specificity first and then by the rule's position. The
//! production build splits every block into one-declaration atoms shared between
//! components, which keeps the specificity but loses the position: two atoms of
//! equal specificity are settled by where each happens to sit in whichever sheet
//! loaded last. Every rule therefore carries a [`LayerKey`], the position the dev
//! build gives it, made explicit and comparable:
//!
//! 1. its specificity in the dev build (a variant's `:hover` block is `.button--ghost:hover`
//!    there, (0,2,0), as the component's own is: an option is a class of its own);
//! 2. top-level rules above every component's (they're written to override);
//! 3. the component's compose depth: a component sits above everything it composes;
//! 4. its role in the component: its own blocks written before its `@variants` block, then
//!    variant groups in definition order, then compound variants, then its own blocks written
//!    after `@variants`;
//! 5. its position, in the order written, among the component's blocks of that role and
//!    specificity (see [`crate::order`]), as CSS orders two rules of equal specificity;
//! 6. for a production atom, how wide its property is: a block's `font: inherit;
//!    font-size: .8rem` is two atoms, and the same `font: inherit` atom can sit in
//!    another file's sheet, after `font-size`. A shorthand atom goes in a sublayer
//!    of the block's layer, wider ones lower; a layer's own rules come after all
//!    of its sublayers, so a longhand needs no sublayer of its own.
//!
//! Since layers outrank specificity, specificity has to be the outermost part of
//! the key. Each part is one level of a nested layer name
//! (`ccss.c1.t0.k.r1.v.g2.i0`), so a file can declare the order of just the layers
//! it uses: [`statement`] declares, at every level, each lower-numbered sibling
//! before the one in use. Whatever order files load in, the siblings under each
//! parent are established in numeric order, without any file knowing the rest of
//! the project.
//!
//! Every statement names the app's layer first ([`app_layer`], `base` by default), so an app's
//! resets and third-party CSS, written in `@layer base { … }`, sit under every ccss rule.

use std::collections::BTreeMap;

/// A CSS specificity: (ids, classes/attributes/pseudo-classes, types/pseudo-elements).
pub type Spec = (u32, u32, u32);

/// A component rule's role: which part of the component's body it's written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Role {
    /// What the component writes before its `@variants` block: declarations, state blocks
    /// (`&:hover`, `&::before`), nested rules and at-rule blocks, by position (`sub`).
    Own,
    /// The options of one variant group, by the group's index in definition order.
    /// A group's options are mutually exclusive, so they share its layers.
    Variant(u32),
    /// A compound variant, by index. Its rules share its layers by specificity,
    /// in order (`sub`).
    Compound(u32),
    /// What the component writes after its `@variants` block, by position (`sub`).
    After,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tier {
    /// A rule generated from a component: `rank` is its compose depth (0 for a
    /// component that composes nothing), `sub` its position, in the order written, among
    /// the component's blocks of the same role and specificity.
    Component { rank: u32, role: Role, sub: u32 },
    /// A top-level rule or `@media` block, written outside any component.
    TopLevel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LayerKey {
    pub spec: Spec,
    pub tier: Tier,
    /// How wide an atom's property is: [`LONGHAND`] for a longhand, a whole
    /// block or a custom property, else the shorthand's tier (0 widest).
    pub width: u8,
}

/// The `width` of a longhand: its rule sits in the block's layer itself, after
/// every shorthand sublayer.
pub const LONGHAND: u8 = 3;

/// A property's width tier: 0 for nine or more longhands (`border`, `font`,
/// `background`, `animation`), 1 for four to eight (`margin`, `border-color`,
/// `transition`), 2 for two or three (`gap`, `border-top`, `flex`), else
/// [`LONGHAND`]. A wider shorthand is always in a lower tier than any property
/// it covers.
pub fn width_tier(prop: &str) -> u8 {
    match breadth(prop) {
        n if n >= 9 => 0,
        n if n >= 4 => 1,
        n if n >= 2 => 2,
        _ => LONGHAND,
    }
}

impl LayerKey {
    /// The key's specificity and compose depth: what orders two components' rules before
    /// either's own order of its blocks (role, position) does. Two components composed side by
    /// side share it, and `@compose`'s order decides between them. A top-level rule sits above
    /// every component's.
    pub fn depth(&self) -> (Spec, u32) {
        let rank = match self.tier {
            Tier::Component { rank, .. } => rank,
            Tier::TopLevel => u32::MAX,
        };
        (self.spec, rank)
    }

    pub fn component(selector: &str, rank: u32, role: Role, sub: u32) -> Self {
        LayerKey { spec: specificity(selector), tier: Tier::Component { rank, role, sub }, width: LONGHAND }
    }

    pub fn top_level(selector: &str) -> Self {
        LayerKey { spec: specificity(selector), tier: Tier::TopLevel, width: LONGHAND }
    }

    /// This key for a one-declaration atom of `prop`.
    pub fn for_property(self, prop: &str) -> Self {
        LayerKey { width: width_tier(prop), ..self }
    }

    /// The key's path: one `(index, name)` segment per level.
    fn path(&self) -> Vec<(u32, String)> {
        let (a, b, c) = self.spec;
        // An id counts as 64 classes, so both take one level of the path and an id is
        // above the classes (counted to 63).
        let cls = a * 64 + b.min(63);
        let mut p = vec![(cls, format!("c{cls}")), (c, format!("t{c}"))];
        match self.tier {
            Tier::TopLevel => p.push((1, "z".into())),
            Tier::Component { rank, role, sub } => {
                p.push((0, "k".into()));
                p.push((rank, format!("r{rank}")));
                let (ri, rn) = role_segment(role);
                p.push((ri, rn.into()));
                match role {
                    Role::Own | Role::After => p.push((sub, format!("i{sub}"))),
                    Role::Variant(g) | Role::Compound(g) => {
                        p.push((g, format!("g{g}")));
                        p.push((sub, format!("i{sub}")));
                    }
                }
            }
        }
        if self.width < LONGHAND {
            p.push((self.width as u32, format!("w{}", self.width)));
        }
        p
    }

    /// The key as bytes, for hashing an atom's name: the path's indexes, which
    /// determine the name.
    pub fn hash_into(&self, out: &mut Vec<u8>) {
        let (a, b, c) = self.spec;
        for n in [a, b, c] {
            out.extend_from_slice(&n.to_le_bytes());
        }
        match self.tier {
            Tier::TopLevel => out.push(0xff),
            Tier::Component { rank, role, sub } => {
                let index = match role {
                    Role::Variant(i) | Role::Compound(i) => i,
                    Role::Own | Role::After => 0,
                };
                out.push(role_segment(role).0 as u8);
                for n in [rank, index, sub] {
                    out.extend_from_slice(&n.to_le_bytes());
                }
            }
        }
        out.push(self.width);
    }

    /// The layer's name, e.g. `ccss.c1.t0.k.r0.o.i0`.
    pub fn name(&self) -> String {
        let mut s = String::from("ccss");
        for (_, seg) in self.path() {
            s.push('.');
            s.push_str(&seg);
        }
        s
    }
}

fn role_segment(role: Role) -> (u32, &'static str) {
    match role {
        Role::Own => (0, "o"),
        Role::Variant(_) => (1, "v"),
        Role::Compound(_) => (2, "x"),
        Role::After => (3, "a"),
    }
}

/// The name of sibling `i` of the segment `name` at `level` of a path.
fn sibling_name(level: usize, name: &str, i: u32) -> String {
    match level {
        2 => ["k", "z"][i as usize].to_string(),
        4 => ["o", "v", "x", "a"][i as usize].to_string(),
        // Numbered levels: the same letter, another number.
        _ => format!("{}{i}", name.trim_end_matches(|c: char| c.is_ascii_digit())),
    }
}

#[derive(Default)]
struct Node {
    children: BTreeMap<u32, (String, Node)>,
}

/// The app's layer, first in every statement ccss writes, so whatever the app puts in it (resets,
/// a library's sheet, CSS not yet in ccss) sits under every ccss rule whichever sheet loads first.
/// Unlayered CSS beats every layer.
pub const APP_LAYER: &str = "base";

static APP_LAYER_SET: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();

/// Sets the app's layer for this process (`--app-layer <name>`, `--no-app-layer` for none), once,
/// before anything is written. Unset, it's [`APP_LAYER`].
pub fn set_app_layer(name: Option<String>) {
    let _ = APP_LAYER_SET.set(name);
}

/// The app's layer this process writes first, if any.
pub fn app_layer() -> Option<&'static str> {
    APP_LAYER_SET.get().map_or(Some(APP_LAYER), |n| n.as_deref())
}

/// Why a `@layer` a .ccss file wrote isn't taken: ccss owns the layer order, and the one layer a
/// file writes into is the app's ([`app_layer`]), from a top-level `@layer <app> { … }`.
pub fn owns_the_order() -> String {
    match app_layer() {
        Some(app) => format!(
            "ccss owns the layer order, and a .ccss file writes only into the app's layer, `{app}`, \
             from a top-level `@layer {app} {{ … }}`"
        ),
        None => {
            "ccss owns the layer order, and writes no app layer here (`--no-app-layer`)".to_string()
        }
    }
}

/// A file's top-level `@layer <app> { … }` blocks ([`crate::CCSSDocument::app_layer`], their
/// bodies), in source order, in the app's layer: the CSS in them as written. Empty without an
/// app layer, where the parse refuses them.
pub fn app_layer_css(bodies: &[std::borrow::Cow<'_, str>]) -> String {
    let Some(app) = app_layer() else {
        return String::new();
    };
    bodies
        .iter()
        .map(|body| format!("@layer {app} {body}\n"))
        .collect()
}

/// Whether `name` can be the app's layer: dot-separated identifiers, not ccss's own layer nor
/// `prefix`, which production gives ccss's.
pub fn check_app_layer(name: &str, prefix: Option<&str>) -> Result<(), String> {
    let first = name.split('.').next().unwrap_or("");
    let ident = |s: &str| {
        s.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    };
    if !name.split('.').all(ident) {
        Err(format!("--app-layer {name:?}: a layer name is dot-separated identifiers"))
    } else if first == "ccss" || Some(first) == prefix {
        Err(format!("--app-layer {name:?}: that's the name of ccss's own layer"))
    } else {
        Ok(())
    }
}

/// The `@layer` statement that fixes the order of `keys`' layers, whatever else
/// has already been declared: at every level of every path it declares each
/// lower-numbered sibling first, after the app's layer ([`app_layer`]). Empty when
/// there are no keys.
pub fn statement<'k>(keys: impl IntoIterator<Item = &'k LayerKey>) -> String {
    write_statement(keys.into_iter().map(LayerKey::path), None)
}

/// Where production writes an atom of the chain plan ([`crate::chains`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AtomLayer {
    /// `ccss.o.l<n>`: above every rule kept as written that names no class (`ccss.c0`), below every
    /// one that does.
    Chain(usize),
    /// Sublayer `n` of the layer the dev build gives its rule, for an atom that wins over a rule
    /// kept as written: those stay in the dev build's layers, so the two meet in dev's order. A
    /// layer's own rules come after its sublayers'.
    Dev(LayerKey, usize),
}

impl AtomLayer {
    pub fn name(&self) -> String {
        match self {
            AtomLayer::Chain(n) => format!("ccss.o.l{n}"),
            AtomLayer::Dev(key, n) => format!("{}.l{n}", key.name()),
        }
    }
}

/// [`statement`] for a production sheet whose chain plan's atoms take the layers `atoms`. A sheet
/// with none in `ccss.o` still declares it in its place, so no sheet loaded first can put it
/// elsewhere.
pub fn statement_with_atoms<'k>(
    keys: impl IntoIterator<Item = &'k LayerKey>,
    atoms: impl IntoIterator<Item = AtomLayer>,
) -> String {
    let (mut chains, mut paths) = (0, Vec::new());
    for layer in atoms {
        match layer {
            AtomLayer::Chain(n) => chains = chains.max(n + 1),
            AtomLayer::Dev(key, n) => {
                let mut path = key.path();
                path.push((n as u32, format!("l{n}")));
                paths.push(path);
            }
        }
    }
    write_statement(keys.into_iter().map(LayerKey::path).chain(paths), Some(chains))
}

/// The statement declaring the layers at `paths` and, in production, `ccss.o` with its `chains`
/// sublayers.
fn write_statement(paths: impl IntoIterator<Item = Vec<(u32, String)>>, chains: Option<usize>) -> String {
    let mut root = Node::default();
    let mut any = false;
    for path in paths {
        any = true;
        let mut node = &mut root;
        for (level, (idx, name)) in path.iter().enumerate() {
            for j in 0..*idx {
                node.children
                    .entry(j)
                    .or_insert_with(|| (sibling_name(level, name, j), Node::default()));
            }
            node = &mut node.children.entry(*idx).or_insert_with(|| (name.clone(), Node::default())).1;
        }
    }
    if !any && chains.unwrap_or(0) == 0 {
        return String::new();
    }
    let mut names = Vec::new();
    fn walk(node: &Node, prefix: &str, names: &mut Vec<String>) {
        for (name, child) in node.children.values() {
            let full = format!("{prefix}.{name}");
            if child.children.is_empty() {
                names.push(full);
            } else {
                walk(child, &full, names);
            }
        }
    }
    walk(&root, "ccss", &mut names);
    let class_count = |n: &str| n.strip_prefix("ccss.c").and_then(|r| r.split('.').next()).and_then(|c| c.parse::<u32>().ok());
    let at = names.iter().position(|n| class_count(n).is_some_and(|c| c > 0)).unwrap_or(names.len());
    match chains {
        Some(0) => names.insert(at, "ccss.o".to_string()),
        Some(n) => {
            names.splice(at..at, (0..n).map(|d| format!("ccss.o.l{d}")));
        }
        None => {}
    }
    if let Some(app) = app_layer() {
        names.insert(0, app.to_string());
    }
    format!("@layer {};\n", names.join(","))
}

// ── Specificity ──────────────────────────────────────────────────────────────

/// Specificity of a selector list: the highest of its selectors (Selectors 4).
/// Handles what CCSS writes: classes, attributes, ids, types, pseudo-classes
/// (`:is`/`:not`/`:has` take their argument's highest, `:where` adds nothing),
/// pseudo-elements (including the one-colon legacy four), combinators and `*`.
/// A comment adds nothing, whatever it holds.
pub fn specificity(selector_list: &str) -> Spec {
    if selector_list.contains("/*") {
        return specificity_of(&crate::outside::without_comments(selector_list));
    }
    specificity_of(selector_list)
}

/// [`specificity`] of a list without comments.
fn specificity_of(selector_list: &str) -> Spec {
    split_top_level(selector_list, ',')
        .into_iter()
        .map(|s| complex_specificity(s.trim()))
        .max()
        .unwrap_or((0, 0, 0))
}

fn add(a: Spec, b: Spec) -> Spec {
    (a.0 + b.0, a.1 + b.1, a.2 + b.2)
}

/// Split at `sep` outside brackets, parentheses, quotes and `/* */` comments.
pub(crate) fn split_top_level(s: &str, sep: char) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut quote, mut start) = (0i32, None::<char>, 0usize);
    let mut chars = s.char_indices().peekable();
    while let Some((i, ch)) = chars.next() {
        match (quote, ch) {
            (Some(_), '\\') => {
                chars.next();
            }
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '\\') => {
                chars.next();
            }
            (None, '"' | '\'') => quote = Some(ch),
            (None, '/') if s[i..].starts_with("/*") => {
                let end = s[i + 2..].find("*/").map_or(s.len(), |n| i + 2 + n + 2);
                while chars.next_if(|&(at, _)| at < end).is_some() {}
            }
            (None, '(' | '[') => depth += 1,
            (None, ')' | ']') => depth -= 1,
            (None, c) if c == sep && depth == 0 => {
                out.push(&s[start..i]);
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_' || !c.is_ascii()
}

/// Read an identifier at `i` (escapes included); returns its end.
fn ident_end(b: &[char], mut i: usize) -> usize {
    while i < b.len() {
        if b[i] == '\\' {
            i += 2;
        } else if is_ident_char(b[i]) {
            i += 1;
        } else {
            break;
        }
    }
    i.min(b.len())
}

/// The index just past the bracket or parenthesis that closes the one at `i`.
fn close_of(b: &[char], i: usize) -> usize {
    let (open, close) = (b[i], if b[i] == '(' { ')' } else { ']' });
    let (mut depth, mut j, mut quote) = (0i32, i, None::<char>);
    while j < b.len() {
        let c = b[j];
        match quote {
            Some(q) => {
                if c == '\\' {
                    j += 1;
                } else if c == q {
                    quote = None;
                }
            }
            None => {
                if c == '"' || c == '\'' {
                    quote = Some(c);
                } else if c == open {
                    depth += 1;
                } else if c == close {
                    depth -= 1;
                    if depth == 0 {
                        return j + 1;
                    }
                }
            }
        }
        j += 1;
    }
    b.len()
}

fn complex_specificity(sel: &str) -> Spec {
    let b: Vec<char> = sel.chars().collect();
    let mut spec = (0, 0, 0);
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            '#' => {
                spec.0 += 1;
                i = ident_end(&b, i + 1);
            }
            '.' => {
                spec.1 += 1;
                i = ident_end(&b, i + 1);
            }
            '[' => {
                spec.1 += 1;
                i = close_of(&b, i);
            }
            ':' => {
                let element = b.get(i + 1) == Some(&':');
                let start = if element { i + 2 } else { i + 1 };
                let end = ident_end(&b, start);
                let name: String = b[start..end].iter().collect::<String>().to_ascii_lowercase();
                let legacy = matches!(name.as_str(), "before" | "after" | "first-line" | "first-letter");
                let mut j = end;
                let arg: Option<String> = if b.get(j) == Some(&'(') {
                    let close = close_of(&b, j);
                    let inner: String = b[j + 1..close.saturating_sub(1).max(j + 1)].iter().collect();
                    j = close;
                    Some(inner)
                } else {
                    None
                };
                if element || legacy {
                    spec.2 += 1;
                } else {
                    match (name.as_str(), &arg) {
                        ("where", _) => {}
                        ("is" | "not" | "has" | "matches" | "-webkit-any" | "-moz-any", Some(a)) => {
                            spec = add(spec, specificity_of(a));
                        }
                        ("nth-child" | "nth-last-child", Some(a)) => {
                            spec.1 += 1;
                            if let Some(pos) = a.find(" of ") {
                                spec = add(spec, specificity_of(&a[pos + 4..]));
                            }
                        }
                        _ => spec.1 += 1,
                    }
                }
                i = j;
            }
            '*' | '&' | '>' | '+' | '~' | '|' | ' ' | '\t' | '\n' | '\r' => i += 1,
            c if is_ident_char(c) || c == '\\' => {
                spec.2 += 1;
                i = ident_end(&b, i);
            }
            _ => i += 1,
        }
    }
    spec
}

/// The rules of a raw block body (`{ .a { … } .b { … } }`, as a top-level `@media`
/// block keeps it): `(selector, rule text)` for each, nested rules kept inside
/// their parent. Comments between rules are skipped; one in a rule stays in its
/// text, and a brace in it, or in a string, is text. A nested at-rule is returned
/// with its prelude as the "selector".
pub fn split_rules(body: &str) -> Vec<(String, String)> {
    let b: Vec<char> = body.trim().chars().collect();
    let (mut i, end) = match (b.first(), b.last()) {
        (Some('{'), Some('}')) => (1, b.len() - 1),
        _ => (0, b.len()),
    };
    let mut out = Vec::new();
    while i < end {
        // Skip whitespace and comments between rules.
        if b[i].is_whitespace() || b[i] == ';' {
            i += 1;
            continue;
        }
        if b[i] == '/' && b.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < end && !(b[i] == '*' && b[i + 1] == '/') {
                i += 1;
            }
            i += 2;
            continue;
        }
        let start = i;
        let (mut depth, mut quote) = (0i32, None::<char>);
        let mut open = None;
        while i < end {
            let c = b[i];
            match quote {
                Some(q) => {
                    if c == '\\' {
                        i += 1;
                    } else if c == q {
                        quote = None;
                    }
                }
                None => match c {
                    '"' | '\'' => quote = Some(c),
                    // A comment in a rule: a brace in it is text.
                    '/' if b.get(i + 1) == Some(&'*') => {
                        i += 2;
                        while i + 1 < end && !(b[i] == '*' && b[i + 1] == '/') {
                            i += 1;
                        }
                        i += 1;
                    }
                    '{' => {
                        if depth == 0 {
                            open = Some(i);
                        }
                        depth += 1;
                    }
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            i += 1;
                            break;
                        }
                    }
                    _ => {}
                },
            }
            i += 1;
        }
        let text: String = b[start..i.min(end)].iter().collect();
        let selector: String = match open {
            Some(o) => b[start..o].iter().collect::<String>().trim().to_string(),
            None => text.trim().to_string(),
        };
        out.push((selector, text.trim().to_string()));
    }
    out
}

// ── Property coverage ────────────────────────────────────────────────────────

/// The longhands a property sets, by their current names ([`current_name`]): itself for a
/// longhand or a custom property. What two declarations have to do with each other is asked of
/// these lists, so a shorthand missing from [`shorthand`] is a longhand like any other, and
/// production doesn't keep it in order with what it sets.
pub fn longhands(prop: &str) -> Vec<String> {
    let p = prop.trim().to_ascii_lowercase();
    if p.starts_with("--") {
        return vec![p];
    }
    let p = current_name(&p);
    match shorthand(p) {
        Some(list) => list.iter().map(|s| s.to_string()).collect(),
        None => vec![p.to_string()],
    }
}

/// The name CSS now has for the property `p`, in lowercase: `gap` for `grid-gap`, `mask` for
/// `-webkit-mask`, else `p` itself. A browser takes an old name for the property's own, so the two
/// compete as one property does. It's only for telling that they do: a declaration is written with
/// the name it has in the source.
fn current_name(p: &str) -> &str {
    let p = ["-webkit-", "-moz-", "-ms-", "-o-"].iter().find_map(|prefix| p.strip_prefix(prefix)).unwrap_or(p);
    match p {
        "grid-gap" => "gap",
        "grid-row-gap" => "row-gap",
        "grid-column-gap" => "column-gap",
        "word-wrap" => "overflow-wrap",
        "page-break-before" | "column-break-before" => "break-before",
        "page-break-after" | "column-break-after" => "break-after",
        "page-break-inside" | "column-break-inside" => "break-inside",
        // the other way round: `font-width` is CSS Fonts 4's name, which Chrome 155 doesn't have
        "font-width" => "font-stretch",
        _ => p,
    }
}

/// Whether `a` and `b` are two names of one property, not one name written twice.
pub fn renamed(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim().to_ascii_lowercase(), b.trim().to_ascii_lowercase());
    a != b && !a.starts_with("--") && !b.starts_with("--") && current_name(&a) == current_name(&b)
}

/// The longhands of a shorthand [`shorthand`] lists, `p` trimmed and in any case; `None` for a
/// longhand, a custom property, an old name or an unlisted shorthand. A lookup: nothing is allocated unless the
/// name has an uppercase letter and isn't found as it's written.
fn expand(p: &str) -> Option<&'static [&'static str]> {
    // a custom property, which no entry is: most of a design system's declarations
    if p.starts_with("--") {
        return None;
    }
    shorthand(p).or_else(|| {
        if p.bytes().any(|b| b.is_ascii_uppercase()) {
            shorthand(&p.to_ascii_lowercase())
        } else {
            None
        }
    })
}

/// Every shorthand [`longhands`] expands, by its lowercase current name: the longhands it sets, in
/// order. They're the ones Chrome 155 says each sets, and what the specifications add to those.
/// `border` and `background-position`'s halves are themselves listed whole; a nested shorthand
/// such as `border-top` inside `border` is covered through its own longhands, which are what get
/// compared.
fn shorthand(p: &str) -> Option<&'static [&'static str]> {
    let list: &'static [&'static str] = match p {
        "margin" => &["margin-top", "margin-right", "margin-bottom", "margin-left"],
        "padding" => &[
            "padding-top",
            "padding-right",
            "padding-bottom",
            "padding-left",
        ],
        "inset" => &["top", "right", "bottom", "left"],
        "scroll-margin" => &[
            "scroll-margin-top",
            "scroll-margin-right",
            "scroll-margin-bottom",
            "scroll-margin-left",
        ],
        "scroll-padding" => &[
            "scroll-padding-top",
            "scroll-padding-right",
            "scroll-padding-bottom",
            "scroll-padding-left",
        ],
        "border" => &[
            "border-top-width",
            "border-top-style",
            "border-top-color",
            "border-right-width",
            "border-right-style",
            "border-right-color",
            "border-bottom-width",
            "border-bottom-style",
            "border-bottom-color",
            "border-left-width",
            "border-left-style",
            "border-left-color",
            "border-image-source",
            "border-image-slice",
            "border-image-width",
            "border-image-outset",
            "border-image-repeat",
        ],
        "border-width" => &[
            "border-top-width",
            "border-right-width",
            "border-bottom-width",
            "border-left-width",
        ],
        "border-style" => &[
            "border-top-style",
            "border-right-style",
            "border-bottom-style",
            "border-left-style",
        ],
        "border-color" => &[
            "border-top-color",
            "border-right-color",
            "border-bottom-color",
            "border-left-color",
        ],
        "border-top" => &["border-top-width", "border-top-style", "border-top-color"],
        "border-right" => &[
            "border-right-width",
            "border-right-style",
            "border-right-color",
        ],
        "border-bottom" => &[
            "border-bottom-width",
            "border-bottom-style",
            "border-bottom-color",
        ],
        "border-left" => &[
            "border-left-width",
            "border-left-style",
            "border-left-color",
        ],
        "border-radius" => &[
            "border-top-left-radius",
            "border-top-right-radius",
            "border-bottom-right-radius",
            "border-bottom-left-radius",
        ],
        "border-image" => &[
            "border-image-source",
            "border-image-slice",
            "border-image-width",
            "border-image-outset",
            "border-image-repeat",
        ],
        "outline" => &["outline-color", "outline-style", "outline-width"],
        "background" => &[
            "background-color",
            "background-image",
            "background-position-x",
            "background-position-y",
            "background-size",
            "background-repeat",
            "background-origin",
            "background-clip",
            "background-attachment",
        ],
        "background-position" => &["background-position-x", "background-position-y"],
        "font" => &[
            "font-style",
            "font-variant-caps",
            "font-variant-alternates",
            "font-variant-emoji",
            "font-language-override",
            "font-weight",
            "font-stretch",
            "font-size",
            "line-height",
            "font-family",
            "font-size-adjust",
            "font-kerning",
            "font-variant-ligatures",
            "font-variant-numeric",
            "font-variant-east-asian",
            "font-variant-position",
            "font-optical-sizing",
            "font-feature-settings",
            "font-variation-settings",
        ],
        "font-variant" => &[
            "font-variant-ligatures",
            "font-variant-caps",
            "font-variant-alternates",
            "font-variant-numeric",
            "font-variant-east-asian",
            "font-variant-position",
            "font-variant-emoji",
        ],
        "font-synthesis" => &[
            "font-synthesis-weight",
            "font-synthesis-style",
            "font-synthesis-small-caps",
            "font-synthesis-position",
        ],
        "transition" => &[
            "transition-property",
            "transition-duration",
            "transition-timing-function",
            "transition-delay",
            "transition-behavior",
        ],
        "animation" => &[
            "animation-name",
            "animation-duration",
            "animation-timing-function",
            "animation-delay",
            "animation-iteration-count",
            "animation-direction",
            "animation-fill-mode",
            "animation-play-state",
            "animation-timeline",
            "animation-range-start",
            "animation-range-end",
        ],
        "animation-range" => &["animation-range-start", "animation-range-end"],
        "scroll-timeline" => &["scroll-timeline-name", "scroll-timeline-axis"],
        "view-timeline" => &["view-timeline-name", "view-timeline-axis", "view-timeline-inset"],
        "timeline-trigger" => &[
            "timeline-trigger-name",
            "timeline-trigger-source",
            "timeline-trigger-activation-range-start",
            "timeline-trigger-activation-range-end",
            "timeline-trigger-active-range-start",
            "timeline-trigger-active-range-end",
        ],
        "timeline-trigger-activation-range" => {
            &["timeline-trigger-activation-range-start", "timeline-trigger-activation-range-end"]
        }
        "timeline-trigger-active-range" => &["timeline-trigger-active-range-start", "timeline-trigger-active-range-end"],
        "interest-delay" => &["interest-delay-start", "interest-delay-end"],
        "flex" => &["flex-grow", "flex-shrink", "flex-basis"],
        "flex-flow" => &["flex-direction", "flex-wrap"],
        "gap" => &["row-gap", "column-gap"],
        "overflow" => &["overflow-x", "overflow-y"],
        "overscroll-behavior" => &["overscroll-behavior-x", "overscroll-behavior-y"],
        "contain-intrinsic-size" => &["contain-intrinsic-width", "contain-intrinsic-height"],
        "position-try" => &["position-try-order", "position-try-fallbacks"],
        "offset" => &["offset-position", "offset-path", "offset-distance", "offset-rotate", "offset-anchor"],
        "place-items" => &["align-items", "justify-items"],
        "place-content" => &["align-content", "justify-content"],
        "place-self" => &["align-self", "justify-self"],
        "text-decoration" => &[
            "text-decoration-line",
            "text-decoration-style",
            "text-decoration-color",
            "text-decoration-thickness",
        ],
        "text-emphasis" => &["text-emphasis-style", "text-emphasis-color"],
        "text-box" => &["text-box-trim", "text-box-edge"],
        // only ever `-webkit-text-stroke`
        "text-stroke" => &["text-stroke-width", "text-stroke-color"],
        "caret" => &["caret-color", "caret-animation", "caret-shape"],
        "marker" => &["marker-start", "marker-mid", "marker-end"],
        // CSS Text 4 lists `white-space-trim` too, which no browser has yet (Chrome 159 expands
        // `white-space` into the first two): `white-space` after `text-wrap` sets
        // `text-wrap-mode` again.
        "white-space" => &["white-space-collapse", "text-wrap-mode", "white-space-trim"],
        "text-wrap" => &["text-wrap-mode", "text-wrap-style"],
        "grid-template" => &[
            "grid-template-rows",
            "grid-template-columns",
            "grid-template-areas",
        ],
        "grid" => &[
            "grid-template-rows",
            "grid-template-columns",
            "grid-template-areas",
            "grid-auto-rows",
            "grid-auto-columns",
            "grid-auto-flow",
        ],
        "grid-area" => &[
            "grid-row-start",
            "grid-column-start",
            "grid-row-end",
            "grid-column-end",
        ],
        "grid-row" => &["grid-row-start", "grid-row-end"],
        "grid-column" => &["grid-column-start", "grid-column-end"],
        "list-style" => &["list-style-type", "list-style-position", "list-style-image"],
        "columns" => &["column-width", "column-count", "column-height", "column-wrap"],
        "column-rule" => &[
            "column-rule-width",
            "column-rule-style",
            "column-rule-color",
        ],
        "row-rule" => &["row-rule-width", "row-rule-style", "row-rule-color"],
        "rule" => &[
            "column-rule-width",
            "column-rule-style",
            "column-rule-color",
            "row-rule-width",
            "row-rule-style",
            "row-rule-color",
        ],
        "rule-width" => &["column-rule-width", "row-rule-width"],
        "rule-style" => &["column-rule-style", "row-rule-style"],
        "rule-color" => &["column-rule-color", "row-rule-color"],
        "rule-break" => &["column-rule-break", "row-rule-break"],
        // CSS Masking has `mask` reset `mask-border`, which Chrome doesn't have
        "mask" => &[
            "mask-image",
            "mask-mode",
            "mask-repeat",
            "mask-position-x",
            "mask-position-y",
            "mask-clip",
            "mask-origin",
            "mask-size",
            "mask-composite",
            "mask-border-source",
            "mask-border-slice",
            "mask-border-width",
            "mask-border-outset",
            "mask-border-repeat",
            "mask-border-mode",
        ],
        "mask-position" => &["mask-position-x", "mask-position-y"],
        "mask-border" => &[
            "mask-border-source",
            "mask-border-slice",
            "mask-border-width",
            "mask-border-outset",
            "mask-border-repeat",
            "mask-border-mode",
        ],
        "corner-shape" => &[
            "corner-top-left-shape",
            "corner-top-right-shape",
            "corner-bottom-right-shape",
            "corner-bottom-left-shape",
        ],
        "corner-top-shape" => &["corner-top-left-shape", "corner-top-right-shape"],
        "corner-right-shape" => &["corner-top-right-shape", "corner-bottom-right-shape"],
        "corner-bottom-shape" => &["corner-bottom-left-shape", "corner-bottom-right-shape"],
        "corner-left-shape" => &["corner-top-left-shape", "corner-bottom-left-shape"],
        "corner-block-start-shape" => &["corner-start-start-shape", "corner-start-end-shape"],
        "corner-block-end-shape" => &["corner-end-start-shape", "corner-end-end-shape"],
        "corner-inline-start-shape" => &["corner-start-start-shape", "corner-end-start-shape"],
        "corner-inline-end-shape" => &["corner-start-end-shape", "corner-end-end-shape"],
        "container" => &["container-name", "container-type"],
        "inset-block" => &["inset-block-start", "inset-block-end"],
        "inset-inline" => &["inset-inline-start", "inset-inline-end"],
        "margin-block" => &["margin-block-start", "margin-block-end"],
        "margin-inline" => &["margin-inline-start", "margin-inline-end"],
        "padding-block" => &["padding-block-start", "padding-block-end"],
        "padding-inline" => &["padding-inline-start", "padding-inline-end"],
        "border-block" => &[
            "border-block-start-width",
            "border-block-start-style",
            "border-block-start-color",
            "border-block-end-width",
            "border-block-end-style",
            "border-block-end-color",
        ],
        "border-block-start" => &[
            "border-block-start-width",
            "border-block-start-style",
            "border-block-start-color",
        ],
        "border-block-end" => &[
            "border-block-end-width",
            "border-block-end-style",
            "border-block-end-color",
        ],
        "border-block-width" => &["border-block-start-width", "border-block-end-width"],
        "border-block-style" => &["border-block-start-style", "border-block-end-style"],
        "border-block-color" => &["border-block-start-color", "border-block-end-color"],
        "border-inline" => &[
            "border-inline-start-width",
            "border-inline-start-style",
            "border-inline-start-color",
            "border-inline-end-width",
            "border-inline-end-style",
            "border-inline-end-color",
        ],
        "border-inline-start" => &[
            "border-inline-start-width",
            "border-inline-start-style",
            "border-inline-start-color",
        ],
        "border-inline-end" => &[
            "border-inline-end-width",
            "border-inline-end-style",
            "border-inline-end-color",
        ],
        "border-inline-width" => &["border-inline-start-width", "border-inline-end-width"],
        "border-inline-style" => &["border-inline-start-style", "border-inline-end-style"],
        "border-inline-color" => &["border-inline-start-color", "border-inline-end-color"],
        "scroll-margin-block" => &["scroll-margin-block-start", "scroll-margin-block-end"],
        "scroll-margin-inline" => &["scroll-margin-inline-start", "scroll-margin-inline-end"],
        "scroll-padding-block" => &["scroll-padding-block-start", "scroll-padding-block-end"],
        "scroll-padding-inline" => &["scroll-padding-inline-start", "scroll-padding-inline-end"],
        _ => return None,
    };
    Some(list)
}

/// True when declaring `later` after `earlier` in one block leaves nothing of
/// `earlier` in effect: every longhand `earlier` sets, `later` sets again. An old name and the
/// current one never do, though a browser takes them for one: an author writes both
/// (`-webkit-mask`, then `mask`) for the browsers that know only the first.
pub fn covers(later: &str, earlier: &str) -> bool {
    let (l, e) = (later.trim(), earlier.trim());
    if l.eq_ignore_ascii_case(e) {
        return true;
    }
    if l.eq_ignore_ascii_case("all") {
        return !e.starts_with("--");
    }
    // A longhand (anything `longhands` doesn't expand) covers only itself.
    let Some(lh) = expand(l) else { return false };
    match expand(e) {
        Some(eh) => eh.iter().all(|x| lh.contains(x)),
        None => lh.iter().any(|x| x.eq_ignore_ascii_case(e)),
    }
}

/// How many longhands a property sets: a production layer writes wider
/// declarations first, so a block's `border: …; border-color: …` keeps its
/// meaning when the two become separate atoms.
pub fn breadth(prop: &str) -> usize {
    let p = prop.trim();
    if p.eq_ignore_ascii_case("all") {
        return usize::MAX;
    }
    if p.starts_with("--") {
        return 1;
    }
    let lower;
    let p = if p.bytes().any(|b| b.is_ascii_uppercase()) {
        lower = p.to_ascii_lowercase();
        &lower
    } else {
        p
    };
    shorthand(current_name(p)).map_or(1, <[&str]>::len)
}

/// The declarations of one block that are still in effect: a declaration is
/// dropped when a later one in the same block sets every longhand it sets (and
/// isn't weaker: a normal declaration can't override an `!important` one).
/// The dev build keeps such a declaration and the cascade ignores it there; a
/// production atom would instead compete with its replacement on its own.
pub fn live_declarations<'p, 'a>(props: &'p [crate::ast::Property<'a>]) -> Vec<&'p crate::ast::Property<'a>> {
    props
        .iter()
        .enumerate()
        .filter(|(i, p)| {
            !props[i + 1..]
                .iter()
                .any(|q| (q.important || !p.important) && covers(q.key, p.key))
        })
        .map(|(_, p)| p)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specificity_of_what_ccss_writes() {
        assert_eq!(specificity(".a"), (0, 1, 0));
        assert_eq!(specificity(".a:hover"), (0, 2, 0));
        assert_eq!(specificity(".a.b:hover"), (0, 3, 0));
        assert_eq!(specificity(".a[data-x=\"a.b]\"]"), (0, 2, 0));
        assert_eq!(specificity(".a::before"), (0, 1, 1));
        assert_eq!(specificity(".a:before"), (0, 1, 1));
        assert_eq!(specificity(".a svg"), (0, 1, 1));
        assert_eq!(specificity(".a > *"), (0, 1, 0));
        assert_eq!(specificity(".a:not(.b, .c .d)"), (0, 3, 0));
        assert_eq!(specificity(".a:where(.b .c)"), (0, 1, 0));
        assert_eq!(specificity(".a:is(#x, .b)"), (1, 1, 0));
        assert_eq!(specificity("html"), (0, 0, 1));
        assert_eq!(specificity(":root"), (0, 1, 0));
        assert_eq!(specificity(".a:nth-child(2n of .b)"), (0, 3, 0));
        assert_eq!(specificity(".a, .b.c"), (0, 2, 0));
        assert_eq!(specificity(".a\\:b"), (0, 1, 0));
    }

    #[test]
    fn a_comment_in_a_selector_adds_no_specificity() {
        assert_eq!(specificity(".a::after /* .s.t */"), (0, 1, 1));
        assert_eq!(specificity("/* why */ .a/* #x */.b"), (0, 2, 0));
        assert_eq!(specificity(".a /* , #x */, .b /* .c */ .d"), (0, 2, 0));
        assert_eq!(specificity(".a:is(.b /* ) .c.d */, i)"), (0, 2, 0));
        assert_eq!(specificity(".a:nth-child(2n /* .c */ of .b)"), (0, 3, 0));
        // in a string, it's text
        assert_eq!(specificity(".a[title=\"/*\"] .b"), (0, 3, 0));
    }

    #[test]
    fn keys_order_by_specificity_then_tier_rank_role_position() {
        let own = LayerKey::component(".a", 0, Role::Own, 0);
        let own_deeper = LayerKey::component(".a", 1, Role::Own, 0);
        let variant = LayerKey::component(".a", 0, Role::Variant(0), 0);
        let hover = LayerKey::component(".a:hover", 0, Role::Own, 0);
        let top = LayerKey::top_level(".a");
        let after = LayerKey::component(".a", 0, Role::After, 0);
        assert!(own < variant && variant < after && after < own_deeper && own_deeper < top && top < hover);
    }

    #[test]
    fn statement_declares_lower_siblings_first() {
        let k = LayerKey::component(".a.b:hover", 1, Role::Variant(2), 1);
        assert_eq!(k.name(), "ccss.c3.t0.k.r1.v.g2.i1");
        let s = statement([&k]);
        assert_eq!(
            s,
            "@layer base,ccss.c0,ccss.c1,ccss.c2,ccss.c3.t0.k.r0,ccss.c3.t0.k.r1.o,\
             ccss.c3.t0.k.r1.v.g0,ccss.c3.t0.k.r1.v.g1,ccss.c3.t0.k.r1.v.g2.i0,ccss.c3.t0.k.r1.v.g2.i1;\n"
        );
        let top = LayerKey::top_level(".a");
        assert_eq!(statement([&top]), "@layer base,ccss.c0,ccss.c1.t0.k,ccss.c1.t0.z;\n");
        assert_eq!(statement(std::iter::empty()), "");
        // A shorthand atom: its width sublayer, narrower tiers declared first.
        let wide = LayerKey::component(".a", 0, Role::Own, 0).for_property("border-color");
        assert_eq!(wide.name(), "ccss.c1.t0.k.r0.o.i0.w1");
        assert_eq!(statement([&wide]), "@layer base,ccss.c0,ccss.c1.t0.k.r0.o.i0.w0,ccss.c1.t0.k.r0.o.i0.w1;\n");
        let narrow = LayerKey::component(".a", 0, Role::Own, 0).for_property("color");
        assert!(wide < narrow && narrow.name() == "ccss.c1.t0.k.r0.o.i0");
        assert!(LayerKey::component(".a", 0, Role::Own, 0).for_property("border") < wide);
    }

    #[test]
    fn an_app_layer_name_is_checked() {
        assert!(check_app_layer("base", Some("qI")).is_ok());
        assert!(check_app_layer("app.reset", None).is_ok());
        assert!(check_app_layer("ccss", None).is_err());
        assert!(check_app_layer("ccss.base", None).is_err());
        assert!(check_app_layer("qI", Some("qI")).is_err());
        assert!(check_app_layer("1x", None).is_err());
        assert!(check_app_layer("a,b", None).is_err());
        assert!(check_app_layer("", None).is_err());
    }

    #[test]
    fn split_rules_of_a_media_body() {
        let body = "{\n  /* note */ .a.a { padding: 0; > * { margin: 0; } }\n  .b { content: \"}\"; }\n  \
                    .c { /* a } in a comment */ margin: 0; }\n}";
        let rules = split_rules(body);
        assert_eq!(rules.len(), 3);
        assert_eq!(rules[0].0, ".a.a");
        assert_eq!(rules[0].1, ".a.a { padding: 0; > * { margin: 0; } }");
        assert_eq!(rules[1].0, ".b");
        assert_eq!(rules[2].1, ".c { /* a } in a comment */ margin: 0; }");
    }

    /// The shorthands `longhands` expands, which [`shorthand`]'s `match` can't list.
    const SHORTHANDS: &[&str] = &[
        "margin",
        "padding",
        "inset",
        "scroll-margin",
        "scroll-padding",
        "border",
        "border-width",
        "border-style",
        "border-color",
        "border-top",
        "border-right",
        "border-bottom",
        "border-left",
        "border-radius",
        "border-image",
        "outline",
        "background",
        "background-position",
        "font",
        "transition",
        "animation",
        "flex",
        "flex-flow",
        "gap",
        "overflow",
        "place-items",
        "place-content",
        "place-self",
        "text-decoration",
        "white-space",
        "text-wrap",
        "grid-template",
        "grid",
        "grid-area",
        "grid-row",
        "grid-column",
        "list-style",
        "columns",
        "column-rule",
        "mask",
        "container",
        "inset-block",
        "inset-inline",
        "margin-block",
        "margin-inline",
        "padding-block",
        "padding-inline",
    ];

    #[test]
    fn every_listed_shorthand_expands() {
        for s in SHORTHANDS {
            assert!(longhands(s).len() > 1, "{s}");
            assert_eq!(longhands(&s.to_ascii_uppercase()), longhands(s), "{s}");
            assert_eq!(breadth(s), longhands(s).len(), "{s}");
        }
        assert_eq!(longhands(" Color "), ["color"]);
        assert_eq!(longhands("--My-Var"), ["--my-var"]);
        assert_eq!(breadth("--x"), 1);
        assert!(covers("BORDER", "border-left-color"));
        assert!(covers("border", "Border-Left-Color"));
        assert!(!covers("--a", "--b"));
    }

    #[test]
    fn an_old_name_is_the_propertys_own() {
        for (old, new) in [
            ("grid-gap", "gap"),
            ("grid-row-gap", "row-gap"),
            ("word-wrap", "overflow-wrap"),
            ("page-break-before", "break-before"),
            ("-webkit-column-break-inside", "break-inside"),
            ("font-width", "font-stretch"),
            ("-webkit-mask", "mask"),
            ("-WEBKIT-Box-Shadow", "box-shadow"),
            ("-moz-user-select", "-webkit-user-select"),
        ] {
            assert_eq!(longhands(old), longhands(new), "{old}");
            assert_eq!(breadth(old), breadth(new), "{old}");
            assert!(renamed(old, new) && renamed(new, old), "{old}");
            // both are written, for the browsers that know only the one
            assert!(!covers(new, old) && !covers(old, new), "{old}");
        }
        assert!(!renamed("gap", "gap") && !renamed("gap", "GAP") && !renamed("gap", "row-gap"));
        assert_eq!(longhands("--grid-gap"), ["--grid-gap"]);
        assert!(!renamed("--grid-gap", "gap"));
    }

    /// [`width_tier`]'s promise, on every property there is.
    #[test]
    fn a_wider_shorthand_is_in_a_lower_tier_than_what_it_covers() {
        let all = crate::css_vocab::CSS_PROPERTIES;
        for a in all.iter().filter(|p| **p != "all" && breadth(p) > 1) {
            for b in all.iter().filter(|b| *b != a && covers(a, b)) {
                assert!(width_tier(a) < width_tier(b), "{a} covers {b}");
            }
        }
    }

    /// Every property whose name is another's with words left out, `corner-top-shape` beside
    /// `corner-top-left-shape`, is a shorthand of [`shorthand`]'s or is listed here as none. A new one
    /// in `CSS_PROPERTIES` fails: see what a browser sets for it (in an element's `style`, set it to
    /// `initial` and list the `style`), and add it to the one or the other.
    #[test]
    fn a_property_named_like_a_shorthand_is_listed_or_known_not_to_be_one() {
        const NOT_SHORTHANDS: &[&str] = &[
            "box-flex",
            "clip",
            "color",
            "column-width",
            "contain",
            "content",
            "fill",
            "font-size",
            "font-style",
            "font-weight",
            "initial-letter",
            "line-height",
            "mask-mode",
            "mask-repeat",
            "page",
            "perspective",
            "position",
            "scroll-snap-type",
            "stroke",
            "text-align",
            "text-decoration-skip",
            // earlier names of `timeline-trigger-activation-range` and `-active-range`, in no browser
            "timeline-trigger-exit-range",
            "timeline-trigger-range",
            "timeline-trigger-range-end",
            "timeline-trigger-range-start",
            "transform",
        ];
        let words = |p: &'static str| p.split('-').collect::<Vec<_>>();
        let shortens = |a: &'static str, b: &'static str| {
            let (a, b) = (words(a), words(b));
            let mut rest = b.iter();
            a.len() < b.len() && a[0] == b[0] && a.iter().all(|w| rest.any(|x| x == w))
        };
        let all = crate::css_vocab::CSS_PROPERTIES;
        let named_so: Vec<&str> = all.iter().filter(|a| all.iter().any(|b| shortens(a, b))).copied().collect();
        let unknown: Vec<&&str> = named_so.iter().filter(|p| breadth(p) == 1 && !NOT_SHORTHANDS.contains(p)).collect();
        assert!(unknown.is_empty(), "a shorthand, or not? {unknown:?}");
        for p in NOT_SHORTHANDS {
            assert!(named_so.contains(p) && breadth(p) == 1, "{p} needn't be listed");
        }
    }

    #[test]
    fn coverage() {
        assert!(covers("border", "border-left-color"));
        assert!(covers("border-color", "border-top-color"));
        assert!(!covers("border-color", "border"));
        assert!(covers("color", "color"));
        assert!(!covers("border-top", "border-color"));
        assert!(covers("all", "color"));
        assert!(breadth("border") > breadth("border-color"));
        assert!(breadth("border-color") > breadth("border-left-color"));
    }
}
