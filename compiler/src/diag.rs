//! The one form the compiler writes an error or a warning in: `<path>:<line>:<column>: <message>`,
//! the line and the column from 1 and the column in characters, or `<path>: <message>` for one
//! with no place in a source (a file that can't be read or written, the CSS ccss generated). It's
//! one line: a line break or a tab in the message is written as a space, so a terminal or an
//! editor can link it, and a job's result line (`ERR`, `WARN`) holds it as one tab-separated
//! field. The Vite plugin and the language server read the place back from it ([`read`]).

use crate::error::ParseError;
use crate::lower::LowerError;
use std::borrow::Cow;

/// A place in a source: its line and its column, from 1, the column in characters.
pub type Place = (usize, usize);

/// The line and the column, from 1, of byte `offset` in `src`; the column counts characters.
pub fn line_col(src: &str, offset: usize) -> Place {
    let mut offset = offset.min(src.len());
    while !src.is_char_boundary(offset) {
        offset -= 1;
    }
    let before = &src[..offset];
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    (
        before.matches('\n').count() + 1,
        before[line_start..].chars().count() + 1,
    )
}

/// The byte offset in `src` of a place, line and column from 1 and the column in characters, as
/// [`line_col`] gives it; a place past a line's end is its end, past the last line the source's.
pub fn offset(src: &str, (line, column): Place) -> usize {
    let Some(start) = (if line <= 1 {
        Some(0)
    } else {
        src.match_indices('\n').nth(line - 2).map(|(i, _)| i + 1)
    }) else {
        return src.len();
    };
    let text = &src[start..];
    let text = &text[..text.find('\n').unwrap_or(text.len())];
    start
        + text
            .char_indices()
            .nth(column.saturating_sub(1))
            .map_or(text.len(), |(i, _)| i)
}

/// The words a message names a replacement in: "did you mean `<name>`?". A message that names
/// one is said at the name or the string `name` would replace, so the language server can offer
/// the change as a quick fix ([`suggestion`]).
pub fn did_you_mean(name: &str) -> String {
    format!("did you mean `{name}`?")
}

/// The replacement a message names ([`did_you_mean`]), if it names one.
pub fn suggestion(message: &str) -> Option<&str> {
    let (_, rest) = message.split_once("did you mean `")?;
    rest.split_once("`?").map(|(name, _)| name).filter(|name| !name.is_empty())
}

/// The words a message says a `;` is missing in: "a `;` is missing before `<name>`", at its start.
/// It's said at `<name>`, so the language server can offer to add the `;` after what's before it
/// ([`says_semicolon_missing`]).
pub fn semicolon_missing_before(name: &str) -> String {
    format!("a `;` is missing before `{name}`")
}

/// Whether a message says a `;` is missing before the name it's said at
/// ([`semicolon_missing_before`]).
pub fn says_semicolon_missing(message: &str) -> bool {
    message.starts_with("a `;` is missing before `")
}

/// What's said of a Sass or a Less variable (`$gap`, `@gap`), its `$` or `@` included.
pub fn variable(written: &str) -> String {
    let name = &written[1..];
    format!(
        "`{written}` isn't part of ccss: declare a custom property, `--{name}: <value>;`, and read \
         it with `var(--{name})`"
    )
}

/// What an error says of a `@compose` in a `@compound`, or in a nested rule or an at-rule block there.
pub const COMPOSE_IN_COMPOUND: &str =
    "`@compose` isn't taken in `@compound`: write the composed class's declarations there instead";

/// What an error says of a `@compose` that names one of `class`'s variant options
/// (`button[intent=danger]`).
pub fn whole_class(class: &str) -> String {
    format!(
        "`@compose` takes a whole class, not one of its variant options: add a variant to `{class}`, or \
         move the option's declarations into a class of their own and compose that"
    )
}

/// What an error says of a `;` with nothing before it to end (`color: red;;`, `&:hover { … };`). It's
/// said at the `;`, so the language server can offer to remove it.
pub const EXTRA_SEMICOLON: &str = "this `;` ends nothing: remove it";

/// `<path>:<line>:<column>: <message>`, on one line.
pub fn at(path: &str, (line, column): Place, message: &str) -> String {
    format!("{path}:{line}:{column}: {}", one_line(message))
}

/// `<path>:<line>:<column>: <message>`, the place byte `offset` of `src` (the file at `path`).
pub fn at_offset(path: &str, src: &str, offset: usize, message: &str) -> String {
    at(path, line_col(src, offset), message)
}

/// `<path>: <message>`, on one line, for what has no place in a source.
pub fn whole(path: &str, message: &str) -> String {
    format!("{path}: {}", one_line(message))
}

/// A parse error of the file at `path`, at its place.
pub fn parse_error(path: &str, err: &ParseError) -> String {
    match err.place() {
        Some(place) => at(path, place, &err.to_string()),
        None => whole(path, &err.to_string()),
    }
}

/// Lowering's errors for the file at `path`, whose source is `src`, each at its place.
pub fn lowering(path: &str, src: &str, errs: &[LowerError]) -> Vec<String> {
    errs.iter()
        .map(|e| at_offset(path, src, e.span.start, &e.message))
        .collect()
}

/// `message` on one line: each line break or tab a space.
pub fn one_line(message: &str) -> Cow<'_, str> {
    if message.contains(['\n', '\r', '\t']) {
        Cow::Owned(
            message
                .replace("\r\n", " ")
                .replace(['\n', '\r', '\t'], " "),
        )
    } else {
        Cow::Borrowed(message)
    }
}

/// A written diagnostic read back: its path, its place (`None` for `<path>: <message>`) and its
/// message. The place is the first `:<line>:<column>: ` in it, so a path holding a `:` reads as
/// written. `None` for text in neither form.
pub fn read(text: &str) -> Option<(&str, Option<Place>, &str)> {
    for (i, _) in text.match_indices(':') {
        let rest = &text[i + 1..];
        let line_end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        let Some(after_line) = rest[line_end..].strip_prefix(':') else {
            continue;
        };
        let column_end = after_line
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(after_line.len());
        let Some(message) = after_line[column_end..].strip_prefix(": ") else {
            continue;
        };
        if let (Ok(line), Ok(column)) = (rest[..line_end].parse(), after_line[..column_end].parse())
        {
            return Some((&text[..i], Some((line, column)), message));
        }
    }
    let (path, message) = text.split_once(": ")?;
    Some((path, None, message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_a_line_and_a_column_in_characters() {
        let src = "a\nbé c\n";
        assert_eq!(line_col(src, 0), (1, 1));
        assert_eq!(line_col(src, 2), (2, 1));
        assert_eq!(line_col(src, src.find('c').unwrap()), (2, 4));
        assert_eq!(line_col(src, 99), (3, 1));
        for at in [0, 2, 3, 5, 6, 7] {
            assert_eq!(offset(src, line_col(src, at)), at);
        }
        assert_eq!(offset(src, (2, 40)), 7);
        assert_eq!(offset(src, (9, 1)), src.len());
    }

    /// The replacement a message names reads back as it was written, wherever in the message.
    #[test]
    fn a_named_replacement_reads_back() {
        let named = format!("unknown property `colr`; {}", did_you_mean("color"));
        assert_eq!(named, "unknown property `colr`; did you mean `color`?");
        assert_eq!(suggestion(&named), Some("color"));
        let inside = format!("x; {} It is not defined.", did_you_mean("card"));
        assert_eq!(suggestion(&inside), Some("card"));
        assert_eq!(suggestion("unknown property `colr`"), None);
        assert_eq!(suggestion("did you mean ``?"), None);
    }

    #[test]
    fn a_diagnostic_is_one_line_and_reads_back() {
        let d = at("src/a b.ccss", (3, 7), "x\n\ty");
        assert_eq!(d, "src/a b.ccss:3:7: x  y");
        assert_eq!(read(&d), Some(("src/a b.ccss", Some((3, 7)), "x  y")));
        assert_eq!(
            read("C:/w/a.ccss:12:1: m: n"),
            Some(("C:/w/a.ccss", Some((12, 1)), "m: n"))
        );
        assert_eq!(
            read("a.ccss: No such file"),
            Some(("a.ccss", None, "No such file"))
        );
        assert_eq!(read("no place"), None);
    }
}
