use std::collections::VecDeque;
use std::ops::Range;

use pest::iterators::Pair;

use crate::{ParseError, Rule};

/// The parts of a comma-separated list, a selector list or a value, each trimmed. A comma in
/// brackets, in quotes or in a comment separates nothing (`[title="a, b"]`, `rgb(0, 0, 0)`).
fn split_list(list: &str) -> Vec<&str> {
    crate::layers::split_top_level(list, ',').into_iter().map(str::trim).collect()
}

// ── Public API ────────────────────────────────────────────────────────────────

/// Format a CCSS source string into a canonical, consistently-indented form.
///
/// The sheet means what it did: whitespace is normalised, a `;` that was left out is written, and
/// an import's path goes in single quotes. A comment stays on its line after what's there, and one
/// on a line of its own, or first in a block, is written on the line before the node that follows
/// it. The output is deterministic and idempotent. Its lines end as the source's do: with `\r\n`
/// if any of those does, else with `\n`.
///
/// Uses the default print width ([`DEFAULT_PRINT_WIDTH`]). For an explicit
/// width, use [`format_ccss_with_width`].
pub fn format_ccss(src: &str) -> Result<String, ParseError> {
    format_ccss_with_width(src, DEFAULT_PRINT_WIDTH)
}

/// The column past which a comma-separated declaration is broken onto
/// multiple lines. Mirrors the common 80-column default.
pub const DEFAULT_PRINT_WIDTH: usize = 80;

/// Like [`format_ccss`], but breaks comma-separated declarations once the
/// rendered line would exceed `print_width` columns.
pub fn format_ccss_with_width(src: &str, print_width: usize) -> Result<String, ParseError> {
    let file_pair = crate::parse_file(src)?;

    // A declaration whose `;` is missing is an error here as it is in `CCSSDocument::parse`
    // (`checks`): formatted, it would read as one value. Warnings aren't the formatter's to say.
    crate::checks::declarations(&file_pair, src)?;

    // What the grammar reads only to refuse (a form ccss doesn't have, a rule named for an id, a
    // `@layer` statement, `@scope`) is an error here as it is in `CCSSDocument::parse`. A `@layer`
    // block's name isn't checked: the formatter doesn't know the app's layer (`--app-layer`).
    if let Some(err) = file_pair
        .clone()
        .into_inner()
        .flatten()
        .find_map(|p| crate::refused(&p))
    {
        return Err(err);
    }

    // Theme blocks are read with ccss-theme (the grammar only delimits them), so one that it
    // doesn't read is an error here as it is in `CCSSDocument::parse`.
    let themes = file_pair
        .clone()
        .into_inner()
        .filter(|p| matches!(p.as_rule(), Rule::theme_block | Rule::constants_block))
        .map(|p| {
            let s = p.as_span();
            crate::read_theme_block(src, crate::Span { start: s.start(), end: s.end() })
        })
        .collect::<Result<VecDeque<_>, _>>()?;

    let mut fmt = Formatter::new(src, print_width, themes);
    fmt.format_file(file_pair);
    fmt.drain_comments_before(src.len(), 0);

    if !fmt.out.ends_with('\n') {
        fmt.out.push('\n');
    }

    if src.contains("\r\n") {
        return Ok(fmt.out.replace("\r\n", "\n").replace('\n', "\r\n"));
    }
    Ok(fmt.out)
}

/// What turns `src` into `formatted`, its formatted text: spans of `src` in order, each with the text
/// that replaces it. Formatting changes the whitespace, writes a `;` that was left out and puts an
/// import's path in single quotes, so each edit is one such change, and an editor's cursor and
/// whatever else it ties to the text stay where they are in it. From a comment that moved past a name
/// (`color /* c */: red`), one edit replaces all the rest.
pub fn edits<'a>(src: &str, formatted: &'a str) -> Vec<(Range<usize>, &'a str)> {
    let space = |text: &str| text.len() - text.trim_start().len();
    // Spans of `src` and of `formatted` that differ; one that starts where the last ends extends it.
    let mut spans: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    let mut differ = |old: Range<usize>, new: Range<usize>| match spans.last_mut() {
        Some(last) if last.0.end == old.start && last.1.end == new.start => {
            last.0.end = old.end;
            last.1.end = new.end;
        }
        _ => spans.push((old, new)),
    };
    let (mut i, mut j) = (0, 0);
    loop {
        let (old, new) = (space(&src[i..]), space(&formatted[j..]));
        if src[i..i + old] != formatted[j..j + new] {
            differ(i..i + old, j..j + new);
        }
        (i, j) = (i + old, j + new);
        match (src[i..].chars().next(), formatted[j..].chars().next()) {
            (None, None) => break,
            (Some(a), Some(b)) if a == b => (i, j) = (i + a.len_utf8(), j + b.len_utf8()),
            (Some('"'), Some('\'')) => {
                differ(i..i + 1, j..j + 1);
                (i, j) = (i + 1, j + 1);
            }
            (_, Some(';')) => {
                differ(i..i, j..j + 1);
                j += 1;
            }
            _ => {
                differ(i..src.len(), j..formatted.len());
                break;
            }
        }
    }
    // Less what both start with: of a line break and an indent, only the indent's difference.
    spans
        .into_iter()
        .map(|(old, new)| {
            let same = src[old.clone()]
                .chars()
                .zip(formatted[new.clone()].chars())
                .take_while(|(a, b)| a == b)
                .map(|(a, _)| a.len_utf8())
                .sum::<usize>();
            (old.start + same..old.end, &formatted[new.start + same..new.end])
        })
        .collect()
}

// ── Comment extraction ────────────────────────────────────────────────────────

struct Comment {
    start: usize,
    text: String,
    /// Whether it stands on its line after something: a declaration, a brace, another comment.
    after: bool,
}

/// Scan for `//` and `/* */` comments, skipping quoted strings so
/// comment-like sequences inside CSS values are ignored. A quote not closed on its line is a
/// character ([`crate::checks::string_end`]). A `//` in parentheses or brackets isn't a
/// comment (`url(//host/a.png)`), as the grammar reads a value and a theme block. A bracket ends
/// at its closer, or at the next `;`, `{` or `}`, so that one left unclosed hides no comment after
/// it; an unquoted `url(…)` passes whole to its `)`, `;` and all
/// ([`crate::checks::url_token_end`]), as [`crate::checks::comments`] reads it.
fn extract_comments(src: &str) -> Vec<Comment> {
    let mut out = Vec::new();
    let b = src.as_bytes();
    let mut i = 0;
    let mut depth = 0usize;
    let after = |start: usize| !src[..start].rsplit('\n').next().unwrap_or("").trim().is_empty();

    while i < b.len() {
        match b[i] {
            b'(' if crate::checks::url_token_end(src, i).is_some() => {
                i = crate::checks::url_token_end(src, i).unwrap();
            }
            b'(' | b'[' => {
                depth += 1;
                i += 1;
            }
            b')' | b']' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            b';' | b'{' | b'}' => {
                depth = 0;
                i += 1;
            }
            b'"' | b'\'' => i = crate::checks::string_end(src, i).unwrap_or(i) + 1,
            b'/' if depth == 0 && i + 1 < b.len() && b[i + 1] == b'/' => {
                let start = i;
                i += 2;
                while i < b.len() && b[i] != b'\n' { i += 1; }
                out.push(Comment { start, text: src[start..i].to_owned(), after: after(start) });
            }
            b'/' if i + 1 < b.len() && b[i + 1] == b'*' => {
                let start = i;
                i += 2;
                while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') { i += 1; }
                i += 2;
                let end = i.min(b.len());
                out.push(Comment { start, text: src[start..end].to_owned(), after: after(start) });
            }
            _ => { i += 1; }
        }
    }

    out
}

// ── Formatter ─────────────────────────────────────────────────────────────────

struct Formatter {
    comments: Vec<Comment>,
    next_comment: usize,
    out: String,
    print_width: usize,
    /// The file's theme blocks, read with ccss-theme, in source order.
    themes: VecDeque<ccss_theme::Block>,
}

impl Formatter {
    fn new(src: &str, print_width: usize, themes: VecDeque<ccss_theme::Block>) -> Self {
        Self {
            comments: extract_comments(src),
            next_comment: 0,
            out: String::new(),
            print_width,
            themes,
        }
    }

    fn push_indent(&mut self, level: usize) {
        for _ in 0..level { self.out.push_str("  "); }
    }

    /// Write a selector (possibly comma-separated) followed by ` {\n`.
    /// Single selectors are written on one line. Multiple selectors are
    /// written one per line with the comma at the end of each except the last.
    fn write_selector_open(&mut self, selector: &str, indent: usize) {
        let parts = split_list(selector);
        if parts.len() == 1 {
            self.push_indent(indent);
            self.out.push_str(selector.trim());
        } else {
            for (i, part) in parts.iter().enumerate() {
                self.push_indent(indent);
                self.out.push_str(part);
                if i < parts.len() - 1 {
                    self.out.push(',');
                    self.out.push('\n');
                }
            }
        }
        self.out.push_str(" {\n");
    }

    /// Write the comments that start before `before`, a node's start or its block's end, once all
    /// that comes before them is written: one that stands after something on its line
    /// ([`Comment::after`]) at the end of the last line written, unless that opens a block; each
    /// other on a line of its own at `level`.
    fn drain_comments_before(&mut self, before: usize, level: usize) {
        while self.next_comment < self.comments.len()
            && self.comments[self.next_comment].start < before
        {
            let comment = &self.comments[self.next_comment];
            let text = comment.text.trim().to_owned();
            // The last line, past which a blank line may be written already for the next node.
            let end = self.out.trim_end_matches('\n').len();
            if comment.after && !self.out[..end].ends_with('{') {
                self.out.insert_str(end, &format!(" {text}"));
                self.next_comment += 1;
            } else {
                self.lift_comments_before(comment.start + 1, level);
            }
        }
    }

    /// Write the comments that start before `before` each on a line of its own at `level`: those
    /// in a node's head (`color: /* c */ red`), none of which is written yet.
    fn lift_comments_before(&mut self, before: usize, level: usize) {
        while self.next_comment < self.comments.len()
            && self.comments[self.next_comment].start < before
        {
            let text = self.comments[self.next_comment].text.trim().to_owned();
            self.push_indent(level);
            self.out.push_str(&text);
            self.out.push('\n');
            self.next_comment += 1;
        }
    }

    /// Pass over the comments that start before `end` without writing them: those in text written
    /// as it is, which holds them already.
    fn pass_comments_before(&mut self, end: usize) {
        while self.next_comment < self.comments.len()
            && self.comments[self.next_comment].start < end
        {
            self.next_comment += 1;
        }
    }

    /// The text of `part`, for a caller that writes it as it is. A comment before it is written
    /// first, on a line of its own at `level`, so nothing of the line that holds `part` may be
    /// written yet; one inside it is in its text, and is passed over.
    fn as_written<'a>(&mut self, part: &Pair<'a, Rule>, level: usize) -> &'a str {
        let span = part.as_span();
        self.lift_comments_before(span.start(), level);
        self.pass_comments_before(span.end());
        part.as_str().trim()
    }

    // ── File ──────────────────────────────────────────────────────────────────

    fn format_file(&mut self, file: Pair<Rule>) {
        let mut first = true;
        for item in file.into_inner() {
            match item.as_rule() {
                Rule::EOI => {}
                _ => {
                    let pos = item.as_span().start();
                    // Blank line between top-level items, then comments, then item.
                    // Order matters: blank line first so comments attach to their node.
                    if !first { self.out.push('\n'); }
                    self.drain_comments_before(pos, 0);
                    self.format_top_level(item);
                    first = false;
                }
            }
        }
    }

    fn format_top_level(&mut self, pair: Pair<Rule>) {
        match pair.as_rule() {
            Rule::import_field => {
                // Canonicalise to @import 'path'; — single-quote the path
                // and always emit the trailing semicolon, regardless of how
                // the source was written.
                let path = pair.into_inner().next().unwrap().as_str();
                self.out.push_str("@import '");
                self.out.push_str(path);
                self.out.push_str("';\n");
            }
            Rule::keyframes_block => {
                let parts: Vec<&str> = pair.into_inner().map(|p| self.as_written(&p, 0)).collect();
                self.out.push_str("@keyframes ");
                self.out.push_str(&parts.join(" "));
                self.out.push('\n');
            }
            Rule::layer_block => {
                // CSS for the app's layer, its body as written. After the keyword, its name, if it
                // has one, and its body.
                let parts: Vec<&str> =
                    pair.into_inner().skip(1).map(|p| self.as_written(&p, 0)).collect();
                self.out.push_str("@layer ");
                self.out.push_str(&parts.join(" "));
                self.out.push('\n');
            }
            Rule::media_block => {
                // Its keyword, its condition and its body.
                let parts: Vec<&str> = pair.into_inner().map(|p| self.as_written(&p, 0)).collect();
                self.out.push_str(&parts.join(" "));
                self.out.push('\n');
            }
            Rule::tokens_block => {
                let block_end = pair.as_span().end();
                self.out.push_str("@constants {\n");
                let prop_list = pair.into_inner().next().unwrap();
                self.format_property_list(prop_list, 1, block_end);
                self.out.push_str("}\n");
            }
            Rule::constants_block | Rule::theme_block => {
                // Read up front with ccss-theme (see `format_ccss_with_width`), in order.
                let block_end = pair.as_span().end();
                let block = self.themes.pop_front().expect("every theme block was read up front");
                // `@<axis>[<variant>]`, or `@constants[<axis>]`.
                let (keyword, arg) = match &block.variant {
                    Some(variant) => (block.axis.as_str(), variant.as_str()),
                    None => (block.keyword(), block.axis.as_str()),
                };
                self.out.push_str(&format!("@{keyword}[{arg}] {{\n"));
                // One blank line stays between two of its lines where the source has any: theme sync
                // parts a block's groups with them.
                let (text, start, opened) = (pair.as_str(), pair.as_span().start(), self.out.len());
                let keep_blank = |out: &mut String, at: usize| {
                    let before = &text[..at - start];
                    let breaks = before[before.trim_end().len()..].matches('\n').count();
                    if breaks > 1 && out.len() > opened {
                        out.push('\n');
                    }
                };
                let comments = |fmt: &mut Self, before: usize| {
                    while let Some(comment) = fmt.comments.get(fmt.next_comment).filter(|c| c.start < before) {
                        let at = comment.start;
                        keep_blank(&mut fmt.out, at);
                        fmt.drain_comments_before(at + 1, 1);
                    }
                };
                for decl in &block.decls {
                    let span = decl.value_span();
                    comments(self, decl.span().start);
                    keep_blank(&mut self.out, decl.span().start);
                    self.lift_comments_before(span.start, 1);
                    self.pass_comments_before(span.end);
                    let (value, important) = crate::split_important(&decl.value);
                    self.write_property(&decl.name, value, important, 1);
                }
                comments(self, block_end);
                self.out.push_str("}\n");
            }
            Rule::record => self.format_rule_block(pair, 0),
            Rule::css_rule => self.format_css_rule(pair, 0),
            // `@property --x <length>: 0px;`, its parts one space apart; one holding a comment
            // as it's written, the comment kept where it is.
            Rule::property_statement if pair.as_str().contains("/*") => {
                let end = pair.as_span().end();
                self.out.push_str(pair.as_str().trim());
                self.out.push('\n');
                self.pass_comments_before(end);
            }
            Rule::property_statement => {
                let mut line = String::from("@property");
                for p in pair.into_inner() {
                    match p.as_rule() {
                        Rule::property_name | Rule::property_type => {
                            line.push(' ');
                            line.push_str(p.as_str());
                        }
                        Rule::property_initial => {
                            line.push_str(": ");
                            line.push_str(p.into_inner().next().map_or("", |v| v.as_str().trim()));
                        }
                        _ => {}
                    }
                }
                line.push_str(";\n");
                self.out.push_str(&line);
            }
            _ => {}
        }
    }

    // ── Rule blocks (record / nested_record — same structure) ─────────────────

    fn format_rule_block(&mut self, pair: Pair<Rule>, indent: usize) {
        let block_end = pair.as_span().end();
        let mut inner = pair.into_inner();
        let selector = self.as_written(&inner.next().unwrap(), indent);
        let node_list = inner.next().unwrap();

        self.write_selector_open(selector, indent);
        self.format_node_list(node_list, indent + 1, block_end);
        self.push_indent(indent);
        self.out.push_str("}\n");
    }

    // ── Node list (ast_node_list) ──────────────────────────────────────────────

    /// Format the body of a rule block. `block_end` is the byte position of the
    /// closing `}` so trailing comments inside the block are drained correctly.
    fn format_node_list(&mut self, list: Pair<Rule>, indent: usize, block_end: usize) {
        let mut prev_property = false;
        let mut has_items = false;

        for node in list.into_inner() {
            let is_property = node.as_rule() == Rule::property;
            let pos = node.as_span().start();

            // Blank line before non-adjacent nodes; then comments attached to
            // the upcoming node. Blank line goes first so comments stay with node.
            if has_items && !(prev_property && is_property) { self.out.push('\n'); }
            self.drain_comments_before(pos, indent);

            match node.as_rule() {
                Rule::property           => self.format_property(node, indent),
                Rule::cond_sel_block     => self.format_cond_sel_block(node, indent),
                Rule::nested_record      => self.format_rule_block(node, indent),
                Rule::nested_css_rule    => self.format_nested_css_rule(node, indent),
                Rule::variants_block     => self.format_variants_block(node, indent),
                Rule::media_block_inner  => self.format_media_block_inner(node, indent),
                Rule::compose_block      => self.format_compose_block(node, indent),
                Rule::inject_block       => self.format_inject_block(node, indent),
                _ => {}
            }

            prev_property = is_property;
            has_items = true;
        }

        // Drain comments between the last node and the closing brace.
        self.drain_comments_before(block_end, indent);
    }

    // ── Property ──────────────────────────────────────────────────────────────

    fn format_property(&mut self, pair: Pair<Rule>, indent: usize) {
        let mut inner = pair.into_inner();
        let key = inner.next().unwrap().as_str();
        // An empty custom property (`--x: ;`) has no value pair.
        let value = match inner.peek() {
            Some(p) if p.as_rule() == Rule::value => {
                let value = inner.next().unwrap();
                let span = value.as_span();
                // A comment between the name and the value is written before the declaration. The
                // `/* */` comments in the value are written in it, so they're passed over.
                self.lift_comments_before(span.start(), indent);
                self.pass_comments_before(span.end());
                value.as_str().trim()
            }
            _ => "",
        };
        let important = inner.next().is_some();
        self.write_property(key, value, important, indent);
    }

    /// Write `key: value[ !important];` at `indent`.
    fn write_property(&mut self, key: &str, value: &str, important: bool, indent: usize) {
        // Reflow the value to its canonical single-line form (segments joined
        // with ", "), then decide layout by measured width. A value whose only
        // commas live inside `()` or quotes is a single segment and never breaks.
        let parts = split_list(value);
        let inline_value = parts.join(", ");

        // Width of the would-be single line: indent + "key: " + value
        // + optional " !important" + ";".
        let important_cols = if important { " !important".chars().count() } else { 0 };
        let single_line_cols = indent * 2
            + key.chars().count()
            + 2 // ": "
            + inline_value.chars().count()
            + important_cols
            + 1; // ";"

        self.push_indent(indent);
        self.out.push_str(key);
        self.out.push_str(": ");

        if parts.len() < 2 || single_line_cols <= self.print_width {
            // Fits (or nothing to break on): keep on one line, like normal CSS.
            self.out.push_str(&inline_value);
            if important { self.out.push_str(if value.is_empty() { "!important" } else { " !important" }); }
            self.out.push_str(";\n");
        } else {
            // Too long: first segment stays on the key line, remaining segments
            // wrap one level deeper, each on its own line.
            self.out.push_str(parts[0]);
            for part in &parts[1..] {
                self.out.push_str(",\n");
                self.push_indent(indent + 1);
                self.out.push_str(part);
            }
            if important { self.out.push_str(" !important"); }
            self.out.push_str(";\n");
        }
    }

    /// Format a `property_list`. `block_end` is used to drain trailing comments.
    fn format_property_list(&mut self, list: Pair<Rule>, indent: usize, block_end: usize) {
        for prop in list.into_inner() {
            if prop.as_rule() == Rule::property {
                self.drain_comments_before(prop.as_span().start(), indent);
                self.format_property(prop, indent);
            }
        }
        self.drain_comments_before(block_end, indent);
    }

    // ── Conditional selector block (:hover, [data-x], &:focus …) ─────────────

    fn format_cond_sel_block(&mut self, pair: Pair<Rule>, indent: usize) {
        let block_end = pair.as_span().end();
        let mut inner = pair.into_inner();
        let selector = self.as_written(&inner.next().unwrap(), indent);

        self.write_selector_open(selector, indent);
        // Its body: declarations, @compose and @inject blocks, and nested classes.
        for item in inner {
            match item.as_rule() {
                Rule::property => {
                    self.drain_comments_before(item.as_span().start(), indent + 1);
                    self.format_property(item, indent + 1);
                }
                Rule::inject_block => {
                    self.drain_comments_before(item.as_span().start(), indent + 1);
                    self.format_inject_block(item, indent + 1);
                }
                Rule::compose_block => {
                    self.drain_comments_before(item.as_span().start(), indent + 1);
                    self.format_compose_block(item, indent + 1);
                }
                Rule::nested_record => {
                    self.drain_comments_before(item.as_span().start(), indent + 1);
                    self.format_rule_block(item, indent + 1);
                }
                _ => {}
            }
        }
        self.drain_comments_before(block_end, indent + 1);
        self.push_indent(indent);
        self.out.push_str("}\n");
    }

    // ── Nested CSS rules (ul, & > li, .parent > child, …) ────────────────────

    fn format_nested_css_rule(&mut self, pair: Pair<Rule>, indent: usize) {
        let block_end = pair.as_span().end();
        let mut inner = pair.into_inner();
        let selector = self.as_written(&inner.next().unwrap(), indent);
        let body = inner.next().unwrap();

        self.write_selector_open(selector, indent);
        self.format_nested_css_rule_body(body, indent + 1, block_end);
        self.push_indent(indent);
        self.out.push_str("}\n");
    }

    fn format_nested_css_rule_body(&mut self, body: Pair<Rule>, indent: usize, block_end: usize) {
        let mut prev_property = false;
        let mut has_items = false;

        for node in body.into_inner() {
            let is_property = node.as_rule() == Rule::property;
            let pos = node.as_span().start();

            if has_items && !(prev_property && is_property) { self.out.push('\n'); }
            self.drain_comments_before(pos, indent);

            match node.as_rule() {
                Rule::property        => self.format_property(node, indent),
                Rule::inject_block    => self.format_inject_block(node, indent),
                Rule::media_block_inner => self.format_media_block_inner(node, indent),
                Rule::nested_css_rule => self.format_nested_css_rule(node, indent),
                _ => {}
            }

            prev_property = is_property;
            has_items = true;
        }

        self.drain_comments_before(block_end, indent);
    }

    // ── Top-level css_rule (.parent > child { … }) ────────────────────────────

    fn format_css_rule(&mut self, pair: Pair<Rule>, indent: usize) {
        let block_end = pair.as_span().end();
        let mut inner = pair.into_inner();
        let selector = self.as_written(&inner.next().unwrap(), indent);
        let prop_list = inner.next().unwrap();

        self.write_selector_open(selector, indent);
        self.format_property_list(prop_list, indent + 1, block_end);
        self.push_indent(indent);
        self.out.push_str("}\n");
    }

    // ── @variants block ───────────────────────────────────────────────────────

    fn format_variants_block(&mut self, pair: Pair<Rule>, indent: usize) {
        let block_end = pair.as_span().end();
        self.push_indent(indent);
        self.out.push_str("@variants {\n");

        let mut first = true;
        for item in pair.into_inner() {
            let pos = item.as_span().start();
            if !first { self.out.push('\n'); }
            self.drain_comments_before(pos, indent + 1);

            match item.as_rule() {
                Rule::variant_definition_block  => self.format_variant_def(item, indent + 1),
                Rule::compound_variants_block   => self.format_compound_block(item, indent + 1),
                _ => {}
            }
            first = false;
        }

        self.drain_comments_before(block_end, indent + 1);
        self.push_indent(indent);
        self.out.push_str("}\n");
    }

    fn format_variant_def(&mut self, pair: Pair<Rule>, indent: usize) {
        let block_end = pair.as_span().end();
        let mut inner = pair.into_inner();
        let name = inner.next().unwrap().as_str();

        self.push_indent(indent);
        self.out.push_str(name);
        self.out.push_str(" {\n");

        let mut first = true;
        for option in inner {
            if option.as_rule() == Rule::variant_option_block {
                let pos = option.as_span().start();
                if !first { self.out.push('\n'); }
                self.drain_comments_before(pos, indent + 1);
                self.format_variant_option(option, indent + 1);
                first = false;
            }
        }

        self.drain_comments_before(block_end, indent + 1);
        self.push_indent(indent);
        self.out.push_str("}\n");
    }

    fn format_variant_option(&mut self, pair: Pair<Rule>, indent: usize) {
        let block_end = pair.as_span().end();
        let mut inner = pair.into_inner();
        let name = inner.next().unwrap().as_str();

        self.push_indent(indent);
        self.out.push_str(name);
        self.out.push_str(" {\n");

        let mut prev_property = false;
        let mut has_items = false;
        for item in inner {
            let is_property = item.as_rule() == Rule::property;
            let pos = item.as_span().start();
            if has_items && !(prev_property && is_property) { self.out.push('\n'); }
            self.drain_comments_before(pos, indent + 1);
            match item.as_rule() {
                Rule::property        => self.format_property(item, indent + 1),
                Rule::cond_sel_block  => self.format_cond_sel_block(item, indent + 1),
                Rule::nested_css_rule => self.format_nested_css_rule(item, indent + 1),
                Rule::compose_block   => self.format_compose_block(item, indent + 1),
                Rule::inject_block    => self.format_inject_block(item, indent + 1),
                Rule::nested_record   => self.format_rule_block(item, indent + 1),
                Rule::media_block_inner => self.format_media_block_inner(item, indent + 1),
                _ => {}
            }
            prev_property = is_property;
            has_items = true;
        }

        self.drain_comments_before(block_end, indent + 1);
        self.push_indent(indent);
        self.out.push_str("}\n");
    }

    // ── @compound block ───────────────────────────────────────────────────────

    fn format_compound_block(&mut self, pair: Pair<Rule>, indent: usize) {
        let block_end = pair.as_span().end();
        self.push_indent(indent);
        self.out.push_str("@compound {\n");

        let mut first = true;
        for item in pair.into_inner() {
            if item.as_rule() == Rule::compound_variant_definition_block {
                let pos = item.as_span().start();
                if !first { self.out.push('\n'); }
                self.drain_comments_before(pos, indent + 1);
                self.format_compound_def(item, indent + 1);
                first = false;
            }
        }

        self.drain_comments_before(block_end, indent + 1);
        self.push_indent(indent);
        self.out.push_str("}\n");
    }

    fn format_compound_def(&mut self, pair: Pair<Rule>, indent: usize) {
        let block_end = pair.as_span().end();
        let mut inner = pair.into_inner();
        let selector_pair = inner.next().unwrap(); // compound_variant_selector

        self.push_indent(indent);
        self.format_compound_selector(selector_pair);
        self.out.push_str(" {\n");
        // Declarations, then state blocks, nested rules and at-rule blocks, as in
        // a variant option.
        let mut prev_property = false;
        let mut has_items = false;
        for item in inner {
            let is_property = item.as_rule() == Rule::property;
            if has_items && !(prev_property && is_property) { self.out.push('\n'); }
            self.drain_comments_before(item.as_span().start(), indent + 1);
            match item.as_rule() {
                Rule::property          => self.format_property(item, indent + 1),
                Rule::cond_sel_block    => self.format_cond_sel_block(item, indent + 1),
                Rule::nested_css_rule   => self.format_nested_css_rule(item, indent + 1),
                Rule::media_block_inner => self.format_media_block_inner(item, indent + 1),
                _ => {}
            }
            prev_property = is_property;
            has_items = true;
        }
        self.drain_comments_before(block_end, indent + 1);
        self.push_indent(indent);
        self.out.push_str("}\n");
    }

    fn format_compound_selector(&mut self, pair: Pair<Rule>) {
        let mut first = true;
        for vs in pair.into_inner() {
            if vs.as_rule() == Rule::variant_selector {
                if !first { self.out.push_str(", "); }
                let mut inner = vs.into_inner();
                let variant = inner.next().unwrap().as_str();
                let option  = inner.next().unwrap().as_str();
                self.out.push_str(variant);
                self.out.push('[');
                self.out.push_str(option);
                self.out.push(']');
                first = false;
            }
        }
    }

    // ── @compose block ────────────────────────────────────────────────────────

    fn format_compose_block(&mut self, pair: Pair<Rule>, indent: usize) {
        let block_end = pair.as_span().end();
        self.push_indent(indent);
        self.out.push_str("@compose {\n");
        for item in pair.into_inner() {
            if item.as_rule() == Rule::compose_item {
                self.drain_comments_before(item.as_span().start(), indent + 1);
                let token = self.as_written(&item.into_inner().next().unwrap(), indent + 1);
                self.push_indent(indent + 1);
                self.out.push_str(token);
                self.out.push_str(";\n");
            }
        }
        self.drain_comments_before(block_end, indent + 1);
        self.push_indent(indent);
        self.out.push_str("}\n");
    }

    // ── @inject block ─────────────────────────────────────────────────────────

    fn format_inject_block(&mut self, pair: Pair<Rule>, indent: usize) {
        let block_end = pair.as_span().end();
        self.push_indent(indent);
        self.out.push_str("@inject {\n");
        for item in pair.into_inner() {
            if item.as_rule() == Rule::inject_item {
                self.drain_comments_before(item.as_span().start(), indent + 1);
                let prop = self.as_written(&item.into_inner().next().unwrap(), indent + 1);
                self.push_indent(indent + 1);
                self.out.push_str(prop);
                self.out.push_str(";\n");
            }
        }
        self.drain_comments_before(block_end, indent + 1);
        self.push_indent(indent);
        self.out.push_str("}\n");
    }

    // ── Component-scoped @media ───────────────────────────────────────────────

    fn format_media_block_inner(&mut self, pair: Pair<Rule>, indent: usize) {
        let block_end = pair.as_span().end();
        let mut inner = pair.into_inner();
        let prelude = self.as_written(&inner.next().unwrap(), indent);

        self.push_indent(indent);
        self.out.push_str(prelude);
        self.out.push_str(" {\n");
        let mut prev_property = false;
        let mut has_items = false;
        for item in inner {
            let is_property = item.as_rule() == Rule::property;
            if has_items && !(prev_property && is_property) { self.out.push('\n'); }
            self.drain_comments_before(item.as_span().start(), indent + 1);
            match item.as_rule() {
                Rule::property          => self.format_property(item, indent + 1),
                Rule::cond_sel_block    => self.format_cond_sel_block(item, indent + 1),
                Rule::compose_block     => self.format_compose_block(item, indent + 1),
                Rule::media_block_inner => self.format_media_block_inner(item, indent + 1),
                Rule::nested_css_rule   => self.format_nested_css_rule(item, indent + 1),
                _ => {}
            }
            prev_property = is_property;
            has_items = true;
        }
        self.drain_comments_before(block_end, indent + 1);
        self.push_indent(indent);
        self.out.push_str("}\n");
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(src: &str) -> String {
        format_ccss(src).expect("format failed")
    }

    // ── @property statements ──────────────────────────────────────────────────

    #[test]
    fn test_formats_an_at_property_statement() {
        let src = "@PROPERTY   --len<length>  :4px  ;\n@property --bare ;\n@property --e: ;\n\
                   @property /* kept */ --noted: 1;\n.a{width:var(--len);}";
        let out = fmt(src);
        assert!(
            out.starts_with("@property --len <length>: 4px;\n\n@property --bare;\n\n@property --e: ;\n\n\
                             @property /* kept */ --noted: 1;\n\n.a {"),
            "{out}"
        );
        assert_eq!(fmt(&out), out, "formatting must be idempotent");
    }

    // ── At-rule blocks ────────────────────────────────────────────────────────

    #[test]
    fn test_formats_at_rule_blocks_with_states_in_a_variant() {
        let src = ".b{@media(forced-colors:active){color:red;&[data-x]{color:blue;}@supports (display:grid){gap:1px;}}\
                   @variants{tone{loud{@media (hover:hover){&:hover{color:green;}}}}}}";
        let out = fmt(src);
        assert!(out.contains("  @media(forced-colors:active) {\n    color: red;\n\n    &[data-x] {\n      color: blue;\n    }\n"), "{out}");
        assert!(out.contains("    @supports (display:grid) {\n      gap: 1px;\n    }\n"), "{out}");
        assert!(out.contains("        @media (hover:hover) {\n          &:hover {\n            color: green;\n          }\n        }\n"), "{out}");
        assert_eq!(fmt(&out), out, "formatting must be idempotent");
    }

    #[test]
    fn test_formats_an_at_rule_block_in_a_nested_selector() {
        let out = fmt(".b{> li{gap:1px;@media (hover:hover){padding:1px;&:hover{color:red;}}}}");
        assert!(out.contains("@media (hover:hover) {"), "the at-rule block must survive formatting: {out}");
        assert!(out.contains("padding: 1px;") && out.contains("color: red;"), "{out}");
        assert_eq!(fmt(&out), out, "formatting must be idempotent");
    }

    #[test]
    fn test_formats_compose_in_an_at_rule_block() {
        let out = fmt(".b{@media (hover:hover){padding:1px;@compose{pad;ring;}}}");
        assert!(out.contains("@compose"), "the @compose must survive formatting: {out}");
        assert!(out.contains("pad;") && out.contains("ring;"), "{out}");
        assert_eq!(fmt(&out), out, "formatting must be idempotent");
    }

    #[test]
    fn test_formats_a_compound_with_states_nested_rules_and_at_rules() {
        let src = ".b{@variants{t{l{color:red;}}s{m{gap:0;}}@compound{t[l],s[m]{color:blue;&:hover{color:green;}\
                   & > i{gap:1px;}@media (hover:hover){&:hover{color:pink;}}}}}}";
        let out = fmt(src);
        assert!(out.contains("      t[l], s[m] {\n        color: blue;\n\n        &:hover {\n          color: green;\n        }\n"), "{out}");
        assert!(out.contains("        @media (hover:hover) {\n          &:hover {\n            color: pink;\n          }\n        }\n"), "{out}");
        assert_eq!(fmt(&out), out, "formatting must be idempotent");
    }

    #[test]
    fn test_formats_an_empty_custom_property() {
        let out = fmt(".b{--x:;--y: !important;color:red;}");
        assert!(out.contains("  --x: ;\n  --y: !important;\n  color: red;\n"), "{out}");
        assert_eq!(fmt(&out), out, "formatting must be idempotent");
    }

    // ── Basic declarations ────────────────────────────────────────────────────

    #[test]
    fn test_formats_axis_scoped_constants_block() {
        // The block survives a round-trip; it is not dropped.
        let src = "@constants[spacing]{--card-margin:4px;}";
        let out = fmt(src);
        assert!(out.contains("@constants[spacing] {"), "lost @constants block:\n{out}");
        assert!(out.contains("--card-margin: 4px;"), "{out}");
        // Idempotent.
        assert_eq!(fmt(&out), out, "format not idempotent:\n{out}");
    }

    #[test]
    fn test_bare_constants_block() {
        assert!(fmt("@constants{--z:1;}").contains("@constants {"));
    }

    #[test]
    fn test_simple_rule() {
        let src = ".button{color:red;border:1px solid #000;}";
        let out = fmt(src);
        assert_eq!(out, ".button {\n  color: red;\n  border: 1px solid #000;\n}\n");
    }

    #[test]
    fn test_normalizes_declaration_spacing() {
        // extra spaces around colon and value, trailing spaces
        let src = ".card {  background :   white  ;  }";
        let out = fmt(src);
        assert!(out.contains("background: white;"), "got: {out}");
    }

    #[test]
    fn test_important() {
        let out = fmt(".a { color: red !important; }");
        assert!(out.contains("color: red !important;"), "got: {out}");
    }

    #[test]
    fn test_no_trailing_whitespace() {
        let out = fmt(".a { color: red; }");
        for line in out.lines() {
            assert_eq!(line, line.trim_end(), "trailing whitespace on: {line:?}");
        }
    }

    #[test]
    fn test_newline_at_end() {
        let out = fmt(".a { color: red; }");
        assert!(out.ends_with('\n'));
    }

    // ── Indentation ───────────────────────────────────────────────────────────

    #[test]
    fn test_nested_two_levels() {
        let src = ".list-box { ul { list-style: none; } }";
        let out = fmt(src);
        let expected = ".list-box {\n  ul {\n    list-style: none;\n  }\n}\n";
        assert_eq!(out, expected, "got:\n{out}");
    }

    #[test]
    fn test_nested_three_levels() {
        let src = ".page { section { ul { li { padding: 0; } } } }";
        let out = fmt(src);
        assert!(out.contains("    ul {"), "missing 3rd-level indent; got:\n{out}");
        assert!(out.contains("      li {"), "missing 4th-level indent; got:\n{out}");
        assert!(out.contains("        padding: 0;"), "missing deep property indent; got:\n{out}");
    }

    #[test]
    fn test_amp_selector() {
        let src = ".btn { &:hover { color: blue; } }";
        let out = fmt(src);
        assert!(out.contains("  &:hover {\n    color: blue;\n  }"), "got:\n{out}");
    }

    // ── Blank-line separation ─────────────────────────────────────────────────

    #[test]
    fn test_blank_line_between_property_and_nested() {
        let src = ".button { color: red; &:hover { color: blue; } }";
        let out = fmt(src);
        // There should be a blank line between the property group and &:hover
        assert!(out.contains("color: red;\n\n  &:hover"), "got:\n{out}");
    }

    #[test]
    fn test_blank_line_between_nested_blocks() {
        let src = ".button { &:hover { color: blue; } ul { margin: 0; } }";
        let out = fmt(src);
        assert!(out.contains("}\n\n  ul {"), "got:\n{out}");
    }

    #[test]
    fn test_no_blank_line_between_properties() {
        let src = ".a { color: red; border: 1px solid; margin: 0; }";
        let out = fmt(src);
        // No blank line between consecutive declarations
        assert!(!out.contains(";\n\n  "), "unexpected blank lines; got:\n{out}");
    }

    #[test]
    fn test_blank_line_between_top_level_items() {
        let src = ".a { color: red; } .b { color: blue; }";
        let out = fmt(src);
        assert!(out.contains("}\n\n.b {"), "got:\n{out}");
    }

    // ── Mixed declarations + nested rules ─────────────────────────────────────

    #[test]
    fn test_mixed_props_and_nested() {
        let src = ".nav { padding: 0; ul { margin: 0; li { color: red; } } }";
        let out = fmt(src);
        assert!(out.contains("  padding: 0;\n\n  ul {"), "prop→block sep; got:\n{out}");
        assert!(out.contains("    margin: 0;\n\n    li {"), "prop→child sep; got:\n{out}");
    }

    // ── @constants and @theme ─────────────────────────────────────────────────

    #[test]
    fn test_tokens_block() {
        let src = "@constants { --space-sm: 0.5rem; --space-md: 1rem; }";
        let out = fmt(src);
        assert!(out.starts_with("@constants {\n"), "got:\n{out}");
        assert!(out.contains("  --space-sm: 0.5rem;\n"), "got:\n{out}");
        assert!(out.contains("  --space-md: 1rem;\n"), "got:\n{out}");
        assert!(out.ends_with("}\n"), "got:\n{out}");
    }

    #[test]
    fn test_theme_block() {
        let src = "@palette[dark] { --bg: #000; --fg: #fff; }";
        let out = fmt(src);
        assert!(out.starts_with("@palette[dark] {\n"), "got:\n{out}");
        assert!(out.contains("  --bg: #000;\n"), "got:\n{out}");
    }

    #[test]
    fn test_theme_block_read_with_ccss_theme() {
        // Comments stay with the property after them; a last property without its `;` gets one;
        // `!important` is written as for any property.
        let src = "@palette[dark]{\n  /* base */\n  --bg:#000 !important;\n  // text\n  --fg :  url(\"a;b\")}";
        let out = fmt(src);
        assert_eq!(
            out,
            "@palette[dark] {\n  /* base */\n  --bg: #000 !important;\n  // text\n  --fg: url(\"a;b\");\n}\n"
        );
        assert_eq!(fmt(&out), out, "format not idempotent:\n{out}");
        // A theme block ccss-theme doesn't read is an error, as in parsing.
        assert!(format_ccss("@palette[dark] { color: red; }").is_err());
    }

    /// Between two lines of a theme block, one blank line stays where there are any; none is added,
    /// and none stays first or last in the block.
    #[test]
    fn a_theme_block_keeps_a_blank_line_between_its_lines() {
        for (open, lines) in [("@palette[dark]", "\n"), ("@constants[palette]", "\r\n")] {
            let src = format!(
                "{open} {{\n\n  /* top */\n\n\n\n  --a: 1px; // a\n  --b: 2px;\n \t\n  --c: 3px;\n\n  \
                 /* card */\n  --card-color: red;\n\n  /* end */\n\n}}\n"
            );
            let want = format!(
                "{open} {{\n  /* top */\n\n  --a: 1px; // a\n  --b: 2px;\n\n  --c: 3px;\n\n  \
                 /* card */\n  --card-color: red;\n\n  /* end */\n}}\n"
            );
            let (src, want) = (src.replace('\n', lines), want.replace('\n', lines));
            assert_eq!(fmt(&src), want);
            assert_eq!(fmt(&want), want);
        }
    }

    // ── Forms ccss doesn't have ───────────────────────────────────────────────

    #[test]
    fn a_form_ccss_no_longer_has_is_an_error_nested_too() {
        let src =
            ".chip {\n  @variants {\n    tone {\n      purple: { color: purple; }\n    }\n  }\n}\n";
        match format_ccss(src) {
            Err(ParseError::Cut { line, column, .. }) => assert_eq!((line, column), (4, 7)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_comment_in_a_keyframes_or_media_body_is_written_once_in_it() {
        let src = "@keyframes k{\n  /* k */\n  from { opacity:0 } // kk\n}\n@media (x){\n  /* m */\n  .a { color:red }\n}\n\
                   /* b */\n.b{color:blue;}";
        let out = fmt(src);
        assert_eq!(
            out,
            "@keyframes k {\n  /* k */\n  from { opacity:0 } // kk\n}\n\n@media (x) {\n  /* m */\n  .a { color:red }\n}\n\n\
             /* b */\n.b {\n  color: blue;\n}\n"
        );
        assert_eq!(fmt(&out), out);
    }

    #[test]
    fn a_layer_block_is_kept_as_written_and_a_layer_statement_is_an_error() {
        // The name isn't checked here (the formatter doesn't know the app's layer); a comment in
        // the body is written once, in it.
        let src =
            "@layer base{\n  /* reset */\n  html { margin:0 }\n}\n.a{color:red;}\n@layer app {}";
        let out = fmt(src);
        assert_eq!(
            out,
            "@layer base {\n  /* reset */\n  html { margin:0 }\n}\n\n.a {\n  color: red;\n}\n\n@layer app {}\n"
        );
        assert_eq!(fmt(&out), out);
        assert!(matches!(
            format_ccss("@layer base, app;\n"),
            Err(ParseError::AtRule {
                line: 1,
                column: 1,
                ..
            })
        ));
        assert!(matches!(
            format_ccss("@scope (.a) { .b { c: d } }"),
            Err(ParseError::AtRule { .. })
        ));
    }

    #[test]
    fn a_form_ccss_no_longer_has_is_an_error() {
        match format_ccss(".button { color: red; }\n@input button\n") {
            Err(ParseError::Cut { line, column, .. }) => assert_eq!((line, column), (2, 1)),
            other => panic!("{other:?}"),
        }
    }

    // ── Top-level css_rule ────────────────────────────────────────────────────

    #[test]
    fn test_top_level_css_rule() {
        let src = ".list-box > ul { list-style: none; }";
        let out = fmt(src);
        assert_eq!(out, ".list-box > ul {\n  list-style: none;\n}\n");
    }

    // ── @variants ─────────────────────────────────────────────────────────────

    #[test]
    fn test_variants_block() {
        let src = "\
.button {
  @variants {
    style {
      primary { color: purple; }
      secondary { color: white; background: purple; }
    }
  }
}";
        let out = fmt(src);
        assert!(out.contains("  @variants {\n"), "got:\n{out}");
        assert!(out.contains("    style {\n"), "got:\n{out}");
        assert!(out.contains("      primary {\n"), "got:\n{out}");
        assert!(out.contains("        color: purple;\n"), "got:\n{out}");
        // blank line between variant options
        assert!(out.contains("      }\n\n      secondary {"), "got:\n{out}");
    }

    #[test]
    fn test_compound_variants_block() {
        let src = "\
.button {
  @variants {
    style { primary { color: purple; } }
    @compound {
      style[primary], intent[action] { text-size: 200%; }
    }
  }
}";
        let out = fmt(src);
        assert!(out.contains("    @compound {\n"), "got:\n{out}");
        assert!(out.contains("      style[primary], intent[action] {\n"), "got:\n{out}");
        assert!(out.contains("        text-size: 200%;\n"), "got:\n{out}");
    }

    #[test]
    fn test_variant_option_with_pseudo_selector() {
        let src = "\
.button {
  @variants {
    style {
      primary {
        color: purple;
        &:hover { color: indigo; }
      }
    }
  }
}";
        let out = fmt(src);
        assert!(out.contains("        color: purple;\n\n        &:hover {"), "got:\n{out}");
        assert!(out.contains("          color: indigo;\n"), "got:\n{out}");
    }

    // ── Comment preservation ─────────────────────────────────────────────────

    #[test]
    fn test_line_comment_before_rule() {
        let src = "// My component\n.button { color: red; }";
        let out = fmt(src);
        assert!(out.contains("// My component\n.button {"), "got:\n{out}");
    }

    #[test]
    fn test_line_comment_between_properties() {
        let src = ".a { color: red; // note\n border: 1px; }";
        let out = fmt(src);
        // It stays with the declaration it follows.
        assert!(out.contains("color: red; // note\n  border: 1px;"), "got:\n{out}");
    }

    #[test]
    fn test_a_url_is_no_comment() {
        // In a declaration, a theme block's declaration, and before a comment on the same line; an
        // unquoted data URL, its `;` too, in a theme block and in a top-level `@layer` body.
        let cases = [
            ".a {\n  background: url(//h/a.png) no-repeat;\n}\n",
            "@palette[dark] {\n  --bg: url(//h/a.png) no-repeat;\n}\n",
            ".a {\n  background: url(//h/a.png);\n  // real\n  margin: 0;\n}\n",
            "@palette[dark] {\n  --bg: url(data:image/png;base64,AA//BB);\n}\n",
            "@layer base {\n  .x { background: url(data:image/png;base64,AA//BB); }\n}\n",
        ];
        for src in cases {
            assert_eq!(fmt(src), src);
        }
        assert_eq!(
            fmt(".a {\n  background: url(//h/a.png); color: red; // real\n}\n"),
            ".a {\n  background: url(//h/a.png);\n  color: red; // real\n}\n"
        );
    }

    #[test]
    fn test_block_comment_in_a_value_is_written_once() {
        for src in [".a { color: blue /* c */; }", ".a { color: blue /* c */ }"] {
            let out = fmt(src);
            assert_eq!(out, ".a {\n  color: blue /* c */;\n}\n", "{src}");
            assert_eq!(fmt(&out), out, "{src}");
        }
    }

    #[test]
    fn a_comment_in_a_selector_a_condition_or_a_theme_value_is_written_once() {
        for src in [
            ".a,\n/* the title */\n.b > c {\n  color: red;\n}\n",
            ".a {\n  > b /* c */ i {\n    color: red;\n  }\n}\n",
            ".a {\n  @media (min-width: 1px /* c */) {\n    color: red;\n  }\n}\n",
            ".a {\n  &:hover /* c */ b {\n    color: red;\n  }\n}\n",
            "@media (min-width: /* c */ 1px) { a { color: red; } }\n",
            "@theme[dark] {\n  --a: rgb(0 0 0 / /* c */ 50%);\n}\n",
        ] {
            assert_eq!(fmt(src), src);
        }
    }

    #[test]
    fn a_comment_in_an_at_rules_head_is_kept_above_it() {
        assert_eq!(fmt("@media /* c */ print { a { color: red; } }"), "/* c */\n@media print { a { color: red; } }\n");
        assert_eq!(fmt("@layer /* c */ base /* d */ { a { color: red; /* e */ } }"), "/* c */\n/* d */\n@layer base { a { color: red; /* e */ } }\n");
        assert_eq!(fmt("@keyframes /* c */ spin { to { opacity: 0; } }"), "/* c */\n@keyframes spin { to { opacity: 0; } }\n");
    }

    #[test]
    fn a_comment_after_something_stays_on_its_line() {
        // As Prettier does it: first in a block, it has a line of its own.
        let src = "\
.a { /* open */
  color: red; /* red */
  width: 1px; /* one */ /* two
    lines */
  /* own */ margin: 0;
  height: 2px; // two
  &:hover { fill: red; } /* hover */

  @compose { p-2; /* space */ m-2; // more
  }
} /* a */
.b /* name */ { color: red; /* only */ }
@theme[dark] { --a: red /* logo */; --b: 1px /* line */
}
@media print { a { top: 0; } } // print
";
        let out = "\
.a {
  /* open */
  color: red; /* red */
  width: 1px; /* one */ /* two
    lines */
  /* own */
  margin: 0;
  height: 2px; // two

  &:hover {
    fill: red;
  } /* hover */

  @compose {
    p-2; /* space */
    m-2; // more
  }
} /* a */

.b {
  /* name */
  color: red; /* only */
}

@theme[dark] {
  --a: red; /* logo */
  --b: 1px; /* line */
}

@media print { a { top: 0; } } // print
";
        assert_eq!(fmt(src), out);
        assert_eq!(fmt(out), out);
    }

    #[test]
    fn a_comment_in_a_list_of_names_stays_in_it() {
        let src = ".a {\n  @compose {\n    /* layout */\n    flex;\n    // space\n    p-2;\n    /* end */\n  }\n\n  @inject {\n    color;\n    /* why */\n    fill;\n  }\n}\n";
        assert_eq!(fmt(src), src);
        // Straight after a name, it isn't part of it.
        assert_eq!(fmt(".a { @compose { w-1/2/* half */; } }"), ".a {\n  @compose {\n    w-1/2; /* half */\n  }\n}\n");
    }

    #[test]
    fn a_comma_in_quotes_or_in_a_comment_doesnt_split_a_list() {
        for src in [
            ".a > [title=\"x, y (z\"] {\n  color: red;\n}\n",
            ".a {\n  [data-x=\"a, b\"] {\n    color: red;\n  }\n}\n",
            ".a /* x, y */ b,\n.c {\n  color: red;\n}\n",
        ] {
            assert_eq!(fmt(src), src);
        }
    }

    #[test]
    fn the_line_ends_stay_the_sources() {
        assert_eq!(
            fmt(".a{color:red;\r\n/* two\r\n   lines */\r\nfill:red}"),
            ".a {\r\n  color: red;\r\n  /* two\r\n   lines */\r\n  fill: red;\r\n}\r\n"
        );
    }

    // ── edits ─────────────────────────────────────────────────────────────────

    /// `src` with its edits made, and how many they are.
    fn edited(src: &str) -> (String, usize) {
        let formatted = fmt(src);
        let edits = edits(src, &formatted);
        let mut out = src.to_owned();
        for (span, new) in edits.iter().rev() {
            out.replace_range(span.clone(), new);
        }
        assert_eq!(out, formatted);
        (out, edits.len())
    }

    #[test]
    fn each_edit_is_one_change() {
        let src = "@import \"./é.ccss\"\n.a {\n    color: red;\n\n\n  fill:blue }\n";
        let formatted = fmt(src);
        let edits: Vec<(&str, &str)> =
            edits(src, &formatted).into_iter().map(|(span, new)| (&src[span], new)).collect();
        assert_eq!(
            edits,
            [("\"", "'"), ("\"\n", "';\n\n"), ("  ", ""), ("\n\n  ", "  "), ("", " "), (" ", ";\n")]
        );
    }

    #[test]
    fn the_edits_make_the_formatted_text() {
        assert_eq!(edited(".a {\n  color: red;\n}\n").1, 0);
        for src in [
            "",
            "\n\n",
            ".a{color:red}",
            ".a{color:red}\n\n\n",
            "@import './a.ccss' .a { @compose { p-2; m-2 } @inject { color } }",
            ".a { font-family: \"A  B\", 'C'; content: '\"'; }",
            ".a {\r\n\tcolor: red; /* é😀 */ fill: red\r\n}",
            "/* a */ .b { /* c */ } // d",
        ] {
            edited(src);
        }
        // The comment goes before the name: from it on, one edit.
        assert_eq!(edited(".a {\n  color /* c */: red;\n  fill: red;\n}\n").1, 1);
    }

    #[test]
    fn test_block_comment_preserved() {
        let src = "/* header */\n.a { color: red; }";
        let out = fmt(src);
        assert!(out.contains("/* header */"), "got:\n{out}");
    }

    #[test]
    fn test_comment_between_top_level_items() {
        let src = ".a { color: red; }\n// separator\n.b { color: blue; }";
        let out = fmt(src);
        // blank line comes first (separating .a from comment+b), then comment, then .b
        assert!(out.contains("}\n\n// separator\n.b {"), "got:\n{out}");
    }

    #[test]
    fn test_comment_inside_block() {
        let src = ".button { color: red; // why red\n border: 1px; }";
        let out = fmt(src);
        assert!(out.contains("// why red"), "comment was dropped; got:\n{out}");
    }

    // ── Idempotency ──────────────────────────────────────────────────────────

    #[test]
    fn test_idempotent_simple() {
        let src = ".button { color: red; border: 1px solid #000; }";
        let first = fmt(src);
        let second = fmt(&first);
        assert_eq!(first, second, "not idempotent");
    }

    #[test]
    fn test_idempotent_nested() {
        let src = ".nav { padding: 0; ul { margin: 0; li { color: red; } } }";
        let first = fmt(src);
        let second = fmt(&first);
        assert_eq!(first, second, "not idempotent");
    }

    #[test]
    fn test_idempotent_variants() {
        let src = "\
.button {
  @variants {
    style {
      primary { color: purple; }
      secondary { color: white; }
    }
    @compound {
      style[primary], intent[action] { text-size: 200%; }
    }
  }
}";
        let first = fmt(src);
        let second = fmt(&first);
        assert_eq!(first, second, "not idempotent");
    }

    #[test]
    fn test_a_comment_after_a_quote_not_closed_is_kept() {
        // The quote is a character of the value, as the grammar reads it: the comment after the
        // rule is the file's, written once, and formatting again changes nothing.
        let out = fmt(".a { content: \"x; }\n// note\n.b { color: red; }\n");
        assert_eq!(out.matches("// note").count(), 1, "got:\n{out}");
        assert_eq!(fmt(&out), out);
    }

    #[test]
    fn test_idempotent_with_comments() {
        let src = "// header\n.a { color: red; }\n// next\n.b { color: blue; }";
        let first = fmt(src);
        let second = fmt(&first);
        assert_eq!(first, second, "not idempotent");
    }

    // ── Deterministic ─────────────────────────────────────────────────────────

    #[test]
    fn test_deterministic() {
        let src = ".a { color: red; border: 1px; } .b { margin: 0; }";
        assert_eq!(fmt(src), fmt(src));
    }

    // ── Comma-separated selectors ─────────────────────────────────────────────

    #[test]
    fn test_comma_selector_nested_css_rule() {
        // Grouped selector inside a component block splits onto separate lines
        let src = ".button { &:focus-visible, [data-pressed] { color: red; } }";
        let out = fmt(src);
        assert!(out.contains("  &:focus-visible,\n  [data-pressed] {"), "got:\n{out}");
        assert!(out.contains("    color: red;"), "got:\n{out}");
    }

    #[test]
    fn test_comma_selector_top_level_css_rule() {
        let src = ".a:hover, .b:focus { color: red; }";
        let out = fmt(src);
        assert_eq!(out, ".a:hover,\n.b:focus {\n  color: red;\n}\n", "got:\n{out}");
    }

    #[test]
    fn test_comma_selector_three_parts() {
        let src = ".button { &:hover, &:focus, &:active { opacity: 0.8; } }";
        let out = fmt(src);
        assert!(out.contains("  &:hover,\n  &:focus,\n  &:active {"), "got:\n{out}");
    }

    #[test]
    fn test_comma_selector_preserves_single_selector() {
        // Single selectors must be unchanged
        let src = ".button { &:hover { color: blue; } }";
        let out = fmt(src);
        assert!(out.contains("  &:hover {"), "single selector must stay on one line; got:\n{out}");
        assert!(!out.contains(","), "no comma should appear; got:\n{out}");
    }

    #[test]
    fn test_comma_selector_with_parens_not_split() {
        // Commas inside :is() / :not() must not be split
        let src = ".button { :is(:hover, :focus) { color: red; } }";
        let out = fmt(src);
        // The :is() selector has one comma inside parens — must stay on one line
        assert!(out.contains("  :is(:hover, :focus) {"), "got:\n{out}");
    }

    #[test]
    fn test_comma_selector_nested_indentation() {
        let src = ".button { &:focus-visible, [data-pressed] { color: red; } }";
        let out = fmt(src);
        // Both selector parts should be at the same indent level (2 spaces)
        let lines: Vec<&str> = out.lines().collect();
        let focus_line = lines.iter().find(|l| l.contains("focus-visible")).unwrap();
        let pressed_line = lines.iter().find(|l| l.contains("data-pressed")).unwrap();
        assert!(focus_line.starts_with("  "), "focus-visible must be at indent 1; got: {focus_line:?}");
        assert!(pressed_line.starts_with("  "), "data-pressed must be at indent 1; got: {pressed_line:?}");
        assert!(!pressed_line.starts_with("   "), "data-pressed must not be over-indented; got: {pressed_line:?}");
    }

    #[test]
    fn test_comma_selector_idempotent() {
        let src = ".button { &:focus-visible, [data-pressed] { color: red; } }";
        let first = fmt(src);
        let second = fmt(&first);
        assert_eq!(first, second, "comma selector format must be idempotent;\nfirst:\n{first}\nsecond:\n{second}");
    }

    #[test]
    fn test_comma_selector_deep_nesting() {
        let src = ".button { .child { &:hover, &:focus-visible { color: blue; } } }";
        let out = fmt(src);
        // Selectors inside .child should be at indent level 2 (4 spaces)
        assert!(out.contains("    &:hover,\n    &:focus-visible {"), "got:\n{out}");
    }

    #[test]
    fn test_comma_selector_deep_nesting_idempotent() {
        let src = ".button { .child { &:hover, &:focus-visible { color: blue; } } }";
        let first = fmt(src);
        let second = fmt(&first);
        assert_eq!(first, second, "not idempotent;\nfirst:\n{first}\nsecond:\n{second}");
    }

    // ── Comma-grouped selectors inside @variants ──────────────────────────────

    #[test]
    fn test_comma_selector_in_variant_option() {
        let src = "\
.button {
  @variants {
    state {
      active {
        background: blue;
        &:focus-visible, [data-pressed] { background: darkblue; }
      }
    }
  }
}";
        let out = fmt(src);
        // The grouped selector should be split onto separate lines at the correct indent.
        assert!(out.contains("        &:focus-visible,\n        [data-pressed] {"), "got:\n{out}");
        assert!(out.contains("          background: darkblue;"), "got:\n{out}");
        // Flat property must still be present.
        assert!(out.contains("        background: blue;"), "got:\n{out}");
    }

    #[test]
    fn test_comma_selector_in_variant_option_idempotent() {
        let src = "\
.button {
  @variants {
    state {
      active {
        background: blue;
        &:focus-visible, [data-pressed] { background: darkblue; }
      }
    }
  }
}";
        let first = fmt(src);
        let second = fmt(&first);
        assert_eq!(first, second, "not idempotent;\nfirst:\n{first}\nsecond:\n{second}");
    }

    // ── @import ───────────────────────────────────────────────────────────────

    #[test]
    fn test_import_single_quoted_preserved() {
        let out = fmt("@import '../Material/material.ccss';\n.tile { color: red; }");
        assert!(out.contains("@import '../Material/material.ccss';"), "got:\n{out}");
    }

    #[test]
    fn test_import_double_quoted_normalised_to_single() {
        // The canonical form is single-quoted; double quotes get rewritten.
        let out = fmt(r#"@import "./shared.ccss";"#);
        assert!(out.contains("@import './shared.ccss';"), "got:\n{out}");
        assert!(!out.contains("\""), "double quote leaked through; got:\n{out}");
    }

    #[test]
    fn test_import_appears_at_top_with_blank_line_before_rules() {
        let src = "@import './a.ccss';\n.tile { color: red; }";
        let out = fmt(src);
        assert!(out.starts_with("@import './a.ccss';\n"), "got:\n{out}");
        // Blank line between top-level items.
        assert!(out.contains("@import './a.ccss';\n\n.tile {"), "got:\n{out}");
    }

    #[test]
    fn test_multiple_imports_kept_in_order() {
        let src = "@import 'a.ccss';\n@import 'b.ccss'\n@import \"c.ccss\";\n.x { color: red; }";
        let out = fmt(src);
        let a = out.find("'a.ccss'").unwrap();
        let b = out.find("'b.ccss'").unwrap();
        let c = out.find("'c.ccss'").unwrap();
        assert!(a < b && b < c, "imports lost order; got:\n{out}");
    }

    #[test]
    fn test_import_idempotent() {
        let src = "@import '../shared.ccss';\n@import \"./sibling.ccss\"\n.tile { color: red; }";
        let first = fmt(src);
        let second = fmt(&first);
        assert_eq!(first, second, "not idempotent;\nfirst:\n{first}\nsecond:\n{second}");
    }

    // ── Multi-value (comma-separated) declarations ───────────────────────────

    #[test]
    fn test_long_multi_value_breaks_first_segment_on_key_line() {
        // Over 80 cols → breaks. First segment stays on the key line; the rest
        // wrap one level deeper.
        let src = ".a { --shadow-btn-inset: inset 0 0 1.5rem rgba(255, 255, 255, 0.08), inset 2px 2px 7px rgba(255, 90, 222, 0.22); }";
        let out = fmt(src);
        let expected = "\
.a {
  --shadow-btn-inset: inset 0 0 1.5rem rgba(255, 255, 255, 0.08),
    inset 2px 2px 7px rgba(255, 90, 222, 0.22);
}
";
        assert_eq!(out, expected, "got:\n{out}");
    }

    #[test]
    fn test_short_comma_list_stays_inline() {
        // Font stacks and other short lists fit within 80 cols → no break.
        let out = fmt(".a { font-family: Arial, Helvetica, sans-serif; }");
        assert!(out.contains("  font-family: Arial, Helvetica, sans-serif;"), "got:\n{out}");
        assert!(!out.contains(",\n"), "short list must not break; got:\n{out}");
    }

    #[test]
    fn test_long_multi_value_three_parts_break() {
        let src = ".a { transition: color 0.25s ease-in-out, background-color 0.3s ease, transform 0.15s linear; }";
        let out = fmt(src);
        assert!(
            out.contains("  transition: color 0.25s ease-in-out,\n    background-color 0.3s ease,\n    transform 0.15s linear;"),
            "got:\n{out}"
        );
    }

    #[test]
    fn test_single_value_stays_inline() {
        let out = fmt(".a { color: red; }");
        assert!(out.contains("  color: red;"), "got:\n{out}");
        assert!(!out.contains("\n    "), "single value must not break; got:\n{out}");
    }

    #[test]
    fn test_commas_only_inside_parens_stay_inline() {
        // Commas live entirely inside rgba()/repeat() — not a top-level list, so
        // there is nothing to break on even when long.
        let long = ".a { background: rgba(255, 255, 255, 0.08) rgba(255, 255, 255, 0.08) rgba(0, 0, 0, 0.5); }";
        let out = fmt(long);
        assert!(!out.contains(",\n"), "paren-only commas must never break; got:\n{out}");
    }

    #[test]
    fn test_commas_inside_quotes_stay_inline() {
        let out = fmt(r#".a { content: "a, b, c"; }"#);
        assert!(out.contains(r#"  content: "a, b, c";"#), "got:\n{out}");
    }

    #[test]
    fn test_long_multi_value_important_on_last_line() {
        // Long enough to break; !important rides the final segment.
        let src = ".a { box-shadow: 0 1px 2px rgba(0, 0, 0, 0.4), 0 2px 4px rgba(17, 17, 17, 0.3) !important; }";
        let out = fmt(src);
        assert!(out.contains("    0 2px 4px rgba(17, 17, 17, 0.3) !important;"), "got:\n{out}");
    }

    #[test]
    fn test_short_multi_value_important_stays_inline() {
        let out = fmt(".a { box-shadow: 0 1px 2px #000, 0 2px 4px #111 !important; }");
        assert!(out.contains("  box-shadow: 0 1px 2px #000, 0 2px 4px #111 !important;"), "got:\n{out}");
    }

    #[test]
    fn test_short_token_list_stays_inline() {
        // A font stack that fits on the line stays on it.
        let out = fmt("@constants { --stack: Arial, Helvetica, sans-serif; }");
        assert!(out.contains("  --stack: Arial, Helvetica, sans-serif;"), "got:\n{out}");
    }

    #[test]
    fn test_long_multi_value_idempotent() {
        let src = ".a { box-shadow: inset 0 0 1rem rgba(255, 255, 255, 0.08), 2px 2px 7px rgba(255, 90, 222, 0.22); }";
        let first = fmt(src);
        let second = fmt(&first);
        assert_eq!(first, second, "not idempotent;\nfirst:\n{first}\nsecond:\n{second}");
    }

    #[test]
    fn test_short_multi_value_idempotent() {
        let src = ".a { font-family: Arial, Helvetica, sans-serif; }";
        let first = fmt(src);
        let second = fmt(&first);
        assert_eq!(first, second, "not idempotent;\nfirst:\n{first}\nsecond:\n{second}");
    }

    #[test]
    fn test_long_multi_value_mixed_paren_and_top_level() {
        // Two top-level parts (each with parenthesised commas), over 80 cols.
        let src = ".a { background: linear-gradient(90deg, red, blue), radial-gradient(circle, #fff, #000); }";
        let out = fmt(src);
        assert!(
            out.contains("  background: linear-gradient(90deg, red, blue),\n    radial-gradient(circle, #fff, #000);"),
            "got:\n{out}"
        );
    }

    #[test]
    fn test_print_width_override_keeps_long_line_inline() {
        // A wide print width keeps an otherwise-breaking declaration on one line.
        let src = ".a { font-family: Arial, Helvetica, sans-serif, monospace, cursive, fantasy; }";
        let out = format_ccss_with_width(src, 200).expect("format failed");
        assert!(out.contains("  font-family: Arial, Helvetica, sans-serif, monospace, cursive, fantasy;"), "got:\n{out}");
    }

    #[test]
    fn test_print_width_override_breaks_short_line() {
        // A narrow print width breaks a list that would otherwise fit.
        let src = ".a { font-family: Arial, Helvetica, sans-serif; }";
        let out = format_ccss_with_width(src, 20).expect("format failed");
        assert!(out.contains("  font-family: Arial,\n    Helvetica,\n    sans-serif;"), "got:\n{out}");
    }

    #[test]
    fn test_import_adds_missing_semicolon() {
        // The grammar accepts `@import 'path'` without a trailing `;`;
        // the formatter adds it back so output is always canonical.
        let out = fmt("@import 'a.ccss'\n.x { color: red; }");
        assert!(out.contains("@import 'a.ccss';"), "got:\n{out}");
    }
}
