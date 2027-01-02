//! The language server for `.ccss` (`ccss --lsp`), which every editor starts.
//!
//! Reuses the daemon's [`IncrementalProject`] for the project symbol inventory
//! (component names, custom properties, theme axes — see [`crate::symbols`]) and
//! the static CSS vocabulary in [`crate::css_vocab`]. The JSON-RPC framing
//! (`Content-Length` headers + JSON bodies over stdio) is written here, to avoid an
//! lsp-server/lsp-types dependency; `serde_json` reads and writes the bodies.
//!
//! Capabilities: full-document sync, `textDocument/completion`, `textDocument/hover`,
//! `textDocument/definition`, `textDocument/documentColor`, `textDocument/publishDiagnostics`,
//! `textDocument/codeAction`, `textDocument/formatting`, `textDocument/references`,
//! `textDocument/rename`, `textDocument/documentSymbol` and `workspace/symbol`. What the first five
//! say of a custom property they say of one that a reference sheet declares too
//! ([`Server::declarations`]), and completion, hover and definition say of a reference sheet's classes
//! what they say of the project's. A generator's names (Tailwind's utilities and variants) are
//! completed from the list the Vite plugin wrote ([`crate::names`]): the server runs no generator.
//! The diagnostics are the compiler's own: after each change the server builds the project as
//! `ccss --build` does and publishes its parse errors, its warnings and its build errors, among
//! them a `var()` that names a custom property declared in no `.ccss` file and no reference sheet
//! ([`crate::references`]). Each one that names a replacement ("did you mean `x`?") or says a `;`
//! is missing or ends nothing has a quick fix that makes the change. What reading a `ccss.json`'s reference
//! sheets says (a sheet not found, a pinned sheet's package at another version) is published on
//! that `ccss.json`.
//!
//! No editor says when a `ccss.json`, a reference sheet or a generator's list changes, so while
//! nothing arrives the server looks at their times ([`LOOK_EVERY`]).
//!
//! A file follows the `resolution` of the `ccss.json` nearest above it ([`Resolution`]). The
//! global files are built together, as above; each scoped file is checked with only the files
//! it imports, as `ccss <file>` checks it, and its `@compose` completion, hover and definition
//! reach only those files' classes.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, SystemTime};

use lightningcss::traits::Parse;
use lightningcss::values::color::{CssColor, RGBA};
use pest::Parser;
use serde_json::{json, Value};

use crate::atomize::Reach;
use crate::config::Resolution;
use crate::css_vocab;
use crate::incremental::IncrementalProject;
use crate::index::{Def, DefKind, FileIndex, Ref, RefKind, SymbolAt, VarDecl, VarSource};
use crate::names::{nearness, Names};
use crate::outside::Shown;
use crate::references::References;
use crate::symbols::ProjectSymbols;
use crate::{CCSSDocument, CCSSParser, Rule};

// ── completion context ───────────────────────────────────────────────────────

/// What the cursor sits in, deciding which symbol list to complete from. Derived
/// lexically from the text preceding the cursor — robust to half-typed input the
/// grammar can't parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompletionContext {
    /// Inside `@compose { … }` — complete component class names.
    Compose,
    /// Inside `@inject { … }` — complete CSS property names.
    Inject,
    /// Inside a `var( … )` call — complete declared custom properties.
    Var,
    /// Inside `@<axis>[ … ]` — complete that axis's variants.
    AxisVariant(String),
    /// Property position (left of `:`) in a normal rule body — CSS properties.
    Property,
    /// Value position (right of `:`) in a normal rule body — CSS-wide keywords.
    Value,
    /// Nothing useful to offer.
    None,
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

/// True when the cursor sits inside an unclosed `var(` on the current value.
/// Scans backward, stopping at a statement/block boundary so a `var()` on an
/// earlier line never leaks into this context.
fn in_unclosed_var(before: &str) -> bool {
    let b = before.as_bytes();
    let mut depth = 0i32;
    let mut i = b.len();
    while i > 0 {
        i -= 1;
        match b[i] {
            b')' => depth += 1,
            b'(' => {
                if depth == 0 {
                    let end = i;
                    let mut k = i;
                    while k > 0 && is_ident_byte(b[k - 1]) {
                        k -= 1;
                    }
                    return &before[k..end] == "var";
                }
                depth -= 1;
            }
            b'{' | b'}' | b';' => return false,
            _ => {}
        }
    }
    false
}

/// If the cursor is inside `@<axis>[ … ]`, return the axis name.
fn in_axis_bracket(before: &str) -> Option<String> {
    let b = before.as_bytes();
    let mut i = b.len();
    while i > 0 {
        i -= 1;
        match b[i] {
            b']' | b'{' | b'}' | b';' => return None,
            b'[' => {
                let end = i;
                let mut k = i;
                while k > 0 && is_ident_byte(b[k - 1]) {
                    k -= 1;
                }
                let name = &before[k..end];
                if k > 0 && b[k - 1] == b'@' && !name.is_empty() {
                    return Some(name.to_string());
                }
                return None;
            }
            _ => {}
        }
    }
    None
}

/// The kind of `{ … }` block the cursor's nearest enclosing brace opens.
enum Block {
    Compose,
    Inject,
    Rule,
}

/// Walk back to the nearest unclosed `{` and classify it by the keyword/selector
/// immediately preceding it. `None` ⇒ the cursor is at the top level.
fn enclosing_block(before: &str) -> Option<Block> {
    let b = before.as_bytes();
    let mut depth = 0i32;
    let mut i = b.len();
    while i > 0 {
        i -= 1;
        match b[i] {
            b'}' => depth += 1,
            b'{' => {
                if depth == 0 {
                    let mut k = i;
                    while k > 0 && (b[k - 1] as char).is_whitespace() {
                        k -= 1;
                    }
                    let end = k;
                    while k > 0 && (is_ident_byte(b[k - 1]) || b[k - 1] == b'@') {
                        k -= 1;
                    }
                    return Some(match &before[k..end] {
                        "@compose" => Block::Compose,
                        "@inject" => Block::Inject,
                        _ => Block::Rule,
                    });
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    None
}

/// Inside a rule body, true when the cursor is at property position (left of the
/// declaration's `:`). False once a `:` has been typed for this declaration.
fn at_property_position(before: &str) -> bool {
    for ch in before.bytes().rev() {
        match ch {
            b':' => return false,
            b';' | b'{' | b'}' => return true,
            _ => {}
        }
    }
    true
}

/// Classify the completion context from the document text and a byte offset.
pub fn classify(text: &str, offset: usize) -> CompletionContext {
    let offset = offset.min(text.len());
    let before = &text[..offset];

    if in_unclosed_var(before) {
        return CompletionContext::Var;
    }
    let block = enclosing_block(before);
    // A class can start as an axis does (`@max-[600px]:p-4`).
    if !matches!(block, Some(Block::Compose))
        && let Some(axis) = in_axis_bracket(before)
    {
        return CompletionContext::AxisVariant(axis);
    }
    match block {
        Some(Block::Compose) => CompletionContext::Compose,
        Some(Block::Inject) => CompletionContext::Inject,
        Some(Block::Rule) => {
            if at_property_position(before) {
                CompletionContext::Property
            } else {
                CompletionContext::Value
            }
        }
        None => CompletionContext::None,
    }
}

/// Start byte offset of the identifier token the cursor is editing (scanning back
/// over `[A-Za-z0-9_-]`), used to build the replace range so `--var-names` and
/// `kebab-props` are replaced whole rather than appended to.
fn token_start(text: &str, offset: usize) -> usize {
    let b = text.as_bytes();
    let mut k = offset.min(b.len());
    while k > 0 && is_ident_byte(b[k - 1]) {
        k -= 1;
    }
    k
}

/// Start byte offset of the class of a `@compose` the cursor is in: back over any character one can
/// have (`hover:bg-red-500/20`, `w-[13px]`), as the grammar's `compose_token` takes them.
fn class_start(text: &str, offset: usize) -> usize {
    let stop = |c: char| c.is_whitespace() || ";{}".contains(c);
    let before = &text[..offset.min(text.len())];
    before.rfind(stop).map_or(0, |i| i + 1)
}

/// LSP completion item kinds (subset of the spec's numeric enum).
mod kind {
    pub const PROPERTY: i64 = 10;
    pub const VARIABLE: i64 = 6;
    pub const CLASS: i64 = 7;
    pub const KEYWORD: i64 = 14;
    pub const VALUE: i64 = 12;
    pub const COLOR: i64 = 16;
    pub const CONSTANT: i64 = 21;
}

/// Build the list of completion labels (+ kinds) for a context.
fn candidates(ctx: &CompletionContext, syms: &ProjectSymbols) -> Vec<(String, i64)> {
    match ctx {
        CompletionContext::Var => {
            syms.custom_props.iter().map(|v| (v.clone(), kind::VARIABLE)).collect()
        }
        CompletionContext::Inject | CompletionContext::Property => {
            css_vocab::CSS_PROPERTIES.iter().map(|p| (p.to_string(), kind::PROPERTY)).collect()
        }
        CompletionContext::Value => {
            css_vocab::CSS_GLOBAL_VALUES.iter().map(|v| (v.to_string(), kind::CONSTANT)).collect()
        }
        CompletionContext::AxisVariant(axis) => syms
            .axes
            .iter()
            .find(|(a, _)| a == axis)
            .map(|(_, vs)| vs.iter().map(|v| (v.clone(), kind::VALUE)).collect())
            .unwrap_or_default(),
        // Classes are completed by themselves ([`Server::complete_class`]).
        CompletionContext::Compose | CompletionContext::None => Vec::new(),
    }
}

// ── text position helpers (UTF-16, per LSP spec) ─────────────────────────────

/// Convert an LSP `(line, character)` position (character = UTF-16 code units)
/// into a byte offset into `text`. Clamps past-end positions to the text length.
fn position_to_offset(text: &str, line: u64, character: u64) -> usize {
    let mut idx = 0usize; // byte index of current line start
    for (cur_line, l) in (0u64..).zip(text.split_inclusive('\n')) {
        if cur_line == line {
            // Walk this line counting UTF-16 units up to `character`.
            let mut u16s = 0u64;
            for (b, ch) in l.char_indices() {
                if u16s >= character {
                    return idx + b;
                }
                u16s += ch.len_utf16() as u64;
            }
            return idx + l.trim_end_matches('\n').len();
        }
        idx += l.len();
    }
    text.len()
}

/// Inverse of [`position_to_offset`]: byte offset → `(line, character)`.
fn offset_to_position(text: &str, offset: usize) -> (u64, u64) {
    let offset = offset.min(text.len());
    let mut line = 0u64;
    let mut line_start = 0usize;
    for (i, b) in text.bytes().enumerate() {
        if i >= offset {
            break;
        }
        if b == b'\n' {
            line += 1;
            line_start = i + 1;
        }
    }
    let character = text[line_start..offset].chars().map(|c| c.len_utf16() as u64).sum();
    (line, character)
}

/// Where byte `at` of `from` is in `to`, another text of the same file: the editor's and the last that
/// parsed, either way round. What's before their first difference, or after their last, is where it
/// was; a line between the two is found by its text, where each has it once. `None` for a place
/// that's in neither, and for one where the name isn't the same in both.
fn carried(from: &str, to: &str, at: usize) -> Option<usize> {
    let same = |(a, b): &(&u8, &u8)| a == b;
    let (a, b) = (from.as_bytes(), to.as_bytes());
    let before = a.iter().zip(b).take_while(same).count();
    let after = a[before..].iter().rev().zip(b[before..].iter().rev()).take_while(same).count();
    // A place where text was only put in is both: the name there says which.
    let first = (at <= before).then_some(at);
    let last = (at >= from.len() - after).then(|| at + to.len() - from.len());
    let line = || {
        let start = from[..at].rfind('\n').map_or(0, |n| n + 1);
        let line = from[start..].split('\n').next()?;
        let only = |text: &str| {
            let mut next = 0;
            let mut starts = text.split('\n').filter_map(|l| {
                let start = next;
                next += l.len() + 1;
                (l == line).then_some(start)
            });
            starts.next().filter(|_| starts.next().is_none())
        };
        only(from)?;
        Some(only(to)? + (at - start))
    };
    let name = crate::index::name_at(from, at);
    let has = |there: &usize| crate::index::name_at(to, *there) == name;
    first.filter(has).or(last.filter(has)).or_else(|| line().filter(has))
}

// ── server state + JSON-RPC loop ─────────────────────────────────────────────

/// The project's `.ccss` files, in two parts by the `resolution` of their `ccss.json`
/// ([`Server::resolution_of`]). A file whose text has never parsed is in neither.
struct Files {
    /// The files in global resolution, built together as `ccss --build` builds them.
    global: IncrementalProject,
    /// The files in scoped resolution, each read and indexed but never built with the others:
    /// each is checked with only the files it imports ([`Server::check_scoped`]).
    scoped: IncrementalProject,
}

impl Files {
    fn part_mut(&mut self, resolution: Resolution) -> &mut IncrementalProject {
        match resolution {
            Resolution::Global => &mut self.global,
            Resolution::Scoped => &mut self.scoped,
        }
    }

    /// The part that holds `path`, if either does.
    fn holding(&self, path: &Path) -> Option<&IncrementalProject> {
        [&self.global, &self.scoped].into_iter().find(|part| part.file_source(path).is_some())
    }

    fn is_scoped(&self, path: &Path) -> bool {
        self.scoped.file_source(path).is_some()
    }

    /// Stage `text` as `path`'s in the part for `resolution` ([`IncrementalProject::set_file`]),
    /// after moving the file there from the other part if it's in that one ([`Self::place`]).
    fn set_file(
        &mut self,
        path: PathBuf,
        text: String,
        resolution: Resolution,
    ) -> Result<(), Vec<String>> {
        self.place(&path, resolution);
        self.part_mut(resolution).set_file(path, text)
    }

    /// Move `path` into the part for `resolution` if it's in the other, with its last text that
    /// parsed.
    fn place(&mut self, path: &Path, resolution: Resolution) {
        let (to, from) = match resolution {
            Resolution::Global => (&mut self.global, &mut self.scoped),
            Resolution::Scoped => (&mut self.scoped, &mut self.global),
        };
        if let Some(source) = from.file_source(path).map(str::to_string) {
            from.remove_file(path);
            // It parsed in the other part, so it parses in this one.
            let _ = to.set_file(path.to_path_buf(), source);
        }
    }

    /// Forget the file at `path`; whether either part held it.
    fn remove_file(&mut self, path: &Path) -> bool {
        let held = self.holding(path).is_some();
        self.global.remove_file(path);
        self.scoped.remove_file(path);
        held
    }

    /// Every file either part holds.
    fn paths(&self) -> Vec<PathBuf> {
        let mut paths = self.global.cached_paths();
        paths.extend(self.scoped.cached_paths());
        paths
    }

    fn file_source(&self, path: &Path) -> Option<&str> {
        self.holding(path)?.file_source(path)
    }

    fn file_index(&self, path: &Path) -> Option<&FileIndex> {
        self.holding(path)?.file_index(path)
    }

    /// The theme tokens the file at `path` mints, as its build mints them: a global file's with
    /// every global file's class names ([`IncrementalProject::injected`]), a scoped file's with
    /// none but its own, as `ccss <file>` lowers it ([`Server::check_scoped`]).
    fn injected(&self, path: &Path) -> Vec<crate::lower::InjectedToken> {
        if !self.is_scoped(path) {
            return self.global.injected(path);
        }
        let Some(src) = self.scoped.file_source(path) else { return Vec::new() };
        let Ok(doc) = CCSSDocument::parse(src) else { return Vec::new() };
        crate::lower::injected(doc, &HashSet::new())
    }

    fn warnings(&self, path: &Path) -> &[String] {
        self.holding(path).map_or(&[], |part| part.warnings(path))
    }

    /// The custom properties declared in either part: a custom property is read wherever its
    /// declaration's CSS is loaded, whatever a file imports.
    fn declared_vars(&self) -> HashSet<String> {
        let mut declared = self.global.declared_vars();
        declared.extend(self.scoped.declared_vars());
        declared
    }
}

/// Each custom property a file's `var()` can name, with each of its declarations and the file
/// that's in ([`Server::declarations`]).
type Declarations<'a> = HashMap<&'a str, Vec<(&'a Path, &'a VarDecl)>>;

/// The colors of custom properties, each worked out once.
struct Colors<'a> {
    declared: &'a Declarations<'a>,
    known: HashMap<&'a str, Option<RGBA>>,
}

impl<'a> Colors<'a> {
    fn new(declared: &'a Declarations<'a>) -> Self {
        Colors { declared, known: HashMap::new() }
    }

    /// The color `name` is, where every value it's declared with is that color. `None` where one
    /// isn't a color, or two differ (a theme's variants): no one swatch is right for it. A value
    /// that is only another property's `var()` is that property's color; `unset` and an
    /// `@property` rule with no initial value say nothing.
    fn of(&mut self, name: &str) -> Option<RGBA> {
        let (&name, decls) = self.declared.get_key_value(name)?;
        if let Some(known) = self.known.get(name) {
            return *known;
        }
        // Until it's known it has none, so a property declared as itself ends here.
        self.known.insert(name, None);
        let mut color = None;
        for (_, decl) in decls {
            let value = decl.value.trim();
            if value.is_empty() || value == "unset" {
                continue;
            }
            let this = match only_var(value) {
                Some(other) => self.of(other)?,
                None => srgb(value)?,
            };
            if color.is_some_and(|color| color != this) {
                return None;
            }
            color = Some(this);
        }
        self.known.insert(name, color);
        color
    }
}

/// The custom property `value` names, where it's one `var()` with no fallback and nothing else.
fn only_var(value: &str) -> Option<&str> {
    let name = value.strip_prefix("var(")?.strip_suffix(')')?.trim();
    (name.starts_with("--") && name.bytes().all(is_ident_byte)).then_some(name)
}

/// The sRGB color of the CSS color `value`, the nearest where sRGB hasn't got it. `None` where it
/// isn't one color by itself: not a color, `currentColor`, a system color, a `light-dark()`.
fn srgb(value: &str) -> Option<RGBA> {
    match CssColor::parse_string(value).ok()?.to_rgb().ok()? {
        CssColor::RGBA(color) => Some(color),
        _ => None,
    }
}

/// `color` as `#rrggbb`, or `rgba(r, g, b, a)` where it isn't opaque: the forms VS Code reads a
/// completion's swatch from.
fn color_text(color: RGBA) -> String {
    let RGBA { red, green, blue, alpha } = color;
    match alpha {
        255 => format!("#{red:02x}{green:02x}{blue:02x}"),
        _ => format!("rgba({red}, {green}, {blue}, {:.2})", f32::from(alpha) / 255.0),
    }
}

/// LSP's error code for a request that was understood and can't be done.
const REQUEST_FAILED: i64 = -32803;

/// How long the server waits for a message before it looks for a change to the files no editor
/// says have changed ([`Server::references_changed`]): a stat of each.
const LOOK_EVERY: Duration = Duration::from_millis(500);

/// How many classes from outside the project a completion holds. A client asks again as more is
/// typed.
const OUTSIDE_LIMIT: usize = 200;

/// How many lines of a class's rules hover shows.
const RULES_SHOWN: usize = 40;

struct Server {
    files: Files,
    /// Each `ccss.json` read, with the time it was last changed when read and its `resolution`
    /// ([`Self::resolution_of`]).
    configs: HashMap<PathBuf, (Option<SystemTime>, Resolution)>,
    /// Open document text, keyed by absolute path — the authoritative buffer
    /// contents the editor is showing (may differ from disk while editing).
    docs: HashMap<PathBuf, String>,
    /// The parse errors of each file whose latest text doesn't parse. The project keeps that
    /// file's last text that parsed, so the build goes on with it.
    parse_errors: HashMap<PathBuf, Vec<String>>,
    /// The diagnostics last published for each file that has some. A file's diagnostics are
    /// published again only when they differ, and a file leaves this map when an empty list
    /// clears it in the editor.
    published: HashMap<PathBuf, Vec<Value>>,
    /// Each scoped file's last check ([`Self::check_scoped`]), its answer while every text it
    /// read reads the same ([`Self::still_reads`]).
    scoped_checks: HashMap<PathBuf, ScopedCheck>,
    /// The reference sheets of each `ccss.json` that governs a file ([`Self::config_of`]), as last
    /// read ([`Self::refresh_references`]).
    references: HashMap<PathBuf, References>,
    /// The list of names of each generator of [`Self::references`], by its file, with the time that
    /// was last changed when read; `None` for one not written yet.
    names: HashMap<PathBuf, (Option<SystemTime>, Option<Names>)>,
    /// The folder whose `.ccss` files are the project's: the workspace's, or `--src-dir`.
    root: Option<PathBuf>,
    /// The column the formatter breaks a long list at ([`crate::format::format_ccss_with_width`]).
    print_width: usize,
    out: io::Stdout,
}

/// A scoped file's check: what it found, and what it read to find it.
struct ScopedCheck {
    /// Each error or warning, as `<path>:<line>:<column>: <message>`, with its severity.
    found: Vec<(String, u8)>,
    /// Each file the check read, with the hash of the text it read ([`IncrementalProject::
    /// hash_source`]), or `None` where it couldn't read one: the file itself, then the files it
    /// imports, directly or through them. Its imports are in its text, so while these texts are
    /// the same, the check reads the same files and finds the same.
    read: Vec<(PathBuf, Option<u64>)>,
}

/// What find-references and rename follow: a name, everywhere it's written.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Named {
    Class(String),
    /// A custom property.
    Property(String),
    /// A theme's variant.
    Variant { axis: String, name: String },
}

impl Named {
    fn name(&self) -> &str {
        match self {
            Named::Class(name) | Named::Property(name) | Named::Variant { name, .. } => name,
        }
    }
}

/// A place one is written, and whether it's defined or declared there.
struct Place {
    path: PathBuf,
    span: crate::ast::Span,
    declares: bool,
}

/// LSP `DiagnosticSeverity` values.
mod severity {
    pub const ERROR: u8 = 1;
    pub const WARNING: u8 = 2;
    pub const INFORMATION: u8 = 3;
}

impl Server {
    fn new(print_width: usize) -> Self {
        Server {
            files: Files { global: IncrementalProject::new(), scoped: IncrementalProject::new() },
            configs: HashMap::new(),
            docs: HashMap::new(),
            parse_errors: HashMap::new(),
            published: HashMap::new(),
            scoped_checks: HashMap::new(),
            references: HashMap::new(),
            names: HashMap::new(),
            root: None,
            print_width,
            out: io::stdout(),
        }
    }

    /// Stage a file's text, the editor's, into the project. [`Self::refresh`] then publishes the
    /// diagnostics of every file whose diagnostics may have changed.
    fn ingest(&mut self, path: PathBuf, text: String) {
        let resolution = self.resolution_of(&path);
        match self.files.set_file(path.clone(), text.clone(), resolution) {
            Ok(()) => {
                self.parse_errors.remove(&path);
            }
            Err(errs) => {
                self.parse_errors.insert(path.clone(), errs);
            }
        }
        self.docs.insert(path, text);
    }

    /// The editor closed the file at `path`: what's on disk is its text again.
    fn close(&mut self, path: PathBuf) {
        self.docs.remove(&path);
        self.parse_errors.remove(&path);
        self.read_closed([path]);
    }

    /// Read again the project's files that no editor has open, new ones among them, so what another
    /// program did to them (a `git checkout`) is seen. Whether anything the project holds, or a file's
    /// parse errors, changed.
    fn read_project(&mut self) -> bool {
        let mut paths = self.root.as_deref().map(crate::references::project_sheets).unwrap_or_default();
        paths.extend(self.files.paths());
        paths.extend(self.parse_errors.keys().cloned());
        paths.sort();
        paths.dedup();
        self.read_closed(paths)
    }

    /// [`Self::read_project`] at a save, of the files the project knows alone: searching its folders
    /// takes longer than the rest of the save in a repository that builds into one (`target/`). Where
    /// one of them is gone it may have another name now, so the folders are searched.
    fn read_known(&mut self) {
        let mut paths = self.files.paths();
        paths.extend(self.parse_errors.keys().cloned());
        paths.retain(|path| !self.docs.contains_key(path));
        paths.sort();
        paths.dedup();
        if paths.iter().all(|path| path.exists()) {
            self.read_closed(paths);
        } else {
            self.read_project();
        }
    }

    /// Read each of `paths` that no editor has open from disk, and forget one that isn't there.
    /// Whether anything the project holds, or a file's parse errors, changed.
    fn read_closed(&mut self, paths: impl IntoIterator<Item = PathBuf>) -> bool {
        let mut changed = false;
        for path in paths {
            if self.docs.contains_key(&path) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                changed |= self.parse_errors.remove(&path).is_some();
                changed |= self.files.remove_file(&path);
                continue;
            };
            if self.files.file_source(&path) == Some(text.as_str()) {
                changed |= self.parse_errors.remove(&path).is_some();
                continue;
            }
            let resolution = self.resolution_of(&path);
            match self.files.set_file(path.clone(), text, resolution) {
                Ok(()) => {
                    self.parse_errors.remove(&path);
                    changed = true;
                }
                Err(errors) => {
                    changed |= self.parse_errors.get(&path) != Some(&errors);
                    self.parse_errors.insert(path, errors);
                }
            }
        }
        changed
    }

    /// The `resolution` of the `ccss.json` nearest above `path`: in its folder, or else the
    /// nearest folder above it that has one ([`Resolution::from_json`]). Global where there's
    /// none, or where it can't be read or its `resolution` has an error, which the build says.
    /// A `ccss.json` is read again only when it has changed since it was last read.
    fn resolution_of(&mut self, path: &Path) -> Resolution {
        for dir in path.ancestors().skip(1) {
            let config = dir.join("ccss.json");
            let Ok(meta) = std::fs::metadata(&config) else { continue };
            let changed = meta.modified().ok();
            if let Some((read_at, resolution)) = self.configs.get(&config)
                && changed.is_some()
                && *read_at == changed
            {
                return *resolution;
            }
            let text = std::fs::read_to_string(&config).unwrap_or_default();
            let resolution = Resolution::from_json(&text).unwrap_or_default();
            self.configs.insert(config, (changed, resolution));
            return resolution;
        }
        Resolution::Global
    }

    /// The `ccss.json` that governs `path`: in its folder, or else the nearest folder above it
    /// that has one, as [`Self::resolution_of`] finds it.
    fn config_of(path: &Path) -> Option<PathBuf> {
        path.ancestors().skip(1).map(|dir| dir.join("ccss.json")).find(|config| config.is_file())
    }

    /// Read the reference sheets of each `ccss.json` that governs a file, and its generators' lists,
    /// again where a file they were read from has changed ([`References::stale`]), and forget those
    /// of a `ccss.json` that governs none.
    fn refresh_references(&mut self) {
        let mut by_folder: HashMap<PathBuf, Option<PathBuf>> = HashMap::new();
        for path in self.files.paths().into_iter().chain(self.docs.keys().cloned()) {
            let folder = path.parent().map(Path::to_path_buf).unwrap_or_default();
            by_folder.entry(folder).or_insert_with(|| Self::config_of(&path));
        }
        let configs: HashSet<PathBuf> = by_folder.into_values().flatten().collect();
        self.references.retain(|config, _| configs.contains(config));
        for config in configs {
            if !self.references.get(&config).is_some_and(|refs| !refs.stale()) {
                let refs = References::read(&config);
                self.references.insert(config, refs);
                // A scoped file can compose their classes.
                self.scoped_checks.clear();
            }
        }
        let lists = self.references.values().flat_map(|refs| &refs.generators);
        let lists: HashSet<PathBuf> = lists.map(|(_, list)| list.clone()).collect();
        self.names.retain(|list, _| lists.contains(list));
        for list in lists {
            let when = crate::references::changed(&list);
            if self.names.get(&list).is_none_or(|(read, _)| *read != when) {
                let text = std::fs::read_to_string(&list).unwrap_or_default();
                self.names.insert(list, (when, Names::parse(&text)));
            }
        }
    }

    /// Whether a file [`Self::refresh_references`] read has changed since.
    fn references_changed(&self) -> bool {
        let changed = |(list, (read, _)): (&PathBuf, &(Option<SystemTime>, _))| {
            crate::references::changed(list) != *read
        };
        self.references.values().any(References::stale) || self.names.iter().any(changed)
    }

    /// Move each file into the part its `ccss.json` now says ([`Self::resolution_of`]), so a
    /// change to a `resolution` is followed at the next change to any file.
    fn place_files(&mut self) {
        let mut by_folder: HashMap<PathBuf, Resolution> = HashMap::new();
        for path in self.files.paths() {
            let folder = path.parent().map(Path::to_path_buf).unwrap_or_default();
            let resolution = match by_folder.get(&folder) {
                Some(resolution) => *resolution,
                None => {
                    let resolution = self.resolution_of(&path);
                    by_folder.insert(folder, resolution);
                    resolution
                }
            };
            self.files.place(&path, resolution);
        }
    }

    /// Build the project as the compiler does and publish what changed. A change to one file can
    /// add or remove another file's errors (a class it composes, a variable it uses), so every
    /// open file is checked, with every file that doesn't parse, every file the build reports an
    /// error or a warning in, and every file whose last published diagnostics need clearing. The global files are built
    /// together; each scoped file is checked with the files it imports ([`Self::check_scoped`]),
    /// again only when one of their texts has changed since its last check.
    fn refresh(&mut self) {
        self.place_files();
        self.refresh_references();
        // What the build found, by file: each error or warning as `<path>:<line>:<column>:
        // <message>`, with its severity.
        let mut by_file: HashMap<PathBuf, Vec<(String, u8)>> = HashMap::new();
        let mut found = |line: String, severity: u8| {
            if let Some((path, _, _)) = crate::diag::read(&line) {
                let file = by_file.entry(PathBuf::from(path)).or_default();
                // A scoped file's error in a file it imports is found again by each file that
                // imports it.
                if !file.iter().any(|(said, _)| *said == line) {
                    file.push((line, severity));
                }
            }
        };
        // A scoped file is checked again only when a text its last check read has changed.
        let scoped: HashSet<PathBuf> = self.files.scoped.cached_paths().into_iter().collect();
        self.scoped_checks.retain(|path, _| scoped.contains(path));
        for path in scoped {
            if !self.scoped_checks.get(&path).is_some_and(|check| self.still_reads(check)) {
                let check = self.check_scoped(&path);
                self.scoped_checks.insert(path.clone(), check);
            }
            for (line, severity) in &self.scoped_checks[&path].found {
                found(line.clone(), *severity);
            }
        }
        // The references that govern each file, by its folder.
        let folders: RefCell<HashMap<PathBuf, Option<&References>>> = RefCell::default();
        let references = &self.references;
        let references_of = |path: &Path| {
            let folder = path.parent().map(Path::to_path_buf).unwrap_or_default();
            let find = || references.get(&Self::config_of(path)?);
            *folders.borrow_mut().entry(folder).or_insert_with(find)
        };
        match self.files.global.build(&references_of) {
            Err(errors) => errors.into_iter().for_each(|e| found(e, severity::ERROR)),
            Ok(build) => {
                // Without the app's code, those of classes that meet by `@compose`.
                let unkept = build.imports.uses.warnings.values().flatten();
                unkept.for_each(|w| found(w.clone(), severity::WARNING));
                // Each file's checks over its own components, which are contiguous in
                // `combined`, as the daemon runs them before it writes the file's output.
                let mut ranges: HashMap<&PathBuf, (usize, usize)> = HashMap::new();
                for (i, f) in build.comp_file.iter().enumerate() {
                    ranges.entry(f).and_modify(|r| r.1 = i + 1).or_insert((i, i + 1));
                }
                for (path, (start, end)) in ranges {
                    let Some(src) = self.files.global.file_source(path) else { continue };
                    let name = path.display().to_string();
                    let at = |(span, message): (crate::ast::Span, String)| {
                        crate::diag::at_offset(&name, src, span.start, &message)
                    };
                    let components = &build.combined()[start..end];
                    let registry = Some(&build.imports.registry);
                    match crate::atomize::validate_file(components, &[], registry, Reach::Project) {
                        Ok(warnings) => {
                            warnings.into_iter().for_each(|w| found(at(w), severity::WARNING))
                        }
                        Err(errors) => {
                            errors.into_iter().for_each(|e| found(at(e), severity::ERROR))
                        }
                    }
                }
            }
        }
        // Each `ccss.json` whose reference sheets say something.
        let configs = self
            .references
            .iter()
            .filter(|(_, refs)| !refs.errors.is_empty() || !refs.warnings.is_empty())
            .map(|(config, _)| config);
        let mut paths: Vec<PathBuf> = self
            .docs
            .keys()
            .chain(self.parse_errors.keys())
            .chain(by_file.keys())
            .chain(self.published.keys())
            .chain(configs)
            .cloned()
            .collect();
        paths.sort();
        paths.dedup();
        for path in paths {
            let found = by_file.get(&path).map_or(&[][..], Vec::as_slice);
            let diagnostics = match self.references.get(&path) {
                Some(refs) => config_diagnostics(&path, refs),
                // A `ccss.json` that governs no file now: nothing, which clears what it showed.
                None if path.file_name().is_some_and(|name| name == "ccss.json") => Vec::new(),
                None => self.diagnostics(&path, found),
            };
            if self.published.get(&path) == Some(&diagnostics)
                || (diagnostics.is_empty() && !self.published.contains_key(&path))
            {
                continue;
            }
            self.publish_diagnostics(&path, diagnostics.clone());
            if diagnostics.is_empty() {
                self.published.remove(&path);
            } else {
                self.published.insert(path, diagnostics);
            }
        }
    }

    /// What `ccss <file>` finds in the scoped file at `path` ([`Self::find_scoped`]), with the
    /// texts it read to find it.
    fn check_scoped(&self, path: &Path) -> ScopedCheck {
        let own = self.files.scoped.hash_of(path);
        let read = std::cell::RefCell::new(vec![(path.to_path_buf(), own)]);
        let found = self.find_scoped(path, &|file| {
            let text = self.read(file);
            let hash = text.as_deref().ok().map(IncrementalProject::hash_source);
            read.borrow_mut().push((file.to_path_buf(), hash));
            text
        });
        ScopedCheck { found, read: read.into_inner() }
    }

    /// Whether every file `check` read reads as it did then ([`Self::read`]), so the check would
    /// find the same.
    fn still_reads(&self, check: &ScopedCheck) -> bool {
        check.read.iter().all(|(file, hash)| self.read_hash(file) == *hash)
    }

    /// The hash of the text [`Self::read`] reads for `path`, without copying a text the project
    /// holds ([`IncrementalProject::hash_of`]); `None` where it reads none.
    fn read_hash(&self, path: &Path) -> Option<u64> {
        if let Some(part) = self.files.holding(path) {
            return part.hash_of(path);
        }
        match self.docs.get(path) {
            Some(text) => Some(IncrementalProject::hash_source(text)),
            None => std::fs::read_to_string(path).ok().map(|t| IncrementalProject::hash_source(&t)),
        }
    }

    /// What `ccss <file>` finds in the scoped file at `path`, each as `<path>:<line>:<column>:
    /// <message>` with its severity: its lowering errors; else the first error in a file it
    /// imports, directly or through them, said in that file; else its `@compose` and guard checks
    /// ([`crate::atomize::validate_file`]). The files it imports are read with `read`, as
    /// [`Self::read`] reads them.
    fn find_scoped(
        &self,
        path: &Path,
        read: &dyn Fn(&Path) -> io::Result<String>,
    ) -> Vec<(String, u8)> {
        let Some(src) = self.files.scoped.file_source(path) else { return Vec::new() };
        let name = path.display().to_string();
        let errors =
            |lines: Vec<String>| lines.into_iter().map(|line| (line, severity::ERROR)).collect();
        // Its last text that parsed, so it parses.
        let Ok(doc) = CCSSDocument::parse(src) else { return Vec::new() };
        let none = References::default();
        let references = self.references_of(path).unwrap_or(&none);
        let imported = match doc.imports.is_empty() {
            true => Ok(Default::default()),
            false => crate::module_loader::load_with(path, read, references, true),
        };
        let elsewhere =
            |name: &str| imported.as_ref().ok().and_then(|imports| imports.registry.place_of(name));
        let known = |name: &str| imported.as_ref().is_ok_and(|imports| imports.registry.declares(name));
        let lowered = crate::lower::lower_composing(doc, &known, references, &elsewhere);
        let (resolved, outside) = match lowered {
            Ok(lowered) => lowered,
            Err(errs) => return errors(crate::diag::lowering(&name, src, &errs)),
        };
        let registry = match imported {
            Ok(imports) => imports.registry,
            Err(e) => return errors(e.diagnostics()),
        };
        let at = |(span, message): (crate::ast::Span, String)| {
            crate::diag::at_offset(&name, src, span.start, &message)
        };
        match crate::atomize::validate_file(&resolved.components, &outside, Some(&registry), Reach::Imports) {
            Ok(warnings) => warnings.into_iter().map(|w| (at(w), severity::WARNING)).collect(),
            Err(errors) => errors.into_iter().map(|e| (at(e), severity::ERROR)).collect(),
        }
    }

    /// The text ccss reads for the file at `path`: the last text of it that parsed, as the
    /// project keeps it; else the editor's, which doesn't parse; else the file on disk.
    fn read(&self, path: &Path) -> io::Result<String> {
        match self.files.file_source(path).or(self.docs.get(path).map(String::as_str)) {
            Some(text) => Ok(text.to_string()),
            None => std::fs::read_to_string(path),
        }
    }

    /// The text of the file at `path` as it stands, whether it parses or not: the editor's where it's
    /// open, else the disk's.
    fn now(&self, path: &Path) -> Option<Cow<'_, str>> {
        match self.docs.get(path) {
            Some(text) => Some(Cow::Borrowed(text.as_str())),
            None => std::fs::read_to_string(path).ok().map(Cow::Owned),
        }
    }

    /// The file at `path` and the files it imports, directly or through them, each as its
    /// `@import` resolves ([`crate::module_loader::resolve_path`]).
    fn imported(&self, path: &Path) -> HashSet<PathBuf> {
        let mut reached = HashSet::from([path.to_path_buf()]);
        let mut next = vec![path.to_path_buf()];
        while let Some(file) = next.pop() {
            let Ok(text) = self.read(&file) else { continue };
            let Ok(doc) = CCSSDocument::parse(&text) else { continue };
            for import in &doc.imports {
                let imported = crate::module_loader::resolve_path(&file, import.path);
                if reached.insert(imported.clone()) {
                    next.push(imported);
                }
            }
        }
        reached
    }

    /// The classes a `@compose` in the file at `path` can name, sorted: in a scoped file, the
    /// top-level classes of it and the files it imports ([`Self::imported`]); in any other, the
    /// global files'.
    fn composable(&self, path: &Path) -> Vec<String> {
        if !self.files.is_scoped(path) {
            return self.files.global.symbols().components;
        }
        let mut names: Vec<String> = self
            .imported(path)
            .iter()
            .filter_map(|file| self.files.file_index(file))
            .flat_map(|index| &index.defs)
            .filter(|def| def.kind == DefKind::Component)
            .map(|def| def.name.clone())
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// The definitions of class `name` that a `@compose` in the file at `path` reaches: in a
    /// scoped file, those in it and the files it imports ([`Self::imported`]); in any other,
    /// the global files'.
    fn component_definitions(&self, path: &Path, name: &str) -> Vec<(PathBuf, &Def)> {
        if !self.files.is_scoped(path) {
            return self.files.global.component_definitions(name);
        }
        let reached = self.imported(path);
        let mut defs = self.files.scoped.component_definitions(name);
        defs.extend(self.files.global.component_definitions(name));
        defs.retain(|(file, _)| reached.contains(file));
        defs
    }

    /// The completion symbols for the file at `path`: the classes it can compose
    /// ([`Self::composable`]), both parts' custom properties and theme variants, and the custom
    /// properties of its reference sheets.
    fn symbols(&self, path: &Path) -> ProjectSymbols {
        let (global, scoped) = (self.files.global.symbols(), self.files.scoped.symbols());
        let mut custom_props = global.custom_props;
        custom_props.extend(scoped.custom_props);
        custom_props.extend(self.references_of(path).into_iter().flat_map(|refs| refs.names.clone()));
        custom_props.sort();
        custom_props.dedup();
        let mut axes: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (axis, variants) in global.axes.into_iter().chain(scoped.axes) {
            axes.entry(axis).or_default().extend(variants);
        }
        let axes = axes
            .into_iter()
            .map(|(axis, mut variants)| {
                variants.sort();
                variants.dedup();
                (axis, variants)
            })
            .collect();
        ProjectSymbols { components: self.composable(path), custom_props, axes }
    }

    /// The diagnostics of the file at `path`, given what the build found in it ([`Self::refresh`]).
    /// A file whose text doesn't parse shows only its parse errors: its other checks read the
    /// last text that parsed, whose places no longer match the editor's. Otherwise: the parser's
    /// warnings, what the build found, and the semantic checks ([`Self::semantic_diagnostics`]).
    fn diagnostics(&self, path: &Path, found: &[(String, u8)]) -> Vec<Value> {
        if let Some(errors) = self.parse_errors.get(path) {
            let Some(text) = self.now(path) else { return Vec::new() };
            return errors.iter().map(|e| located_diagnostic(&text, e, severity::ERROR)).collect();
        }
        let text = match self.docs.get(path) {
            Some(text) => text.as_str(),
            None => match self.files.file_source(path) {
                Some(text) => text,
                None => return Vec::new(),
            },
        };
        let warnings = self.files.warnings(path).iter();
        let mut out: Vec<Value> =
            warnings.map(|w| located_diagnostic(text, w, severity::WARNING)).collect();
        out.extend(found.iter().map(|(line, severity)| match self.not_made(path, line) {
            Some(said) => located_diagnostic(text, &said, severity::INFORMATION),
            None => located_diagnostic(text, line, *severity),
        }));
        out.extend(self.semantic_diagnostics(path, text));
        out
    }

    /// What to say in place of `line`, an error found in the file at `path`, where it says a class is
    /// unknown that a generator lists: the class is right, and is in the generator's sheet once the
    /// file is saved.
    fn not_made(&self, path: &Path, line: &str) -> Option<String> {
        let (_, _, message) = crate::diag::read(line)?;
        let class = crate::atomize::unknown_class(message)?;
        let (generator, _) = self.generators_of(path).find(|(_, names)| names.has(class))?;
        let place = line.strip_suffix(message)?;
        Some(format!("{place}{}", awaited(generator, class)))
    }

    /// Each generator of the `ccss.json` that governs `path` whose list is written, by name.
    fn generators_of(&self, path: &Path) -> impl Iterator<Item = (&str, &Names)> {
        let generators = self.references_of(path).into_iter().flat_map(|refs| &refs.generators);
        generators.filter_map(|(name, list)| Some((name.as_str(), self.names.get(list)?.1.as_ref()?)))
    }

    /// The reference sheets of the `ccss.json` that governs `path`.
    fn references_of(&self, path: &Path) -> Option<&References> {
        self.references.get(&Self::config_of(path)?)
    }

    /// Every custom property a `var()` in the file at `path` can name: the project's
    /// ([`Files::declared_vars`]) and its reference sheets'.
    fn declared_vars(&self, path: &Path) -> HashSet<String> {
        let mut declared = self.files.declared_vars();
        if let Some(refs) = self.references_of(path) {
            declared.extend(refs.names.iter().cloned());
        }
        declared
    }

    /// The declarations the editor can show of those ([`Self::declared_vars`]): the project's in
    /// its themes, `@constants` and top-level rules, then every one in its reference sheets.
    fn declarations(&self, path: &Path) -> Declarations<'_> {
        let mut by_name = Declarations::new();
        let project = [&self.files.global, &self.files.scoped];
        let project = project.into_iter().flat_map(IncrementalProject::var_declarations);
        let sheets = self.references_of(path).into_iter().flat_map(|refs| &refs.sheets);
        let sheets = sheets.flat_map(|s| s.declarations().iter().map(|d| (s.path.as_path(), d)));
        for (file, decl) in project.chain(sheets) {
            by_name.entry(&decl.name).or_default().push((file, decl));
        }
        by_name
    }

    /// Semantic checks over the file's index: every `var(--x)` whose `--x` no `.ccss` file of
    /// the project declares, and no reference sheet of the file's `ccss.json`, is an error, said as
    /// the build says it ([`crate::index::unknown_var`]).
    fn semantic_diagnostics(&self, path: &Path, text: &str) -> Vec<Value> {
        let fi = match self.files.file_index(path) {
            Some(fi) => fi,
            None => return Vec::new(),
        };
        let declared = self.declared_vars(path);
        // In order, so that of two names as near, the one named is always the same.
        let mut names: Vec<&str> = declared.iter().map(String::as_str).collect();
        names.sort_unstable();
        let mut out = Vec::new();
        for r in &fi.refs {
            if r.kind == RefKind::VarUse && !declared.contains(&r.name) {
                let (message, close) = crate::index::unknown_var(&r.name, &names);
                let mut diagnostic = json!({
                    "range": span_to_range(text, r.span),
                    "severity": severity::ERROR,
                    "source": "ccss",
                    "message": message,
                });
                if let Some(close) = close {
                    diagnostic["data"] = quick_fix(text, r.span, close);
                }
                out.push(diagnostic);
            }
        }
        out
    }

    fn publish_diagnostics(&mut self, path: &Path, diagnostics: Vec<Value>) {
        let params = json!({ "uri": path_to_uri(path), "diagnostics": diagnostics });
        self.notify("textDocument/publishDiagnostics", params);
    }

    /// Completion at a place: the names that what's typed there could be the start of ([`nearness`]). A
    /// client that takes a `-` for the end of a word, as Helix does, looks among them only for what
    /// comes after it: given every property, it puts `color` before `background-color` for
    /// `background-co`. With something typed, the list is incomplete: a client that kept it, as nvim-cmp
    /// does, would be without `column-gap` once `color` is cut back to `co`.
    fn complete(&self, path: &Path, text: &str, line: u64, character: u64) -> Value {
        let offset = position_to_offset(text, line, character);
        let ctx = classify(text, offset);
        if ctx == CompletionContext::Compose {
            return self.complete_class(path, text, offset);
        }
        let syms = self.symbols(path);
        let start = token_start(text, offset);
        let typed = &text[start..offset];
        let (sl, sc) = offset_to_position(text, start);
        let declared = match ctx {
            CompletionContext::Var => self.declarations(path),
            _ => Declarations::new(),
        };
        let mut colors = Colors::new(&declared);
        let items: Vec<Value> = candidates(&ctx, &syms)
            .into_iter()
            .filter(|(label, _)| nearness(label, typed).is_some())
            .map(|(label, k)| {
                let mut item = json!({
                    "label": label,
                    "kind": k,
                    "filterText": label,
                    "textEdit": {
                        "range": {
                            "start": {"line": sl, "character": sc},
                            "end": {"line": line, "character": character},
                        },
                        "newText": label,
                    },
                });
                // Enrich variable completions with their per-variant values so you
                // can see what a var resolves to (and whether it's set) before
                // picking it — the same introspection hover shows. One that's a color is
                // marked as one, for the editor's swatch.
                if matches!(ctx, CompletionContext::Var) {
                    let decls = declared.get(label.as_str()).map_or(&[][..], Vec::as_slice);
                    let color = colors.of(&label);
                    if color.is_some() {
                        item["kind"] = json!(kind::COLOR);
                    }
                    if let Some(detail) = var_detail(decls) {
                        item["detail"] = json!(detail);
                    }
                    item["documentation"] = json!({
                        "kind": "markdown",
                        "value": render_var_doc(&label, decls, color),
                    });
                }
                item
            })
            .collect();
        json!({ "isIncomplete": !typed.is_empty(), "items": items })
    }

    /// Completion in `@compose`: of the classes the file at `path` can compose, those what's typed could
    /// be the start of ([`nearness`]). Every such one of the project's ([`Self::composable`]), then those
    /// of its reference sheets and its generators' lists, the nearest first, [`OUTSIDE_LIMIT`] of them at
    /// most. Each replaces the whole class typed, its variants with it, since a client can take one
    /// place for every item's text.
    fn complete_class(&self, path: &Path, text: &str, offset: usize) -> Value {
        let start = class_start(text, offset);
        let typed = &text[start..offset];
        let range = span_to_range(text, crate::ast::Span { start, end: offset });
        let item = |label: &str, class: &str| {
            json!({
                "label": label,
                "kind": kind::CLASS,
                "filterText": class,
                "textEdit": { "range": range, "newText": class },
            })
        };
        let own = self.composable(path);
        let near = own.iter().filter(|name| nearness(name, typed).is_some());
        let mut items: Vec<Value> = near.map(|name| item(name, name)).collect();
        let is_own = |name: &str| own.iter().any(|own| own == name);

        let refs = self.references_of(path);
        let documented = |mut item: Value, class: &str| {
            if let Some(shown) = refs.and_then(|refs| refs.shown(class)) {
                let value = render_rules(&shown.rules);
                item["documentation"] = json!({ "kind": "markdown", "value": value });
            }
            item
        };
        let mut outside: Vec<Value> = Vec::new();
        let listed = |name: &str| self.generators_of(path).any(|(_, names)| names.has(name));
        let mut sheets: Vec<(usize, &str)> = refs
            .into_iter()
            .flat_map(References::class_names)
            .filter_map(|name| Some((nearness(name, typed)?, name)))
            .filter(|(_, name)| !is_own(name) && !listed(name))
            .collect();
        sheets.sort_unstable();
        for (_, name) in sheets.into_iter().take(OUTSIDE_LIMIT) {
            let mut item = documented(item(name, name), name);
            item["detail"] = json!(refs.and_then(|refs| refs.shown(name)).map(|s| &s.sheet.name));
            outside.push(item);
        }
        for (generator, names) in self.generators_of(path) {
            let room = OUTSIDE_LIMIT.saturating_sub(outside.len());
            for found in names.completing(typed, room) {
                if is_own(&found.class) {
                    continue;
                }
                let mut item = documented(item(&found.label, &found.class), &found.class);
                if found.is_variant {
                    item["kind"] = json!(kind::KEYWORD);
                }
                let what = if found.is_variant { "variant" } else { "utility" };
                item["detail"] = json!(format!("{generator} {what}"));
                outside.push(item);
            }
        }
        // Others can be nearer once more is typed, or some of it deleted ([`Self::complete`]).
        let more = !typed.is_empty()
            || outside.len() == OUTSIDE_LIMIT
            || self.generators_of(path).next().is_some();
        for (i, mut item) in outside.into_iter().enumerate() {
            // As near as the client finds them, after the project's, in this order.
            item["sortText"] = json!(format!("~{i:03}"));
            items.push(item);
        }
        json!({ "isIncomplete": more, "items": items })
    }

    /// Where byte `offset` of `text`, the editor's for the file at `path`, is in the text the project
    /// holds for it, which is its last that parsed; `None` where that hasn't the same ([`carried`]).
    fn held(&self, path: &Path, text: &str, offset: usize) -> Option<usize> {
        if !self.parse_errors.contains_key(path) {
            return Some(offset);
        }
        carried(text, self.files.file_source(path)?, offset)
    }

    /// The range, in the file at `path` as it stands, of a name at `span` of the text the project
    /// holds for it. They differ where the file doesn't parse; `None` where the name is gone.
    fn range(&self, path: &Path, span: crate::ast::Span) -> Option<Value> {
        let held = self.files.file_source(path)?;
        if !self.parse_errors.contains_key(path) {
            return Some(span_to_range(held, span));
        }
        let now = self.now(path)?;
        let start = carried(held, &now, span.start)?;
        let end = carried(held, &now, span.end)?;
        let same = now.get(start..end) == held.get(span.start..span.end);
        same.then(|| span_to_range(&now, crate::ast::Span { start, end }))
    }

    /// Hover: introspect whatever is under the cursor.
    fn hover(&self, path: &Path, text: &str, line: u64, character: u64) -> Value {
        let offset = position_to_offset(text, line, character);
        let Some(offset) = self.held(path, text, offset) else { return Value::Null };
        let fi = match self.files.file_index(path) {
            Some(fi) => fi,
            None => return Value::Null,
        };
        let markdown = match fi.symbol_at(offset) {
            Some(SymbolAt::ComponentRef(name)) | Some(SymbolAt::ComponentDef(name)) => {
                self.render_component(path, &name)
            }
            Some(SymbolAt::VarUse(name)) | Some(SymbolAt::VarDecl(name)) => {
                if self.declared_vars(path).contains(&name) {
                    let declared = self.declarations(path);
                    let decls = declared.get(name.as_str()).map_or(&[][..], Vec::as_slice);
                    let mut out = render_var_doc(&name, decls, Colors::new(&declared).of(&name));
                    for comment in self.comments(path, decls) {
                        out.push_str(&format!("\n{comment}\n"));
                    }
                    out
                } else {
                    format!("`{name}` — **undeclared** (in no .ccss file and no reference sheet)")
                }
            }
            Some(SymbolAt::InjectProp(prop)) => {
                match self.minted_at(path, offset, &prop) {
                    Some(token) => {
                        let declared = self.declarations(path);
                        let decls = declared.get(token.var_name.as_str());
                        format!(
                            "`@inject {prop}` in `.{}`\n\nmints **`{}`**\n\n{}",
                            token.component,
                            token.var_name,
                            render_var_values(decls.map_or(&[], Vec::as_slice))
                        )
                    }
                    None => format!("`@inject {prop}`"),
                }
            }
            Some(SymbolAt::Variant { axis, name }) => {
                format!("theme variant **`{name}`** of axis `{axis}`")
            }
            None => return Value::Null,
        };
        json!({ "contents": { "kind": "markdown", "value": markdown } })
    }

    /// The variable the compiler mints for property `prop` of the `@inject` block that holds byte
    /// `offset` of the file at `path`.
    fn minted_at(&self, path: &Path, offset: usize, prop: &str) -> Option<crate::lower::InjectedToken> {
        let mut minted = self.files.injected(path).into_iter();
        minted.find(|t| t.property == prop && t.block.start <= offset && offset < t.block.end)
    }

    /// Source-preview + summary for a component class, as the file at `path` reaches it.
    fn render_component(&self, path: &Path, name: &str) -> String {
        let defs = self.component_definitions(path, name);
        let Some((path, def)) = defs.first() else {
            if let Some(shown) = self.references_of(path).and_then(|refs| refs.shown(name)) {
                return render_outside(name, &shown);
            }
            if let Some((generator, _)) = self.generators_of(path).find(|(_, names)| names.has(name)) {
                return awaited(generator, name);
            }
            return format!("`.{name}` — not found");
        };
        let mut out = format!("component **`.{name}`**");
        if defs.len() > 1 {
            out.push_str(&format!("  _(⚠ {} definitions)_", defs.len()));
        }
        if let Some(src) = self.files.file_source(path) {
            let body = src.get(def.body_span.start..def.body_span.end).unwrap_or("");
            out.push_str(&format!("\n\n```ccss\n{}\n```", body.trim()));
        }
        out
    }

    /// The comment above each of `decls` that's in a reference sheet, where it has one.
    fn comments(&self, path: &Path, decls: &[(&Path, &VarDecl)]) -> Vec<String> {
        let sheets = self.references_of(path).map_or(&[][..], |refs| &refs.sheets);
        let comment = |(path, decl): &(&Path, &VarDecl)| {
            let sheet = sheets.iter().find(|sheet| sheet.path == *path)?;
            crate::outside::comment_above(&sheet.text, decl.name_span.start)
        };
        decls.iter().filter_map(comment).collect()
    }

    /// Definition: jump targets for the symbol under the cursor.
    fn definition(&self, path: &Path, text: &str, line: u64, character: u64) -> Value {
        let offset = position_to_offset(text, line, character);
        let Some(offset) = self.held(path, text, offset) else { return Value::Null };
        let fi = match self.files.file_index(path) {
            Some(fi) => fi,
            None => return Value::Null,
        };
        let locations: Vec<Value> = match fi.symbol_at(offset) {
            Some(SymbolAt::ComponentRef(name)) | Some(SymbolAt::ComponentDef(name)) => {
                let own = self.component_definitions(path, &name);
                let own = own.into_iter().filter_map(|(p, d)| self.location(&p, d.name_span));
                let own: Vec<Value> = own.collect();
                let shown = || self.references_of(path)?.shown(&name);
                match shown().filter(|_| own.is_empty()) {
                    Some(shown) => self.location(&shown.sheet.path, shown.written).into_iter().collect(),
                    None => own,
                }
            }
            Some(SymbolAt::VarUse(name)) | Some(SymbolAt::VarDecl(name)) => self
                .declarations(path)
                .remove(name.as_str())
                .unwrap_or_default()
                .into_iter()
                .filter_map(|(p, v)| self.location(p, v.name_span))
                .collect(),
            _ => Vec::new(),
        };
        if locations.is_empty() {
            Value::Null
        } else {
            json!(locations)
        }
    }

    /// What's named at byte `offset` of the text the project holds for the file at `path`, or at the
    /// character before it, where the cursor is past a name's end.
    fn named_at(&self, path: &Path, offset: usize) -> Option<Named> {
        self.named(path, offset).or_else(|| {
            let before = self.files.file_source(path)?.get(..offset)?.chars().next_back()?;
            self.named(path, offset - before.len_utf8())
        })
    }

    /// What's named at byte `offset` of that text: what the index has there
    /// ([`FileIndex::symbol_at`]), an `@inject` entry being the variable it mints, or else a class in a
    /// selector, or a custom property named outside a `var()`.
    fn named(&self, path: &Path, offset: usize) -> Option<Named> {
        match self.files.file_index(path)?.symbol_at(offset) {
            Some(SymbolAt::ComponentRef(name) | SymbolAt::ComponentDef(name)) => {
                Some(Named::Class(name))
            }
            Some(SymbolAt::VarUse(name) | SymbolAt::VarDecl(name)) => Some(Named::Property(name)),
            Some(SymbolAt::Variant { axis, name }) => Some(Named::Variant { axis, name }),
            Some(SymbolAt::InjectProp(prop)) => {
                Some(Named::Property(self.minted_at(path, offset, &prop)?.var_name))
            }
            None => {
                let src = self.files.file_source(path)?;
                let name = crate::index::name_at(src, offset.min(src.len()));
                let holds = |span: &crate::ast::Span| span.start <= offset && offset < span.end;
                if name.starts_with("--") {
                    let mut named = crate::index::property_names(src, name).into_iter();
                    named.any(|(span, _)| holds(&span)).then(|| Named::Property(name.to_string()))
                } else {
                    let named = crate::index::class_names(src, name);
                    named.iter().any(holds).then(|| Named::Class(name.to_string()))
                }
            }
        }
    }

    /// Every place the project's `.ccss` files write `named`, as the file at `path` means it, by file
    /// and in order. A class is named in a `@compose` or a selector, in a file that reaches the
    /// same class ([`Self::component_definitions`]); a custom property, wherever CSS reads one's
    /// name ([`crate::index::property_names`]) and by each `@inject` that mints it; a theme's
    /// variant, by its blocks and its attribute.
    fn places(&self, path: &Path, named: &Named) -> Vec<Place> {
        let defined_for = |file: &Path, name: &str| -> Vec<PathBuf> {
            self.component_definitions(file, name).into_iter().map(|(path, _)| path).collect()
        };
        let defined = match named {
            Named::Class(name) => defined_for(path, name),
            _ => Vec::new(),
        };
        let mut paths = self.files.paths();
        paths.sort();
        let mut places = Vec::new();
        for file in paths {
            let Some(src) = self.files.file_source(&file) else { continue };
            let Some(index) = self.files.file_index(&file) else { continue };
            let mut found: Vec<(crate::ast::Span, bool)> = match named {
                _ if !src.contains(named.name()) => Vec::new(),
                Named::Class(name) => {
                    let composed = |r: &&Ref| r.kind == RefKind::Compose && r.name == *name;
                    let composed = index.refs.iter().filter(composed).map(|r| r.span);
                    let is_def = |d: &&Def| d.kind == DefKind::Component && d.name == *name;
                    let defs: Vec<_> = index.defs.iter().filter(is_def).map(|d| d.name_span).collect();
                    let used = composed.chain(crate::index::class_names(src, name));
                    let used = used.filter(|span| !defs.contains(span)).map(|span| (span, false));
                    let found: Vec<_> = used.chain(defs.iter().map(|span| (*span, true))).collect();
                    let same = || {
                        let here = defined_for(&file, name);
                        here.iter().any(|f| defined.contains(f))
                            || here.is_empty() && defined.is_empty()
                    };
                    if found.is_empty() || !same() { Vec::new() } else { found }
                }
                Named::Property(name) => crate::index::property_names(src, name),
                Named::Variant { axis, name } => {
                    let blocks = index.defs.iter().filter(|d| {
                        d.name == *name && matches!(&d.kind, DefKind::Variant { axis: a } if a == axis)
                    });
                    let attributes = crate::index::variant_attributes(src, axis, name).into_iter();
                    let blocks = blocks.map(|d| (d.name_span, true));
                    blocks.chain(attributes.map(|span| (span, false))).collect()
                }
            };
            if let Named::Property(name) = named {
                found.extend(self.minting(&file, index, name).into_iter().map(|span| (span, false)));
            }
            found.sort_by_key(|(span, _)| span.start);
            let place = |(span, declares)| Place { path: file.clone(), span, declares };
            places.extend(found.into_iter().map(place));
        }
        places
    }

    /// Each `@inject` entry of the file at `path`, whose index is `index`, that mints the custom
    /// property `name`. A minted name has the property in it (`--button-color`), so a file with no
    /// entry that could be the one isn't lowered.
    fn minting(&self, path: &Path, index: &FileIndex, name: &str) -> Vec<crate::ast::Span> {
        let entries = index.refs.iter().filter(|r| r.kind == RefKind::InjectProp);
        let entries: Vec<_> = entries.filter(|r| name.contains(&format!("-{}", r.name))).collect();
        if entries.is_empty() {
            return Vec::new();
        }
        let minted = self.files.injected(path);
        let minted: Vec<_> = minted.iter().filter(|t| t.var_name == name).collect();
        let mints = |r: &&&Ref| {
            let holds = |b: crate::ast::Span| b.start <= r.span.start && r.span.end <= b.end;
            minted.iter().any(|t| t.property == r.name && holds(t.block))
        };
        entries.iter().filter(mints).map(|r| r.span).collect()
    }

    /// References: every place the project's files write what's named at `offset` of the editor's text
    /// ([`Self::places`]), and, with `declarations`, where it's declared, in a reference sheet too.
    fn references(&self, path: &Path, offset: usize, declarations: bool) -> Value {
        let held = self.docs.get(path).and_then(|text| self.held(path, text, offset));
        let Some(named) = held.and_then(|offset| self.named_at(path, offset)) else {
            return Value::Null;
        };
        let places = self.places(path, &named);
        let places = places.iter().filter(|place| declarations || !place.declares);
        let mut found: Vec<Value> =
            places.filter_map(|place| self.location(&place.path, place.span)).collect();
        if let Some(refs) = self.references_of(path).filter(|_| declarations) {
            match &named {
                Named::Property(name) => {
                    let declared = refs.sheets.iter().flat_map(|sheet| {
                        let declared = sheet.declarations().iter().filter(|d| d.name == *name);
                        declared.map(|d| (sheet.path.as_path(), d.name_span))
                    });
                    found.extend(declared.filter_map(|(path, span)| self.location(path, span)));
                }
                Named::Class(name) if self.component_definitions(path, name).is_empty() => {
                    let shown = refs.shown(name);
                    found.extend(shown.and_then(|s| self.location(&s.sheet.path, s.written)));
                }
                _ => {}
            }
        }
        json!(found)
    }

    /// Where what's named at `offset` is written, and its name, for the editor to ask for another.
    /// The error says why it can't be renamed.
    fn renameable(&self, path: &Path, offset: usize) -> Result<Value, String> {
        let (named, places) = self.to_rename(path, offset)?;
        let holds = |p: &&Place| p.path == path && p.span.start <= offset && offset <= p.span.end;
        let src = self.files.file_source(path).unwrap_or_default();
        Ok(match places.iter().find(holds) {
            Some(here) => {
                json!({ "range": span_to_range(src, here.span), "placeholder": named.name() })
            }
            None => Value::Null,
        })
    }

    /// What's named at `offset` and every place the project writes it, or why it can't be renamed:
    /// it isn't written only in the project's `.ccss` files, or one of them can't be read.
    fn to_rename(&self, path: &Path, offset: usize) -> Result<(Named, Vec<Place>), String> {
        let unparsed = |file: &Path| {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            Err(format!("`{name}` has a syntax error: fix it first"))
        };
        if self.parse_errors.contains_key(path) {
            return unparsed(path);
        }
        let Some(named) = self.named_at(path, offset) else {
            return Err("there's no custom property or theme variant here to rename".to_string());
        };
        let name = named.name();
        if let Named::Class(_) = named {
            return Err("a class can't be renamed here: TypeScript imports it by its name, and ccss's \
                        language server changes only .ccss files"
                .to_string());
        }
        for file in self.parse_errors.keys() {
            let open = self.docs.get(file).cloned();
            let text = open.or_else(|| std::fs::read_to_string(file).ok()).unwrap_or_default();
            if text.contains(name) {
                return unparsed(file);
            }
        }
        if let Named::Property(name) = &named {
            let has = |sheet: &&crate::references::Sheet| {
                !crate::index::property_names(&sheet.text, name).is_empty()
            };
            if let Some(sheet) = self.references.values().flat_map(|refs| &refs.sheets).find(has) {
                return Err(format!(
                    "`{name}` can't be renamed: {} has it too, a reference sheet, which ccss \
                     doesn't write",
                    sheet.name
                ));
            }
            if self.minted(name) {
                return Err(format!(
                    "`{name}` can't be renamed: an `@inject` names it, for its class and property"
                ));
            }
        }
        let places = self.places(path, &named);
        Ok((named, places))
    }

    /// Whether an `@inject` of the project mints the custom property `name`.
    fn minted(&self, name: &str) -> bool {
        let paths = self.files.paths();
        let mut indexes = paths.iter().filter_map(|p| Some((p, self.files.file_index(p)?)));
        indexes.any(|(path, index)| !self.minting(path, index, name).is_empty())
    }

    /// The edits that rename what's named at `offset` to `new`, in each file; the error says why it
    /// can't be.
    fn rename(&self, path: &Path, offset: usize, new: &str) -> Result<Value, String> {
        let (named, places) = self.to_rename(path, offset)?;
        let is = |rule: Rule| CCSSParser::parse(rule, new).is_ok_and(|read| read.as_str() == new);
        let taken = match &named {
            _ if new == named.name() => return Ok(json!({ "changes": {} })),
            Named::Variant { axis, .. } => {
                if !is(Rule::theme_variant) {
                    return Err(format!(
                        "`{new}` isn't a variant's name: a letter or `_`, then letters, digits, `-` \
                         and `_`"
                    ));
                }
                let axes = self.symbols(path).axes;
                axes.iter().any(|(a, variants)| a == axis && variants.iter().any(|v| v == new))
            }
            _ => {
                if !new.starts_with("--") || !is(Rule::property_key) {
                    return Err(format!(
                        "`{new}` isn't a custom property's name: `--`, a letter or `_`, then letters, \
                         digits, `-` and `_`"
                    ));
                }
                self.declared_vars(path).contains(new) || self.minted(new)
            }
        };
        if taken {
            return Err(format!("`{new}` is already there"));
        }
        let mut changes: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        for place in places {
            // A file that doesn't parse hasn't the name now ([`Self::to_rename`]), so no edit there.
            let Some(range) = self.range(&place.path, place.span) else { continue };
            let edit = json!({ "range": range, "newText": new });
            changes.entry(path_to_uri(&place.path)).or_default().push(edit);
        }
        Ok(json!({ "changes": changes }))
    }

    /// The outline of the file at `path` ([`crate::outline`]); while its text doesn't parse, that of
    /// its last that did.
    fn document_symbols(&self, path: &Path) -> Value {
        let Some(src) = self.files.file_source(path) else { return Value::Null };
        let Some(entries) = crate::outline::outline(src) else { return Value::Null };
        let lines = Lines::new(src);
        entries.iter().map(|entry| document_symbol(entry, &lines)).collect()
    }

    /// The project's classes and theme variants whose name has what's typed in `query`, the nearest
    /// first ([`nearness`]).
    fn workspace_symbols(&self, query: &str) -> Value {
        let mut found = Vec::new();
        for path in self.files.paths() {
            for def in self.files.file_index(&path).into_iter().flat_map(|index| &index.defs) {
                let name = &def.name;
                let (name, kind) = match &def.kind {
                    DefKind::Component => (format!(".{name}"), symbol_kind::CLASS),
                    DefKind::Variant { axis } => (format!("@{axis}[{name}]"), symbol_kind::MODULE),
                };
                if let Some(near) = nearness(&name, query)
                    && let Some(location) = self.location(&path, def.name_span)
                {
                    let symbol = json!({ "name": name, "kind": kind, "location": location });
                    found.push((near, name, path.clone(), symbol));
                }
            }
        }
        found.sort_by(|a, b| (a.0, &a.1, &a.2).cmp(&(b.0, &b.1, &b.2)));
        found.into_iter().map(|(_, _, _, symbol)| symbol).collect()
    }

    /// The color of each `var()` in `text` that names one ([`Colors::of`]), at the name, for the
    /// editor's swatches. Read from the text as it stands, so the swatches keep their places while
    /// it doesn't parse.
    fn document_colors(&self, path: &Path, text: &str) -> Value {
        let declared = self.declarations(path);
        let mut colors = Colors::new(&declared);
        let part = |byte: u8| f64::from(byte) / 255.0;
        let found = crate::index::var_uses(text).into_iter().filter_map(|used| {
            let RGBA { red, green, blue, alpha } = colors.of(&used.name)?;
            Some(json!({
                "range": span_to_range(text, used.span),
                "color": {
                    "red": part(red), "green": part(green), "blue": part(blue), "alpha": part(alpha),
                },
            }))
        });
        json!(found.collect::<Vec<_>>())
    }

    /// Build an LSP `Location` for a name at `span` in another file ([`Self::range`]), or in a
    /// reference sheet; `None` where it's gone from the file.
    fn location(&self, path: &Path, span: crate::ast::Span) -> Option<Value> {
        let range = match self.files.file_source(path) {
            Some(_) => self.range(path, span)?,
            None => {
                let mut sheets = self.references.values().flat_map(|refs| &refs.sheets);
                span_to_range(&sheets.find(|sheet| sheet.path == path)?.text, span)
            }
        };
        Some(json!({ "uri": path_to_uri(path), "range": range }))
    }

    fn notify(&mut self, method: &str, params: Value) {
        let msg = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        write_message(&mut self.out, &msg);
    }

    /// Answer request `id` with `result`, or with the error it says.
    fn answer(&mut self, id: Value, result: Result<Value, String>) {
        match result {
            Ok(result) => self.respond(id, result),
            Err(message) => {
                let error = json!({ "code": REQUEST_FAILED, "message": message });
                write_message(&mut self.out, &json!({ "jsonrpc": "2.0", "id": id, "error": error }));
            }
        }
    }

    fn respond(&mut self, id: Value, result: Value) {
        let msg = json!({ "jsonrpc": "2.0", "id": id, "result": result });
        write_message(&mut self.out, &msg);
    }
}

/// Entry point for `ccss --lsp`. `src_dir`, when given, is scanned for `.ccss`
/// files up front; otherwise the workspace root from `initialize` is used.
/// `print_width` is the formatter's.
pub fn run_lsp(src_dir: Option<&str>, print_width: usize) -> Result<(), String> {
    let mut server = Server::new(print_width);

    // Seed from an explicit --src-dir immediately (before initialize) so the very
    // first completion has the project loaded.
    if let Some(dir) = src_dir {
        server.root = Some(PathBuf::from(dir));
        server.read_project();
    }

    // Messages are read on a thread of their own, one ahead, so that waiting for one can end.
    let (sender, messages) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut reader = io::stdin().lock();
        while let Some(message) = read_message(&mut reader).transpose() {
            if sender.send(message).is_err() {
                break;
            }
        }
    });

    // Whether a file's text has changed since the last build. The changes an editor sends together
    // are built together: a rename's, to many files, would each show errors the next one fixes. So
    // the build waits a moment for another.
    let mut changed = false;
    // Until stdin closes.
    loop {
        let wait = if changed { Duration::from_millis(1) } else { LOOK_EVERY };
        let msg = match messages.recv_timeout(wait) {
            Ok(message) => message.map_err(|e| e.to_string())?,
            Err(RecvTimeoutError::Timeout) => {
                if changed || server.references_changed() {
                    server.refresh();
                    changed = false;
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let id = msg.get("id").cloned();
        let changes = ["didOpen", "didChange", "didSave", "didClose"];
        if method.strip_prefix("textDocument/").is_some_and(|m| changes.contains(&m)) {
            changed = true;
        } else if changed {
            server.refresh();
            changed = false;
        }
        match method {
            "initialize" => {
                // If no --src-dir was given, discover .ccss under the workspace root.
                if src_dir.is_none()
                    && let Some(root) = workspace_root(&msg)
                {
                    server.root = Some(root);
                    server.read_project();
                }
                // A client that can't ask first is told only that there's rename.
                let asks = msg.pointer("/params/capabilities/textDocument/rename/prepareSupport");
                let rename = match asks.and_then(Value::as_bool) {
                    Some(true) => json!({ "prepareProvider": true }),
                    _ => json!(true),
                };
                let result = json!({
                    "capabilities": {
                        "textDocumentSync": 1, // Full
                        "completionProvider": {
                            "triggerCharacters": ["-", "(", "[", " ", ":", ".", "/", "@"]
                        },
                        "hoverProvider": true,
                        "definitionProvider": true,
                        "colorProvider": true,
                        "codeActionProvider": { "codeActionKinds": ["quickfix"] },
                        "documentFormattingProvider": true,
                        "referencesProvider": true,
                        "renameProvider": rename,
                        "documentSymbolProvider": true,
                        "workspaceSymbolProvider": true
                    },
                    "serverInfo": { "name": "ccss-lsp" }
                });
                if let Some(id) = id {
                    server.respond(id, result);
                }
            }
            "initialized" => {}
            "textDocument/didOpen" => {
                if let Some((path, text)) = doc_open_params(&msg) {
                    server.ingest(path, text);
                }
            }
            "textDocument/didChange" => {
                if let Some((path, text)) = doc_change_params(&msg) {
                    server.ingest(path, text);
                }
            }
            "textDocument/didSave" => {
                // Re-read from disk in case the saved buffer wasn't the last change
                // seen, and so non-open sibling files stay fresh on save.
                if let Some(path) = doc_uri_path(&msg)
                    && let Ok(text) = std::fs::read_to_string(&path)
                {
                    server.ingest(path, text);
                }
                server.read_known();
            }
            "textDocument/didClose" => {
                if let Some(path) = doc_uri_path(&msg) {
                    server.close(path);
                }
            }
            "textDocument/hover" => {
                let result = hover_request(&server, &msg);
                if let Some(id) = id {
                    server.respond(id, result);
                }
            }
            "textDocument/definition" => {
                let result = definition_request(&server, &msg);
                if let Some(id) = id {
                    server.respond(id, result);
                }
            }
            "textDocument/documentColor" => {
                let result = color_request(&server, &msg);
                if let Some(id) = id {
                    server.respond(id, result);
                }
            }
            // How a color picked at a swatch would be written there: the swatches are of tokens,
            // whose values are written elsewhere, so there's no edit to offer.
            "textDocument/colorPresentation" => {
                if let Some(id) = id {
                    server.respond(id, json!([]));
                }
            }
            "textDocument/completion" => {
                let result = completion_request(&server, &msg);
                if let Some(id) = id {
                    server.respond(id, result);
                }
            }
            "textDocument/codeAction" => {
                let result = code_actions(&server, &msg);
                if let Some(id) = id {
                    server.respond(id, result);
                }
            }
            "textDocument/formatting" => {
                let result = format_request(&server, &msg);
                if let Some(id) = id {
                    server.respond(id, result);
                }
            }
            "textDocument/references" => {
                let result = references_request(&mut server, &msg);
                if let Some(id) = id {
                    server.respond(id, result);
                }
            }
            "textDocument/prepareRename" => {
                let result = rename_request(&mut server, &msg, None);
                if let Some(id) = id {
                    server.answer(id, result);
                }
            }
            "textDocument/rename" => {
                let new = msg.pointer("/params/newName").and_then(Value::as_str).unwrap_or("");
                let result = rename_request(&mut server, &msg, Some(new));
                if let Some(id) = id {
                    server.answer(id, result);
                }
            }
            "textDocument/documentSymbol" => {
                let path = doc_uri_path(&msg);
                let result = path.map_or(Value::Null, |path| server.document_symbols(&path));
                if let Some(id) = id {
                    server.respond(id, result);
                }
            }
            "workspace/symbol" => {
                let query = msg.pointer("/params/query").and_then(Value::as_str).unwrap_or("");
                let result = server.workspace_symbols(query);
                if let Some(id) = id {
                    server.respond(id, result);
                }
            }
            "shutdown" => {
                if let Some(id) = id {
                    server.respond(id, Value::Null);
                }
            }
            "exit" => break,
            _ => {
                // Unknown request: reply with null so the client isn't left waiting.
                if let Some(id) = id {
                    server.respond(id, Value::Null);
                }
            }
        }
    }
    Ok(())
}

fn completion_request(server: &Server, msg: &Value) -> Value {
    let path = match doc_uri_path(msg) {
        Some(p) => p,
        None => return json!({ "isIncomplete": false, "items": [] }),
    };
    let (line, character) = request_position(msg);
    let Some(text) = server.docs.get(&path) else {
        return json!({ "isIncomplete": false, "items": [] });
    };
    // These go on with a class (`p-1.5`, `bg-red-500/20`, `@sm:p-4`), and elsewhere with nothing to
    // complete (`0.5s`).
    let trigger = msg.pointer("/params/context/triggerCharacter").and_then(Value::as_str);
    if trigger.is_some_and(|c| [".", "/", "@"].contains(&c))
        && classify(text, position_to_offset(text, line, character)) != CompletionContext::Compose
    {
        return json!({ "isIncomplete": false, "items": [] });
    }
    server.complete(&path, text, line, character)
}

fn hover_request(server: &Server, msg: &Value) -> Value {
    let path = match doc_uri_path(msg) {
        Some(p) => p,
        None => return Value::Null,
    };
    let (line, character) = request_position(msg);
    match server.docs.get(&path) {
        Some(text) => server.hover(&path, text, line, character),
        None => Value::Null,
    }
}

fn definition_request(server: &Server, msg: &Value) -> Value {
    let path = match doc_uri_path(msg) {
        Some(p) => p,
        None => return Value::Null,
    };
    let (line, character) = request_position(msg);
    match server.docs.get(&path) {
        Some(text) => server.definition(&path, text, line, character),
        None => Value::Null,
    }
}

/// The file and the byte offset a request is about, once the files no editor has open are as they
/// are on disk ([`Server::read_project`]); `None` for a file that isn't open.
fn project_position(server: &mut Server, msg: &Value) -> Option<(PathBuf, usize)> {
    if server.read_project() {
        server.refresh();
    }
    let path = doc_uri_path(msg)?;
    let (line, character) = request_position(msg);
    let offset = position_to_offset(server.docs.get(&path)?, line, character);
    Some((path, offset))
}

fn references_request(server: &mut Server, msg: &Value) -> Value {
    let Some((path, offset)) = project_position(server, msg) else { return Value::Null };
    let declarations = msg.pointer("/params/context/includeDeclaration").and_then(Value::as_bool);
    server.references(&path, offset, declarations.unwrap_or(true))
}

/// What a rename to `new` changes, or, without one, what would be renamed.
fn rename_request(server: &mut Server, msg: &Value, new: Option<&str>) -> Result<Value, String> {
    let Some((path, offset)) = project_position(server, msg) else { return Ok(Value::Null) };
    match new {
        Some(new) => server.rename(&path, offset, new),
        None => server.renameable(&path, offset),
    }
}

fn color_request(server: &Server, msg: &Value) -> Value {
    let path = match doc_uri_path(msg) {
        Some(p) => p,
        None => return json!([]),
    };
    match server.docs.get(&path) {
        Some(text) => server.document_colors(&path, text),
        None => json!([]),
    }
}

/// The edits that format a document as `ccss --format` would ([`crate::format::edits`]); null for one
/// that doesn't parse, whose error is shown already. The request's options, a tab's width and
/// whether to indent with spaces, aren't read: the formatter has one style.
fn format_request(server: &Server, msg: &Value) -> Value {
    let Some(text) = doc_uri_path(msg).and_then(|path| server.docs.get(&path)) else {
        return Value::Null;
    };
    let Ok(formatted) = crate::format::format_ccss_with_width(text, server.print_width) else {
        return Value::Null;
    };
    // Each position is found from the one before it: a file formatted for the first time has an
    // edit a line.
    let (mut at, mut line, mut character) = (0, 0u64, 0u64);
    let mut position = |offset: usize| {
        for c in text[at..offset].chars() {
            if c == '\n' {
                (line, character) = (line + 1, 0);
            } else {
                character += c.len_utf16() as u64;
            }
        }
        at = offset;
        json!({ "line": line, "character": character })
    };
    crate::format::edits(text, &formatted)
        .into_iter()
        .map(|(span, new)| {
            let (start, end) = (position(span.start), position(span.end));
            json!({ "range": { "start": start, "end": end }, "newText": new })
        })
        .collect()
}

fn request_position(msg: &Value) -> (u64, u64) {
    let pos = msg.pointer("/params/position");
    let line = pos.and_then(|p| p.get("line")).and_then(Value::as_u64).unwrap_or(0);
    let character = pos.and_then(|p| p.get("character")).and_then(Value::as_u64).unwrap_or(0);
    (line, character)
}

// ── diagnostics + rendering helpers ──────────────────────────────────────────

/// The diagnostics of the `ccss.json` at `config`: what reading its reference sheets said
/// ([`References`]), its errors, then its warnings, each at the file's start.
fn config_diagnostics(config: &Path, refs: &References) -> Vec<Value> {
    let text = std::fs::read_to_string(config).unwrap_or_default();
    let errors = refs.errors.iter().map(|e| located_diagnostic(&text, e, severity::ERROR));
    let warnings = refs.warnings.iter().map(|w| located_diagnostic(&text, w, severity::WARNING));
    errors.chain(warnings).collect()
}

/// An error or a warning of `text` as a diagnostic of `severity`: the project's errors and
/// warnings are [`crate::diag`]'s `<path>:<line>:<column>: <message>`, shown at that place
/// without the path; one with no place is shown on the first line. A message that names a
/// replacement ([`crate::diag::did_you_mean`]) or says a `;` is missing
/// ([`crate::diag::semicolon_missing_before`]) is said at a name: its diagnostic covers that name
/// and carries the fix, for a quick fix ([`code_actions`]): the replacement for the name, or a
/// `;` after what's before it. One that says a `;` ends nothing
/// ([`crate::diag::EXTRA_SEMICOLON`]) covers the `;`, and its fix removes it.
fn located_diagnostic(text: &str, reported: &str, severity: u8) -> Value {
    let (at, message) = match crate::diag::read(reported) {
        Some((_, Some(place), message)) => (Some(crate::diag::offset(text, place)), message),
        Some((_, None, message)) => (None, message),
        None => (None, reported),
    };
    let start = at.unwrap_or(0);
    let mut diagnostic = json!({
        "range": span_to_range(text, crate::ast::Span { start, end: start }),
        "severity": severity,
        "source": "ccss",
        "message": message,
    });
    let Some(start) = at else { return diagnostic };
    if message == crate::diag::EXTRA_SEMICOLON {
        let range = span_to_range(text, crate::ast::Span { start, end: start + 1 });
        diagnostic["range"] = range.clone();
        let edit = json!({ "range": range, "newText": "" });
        diagnostic["data"] = json!({ "title": "Remove the `;`", "edit": edit });
        return diagnostic;
    }
    let end = name_end(text, start);
    if end == start {
        return diagnostic;
    }
    let name = crate::ast::Span { start, end };
    let fix = if let Some(replacement) = crate::diag::suggestion(message) {
        Some(quick_fix(text, name, replacement))
    } else if crate::diag::says_semicolon_missing(message) {
        let after = text[..start].trim_end().len();
        let edit = span_to_range(text, crate::ast::Span { start: after, end: after });
        let title = format!("Add the `;` before `{}`", &text[start..end]);
        Some(json!({ "title": title, "edit": { "range": edit, "newText": ";" } }))
    } else {
        None
    };
    if let Some(fix) = fix {
        diagnostic["range"] = span_to_range(text, name);
        diagnostic["data"] = fix;
    }
    diagnostic
}

/// The fix that writes `replacement` over `name` of `text`, as a diagnostic's `data`
/// ([`code_actions`]).
fn quick_fix(text: &str, name: crate::ast::Span, replacement: &str) -> Value {
    json!({
        "title": format!("Change `{}` to `{replacement}`", &text[name.start..name.end]),
        "edit": { "range": span_to_range(text, name), "newText": replacement },
    })
}

/// The end of the name or the string that starts at byte `at` of `text`: a string's is past its
/// closing quote ([`crate::checks::string_end`]); a property's, a class's, a custom property's, a
/// variant's or an option's name ends at a space, at one of `;{}:()[],`, or at a quote.
fn name_end(text: &str, at: usize) -> usize {
    if let Some(close) = crate::checks::string_end(text, at) {
        return close + 1;
    }
    let stop = |c: char| c.is_whitespace() || ";{}:()[],'\"".contains(c);
    text[at..].find(stop).map_or(text.len(), |n| at + n)
}

/// The quick fixes for the diagnostics last published for the file at `path` whose ranges meet
/// the request's: each the edit its diagnostic carries ([`located_diagnostic`]). None when the
/// request asks only for other kinds of action.
fn code_actions(server: &Server, msg: &Value) -> Value {
    let params = &msg["params"];
    let wanted = params["context"]["only"].as_array().is_none_or(|only| {
        only.iter().filter_map(Value::as_str).any(|kind| kind == "quickfix")
    });
    let (Some(path), true) = (doc_uri_path(msg), wanted) else {
        return json!([]);
    };
    let Some(published) = server.published.get(&path) else {
        return json!([]);
    };
    let at = |p: &Value| (p["line"].as_u64().unwrap_or(0), p["character"].as_u64().unwrap_or(0));
    let (from, to) = (at(&params["range"]["start"]), at(&params["range"]["end"]));
    let uri = path_to_uri(&path);
    let actions: Vec<Value> = published
        .iter()
        .filter_map(|d| {
            let fix = d.get("data")?;
            let (start, end) = (at(&d["range"]["start"]), at(&d["range"]["end"]));
            if start > to || end < from {
                return None;
            }
            Some(json!({
                "title": fix["title"],
                "kind": "quickfix",
                "diagnostics": [d],
                // One fix, which addresses the diagnostic: the nearest name ccss knows, or the
                // missing or the extra `;`.
                "isPreferred": true,
                "edit": { "changes": { uri.clone(): [fix["edit"]] } },
            }))
        })
        .collect();
    json!(actions)
}

/// Convert a byte span into `text` to an LSP range.
fn span_to_range(text: &str, span: crate::ast::Span) -> Value {
    let (sl, sc) = offset_to_position(text, span.start);
    let (el, ec) = offset_to_position(text, span.end);
    json!({ "start": {"line": sl, "character": sc}, "end": {"line": el, "character": ec} })
}

/// Where each line of a text starts, to find many positions in it: [`offset_to_position`] reads the
/// text from its start for each.
struct Lines<'t> {
    text: &'t str,
    starts: Vec<usize>,
}

impl<'t> Lines<'t> {
    fn new(text: &'t str) -> Self {
        let starts = std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1));
        Lines { text, starts: starts.collect() }
    }

    fn range(&self, span: crate::ast::Span) -> Value {
        let position = |offset: usize| {
            let line = self.starts.partition_point(|start| *start <= offset) - 1;
            let character = self.text[self.starts[line]..offset].encode_utf16().count();
            json!({ "line": line, "character": character })
        };
        json!({ "start": position(span.start), "end": position(span.end) })
    }
}

/// LSP `SymbolKind` values.
mod symbol_kind {
    pub const MODULE: u8 = 2;
    pub const CLASS: u8 = 5;
    pub const ENUM: u8 = 10;
    pub const VARIABLE: u8 = 13;
    pub const ENUM_MEMBER: u8 = 22;
}

/// An entry of a file's outline as an LSP `DocumentSymbol`.
fn document_symbol(entry: &crate::outline::Entry, lines: &Lines) -> Value {
    use crate::outline::Kind;
    let kind = match entry.kind {
        Kind::Rule => symbol_kind::CLASS,
        Kind::Block => symbol_kind::MODULE,
        Kind::Variant => symbol_kind::ENUM,
        Kind::Option => symbol_kind::ENUM_MEMBER,
        Kind::Property => symbol_kind::VARIABLE,
    };
    let children = entry.children.iter().map(|child| document_symbol(child, lines));
    let children: Vec<Value> = children.collect();
    json!({
        "name": entry.name,
        "kind": kind,
        "range": lines.range(entry.span),
        "selectionRange": lines.range(entry.name_span),
        "children": children,
    })
}

/// A one-line completion `detail` summarising a var's values — the first set
/// value, or "unset" if every declaration is unset, or none if none gives a value.
fn var_detail(decls: &[(&Path, &VarDecl)]) -> Option<String> {
    let mut values = decls.iter().map(|(_, v)| v).filter(|v| !v.value.is_empty()).peekable();
    values.peek()?;
    Some(match values.find(|v| v.value.trim() != "unset") {
        // A token of a library: its value is what tells it from the next.
        Some(v) if matches!(v.source, VarSource::Reference { .. }) => v.value.clone(),
        Some(v) => format!("{} = {}", variant_label(&v.source), v.value),
        None => "unset".to_string(),
    })
}

/// Markdown documentation block for a declared custom property: every declaration with its
/// source (axis/variant, :root, @constants, a reference sheet) and value, after its `color` if it
/// has one. The color is first because VS Code draws a completion's swatch only from a color its
/// documentation starts or ends with.
fn render_var_doc(name: &str, decls: &[(&Path, &VarDecl)], color: Option<RGBA>) -> String {
    let color = color.map(|color| format!("{}\n\n", color_text(color))).unwrap_or_default();
    let values = match decls {
        [] => "_declared, with no value to show_".to_string(),
        _ => render_var_values(decls),
    };
    format!("{color}**`{name}`**\n\n{values}")
}

/// Markdown for a class of a reference sheet: its name, the sheet, the package it's from with the
/// version installed, the comment above it, and its rules.
fn render_outside(name: &str, shown: &Shown) -> String {
    let sheet = shown.sheet;
    let package = sheet.package().map(|package| format!(" ({package})")).unwrap_or_default();
    let comment = crate::outside::comment_above(&sheet.text, shown.written.start);
    let comment = comment.map(|comment| format!("{comment}\n\n")).unwrap_or_default();
    let rules = render_rules(&shown.rules);
    format!("class **`{name}`** of the reference sheet `{}`{package}\n\n{comment}{rules}", sheet.name)
}

/// A class's rules as a block of CSS: whole ones while they're within [`RULES_SHOWN`] lines, the
/// first whatever its length, then how many more there are.
fn render_rules(rules: &[String]) -> String {
    let mut lines = 0;
    let within = |rule: &&String| {
        let before = lines;
        lines += rule.lines().count();
        before == 0 || lines <= RULES_SHOWN
    };
    let shown: Vec<&str> = rules.iter().take_while(within).map(String::as_str).collect();
    let more = match rules.len() - shown.len() {
        0 => String::new(),
        1 => "\n\nand 1 more rule".to_string(),
        more => format!("\n\nand {more} more rules"),
    };
    format!("```css\n{}```{more}", shown.concat())
}

/// What's said of a class a generator lists and its sheet doesn't have yet.
fn awaited(generator: &str, class: &str) -> String {
    format!(
        "'{class}' is {generator}'s, and isn't in its sheet yet: the dev server adds it when the file \
         is saved, and so does a Vite build or `ccss-types`"
    )
}

/// The per-declaration value list (shared by hover and inject-mint rendering).
fn render_var_values(decls: &[(&Path, &VarDecl)]) -> String {
    if decls.is_empty() {
        return "_no value declared in any variant_".to_string();
    }
    let mut lines = String::new();
    for (_, v) in decls {
        let value = match v.value.as_str() {
            "" => "no value".to_string(),
            value => format!("`{value}`"),
        };
        lines.push_str(&format!("- `{}`: {value}\n", variant_label(&v.source)));
    }
    lines
}

fn variant_label(source: &VarSource) -> String {
    match source {
        VarSource::Theme { axis, variant } => format!("{axis}/{variant}"),
        VarSource::Tokens => "@constants".to_string(),
        VarSource::Constants { axis } => format!("@constants[{axis}]"),
        VarSource::Root => ":root".to_string(),
        VarSource::Selector(sel) => sel.clone(),
        VarSource::Reference { sheet, block } => format!("{sheet} {block}").trim_end().to_string(),
    }
}

// ── param extraction ─────────────────────────────────────────────────────────

fn doc_uri_path(msg: &Value) -> Option<PathBuf> {
    msg.pointer("/params/textDocument/uri").and_then(Value::as_str).map(uri_to_path)
}

fn doc_open_params(msg: &Value) -> Option<(PathBuf, String)> {
    let td = msg.pointer("/params/textDocument")?;
    let path = uri_to_path(td.get("uri")?.as_str()?);
    let text = td.get("text")?.as_str()?.to_string();
    Some((path, text))
}

fn doc_change_params(msg: &Value) -> Option<(PathBuf, String)> {
    let path = doc_uri_path(msg)?;
    // Full sync: the single content change carries the whole document text.
    let changes = msg.pointer("/params/contentChanges")?.as_array()?;
    let text = changes.last()?.get("text")?.as_str()?.to_string();
    Some((path, text))
}

fn workspace_root(msg: &Value) -> Option<PathBuf> {
    if let Some(folders) = msg
        .pointer("/params/workspaceFolders")
        .and_then(Value::as_array)
        && let Some(uri) = folders
            .first()
            .and_then(|f| f.get("uri"))
            .and_then(Value::as_str)
    {
        return Some(uri_to_path(uri));
    }
    msg.pointer("/params/rootUri").and_then(Value::as_str).map(uri_to_path)
}

// ── URI <-> path (file:// only; minimal percent-decoding) ────────────────────

fn uri_to_path(uri: &str) -> PathBuf {
    let rest = uri.strip_prefix("file://").unwrap_or(uri);
    // `file:///abs` is `/abs`. A host (`file://host/abs`) isn't taken off: editors send none.
    PathBuf::from(percent_decode(rest))
}

fn path_to_uri(path: &Path) -> String {
    let s = path.to_string_lossy();
    format!("file://{}", percent_encode_path(&s))
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push(h * 16 + l);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Percent-encode only characters that must be escaped in a path segment; `/` is
/// kept as the separator. Good enough for typical filesystem paths.
fn percent_encode_path(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

// ── JSON-RPC framing over stdio ──────────────────────────────────────────────

/// Read one LSP message: `Content-Length: N\r\n\r\n<N bytes of JSON>`. Returns
/// `Ok(None)` at clean EOF.
fn read_message<R: BufRead>(reader: &mut R) -> io::Result<Option<Value>> {
    let mut content_length: Option<usize> = None;
    loop {
        let mut header = String::new();
        let n = reader.read_line(&mut header)?;
        if n == 0 {
            return Ok(None); // EOF
        }
        let trimmed = header.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break; // end of headers
        }
        if let Some(v) = trimmed.strip_prefix("Content-Length:") {
            content_length = v.trim().parse().ok();
        }
    }
    let len = match content_length {
        Some(l) => l,
        None => return Ok(None),
    };
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    match serde_json::from_slice(&buf) {
        Ok(v) => Ok(Some(v)),
        Err(_) => Ok(Some(Value::Null)), // ignore malformed frame, keep the loop alive
    }
}

fn write_message<W: Write>(out: &mut W, msg: &Value) {
    let body = msg.to_string();
    let _ = write!(out, "Content-Length: {}\r\n\r\n{}", body.len(), body);
    let _ = out.flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::symbols::ProjectSymbols;

    #[test]
    fn a_parse_error_is_shown_at_its_place_without_its_path() {
        let d = located_diagnostic("a\n  é b", "/w/a.ccss:2:5: no value", severity::ERROR);
        assert_eq!(d["range"]["start"], json!({"line": 1, "character": 4}));
        assert_eq!(d["message"], "no value");
        let d = located_diagnostic("a", "/w/a.ccss: unreadable", severity::ERROR);
        assert_eq!(
            (d["range"]["start"].clone(), d["message"].clone()),
            (json!({"line": 0, "character": 0}), json!("unreadable"))
        );
    }

    /// A file's error is the CLI's, at the same place with the same text: a `//` comment in a
    /// value, which compiler/tests/diagnostics.rs has the CLI and `--format` say at 2:13.
    #[test]
    fn a_misplaced_line_comment_is_said_where_the_cli_says_it() {
        let text = ".a {\n  margin: 0 // top\n    auto;\n}\n";
        let errors = IncrementalProject::new()
            .set_file(PathBuf::from("/w/a.ccss"), text.to_string())
            .unwrap_err();
        let d = located_diagnostic(text, &errors[0], severity::ERROR);
        assert_eq!(d["range"]["start"], json!({"line": 1, "character": 12}));
        assert_eq!(
            d["message"],
            "a `//` comment can start only after a `;`, `{` or `}`, on that line or a later one: a \
             declaration's goes after its `;`"
        );
    }

    fn syms() -> ProjectSymbols {
        ProjectSymbols {
            components: vec!["button".into(), "focus-ring".into()],
            custom_props: vec!["--button-color".into(), "--shadow-1".into()],
            axes: vec![("palette".into(), vec!["dark".into(), "light".into()])],
        }
    }

    // `█` marks the cursor; returns (text, offset).
    fn at(s: &str) -> (String, usize) {
        let off = s.find('█').expect("marker");
        (s.replace('█', ""), off)
    }

    #[test]
    fn compose_block_is_compose() {
        let (t, o) = at(".a { @compose { foc█ } }");
        assert_eq!(classify(&t, o), CompletionContext::Compose);
    }

    #[test]
    fn inject_block_is_inject() {
        let (t, o) = at(".a { @inject { wid█ } }");
        assert_eq!(classify(&t, o), CompletionContext::Inject);
    }

    #[test]
    fn inside_var_is_var() {
        let (t, o) = at(".a { color: var(--but█); }");
        assert_eq!(classify(&t, o), CompletionContext::Var);
    }

    #[test]
    fn closed_var_is_not_var() {
        let (t, o) = at(".a { color: var(--x) █; }");
        assert_ne!(classify(&t, o), CompletionContext::Var);
    }

    #[test]
    fn property_position_in_rule() {
        let (t, o) = at(".a { disp█ }");
        assert_eq!(classify(&t, o), CompletionContext::Property);
    }

    #[test]
    fn value_position_in_rule() {
        let (t, o) = at(".a { display: fl█ }");
        assert_eq!(classify(&t, o), CompletionContext::Value);
    }

    #[test]
    fn axis_bracket_returns_axis() {
        let (t, o) = at("@palette[dar█]");
        assert_eq!(classify(&t, o), CompletionContext::AxisVariant("palette".into()));
    }

    #[test]
    fn top_level_is_none() {
        let (t, o) = at(".a {} █");
        assert_eq!(classify(&t, o), CompletionContext::None);
    }

    #[test]
    fn a_class_is_completed_whole() {
        for (text, class) in [
            (".a { @compose { p-█ } }", "p-"),
            (".a { @compose { p-2;hover:bg-red-500/2█ } }", "hover:bg-red-500/2"),
            (".a { @compose {dark:w-[1█ } }", "dark:w-[1"),
            (".a { @compose { @max-[6█ } }", "@max-["),
            (".a { @compose { █ } }", ""),
        ] {
            let (t, o) = at(text);
            assert_eq!(classify(&t, o), CompletionContext::Compose, "{text}");
            assert!(t[class_start(&t, o)..o].starts_with(class), "{text}");
        }
    }

    #[test]
    fn a_long_classs_rules_are_cut_at_a_rule() {
        let rule = |lines: usize| format!(".a {{\n{}}}\n", "  b: c;\n".repeat(lines));
        let shown = |rules: &[String]| render_rules(rules).matches(".a {").count();
        assert_eq!(shown(&[rule(1), rule(1)]), 2);
        assert_eq!(shown(&[rule(60), rule(1)]), 1);
        let long = render_rules(&[rule(18), rule(18), rule(1), rule(1)]);
        assert!(long.ends_with("```\n\nand 2 more rules"), "{long}");
        assert!(render_rules(&[rule(38), rule(1)]).ends_with("```\n\nand 1 more rule"));
    }

    #[test]
    fn candidates_for_var_are_custom_props() {
        let c = candidates(&CompletionContext::Var, &syms());
        assert!(c.iter().any(|(l, _)| l == "--button-color"));
    }

    #[test]
    fn candidates_for_axis_variant() {
        let c = candidates(&CompletionContext::AxisVariant("palette".into()), &syms());
        let labels: Vec<_> = c.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(labels, vec!["dark", "light"]);
    }

    #[test]
    fn property_candidates_nonempty() {
        let c = candidates(&CompletionContext::Property, &syms());
        assert!(c.iter().any(|(l, _)| l == "display"));
    }

    #[test]
    fn token_start_spans_kebab_and_dashes() {
        let text = "color: var(--button-co";
        let start = token_start(text, text.len());
        assert_eq!(&text[start..], "--button-co");
    }

    #[test]
    fn position_offset_roundtrip_ascii() {
        let text = "abc\ndefg\nhi";
        let off = position_to_offset(text, 1, 2); // 'f'
        assert_eq!(off, 6);
        assert_eq!(offset_to_position(text, 6), (1, 2));
    }

    #[test]
    fn position_offset_utf16() {
        // 'é' is 1 UTF-16 unit but 2 UTF-8 bytes.
        let text = "aé b";
        // character index 2 (a=0, é=1, space=2) → byte offset of the space.
        let off = position_to_offset(text, 0, 2);
        assert_eq!(&text[off..], " b");
        assert_eq!(offset_to_position(text, off), (0, 2));
    }

    #[test]
    fn a_place_is_carried_to_another_text_or_isnt_there() {
        let held = ".a {\n}\n.b {\n}\n.c {\n}\n";
        let now = "/* — */ .a {\n}\n.b {\n}\n.c {\n  x\n.d {";
        let find = |text: &str, name: &str| text.find(name).unwrap();
        for name in ["a {", ".b", "b {", ".c", "c {"] {
            // `.a`'s line changed, so its place isn't known; the others' are.
            let there = (name != "a {").then(|| find(now, name));
            assert_eq!(carried(held, now, find(held, name)), there, "{name}");
            let back = (name != "a {").then(|| find(held, name));
            assert_eq!(carried(now, held, find(now, name)), back, "{name}");
        }
        // A name typed on is another name, and a line there twice could be either.
        assert_eq!(carried(".ab {", ".abc {", 3), None);
        assert_eq!(carried(held, now, find(held, "}\n.b")), None);
        // Text put in just before a name, and just after one.
        assert_eq!(carried("{ --gap: 1", "{ x; --gap: 1", 2), Some(5));
        assert_eq!(carried("{ --gap: 1", "{ --gap /* x */: 1", 2), Some(2));
        // The ends, and the same text.
        assert_eq!(carried("— a", "— b — a", "— a".len()), Some("— b — a".len()));
        assert_eq!(carried(held, held, 9), Some(9));
    }

    #[test]
    fn uri_path_roundtrip() {
        let p = uri_to_path("file:///home/user/a%20b/x.ccss");
        assert_eq!(p, PathBuf::from("/home/user/a b/x.ccss"));
        assert_eq!(path_to_uri(&p), "file:///home/user/a%20b/x.ccss");
    }

    #[test]
    fn a_color_is_said_in_srgb_and_what_isnt_one_color_isnt() {
        let said = |value| srgb(value).map(color_text);
        assert_eq!(said("oklch(63.7% 0.237 25.331)").as_deref(), Some("#fb2c36"));
        assert_eq!(said("#FFF").as_deref(), Some("#ffffff"));
        assert_eq!(said("rgb(255 0 0 / 50%)").as_deref(), Some("rgba(255, 0, 0, 0.50)"));
        for value in ["currentColor", "CanvasText", "light-dark(red, blue)", "0.25rem", "red blue", "var(--x)", ""] {
            assert_eq!(said(value), None, "{value}");
        }
    }
}
