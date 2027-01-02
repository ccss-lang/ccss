//! Position- and value-aware project index backing the language server's
//! navigation (go-to-definition), introspection (hover), value-enriched
//! completion, and reference diagnostics.
//!
//! It is built per file (cached in [`crate::incremental::IncrementalProject`], refreshed
//! on parse like the symbol inventory) and queried two ways:
//!
//!   * `symbol_at(file, offset)` — what is the cursor on? (hover, definition)
//!   * project lookups by name — where is X defined / what is X's value /
//!     is X declared anywhere? (completion detail, diagnostics, jump targets)
//!
//! Spans are recovered by pointer arithmetic: every `&str` the parser keeps
//! (selectors, property keys/values, `@compose` tokens, `@inject` props) is a
//! subslice of the file source, so its place there is its byte range, found
//! without reading the source again.

use crate::ast::{AstNode, MediaQuery, NestedCssRule, PseudoSelectorBlock, Span, VariantsBlock};
use crate::CCSSDocument;
use std::collections::HashSet;

/// Byte range of a `&str` field within its owning file source. The slice must be
/// a subslice of `src` (always true for AST string fields).
pub(crate) fn slice_span(src: &str, slice: &str) -> Span {
    let base = src.as_ptr() as usize;
    let p = slice.as_ptr() as usize;
    debug_assert!(p >= base && p + slice.len() <= base + src.len(), "slice not within src");
    let start = p.saturating_sub(base);
    Span { start, end: start + slice.len() }
}

/// The class name a component selector introduces: first comma alternative, with
/// any leading `.`/`#` trimmed. Returns a subslice of `selector` (hence of the
/// source), so `slice_span` pinpoints the name itself.
fn class_name(selector: &str) -> &str {
    selector.split(',').next().unwrap_or(selector).trim().trim_start_matches(['.', '#'])
}

/// What a definition introduces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefKind {
    /// A top-level component class (importable `*Styles` resolver).
    Component,
    /// A theme variant, e.g. `cobalt-dark` under the `palette` axis.
    Variant { axis: String },
}

/// A definition site within one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Def {
    pub name: String,
    pub kind: DefKind,
    /// The name token itself — the jump target / hover anchor.
    pub name_span: Span,
    /// The whole block, for source-preview hovers.
    pub body_span: Span,
}

/// What a reference uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefKind {
    /// A token inside `@compose { … }` — names a component.
    Compose,
    /// A property name inside `@inject { … }` — mints a scoped theme var.
    InjectProp,
    /// A `var(--x)` usage — names a custom property.
    VarUse,
}

/// A reference site within one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ref {
    pub name: String,
    pub kind: RefKind,
    pub span: Span,
}

/// Where a custom property is declared, and to what value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VarSource {
    /// Inside an `@<axis>[<variant>]` theme block.
    Theme { axis: String, variant: String },
    /// Inside a bare `@constants` block.
    Tokens,
    /// Inside an axis-scoped `@constants[<axis>]` block.
    Constants { axis: String },
    /// Inside a top-level `:root { … }` rule.
    Root,
    /// Inside some other top-level selector rule.
    Selector(String),
    /// In a reference sheet ([`crate::references`]): the sheet, as `ccss.json` names it, and the
    /// preludes of the blocks the declaration is in, outermost first (`@theme default`).
    Reference { sheet: String, block: String },
}

/// One declaration of a custom property: its value and where it sits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VarDecl {
    pub name: String,
    pub source: VarSource,
    pub value: String,
    /// Span of the property *name* (`--x`) — the jump/hover anchor.
    pub name_span: Span,
}

/// Everything the index knows about one file. Spans are byte offsets into that
/// file's source.
#[derive(Debug, Clone, Default)]
pub struct FileIndex {
    pub defs: Vec<Def>,
    pub refs: Vec<Ref>,
    pub var_decls: Vec<VarDecl>,
    /// The name of every custom property *declared* in this file: what the
    /// undeclared-var diagnostic checks against, project-wide.
    pub declared: HashSet<String>,
}

/// What the cursor is sitting on (the result of `symbol_at`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SymbolAt {
    /// A `@compose` token / referenced component name.
    ComponentRef(String),
    /// A component definition's own name.
    ComponentDef(String),
    /// A `var(--x)` usage.
    VarUse(String),
    /// A custom-property declaration's own name.
    VarDecl(String),
    /// An `@inject` property name. The variable it mints depends on where its block is; the
    /// lowering says ([`crate::lower::InjectedToken::block`]).
    InjectProp(String),
    /// A theme variant name in `@<axis>[<variant>]`.
    Variant { axis: String, name: String },
}

impl FileIndex {
    /// Resolve the cursor (byte `offset`) to the most specific symbol whose span
    /// contains it. References and var declarations are checked before component
    /// definitions so that, e.g., a `@compose` token inside a component body wins
    /// over the enclosing component's (much larger) body span.
    pub fn symbol_at(&self, offset: usize) -> Option<SymbolAt> {
        for r in &self.refs {
            if contains(r.span, offset) {
                return Some(match r.kind {
                    RefKind::Compose => SymbolAt::ComponentRef(r.name.clone()),
                    RefKind::VarUse => SymbolAt::VarUse(r.name.clone()),
                    RefKind::InjectProp => SymbolAt::InjectProp(r.name.clone()),
                });
            }
        }
        for v in &self.var_decls {
            if contains(v.name_span, offset) {
                return Some(SymbolAt::VarDecl(v.name.clone()));
            }
        }
        for d in &self.defs {
            if contains(d.name_span, offset) {
                return Some(match &d.kind {
                    DefKind::Component => SymbolAt::ComponentDef(d.name.clone()),
                    DefKind::Variant { axis } => {
                        SymbolAt::Variant { axis: axis.clone(), name: d.name.clone() }
                    }
                });
            }
        }
        None
    }
}

fn contains(span: Span, offset: usize) -> bool {
    offset >= span.start && offset < span.end
}

/// Build the per-file index from parsed source.
pub fn build(src: &str, doc: &CCSSDocument<'_>) -> FileIndex {
    let mut idx = FileIndex::default();

    // Components + their @compose / @inject references.
    for rs in &doc.rulesets {
        let name = class_name(rs.selector);
        idx.defs.push(Def {
            name: name.to_string(),
            kind: DefKind::Component,
            name_span: slice_span(src, name),
            body_span: rs.span,
        });
        for node in &rs.nodes {
            walk_node(src, node, &mut idx.refs);
        }
    }

    // Theme variants (defs) + every theme var declaration (value index).
    for tb in &doc.themes {
        idx.defs.push(Def {
            name: tb.variant.to_string(),
            kind: DefKind::Variant { axis: tb.axis.to_string() },
            name_span: slice_span(src, tb.variant),
            body_span: tb.span,
        });
        for p in &tb.properties {
            if p.key.starts_with("--") {
                idx.var_decls.push(VarDecl {
                    name: p.key.to_string(),
                    source: VarSource::Theme {
                        axis: tb.axis.to_string(),
                        variant: tb.variant.to_string(),
                    },
                    value: p.value.to_string(),
                    name_span: slice_span(src, p.key),
                });
            }
        }
    }

    // Bare @constants declarations.
    for tk in &doc.tokens {
        for p in &tk.properties {
            if p.key.starts_with("--") {
                idx.var_decls.push(VarDecl {
                    name: p.key.to_string(),
                    source: VarSource::Tokens,
                    value: p.value.to_string(),
                    name_span: slice_span(src, p.key),
                });
            }
        }
    }

    // Axis-scoped @constants[axis] declarations.
    for cb in &doc.constants {
        for p in &cb.properties {
            if p.key.starts_with("--") {
                idx.var_decls.push(VarDecl {
                    name: p.key.to_string(),
                    source: VarSource::Constants { axis: cb.axis.to_string() },
                    value: p.value.to_string(),
                    name_span: slice_span(src, p.key),
                });
            }
        }
    }

    // Top-level CSS rules (`:root { … }` and other selectors).
    for cr in &doc.css_rules {
        let sel = cr.selector.trim();
        let source = if sel == ":root" || sel.contains(":root") {
            VarSource::Root
        } else {
            VarSource::Selector(sel.to_string())
        };
        for p in &cr.properties {
            if p.key.starts_with("--") {
                idx.var_decls.push(VarDecl {
                    name: p.key.to_string(),
                    source: source.clone(),
                    value: p.value.to_string(),
                    name_span: slice_span(src, p.key),
                });
            }
        }
    }

    // var() usages + the project-wide declared set (both lexical, whole-source, so
    // they cover values nested arbitrarily deep).
    scan_custom_props(src, &mut idx);

    idx
}

/// Classify every `--ident` in `src` outside its comments, strings and URLs, where CSS reads no
/// name ([`crate::checks::unread`]): one followed by `:` is a declaration, into `declared`, as is
/// one an `@property` rule registers (each name of its prelude, `@property --a, --b { … }`); one
/// that's a `var()`'s first argument is a use, a `VarUse` ref with its exact span. Any other is a
/// name that isn't a custom property's use (`anchor-name: --tip`).
fn scan_custom_props(src: &str, idx: &mut FileIndex) {
    let FileIndex { declared, refs, .. } = idx;
    scan(src, &crate::checks::unread(src), |span, declares| {
        if declares {
            declared.insert(src[span.start..span.end].to_string());
        } else {
            refs.extend(var_use(src, span));
        }
    });
}

/// The `var()` use the name at `span` of `src` is, if it's one.
fn var_use(src: &str, span: Span) -> Option<Ref> {
    let name = &src[span.start..span.end];
    in_var(src, span.start).then(|| Ref { name: name.to_string(), kind: RefKind::VarUse, span })
}

/// The custom properties a CSS sheet declares, read as [`scan_custom_props`] reads a `.ccss`
/// file's: what a reference sheet declares ([`crate::references`]). A `//` that starts a
/// statement, after a `;`, `{` or `}`, is a comment to ccss and an invalid declaration to CSS,
/// which drops it, so the names after it on its line are declared in neither.
pub fn declarations(src: &str) -> HashSet<String> {
    let mut declared = HashSet::new();
    scan(src, &crate::checks::unread(src), |span, declares| {
        if declares {
            declared.insert(src[span.start..span.end].to_string());
        }
    });
    declared
}

/// Each custom property the CSS sheet `src` declares, in order, with its value and the blocks it's
/// in, for the editor to show: the names [`declarations`] reads. `sheet` is what `ccss.json` calls
/// the sheet. A name an `@property` rule registers has the rule's initial value, or an empty one
/// where the rule gives none.
pub fn sheet_declarations(src: &str, sheet: &str) -> Vec<VarDecl> {
    let unread = crate::checks::unread(src);
    let mut unread = unread.iter().peekable();
    let b = src.as_bytes();
    let mut out: Vec<VarDecl> = Vec::new();
    // The prelude of each open block, outermost first, and where the names of the last
    // `@property` rule opened start in `out`.
    let mut blocks: Vec<&str> = Vec::new();
    let mut registered = 0;
    // Where the statement being read starts, once it has, and how many brackets it has open.
    let mut start: Option<usize> = None;
    let mut depth = 0usize;
    let mut i = 0;
    while i <= b.len() {
        while unread.next_if(|span| span.end <= i).is_some() {}
        if let Some(span) = unread.peek().filter(|span| span.start <= i) {
            // A string can start a statement; a comment can't.
            if b[span.start] != b'/' {
                start.get_or_insert(i);
            }
            i = span.end;
            continue;
        }
        // The end of the file ends the last statement, as a `;` does.
        let c = b.get(i).copied().unwrap_or(b';');
        match c {
            b'{' if depth == 0 && start.is_none_or(|s| custom_declaration(&src[s..i]).is_none()) => {
                let prelude = start.take().map_or("", |s| src[s..i].trim_end());
                blocks.push(prelude);
                if is_at_property(prelude, 0) {
                    registered = out.len();
                    register(src, prelude, "", sheet, &mut out);
                }
            }
            b';' | b'}' if depth == 0 || i == b.len() => {
                let statement = start.take().map_or("", |s| &src[s..i]);
                if let Some((name, value)) = custom_declaration(statement) {
                    let block = blocks.iter().flat_map(|b| b.split_whitespace());
                    out.push(VarDecl {
                        name: name.to_string(),
                        source: VarSource::Reference {
                            sheet: sheet.to_string(),
                            block: block.collect::<Vec<_>>().join(" "),
                        },
                        value: value.to_string(),
                        name_span: slice_span(src, name),
                    });
                } else if is_at_property(statement, 0) {
                    let (names, value) = statement.split_once(':').unwrap_or((statement, ""));
                    register(src, names, value.trim(), sheet, &mut out);
                } else if blocks.last().is_some_and(|block| is_at_property(block, 0))
                    && let Some((property, value)) = statement.split_once(':')
                    && property.trim_end().eq_ignore_ascii_case("initial-value")
                {
                    out[registered..].iter_mut().for_each(|d| d.value = value.trim().to_string());
                }
                if c == b'}' {
                    blocks.pop();
                }
            }
            b'(' | b'[' | b'{' => {
                start.get_or_insert(i);
                depth += 1;
            }
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b'\\' => {
                // What it escapes is a character of a name or a value.
                start.get_or_insert(i);
                i += 1;
            }
            c if c.is_ascii_whitespace() => {}
            _ => {
                start.get_or_insert(i);
            }
        }
        i += 1;
    }
    out
}

/// The name and value of `statement` where it declares a custom property.
fn custom_declaration(statement: &str) -> Option<(&str, &str)> {
    let (name, value) = statement.split_once(':')?;
    let name = name.trim_end();
    (is_custom_property(name)).then(|| (name, value.trim()))
}

/// Add each name of an `@property` rule of `src` to `out`, with the value `value`. `prelude` is the
/// rule's text from its keyword to its block or its `:` (`@property --a, --b`).
fn register(src: &str, prelude: &str, value: &str, sheet: &str, out: &mut Vec<VarDecl>) {
    for name in prelude["@property".len()..].split(',') {
        // A statement's type follows its name: `--x <length>`.
        let Some(name) = name.split_whitespace().next().filter(|name| is_custom_property(name))
        else {
            continue;
        };
        out.push(VarDecl {
            name: name.to_string(),
            source: VarSource::Reference { sheet: sheet.to_string(), block: "@property".into() },
            value: value.to_string(),
            name_span: slice_span(src, name),
        });
    }
}

/// Whether `name` is a custom property's name, as [`scan`] reads one.
fn is_custom_property(name: &str) -> bool {
    let rest = name.strip_prefix("--").map(str::as_bytes);
    rest.is_some_and(|rest| {
        rest.first().is_some_and(|&c| is_ident_start(c)) && rest.iter().all(|&c| is_ident_byte(c))
    })
}

/// Each custom property `src` names outside its comments, strings and URLs, in order, and whether
/// it's declared there, read as [`scan_custom_props`] reads them.
pub(crate) fn custom_properties(src: &str) -> Vec<(Span, bool)> {
    let mut named = Vec::new();
    scan(src, &crate::checks::unread(src), |span, declares| named.push((span, declares)));
    named
}

/// Each `var()` use in `src`, in order, read as [`scan_custom_props`] reads them: from the text
/// alone, so also in a text that doesn't parse.
pub fn var_uses(src: &str) -> Vec<Ref> {
    let mut uses = Vec::new();
    scan(src, &crate::checks::unread(src), |span, declares| {
        if !declares {
            uses.extend(var_use(src, span));
        }
    });
    uses
}

/// Each place `src` names the custom property `name`, in order, and whether it declares it there,
/// read from the text alone. Besides a declaration, an `@property` rule and a `var()`, CSS names one
/// in `inherit()` and `style()`, and in the value of `transition`, `transition-property` or
/// `will-change`; a custom property's value can end up in one of those. A Tailwind class names one in
/// parentheses (`bg-(--accent)`). Any other `--name` is another kind of name (`anchor-name: --tip`).
pub fn property_names(src: &str, name: &str) -> Vec<(Span, bool)> {
    let unread = crate::checks::unread(src);
    let mut out = Vec::new();
    scan(src, &unread, |span, declares| {
        if &src[span.start..span.end] != name {
            return;
        }
        let (property, functions) = around(src, &unread, span.start);
        let is_in = |function: &str| functions.iter().any(|f| f.eq_ignore_ascii_case(function));
        // `style(--x: 1)` asks for a value.
        let declares = declares && !is_in("style");
        let property = property.to_ascii_lowercase();
        let named = matches!(
            property.trim_start_matches("-webkit-"),
            "transition" | "transition-property" | "will-change"
        );
        if declares
            || in_var(src, span.start)
            || is_in("style")
            || is_in("inherit")
            || functions.iter().any(|f| f.ends_with('-'))
            || named
            || property.starts_with("--")
        {
            out.push((span, declares));
        }
    });
    out
}

/// The property whose value byte `at` of `src` is in (empty where it's in none), and the functions
/// it's an argument of, innermost first: read back from it to its statement's start, past `unread`.
fn around<'s>(src: &'s str, unread: &[std::ops::Range<usize>], at: usize) -> (&'s str, Vec<&'s str>) {
    let before = |end: usize| {
        let text = src[..end].trim_end();
        let start = text.bytes().rposition(|c| !is_ident_byte(c)).map_or(0, |n| n + 1);
        &text[start..]
    };
    let (mut property, mut functions) = ("", Vec::new());
    let mut closed = 0usize;
    let mut i = at;
    while i > 0 {
        let past = unread[..unread.partition_point(|span| span.start < i)].last();
        if let Some(span) = past.filter(|span| span.end >= i) {
            i = span.start;
            continue;
        }
        i -= 1;
        match src.as_bytes()[i] {
            b';' | b'{' | b'}' => break,
            b')' => closed += 1,
            b'(' if closed > 0 => closed -= 1,
            b'(' => functions.push(before(i)),
            // The first of the statement is the last read.
            b':' if closed == 0 => property = before(i),
            _ => {}
        }
    }
    (property, functions)
}

/// Each place a selector of `src` names the class `name` (`.card:hover > .title` names `title`), in
/// order, read from the text alone.
pub fn class_names(src: &str, name: &str) -> Vec<Span> {
    let b = src.as_bytes();
    let unread = crate::checks::unread(src);
    let mut unread = unread.iter().peekable();
    // Those of the statement being read, a selector if a `{` ends it and it isn't an at-rule's
    // prelude (`@layer base.reset {`), and its first character.
    let (mut out, mut named, mut first) = (Vec::new(), Vec::new(), None);
    let mut i = 0;
    while i < b.len() {
        while unread.next_if(|span| span.end <= i).is_some() {}
        if let Some(span) = unread.peek().filter(|span| span.start <= i) {
            i = span.end;
            continue;
        }
        let c = b[i];
        i += 1;
        match c {
            b'{' | b'}' | b';' => {
                if c == b'{' && first != Some(b'@') {
                    out.append(&mut named);
                }
                named.clear();
                first = None;
            }
            c if c.is_ascii_whitespace() => {}
            _ => {
                first.get_or_insert(c);
                let end = i + name.len();
                // Past the name, a character that would go on with it, an escape included.
                let goes_on = |c: &u8| is_ident_byte(*c) || *c == b'\\' || !c.is_ascii();
                if c == b'\\' {
                    i += 1;
                } else if c == b'.'
                    && b[i..].starts_with(name.as_bytes())
                    && !b.get(end).is_some_and(goes_on)
                {
                    named.push(Span { start: i, end });
                    i = end;
                }
            }
        }
    }
    out
}

/// Each place a selector of `src` names the theme variant `variant` of `axis` by the attribute that
/// turns it on (`[data-theme-palette="dark"]`), in order, read from the text alone.
pub fn variant_attributes(src: &str, axis: &str, variant: &str) -> Vec<Span> {
    let unread = crate::checks::unread(src);
    let attribute = format!("data-theme-{axis}");
    let mut out = Vec::new();
    for (at, _) in src.match_indices(&attribute) {
        if unread.iter().any(|span| span.contains(&at)) {
            continue;
        }
        let Some(value) = src[at + attribute.len()..].trim_start().strip_prefix('=') else { continue };
        let value = value.trim_start().trim_start_matches(['"', '\'']);
        let named = value.split(|c: char| !c.is_ascii() || !is_ident_byte(c as u8)).next();
        if let Some(named) = named.filter(|named| *named == variant) {
            out.push(slice_span(src, named));
        }
    }
    out
}

/// The name byte `at` of `src` is in: the characters of one around it, if any.
pub fn name_at(src: &str, at: usize) -> &str {
    let b = src.as_bytes();
    let start = b[..at].iter().rposition(|&c| !is_ident_byte(c)).map_or(0, |n| n + 1);
    let end = b[at..].iter().position(|&c| !is_ident_byte(c)).map_or(b.len(), |n| at + n);
    &src[start..end]
}

/// [`scan_custom_props`]'s reading of `src`, outside `unread` (its comments, strings and URLs, in
/// order): each `--name`, and whether it's declared there, is given to `found`.
fn scan(src: &str, unread: &[std::ops::Range<usize>], mut found: impl FnMut(Span, bool)) {
    let b = src.as_bytes();
    let mut unread = unread.iter().peekable();
    let mut i = 0;
    while i + 2 < b.len() {
        while unread.next_if(|span| span.end <= i).is_some() {}
        if let Some(span) = unread.peek().filter(|span| span.start <= i) {
            i = span.end;
            continue;
        }
        if b[i] == b'@' && is_at_property(src, i) {
            // The prelude, to its block or its `;`: every name in it is registered. A statement's
            // initial value (`@property --x <length>: var(--y);`) is read on as any value is:
            // what it names it uses.
            let mut j = i + "@property".len();
            while j < b.len() && !matches!(b[j], b'{' | b';' | b':') {
                while unread.next_if(|span| span.end <= j).is_some() {}
                if let Some(span) = unread.peek().filter(|span| span.start <= j) {
                    j = span.end;
                    continue;
                }
                if b[j] == b'-' && b.get(j + 1) == Some(&b'-') && b.get(j + 2).is_some_and(|&c| is_ident_start(c)) {
                    let start = j;
                    j += 2;
                    while j < b.len() && is_ident_byte(b[j]) {
                        j += 1;
                    }
                    found(Span { start, end: j }, true);
                } else {
                    j += 1;
                }
            }
            i = j;
            continue;
        }
        if b[i] == b'-' && b[i + 1] == b'-' && is_ident_start(b[i + 2]) {
            let start = i;
            let mut j = i + 2;
            while j < b.len() && is_ident_byte(b[j]) {
                j += 1;
            }
            // Lookahead past inline whitespace for a `:` → declaration.
            let mut k = j;
            while k < b.len() && (b[k] == b' ' || b[k] == b'\t') {
                k += 1;
            }
            found(Span { start, end: j }, b.get(k) == Some(&b':'));
            i = j;
        } else {
            i += 1;
        }
    }
}

/// Whether `src` has the at-keyword `@property`, in any case, at byte `at`: `@property` and then
/// no more of a name.
fn is_at_property(src: &str, at: usize) -> bool {
    const KEYWORD: &str = "@property";
    src.get(at..at + KEYWORD.len()).is_some_and(|k| k.eq_ignore_ascii_case(KEYWORD))
        && !src.as_bytes().get(at + KEYWORD.len()).copied().is_some_and(is_ident_byte)
}

/// What the build and the language server say of a `var()` whose name `declared` doesn't hold:
/// that nothing declares it, the nearest name declared (`names`, sorted, so of two as near
/// the one named is always the same), if one is near ([`crate::checks::nearest`]), and how to
/// declare it. The second is that name, for a quick fix.
pub fn unknown_var<'n>(name: &str, names: &[&'n str]) -> (String, Option<&'n str>) {
    let message = format!(
        "unknown custom property `{name}`: no .ccss file or reference sheet declares it"
    );
    let how = format!(
        "with a value in `@constants {{ … }}` or a theme, or, if a script sets it, with `@property {name};`"
    );
    match crate::checks::nearest(name, names.iter().copied()) {
        Some(close) => {
            let meant = crate::diag::did_you_mean(close);
            (format!("{message}; {meant} If not, declare it {how}"), Some(close))
        }
        None => (format!("{message}. Declare it {how}"), None),
    }
}

/// Each `var()` of `src` whose name `declared` doesn't hold, at its name, with what to say of it
/// ([`unknown_var`]). `names` is `declared`, sorted.
pub fn undeclared_vars(src: &str, declared: &HashSet<String>, names: &[&str]) -> Vec<(Span, String)> {
    var_uses(src)
        .into_iter()
        .filter(|u| !declared.contains(&u.name))
        .map(|u| (u.span, unknown_var(&u.name, names).0))
        .collect()
}

/// Whether the name at byte `at` of `src` is a `var()`'s first argument: `var(` before it, with
/// whitespace allowed after the `(`, in any case.
fn in_var(src: &str, at: usize) -> bool {
    let Some(before) = src[..at].trim_end().strip_suffix('(') else { return false };
    let Some(word) = before.len().checked_sub(3).and_then(|n| before.get(n..)) else {
        return false;
    };
    let start = before.len() - 3;
    word.eq_ignore_ascii_case("var")
        && !before[..start].bytes().next_back().is_some_and(is_ident_byte)
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}
fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

// ── AST walk for @compose / @inject references (spans via pointer arithmetic) ──

fn walk_node(src: &str, node: &AstNode<'_>, refs: &mut Vec<Ref>) {
    match node {
        AstNode::ComposeBlock(c) => push_compose(src, &c.tokens, refs),
        AstNode::InjectBlock(i) => push_inject(src, &i.properties, refs),
        AstNode::PseudoSelectorBlock(b) => walk_pseudo(src, b, refs),
        AstNode::NestedRecord(nr) => {
            for n in &nr.nodes {
                walk_node(src, n, refs);
            }
        }
        AstNode::VariantsBlock(vb) => walk_variants(src, vb, refs),
        AstNode::NestedCssRule(r) => walk_nested_css(src, r, refs),
        AstNode::MediaQuery(mq) => walk_media(src, mq, refs),
        AstNode::Property(_) => {}
    }
}

/// An at-rule block: its `@compose` tokens, and its state blocks' and nested rules' refs.
fn walk_media(src: &str, mq: &MediaQuery<'_>, refs: &mut Vec<Ref>) {
    for cb in &mq.compose_blocks {
        push_compose(src, &cb.tokens, refs);
    }
    for b in &mq.pseudo_blocks {
        walk_pseudo(src, b, refs);
    }
    for r in &mq.nested_css_rules {
        walk_nested_css(src, r, refs);
    }
}

fn walk_pseudo(src: &str, b: &PseudoSelectorBlock<'_>, refs: &mut Vec<Ref>) {
    for cb in &b.compose_blocks {
        push_compose(src, &cb.tokens, refs);
    }
    for ib in &b.inject_blocks {
        push_inject(src, &ib.properties, refs);
    }
    for nr in &b.nested_records {
        for n in &nr.nodes {
            walk_node(src, n, refs);
        }
    }
}

fn walk_variants(src: &str, vb: &VariantsBlock<'_>, refs: &mut Vec<Ref>) {
    for compound in &vb.compound {
        for b in &compound.conditional_blocks {
            walk_pseudo(src, b, refs);
        }
        for r in &compound.nested_css_rules {
            walk_nested_css(src, r, refs);
        }
        for mq in &compound.media_queries {
            walk_media(src, mq, refs);
        }
    }
    for def in &vb.variants {
        for opt in &def.variants {
            for cb in &opt.compose_blocks {
                push_compose(src, &cb.tokens, refs);
            }
            for ib in &opt.inject_blocks {
                push_inject(src, &ib.properties, refs);
            }
            for cond in &opt.conditional_blocks {
                walk_pseudo(src, cond, refs);
            }
            for r in &opt.nested_css_rules {
                walk_nested_css(src, r, refs);
            }
            for mq in &opt.media_queries {
                walk_media(src, mq, refs);
            }
            for nr in &opt.nested_records {
                for n in &nr.nodes {
                    walk_node(src, n, refs);
                }
            }
        }
    }
}

fn walk_nested_css(src: &str, r: &NestedCssRule<'_>, refs: &mut Vec<Ref>) {
    for ib in &r.inject_blocks {
        push_inject(src, &ib.properties, refs);
    }
    for child in &r.children {
        walk_nested_css(src, child, refs);
    }
}

fn push_compose(src: &str, tokens: &[&str], refs: &mut Vec<Ref>) {
    for t in tokens {
        refs.push(Ref { name: t.to_string(), kind: RefKind::Compose, span: slice_span(src, t) });
    }
}

fn push_inject(src: &str, props: &[&str], refs: &mut Vec<Ref>) {
    for p in props {
        refs.push(Ref { name: p.to_string(), kind: RefKind::InjectProp, span: slice_span(src, p) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idx(src: &str) -> FileIndex {
        let doc = CCSSDocument::parse(src).expect("parse");
        build(src, &doc)
    }

    #[test]
    fn component_def_name_span_points_at_name() {
        let src = ".button { color: red; }";
        let fi = idx(src);
        let d = fi.defs.iter().find(|d| d.name == "button").unwrap();
        assert_eq!(&src[d.name_span.start..d.name_span.end], "button");
        assert_eq!(d.kind, DefKind::Component);
    }

    #[test]
    fn compose_token_is_a_ref_with_exact_span() {
        let src = ".a { @compose { focus-ring; } }";
        let fi = idx(src);
        let r = fi.refs.iter().find(|r| r.kind == RefKind::Compose).unwrap();
        assert_eq!(r.name, "focus-ring");
        assert_eq!(&src[r.span.start..r.span.end], "focus-ring");
    }

    #[test]
    fn inject_prop_is_a_ref() {
        let src = ".a { @inject { box-shadow; } }";
        let fi = idx(src);
        let r = fi.refs.iter().find(|r| r.kind == RefKind::InjectProp).unwrap();
        assert_eq!(r.name, "box-shadow");
        assert_eq!(&src[r.span.start..r.span.end], "box-shadow");
    }

    #[test]
    fn var_use_vs_declaration() {
        let src = "@palette[dark] { --button-color: var(--accent); }";
        let fi = idx(src);
        assert!(fi.declared.contains("--button-color"));
        let uses: Vec<_> = fi.refs.iter().filter(|r| r.kind == RefKind::VarUse).collect();
        assert_eq!(uses.len(), 1);
        assert_eq!(uses[0].name, "--accent");
        assert_eq!(&src[uses[0].span.start..uses[0].span.end], "--accent");
    }

    /// `marked` without its marks, and where in that each `«…»` was; a `!` before the name says it's
    /// declared there.
    fn marks(marked: &str) -> (String, Vec<(Span, bool)>) {
        let (mut src, mut found) = (String::new(), Vec::new());
        for (n, part) in marked.split(['«', '»']).enumerate() {
            let name = part.strip_prefix('!').filter(|_| n % 2 == 1);
            let start = src.len();
            src.push_str(name.unwrap_or(part));
            if n % 2 == 1 {
                found.push((Span { start, end: src.len() }, name.is_some()));
            }
        }
        (src, found)
    }

    /// Everywhere CSS reads a custom property's name, and nowhere that a `--name` is another kind of
    /// name, or text.
    #[test]
    fn a_custom_propertys_names_are_found_where_css_reads_them() {
        let (src, found) = marks(
            "@property «!--x» { syntax: '*'; }\n@property --y, «!--x»;\n\
             @palette[dark] { «!--x»: 1px; --moves: opacity 1s, «--x» 1s; --x-2: 0; }\n\
             .a {\n  «!--x» : 1px; /* --x: */\n  width: calc(var(--y, var( «--x» )) + inherit(«--x»));\n  \
             transition: opacity 1s, /* a: b; */ «--x» 1s;\n  -webkit-transition-property: «--x»;\n  \
             will-change: top, «--x»;\n  anchor-name: --x;\n  content: '--x';\n  \
             color: if(style(«--x»: 1): red; else: blue);\n  \
             @compose { bg-(«--x»); hover:w-(length:«--x»); m-[var(«--x»)]; x--x; }\n}\n\
             @container card style(«--x») and (not style(«--x»: 2px)) { .b { color: var(«--x», --x); } }\n\
             @font-palette-values --x { font-family: A; }\n",
        );
        assert_eq!(property_names(&src, "--x"), found);
    }

    /// A class is named in a selector, however deep, and not in a value, a string, a comment or an
    /// at-rule's prelude, nor by a longer name.
    #[test]
    fn a_classs_names_are_found_in_selectors() {
        let (src, found) = marks(
            "@layer base.card { .«card» { margin: 0.5rem; } }\n\
             .«card» {\n  .card-title, .x:not(.«card»):hover > .«card», .card\\:sm {}\n  \
             background: url(a.card); /* .card { */\n  \
             &[data-x=\".card {\"] .«card»::after { content: '.card'; }\n  \
             @media (width > 1px) { &:hover .«card» { color: red; } }\n}\n\
             @import 'x.card';\n.b .«card».c { color: red; }\n",
        );
        let found: Vec<Span> = found.into_iter().map(|(span, _)| span).collect();
        assert_eq!(class_names(&src, "card"), found);
    }

    #[test]
    fn a_variants_attribute_is_found_by_its_axis_and_value() {
        let (src, found) = marks(
            ":root[data-theme-palette=\"«dark»\"] .a, [data-theme-palette = «dark»] .b { color: red; }\n\
             /* [data-theme-palette='dark'] */\n[data-theme-size='dark'], [data-theme-palette='darker'], \
             [data-theme-palette] { color: red; }\n",
        );
        let found: Vec<Span> = found.into_iter().map(|(span, _)| span).collect();
        assert_eq!(variant_attributes(&src, "palette", "dark"), found);
    }

    /// A compound's blocks hold references as an option's do.
    #[test]
    fn a_compounds_blocks_are_read_for_references() {
        let src = ".a { @variants { s { x { color: red; } }\n\
                   @compound { s[x] { &:hover { @compose { ring; } } } } } }";
        assert!(idx(src).refs.iter().any(|r| r.kind == RefKind::Compose && r.name == "ring"));
    }

    /// A use is a `var()`'s first argument outside comments, strings and URLs, and a declaration
    /// a name and its `:` outside them too, or an `@property` rule's: a `--` name in a comment, in
    /// quotes, in a URL, or used as a name (`anchor-name`) is neither.
    #[test]
    fn var_uses_and_declarations_are_read_as_css_reads_them() {
        let src = "/* Tones:\n  --T-solid  dots\n  --T-hint: in a note */\n\
                   @property --size { syntax: '<length>'; initial-value: 0px; }\n\
                   .a {\n  // --line: a note\n  content: \"--quoted\";\n  \
                   background: url(--icon.png);\n  anchor-name: --tip;\n  \
                   color: VAR( --accent, var(--fallback));\n  --own: 1px;\n}\n";
        let fi = idx(src);
        let uses: Vec<&str> = fi
            .refs
            .iter()
            .filter(|r| r.kind == RefKind::VarUse)
            .map(|r| &src[r.span.start..r.span.end])
            .collect();
        assert_eq!(uses, ["--accent", "--fallback"]);
        let mut declared: Vec<&str> = fi.declared.iter().map(String::as_str).collect();
        declared.sort();
        assert_eq!(declared, ["--own", "--size"]);
    }

    /// An `@property` rule declares each name of its prelude, a list too (the 2026 draft's
    /// `@property <custom-property-name>#`), with or without descriptors, and not in a comment;
    /// `@property--glued` and `@propertyx` are other at-keywords.
    #[test]
    fn an_at_property_rule_declares_the_names_it_registers() {
        let src = "@property --bare {}\n@PROPERTY --a, /* --not */ --b {\n  syntax: '<length>';\n  \
                   initial-value: 0px;\n}\n@property--glued {}\n@propertyx --no {}\n\
                   .a { width: var(--a); color: var(--bare); }\n";
        let fi = idx(src);
        let mut declared: Vec<&str> = fi.declared.iter().map(String::as_str).collect();
        declared.sort();
        assert_eq!(declared, ["--a", "--b", "--bare"]);
        let uses: Vec<&str> =
            fi.refs.iter().filter(|r| r.kind == RefKind::VarUse).map(|r| r.name.as_str()).collect();
        assert_eq!(uses, ["--a", "--bare"]);
    }

    /// An `@property` statement declares its name; what its initial value names, it uses
    /// (`@property --x <length>: var(--y);` declares `--x`, not `--y`).
    #[test]
    fn an_at_property_statement_declares_its_name() {
        let src = "@property --len <length>: 4px;\n@property --bare;\n@property --any: 1px;\n\
                   .a { width: var(--len, var(--bare)); }\n";
        let fi = idx(src);
        let mut declared: Vec<&str> = fi.declared.iter().map(String::as_str).collect();
        declared.sort();
        assert_eq!(declared, ["--any", "--bare", "--len"]);
        let uses: Vec<&str> =
            fi.refs.iter().filter(|r| r.kind == RefKind::VarUse).map(|r| r.name.as_str()).collect();
        assert_eq!(uses, ["--len", "--bare"]);
    }

    /// A reference sheet declares with `--x:`, in any rule or at-rule (`@theme`), and with
    /// `@property`; not in a comment, a string or a URL, nor in a `//` line, which CSS drops.
    #[test]
    fn a_css_sheet_declares_what_css_reads() {
        let src = ":root { --a: 1px; /* --b: 2px; */ --c: url(//x/--d:y); content: \"--e: 1\"; \
                   --docs: https://example.com/x; }\n.x { color: red;\n  // --f: 1px;\n}\n\
                   @property --h, --i {}\n@theme { --j: 0; }\n";
        let mut declared: Vec<String> = declarations(src).into_iter().collect();
        declared.sort();
        assert_eq!(declared, ["--a", "--c", "--docs", "--h", "--i", "--j"]);
    }

    /// The build's check says what the editor says: the name, and the nearest declared one.
    #[test]
    fn undeclared_vars_are_said_with_the_nearest_name() {
        let src = ".a { color: var(--acent, red); width: var(--w); height: var(--zzz-qqq); }";
        let declared: HashSet<String> = ["--accent", "--w"].map(String::from).into();
        let mut names: Vec<&str> = declared.iter().map(String::as_str).collect();
        names.sort();
        let found = undeclared_vars(src, &declared, &names);
        let said: Vec<(&str, &str)> =
            found.iter().map(|(span, m)| (&src[span.start..span.end], m.as_str())).collect();
        assert_eq!(
            said,
            [
                ("--acent", "unknown custom property `--acent`: no .ccss file or reference sheet \
                             declares it; did you mean `--accent`? If not, declare it with a value in \
                             `@constants { … }` or a theme, or, if a script sets it, with \
                             `@property --acent;`"),
                ("--zzz-qqq", "unknown custom property `--zzz-qqq`: no .ccss file or reference \
                               sheet declares it. Declare it with a value in `@constants { … }` or \
                               a theme, or, if a script sets it, with `@property --zzz-qqq;`"),
            ]
        );
    }

    #[test]
    fn theme_var_decl_carries_value_and_source() {
        let src = "@palette[cobalt-dark] { --button-color: red; }";
        let fi = idx(src);
        let v = fi.var_decls.iter().find(|v| v.name == "--button-color").unwrap();
        assert_eq!(v.value, "red");
        assert_eq!(
            v.source,
            VarSource::Theme { axis: "palette".into(), variant: "cobalt-dark".into() }
        );
    }

    #[test]
    fn variant_def_recorded() {
        let src = "@palette[cobalt-dark] { --x: 1; }";
        let fi = idx(src);
        let d = fi.defs.iter().find(|d| matches!(d.kind, DefKind::Variant { .. })).unwrap();
        assert_eq!(d.name, "cobalt-dark");
        assert_eq!(d.kind, DefKind::Variant { axis: "palette".into() });
    }

    #[test]
    fn symbol_at_finds_compose_token() {
        let src = ".a { @compose { focus-ring; } }";
        let fi = idx(src);
        let off = src.find("focus-ring").unwrap() + 2;
        assert_eq!(fi.symbol_at(off), Some(SymbolAt::ComponentRef("focus-ring".into())));
    }

    #[test]
    fn a_comment_straight_after_a_compose_token_isnt_part_of_it() {
        let src = ".a { @compose { w-1/2/* half */; p-2/* c */ } }";
        let fi = idx(src);
        for name in ["w-1/2", "p-2"] {
            let off = src.find(name).unwrap();
            assert_eq!(fi.symbol_at(off), Some(SymbolAt::ComponentRef(name.into())));
        }
    }

    #[test]
    fn symbol_at_finds_var_use() {
        let src = ".a { color: var(--accent); }";
        let fi = idx(src);
        let off = src.find("--accent").unwrap() + 1;
        assert_eq!(fi.symbol_at(off), Some(SymbolAt::VarUse("--accent".into())));
    }

    #[test]
    fn compose_in_an_at_rule_block_is_collected() {
        let src = ".a { @media (hover: hover) { @compose { ring; } } \
                   @variants { t { on { @supports (display: grid) { @compose { pad; } } } } } }";
        let fi = idx(src);
        for name in ["ring", "pad"] {
            assert!(fi.refs.iter().any(|r| r.kind == RefKind::Compose && r.name == name), "{name}");
        }
    }

    #[test]
    fn nested_compose_is_collected() {
        let src = ".a { &[data-focus] { @compose { ring; } } }";
        let fi = idx(src);
        assert!(fi.refs.iter().any(|r| r.kind == RefKind::Compose && r.name == "ring"));
    }

    /// A sheet's declarations are the names [`declarations`] reads, each with its value whole and
    /// the blocks it's in; a brace, a `;` or a name in a string, a comment or a value isn't one.
    #[test]
    fn a_sheets_declarations_have_their_values_and_blocks() {
        let src = "\
@charset \"utf-8\";
/* --not: 1; */
@layer theme {
  :root, :host {
    --font: \"a;}b\", serif; /* after */ --shadow: 0 1px rgb(0 0 0 / 5%), 0 0 1px red;
    --json: { a: [1; 2] };
    --last: url(x;y.png)
  }
}
@theme default { --color-red-500: oklch(63.7% 0.237 25.331); @keyframes spin { to { rotate: 1turn; } } --empty: ; }
@media (min-width: 1px) { .a:hover { color: var(--used); --in-a : 2px } }
@property --p, --q { syntax: \"<length>\"; inherits: true; initial-value: 4px; }
@property --bare {}
@property --s <color>: teal;
@property --end";
        let found = sheet_declarations(src, "lib.css");
        let said: Vec<(&str, &str, &str)> = found
            .iter()
            .map(|d| {
                assert_eq!(&src[d.name_span.start..d.name_span.end], d.name);
                let VarSource::Reference { sheet, block } = &d.source else { panic!("{d:?}") };
                assert_eq!(sheet, "lib.css");
                (d.name.as_str(), d.value.as_str(), block.as_str())
            })
            .collect();
        let root = "@layer theme :root, :host";
        assert_eq!(
            said,
            [
                ("--font", "\"a;}b\", serif", root),
                ("--shadow", "0 1px rgb(0 0 0 / 5%), 0 0 1px red", root),
                ("--json", "{ a: [1; 2] }", root),
                ("--last", "url(x;y.png)", root),
                ("--color-red-500", "oklch(63.7% 0.237 25.331)", "@theme default"),
                ("--empty", "", "@theme default"),
                ("--in-a", "2px", "@media (min-width: 1px) .a:hover"),
                ("--p", "4px", "@property"),
                ("--q", "4px", "@property"),
                ("--bare", "", "@property"),
                ("--s", "teal", "@property"),
                ("--end", "", "@property"),
            ]
        );
        let names: HashSet<String> = found.into_iter().map(|d| d.name).collect();
        assert_eq!(names, declarations(src));
    }
}
