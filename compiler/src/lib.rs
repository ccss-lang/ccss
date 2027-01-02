pub mod ast;
pub mod atomize;
pub mod checks;
pub mod compile;
pub mod config;
pub mod css_vocab;
pub mod cst_transformer;
pub mod diag;
pub mod emit;
pub mod error;
pub mod format;
pub mod chains;
pub mod prod;
pub mod guards;
pub mod incremental;
pub mod index;
pub mod inline;
pub mod kept;
pub mod layers;
pub mod lower;
pub mod order;
pub mod outline;
pub mod outside;
pub mod lsp;
pub mod module_loader;
pub mod names;
pub mod paths;
pub mod references;
pub mod scoped;
pub mod symbols;
pub mod theme_sync;
pub mod tsgen;
pub mod uses;

use pest::Parser as PestParser;
use pest_derive::Parser;

pub use ast::*;
pub use cst_transformer::AstBuilder;
pub use error::ParseError;

#[derive(Parser)]
#[grammar = "ccss.pest"]
pub struct CCSSParser;

#[derive(Debug)]
pub struct CCSSDocument<'a> {
    /// `@import 'path';` declarations in source order. Resolved by the driver.
    pub imports: Vec<ImportStatement<'a>>,
    pub rulesets: Vec<CCSSRuleSet<'a>>,
    pub keyframes: Vec<KeyframesBlock<'a>>,
    pub media: Vec<MediaBlock<'a>>,
    pub tokens: Vec<TokensBlock<'a>>,
    /// `@constants[<axis>]` blocks — axis-scoped invariant
    /// tokens emitted as `:root { … }`, populated by theme-sync.
    pub constants: Vec<ConstantsBlock<'a>>,
    pub themes: Vec<ThemeBlock<'a>>,
    /// Top-level CSS rules with complex selectors (combinators, element names, etc.)
    /// that `record` cannot handle. Emitted verbatim; no TS output is generated.
    pub css_rules: Vec<CssRule<'a>>,
    /// The bodies (their braces included) of the top-level `@layer <app's layer> { … }` blocks,
    /// in source order: CSS written as is into the app's layer ([`layers::app_layer`]), less
    /// ccss's `//` comments ([`opaque_text`]).
    pub app_layer: Vec<std::borrow::Cow<'a, str>>,
    /// The warnings for its declarations ([`checks::declarations`], and
    /// [`checks::theme_warnings`] for its theme blocks'), each with the span of the name or the
    /// string it's said at, in source order.
    pub warnings: Vec<(Span, String)>,
}

/// Read the theme block (`@<axis>[<variant>] { … }` or `@constants[<axis>] { … }`) the grammar
/// found at `span` of `src`, with ccss-theme: the grammar only delimits a theme block's body, and
/// ccss-theme, the one parser of the theme-block language, reads it. Where the two disagree on the
/// block's end, that's an error, as is a declaration whose `;` is missing
/// ([`checks::theme_declarations`]).
pub fn read_theme_block(src: &str, span: Span) -> Result<ccss_theme::Block, ParseError> {
    let error = |err: ccss_theme::SheetError| {
        let (line, column) = err.line_col(src);
        if error::extra_semicolon(src, err.at) {
            return ParseError::Grammar { line, column, message: diag::EXTRA_SEMICOLON.to_string() };
        }
        ParseError::ThemeBlock { line, column, wanted: err.wanted }
    };
    let block = ccss_theme::Block::parse_at(src, span.start).map_err(error)?;
    if block.span().end != span.end {
        return Err(error(ccss_theme::SheetError {
            at: block.span().end.min(span.end),
            wanted: "the block's end where the ccss grammar has it",
        }));
    }
    checks::theme_declarations(src, &block)?;
    Ok(block)
}

/// A theme block's declarations as the AST's properties, borrowing from `src`, with a trailing
/// `!important` split off as for every other property.
fn theme_properties<'a>(src: &'a str, block: &ccss_theme::Block) -> Vec<Property<'a>> {
    block
        .decls
        .iter()
        .map(|d| {
            let (value, important) = split_important(&src[d.value_span()]);
            let span = d.span();
            let span = Span { start: span.start, end: span.end };
            Property { key: &src[d.name_span()], value, important, span }
        })
        .collect()
}

/// The error for what the grammar reads only to refuse, where it's written: a form ccss doesn't
/// have ([`cut_form`]), a rule named for an id ([`id_rule`]), a `@layer` statement, `@scope`.
/// `None` for anything else.
pub(crate) fn refused(pair: &pest::iterators::Pair<'_, Rule>) -> Option<ParseError> {
    let at_rule = |what: String| {
        let (line, column) = pair.as_span().start_pos().line_col();
        Some(ParseError::AtRule { line, column, what })
    };
    match pair.as_rule() {
        Rule::cut_name | Rule::cut_use | Rule::cut_tokens | Rule::cut_option_colon => {
            Some(cut_form(pair))
        }
        Rule::layer_statement => at_rule(format!(
            "a `@layer` statement isn't part of ccss: {}",
            layers::owns_the_order()
        )),
        Rule::scope_block => at_rule("`@scope` isn't supported yet".to_string()),
        Rule::at_statement => {
            let text = pair.as_str();
            let keyword = text.split(|c: char| c.is_whitespace() || c == ';' || c == '(' || c == '"' || c == '\'').next().unwrap_or(text);
            if let Some(name) = error::less_variable(text) {
                return at_rule(diag::variable(name));
            }
            at_rule(match keyword.to_ascii_lowercase().as_str() {
                // what `property_statement` didn't read: two names, a type not in `<…>` or
                // `type(…)`, `!important`
                "@property" => format!(
                    "`{}` isn't an `@property` statement: one name, then a type (`<length>`, \
                     `type(<length> | auto)`) and an initial value after `:`, each optional \
                     (`@property --x <length>: 0px;`); for several names, a block \
                     (`@property --a, --b {{}}`)",
                    text.trim()
                ),
                _ => format!("a `{keyword}` statement isn't part of ccss"),
            })
        }
        Rule::record | Rule::nested_record => id_rule(pair, None),
        // A state block's body holds no CSS rule, so a rule named for an id there is said with the
        // block's selector, for the CSS rule that goes in the rule that holds the block.
        Rule::cond_sel_block => {
            let mut inner = pair.clone().into_inner();
            let state = inner.next()?.as_str();
            inner.find_map(|item| match item.as_rule() {
                Rule::nested_record => id_rule(&item, Some(state)),
                _ => None,
            })
        }
        _ => None,
    }
}

/// The error for a rule, top-level or nested, named for an id (`#main { … }`), at the id: a ccss
/// rule is named for a class. An id's element is styled, nested, by a selector CSS reads as the id
/// (`& #main`, a rule written as is under its parent's), and, top-level, from the app's layer,
/// where CSS is written as is. `state` is the selector of the state block the rule is in
/// (`:hover`), whose body holds no CSS rule: the CSS rule (`&:hover #main`) goes in the rule that
/// holds the block. `None` for a rule named for a class.
fn id_rule(pair: &pest::iterators::Pair<'_, Rule>, state: Option<&str>) -> Option<ParseError> {
    let name = pair.clone().into_inner().next()?;
    if name.as_rule() != Rule::id_name {
        return None;
    }
    let (line, column) = name.as_span().start_pos().line_col();
    // The id's ident, without the `#` or a space after it.
    let id = name.into_inner().next()?.as_str();
    let element = format!("to style the element whose id is `{id}`");
    let instead = match (pair.as_rule(), layers::app_layer()) {
        (Rule::nested_record, _) => match state {
            Some(state) => {
                let rule = format!("&{} #{id}", state.strip_prefix('&').unwrap_or(state));
                format!(
                    "write `.{id}`, or, {element}, write `{rule} {{ … }}` in the rule that holds \
                     `{state} {{ … }}`"
                )
            }
            None => format!("write `.{id}`, or, {element}, write `& #{id} {{ … }}`"),
        },
        (_, Some(app)) => format!(
            "write `.{id}`, or, {element}, write `#{id} {{ … }}` inside `@layer {app} {{ … }}`"
        ),
        (_, None) => format!("write `.{id}`"),
    };
    Some(ParseError::Cut {
        line,
        column,
        what: format!("`#{id}` is an id, and a ccss rule is named for a class: {instead}"),
    })
}

/// An `opaque_body`'s text as it's written out: as written, less ccss's `//` comments. They're
/// the grammar's `theme_line_comment`s in it, at any depth; one inside brackets is text
/// (`url(//host/a.png)`), and the grammar doesn't read it as a comment. The line's end stays.
pub(crate) fn opaque_text(body: pest::iterators::Pair<'_, Rule>) -> std::borrow::Cow<'_, str> {
    let text = body.as_str();
    let start = body.as_span().start();
    let mut comments = body
        .into_inner()
        .flatten()
        .filter(|p| p.as_rule() == Rule::theme_line_comment)
        .peekable();
    if comments.peek().is_none() {
        return std::borrow::Cow::Borrowed(text);
    }
    let (mut out, mut at) = (String::with_capacity(text.len()), 0);
    for comment in comments {
        let span = comment.as_span();
        out.push_str(&text[at..span.start() - start]);
        at = span.end() - start;
    }
    out.push_str(&text[at..]);
    std::borrow::Cow::Owned(out)
}

/// The error for a form ccss doesn't have, where it's written, with what to write instead.
pub(crate) fn cut_form(pair: &pest::iterators::Pair<'_, Rule>) -> ParseError {
    let (line, column) = pair.as_span().start_pos().line_col();
    let text = pair.as_str();
    let what = match pair.as_rule() {
        Rule::cut_name if text.starts_with("@name") => {
            "`@name` isn't part of ccss: remove it (a module's exports are named for its classes)"
                .to_string()
        }
        Rule::cut_name => "`@input` isn't part of ccss: remove it (a resolver's props are typed \
                           from its `@variants`)"
            .to_string(),
        Rule::cut_use => "`@use` isn't part of ccss: write `@import` in its place".to_string(),
        Rule::cut_tokens => {
            "`@tokens` isn't part of ccss: write `@constants` in its place".to_string()
        }
        // The option's name is its first pair, an ident: what's between it and the `:` (a
        // comment) isn't written back.
        Rule::cut_option_colon => format!(
            "a `:` after a variant option's name isn't part of ccss: write `{} {{`",
            pair.clone()
                .into_inner()
                .next()
                .map_or("", |name| name.as_str())
        ),
        rule => unreachable!("{rule:?} is no cut form"),
    };
    ParseError::Cut { line, column, what }
}

/// A value's trailing `!important` (`! important`, any case, as CSS has it): the value less it,
/// and whether it was there.
pub fn split_important(value: &str) -> (&str, bool) {
    const IMPORTANT: &[u8] = b"important";
    let bytes = value.as_bytes();
    if bytes.len() >= IMPORTANT.len()
        && bytes[bytes.len() - IMPORTANT.len()..].eq_ignore_ascii_case(IMPORTANT)
    {
        // Those are ASCII, so where they start is a character boundary.
        let rest = value[..value.len() - IMPORTANT.len()].trim_end();
        if let Some(rest) = rest.strip_suffix('!') {
            return (rest.trim_end(), true);
        }
    }
    (value, false)
}

/// A file read by the grammar, its `//` comments checked first ([`checks::comments`]): its pair.
/// Every reading of a file starts here: compiling it, in each mode, and formatting it.
pub(crate) fn parse_file(src: &str) -> Result<pest::iterators::Pair<'_, Rule>, ParseError> {
    checks::comments(src)?;
    CCSSParser::parse(Rule::file, src)
        .map_err(|e| ParseError::grammar(e, src))?
        .next()
        .ok_or(ParseError::UnexpectedEof)
}

#[derive(Debug)]
pub struct CCSSRuleSet<'a> {
    pub selector: &'a str,
    pub nodes: Vec<AstNode<'a>>,
    pub span: Span,
}

impl<'a> CCSSDocument<'a> {
    pub fn parse(src: &'a str) -> Result<CCSSDocument<'a>, ParseError> {
        let document = parse_file(src)?;
        let mut warnings = checks::declarations(&document, src)?;

        let mut imports = Vec::new();
        let mut rulesets = Vec::new();
        let mut keyframes = Vec::new();
        let mut media = Vec::new();
        let mut tokens = Vec::new();
        let mut constants = Vec::new();
        let mut themes = Vec::new();
        let mut css_rules = Vec::new();
        let mut app_layer = Vec::new();

        for item in document.into_inner() {
            if let Some(err) = refused(&item) {
                return Err(err);
            }
            match item.as_rule() {
                Rule::layer_block => {
                    let (line, column) = item.as_span().start_pos().line_col();
                    let mut inner = item.into_inner().skip(1); // the keyword
                    let first = inner.next().unwrap();
                    let (name, body) = match first.as_rule() {
                        Rule::layer_name => (Some(first.as_str()), inner.next().unwrap()),
                        _ => (None, first),
                    };
                    match (name, layers::app_layer()) {
                        (Some(name), Some(app)) if name == app => app_layer.push(opaque_text(body)),
                        _ => {
                            let what = match name {
                                Some(name) => format!("`@layer {name}` isn't the app's layer"),
                                None => "`@layer { … }` names no layer".to_string(),
                            };
                            let what = format!("{what}: {}", layers::owns_the_order());
                            return Err(ParseError::AtRule { line, column, what });
                        }
                    }
                }
                Rule::import_field => {
                    let s = item.as_span();
                    let span = Span { start: s.start(), end: s.end() };
                    // The grammar surfaces only the unquoted path inner pair
                    // (import_path_sq | import_path_dq); the quote characters
                    // and `@import` keyword are silent.
                    let path = item
                        .into_inner()
                        .next()
                        .map(|p| p.as_str())
                        .unwrap_or("");
                    imports.push(ImportStatement { path, span });
                }
                Rule::keyframes_block => {
                    let mut inner = item.into_inner();
                    let kf_name = inner.next().unwrap().as_str();
                    let kf_body = opaque_text(inner.next().unwrap());
                    keyframes.push(KeyframesBlock { name: kf_name, body: kf_body });
                }
                Rule::media_block => {
                    let span = Span { start: item.as_span().start(), end: item.as_span().end() };
                    let mut inner = item.into_inner();
                    let keyword = inner.next().unwrap().as_str();
                    let condition = inner.next().unwrap().as_str();
                    let body = opaque_text(inner.next().unwrap());
                    media.push(MediaBlock { keyword, condition, body, span });
                }
                Rule::tokens_block => {
                    let prop_list = item.into_inner().next().unwrap();
                    let properties = AstBuilder::parse_css_properties(prop_list.into_inner())?;
                    tokens.push(TokensBlock { properties });
                }
                Rule::constants_block => {
                    let s = item.as_span();
                    let span = Span { start: s.start(), end: s.end() };
                    let block = read_theme_block(src, span)?;
                    warnings.extend(checks::theme_warnings(src, &block));
                    let properties = theme_properties(src, &block);
                    let axis = item.into_inner().next().unwrap().as_str();
                    constants.push(ConstantsBlock {
                        axis,
                        properties,
                        span,
                    });
                }
                Rule::theme_block => {
                    let s = item.as_span();
                    let span = Span { start: s.start(), end: s.end() };
                    let block = read_theme_block(src, span)?;
                    warnings.extend(checks::theme_warnings(src, &block));
                    let properties = theme_properties(src, &block);
                    let mut inner = item.into_inner();
                    let axis = inner.next().unwrap().as_str();
                    let variant = inner.next().unwrap().as_str();
                    themes.push(ThemeBlock {
                        axis,
                        variant,
                        properties,
                        span,
                    });
                }
                Rule::record => {
                    let s = item.as_span();
                    let span = Span { start: s.start(), end: s.end() };
                    let mut inner = item.into_inner();
                    let selector = inner
                        .next()
                        .ok_or(ParseError::MissingRuleSelector)?
                        .as_str();
                    let block_items = inner
                        .next()
                        .ok_or(ParseError::MissingRuleBlock)?
                        .into_inner();
                    let nodes = AstBuilder::parse_block(block_items)?;
                    rulesets.push(CCSSRuleSet { selector, nodes, span });
                }
                Rule::css_rule => {
                    let s = item.as_span();
                    let span = Span { start: s.start(), end: s.end() };
                    let mut inner = item.into_inner();
                    let selector = inner
                        .next()
                        .ok_or(ParseError::MissingRuleSelector)?
                        .as_str();
                    let prop_list = inner
                        .next()
                        .ok_or(ParseError::MissingRuleBlock)?;
                    let properties = AstBuilder::parse_css_properties(prop_list.into_inner())?;
                    let rule = CssRule { selector, syntax: None, properties, span };
                    substituted_initial_value(src, &rule)?;
                    unwritable_at_property(src, &rule)?;
                    css_rules.push(rule);
                }
                Rule::property_statement => {
                    let rule = property_statement(item);
                    substituted_initial_value(src, &rule)?;
                    unwritable_at_property(src, &rule)?;
                    css_rules.push(rule);
                }
                Rule::EOI => {}
                _ => {}
            }
        }

        // The theme blocks' warnings were added after the rest: in source order again.
        warnings.sort_by_key(|(span, _)| span.start);
        Ok(CCSSDocument {
            imports,
            rulesets,
            keyframes,
            media,
            tokens,
            constants,
            themes,
            css_rules,
            app_layer,
            warnings,
        })
    }
}

/// The arbitrary substitution functions css-values-5 names as such (`var()`, `attr()`,
/// `inherit()`, `ident()`, `random-item()`), which "are not valid in any other context" than a
/// property's value (css-values-5, Editor's Draft 2026-11-06, Appendix A; for `var()`,
/// css-variables-1 section 3 too), so not in an `@property` rule's descriptor.
const SUBSTITUTION_FUNCTIONS: [&str; 5] = ["var", "attr", "inherit", "ident", "random-item"];

/// An error for an `@property` rule, block or statement, whose initial value holds an arbitrary
/// substitution function ([`SUBSTITUTION_FUNCTIONS`]), at the value: invalid there, and Chrome 155
/// drops the rule for `var()` and `attr()` (a probe, 2026-12-15). What the specification allows is
/// no error, though a browser drops it: so not `env()`, which css-env-1 allows "in any descriptor
/// on any at-rule", nor a length relative to the element's font or container (`1em`) with a type,
/// which the 2026 draft allows (it took out Level 1's "computationally independent"), though Chrome
/// 155 drops both.
fn substituted_initial_value(src: &str, rule: &CssRule<'_>) -> Result<(), ParseError> {
    if !is_at_property(rule.selector) {
        return Ok(());
    }
    let Some(initial) = rule.properties.iter().find(|p| p.key.eq_ignore_ascii_case("initial-value")) else {
        return Ok(());
    };
    // The value outside its strings, lowercased.
    let mut unquoted = String::new();
    let mut quote = None;
    for c in initial.value.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None => unquoted.push(c.to_ascii_lowercase()),
        }
    }
    let named = |at: usize| !unquoted[..at].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    let Some(f) = SUBSTITUTION_FUNCTIONS.iter().find(|f| {
        unquoted.match_indices(&format!("{f}(")).any(|(at, _)| named(at))
    }) else {
        return Ok(());
    };
    // At the value: a block's declaration spans its key too.
    let span = initial.span;
    let at = src.get(span.start..span.end).and_then(|t| t.find(initial.value)).map_or(span.start, |i| span.start + i);
    let (line, column) = diag::line_col(src, at);
    Err(ParseError::AtRule {
        line,
        column,
        what: format!(
            "`{}`'s initial value `{}` holds `{f}()`, which is valid only in a property's value, \
             and browsers drop an `@property` rule whose initial value holds it: write the value itself",
            rule.selector.trim()[9..].trim(),
            initial.value
        ),
    })
}

/// An error for an `@property` rule that registers something but that browsers drop and production
/// can't write: Chrome 155 and Lightning CSS, which writes production, read Level 1
/// (css-properties-values-api-1, Working Draft 2024-03-26). The check is Lightning CSS's own
/// (`SyntaxString`), on what ccss writes ([`CssRule::missing_descriptors`] added), and the error
/// says why: a type with no initial value, or an empty one; `env()` with a type, though the 2026
/// draft allows both; a value that isn't of its type; a syntax that isn't one; `inherits` other
/// than `true` or `false`. Without it, production would fail on such a rule with Lightning CSS's
/// "Invalid @ rule body".
fn unwritable_at_property(src: &str, rule: &CssRule<'_>) -> Result<(), ParseError> {
    use lightningcss::values::syntax::SyntaxString;
    if !is_at_property(rule.selector) || rule.registers_nothing() {
        return Ok(());
    }
    let last = |key: &str| rule.properties.iter().rev().find(|p| p.key.eq_ignore_ascii_case(key));
    let head = rule.selector.trim();
    let name = head[9..].trim();
    let error = |at: usize, what: String| {
        let (line, column) = diag::line_col(src, at);
        Err(ParseError::AtRule { line, column, what })
    };
    let at_value = |p: &Property<'_>| {
        src.get(p.span.start..p.span.end).and_then(|t| t.find(p.value)).map_or(p.span.start, |i| p.span.start + i)
    };
    if let Some(inherits) = last("inherits")
        && !["true", "false"].iter().any(|v| inherits.value.trim().eq_ignore_ascii_case(v))
    {
        return error(at_value(inherits), format!("`{name}`'s `inherits` is `{}`; it's `true` or `false`", inherits.value.trim()));
    }
    if let Some(syntax) = last("syntax")
        && rule.syntax.is_none()
    {
        let v = syntax.value.trim();
        if !(v.len() >= 2 && (v.starts_with('"') && v.ends_with('"') || v.starts_with('\'') && v.ends_with('\''))) {
            return error(at_value(syntax), format!("`{name}`'s `syntax` is `{v}`; it's a string (`\"<length>\"`)"));
        }
    }
    let syntax = rule.registered_syntax().unwrap_or("*");
    let Ok(parsed) = SyntaxString::parse_string(syntax) else {
        let at = last("syntax").map_or(rule.span.start, at_value);
        return error(
            at,
            format!(
                "`{name}`'s syntax `{syntax}` isn't one browsers read: a type (`<length>`, `<color>`), \
                 one with `+` or `#`, several joined with `|`, or `*`"
            ),
        );
    };
    let universal = matches!(parsed, SyntaxString::Universal);
    let Some(initial) = last("initial-value") else {
        if universal {
            return Ok(());
        }
        let hint = match rule.syntax {
            Some(ty) => format!("`{head} {ty}: <value>;`"),
            None => "`initial-value: <value>;`".to_string(),
        };
        return error(
            rule.span.start,
            format!(
                "`{name}` has a type and no initial value: valid in the 2026 draft, but browsers \
                 read Level 1, which needs one for any type but `*`, and production can't write \
                 it; give it one ({hint})"
            ),
        );
    };
    let value = initial.value.trim();
    if universal && value.is_empty() || parsed.parse_value_from_string(value).is_ok() {
        return Ok(());
    }
    let at = at_value(initial);
    if value.is_empty() {
        return error(
            at,
            format!("`{name}`'s initial value is empty, which isn't a `{syntax}`, so browsers drop the rule; give it one"),
        );
    }
    if universal {
        return error(at, format!("`{name}`'s initial value `{value}` isn't a value browsers read; write one"));
    }
    if value.to_ascii_lowercase().contains("env(") {
        return error(
            at,
            format!(
                "`{name}`'s initial value `{value}` holds `env()`: valid in the 2026 draft, but \
                 with a type browsers drop the rule, and production can't write it; write the \
                 value itself, or leave the type out"
            ),
        );
    }
    error(
        at,
        format!("`{name}`'s initial value `{value}` isn't a `{syntax}`, so browsers drop the rule; write one"),
    )
}

/// An `@property` statement as the block it stands for. The draft gives a statement's property
/// the type `*` when it names none and inherits it; the block form browsers read needs `syntax`
/// and `inherits` written. So `@property --x <length>: 0px;` is `@property --x { syntax:
/// "<length>"; inherits: true; initial-value: 0px; }`, `@property --x: 0px;` the same with
/// `syntax: "*"` (`@property --x: ;`, with `initial-value: ;`, an empty one), and `@property --x;`
/// is `@property --x {}`, with no descriptors ([`CssRule::is_bare_property`]). A type with no
/// initial value, or an empty one, is refused ([`refused`]), unless the type is `type(*)`.
fn property_statement(pair: pest::iterators::Pair<'_, Rule>) -> CssRule<'_> {
    let whole = pair.as_span();
    let span = Span { start: whole.start(), end: whole.end() };
    let (mut name_end, mut ty, mut value) = (whole.start(), None, None);
    for p in pair.into_inner() {
        match p.as_rule() {
            Rule::property_name => name_end = p.as_span().end(),
            Rule::property_type => ty = Some(p.as_str()),
            Rule::property_initial => {
                let at = p.as_span().end();
                value = Some(p.into_inner().next().map_or(("", Span { start: at, end: at }), |v| {
                    let s = v.as_span();
                    (v.as_str().trim(), Span { start: s.start(), end: s.end() })
                }));
            }
            _ => {}
        }
    }
    let syntax = ty.or(value.map(|_| "*"));
    let mut properties = Vec::new();
    if syntax.is_some() {
        properties.push(Property { key: "inherits", value: "true", important: false, span });
    }
    if let Some((value, at)) = value {
        properties.push(Property { key: "initial-value", value, important: false, span: at });
    }
    // The keyword and the name, as written: `@property --x`.
    let selector = &whole.get_input()[whole.start()..name_end];
    CssRule { selector, syntax, properties, span }
}

#[cfg(test)]
mod parse_tests {
    use super::*;

    /// An `@property` rule with no descriptors is read as one ([`CssRule::is_bare_property`]),
    /// for the build to write in dev and leave out of production; one with descriptors isn't, nor
    /// is any other rule with none.
    #[test]
    fn an_at_property_with_no_descriptors_is_read_as_bare() {
        let src = "@property --bare {}\n@PROPERTY --list, --of {\n  /* none */\n}\n\
                   @property --typed { syntax: '<length>'; inherits: false; initial-value: 0px; }\n\
                   .empty-rule-kept > a {}\n";
        let doc = CCSSDocument::parse(src).unwrap();
        let read: Vec<(&str, bool)> =
            doc.css_rules.iter().map(|r| (r.selector.trim(), r.is_bare_property())).collect();
        assert_eq!(
            read,
            [
                ("@property --bare", true),
                ("@PROPERTY --list, --of", true),
                ("@property --typed", false),
                (".empty-rule-kept > a", false)
            ]
        );
    }

    /// What registers something but browsers drop and production can't write is refused, saying
    /// why, at the value where there is one: Lightning CSS's own check of what ccss writes.
    #[test]
    fn an_at_property_rule_browsers_drop_is_refused_saying_why() {
        let refused = [
            ("@property --x <length>;", 1, "`--x` has a type and no initial value: valid in the 2026 draft, but browsers read Level 1, which needs one for any type but `*`, and production can't write it; give it one (`@property --x <length>: <value>;`)"),
            ("@property --x { syntax: '<length>'; inherits: true; }", 1, "give it one (`initial-value: <value>;`)"),
            ("@property --x { syntax: '<length>'; }", 1, "has a type and no initial value"),
            ("@property --x <length>: ;", 25, "`--x`'s initial value is empty, which isn't a `<length>`, so browsers drop the rule; give it one"),
            ("@property --x <length>: env(safe-area-inset-top, 1px);", 25, "`--x`'s initial value `env(safe-area-inset-top, 1px)` holds `env()`: valid in the 2026 draft, but with a type browsers drop the rule, and production can't write it; write the value itself, or leave the type out"),
            ("@property --x <length>: red;", 25, "`--x`'s initial value `red` isn't a `<length>`, so browsers drop the rule; write one"),
            ("@property --x type(<length> | auto): none;", 38, "isn't a `<length> | auto`"),
            ("@property --x { syntax: '<lenght>'; inherits: true; initial-value: 0; }", 25, "`--x`'s syntax `<lenght>` isn't one browsers read"),
            ("@property --x { syntax: <length>; inherits: true; initial-value: 0px; }", 25, "`--x`'s `syntax` is `<length>`; it's a string"),
            ("@property --x { syntax: '*'; inherits: yes; }", 40, "`--x`'s `inherits` is `yes`; it's `true` or `false`"),
        ];
        for (src, column, said) in refused {
            let err = CCSSDocument::parse(&format!(".a {{ color: red; }}\n{src}\n")).unwrap_err();
            let ParseError::AtRule { line, column: at, what } = &err else { panic!("{src}: {err:?}") };
            assert_eq!((*line, *at), (2, column), "{src}: {what}");
            assert!(what.contains(said), "{src}: {what}");
        }
        let kept = [
            "@property --x <length>: 1em;",
            "@property --x <length>: 0;",
            "@property --x <length>+: 1px 2px;",
            "@property --x type(<length> | auto): auto;",
            "@property --x <color>: currentcolor;",
            "@property --x <image>: linear-gradient(red, blue);",
            "@property --x <transform-function>: rotate(1turn);",
            "@property --x <custom-ident>: foo;",
            "@property --x: env(safe-area-inset-top);",
            "@property --x: ;",
            "@property --x { syntax: \"<length>\"; inherits: FALSE; initial-value: 0px; }",
            "@property --x { initial-value: 1px; }",
            "@property --x { inherits: false; }",
        ];
        for src in kept {
            CCSSDocument::parse(&format!("{src}\n")).unwrap_or_else(|e| panic!("{src}: {e}"));
        }
    }

    /// A block that leaves out `syntax` or `inherits` is written with the draft's default for it;
    /// a statement with a type or a value has both, a bare rule none, and an ordinary rule isn't
    /// `@property`.
    #[test]
    fn an_at_property_rule_is_written_with_the_defaults_of_what_it_leaves_out() {
        let cases: [(&str, &[(&str, &str)]); 7] = [
            ("@property --a { inherits: false; }", &[("syntax", "\"*\"")]),
            ("@property --a { syntax: '<length>'; initial-value: 1px; }", &[("inherits", "true")]),
            ("@property --a { initial-value: 1px; }", &[("syntax", "\"*\""), ("inherits", "true")]),
            ("@property --a { SYNTAX: '*'; INHERITS: false; }", &[]),
            ("@property --a <length>: 1px;", &[]),
            ("@property --a {}", &[]),
            (".a > b { color: red; }", &[]),
        ];
        for (src, missing) in cases {
            let text = format!("{src}\n");
            let doc = CCSSDocument::parse(&text).unwrap_or_else(|e| panic!("{src}: {e}"));
            assert_eq!(doc.css_rules[0].missing_descriptors(), missing, "{src}");
        }
    }

    /// Registering nothing, under Level 1 and the 2026 draft alike: no initial value, and a
    /// `syntax` of `*` and an `inherits` of `true`, each optional, as written in either form.
    #[test]
    fn an_at_property_that_registers_nothing_is_told_from_one_that_registers() {
        let cases = [
            ("@property --a;", true),
            ("@property --a {}", true),
            ("@property --a type(*);", true),
            ("@property --a type( * );", true),
            ("@property --a { syntax: \"*\"; inherits: true; }", true),
            ("@property --a { SYNTAX: ' * '; Inherits: TRUE; }", true),
            ("@property --a { inherits: true; }", true),
            ("@property --a { syntax: '*'; }", true),
            ("@property --a, --b { syntax: '*'; inherits: true; }", true),
            ("@property --a { syntax: '<length>'; syntax: '*'; inherits: true; }", true),
            ("@property --a: 1px;", false),
            ("@property --a: ;", false),
            ("@property --a <length>: 0px;", false),
            ("@property --a { syntax: '*'; inherits: false; }", false),
            ("@property --a { inherits: false; }", false),
            ("@property --a { syntax: '*'; inherits: true; initial-value: 1px; }", false),
            ("@property --a { syntax: '*'; syntax: '<length>'; inherits: true; initial-value: 0px; }", false),
            ("@property --a { syntax: '*'; inherits: true !important; }", false),
            ("@property --a { syntax: '*'; inherits: true; color: red; }", false),
            (".a > b {}", false),
        ];
        for (src, nothing) in cases {
            let text = format!("{src}\n");
            let doc = CCSSDocument::parse(&text).unwrap_or_else(|e| panic!("{src}: {e}"));
            assert_eq!(doc.css_rules[0].registers_nothing(), nothing, "{src}");
        }
    }

    /// Each statement form is read as the block it stands for: a type (`*` with none) and
    /// `inherits: true` when it has a type or an initial value, the value as written, an empty
    /// one too; with neither, no descriptors.
    #[test]
    fn an_at_property_statement_is_read_as_its_block() {
        let src = "@property --bare;\n@property   --spaced  ;\n@property --len <length>: 4px;\n\
                   @property --any: red;\n@property --empty: ;\n@property --many <length>#: 1px, 2px;\n\
                   @Property --list type(<length> | auto): auto;\n@property /* why */ --noted: 1;\n\
                   @property/* glued */--c;\n@property --u type( * );\n";
        let doc = CCSSDocument::parse(src).unwrap();
        type Read<'a> = (&'a str, Option<String>, Vec<(&'a str, &'a str)>);
        let read: Vec<Read> = doc
            .css_rules
            .iter()
            .map(|r| {
                (r.selector, r.syntax_descriptor(), r.properties.iter().map(|p| (p.key, p.value)).collect())
            })
            .collect();
        let block = |v: &'static str| vec![("inherits", "true"), ("initial-value", v)];
        assert_eq!(
            read,
            [
                ("@property --bare", None, vec![]),
                ("@property   --spaced", None, vec![]),
                ("@property --len", Some("\"<length>\"".into()), block("4px")),
                ("@property --any", Some("\"*\"".into()), block("red")),
                ("@property --empty", Some("\"*\"".into()), block("")),
                ("@property --many", Some("\"<length>#\"".into()), block("1px, 2px")),
                ("@Property --list", Some("\"<length> | auto\"".into()), block("auto")),
                ("@property /* why */ --noted", Some("\"*\"".into()), block("1")),
                ("@property/* glued */--c", None, vec![]),
                ("@property --u", Some("\"*\"".into()), vec![("inherits", "true")]),
            ]
        );
        let bare: Vec<bool> = doc.css_rules.iter().map(CssRule::is_bare_property).collect();
        assert_eq!(bare, [true, true, false, false, false, false, false, false, true, false]);
    }

    /// What isn't an `@property` statement is refused where it's written, saying what to write:
    /// two names; a type not in `<…>` or `type(…)`. `@property--glued;` is another at-keyword.
    #[test]
    fn what_isnt_an_at_property_statement_is_refused() {
        let cases = [
            ("@property --a, --b;", "`@property --a, --b;` isn't an `@property` statement: one name, then a type (`<length>`, `type(<length> | auto)`) and an initial value after `:`, each optional (`@property --x <length>: 0px;`); for several names, a block (`@property --a, --b {}`)"),
            ("@property --x auto: auto;", "isn't an `@property` statement"),
            ("@property --x: 1px !important;", "isn't an `@property` statement"),
            ("@property--glued;", "a `@property--glued` statement isn't part of ccss"),
        ];
        for (src, said) in cases {
            let err = CCSSDocument::parse(&format!(".a {{ color: red; }}\n{src}\n")).unwrap_err();
            let ParseError::AtRule { line, column, what } = &err else { panic!("{src}: {err:?}") };
            assert_eq!((*line, *column), (2, 1), "{src}");
            assert!(what.contains(said), "{src}: {what}");
        }
    }

    #[test]
    fn an_at_property_initial_value_holding_a_substitution_function_is_refused_at_the_value() {
        // Invalid outside a property's value (css-values-5, Appendix A), in both forms; Chrome 155
        // drops the rule for `var()` and `attr()` (a probe, 2026-12-15).
        let refused = [
            ("@property --x <length>: var(--base);", 25, "`--x`'s initial value `var(--base)` holds `var()`, which is valid only in a property's value, and browsers drop an `@property` rule whose initial value holds it: write the value itself"),
            ("@property --x: a var(--b) c;", 16, "holds `var()`"),
            ("@property --x: attr(data-x);", 16, "holds `attr()`"),
            ("@property --x: calc(1px + inherit(--y));", 16, "holds `inherit()`"),
            ("@property --x: ident(a b);", 16, "holds `ident()`"),
            ("@property --x: random-item(--k, a, b);", 16, "holds `random-item()`"),
            ("@property --x { syntax: '<length>'; inherits: false; initial-value: var(--base); }", 69, "holds `var()`"),
            ("@property --x { syntax: '*'; inherits: false; initial-value: VAR(--b); }", 62, "holds `var()`"),
        ];
        for (src, column, said) in refused {
            let err = CCSSDocument::parse(&format!(".a {{ color: red; }}\n{src}\n")).unwrap_err();
            let ParseError::AtRule { line, column: at, what } = &err else { panic!("{src}: {err:?}") };
            assert_eq!((*line, *at), (2, column), "{src}: {what}");
            assert!(what.contains(said), "{src}: {what}");
        }
        // Valid, so no error, though Chrome 155 drops a typed one with a font- or
        // container-relative length: `env()`, which css-env-1 allows in any descriptor (with a
        // type, it's refused for another reason: `unwritable_at_property`); lengths of any unit,
        // which the 2026 draft allows with a type; a function whose name ends in one of theirs; one
        // in a string.
        let kept = [
            "@property --x: env(safe-area-inset-top);",
            "@property --x <length>: 1em;",
            "@property --x <length>: calc(1px + 1.5rem);",
            "@property --x <length>+: 1px 2lh;",
            "@property --x type(<length> | auto): 2cqw;",
            "@property --x { syntax: \"<length>\"; inherits: false; initial-value: 1em; }",
            "@property --x <length>: 10vw;",
            "@property --x <color>: currentcolor;",
            "@property --x: my-var(--b);",
            "@property --x: \"var(--b)\";",
            "@property --x { syntax: '*'; inherits: false; initial-value: calc(1em + 1px); }",
            "@property --x { syntax: '<length>'; inherits: false; initial-value: 4px; }",
            ".a { width: var(--x, 1em); }",
        ];
        for src in kept {
            CCSSDocument::parse(&format!("{src}\n")).unwrap_or_else(|e| panic!("{src}: {e}"));
        }
    }

    #[test]
    fn parses_axis_scoped_constants_block() {
        // `@constants[axis]` is a constants block, not a theme block named `constants`.
        let doc = CCSSDocument::parse("@constants[palette] { --b: red; }\n").unwrap();
        assert_eq!(doc.constants.len(), 1);
        assert!(doc.themes.is_empty(), "axis-scoped constants must not parse as theme blocks");
        assert_eq!(doc.constants[0].axis, "palette");
    }

    #[test]
    fn bare_constants_parse_as_tokens_blocks() {
        let doc = CCSSDocument::parse("@constants { --b: 2; }\n").unwrap();
        assert_eq!(doc.tokens.len(), 1);
        assert!(doc.constants.is_empty());
    }

    /// A form ccss doesn't have is an error where it's written, saying what to write instead.
    fn cut(src: &str) -> (usize, usize, String) {
        match CCSSDocument::parse(src) {
            Err(ParseError::Cut { line, column, what }) => (line, column, what),
            other => panic!("{src:?}: {other:?}"),
        }
    }

    #[test]
    fn name_and_input_are_cut() {
        assert_eq!(
            cut(".button { color: red; }\n@name Button\n"),
            (
                2,
                1,
                "`@name` isn't part of ccss: remove it (a module's exports are named for its \
                 classes)"
                    .to_string()
            )
        );
        assert_eq!(
            cut("@input IButtonProps\n.button { color: red; }\n"),
            (
                1,
                1,
                "`@input` isn't part of ccss: remove it (a resolver's props are typed from its \
                 `@variants`)"
                    .to_string()
            )
        );
        // An axis may begin with either word.
        let doc =
            CCSSDocument::parse("@inputs[dark] { --a: 1; }\n@named[x] { --b: 2; }\n").unwrap();
        assert_eq!(
            doc.themes.iter().map(|t| t.axis).collect::<Vec<_>>(),
            ["inputs", "named"]
        );
    }

    #[test]
    fn use_is_cut() {
        let what = "`@use` isn't part of ccss: write `@import` in its place".to_string();
        assert_eq!(
            cut("@import 'a.ccss';\n@use \"./b.ccss\"\n.x { color: red; }\n"),
            (2, 1, what)
        );
        // `@user[dark]` is a theme block.
        let doc = CCSSDocument::parse("@user[dark] { --a: 1; }\n").unwrap();
        assert_eq!(doc.themes[0].axis, "user");
    }

    #[test]
    fn tokens_is_cut() {
        let what = "`@tokens` isn't part of ccss: write `@constants` in its place";
        // Bare, and an axis's.
        assert_eq!(cut("@tokens { --a: 1; }\n"), (1, 1, what.to_string()));
        assert_eq!(
            cut(".x { color: red; }\n\n  @tokens[spacing] {\n  --gap: 4px;\n}\n"),
            (3, 3, what.to_string())
        );
        // `@tokens-scale[dense]` is a theme block.
        let doc = CCSSDocument::parse("@tokens-scale[dense] { --a: 1; }\n").unwrap();
        assert_eq!(doc.themes[0].axis, "tokens-scale");
    }

    #[test]
    fn an_option_colon_is_cut() {
        // Nested in a component's `@variants`, and in a nested rule's.
        let src = r#".chip {
  @variants {
    tone {
      calm { color: gray; }
      purple : { color: purple; }
    }
  }
}
"#;
        let what = "a `:` after a variant option's name isn't part of ccss: write `purple {`";
        assert_eq!(cut(src), (5, 7, what.to_string()));
        let src = r#".chip {
  .icon {
    @variants {
      size {
        sm: { width: 1rem; }
      }
    }
  }
}
"#;
        let what = "a `:` after a variant option's name isn't part of ccss: write `sm {`";
        assert_eq!(cut(src), (5, 9, what.to_string()));
        // A comment before the colon isn't part of the name.
        let src = ".chip {\n  @variants {\n    tone {\n      purple /* x */ : { color: purple; }\n    }\n  }\n}\n";
        let what = "a `:` after a variant option's name isn't part of ccss: write `purple {`";
        assert_eq!(cut(src), (4, 7, what.to_string()));
    }

    #[test]
    fn the_app_layers_blocks_are_kept_as_written_in_source_order() {
        let src = "@layer base {\n  html { margin: 0; }\n}\n.a { color: red; }\n\
                   @layer base { .b { color: blue; } }\n";
        let doc = CCSSDocument::parse(src).unwrap();
        assert_eq!(
            doc.app_layer,
            ["{\n  html { margin: 0; }\n}", "{ .b { color: blue; } }"]
        );
        assert_eq!(doc.css_rules.len() + doc.rulesets.len(), 1);
        // `@layers[…]`, `@layer[…]` and `@scope[…]` are theme blocks, a space before the `[` or
        // not, here as in ccss-theme.
        for src in [
            "@layers[dense]",
            "@layer[dense]",
            "@scope[dense]",
            "@layer [dense]",
            "@scope [dense]",
        ] {
            let axis = src[1..].split(['[', ' ']).next().unwrap();
            let src = format!("{src} {{ --a: 1; }}\n");
            let doc = CCSSDocument::parse(&src).unwrap_or_else(|e| panic!("{src}: {e}"));
            assert_eq!(doc.themes[0].axis, axis);
            assert_eq!(ccss_theme::Sheet::parse(&src).unwrap().blocks[0].axis, axis);
        }
    }

    /// A brace in a string or a comment doesn't end a `@layer`, `@media` or `@keyframes` body, and
    /// ccss's `//` comments are left out of it; one inside brackets is text.
    #[test]
    fn an_at_rule_body_is_lexed_and_keeps_no_line_comments() {
        let src = "@layer base {\n  html { margin: 0; }\n  // note } {\n  body { color: red; }\n  \
                   .q::before { content: \"}\"; }\n  /* a } in a comment */\n  \
                   .w { background: url(//host/a.png); }\n}\n\
                   @media (min-width: 1px) { .a { margin: 0; } // n\n}\n\
                   @keyframes k { from { opacity: 0; } // n\n to { opacity: 1; } }\n";
        let doc = CCSSDocument::parse(src).unwrap();
        assert_eq!(
            doc.app_layer,
            [
                "{\n  html { margin: 0; }\n  \n  body { color: red; }\n  .q::before { content: \"}\"; }\n  \
              /* a } in a comment */\n  .w { background: url(//host/a.png); }\n}"
            ]
        );
        assert_eq!(doc.media[0].body, "{ .a { margin: 0; } \n}");
        assert_eq!(
            doc.keyframes[0].body,
            "{ from { opacity: 0; } \n to { opacity: 1; } }"
        );
        // With no `//` comment, the body is the source's own text.
        let doc = CCSSDocument::parse("@media (x) { .a { margin: 0; } }").unwrap();
        assert!(matches!(doc.media[0].body, std::borrow::Cow::Borrowed(_)));
    }

    /// The app's layer here is `base`: tests don't set `--app-layer` (the CLI's tests do).
    #[test]
    fn a_layer_ccss_doesnt_write_is_an_error() {
        let at = |src: &str| match CCSSDocument::parse(src) {
            Err(ParseError::AtRule { line, column, what }) => (line, column, what),
            other => panic!("{src:?}: {other:?}"),
        };
        let owns = "ccss owns the layer order, and a .ccss file writes only into the app's layer, \
                    `base`, from a top-level `@layer base { … }`";
        assert_eq!(
            at(".a { color: red; }\n@layer theme { .b { color: blue; } }\n"),
            (
                2,
                1,
                format!("`@layer theme` isn't the app's layer: {owns}")
            )
        );
        assert_eq!(
            at("@layer base.reset { .b { color: blue; } }\n"),
            (
                1,
                1,
                format!("`@layer base.reset` isn't the app's layer: {owns}")
            )
        );
        assert_eq!(
            at("@layer { .b { color: blue; } }\n"),
            (1, 1, format!("`@layer {{ … }}` names no layer: {owns}"))
        );
        assert_eq!(
            at(".a { color: red; }\n\n@layer base, theme;\n"),
            (
                3,
                1,
                format!("a `@layer` statement isn't part of ccss: {owns}")
            )
        );
        // Inside a rule: the block form is the lowering's error, the statement form isn't CSS a
        // rule's block can hold (a parse error).
        let nested =
            CCSSDocument::parse(".a {\n  color: red;\n  @layer base { color: blue; }\n}\n");
        let errors = lower::lower(nested.unwrap()).err().unwrap();
        assert_eq!(
            errors[0].message,
            format!("`@layer` inside a rule isn't part of ccss: {owns}")
        );
        assert!(CCSSDocument::parse(".a {\n  @layer base;\n  color: red;\n}\n").is_err());
    }

    #[test]
    fn an_at_rule_statement_is_an_error_where_it_is_written() {
        // `css_rule`'s selector reads past `;`: unrefused, `@property --a, --b;` would take the
        // next rule's selector into its own.
        let at = |src: &str| match CCSSDocument::parse(src) {
            Err(ParseError::AtRule { line, column, what }) => (line, column, what),
            other => panic!("{src}: {other:?}"),
        };
        let (line, column, what) = at(".a { color: red; }\n@property --a, --b;\n.next { color: blue; }\n");
        assert_eq!((line, column), (2, 1));
        assert!(what.starts_with("`@property --a, --b;` isn't an `@property` statement"), "{what}");
        // The statement ccss reads is a rule of its own, and the next one parses.
        let doc = CCSSDocument::parse(".a { color: red; }\n@property --s;\n.next { color: blue; }\n").unwrap();
        assert_eq!((doc.css_rules.len(), doc.rulesets.len()), (1, 2));
        assert_eq!(at("@charset \"utf-8\";\n.a { color: red; }\n"), (1, 1, "a `@charset` statement isn't part of ccss".to_string()));
        let doc = CCSSDocument::parse("@property --s {}\n.next { color: blue; }\n").unwrap();
        assert_eq!(doc.rulesets.len(), 1, "the block form is a rule of its own, and the next one parses");
    }

    #[test]
    fn scope_is_an_error() {
        // Each form CSS has: a start and an end, an end alone, neither.
        for scope in ["@scope (.card) to (.slot)", "@scope to (.slot)", "@scope"] {
            let src = format!(".a {{ color: red; }}\n{scope} {{\n  .t {{ color: red; }}\n}}\n");
            match CCSSDocument::parse(&src) {
                Err(ParseError::AtRule { line, column, what }) => {
                    assert_eq!(
                        (line, column, what.as_str()),
                        (2, 1, "`@scope` isn't supported yet")
                    )
                }
                other => panic!("{src}: {other:?}"),
            }
        }
        let nested = CCSSDocument::parse(".a {\n  @scope (.x) { color: blue; }\n}\n").unwrap();
        let errors = lower::lower(nested).err().unwrap();
        assert_eq!(errors[0].message, "`@scope` isn't supported yet");
    }

    #[test]
    fn theme_blocks_are_read_with_ccss_theme() {
        // What the grammar's own property rule didn't read: a `;` in brackets or a string, a
        // last property without its `;`, a `//` comment with a quote in it, `url(//…)` (in a
        // one-line block too, where a `//` read as a comment would take the block's `}`); and a
        // `/` that starts no comment, alone in a block and in brackets.
        let src = "@palette[dark] {\n  // don't: a comment\n  --img: url(data:image/png;base64,AA==);\n  --s: \"a;}\";\n  --cdn: url(//host/a.png);\n  --mix: color-mix(in oklab, var(--fg) 72%, transparent);\n  --ratio: 16 / 9;\n  --half: calc(4px / 2);\n  --hot: red ! IMPORTANT;\n  --last: 1px }\n@palette[light] { --cdn: url(//host/b.png) }\n.after { color: red; }\n";
        let doc = CCSSDocument::parse(src).unwrap();
        assert_eq!(doc.rulesets.len(), 1, "the component after the block still parses");
        let props: Vec<(&str, &str, bool)> =
            doc.themes[0].properties.iter().map(|p| (p.key, p.value, p.important)).collect();
        assert_eq!(
            props,
            [
                ("--img", "url(data:image/png;base64,AA==)", false),
                ("--s", "\"a;}\"", false),
                ("--cdn", "url(//host/a.png)", false),
                ("--mix", "color-mix(in oklab, var(--fg) 72%, transparent)", false),
                ("--ratio", "16 / 9", false),
                ("--half", "calc(4px / 2)", false),
                ("--hot", "red", true),
                ("--last", "1px", false),
            ]
        );
        let light: Vec<(&str, &str)> = doc.themes[1]
            .properties
            .iter()
            .map(|p| (p.key, p.value))
            .collect();
        assert_eq!(light, [("--cdn", "url(//host/b.png)")]);
        // Keys and values borrow from the source where they're written (the LSP's spans).
        let last = doc.themes[0].properties.last().unwrap();
        assert_eq!(&src[last.span.start..last.span.end], "--last: 1px");
        assert_eq!(last.key.as_ptr(), src[src.find("--last").unwrap()..].as_ptr());
    }

    #[test]
    fn a_theme_block_ccss_theme_does_not_read_is_an_error() {
        let err = CCSSDocument::parse("@palette[dark] {\n  --a: 1;\n  color: red;\n}\n").unwrap_err();
        assert!(
            matches!(err, ParseError::ThemeBlock { line: 3, column: 3, wanted: "a custom property (`--name: value;`)" }),
            "{err:?}"
        );
        // ccss-theme says what's wrong inside a block, not the grammar.
        let err = CCSSDocument::parse("@constants[spacing] { --a: rgb(1, 2 }\n").unwrap_err();
        assert!(matches!(err, ParseError::ThemeBlock { line: 1, column: 37, wanted: "`)`" }), "{err:?}");
        let err = CCSSDocument::parse("@palette[dark] { --a: \"open; }\n.x { }\n").unwrap_err();
        assert!(matches!(err, ParseError::ThemeBlock { wanted: "the string's closing quote", .. }), "{err:?}");
        let err = CCSSDocument::parse("@palette[dark] { --a: 1 /* open }\n").unwrap_err();
        assert!(matches!(err, ParseError::ThemeBlock { wanted: "the comment's end (`*/`)", .. }), "{err:?}");
    }

    #[test]
    fn split_important_reads_it_as_css_does() {
        assert_eq!(split_important("red !important"), ("red", true));
        assert_eq!(split_important("red!important"), ("red", true));
        assert_eq!(split_important("red ! Important"), ("red", true));
        assert_eq!(split_important("unimportant"), ("unimportant", false));
        assert_eq!(split_important("\"!important\""), ("\"!important\"", false));
        assert_eq!(split_important("→important"), ("→important", false));
    }

    #[test]
    fn variant_theme_block_still_parses_as_theme() {
        let doc = CCSSDocument::parse("@palette[dark] { --c: #000; }\n").unwrap();
        assert_eq!(doc.themes.len(), 1);
        assert!(doc.constants.is_empty());
        assert_eq!(doc.themes[0].axis, "palette");
        assert_eq!(doc.themes[0].variant, "dark");
    }
}
