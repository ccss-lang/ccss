//! ccss theme sheets: the part of ccss that themes are written in, read, and edited in place.
//!
//! A theme sheet is blocks of custom properties: a variant of an axis, `@<axis>[<variant>] { … }`,
//! and an axis's invariant tokens, `@constants[<axis>] { … }`. Around them there may be comments
//! (`/* … */`, and ccss's `// …`), other at-rules (`@keyframes`, `@media`, a bare
//! `@constants { … }`, ccss's `@import`) and selector rules; those are passed over. `@name`,
//! `@input`, `@use` and `@tokens`, bare or an axis's, are errors, as they are to the compiler, so
//! a sheet is never read differently from how ccss compiles it.
//!
//! ```
//! use ccss_theme::Sheet;
//!
//! let mut sheet = Sheet::parse("@palette[dark] {\n  --accent: var(--blue); /* mine */\n}\n").unwrap();
//! assert_eq!(sheet.get("palette", "dark", "--accent"), Some("var(--blue)"));
//! sheet.set("palette", "dark", "--accent", "oklch(from var(--blue) max(l, 0.62) c h)");
//! sheet.set("palette", "dark", "--pattern", "dots");
//! assert_eq!(
//!     sheet.text(),
//!     "@palette[dark] {\n  --accent: oklch(from var(--blue) max(l, 0.62) c h); /* mine */\n  --pattern: dots;\n}\n"
//! );
//! ```
//!
//! # Rules
//!
//! The rules a component's look is written in (`.button { … &[data-pressed] { … } }`) are read by
//! [`rules()`], as written: for what draws a component without a browser, from the sheet the web's
//! build compiles. See [`Rule`].
//!
//! # Values
//!
//! A value is kept as written: never evaluated, normalised or checked beyond finding where it
//! ends. It runs from its `:` to its `;` (or its block's `}`) outside brackets and strings, may
//! span lines, and is trimmed of the whitespace and comments at its ends. Brackets (`()`, `[]`,
//! `{}`) in it nest and must match; strings (`"…"`, `'…'`) may hold anything, with `\` escaping.
//! A `//` comment can't be in a declaration (between its name and its end): one there is an
//! error, and in parentheses and brackets `//` is no comment, so `url(//host/a.png)` is a value.
//! [`length`] is the one place that evaluates: a length's value, once its reader has put its
//! `var()`s in, worked out to pixels.
//!
//! # Edits
//!
//! [`Sheet::set`], [`Sheet::unset`], [`Sheet::rename`] and [`Sheet::remove`] change the sheet's text
//! where they must and nowhere else: every comment, space and line around them, and the order of
//! everything, stays as it was.
//!
//! # The compiler
//!
//! This is the one parser of the theme-block language. ccss's compiler finds where its theme
//! blocks are and reads each with [`Block::parse_at`].

use std::ops::Range;

pub mod length;
mod rules;

pub use rules::{AtRule, Rule, rules};

/// A declaration: its name and its value as written. In a theme block, a custom property (its
/// name with its `--`); in a rule, a property (`color`) or a custom property.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decl {
    pub name: String,
    /// As written, less the whitespace and comments at its ends.
    pub value: String,
    name_span: Range<usize>,
    value_span: Range<usize>,
    /// Past its `;`; or, the last in its block and without one, its value's end.
    end: usize,
    semicolon: bool,
}

impl Decl {
    /// Where its name is in the text it was read from.
    pub fn name_span(&self) -> Range<usize> {
        self.name_span.clone()
    }

    /// Where its value is in the text it was read from (an empty value: where one would go).
    pub fn value_span(&self) -> Range<usize> {
        self.value_span.clone()
    }

    /// The whole declaration: from its name to past its `;` (to its value's end, without one).
    pub fn span(&self) -> Range<usize> {
        self.name_span.start..self.end
    }
}

/// A block: a variant of an axis (`@<axis>[<variant>]`), or an axis's constants
/// (`@constants[<axis>]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub axis: String,
    /// `None` for an axis's constants.
    pub variant: Option<String>,
    pub decls: Vec<Decl>,
    /// Whether it's an axis's constants.
    constants: bool,
    span: Range<usize>,
    open: usize,
    close: usize,
}

impl Block {
    /// Read the block whose `@` is at byte `at` of `text`. Its spans (and its declarations') are
    /// into `text`, and it ends at `span().end`; what's after that isn't read.
    pub fn parse_at(text: &str, at: usize) -> Result<Block, SheetError> {
        let mut cur = Cursor { text, at };
        if cur.byte() != Some(b'@') {
            return Err(cur.error("`@`"));
        }
        cur.block()
    }

    /// Where the block is in the text it was read from: from its `@` to past its `}`.
    pub fn span(&self) -> Range<usize> {
        self.span.clone()
    }

    /// Its at-rule's name, without the `@`: `constants` for an axis's constants, the axis for a
    /// variant.
    pub fn keyword(&self) -> &str {
        if self.constants {
            "constants"
        } else {
            &self.axis
        }
    }
}

/// A sheet as written, and its blocks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sheet {
    text: String,
    pub blocks: Vec<Block>,
}

/// Why a sheet (or an edit) wasn't read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SheetError {
    /// Where: a byte offset into the text read (for an edit, into the argument that's wrong).
    pub at: usize,
    /// What was wanted there.
    pub wanted: &'static str,
}

impl SheetError {
    /// Where, as a line and a column (both from 1, the column in characters) of `text`.
    pub fn line_col(&self, text: &str) -> (usize, usize) {
        let mut at = self.at.min(text.len());
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        let start = line_start(text, at);
        (
            text[..start].matches('\n').count() + 1,
            text[start..at].chars().count() + 1,
        )
    }
}

impl std::fmt::Display for SheetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} wanted at byte {}", self.wanted, self.at)
    }
}

impl std::error::Error for SheetError {}

impl Sheet {
    /// Read a sheet: its blocks, with what's around them passed over.
    pub fn parse(text: &str) -> Result<Self, SheetError> {
        let mut cur = Cursor { text, at: 0 };
        if text.starts_with('\u{feff}') {
            cur.at = '\u{feff}'.len_utf8();
        }
        let mut blocks = Vec::new();
        loop {
            cur.trivia()?;
            match cur.byte() {
                None => break,
                Some(b'@') => {
                    if let Some(block) = cur.top_at_rule()? {
                        blocks.push(block);
                    }
                }
                Some(b'}') => return Err(cur.error("a rule (this `}` closes nothing)")),
                Some(_) => cur.rule(false)?,
            }
        }
        Ok(Self {
            text: text.to_string(),
            blocks,
        })
    }

    /// The sheet as written (with any edits).
    pub fn text(&self) -> &str {
        &self.text
    }

    /// A variant's block (`None`: the axis's constants). The first, if there are more than one.
    pub fn block(&self, axis: &str, variant: Option<&str>) -> Option<&Block> {
        self.matching(axis, variant).next()
    }

    /// A property of a variant, as written: its last declaration, in the last of the variant's
    /// blocks that has one, as CSS would have it.
    pub fn get(&self, axis: &str, variant: &str, name: &str) -> Option<&str> {
        self.last_decl(axis, variant, name)
            .map(|d| d.value.as_str())
    }

    /// The variants an axis has here, each once, in the order they first appear.
    pub fn variants(&self, axis: &str) -> Vec<&str> {
        let mut variants: Vec<&str> = Vec::new();
        for block in self.blocks.iter().filter(|b| b.axis == axis) {
            if let Some(variant) = block.variant.as_deref()
                && !variants.contains(&variant)
            {
                variants.push(variant);
            }
        }
        variants
    }

    /// Set a property of a variant to `value`: in place if it's there (its last declaration);
    /// else at the end of the variant's (last) block, indented as its last line, with the `;` the
    /// last declaration may lack; else in a new block at the sheet's end.
    ///
    /// # Panics
    ///
    /// If `axis` or `variant` isn't a name, `name` isn't a custom property's (`--name`), or
    /// `value` isn't one value (a `;` or `}` outside brackets and strings, an unclosed bracket,
    /// string or comment, or a `//` comment at its end). [`Sheet::try_set`] says so instead.
    pub fn set(&mut self, axis: &str, variant: &str, name: &str, value: &str) {
        if let Err(err) = self.try_set(axis, variant, name, value) {
            panic!("Sheet::set({axis:?}, {variant:?}, {name:?}, {value:?}): {err}");
        }
    }

    /// [`Sheet::set`], or why not, the sheet left as it was. The error's `at` is into the
    /// argument it's about.
    pub fn try_set(
        &mut self,
        axis: &str,
        variant: &str,
        name: &str,
        value: &str,
    ) -> Result<(), SheetError> {
        check_axis(axis)?;
        check_ident(variant, "a variant's name")?;
        check_property(name)?;
        let value = value.trim();
        let trimmed = check_value(value)?;
        let text = &self.text;
        let line = format!("{name}: {value};");
        let new = if let Some(decl) = self.last_decl(axis, variant, name) {
            splice(text, &[(decl.value_span(), value)])
        } else if let Some(block) = self.matching(axis, Some(variant)).last() {
            let mut edits: Vec<(Range<usize>, &str)> = Vec::new();
            if let Some(last) = block.decls.last()
                && !last.semicolon
            {
                edits.push((last.value_span.end..last.value_span.end, ";"));
            }
            let insert = append_to(text, block, &line);
            edits.push((insert.0..insert.0, &insert.1));
            splice(text, &edits)
        } else {
            let nl = newline(text);
            let mut new = text.clone();
            if !new.is_empty() {
                if !new.ends_with('\n') {
                    new.push_str(nl);
                }
                // A blank line before it, unless there is one.
                let before = new.trim_end_matches(['\r', '\n']);
                if !before.is_empty() && new[before.len()..].matches('\n').count() < 2 {
                    new.push_str(nl);
                }
            }
            let indent = self.indent_unit();
            new.push_str(&format!(
                "@{axis}[{variant}] {{{nl}{indent}{line}{nl}}}{nl}"
            ));
            new
        };
        match Sheet::parse(&new) {
            Ok(sheet) if sheet.get(axis, variant, name) == Some(&value[trimmed]) => {
                *self = sheet;
                Ok(())
            }
            _ => Err(SheetError {
                at: 0,
                wanted: "a value that reads back as written",
            }),
        }
    }

    /// Take a property out of a variant (every declaration of it, in each of the variant's
    /// blocks): its line too, if it has the line to itself. Whether it was there.
    pub fn unset(&mut self, axis: &str, variant: &str, name: &str) -> bool {
        let cuts: Vec<Range<usize>> = self
            .matching(axis, Some(variant))
            .flat_map(|b| &b.decls)
            .filter(|d| d.name == name)
            .map(|d| cut(&self.text, d.name_span.start, d.end))
            .collect();
        if cuts.is_empty() {
            return false;
        }
        let new = splice_out(&self.text, cuts);
        *self = Sheet::parse(&new).expect("a sheet less a property parses");
        true
    }

    /// Rename every property called `from` to `to`, in every block, values and all else kept. How
    /// many were.
    ///
    /// # Panics
    ///
    /// If `to` isn't a custom property's name. [`Sheet::try_rename`] says so instead.
    pub fn rename(&mut self, from: &str, to: &str) -> usize {
        self.try_rename(from, to)
            .unwrap_or_else(|err| panic!("Sheet::rename({from:?}, {to:?}): {err}"))
    }

    /// [`Sheet::rename`], or why not (`to` isn't a custom property's name), the sheet left as it was.
    pub fn try_rename(&mut self, from: &str, to: &str) -> Result<usize, SheetError> {
        check_property(to)?;
        let edits: Vec<(Range<usize>, &str)> = self
            .blocks
            .iter()
            .flat_map(|b| &b.decls)
            .filter(|d| d.name == from)
            .map(|d| (d.name_span(), to))
            .collect();
        if edits.is_empty() {
            return Ok(0);
        }
        let new = splice(&self.text, &edits);
        *self = Sheet::parse(&new).expect("a sheet with a property renamed parses");
        Ok(edits.len())
    }

    /// Take a variant's block out (each, if there are more than one), and its newline. Whether it
    /// was there.
    pub fn remove(&mut self, axis: &str, variant: &str) -> bool {
        let cuts: Vec<Range<usize>> = self
            .matching(axis, Some(variant))
            .map(|b| cut(&self.text, b.span.start, b.span.end))
            .collect();
        if cuts.is_empty() {
            return false;
        }
        let new = splice_out(&self.text, cuts);
        *self = Sheet::parse(&new).expect("a sheet less a block parses");
        true
    }

    fn matching<'s, 'q>(
        &'s self,
        axis: &'q str,
        variant: Option<&'q str>,
    ) -> impl DoubleEndedIterator<Item = &'s Block> + use<'s, 'q> {
        self.blocks
            .iter()
            .filter(move |b| b.axis == axis && b.variant.as_deref() == variant)
    }

    fn last_decl(&self, axis: &str, variant: &str, name: &str) -> Option<&Decl> {
        self.matching(axis, Some(variant))
            .flat_map(|b| &b.decls)
            .rfind(|d| d.name == name)
    }

    /// How a new block's lines are indented: as the last block's here (one that starts its line,
    /// with a declaration that starts its own), else two spaces.
    fn indent_unit(&self) -> &str {
        self.blocks
            .iter()
            .rev()
            .filter(|b| {
                indent(&self.text, b.span.start).is_empty() && starts_line(&self.text, b.span.start)
            })
            .filter_map(|b| b.decls.first())
            .find(|d| starts_line(&self.text, d.name_span.start))
            .map(|d| indent(&self.text, d.name_span.start))
            .filter(|i| !i.is_empty())
            .unwrap_or("  ")
    }
}

/// Where, and what, to insert to put `line` (`--name: value;`) at the end of `block`.
fn append_to(text: &str, block: &Block, line: &str) -> (usize, String) {
    let nl = newline(text);
    if starts_line(text, block.close) {
        // Its `}` is on a line of its own: a line before that.
        let indent = block_indent(text, block);
        return (line_start(text, block.close), format!("{indent}{line}{nl}"));
    }
    // After what's last in it (its last declaration, or a comment), before the `}` on its line.
    let content_end = block.open + 1 + text[block.open + 1..block.close].trim_end().len();
    match block.decls.last() {
        Some(last) if starts_line(text, last.name_span.start) => (
            content_end,
            format!("{nl}{}{line}", indent(text, last.name_span.start)),
        ),
        // All on one line: on that line too.
        _ => {
            let pad = if content_end == block.close { " " } else { "" };
            (content_end, format!(" {line}{pad}"))
        }
    }
}

/// How a new line in a block is indented: as its last declaration's line, if that starts it;
/// else as its last line with something on it (a comment); else a step in from its `}`.
fn block_indent<'t>(text: &'t str, block: &Block) -> std::borrow::Cow<'t, str> {
    if let Some(last) = block.decls.last()
        && starts_line(text, last.name_span.start)
    {
        return indent(text, last.name_span.start).into();
    }
    let inside = &text[line_end(text, block.open)..line_start(text, block.close)];
    match inside.lines().rev().find(|l| !blank(l)) {
        Some(line) => line[..line.len() - line.trim_start_matches([' ', '\t']).len()].into(),
        None => format!("{}  ", indent(text, block.close)).into(),
    }
}

/// What taking out `start..end` (a declaration, a block) takes: its lines, if it has them to
/// itself; else it and the spaces after it, or (at its line's end) before it.
fn cut(text: &str, start: usize, end: usize) -> Range<usize> {
    let line = line_start(text, start);
    let eol = line_end(text, end);
    if blank(&text[line..start]) && blank(&text[end..eol]) {
        return line..next_line(text, eol);
    }
    let after = eol - text[end..eol].trim_start_matches([' ', '\t']).len();
    if after < eol {
        // Something after it on its line.
        let spaces = text[end..after].len();
        start..end + spaces
    } else {
        start - (text[line..start].len() - text[line..start].trim_end_matches([' ', '\t']).len())
            ..end
    }
}

/// `text` with each range replaced, the ranges in order and apart.
fn splice(text: &str, edits: &[(Range<usize>, &str)]) -> String {
    let mut out =
        String::with_capacity(text.len() + edits.iter().map(|e| e.1.len()).sum::<usize>());
    let mut at = 0;
    for (range, with) in edits {
        out.push_str(&text[at..range.start]);
        out.push_str(with);
        at = range.end;
    }
    out.push_str(&text[at..]);
    out
}

/// `text` less the ranges, which may overlap.
fn splice_out(text: &str, mut cuts: Vec<Range<usize>>) -> String {
    cuts.sort_by_key(|c| c.start);
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(cuts.len());
    for cut in cuts {
        match merged.last_mut() {
            Some(last) if cut.start <= last.end => last.end = last.end.max(cut.end),
            _ => merged.push(cut),
        }
    }
    let edits: Vec<(Range<usize>, &str)> = merged.into_iter().map(|c| (c, "")).collect();
    splice(text, &edits)
}

/// What's wanted where `@name` or `@input` is written: forms ccss doesn't have.
const CUT_NAME_INPUT: &str = "no `@name` or `@input` (they aren't part of ccss)";

/// What's wanted where `@use` is written: a form ccss doesn't have.
const CUT_USE: &str = "`@import` (`@use` isn't part of ccss)";

/// What's wanted where `@tokens` is written, bare or an axis's: a spelling ccss doesn't have.
const CUT_TOKENS: &str = "`@constants` (`@tokens` isn't part of ccss)";

fn check_ident(s: &str, wanted: &'static str) -> Result<(), SheetError> {
    let mut cur = Cursor { text: s, at: 0 };
    match cur.ident() {
        Some(name) if name.end == s.len() => Ok(()),
        _ => Err(SheetError { at: cur.at, wanted }),
    }
}

fn check_axis(axis: &str) -> Result<(), SheetError> {
    check_ident(axis, "an axis's name")?;
    if matches!(axis, "constants" | "tokens") {
        return Err(SheetError {
            at: 0,
            wanted: "an axis's name (`constants` and `tokens` aren't)",
        });
    }
    Ok(())
}

fn check_property(name: &str) -> Result<(), SheetError> {
    let mut cur = Cursor { text: name, at: 0 };
    match cur.property() {
        Some(span) if span.end == name.len() => Ok(()),
        _ => Err(SheetError {
            at: cur.at,
            wanted: "a custom property's name (`--name`)",
        }),
    }
}

/// That `value` is one value, and where it is less the comments at its ends.
fn check_value(value: &str) -> Result<Range<usize>, SheetError> {
    let mut cur = Cursor { text: value, at: 0 };
    let span = cur.value(true)?;
    if cur.at < value.len() {
        return Err(cur.error("a value without a `;` or `}` outside brackets and strings"));
    }
    Ok(span)
}

fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |i| i + 1)
}

/// Where the line `at` is on ends: before its `\n` (or `\r\n`), or at the text's end.
fn line_end(text: &str, at: usize) -> usize {
    match text[at..].find('\n') {
        Some(i) if text[..at + i].ends_with('\r') => at + i - 1,
        Some(i) => at + i,
        None => text.len(),
    }
}

/// Past the line break at `line_end` (a line's end, as [`line_end`] has it).
fn next_line(text: &str, line_end: usize) -> usize {
    let rest = &text[line_end..];
    line_end
        + if rest.starts_with("\r\n") {
            2
        } else if rest.starts_with('\n') {
            1
        } else {
            0
        }
}

fn blank(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_whitespace())
}

/// Whether nothing but whitespace is before `at` on its line.
fn starts_line(text: &str, at: usize) -> bool {
    blank(&text[line_start(text, at)..at])
}

/// The spaces and tabs the line `at` is on starts with.
fn indent(text: &str, at: usize) -> &str {
    let line = &text[line_start(text, at)..];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// The line break a sheet's written with.
fn newline(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

/// Name characters: an at-rule's, a custom property's (after its `--`).
fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b >= 0x80
}

struct Cursor<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Cursor<'a> {
    fn byte(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn byte_after(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at + 1).copied()
    }

    fn error(&self, wanted: &'static str) -> SheetError {
        SheetError {
            at: self.at,
            wanted,
        }
    }

    /// Past one character.
    fn step(&mut self) {
        self.at += self.text[self.at..]
            .chars()
            .next()
            .map_or(0, char::len_utf8);
    }

    fn eat(&mut self, b: u8) -> bool {
        let ate = self.byte() == Some(b);
        if ate {
            self.at += 1;
        }
        ate
    }

    fn expect(&mut self, b: u8, wanted: &'static str) -> Result<(), SheetError> {
        if self.eat(b) {
            Ok(())
        } else {
            Err(self.error(wanted))
        }
    }

    /// Past whitespace and comments.
    fn trivia(&mut self) -> Result<(), SheetError> {
        loop {
            match self.byte() {
                Some(b) if b.is_ascii_whitespace() => self.at += 1,
                Some(b'/') if self.byte_after() == Some(b'*') => self.block_comment()?,
                Some(b'/') if self.byte_after() == Some(b'/') => self.line_comment(),
                _ => return Ok(()),
            }
        }
    }

    /// Past whitespace and `/* */` comments in a declaration, between its name and its `:`: a `//`
    /// comment there is an error.
    fn decl_trivia(&mut self) -> Result<(), SheetError> {
        loop {
            match self.byte() {
                Some(b) if b.is_ascii_whitespace() => self.at += 1,
                Some(b'/') if self.byte_after() == Some(b'*') => self.block_comment()?,
                Some(b'/') if self.byte_after() == Some(b'/') => {
                    return Err(self.error("`:` (a `//` comment goes after the declaration's `;`)"));
                }
                _ => return Ok(()),
            }
        }
    }

    fn block_comment(&mut self) -> Result<(), SheetError> {
        match self.text[self.at + 2..].find("*/") {
            Some(i) => {
                self.at += 2 + i + 2;
                Ok(())
            }
            None => Err(self.error("the comment's end (`*/`)")),
        }
    }

    /// To the line's end (not past its line break).
    fn line_comment(&mut self) {
        self.at = self.text[self.at..]
            .find('\n')
            .map_or(self.text.len(), |i| self.at + i);
    }

    fn string(&mut self) -> Result<(), SheetError> {
        let open = self.at;
        let quote = self.text.as_bytes()[open];
        self.at += 1;
        loop {
            match self.byte() {
                None => {
                    return Err(SheetError {
                        at: open,
                        wanted: "the string's closing quote",
                    });
                }
                Some(b'\\') => self.escape(),
                Some(b) if b == quote => {
                    self.at += 1;
                    return Ok(());
                }
                Some(_) => self.step(),
            }
        }
    }

    /// Past a `\` and the character it escapes.
    fn escape(&mut self) {
        self.at += 1;
        self.step();
    }

    /// A name as ccss's grammar has them (`[A-Za-z_][A-Za-z0-9_-]*`): an axis's, a variant's.
    fn ident(&mut self) -> Option<Range<usize>> {
        let bytes = &self.text.as_bytes()[self.at..];
        if !bytes
            .first()
            .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        {
            return None;
        }
        let len = 1 + bytes[1..]
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric() || **b == b'-' || **b == b'_')
            .count();
        let start = self.at;
        self.at += len;
        Some(start..self.at)
    }

    /// A custom property's name: `--` and a name.
    fn property(&mut self) -> Option<Range<usize>> {
        let bytes = &self.text.as_bytes()[self.at..];
        if !bytes.starts_with(b"--") {
            return None;
        }
        let len = bytes[2..].iter().take_while(|b| is_name_byte(**b)).count();
        if len == 0 {
            return None;
        }
        let start = self.at;
        self.at += 2 + len;
        Some(start..self.at)
    }

    /// An at-rule's name, after its `@` (empty, if there isn't one).
    fn at_name(&mut self) -> Range<usize> {
        let start = self.at;
        self.at += self.text.as_bytes()[start..]
            .iter()
            .take_while(|b| is_name_byte(**b))
            .count();
        start..self.at
    }

    /// What starts with `@` outside any rule, from its `@` to past its end: a theme block, read;
    /// or an at-rule, passed over (`None`).
    fn top_at_rule(&mut self) -> Result<Option<Block>, SheetError> {
        let text = self.text;
        let start = self.at;
        self.at += 1;
        let keyword = &text[self.at_name()];
        // `@tokens`, where ccss has `@constants`: an error before a `[` or not.
        if keyword == "tokens" {
            return Err(SheetError {
                at: start,
                wanted: CUT_TOKENS,
            });
        }
        let after = self.at;
        self.trivia()?;
        if self.byte() == Some(b'[') {
            self.at = start;
            return self.block().map(Some);
        }
        self.at = after;
        // `@name button` and `@input text` end without a `;`: read as another at-rule, one would
        // run on into the rule after it.
        if matches!(keyword, "name" | "input") {
            return Err(SheetError {
                at: start,
                wanted: CUT_NAME_INPUT,
            });
        }
        // `@use`, where ccss has `@import`.
        if keyword == "use" {
            return Err(SheetError {
                at: start,
                wanted: CUT_USE,
            });
        }
        // ccss's `@import 'path'`, its `;` optional.
        if keyword == "import" {
            self.trivia()?;
            if matches!(self.byte(), Some(b'"' | b'\'')) {
                self.string()?;
                let past = self.at;
                self.trivia()?;
                if !self.eat(b';') {
                    self.at = past;
                }
                return Ok(None);
            }
            self.at = after;
        }
        self.rule(true)?;
        Ok(None)
    }

    /// A block, from its `@` to past its `}`.
    fn block(&mut self) -> Result<Block, SheetError> {
        let text = self.text;
        let start = self.at;
        self.expect(b'@', "`@`")?;
        let keyword = self.ident().ok_or_else(|| self.error("an axis's name"))?;
        let keyword = &text[keyword];
        if keyword == "tokens" {
            return Err(SheetError {
                at: start,
                wanted: CUT_TOKENS,
            });
        }
        let constants = keyword == "constants";
        self.trivia()?;
        self.expect(b'[', "`[`")?;
        self.trivia()?;
        let arg = self.ident().ok_or_else(|| {
            self.error(if constants {
                "an axis's name"
            } else {
                "a variant's name"
            })
        })?;
        let arg = text[arg].to_string();
        self.trivia()?;
        self.expect(b']', "`]`")?;
        self.trivia()?;
        let open = self.at;
        self.expect(b'{', "`{`")?;
        let mut decls = Vec::new();
        let close = loop {
            self.trivia()?;
            match self.byte() {
                Some(b'}') => break self.at,
                Some(_) => decls.push(self.decl()?),
                None => {
                    return Err(SheetError {
                        at: open,
                        wanted: "a `}` for this `{`",
                    });
                }
            }
        };
        self.at += 1;
        let (axis, variant) = if constants {
            (arg, None)
        } else {
            (keyword.to_string(), Some(arg))
        };
        Ok(Block {
            axis,
            variant,
            decls,
            constants,
            span: start..self.at,
            open,
            close,
        })
    }

    /// A declaration, `--name: value;` (its `;` optional before its block's `}`).
    fn decl(&mut self) -> Result<Decl, SheetError> {
        let name_span = self
            .property()
            .ok_or_else(|| self.error("a custom property (`--name: value;`)"))?;
        self.decl_trivia()?;
        self.expect(b':', "`:`")?;
        let value_span = self.value(false)?;
        let semicolon = match self.byte() {
            Some(b';') => {
                self.at += 1;
                true
            }
            Some(_) => false,
            None => return Err(self.error("`;` or `}`")),
        };
        let end = if semicolon { self.at } else { value_span.end };
        Ok(Decl {
            name: self.text[name_span.clone()].to_string(),
            value: self.text[value_span.clone()].to_string(),
            name_span,
            value_span,
            end,
            semicolon,
        })
    }

    /// A value, up to its `;` or `}` outside brackets and strings (not past it), or the text's
    /// end: where it is, less the whitespace and comments at its ends. `alone`: the value is the
    /// whole text (one being set), so it mustn't end where it would take what follows it in.
    fn value(&mut self, alone: bool) -> Result<Range<usize>, SheetError> {
        // The brackets open, by what closes each and where it opened.
        let mut open: Vec<(u8, usize)> = Vec::new();
        let (mut first, mut last) = (None, self.at);
        while let Some(b) = self.byte() {
            let here = self.at;
            match b {
                b';' | b'}' if open.is_empty() => break,
                b if b.is_ascii_whitespace() => {
                    self.at += 1;
                    if open.is_empty() {
                        continue;
                    }
                }
                b'/' if self.byte_after() == Some(b'*') => {
                    self.block_comment()?;
                    if open.is_empty() {
                        continue;
                    }
                }
                b'/' if self.byte_after() == Some(b'/') && open.iter().all(|o| o.0 == b'}') => {
                    return Err(self.error(
                        "a `;` before a `//` comment, or a URL in `url(…)` or in quotes",
                    ));
                }
                b'"' | b'\'' => self.string()?,
                b'\\' => {
                    if alone && here + 1 == self.text.len() {
                        return Err(self.error("a character after `\\`"));
                    }
                    self.escape();
                }
                b'(' | b'[' | b'{' => {
                    open.push((closer(b), here));
                    self.at += 1;
                }
                b')' | b']' | b'}' => match open.pop() {
                    Some((c, _)) if c == b => self.at += 1,
                    Some((c, _)) => return Err(self.error(closer_wanted(c))),
                    None => return Err(self.error("an opening bracket before this closing one")),
                },
                _ => self.step(),
            }
            first.get_or_insert(here);
            last = self.at;
        }
        if let Some(&(c, at)) = open.last() {
            return Err(SheetError {
                at,
                wanted: unclosed_wanted(c),
            });
        }
        Ok(match first {
            Some(first) => first..last,
            None => self.at..self.at,
        })
    }

    /// Past a rule that isn't a theme block: its prelude, then its `{ … }` (or, an at-rule's, `;`).
    fn rule(&mut self, at_rule: bool) -> Result<(), SheetError> {
        let start = self.at;
        let mut parens = 0usize;
        loop {
            match self.byte() {
                None => {
                    return Err(SheetError {
                        at: start,
                        wanted: "a block (`{ … }`)",
                    });
                }
                Some(b'{') if parens == 0 => return self.skip_block(),
                Some(b';') if parens == 0 && at_rule => {
                    self.at += 1;
                    return Ok(());
                }
                Some(b';' | b'}') if parens == 0 => return Err(self.error("`{`")),
                _ => self.lenient(&mut parens)?,
            }
        }
    }

    /// Past a `{ … }`, braces balanced, strings and comments in it passed over.
    fn skip_block(&mut self) -> Result<(), SheetError> {
        let open = self.at;
        let (mut braces, mut parens) = (0usize, 0usize);
        loop {
            match self.byte() {
                None => {
                    return Err(SheetError {
                        at: open,
                        wanted: "a `}` for this `{`",
                    });
                }
                Some(b'{') => {
                    braces += 1;
                    self.at += 1;
                }
                Some(b'}') => {
                    braces -= 1;
                    self.at += 1;
                    if braces == 0 {
                        return Ok(());
                    }
                }
                _ => self.lenient(&mut parens)?,
            }
        }
    }

    /// Past one thing in what's passed over: a string, a comment, an escape, a character
    /// (parentheses and brackets counted, for where `//` starts a comment).
    fn lenient(&mut self, parens: &mut usize) -> Result<(), SheetError> {
        match self.byte() {
            Some(b'"' | b'\'') => self.string()?,
            Some(b'\\') => self.escape(),
            Some(b'/') if self.byte_after() == Some(b'*') => self.block_comment()?,
            Some(b'/') if self.byte_after() == Some(b'/') && *parens == 0 => self.line_comment(),
            Some(b'(' | b'[') => {
                *parens += 1;
                self.at += 1;
            }
            Some(b')' | b']') => {
                *parens = parens.saturating_sub(1);
                self.at += 1;
            }
            _ => self.step(),
        }
        Ok(())
    }
}

fn closer(open: u8) -> u8 {
    match open {
        b'(' => b')',
        b'[' => b']',
        _ => b'}',
    }
}

fn closer_wanted(closer: u8) -> &'static str {
    match closer {
        b')' => "`)`",
        b']' => "`]`",
        _ => "`}`",
    }
}

fn unclosed_wanted(closer: u8) -> &'static str {
    match closer {
        b')' => "a `)` for this `(`",
        b']' => "a `]` for this `[`",
        _ => "a `}` for this `{`",
    }
}

#[cfg(test)]
mod tests;
