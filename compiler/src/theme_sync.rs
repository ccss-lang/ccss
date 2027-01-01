//! Theme-block synchronization — the pure core.
//!
//! Given the project-wide registry of injected tokens (routed to their axes by
//! [`crate::config::ThemeConfig`]) and the *current* contents of an
//! `@<axis>[<variant>]` block, this computes what that block *should* contain:
//!
//!   * every variable the axis now mints is present,
//!   * values the author already filled in are preserved,
//!   * brand-new variables appear as `unset` (ready to fill),
//!   * a variable that no scope injects anymore and that is named for a component
//!     (an orphan) is dropped while it's still `unset`; one filled in by hand
//!     stays, as the author's own, so renaming an injected property loses no value,
//!   * every comment stays, with what it's on, and
//!   * entries are grouped by component (alphabetical) with the variables inside
//!     each group alphabetized — so diffs stay stable and the file stays readable.
//!
//! It reads and writes no file: callers give it the files' texts and write back those that
//! change ([`Synced`]).

use crate::config::{RoutedToken, ThemeConfig};
use crate::lower::{lower_deferred, top_level_identities, InjectedToken};
use crate::module_loader::{GlobalBuild, PassThrough};
use crate::CCSSDocument;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;

/// One sub-group of variables within an axis — a component's base vars
/// (`group: None`) or one of its variant groups (`group: Some("variant - caution")`).
/// Vars are alphabetized and deduplicated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentGroup {
    pub component: String,
    pub group: Option<String>,
    pub vars: Vec<String>,
}

impl ComponentGroup {
    /// The `/* … */` header label: `button` for base, `button - variant - caution`
    /// for a variant group.
    fn header(&self) -> String {
        match &self.group {
            None => self.component.clone(),
            Some(g) => format!("{} - {}", self.component, g),
        }
    }
}

/// Group every token routed to a single axis by `(component, group)`, so a
/// component's base vars and each of its variant groups form separate, ordered
/// sections. `BTreeMap` ordering gives component-then-group order with `None`
/// (base) first; vars within a section are alphabetized.
///
/// Pass only the tokens for one axis (filter the project registry first).
pub fn group_routed_for_axis(axis: &str, routed: &[RoutedToken]) -> Vec<ComponentGroup> {
    let mut by: BTreeMap<(&str, Option<&str>), BTreeSet<&str>> = BTreeMap::new();
    for r in routed {
        if r.axis != axis {
            continue;
        }
        by.entry((r.token.component.as_str(), r.token.group.as_deref()))
            .or_default()
            .insert(r.token.var_name.as_str());
    }
    by.into_iter()
        .map(|((component, group), vars)| ComponentGroup {
            component: component.to_string(),
            group: group.map(str::to_string),
            vars: vars.into_iter().map(str::to_string).collect(),
        })
        .collect()
}

/// A block as sync leaves it, and what that did to the declarations no `@inject` mints in it.
#[derive(Debug, Default)]
struct Rendered<'s> {
    /// The whole block, from its `@` to its `}`.
    text: String,
    /// The variables an `@inject` minted once and none does now that keep what was written for them,
    /// each moved to the block's top by this sync: one there already isn't among them.
    kept: Vec<&'s str>,
    /// The variables that are gone.
    removed: Vec<&'s str>,
    /// The variables that are new.
    added: Vec<String>,
}

/// What one `@<axis>[<variant>]` or `@constants[<axis>]` block, `block` as written, should hold.
///
/// `known` is every component in the project (scoped names). A var is named for a component when
/// `--<component>-` begins it. The block's declarations are classified three ways:
///
///   * **Managed** — a var an `@inject` mints here (`groups`). These get the sync
///     treatment: a filled value is preserved, and a newly-minted var is emitted
///     as `unset`.
///   * **Orphaned** — a var still `unset`, with no comment on it, named for a known component, that
///     no `@inject` mints here: the component injects other properties here, or none any more.
///     Dropped.
///   * **The author's own** — every other declaration (e.g. `--color-accent`, or
///     a component's var no `@inject` mints that someone filled in by hand, as
///     the old name's is once an injected property is renamed). These are preserved
///     as written, in source order, at the top, a blank line before the generated
///     groups — a place to define tokens the generated vars reference.
///
/// Every comment stays, with what it's on ([`Written`]), and so does a blank line above one or above a
/// declaration of the author's own; the `/* <component> */` headers are sync's.
fn render_block<'s>(block: &'s str, groups: &[ComponentGroup], known: &BTreeSet<String>) -> Rendered<'s> {
    let mut written = Written::read(block, groups, known);
    let mut done = Rendered::default();
    let managed = |var: &str| groups.iter().any(|g| g.vars.iter().any(|v| v == var));
    let unset_orphan =
        |d: &WrittenDecl| d.value == "unset" && !managed(d.name) && names_a_component(d.name, groups, known);
    let dropped = |d: &WrittenDecl| unset_orphan(d) && d.above.is_empty() && d.beside.is_empty();
    // One that stays for the comment above it is written right under it: at the block's top, one
    // above a blank line is on the block, and the next sync would drop the variable.
    for d in written.decls.iter_mut().filter(|d| unset_orphan(d)) {
        d.above.blank_after = false;
    }

    // The comments above the header of a component that has none now: on the variable that was under
    // it, where that stays as the author's own, else at the block's end.
    let headers: Vec<String> = groups.iter().map(ComponentGroup::header).collect();
    let (above, homeless): (Vec<_>, Vec<_>) =
        std::mem::take(&mut written.sections).into_iter().partition(|s| headers.iter().any(|h| h == s.header));
    for section in homeless {
        match written.decls.get_mut(section.decl).filter(|d| !managed(d.name) && !dropped(d)) {
            Some(decl) => decl.above.put_first(section.comments),
            None => written.end.put_first(section.comments),
        }
    }

    let mut out = Lines::open(&written.header, &written.opener);
    out.comments(&written.head);
    let mut has_managed_before = false;
    let mut wrote = false;
    for d in &written.decls {
        if managed(d.name) {
            has_managed_before = true;
        } else if dropped(d) {
            done.removed.push(d.name);
        } else {
            // It moves up, from under a header or a managed variable, or it's where it was, and so
            // is a blank line above it.
            let moves = d.under || has_managed_before;
            if moves && names_a_component(d.name, groups, known) {
                done.kept.push(d.name);
            }
            if d.blank && !moves {
                out.blank();
            }
            out.decl(d.name, d.value, &d.above, &d.beside);
            wrote = true;
        }
    }
    for (group, header) in groups.iter().zip(&headers) {
        if wrote {
            out.blank();
        }
        wrote = true;
        for section in above.iter().filter(|s| s.header == header) {
            out.comments(&section.comments);
        }
        out.line(&format!("/* {header} */"));
        for var in &group.vars {
            // Of one written twice the last counts, as in CSS: the comments on the others go above it.
            let mut same = written.decls.iter().filter(|d| d.name == var).rev();
            match same.next() {
                Some(d) => {
                    let mut above = d.above.clone();
                    for d in same {
                        let in_value = comments_of(d.tail).into_iter().map(|c| &d.tail[c]);
                        let texts = in_value.chain(d.beside.iter().copied());
                        let all = texts.map(|text| Comment { text, blank: false }).collect();
                        above.put_first(Comments { all, blank_after: false });
                        above.put_first(d.above.clone());
                    }
                    out.decl(var, d.value, &above, &d.beside);
                }
                None => {
                    done.added.push(var.clone());
                    out.decl(var, "unset", &Comments::default(), &[]);
                }
            }
        }
    }
    out.comments(&Comments { blank_after: false, ..written.end });
    done.text = out.text + "}";
    done
}

/// Whether a theme var is named for `component`: `--<component>-` begins it.
fn is_of(var: &str, component: &str) -> bool {
    let rest = var.strip_prefix("--").and_then(|rest| rest.strip_prefix(component));
    rest.is_some_and(|rest| rest.starts_with('-'))
}

/// Whether a theme var is named for a component: one of `known` or of the components
/// injecting, `groups`.
fn names_a_component(var: &str, groups: &[ComponentGroup], known: &BTreeSet<String>) -> bool {
    groups.iter().map(|g| &g.component).chain(known).any(|component| is_of(var, component))
}

/// The lines of a block being written.
struct Lines {
    text: String,
    /// Whether a blank line here would be the block's first line or a second one.
    fresh: bool,
}

impl Lines {
    /// The block's first line, up to its `{` and the comments after that.
    fn open(header: &str, opener: &[&str]) -> Self {
        let comments: String = opener.iter().map(|text| format!(" {text}")).collect();
        Self { text: format!("{header} {{{comments}\n"), fresh: true }
    }

    fn line(&mut self, line: &str) {
        self.text.push_str(&format!("  {line}\n"));
        self.fresh = false;
    }

    fn blank(&mut self) {
        if !self.fresh {
            self.text.push('\n');
        }
        self.fresh = true;
    }

    fn comments(&mut self, comments: &Comments) {
        for comment in &comments.all {
            if comment.blank {
                self.blank();
            }
            self.line(comment.text);
        }
        if comments.blank_after {
            self.blank();
        }
    }

    fn decl(&mut self, name: &str, value: &str, above: &Comments, beside: &[&str]) {
        self.comments(above);
        let beside: String = beside.iter().map(|text| format!(" {text}")).collect();
        self.line(&format!("{name}: {value};{beside}"));
    }
}

/// A theme block as written: its declarations, and its comments, each with what it's on. A comment
/// after something on its line is on that. One on a line of its own is on the declaration under it,
/// but for:
///
///   * a component's header, which sync writes ([`is_header`]): it isn't kept, and what's above
///     it is on the component's whole section;
///   * what's at the block's top, above a header or a blank line, or alone in it: it's on the block;
///   * what's under the last declaration: it stays the block's last.
#[derive(Default)]
struct Written<'s> {
    /// Up to its `{`: `@<axis>[<variant>]`, or as written where a comment is in it.
    header: String,
    /// The comments on the `{`'s line.
    opener: Vec<&'s str>,
    head: Comments<'s>,
    decls: Vec<WrittenDecl<'s>>,
    sections: Vec<Section<'s>>,
    end: Comments<'s>,
}

struct WrittenDecl<'s> {
    name: &'s str,
    /// Its value as written, up to its `;`: a comment at the value's end and `!important` as
    /// spelled stay in it, so a block that doesn't change is byte-identical.
    value: &'s str,
    /// The end of that: what's after the value itself, space and comments.
    tail: &'s str,
    /// The comments on lines of their own above it, and those before its value.
    above: Comments<'s>,
    /// The comments after it on its line.
    beside: Vec<&'s str>,
    /// Whether a component's header is above it, whatever is between them.
    under: bool,
    /// Whether a blank line is above it and no comment between them.
    blank: bool,
}

/// The comments above a component's header.
struct Section<'s> {
    /// The header's text, as [`ComponentGroup::header`] gives it.
    header: &'s str,
    comments: Comments<'s>,
    /// The declaration the header is above, as an index into the block's.
    decl: usize,
}

/// Comments on lines of their own, one under another.
#[derive(Clone, Default)]
struct Comments<'s> {
    all: Vec<Comment<'s>>,
    /// Whether a blank line is between the last and what's under it.
    blank_after: bool,
}

#[derive(Clone, Copy)]
struct Comment<'s> {
    text: &'s str,
    /// Whether a blank line is above it.
    blank: bool,
}

impl<'s> Comments<'s> {
    fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    /// Put `before` above these.
    fn put_first(&mut self, mut before: Comments<'s>) {
        match self.all.first_mut() {
            Some(first) => first.blank |= before.blank_after,
            None => self.blank_after |= before.blank_after,
        }
        before.all.append(&mut self.all);
        self.all = before.all;
    }
}

/// Each comment of `text`, which holds no string: what's between a theme block's declarations, or
/// between a declaration's name and its value.
fn comments_of(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(next) = text[at..].find("/*").into_iter().chain(text[at..].find("//")).min() {
        let start = at + next;
        let rest = &text[start..];
        at = start
            + match rest.starts_with("/*") {
                true => rest[2..].find("*/").map_or(rest.len(), |end| end + 4),
                false => rest.find('\n').map_or(rest.len(), |end| rest[..end].trim_end().len()),
            };
        found.push(start..at);
    }
    found
}

/// Whether sync wrote a comment as a component's header ([`ComponentGroup::header`]): it says
/// `<component>` or `<component> - <variant> - <option>`, and `under`, the variable it's above and its
/// value, has that at the start of its name. One of a component that injects here, in `groups`, may
/// also be above no variable, `bare`, but another header or the block's end. One of a component that
/// doesn't is sync's only above a variable that's `unset`, and goes with it: above any other it may
/// be the author's label (`/* brand */` over `--brand-red`, in a project with a `.brand`), as every
/// other comment is.
fn is_header(
    comment: &str,
    under: Option<(&str, &str)>,
    bare: bool,
    groups: &[ComponentGroup],
    known: &BTreeSet<String>,
) -> bool {
    let Some(text) = header_text(comment) else { return false };
    let parts: Vec<&str> = text.split(" - ").collect();
    let component = parts[0];
    let is_name = |part: &&str| {
        !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    };
    if !matches!(parts.len(), 1 | 3) || !parts.iter().all(is_name) {
        return false;
    }
    let its_group = |var: &str| groups.iter().any(|g| g.header() == text && g.vars.iter().any(|v| v == var));
    let above_its_own = |var: &str| is_of(var, &parts.join("-")) || its_group(var);
    if groups.iter().any(|g| g.component == component) {
        return bare || under.is_some_and(|(var, _)| above_its_own(var));
    }
    known.contains(component) && under.is_some_and(|(var, value)| value == "unset" && above_its_own(var))
}

/// What a `/* … */` comment says.
fn header_text(comment: &str) -> Option<&str> {
    Some(comment.strip_prefix("/*")?.strip_suffix("*/")?.trim())
}

impl<'s> Written<'s> {
    /// Read `block`, a theme block's text from its `@` to its `}`.
    fn read(block: &'s str, groups: &[ComponentGroup], known: &BTreeSet<String>) -> Self {
        let read = ccss_theme::Block::parse_at(block, 0).expect("a theme block of a file that parsed");
        let mut written = Self::default();
        let mut under = false;
        // What's before the first declaration has the `{` in it, which may have a comment before it.
        let first = read.decls.first().map_or(block.len() - 1, |d| d.name_span().start);
        let in_first = comments_of(&block[..first]);
        let is_open = |at: &(usize, char)| at.1 == '{' && !in_first.iter().any(|c| c.contains(&at.0));
        let open = block[..first].char_indices().find(is_open).map_or(first, |(at, _)| at);
        written.header = match in_first.first() {
            Some(comment) if comment.start < open => block[..open].trim_end().to_string(),
            _ => match &read.variant {
                Some(variant) => format!("@{}[{variant}]", read.keyword()),
                None => format!("@{}[{}]", read.keyword(), read.axis),
            },
        };

        let mut after = open + 1;
        for i in 0..=read.decls.len() {
            let decl = read.decls.get(i);
            let name = decl.map(|d| &block[d.name_span()]);
            let value = decl.map(|d| {
                let value = &block[d.value_span().start..d.span().end];
                value.strip_suffix(';').unwrap_or(value).trim_end()
            });
            let gap = &block[after..decl.map_or(block.len() - 1, |d| d.name_span().start)];
            let (mut beside, mut own) = (Vec::new(), Vec::new());
            let mut last = 0;
            for span in comments_of(gap) {
                let breaks = gap[last..span.start].matches('\n').count();
                let text = &gap[span.clone()];
                match breaks {
                    0 if own.is_empty() => beside.push(text),
                    _ => own.push(Comment { text, blank: breaks > 1 }),
                }
                last = span.end;
            }
            let blank_after = gap[last..].matches('\n').count() > 1;

            // Which of them are headers, from the last up: a header with nothing under it is above
            // another, or the block's end.
            let mut headers = vec![false; own.len()];
            let mut bare = decl.is_none();
            for (n, comment) in own.iter().enumerate().rev() {
                headers[n] = is_header(comment.text, name.zip(value), bare, groups, known);
                bare = headers[n];
            }
            // An earlier sync's label above the author's own.
            let label = i == 0 && own.first().is_some_and(|c| c.text == "/* constants */");
            let header = headers.iter().rposition(|is| *is);
            under = under || header.is_some();

            // Those that go above what's under the last header, or, with none, under a blank line at
            // the block's top; and those that go with the declaration.
            let blank_under = |n: usize| own.get(n + 1).map_or(blank_after, |next| next.blank);
            let split = match header {
                Some(header) => header,
                // A block of comments alone: they stay at its top.
                None if i == 0 && decl.is_none() => own.len(),
                None if i == 0 => (0..own.len()).rev().find(|n| blank_under(*n)).map_or(0, |n| n + 1),
                None => 0,
            };
            let keep = |n: &usize| !headers[*n] && !(label && *n == 0);
            let before = Comments {
                all: (0..split).filter(keep).map(|n| own[n]).collect(),
                blank_after: split > 0 && blank_under(split - 1),
            };
            let with_decl = Comments {
                all: (split..own.len()).filter(keep).map(|n| own[n]).collect(),
                blank_after: blank_after && split < own.len(),
            };

            match written.decls.last_mut() {
                Some(d) => d.beside = beside,
                None => written.opener = beside,
            }
            if !before.is_empty() {
                match header.filter(|_| i > 0) {
                    Some(n) => written.sections.push(Section {
                        header: header_text(own[n].text).unwrap_or_default(),
                        comments: before,
                        decl: i,
                    }),
                    None => written.head = before,
                }
            }
            let Some((decl, value)) = decl.zip(value) else {
                written.end = with_decl;
                break;
            };
            let mut above = with_decl;
            if above.is_empty() {
                above.blank_after = false;
            }
            // One between its name and its value goes above it, as the formatter puts it.
            let head = &block[decl.name_span().end..decl.value_span().start];
            above.all.extend(comments_of(head).into_iter().map(|c| Comment { text: &head[c], blank: false }));
            written.decls.push(WrittenDecl {
                name: &block[decl.name_span()],
                value,
                tail: &value[decl.value_span().len().min(value.len())..],
                above,
                beside: Vec::new(),
                under,
                blank: blank_after && own.is_empty(),
            });
            after = decl.span().end;
        }
        written
    }
}

/// One theme block located in a source file: its axis, its name (`@<axis>[<variant>]`, or
/// `@constants[<axis>]`), which of the two it is, and where it is.
struct BlockLoc {
    axis: String,
    name: String,
    constants: bool,
    span: crate::ast::Span,
}

/// What a theme sync changes.
#[derive(Debug, Default, PartialEq)]
pub struct Synced {
    /// The files whose text changes, with their new text.
    pub changed: Vec<(PathBuf, String)>,
    /// What the author should know of it, a line each: the variables kept though no `@inject` mints
    /// them any more, those removed, and the constants a variant's block overrides. Said by the sync
    /// that finds it so, not by those after it.
    pub said: Vec<String>,
}

/// Recompute every `@<axis>[<variant>]` block across a set of `.ccss` sources
/// from the project-wide `@inject` registry, and return the files whose contents
/// change, and what to say of it. A file already in sync is omitted, so a no-op run writes nothing.
///
/// Safety: a block whose axis has **no** managed tokens is left untouched, so
/// hand-authored theme blocks for axes not yet using `@inject` are never wiped.
/// That holds for orphans too: a variant block of an axis whose tokens all go
/// to its constants block keeps its `unset`s, which can be what keeps a constant's
/// value off in that variant (`:root[data-theme-…]` beats `:root`). Within an axis
/// that *does* have managed tokens, an orphaned variable (named for a component,
/// and no scope injects it anymore) is dropped while it's `unset` with no comment
/// on it, and kept once it has a value or a comment.
///
/// Errors are collected (parse failures, then routing failures) rather than
/// short-circuiting, mirroring the rest of the compiler.
pub fn sync_sources(
    files: &[(PathBuf, String)],
    config: &ThemeConfig,
) -> Result<Synced, Vec<String>> {
    let mut errors: Vec<String> = Vec::new();
    let mut all_tokens = Vec::new();
    // Per file (by index into `files`): the theme blocks it contains.
    let mut per_file: Vec<Vec<BlockLoc>> = Vec::with_capacity(files.len());

    // Pass 1: parse every file and capture its theme-block locations/values. Parse
    // up front so the project-wide top-level identity set is known before lowering
    // (matches the real build, so bare-nested resolution and injected-var names agree).
    let mut parsed: Vec<Option<CCSSDocument>> = Vec::with_capacity(files.len());
    for (path, src) in files {
        match CCSSDocument::parse(src) {
            Ok(doc) => {
                per_file.push(blocks_of(&doc.themes, &doc.constants));
                parsed.push(Some(doc));
            }
            Err(e) => {
                errors.push(crate::diag::parse_error(&path.display().to_string(), &e));
                per_file.push(Vec::new());
                parsed.push(None);
            }
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }

    let mut known: HashSet<String> = HashSet::new();
    for doc in parsed.iter().flatten() {
        known.extend(top_level_identities(doc));
    }
    // Every component in the project (scoped names): what a theme var can be named for.
    let mut components: BTreeSet<String> = BTreeSet::new();

    // Pass 2: lower each file to harvest its `@inject` tokens. Use the DEFERRED
    // lowering — it skips contextual `@compose` inlining, which is whole-program
    // and irrelevant to token collection (and would otherwise fail on a cross-file
    // contextual `@compose`). Tokens are identical to a full lower.
    for (i, slot) in parsed.into_iter().enumerate() {
        let Some(doc) = slot else { continue };
        match lower_deferred(doc, &known) {
            Ok((resolved, tokens)) => {
                components.extend(resolved.components.into_iter().map(|c| c.scoped_name));
                all_tokens.extend(tokens);
            }
            Err(errs) => errors.extend(crate::diag::lowering(
                &files[i].0.display().to_string(),
                &files[i].1,
                &errs,
            )),
        }
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    render_changes(files, per_file, &all_tokens, &components, config)
}

/// [`sync_sources`] from a whole-program build's own parse and lowering, for a build that syncs
/// before it emits (`--build --sync-themes`): the same changes, without parsing and lowering the
/// project a second time. The build lowers every file as [`sync_sources`] does (deferred, against
/// the project's top-level identities), keeps the tokens, and keeps each file's theme and
/// constants blocks among its pass-through blocks; `sources` are the ones it was built from.
pub fn sync_from_build(
    sources: &[(PathBuf, String)],
    build: &GlobalBuild<'_>,
    config: &ThemeConfig,
) -> Result<Synced, Vec<String>> {
    let passthrough: Vec<_> = sources
        .iter()
        .map(|(p, _)| build.passthrough.get(p))
        .collect();
    let components = build
        .combined
        .iter()
        .map(|c| c.scoped_name.clone())
        .collect();
    sync_lowered(
        sources,
        &passthrough,
        &build.inject_tokens,
        &components,
        config,
    )
}

/// [`sync_sources`] from a project already parsed and lowered, as a build or the daemon holds it:
/// each file's source (`files[i]`) and pass-through blocks (`passthrough[i]`, its theme and
/// constants blocks among them), every `@inject` token in file order, and every component's
/// scoped name.
pub fn sync_lowered<S: AsRef<str>>(
    files: &[(PathBuf, S)],
    passthrough: &[Option<&PassThrough<'_>>],
    tokens: &[InjectedToken],
    components: &BTreeSet<String>,
    config: &ThemeConfig,
) -> Result<Synced, Vec<String>> {
    let per_file = passthrough
        .iter()
        .map(|pt| {
            pt.map(|pt| blocks_of(&pt.themes, &pt.constants))
                .unwrap_or_default()
        })
        .collect();
    render_changes(files, per_file, tokens, components, config)
}

/// Where one file's theme and constants blocks are.
fn blocks_of(
    themes: &[crate::ast::ThemeBlock<'_>],
    constants: &[crate::ast::ConstantsBlock<'_>],
) -> Vec<BlockLoc> {
    let themes = themes.iter().map(|t| BlockLoc {
        axis: t.axis.to_string(),
        name: format!("@{}[{}]", t.axis, t.variant),
        constants: false,
        span: t.span,
    });
    let constants = constants.iter().map(|c| BlockLoc {
        axis: c.axis.to_string(),
        name: format!("@constants[{}]", c.axis),
        constants: true,
        span: c.span,
    });
    themes.chain(constants).collect()
}

/// Route the project's tokens and re-render every managed block of `files` (`per_file[i]` holds
/// the blocks of `files[i]`), returning the files whose text changes.
fn render_changes<S: AsRef<str>>(
    files: &[(PathBuf, S)],
    per_file: Vec<Vec<BlockLoc>>,
    all_tokens: &[InjectedToken],
    components: &BTreeSet<String>,
    config: &ThemeConfig,
) -> Result<Synced, Vec<String>> {
    let routed = config
        .route(all_tokens)
        .map_err(|errs| errs.into_iter().map(|e| e.message).collect::<Vec<_>>())?;

    // Split by destination: a token may route to variant blocks, the invariant
    // constants block, or both (the `constants ∩ properties` overlap case).
    let routed_variants: Vec<RoutedToken> =
        routed.iter().filter(|r| r.to_variants).cloned().collect();
    let routed_constants: Vec<RoutedToken> =
        routed.iter().filter(|r| r.to_constants).cloned().collect();

    // Cache each axis's grouped vars per destination (its constants block or not);
    // computed on first block that needs it.
    let mut axis_groups: HashMap<(String, bool), Vec<ComponentGroup>> = HashMap::new();
    let mut changed = Vec::new();
    let mut said = Said::default();

    for (i, blocks) in per_file.iter().enumerate() {
        let src = files[i].1.as_ref();
        let mut repls: Vec<(crate::ast::Span, String)> = Vec::new();
        for b in blocks {
            let destination = if b.constants { &routed_constants } else { &routed_variants };
            let groups = axis_groups
                .entry((b.axis.clone(), b.constants))
                .or_insert_with(|| group_routed_for_axis(&b.axis, destination));
            let block = &src[b.span.start..b.span.end];
            // Axis has no managed tokens for such a block → leave the block as written.
            if groups.is_empty() {
                said.variants.extend((!b.constants).then_some((b, Cow::Borrowed(block))));
                continue;
            }
            let mut rendered = render_block(block, groups, components);
            // One sync settles it. A comment that reads as a component's header, but is above something
            // else, can come to be above that component's variables, where it's taken for one.
            let mut from = Cow::Borrowed(block);
            for _ in 0..4 {
                if rendered.text == from {
                    break;
                }
                let text = render_block(&rendered.text, groups, components).text;
                from = Cow::Owned(std::mem::replace(&mut rendered.text, text));
            }
            said.kept.extend(rendered.kept.iter().map(|var| (var.to_string(), b)));
            said.removed.extend(rendered.removed.iter().map(|var| (var.to_string(), b)));
            if b.constants {
                said.constants.extend(rendered.added.into_iter().map(|var| (var, b)));
            } else {
                said.variants.push((b, Cow::Owned(rendered.text.clone())));
            }
            repls.push((b.span, rendered.text));
        }
        if repls.is_empty() {
            continue;
        }
        // Apply back-to-front so earlier byte offsets stay valid.
        repls.sort_by_key(|(span, _)| std::cmp::Reverse(span.start));
        let mut new_src = src.to_string();
        for (span, text) in repls {
            new_src.replace_range(span.start..span.end, &text);
        }
        if new_src != src {
            changed.push((files[i].0.clone(), new_src));
        }
    }

    Ok(Synced { changed, said: said.lines(&axis_groups) })
}

/// What a sync does that its author should know of, gathered block by block.
#[derive(Default)]
struct Said<'b> {
    /// Each variable kept, and each removed, with its block.
    kept: Vec<(String, &'b BlockLoc)>,
    removed: Vec<(String, &'b BlockLoc)>,
    /// Each variable new in a constants block, with the block.
    constants: Vec<(String, &'b BlockLoc)>,
    /// Each variant's block, and its text as the sync leaves it.
    variants: Vec<(&'b BlockLoc, Cow<'b, str>)>,
}

impl<'b> Said<'b> {
    /// The lines that say it ([`Synced::said`]). `axis_groups` is what each axis's variants, and its
    /// constants, are to hold, for each of which there is a block.
    fn lines(mut self, axis_groups: &HashMap<(String, bool), Vec<ComponentGroup>>) -> Vec<String> {
        let mints = |axis: &str, constants: bool, var: &str| {
            let groups = axis_groups.get(&(axis.to_string(), constants));
            groups.is_some_and(|groups| groups.iter().any(|g| g.vars.iter().any(|v| v == var)))
        };
        // The constants that are new, or that a variant's block no longer mints: a declaration that's
        // still in a variant's block, on `:root[data-theme-…]`, beats the constant's, on `:root`.
        let mut constants: Vec<(String, &BlockLoc)> = std::mem::take(&mut self.constants);
        constants.extend(self.kept.iter().filter(|(var, b)| !b.constants && mints(&b.axis, true, var)).cloned());
        let mut overrides: Vec<(String, &BlockLoc)> = Vec::new();
        if !constants.is_empty() {
            for (b, text) in &self.variants {
                let Ok(block) = ccss_theme::Block::parse_at(text, 0) else { continue };
                for (var, constant) in &constants {
                    if constant.axis == b.axis
                        && !mints(&b.axis, false, var)
                        && block.decls.iter().any(|d| d.name == *var)
                    {
                        overrides.push((var.clone(), b));
                    }
                }
            }
        }
        self.kept.retain(|(var, b)| !overrides.iter().any(|(v, o)| v == var && o.name == b.name));

        let it = |vars: &[&str]| if vars.len() == 1 { "it" } else { "them" };
        let mut lines = Vec::new();
        for (vars, blocks) in by_blocks(&self.kept) {
            let it = it(&vars);
            lines.push(format!(
                "kept {} in {}, though no `@inject` mints {it} there any more: move any value you want to \
                 its new variable, then delete {it}",
                listed(&vars),
                blocks_named(&blocks)
            ));
        }
        for (vars, blocks) in by_blocks(&self.removed) {
            lines.push(format!(
                "removed {} from {}: still `unset`, and no `@inject` mints {} there any more",
                listed(&vars),
                blocks_named(&blocks),
                it(&vars)
            ));
        }
        for (vars, blocks) in by_blocks(&overrides) {
            let it = it(&vars);
            lines.push(format!(
                "{} in {} beat{} @constants[{}], which sets {it} now: delete {it} from the variant's block \
                 for the constant to show",
                listed(&vars),
                blocks_named(&blocks),
                if vars.len() == 1 { "s" } else { "" },
                blocks[0].axis
            ));
        }
        lines
    }
}

/// Each variable of `found` with the blocks it's in, those in the same blocks together, all in the
/// order found.
fn by_blocks<'f>(found: &'f [(String, &'f BlockLoc)]) -> Vec<(Vec<&'f str>, Vec<&'f BlockLoc>)> {
    let mut blocks_of: Vec<(&str, Vec<&BlockLoc>)> = Vec::new();
    for (var, block) in found {
        match blocks_of.iter_mut().find(|(v, _)| v == var) {
            Some((_, blocks)) if blocks.iter().any(|b| b.name == block.name) => {}
            Some((_, blocks)) => blocks.push(block),
            None => blocks_of.push((var, vec![block])),
        }
    }
    let names = |blocks: &[&BlockLoc]| blocks.iter().map(|b| b.name.clone()).collect::<Vec<_>>();
    let mut together: Vec<(Vec<&str>, Vec<&BlockLoc>)> = Vec::new();
    for (var, blocks) in blocks_of {
        match together.iter_mut().find(|(_, b)| names(b) == names(&blocks)) {
            Some((vars, _)) => vars.push(var),
            None => together.push((vec![var], blocks)),
        }
    }
    together
}

fn listed(vars: &[&str]) -> String {
    vars.iter().map(|var| format!("`{var}`")).collect::<Vec<_>>().join(", ")
}

fn blocks_named(blocks: &[&BlockLoc]) -> String {
    blocks.iter().map(|b| b.name.as_str()).collect::<Vec<_>>().join(", ")
}

/// The variable names an axis's variant blocks should hold, flattened from
/// [`group_routed_for_axis`].
pub fn desired_var_set(groups: &[ComponentGroup]) -> BTreeSet<String> {
    groups.iter().flat_map(|g| g.vars.iter().cloned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lower::InjectedToken;

    fn none() -> BTreeSet<String> {
        BTreeSet::new()
    }

    fn routed(var: &str, prop: &str, comp: &str, axis: &str) -> RoutedToken {
        RoutedToken {
            token: InjectedToken {
                var_name: var.into(),
                property: prop.into(),
                component: comp.into(),
                group: None,
                block: crate::ast::Span { start: 0, end: 0 },
            },
            axis: axis.into(),
            to_variants: true,
            to_constants: false,
        }
    }

    #[test]
    fn groups_by_component_sorted_and_deduped() {
        let tokens = vec![
            routed("--switch-color", "color", "switch", "palette"),
            routed("--button-color", "color", "button", "palette"),
            routed("--button-background", "background", "button", "palette"),
            routed("--button-color", "color", "button", "palette"), // dup
            routed("--type-size", "font-size", "type", "typography"), // other axis
        ];
        let groups = group_routed_for_axis("palette", &tokens);
        assert_eq!(
            groups,
            vec![
                ComponentGroup {
                    component: "button".into(),
                    group: None,
                    vars: vec!["--button-background".into(), "--button-color".into()],
                },
                ComponentGroup {
                    component: "switch".into(),
                    group: None,
                    vars: vec!["--switch-color".into()],
                },
            ]
        );
    }

    #[test]
    fn render_preserves_filled_adds_unset_drops_unset_orphans() {
        let groups = vec![ComponentGroup {
            component: "button".into(),
            group: None,
            vars: vec!["--button-background".into(), "--button-color".into()],
        }];
        let block = "@palette[franko] {
  --button-color: #111;  // filled → preserved
  --button-old: unset;
  --button-was: #999;    // orphan, filled → the author's own
}";

        let out = render_block(block, &groups, &none()).text;

        assert!(out.contains("@palette[franko] {"), "{out}");
        assert!(out.contains("/* button */"), "missing group header:\n{out}");
        assert!(out.contains("--button-color: #111;"), "filled value not preserved:\n{out}");
        assert!(out.contains("--button-background: unset;"), "new var not unset:\n{out}");
        assert!(!out.contains("--button-old"), "unset orphan not dropped:\n{out}");
        assert!(
            out.contains("{\n  --button-was: #999; // orphan, filled → the author's own\n\n  /* button */"),
            "filled orphan not kept at the top:\n{out}"
        );
    }

    #[test]
    fn render_preserves_author_constants_at_top() {
        let groups = vec![ComponentGroup {
            component: "button".into(),
            group: None,
            vars: vec!["--button-border-color-secondary".into()],
        }];
        let block = "@palette[cobalt-dark] {
  --color-accent: red;
  --button-border-color-secondary: var(--color-accent);
}";
        let out = render_block(block, &groups, &none()).text;

        assert!(out.contains("--color-accent: red;"), "constant dropped:\n{out}");
        assert!(
            out.contains("--button-border-color-secondary: var(--color-accent);"),
            "filled generated var not preserved:\n{out}"
        );
        // constants come before the component group
        assert!(out.find("--color-accent").unwrap() < out.find("/* button */").unwrap(), "{out}");
        // re-running over the rendered output is a no-op (idempotent)
        assert_eq!(render_block(&out, &groups, &none()).text, out);
    }

    #[test]
    fn render_is_idempotent_on_already_synced_block() {
        let groups = vec![ComponentGroup {
            component: "button".into(),
            group: None,
            vars: vec!["--button-color".into()],
        }];
        let first = render_block("@palette[dark] {}", &groups, &none()).text;
        assert_eq!(first, "@palette[dark] {\n  /* button */\n  --button-color: unset;\n}");
        assert_eq!(render_block(&first, &groups, &none()).text, first);
    }

    #[test]
    fn empty_axis_renders_empty_block() {
        let out = render_block("@palette[dark] {}", &[], &none()).text;
        assert_eq!(out, "@palette[dark] {\n}");
    }

    fn palette_config() -> ThemeConfig {
        ThemeConfig::from_json(r#"{ "palette": ["background", "color"] }"#).unwrap()
    }

    fn files(pairs: &[(&str, &str)]) -> Vec<(PathBuf, String)> {
        pairs.iter().map(|(p, s)| (PathBuf::from(p), s.to_string())).collect()
    }

    /// The files [`super::sync_sources`] changes.
    fn sync_sources(
        files: &[(PathBuf, String)],
        config: &ThemeConfig,
    ) -> Result<Vec<(PathBuf, String)>, Vec<String>> {
        super::sync_sources(files, config).map(|synced| synced.changed)
    }

    #[test]
    fn sync_populates_empty_block_with_unset_vars() {
        let input = files(&[
            ("button.ccss", ".button {\n  @inject { color; background; }\n}\n"),
            ("themes.ccss", "@palette[dark] {\n}\n"),
        ]);
        let changed = sync_sources(&input, &palette_config()).unwrap();

        assert_eq!(changed.len(), 1, "only the theme file should change");
        let (path, out) = &changed[0];
        assert_eq!(path, &PathBuf::from("themes.ccss"));
        assert!(out.contains("--button-background: unset;"), "{out}");
        assert!(out.contains("--button-color: unset;"), "{out}");
    }

    #[test]
    fn sync_keeps_values_as_written() {
        // Values come from ccss-theme as written: multi-line, `!important` as spelled, a comment
        // at the end, a `;` in brackets, a last property without its `;`. A build's sync
        // (`sync_from_build`, and the daemon's, which shares its reading) keeps them too.
        let theme = "@palette[dark] {\n  --button-color: color-mix(in oklab,\n      var(--fg) 72%, transparent) /* text */;\n  --button-background: url(data:image/png;base64,AA==)!important }\n";
        let input = files(&[
            ("button.ccss", ".button {\n  @inject { color; background; }\n}\n"),
            ("themes.ccss", theme),
        ]);
        let synced = &synced_both_ways(&input, &palette_config()).unwrap()[0].1;
        assert!(
            synced.contains("  --button-color: color-mix(in oklab,\n      var(--fg) 72%, transparent) /* text */;\n"),
            "{synced}"
        );
        assert!(synced.contains("  --button-background: url(data:image/png;base64,AA==)!important;\n"), "{synced}");
        let again = sync_sources(
            &files(&[("button.ccss", ".button {\n  @inject { color; background; }\n}\n"), ("themes.ccss", synced)]),
            &palette_config(),
        )
        .unwrap();
        assert!(again.is_empty(), "second sync should be a no-op, got:\n{:?}", again);
    }

    #[test]
    fn sync_preserves_filled_values_and_is_idempotent() {
        let input = files(&[
            ("button.ccss", ".button {\n  @inject { color; background; }\n}\n"),
            ("themes.ccss", "@palette[dark] {\n  --button-color: #111;\n}\n"),
        ]);
        let changed = sync_sources(&input, &palette_config()).unwrap();
        let synced = &changed[0].1;
        assert!(synced.contains("--button-color: #111;"), "filled value lost:\n{synced}");
        assert!(synced.contains("--button-background: unset;"), "{synced}");

        // Re-running over the synced output is a no-op.
        let again = sync_sources(
            &files(&[
                ("button.ccss", ".button {\n  @inject { color; background; }\n}\n"),
                ("themes.ccss", synced),
            ]),
            &palette_config(),
        )
        .unwrap();
        assert!(again.is_empty(), "second sync should be a no-op, got:\n{:?}", again);
    }

    /// The author's own declarations carry no comment of their own: a block that an earlier sync
    /// wrote with a `/* constants */` label above them is written again without it, and a sync
    /// after that writes nothing.
    #[test]
    fn sync_writes_the_authors_own_declarations_with_no_label() {
        let button = ("button.ccss", ".button {\n  @inject { color; }\n}\n");
        let labelled = "@palette[dark] {\n  /* constants */\n  --color-accent: red;\n\n  \
                        /* button */\n  --button-color: var(--color-accent);\n}\n";
        let changed = sync_sources(
            &files(&[button, ("themes.ccss", labelled)]),
            &palette_config(),
        )
        .unwrap();
        assert_eq!(changed.len(), 1);
        assert_eq!(
            changed[0].1,
            "@palette[dark] {\n  --color-accent: red;\n\n  \
             /* button */\n  --button-color: var(--color-accent);\n}\n"
        );
        let again = sync_sources(
            &files(&[button, ("themes.ccss", changed[0].1.as_str())]),
            &palette_config(),
        )
        .unwrap();
        assert!(again.is_empty(), "{again:?}");
    }

    #[test]
    fn sync_keeps_author_constants_but_drops_unset_orphans() {
        let input = files(&[
            ("button.ccss", ".button {\n  @inject { color; }\n}\n"),
            (
                "themes.ccss",
                "@palette[dark] {\n  --color-accent: red;\n  --button-color: #111;\n  --button-background: unset;\n}\n",
            ),
        ]);
        let out = &sync_sources(&input, &palette_config()).unwrap()[0].1;
        assert!(out.contains("--color-accent: red;"), "author constant dropped:\n{out}");
        assert!(out.contains("--button-color: #111;"), "filled value lost:\n{out}");
        assert!(!out.contains("--button-background"), "unset orphan kept:\n{out}");
    }

    #[test]
    fn sync_drops_an_unset_orphan_when_a_var_is_unsubscribed() {
        // Only `color` is injected now; `--button-background` is an orphan, never filled in.
        let input = files(&[
            ("button.ccss", ".button {\n  @inject { color; }\n}\n"),
            ("themes.ccss", "@palette[dark] {\n  --button-color: #111;\n  --button-background: unset;\n}\n"),
        ]);
        let out = &sync_sources(&input, &palette_config()).unwrap()[0].1;
        assert!(out.contains("--button-color: #111;"), "{out}");
        assert!(!out.contains("--button-background"), "unset orphan not dropped:\n{out}");
    }

    /// Renaming an injected property (`color` to `background`) orphans the old name's var. Its
    /// value, filled in by hand, stays, among the author's own at the top of the block, to be
    /// moved to the new var; a sync after that writes nothing.
    #[test]
    fn sync_keeps_a_filled_value_when_its_injected_property_is_renamed() {
        let button = ("button.ccss", ".button {\n  @inject { background; }\n}\n");
        let before = "@palette[dark] {\n  --color-accent: red;\n\n  \
                      /* button */\n  --button-color: #111;\n}\n";
        let changed = sync_sources(
            &files(&[button, ("themes.ccss", before)]),
            &palette_config(),
        )
        .unwrap();
        assert_eq!(changed.len(), 1);
        assert_eq!(
            changed[0].1,
            "@palette[dark] {\n  --color-accent: red;\n  --button-color: #111;\n\n  \
             /* button */\n  --button-background: unset;\n}\n"
        );
        let again = sync_sources(
            &files(&[button, ("themes.ccss", changed[0].1.as_str())]),
            &palette_config(),
        )
        .unwrap();
        assert!(again.is_empty(), "{again:?}");
    }

    #[test]
    fn sync_drops_unset_vars_of_a_component_that_stopped_injecting() {
        // `button`'s last @inject went away; `status` still injects. Its `unset` var
        // goes; the one someone filled in by hand stays, as an author constant.
        let input = files(&[
            ("button.ccss", ".button {\n  color: red;\n}\n"),
            ("status.ccss", ".status {\n  @inject { color; }\n}\n"),
            (
                "themes.ccss",
                "@palette[dark] {\n  --button-color: unset;\n  --button-background: #222;\n  --status-color: #111;\n}\n",
            ),
        ]);
        let out = &sync_sources(&input, &palette_config()).unwrap()[0].1;
        assert!(
            !out.contains("--button-color"),
            "unset orphan kept:\n{out}"
        );
        assert!(
            out.contains("--button-background: #222;"),
            "filled value lost:\n{out}"
        );
        assert!(out.contains("--status-color: #111;"), "{out}");
    }

    #[test]
    fn sync_names_a_var_for_the_longest_component_button_beside_button_group() {
        // `button` injects; `button-group` doesn't. No `@inject` mints the
        // `--button-group-…` vars or `--button-old`: the unset ones go, the filled
        // one stays.
        let input = files(&[
            ("button.ccss", ".button {\n  @inject { color; }\n}\n"),
            ("button-group.ccss", ".button-group {\n  gap: 4px;\n}\n"),
            (
                "themes.ccss",
                "@palette[dark] {\n  --button-group-gap: 4px;\n  --button-group-color: unset;\n  --button-color: #111;\n  --button-old: unset;\n}\n",
            ),
        ]);
        let out = &sync_sources(&input, &palette_config()).unwrap()[0].1;
        assert!(
            out.contains("--button-group-gap: 4px;"),
            "filled var of button-group dropped:\n{out}"
        );
        assert!(
            !out.contains("--button-group-color"),
            "unset orphan kept:\n{out}"
        );
        assert!(out.contains("--button-color: #111;"), "{out}");
        assert!(!out.contains("--button-old"), "unset orphan kept:\n{out}");

        // The other way round: `button-group` injects, `button` doesn't.
        let input = files(&[
            ("button.ccss", ".button {\n  color: red;\n}\n"),
            (
                "button-group.ccss",
                ".button-group {\n  @inject { color; }\n}\n",
            ),
            (
                "themes.ccss",
                "@palette[dark] {\n  --button-color: unset;\n  --button-background: #333;\n  --button-group-color: #444;\n}\n",
            ),
        ]);
        let out = &sync_sources(&input, &palette_config()).unwrap()[0].1;
        assert!(
            !out.contains("--button-color"),
            "unset orphan kept:\n{out}"
        );
        assert!(
            out.contains("--button-background: #333;"),
            "filled value lost:\n{out}"
        );
        assert!(out.contains("--button-group-color: #444;"), "{out}");

        // Synced output is synced: a second run writes nothing.
        let again = files(&[
            ("button.ccss", ".button {\n  color: red;\n}\n"),
            (
                "button-group.ccss",
                ".button-group {\n  @inject { color; }\n}\n",
            ),
            ("themes.ccss", out),
        ]);
        assert!(sync_sources(&again, &palette_config()).unwrap().is_empty());
    }

    /// Sync `theme` beside `.button { @inject { background; color; } }` and `.card { @inject { color; } }`:
    /// its text after, which a second sync leaves as it is, and what was said.
    fn synced(theme: &str) -> (String, Vec<String>) {
        let input = |theme: &str| {
            files(&[
                ("button.ccss", ".button {\n  @inject { color; background; }\n}\n"),
                ("card.ccss", ".card {\n  @inject { color; }\n}\n"),
                ("toast.ccss", ".toast {\n  margin: 0;\n}\n"),
                ("themes.ccss", theme),
            ])
        };
        let done = super::sync_sources(&input(theme), &palette_config()).unwrap();
        let text = done.changed.first().map_or(theme, |(_, text)| text).to_string();
        let again = super::sync_sources(&input(&text), &palette_config()).unwrap();
        assert_eq!(again, Synced::default(), "a second sync of:\n{text}");
        (text, done.said)
    }

    /// Every comment stays with what it's on: the block, a declaration beside or under it, a
    /// component's section, the block's end. Sync writes the components' headers itself.
    #[test]
    fn sync_keeps_every_comment_with_what_its_on() {
        let (text, said) = synced(
            "@palette[dark] { /* night */
  /* Contrast is AA
     throughout. */

  // The brand's.
  --brand: #e8b; // from the logo
  /* card */
  --card-color: /* ink */ #ddd; /* on the sheet */ /* and the menu */

  /* The buttons are older. */
  /* button */
  /* hover too */
  --button-color: #111 /* text */;
  // To do: high contrast.
}
",
        );
        assert_eq!(
            text,
            "@palette[dark] { /* night */
  /* Contrast is AA
     throughout. */

  // The brand's.
  --brand: #e8b; // from the logo

  /* The buttons are older. */
  /* button */
  --button-background: unset;
  /* hover too */
  --button-color: #111 /* text */;

  /* card */
  /* ink */
  --card-color: #ddd; /* on the sheet */ /* and the menu */
  // To do: high contrast.
}
"
        );
        assert!(said.is_empty(), "{said:?}");
        // One in the header, and a block of comments alone.
        let (text, _) = synced("@palette /* the { of it */ [dark] {\n  /* fill these in */\n}\n");
        assert!(
            text.starts_with(
                "@palette /* the { of it */ [dark] {\n  /* fill these in */\n  /* button */\n"
            ),
            "{text}"
        );
    }

    /// A header is sync's only where it says just the component, or its variant and option, above
    /// one of their variables: an author's comment that starts as one does stays, and so does one
    /// for a component that injects nothing here.
    #[test]
    fn sync_takes_only_its_own_headers_out() {
        let (text, _) = synced(
            "@palette[dark] {
  /* gone */
  --gone-color: #333;

  /* toast - size - big */
  /* button */
  /* button - keep it calm */
  --button-background: #111;

  /* card */
}
",
        );
        assert_eq!(
            text,
            "@palette[dark] {
  /* gone */
  --gone-color: #333;

  /* toast - size - big */
  /* button */
  /* button - keep it calm */
  --button-background: #111;
  --button-color: unset;

  /* card */
  --card-color: unset;
}
"
        );
    }

    /// An `unset` variable no `@inject` mints stays if the author wrote a comment on it, and what's
    /// above the header of a component that has none now goes on its variable, or the block's end.
    #[test]
    fn sync_keeps_the_comments_of_what_goes() {
        let (text, said) = synced(
            "@palette[dark] {
  /* button */
  --button-background: #111;
  --button-border: unset; /* ask Sam */
  --button-color: #222;
  --button-margin: unset;

  /* card */
  --card-color: #333;

  /* Toasts float. */
  /* toast */
  --toast-color: #444;

  /* Not used yet. */
  /* toast - size - big */
  --toast-size-big-color: unset;
}
",
        );
        assert_eq!(
            text,
            "@palette[dark] {
  --button-border: unset; /* ask Sam */

  /* Toasts float. */
  /* toast */
  --toast-color: #444;

  /* button */
  --button-background: #111;
  --button-color: #222;

  /* card */
  --card-color: #333;

  /* Not used yet. */
}
"
        );
        assert_eq!(
            said,
            [
                "kept `--button-border`, `--toast-color` in @palette[dark], though no `@inject` mints them \
                 there any more: move any value you want to its new variable, then delete them",
                "removed `--button-margin`, `--toast-size-big-color` from @palette[dark]: still `unset`, \
                 and no `@inject` mints them there any more",
            ]
        );
    }

    /// A label over the author's own variables stays and nothing is said of them, though it says what
    /// their names start with, as a header does: here one names no component, and one (`toast`) a
    /// component that injects nothing.
    #[test]
    fn sync_keeps_a_label_that_reads_as_a_header() {
        let own = "  /* brand */\n  --brand-red: #f00;\n  --brand-blue: #00f;\n\n  /* space */\n  \
                   --space-1: 4px;\n\n  /* toast */\n  --toast-gap: 1px;\n\n";
        let (text, said) = synced(&format!("@palette[dark] {{\n{own}}}\n"));
        assert!(text.starts_with(&format!("@palette[dark] {{\n{own}  /* button */\n")), "{text}");
        assert_eq!(said, [""; 0]);
    }

    /// A blank line stays between two variables of the author's own; sync's groups have their own.
    #[test]
    fn sync_keeps_a_blank_line_between_the_authors_own() {
        let (text, _) = synced(
            "@palette[dark] {\n\n  --a: 1px;\n  --b: 2px;\n\n\n  --c: 3px; // c\n\n  --d: 4px;\n  /* button */\n  \
             --button-background: #111;\n\n  --button-color: #222;\n}\n",
        );
        assert_eq!(
            text,
            "@palette[dark] {\n  --a: 1px;\n  --b: 2px;\n\n  --c: 3px; // c\n\n  --d: 4px;\n\n  /* button */\n  \
             --button-background: #111;\n  --button-color: #222;\n\n  /* card */\n  --card-color: unset;\n}\n"
        );
    }

    /// Of a variable written twice the last value counts, and every comment stays.
    #[test]
    fn sync_keeps_the_comments_of_a_variable_written_twice() {
        let (text, _) = synced(
            "@palette[dark] {\n  /* one */\n  --card-color: #111; // two\n  /* three */\n  \
             --card-color: #222; // four\n}\n",
        );
        assert!(
            text.contains("  /* one */\n  // two\n  /* three */\n  --card-color: #222; // four\n"),
            "{text}"
        );
    }

    /// What was kept or removed is said once, for each variable with every block it's in; the
    /// author's own at the top of a block isn't news.
    #[test]
    fn sync_says_what_it_kept_and_removed_once() {
        let block = |variant: &str| {
            format!(
                "@palette[{variant}] {{\n  --brand: red;\n  --button-radius: 4px;\n\n  /* button */\n  \
                 --button-background: #111;\n  --button-border: #222;\n  --button-color: unset;\n\n  \
                 --toast-color: #333;\n}}\n"
            )
        };
        let (text, said) = synced(&format!("{}\n{}", block("dark"), block("light")));
        assert!(
            text.contains("  --button-radius: 4px;\n  --button-border: #222;\n  --toast-color: #333;\n\n"),
            "{text}"
        );
        assert_eq!(
            said,
            ["kept `--button-border`, `--toast-color` in @palette[dark], @palette[light], though no \
              `@inject` mints them there any more: move any value you want to its new variable, then \
              delete them"]
        );
    }

    /// A property that moves from an axis's variants to its constants: what a variant's block still
    /// sets beats the constant, so sync says so, whether or not it writes that block.
    #[test]
    fn sync_says_which_variants_beat_a_new_constant() {
        let card = ("card.ccss", ".card {\n  @inject { gap; margin; }\n}\n");
        let cozy = "@spacing[cozy] {\n  /* card */\n  --card-gap: 1px;\n  --card-margin: 2px;\n}\n";
        let says = "`--card-margin` in @spacing[cozy] beats @constants[spacing], which sets it now: \
                    delete it from the variant's block for the constant to show";
        for (constants, config, says) in [
            (
                "@constants[spacing] {\n}\n",
                r#"{ "spacing": { "properties": ["gap"], "constants": ["margin"] } }"#,
                vec![says.to_string()],
            ),
            // Nothing of the variants' is minted any more, so their blocks stay as written.
            (
                "@constants[spacing] {\n  /* card */\n  --card-gap: 3px;\n}\n",
                r#"{ "spacing": { "constants": ["gap", "margin"] } }"#,
                vec![says.to_string()],
            ),
            // The constant was there, and the variants' was managed until now.
            (
                "@constants[spacing] {\n  /* card */\n  --card-margin: 3px;\n}\n",
                r#"{ "spacing": { "properties": ["gap"], "constants": ["margin"] } }"#,
                vec![says.to_string()],
            ),
            // Both, on purpose.
            (
                "@constants[spacing] {\n}\n",
                r#"{ "spacing": { "properties": ["gap", "margin"], "constants": ["margin"] } }"#,
                vec![],
            ),
        ] {
            let config = ThemeConfig::from_json(config).unwrap();
            let input = files(&[card, ("cozy.ccss", cozy), ("constants.ccss", constants)]);
            let done = super::sync_sources(&input, &config).unwrap();
            assert_eq!(done.said, says, "{constants}");
            // Once.
            let mut after = input.clone();
            for (path, text) in done.changed {
                after.iter_mut().find(|(p, _)| *p == path).unwrap().1 = text;
            }
            assert_eq!(super::sync_sources(&after, &config).unwrap(), Synced::default());
        }
    }

    /// Whatever a block holds, in whatever order: every comment of the author's and every value is in
    /// it once after a sync, and a second sync changes and says nothing. The formatter and sync leave
    /// each other's text as it is. 1,000 blocks, the same at every run.
    #[test]
    fn sync_loses_no_comment_and_settles_at_once() {
        // xorshift64: the same numbers at every run.
        let mut state = 0x2026_1229_u64;
        let mut below = move |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % n as u64) as usize
        };
        const VARS: [&str; 9] = [
            "--button-color", "--button-background", "--button-border", "--card-color", "--card-gap",
            "--toast-color", "--gone-color", "--brand", "--toast-size-big-color",
        ];
        const HEADERS: [&str; 5] = ["button", "card", "toast", "gone", "toast - size - big"];
        for round in 0..1000 {
            let (mut body, mut mine) = (String::new(), Vec::new());
            for item in 0..below(12) {
                // What comes before it: its own line, a blank one above it, or the line it's on.
                body.push_str(["\n  ", "\n\n  ", " ", "\n"][below(4)]);
                match below(7) {
                    // A label that says what the variable under it starts with, as a header does.
                    6 => {
                        let label = format!("/* own{round}-{item} */");
                        body.push_str(&format!("{label}\n  --own{round}-{item}-a: #111;"));
                        mine.push(label);
                    }
                    0 => body.push_str(&format!("/* {} */", HEADERS[below(5)])),
                    1 | 2 => {
                        let note = format!("note {round}.{item} é");
                        // One after a declaration with no `;` would be in its value.
                        let text = match below(4) {
                            0 => format!("// {note}\n"),
                            1 => format!("/* {note}\n   on */"),
                            _ => format!("/* {note} */"),
                        };
                        body.push_str(&text);
                        mine.push(note);
                    }
                    _ => {
                        let note = format!("note {round}.{item} in");
                        let var = VARS[below(9)];
                        body.push_str(&match below(5) {
                            0 => {
                                mine.push(note.clone());
                                format!("{var}: /* {note} */ #111;")
                            }
                            1 => {
                                mine.push(note.clone());
                                format!("{var} /* {note} */: #222;")
                            }
                            2 => {
                                mine.push(note.clone());
                                format!("{var}: unset /* {note} */;")
                            }
                            3 => format!("{var}: unset;"),
                            _ => format!("{var}: #{round:06};"),
                        });
                    }
                }
            }
            let block = format!("@palette[dark] {{{body}\n}}\n");
            let (text, said) = synced(&block);
            assert!(!said.iter().any(|line| line.contains("--own")), "{said:?} of:\n{block}");
            // Once formatted and synced again, neither the formatter nor sync changes it.
            let format = |text: &str| crate::format::format_ccss(text).unwrap();
            let (settled, _) = synced(&format(&text));
            assert_eq!(format(&settled), settled, "of:\n{block}\nsynced:\n{text}");
            for note in mine {
                assert_eq!(text.matches(&note).count(), 1, "'{note}' of:\n{block}\nin:\n{text}");
            }
        }
    }

    #[test]
    fn sync_leaves_a_variant_block_alone_when_its_axis_routes_to_constants() {
        // `shadows` sends every token to its constants block (`:root`). A variant
        // block's `unset` beats it (`:root[data-theme-shadows="none"]`), keeping the
        // shadow off in that variant: it isn't an orphan, and stays.
        let cfg =
            ThemeConfig::from_json(r#"{ "shadows": { "constants": ["box-shadow"] } }"#).unwrap();
        let input = files(&[
            ("button.ccss", ".button {\n  @inject { box-shadow; }\n}\n"),
            (
                "shadows.ccss",
                "@constants[shadows] {\n  /* button */\n  --button-box-shadow: 0 1px black;\n}\n\n@shadows[none] {\n  --button-box-shadow: unset;\n}\n",
            ),
        ]);
        assert!(sync_sources(&input, &cfg).unwrap().is_empty());
    }

    #[test]
    fn sync_leaves_unmanaged_axis_untouched() {
        // No property routes to `spacing`, so its hand-authored block is preserved.
        let cfg = ThemeConfig::from_json(r#"{ "palette": ["color"], "spacing": ["gap"] }"#).unwrap();
        let input = files(&[
            ("button.ccss", ".button {\n  @inject { color; }\n}\n"),
            ("themes.ccss", "@spacing[dark] {\n  --hand-written: 8px;\n}\n"),
        ]);
        let changed = sync_sources(&input, &cfg).unwrap();
        assert!(changed.is_empty(), "unmanaged axis block was modified: {:?}", changed);
    }

    #[test]
    fn sync_reports_uncovered_property() {
        let input = files(&[("button.ccss", ".button {\n  @inject { gap; }\n}\n")]);
        let errs = sync_sources(&input, &palette_config()).unwrap_err();
        assert!(errs[0].contains("'gap'"), "{:?}", errs);
    }

    fn spacing_constants_config() -> ThemeConfig {
        // gap → variants only, margin → constants only, padding → both.
        ThemeConfig::from_json(
            r#"{ "spacing": { "properties": ["gap", "padding"], "constants": ["padding", "margin"] } }"#,
        )
        .unwrap()
    }

    #[test]
    fn render_constants_block_heads_with_its_axis() {
        let groups = vec![ComponentGroup {
            component: "card".into(),
            group: None,
            vars: vec!["--card-margin".into()],
        }];
        let out = render_block("@constants[spacing] {}", &groups, &none()).text;
        assert!(out.starts_with("@constants[spacing] {"), "{out}");
        assert!(out.contains("--card-margin: unset;"), "{out}");
    }

    #[test]
    fn sync_routes_constants_and_variables_to_separate_blocks() {
        let input = files(&[
            ("card.ccss", ".card {\n  @inject { gap; padding; margin; }\n}\n"),
            ("themes.ccss", "@spacing[cozy] {\n}\n\n@constants[spacing] {\n}\n"),
        ]);
        let out = &sync_sources(&input, &spacing_constants_config()).unwrap()[0].1;

        // Variant block: gap (variants-only) + padding (both); NOT margin.
        let variant = &out[out.find("@spacing[cozy]").unwrap()..out.find("@constants[spacing]").unwrap()];
        assert!(variant.contains("--card-gap: unset;"), "variant missing gap:\n{out}");
        assert!(variant.contains("--card-padding: unset;"), "variant missing padding:\n{out}");
        assert!(!variant.contains("--card-margin"), "margin must not be in variant block:\n{out}");

        // Constants block: margin (constants-only) + padding (both); NOT gap.
        let consts = &out[out.find("@constants[spacing]").unwrap()..];
        assert!(consts.contains("--card-margin: unset;"), "constants missing margin:\n{out}");
        assert!(consts.contains("--card-padding: unset;"), "constants missing padding:\n{out}");
        assert!(!consts.contains("--card-gap"), "gap must not be in constants block:\n{out}");
    }

    #[test]
    fn sync_preserves_filled_constants_values_idempotently() {
        // Sync must preserve a filled value in `@constants[spacing]`, and be a no-op on a
        // second run.
        let cfg = spacing_constants_config();
        let input = files(&[
            ("card.ccss", ".card {\n  @inject { margin; }\n}\n"),
            ("themes.ccss", "@constants[spacing] {\n  --card-margin: 8px;\n}\n"),
        ]);
        let synced = &sync_sources(&input, &cfg).unwrap()[0].1;
        assert!(synced.contains("@constants[spacing] {"), "block not kept:\n{synced}");
        assert!(synced.contains("--card-margin: 8px;"), "filled value lost:\n{synced}");

        let again = sync_sources(
            &files(&[
                ("card.ccss", ".card {\n  @inject { margin; }\n}\n"),
                ("themes.ccss", synced),
            ]),
            &cfg,
        )
        .unwrap();
        assert!(again.is_empty(), "second sync should be a no-op, got:\n{:?}", again);
    }

    #[test]
    fn sync_leaves_constants_block_untouched_when_axis_has_no_constant_tokens() {
        // `gap` routes only to variants, so the spacing constants block has no
        // managed tokens and a hand-authored block is preserved.
        let cfg = ThemeConfig::from_json(
            r#"{ "spacing": { "properties": ["gap"] } }"#,
        )
        .unwrap();
        let input = files(&[
            ("card.ccss", ".card {\n  @inject { gap; }\n}\n"),
            ("themes.ccss", "@constants[spacing] {\n  --hand-written: 1;\n}\n"),
        ]);
        let changed = sync_sources(&input, &cfg).unwrap();
        assert!(
            changed.iter().all(|(_, s)| s.contains("--hand-written: 1;")),
            "unmanaged constants block was modified: {:?}",
            changed
        );
    }

    /// Theme sync from a build's own lowering ([`sync_from_build`]) against its own parse and
    /// lowering ([`sync_sources`]): the same changes, or the same errors.
    fn synced_both_ways(
        input: &[(PathBuf, String)],
        cfg: &ThemeConfig,
    ) -> Result<Vec<(PathBuf, String)>, Vec<String>> {
        let own = super::sync_sources(input, cfg);
        let build = crate::module_loader::build_global(input, &Default::default()).expect("the fixture builds");
        assert_eq!(sync_from_build(input, &build, cfg), own, "{input:?}");
        own.map(|synced| synced.changed)
    }

    #[test]
    fn sync_from_build_changes_what_sync_sources_changes() {
        let button = ".button {\n  @inject { color; background; }\n  svg { @inject { width; } }\n  @variants {\n    variant { caution { @inject { border-color; } } }\n    size { caution { @inject { gap; } } }\n  }\n}\n";
        let wide = ThemeConfig::from_json(
            r#"{ "palette": ["background", "color", "border-color"], "spacing": { "properties": ["gap", "width"], "constants": ["width", "margin"] } }"#,
        )
        .unwrap();
        // Empty blocks filled; a filled value kept; a component that stopped injecting loses its
        // unset var and keeps its filled one; a token of no component dropped; constants and
        // variants of one axis; an unmanaged axis left alone.
        let themes = "@palette[dark] {\n  --button-color: #111;\n  --card-color: unset;\n  --card-background: #222;\n  --gone-color: unset;\n}\n\n@palette[light] {\n}\n\n@constants[spacing] {\n}\n\n@spacing[dense] {\n  --button-size-caution-gap: 2px;\n}\n\n@corners[round] {\n  --hand: 4px;\n}\n";
        let card = ".card {\n  @inject { margin; }\n}\n";
        let input = files(&[
            ("button.ccss", button),
            ("card.ccss", card),
            ("themes.ccss", themes),
        ]);
        let changed = synced_both_ways(&input, &wide).unwrap();
        assert_eq!(changed.len(), 1, "{changed:?}");
        // Synced: a second run changes nothing, both ways.
        let again = files(&[
            ("button.ccss", button),
            ("card.ccss", card),
            ("themes.ccss", &changed[0].1),
        ]);
        assert!(synced_both_ways(&again, &wide).unwrap().is_empty());

        for (input, cfg) in [
            (
                files(&[
                    (
                        "button.ccss",
                        ".button {\n  @inject { color; background; }\n}\n",
                    ),
                    ("themes.ccss", "@palette[dark] {\n}\n"),
                ]),
                palette_config(),
            ),
            (
                files(&[
                    (
                        "card.ccss",
                        ".card {\n  @inject { margin; gap; padding; }\n}\n",
                    ),
                    (
                        "themes.ccss",
                        "@constants[spacing] {\n  --card-margin: 8px;\n}\n\n@spacing[dense] {\n}\n",
                    ),
                ]),
                spacing_constants_config(),
            ),
            (
                files(&[("button.ccss", ".button {\n  @inject { color; }\n}\n")]),
                palette_config(),
            ),
        ] {
            assert!(!synced_both_ways(&input, &cfg).unwrap().is_empty() || input.len() == 1);
        }
        // A property no axis takes: the same error both ways.
        let input = files(&[("button.ccss", ".button {\n  @inject { gap; }\n}\n")]);
        assert!(synced_both_ways(&input, &palette_config()).is_err());
    }

    #[test]
    fn desired_var_set_flattens_groups() {
        let groups = vec![
            ComponentGroup { component: "a".into(), group: None, vars: vec!["--a-x".into()] },
            ComponentGroup { component: "b".into(), group: None, vars: vec!["--b-y".into(), "--b-z".into()] },
        ];
        let set = desired_var_set(&groups);
        assert!(set.contains("--a-x") && set.contains("--b-y") && set.contains("--b-z"));
        assert_eq!(set.len(), 3);
    }
}
