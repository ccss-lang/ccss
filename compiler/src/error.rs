use crate::Rule;
use pest::Parser as _;
use pest::error::Error as PestError;

#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    // ────────────────────────────────
    // Rule Parsing
    // ────────────────────────────────
    #[error("Missing rule selector")]
    MissingRuleSelector,

    #[error("Missing rule definition block")]
    MissingRuleBlock,

    // ────────────────────────────────
    // Property Parsing
    // ────────────────────────────────
    #[error("Missing property key")]
    MissingPropertyKey,

    #[error("Missing property value")]
    MissingPropertyValue,

    // ────────────────────────────────
    // Pseudo Block
    // ────────────────────────────────
    #[error("Missing pseudo selector")]
    MissingPseudoSelector,

    #[error("Malformed pseudo block")]
    MalformedPseudoBlock,

    // ────────────────────────────────
    // Variant Definitions
    // ────────────────────────────────
    #[error("Missing variant name")]
    MissingVariantName,

    #[error("Missing variant option name")]
    MissingVariantOptionName,

    #[error("Missing variant option block")]
    MissingVariantOptionBlock,

    #[error("Invalid variant definition")]
    InvalidVariantDefinition,

    // ────────────────────────────────
    // Compound Variants
    // ────────────────────────────────
    #[error("Missing compound variant selector(s)")]
    MissingCompoundSelectors,

    #[error("Missing compound variant block")]
    MissingCompoundBlock,

    // ────────────────────────────────
    // Generic or Unhandled
    // ────────────────────────────────
    #[error("Unexpected rule: {0:?}")]
    UnexpectedRule(Rule),

    #[error("Unexpected end of input")]
    UnexpectedEof,

    #[error("Custom parse error: {0}")]
    Custom(String),

    /// A form ccss doesn't have, where it's written: `what` says what it is and what to write
    /// instead. Its place is [`ParseError::place`]'s, not in its text.
    #[error("{what}")]
    Cut {
        line: usize,
        column: usize,
        what: String,
    },

    /// An at-rule ccss doesn't take where it's written (a `@layer` that isn't the app's layer's
    /// block, `@scope`): `what` says why, and what to write instead.
    #[error("{what}")]
    AtRule {
        line: usize,
        column: usize,
        what: String,
    },

    /// What the grammar didn't read, said in words ([`ParseError::grammar`]); its place is
    /// [`ParseError::place`]'s.
    #[error("{message}")]
    Grammar {
        line: usize,
        column: usize,
        message: String,
    },

    /// A declaration whose `;` is missing, read into the value of the one before it
    /// ([`crate::checks`]), said at its name.
    #[error("{}: declarations are separated by `;`", crate::diag::semicolon_missing_before(.name))]
    MissingSemicolon {
        line: usize,
        column: usize,
        name: String,
    },

    /// A declaration whose `;` is missing before a nested rule, read as part of the rule's
    /// selector ([`crate::checks`]), said at its name.
    #[error(
        "a `;` is missing at the end of this `{name}` declaration: without it, the declaration is \
         read as part of the selector of the rule after it"
    )]
    MissingSemicolonBeforeRule {
        line: usize,
        column: usize,
        name: String,
    },

    /// A bracket in a declaration's value that isn't closed where the declaration ends
    /// ([`crate::checks::open_bracket`]), said at the bracket.
    #[error(
        "this `{bracket}` isn't closed by the end of its declaration{}",
        if *.url { ": a URL that holds a `;` goes in quotes" } else { "" }
    )]
    UnclosedBracket {
        line: usize,
        column: usize,
        bracket: char,
        url: bool,
    },

    /// A bracket in a declaration's value that closes none ([`crate::checks::extra_bracket`]), said
    /// at the bracket.
    #[error("this `{bracket}` closes nothing: remove it, or open it before")]
    ExtraBracket { line: usize, column: usize, bracket: char },

    /// A `{ … }` after a `<name>:` (`--a: { b: c }`, `font: { family: x }`), said at the name.
    #[error(
        "a `:` can't come before a `{{`: a selector doesn't end in one, and a declaration's value \
         isn't a `{{ … }}` block"
    )]
    BlockAfterColon { line: usize, column: usize },

    /// A `//` comment where one can't start ([`crate::checks::comments`]): in a declaration, a
    /// selector, an at-rule's condition or a list. Said at the `//`.
    #[error(
        "a `//` comment can start only after a `;`, `{{` or `}}`, on that line or a later one: a \
         declaration's goes after its `;`"
    )]
    MisplacedLineComment { line: usize, column: usize },

    /// As [`ParseError::MisplacedLineComment`], with the `//` straight after a `:`: a URL's
    /// (`https://…`), or a comment between a declaration's `:` and its value.
    #[error(
        "a `//` after a `:` starts a comment, and a `//` comment can start only after a `;`, `{{` \
         or `}}`: write a URL in `url(…)` or in quotes, and a declaration's comment after its `;`"
    )]
    LineCommentAfterColon { line: usize, column: usize },

    /// A theme block (`@<axis>[<variant>]`, `@constants[<axis>]`) that ccss-theme didn't read.
    #[error("theme block: {wanted} wanted")]
    ThemeBlock { line: usize, column: usize, wanted: &'static str },

    // ────────────────────────────────
    // External
    // ────────────────────────────────
    /// What the grammar didn't read, as pest says it (its place is [`ParseError::place`]'s).
    #[error("{}", .0.variant.message())]
    PestError(#[from] Box<PestError<Rule>>),

    #[error("IO error: {0}")]
    IoError(#[from] std::io::Error),
}

impl ParseError {
    /// Where it is in the file, line and column from 1, for an error that has a place; written
    /// before its text by [`crate::diag::parse_error`].
    pub fn place(&self) -> Option<crate::diag::Place> {
        match self {
            ParseError::Cut { line, column, .. }
            | ParseError::AtRule { line, column, .. }
            | ParseError::Grammar { line, column, .. }
            | ParseError::MissingSemicolon { line, column, .. }
            | ParseError::MissingSemicolonBeforeRule { line, column, .. }
            | ParseError::UnclosedBracket { line, column, .. }
            | ParseError::ExtraBracket { line, column, .. }
            | ParseError::BlockAfterColon { line, column }
            | ParseError::MisplacedLineComment { line, column }
            | ParseError::LineCommentAfterColon { line, column }
            | ParseError::ThemeBlock { line, column, .. } => Some((*line, *column)),
            ParseError::PestError(e) => Some(match e.line_col {
                pest::error::LineColLocation::Pos(p) | pest::error::LineColLocation::Span(p, _) => {
                    p
                }
            }),
            _ => None,
        }
    }
}

impl ParseError {
    /// The grammar's error `e` in parsing `src`, in words. These mistakes have their own text: a
    /// bracket the `;` before the error leaves open (`color: var(--ink;)`), said at the bracket; a
    /// `;` missing before a block the error is in ([`run_into_block`]); a `@compose` where none is
    /// taken ([`compose_in_rule`]); a declaration with no value (`color: ;`, `color;`), said at its
    /// property's name; a `;` that ends nothing ([`extra_semicolon`]); a Sass or
    /// a Less variable (`$gap: 4px;`, `@gap: 4px;`); composing written another way ([`composing`]);
    /// and a block never closed, said at its `{`. Otherwise it's what was wanted and what was found
    /// there (`expected a declaration, a state block or a rule, found `12px``).
    pub fn grammar(e: PestError<Rule>, src: &str) -> ParseError {
        let at = match e.location {
            pest::error::InputLocation::Pos(p) | pest::error::InputLocation::Span((p, _)) => p,
        };
        let declaration = src[..at].trim_end().strip_suffix(';');
        if let Some(error) =
            declaration.and_then(|before| ParseError::unclosed_bracket(src, 0, before))
        {
            return error;
        }
        if let Some((name_at, name)) = run_into_block(src, at) {
            let (line, column) = crate::diag::line_col(src, name_at);
            return ParseError::MissingSemicolonBeforeRule { line, column, name };
        }
        let (offset, message) = match &e.variant {
            pest::error::ErrorVariant::CustomError { message } => (at, message.clone()),
            pest::error::ErrorVariant::ParsingError { positives, .. } => {
                if let Some(said) = compose_in_rule(src, at) {
                    said
                } else if let Some((name_at, name)) = no_value(src, at, positives) {
                    let message = format!(
                        "`{name}` has no value: a declaration is written `<property>: <value>;`"
                    );
                    (name_at, message)
                } else if extra_semicolon(src, at) {
                    (at, crate::diag::EXTRA_SEMICOLON.to_string())
                } else if let Some(name) = sass_variable(&src[at..]).or_else(|| less_variable(&src[at..])) {
                    (at, crate::diag::variable(name))
                } else if let Some(said) = composing(src, at, positives) {
                    said
                } else if let Some(open) = src[at..]
                    .trim()
                    .is_empty()
                    .then(|| unclosed_brace(src))
                    .flatten()
                {
                    (
                        open,
                        "this `{` is never closed: the file ends before its `}`".to_string(),
                    )
                } else {
                    let mut wanted: Vec<&str> = Vec::new();
                    for w in positives.iter().filter_map(|r| words(*r)) {
                        if !wanted.contains(&w) {
                            wanted.push(w);
                        }
                    }
                    let wanted = match wanted.split_last() {
                        Some((last, [])) => last.to_string(),
                        Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
                        None => "something else".to_string(),
                    };
                    (at, format!("expected {wanted}, found {}", found(src, at)))
                }
            }
        };
        let (line, column) = crate::diag::line_col(src, offset);
        ParseError::Grammar {
            line,
            column,
            message,
        }
    }

    /// The error at the bracket left open where `text`, which starts at `start` in `src`, ends
    /// ([`crate::checks::open_bracket`]); `None` where none is.
    pub(crate) fn unclosed_bracket(src: &str, start: usize, text: &str) -> Option<ParseError> {
        let open = start + crate::checks::open_bracket(text)?;
        let (line, column) = crate::diag::line_col(src, open);
        let bracket = char::from(src.as_bytes()[open]);
        let url = crate::checks::is_url(src, open);
        Some(ParseError::UnclosedBracket {
            line,
            column,
            bracket,
            url,
        })
    }
}

/// `src` with a space for each byte of its comments, strings and unquoted `url(…)`s, so what's found
/// in it is code, at its place in `src`.
pub(crate) fn code(src: &str) -> String {
    let mut code = src.to_string();
    for span in crate::checks::unread(src) {
        code.replace_range(span.clone(), &" ".repeat(span.len()));
    }
    code
}

/// Whether the `;` at `at` in `src`, if one is there, ends nothing: what's before it, past any
/// comments, is a `;`, a `{`, the file's start, or a `}` that closes no declaration's value
/// (`--a: { b: c };`: without its `;`, that's a rule).
pub(crate) fn extra_semicolon(src: &str, at: usize) -> bool {
    if !src[at..].starts_with(';') {
        return false;
    }
    let mut before = src[..at].trim_end();
    for span in crate::checks::unread(&src[..at]).into_iter().rev() {
        if span.end < before.len() || !src[span.start..].starts_with('/') {
            break;
        }
        before = src[..span.start].trim_end();
    }
    before.is_empty() || before.ends_with([';', '{']) || before.ends_with('}') && !closes_a_value(before)
}

/// Whether the `{` of the block that `src` ends with comes after a `:`, as a value's does.
fn closes_a_value(src: &str) -> bool {
    let code = code(src);
    let mut depth = 0;
    let open = code.char_indices().rev().find(|(_, c)| {
        depth += match c {
            '}' => 1,
            '{' => -1,
            _ => 0,
        };
        depth == 0
    });
    open.is_some_and(|(open, _)| code[..open].trim_end().ends_with(':'))
}

/// The Sass variable that `text` starts with (`$gap`, its `$` included), if one does.
fn sass_variable(text: &str) -> Option<&str> {
    let len = key_len(text.strip_prefix('$')?);
    (len > 0).then(|| &text[..=len])
}

/// The Less variable that `text` declares (`@gap: 4px`), its `@` included, if it does. A name ccss
/// or CSS has an at-rule of isn't one.
pub(crate) fn less_variable(text: &str) -> Option<&str> {
    const AT_RULES: &[&str] = &[
        "charset", "compose", "compound", "constants", "container", "import", "inject", "keyframes",
        "layer", "media", "namespace", "page", "property", "scope", "supports", "variants",
    ];
    let len = key_len(text.strip_prefix('@')?);
    let declared = len > 0 && text[len + 1..].trim_start().starts_with(':');
    (declared && !AT_RULES.contains(&&text[1..=len])).then(|| &text[..=len])
}

/// What to write for a class composed another way than ccss's at the grammar's error `at`, and where
/// it's said: `@compose` with no block, or another tool's at-rule for it, where `@compose` could be;
/// and in a `@compose` block, a variant's option or two classes with no `;` between them.
fn composing(src: &str, at: usize, positives: &[Rule]) -> Option<(usize, String)> {
    if let Some(said) = composed_item(src, at) {
        return Some(said);
    }
    let statement = src[at..].strip_prefix('@').filter(|_| positives.contains(&Rule::compose_block))?;
    let statement = &statement[..statement.find([';', '{', '}', '\n']).unwrap_or(statement.len())];
    let (keyword, rest) = statement.split_at(key_len(statement));
    let message = match keyword {
        "compose" => format!("`@compose` takes a block: write `{}`", compose_block(rest)),
        "extend" | "apply" => {
            // `@extend .b:hover` is of a class's state, which can't be composed; `@apply hover:flex`
            // is of a class.
            let names = if keyword == "extend" && rest.contains(':') { "" } else { rest };
            format!("`@{keyword}` isn't part of ccss: write `{}`", compose_block(names))
        }
        "include" => {
            let mixin = &rest[..rest.find('(').unwrap_or(rest.len())];
            format!(
                "`@include` isn't part of ccss: put the mixin's declarations in a class, and write `{}`",
                compose_block(mixin)
            )
        }
        _ => return None,
    };
    Some((at, message))
}

/// The declaration whose `;` is missing before a block that the grammar's error `at` is in
/// (`color: red @compose { b; }`), its name and the name's place: read as the start of the block's
/// selector ([`crate::checks::run_in`]). The outermost, whose `;` is what the rest went wrong for.
fn run_into_block(src: &str, at: usize) -> Option<(usize, String)> {
    let before = code(&src[..at]);
    unclosed_braces(&src[..at]).into_iter().skip(1).find_map(|open| {
        let start = before[..open].rfind([';', '{', '}'])? + 1;
        let head = before[start..open].trim_start();
        Some((open - head.len(), crate::checks::run_in(head)?.to_string()))
    })
}

/// What to write for a `@compose { … }` in a rule of another selector (`> i { … }`) or in a
/// `@compound`, neither of which takes one, and where it's said, at the `@compose`: the grammar read it as a rule for a selector so
/// named, and its error `at` is at a class in it.
fn compose_in_rule(src: &str, at: usize) -> Option<(usize, String)> {
    let open = unclosed_brace(&src[..at])?;
    let before = src[..open].trim_end().strip_suffix("@compose")?;
    // One with nothing wrong in it, every block around it closed, is taken where any is.
    let mut taken = format!("{before}@compose {{ a; }}");
    taken.extend(unclosed_braces(before).iter().map(|_| '}'));
    if crate::CCSSParser::parse(Rule::file, &taken).is_ok() {
        return None;
    }
    let compound = |open: usize| code(&before[..open]).trim_end().ends_with("@compound");
    if unclosed_braces(before).into_iter().any(compound) {
        return Some((before.len(), crate::diag::COMPOSE_IN_COMPOUND.to_string()));
    }
    let end = src[at..].find('}').map_or(src.len(), |end| at + end);
    let block = compose_block(&src[open + 1..end].replace(';', " "));
    let message = format!(
        "`@compose` isn't taken in the rule of a selector that isn't one class: give the element a \
         class, and nest that, `.<class> {{ {block} }}`"
    );
    Some((before.len(), message))
}

/// `@compose { a; b; }` for the classes in `names`, each with or without the `.` or `%` before it;
/// `@compose { <class>; }` where `names` holds anything else.
fn compose_block(names: &str) -> String {
    let listed = |c: char| c.is_whitespace() || c == ',';
    let names: Vec<&str> = names
        .split(listed)
        .filter(|name| !matches!(*name, "" | "!important" | "!optional"))
        .map(|name| name.strip_prefix(['.', '%']).unwrap_or(name))
        .collect();
    // One class, not `.a.b`, `.a > .b` or `ul`'s kin; `p-0.5` and `[color:red]` are Tailwind's.
    let class = |name: &&str| {
        let two = name.split('.').skip(1).any(|rest| !rest.starts_with(|c: char| c.is_ascii_digit()));
        name.starts_with(|c: char| c.is_alphanumeric() || "-_[".contains(c)) && !two
    };
    if names.is_empty() || !names.iter().all(class) {
        return "@compose { <class>; }".to_string();
    }
    format!("@compose {{ {}; }}", names.join("; "))
}

/// What's wrong with the item of a `@compose` block that the grammar's error `at` is in, and the
/// item's place: it's a variant's option (`button(intent: danger)`), or more than one class.
fn composed_item(src: &str, at: usize) -> Option<(usize, String)> {
    let before = code(&src[..at]);
    let (_, block) = before.rsplit_once("@compose")?;
    let list = block.trim_start().strip_prefix('{')?;
    // Its own `}`, not one in an item (`b({ tone: x })`), ends the block.
    let mut open = 1;
    if list.chars().any(|c| {
        open += match c {
            '{' => 1,
            '}' => -1,
            _ => 0,
        };
        open == 0
    }) {
        return None;
    }
    let list = &list[list.rfind(';').map_or(0, |i| i + 1)..];
    let start = at - list.trim_start().len();
    let start = start + src[start..].find(|c: char| !c.is_whitespace())?;
    let item = &src[start..];
    let class = item.strip_prefix('.').unwrap_or(item);
    let class = &class[..key_len(class)];
    if !class.is_empty() && item[item.find(class)? + class.len()..].starts_with('(') {
        return Some((start, crate::diag::whole_class(class)));
    }
    let end = item.find([';', '{', '}']).unwrap_or(item.len());
    // Before a `{` it's a rule's selector, in a block that isn't closed.
    if item[end..].starts_with('{') {
        return None;
    }
    let item = &item[..end];
    let block = compose_block(item);
    let many = item.trim().contains(|c: char| c.is_whitespace() || c == ',');
    (many && !item.contains([':', '<']) && !block.contains('<'))
        .then(|| (start, format!("a class in `@compose` ends with a `;`: write `{block}`")))
}

/// What the text at `at` in `src` is, for an error there: its first word in backticks (up to a
/// space, `;`, `{` or `}`, and a `:` unless the word starts with `&` or `:`, as a state does; at
/// most 40 characters), the one character that isn't a word's, or the end of the file.
fn found(src: &str, at: usize) -> String {
    let rest = src[at..].trim_start();
    match rest.chars().next() {
        None => "the end of the file".to_string(),
        Some(c) if c.is_alphanumeric() || "-_.#@&:!".contains(c) => {
            let ends = if c == '&' || c == ':' { ";{}" } else { ";{}:" };
            let word: String = rest
                .chars()
                .take_while(|c| !c.is_whitespace() && !ends.contains(*c))
                .take(40)
                .collect();
            format!("`{word}`")
        }
        Some(c) => format!("`{c}`"),
    }
}

/// The length of the property name (the grammar's `property_key`: `--` or `-` maybe, then a letter
/// or `_`, then letters, digits, `-` and `_`) that `s` starts with; 0 for none.
pub(crate) fn key_len(s: &str) -> usize {
    let body = s
        .strip_prefix("--")
        .or_else(|| s.strip_prefix('-'))
        .unwrap_or(s);
    if !body.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
        return 0;
    }
    let rest = body
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
        .unwrap_or(body.len());
    s.len() - body.len() + rest
}

/// A declaration with no value at the grammar's error `at`: `<name>: ` before it, when a value is
/// what was wanted, or `<name>;` or `<name> }` at it, when a declaration was. Its name's offset and
/// the name.
fn no_value<'s>(src: &'s str, at: usize, positives: &[Rule]) -> Option<(usize, &'s str)> {
    if positives.contains(&Rule::value) {
        let before = src[..at].trim_end().strip_suffix(':')?.trim_end();
        let start = before
            .trim_end_matches(|c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            .len();
        let name = &before[start..];
        return (!name.is_empty() && key_len(name) == name.len()).then_some((start, name));
    }
    if positives.contains(&Rule::property) || positives.contains(&Rule::property_key) {
        let rest = &src[at..];
        let name = &rest[..key_len(rest)];
        let after = rest[name.len()..].trim_start();
        return (!name.is_empty() && (after.starts_with(';') || after.starts_with('}')))
            .then_some((at, name));
    }
    None
}

/// The innermost `{` in `src` that no `}` closes, read as the grammar reads braces: not in a
/// string or a `/* */` comment, nor in a `//` comment (one outside parentheses and brackets, so
/// `url(//host/a.png)` isn't one). `None` when every `{` is closed.
fn unclosed_brace(src: &str) -> Option<usize> {
    unclosed_braces(src).pop()
}

/// Every `{` in `src` that no `}` closes, the innermost last ([`unclosed_brace`]).
fn unclosed_braces(src: &str) -> Vec<usize> {
    let b = src.as_bytes();
    let (mut open, mut parens, mut i) = (Vec::new(), 0usize, 0);
    while i < b.len() {
        match b[i] {
            q @ (b'"' | b'\'') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = src[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 1);
            }
            b'/' if b.get(i + 1) == Some(&b'/') && parens == 0 => {
                i = src[i..].find('\n').map_or(b.len(), |e| i + e);
            }
            b'(' | b'[' => parens += 1,
            b')' | b']' => parens = parens.saturating_sub(1),
            b'{' => open.push(i),
            b'}' => {
                open.pop();
            }
            _ => {}
        }
        i += 1;
    }
    open
}

/// What each of the grammar's rules is, in the words an error says it was wanted in; `None` for a
/// rule an error doesn't name (one that reads a form ccss doesn't have or doesn't take, or a
/// part of another's text). Every rule is listed, so a rule added to the grammar has words too.
fn words(rule: Rule) -> Option<&'static str> {
    Some(match rule {
        Rule::EOI => "the end of the file",
        Rule::ident => "a name",
        Rule::compose_token | Rule::compose_item => "a class name and `;`",
        Rule::compose_block => "`@compose`",
        Rule::inject_item => "a property name and `;`",
        Rule::inject_block => "`@inject`",
        Rule::property_key | Rule::property | Rule::property_list => "a declaration",
        Rule::id_name => "an id (`#name`)",
        Rule::class_name => "a class (`.name`)",
        Rule::cond_sel | Rule::cond_sel_block | Rule::cond_sel_item => {
            "a state block (`&:hover { … }`)"
        }
        Rule::colon => "`:`",
        Rule::semi | Rule::end => "`;`",
        Rule::value => "a value",
        Rule::important => "`;` or `!important`",
        Rule::import_keyword | Rule::import_field => "`@import`",
        Rule::import_path_sq | Rule::import_path_dq | Rule::import_path_quoted => "a quoted path",
        Rule::variant_selector | Rule::compound_variant_selector => {
            "a variant's option (`<axis>[<option>]`)"
        }
        Rule::compound_variant_definition_block => "a compound (`<axis>[<option>], … { … }`)",
        Rule::compound_variants_block => "`@compound`",
        Rule::variant_option_block => "a variant option (`<name> { … }`)",
        Rule::variant_definition_block => "a variant axis (`<name> { … }`)",
        Rule::variants_block => "`@variants`",
        Rule::nested_record
        | Rule::css_selector
        | Rule::nested_css_rule
        | Rule::nested_css_rule_body
        | Rule::css_rule
        | Rule::record
        // Where nothing at the start of a file could be read, pest says only that.
        | Rule::file => "a rule (`<selector> { … }`)",
        Rule::opaque_body | Rule::theme_body => "`{`",
        Rule::opaque_run => "`}`",
        Rule::keyframes_block => "`@keyframes`",
        Rule::media_condition => "a condition",
        Rule::at_keyword
        | Rule::media_block
        | Rule::at_prelude
        | Rule::media_block_inner
        | Rule::media_item => "`@media`/`@supports`/`@container`",
        Rule::layer_kw | Rule::layer_block | Rule::layer_statement => "`@layer`",
        Rule::layer_name => "a layer's name",
        Rule::tokens_block => "`@constants`",
        Rule::constants_block => "`@constants[<axis>]`",
        Rule::theme_axis => "a theme axis's name",
        Rule::theme_variant => "a variant's name",
        Rule::theme_block => "a theme block (`@<axis>[<variant>] { … }`)",
        Rule::property_statement | Rule::property_kw => "`@property`",
        Rule::property_name => "a custom property's name (`--name`)",
        Rule::property_type => "a type (`<length>`, `type(…)`)",
        Rule::property_initial => "`:` and an initial value",
        Rule::WHITESPACE
        | Rule::COMMENT
        | Rule::cut_name_kw
        | Rule::cut_name
        | Rule::cut_use_kw
        | Rule::cut_use
        | Rule::cut_tokens_kw
        | Rule::cut_tokens
        | Rule::cut_option_colon
        | Rule::compound_item
        | Rule::variant_option_item
        | Rule::variant_item
        | Rule::ast_node
        | Rule::ast_node_list
        | Rule::scope_kw
        | Rule::scope_block
        | Rule::at_statement
        | Rule::theme_stray
        | Rule::theme_parens
        | Rule::theme_in_parens
        | Rule::theme_comment
        | Rule::theme_line_comment
        | Rule::theme_string
        | Rule::theme_escape
        | Rule::theme_other
        | Rule::value_part
        | Rule::value_string
        | Rule::value_comment
        | Rule::selector_string
        | Rule::file_item => return None,
    })
}

// Implement direct conversion from PestError to ParseError
impl From<PestError<Rule>> for ParseError {
    fn from(error: PestError<Rule>) -> Self {
        ParseError::PestError(Box::new(error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_brace_in_a_string_or_a_comment_opens_nothing() {
        assert_eq!(
            unclosed_brace(".a { content: \"{\"; /* { */ }\n.b {"),
            Some(32)
        );
        assert_eq!(unclosed_brace(".a { // {\n}"), None);
        assert_eq!(unclosed_brace(".a { background: url(//h/{x}.png); }"), None);
        assert_eq!(unclosed_brace(".a { .b { }"), Some(3));
    }

    #[test]
    fn a_property_name_is_the_grammars() {
        assert_eq!(key_len("color;"), 5);
        assert_eq!(key_len("--x-1 }"), 5);
        assert_eq!(key_len("-webkit-a"), 9);
        assert_eq!(key_len("12px"), 0);
        assert_eq!(key_len("&:hover"), 0);
    }
}
