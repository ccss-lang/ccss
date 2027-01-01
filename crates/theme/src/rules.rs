//! Style rules: the part of ccss a component's look is written in, read as written.
//!
//! A rule is a selector and a block: declarations (`background: var(--fill);`), rules nested in it
//! (`&[data-pressed] { … }`, `svg { … }`) and at-rules (`@variants { … }`, `@compose { … }`,
//! `@inject { … }`, `@media … { … }`). [`rules`] reads a sheet's rules; its theme blocks and the
//! at-rules around them are passed over, as [`Sheet::parse`](crate::Sheet::parse) passes over rules.
//!
//! ```
//! let sheet = ".button {\n  color: var(--text);\n  &[data-pressed] { color: var(--accent); }\n}\n";
//! let rules = ccss_theme::rules(sheet).unwrap();
//! let button = &rules[0];
//! assert_eq!(button.class(), Some("button"));
//! assert_eq!(button.get("color"), Some("var(--text)"));
//! let pressed = &button.rules[0];
//! assert_eq!(pressed.attributes(), Some(vec!["data-pressed"]));
//! assert_eq!(pressed.get("color"), Some("var(--accent)"));
//! ```
//!
//! This is for what draws a component without a browser (a native toolkit reading the sheet the
//! web's build compiles): nothing is cascaded, resolved or checked here. A selector is kept as
//! written; [`Rule::class`] and [`Rule::attributes`] read the two shapes a component's states are
//! written in. An at-rule is named and kept, its block unread: what it means is the compiler's.
//!
//! In a block, what starts with `--` is a declaration; anything else is a rule if a `{` comes
//! before its `;` (outside brackets and strings), and a declaration if not: `a:hover { … }` is a
//! rule, `color: red;` a declaration.

use std::ops::Range;

use crate::{Cursor, Decl, SheetError};

/// Rules nest no deeper than this.
const DEPTH: usize = 32;

/// A rule: its selector, and what its block holds, each in the order written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    /// As written, less the whitespace at its ends: `.button`, `&[data-pressed]`, `svg`.
    pub selector: String,
    /// Its declarations: properties (`color`) and custom properties (`--gap`) alike.
    pub decls: Vec<Decl>,
    /// The rules nested in it.
    pub rules: Vec<Rule>,
    /// The at-rules in it.
    pub at_rules: Vec<AtRule>,
    span: Range<usize>,
}

/// An at-rule in a rule's block: named and kept, not read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AtRule {
    /// After its `@`: `variants`, `compose`, `media`.
    pub name: String,
    /// Between its name and its block or `;`, less the whitespace at its ends.
    pub prelude: String,
    /// Inside its `{ … }`, as written; `None` for one that ends in `;`.
    pub body: Option<String>,
    span: Range<usize>,
}

impl AtRule {
    /// Where it is in the text it was read from, from its `@`.
    pub fn span(&self) -> Range<usize> {
        self.span.clone()
    }
}

impl Rule {
    /// Where it is in the text it was read from, from its selector to past its `}`.
    pub fn span(&self) -> Range<usize> {
        self.span.clone()
    }

    /// The class it styles, if its selector is one class and nothing more: `.button`'s `button`.
    pub fn class(&self) -> Option<&str> {
        let name = self.selector.strip_prefix('.')?;
        let first = name.bytes().next()?;
        let named =
            (first.is_ascii_alphabetic() || first == b'_' || first == b'-' || first >= 0x80)
                && name.bytes().all(crate::is_name_byte);
        named.then_some(name)
    }

    /// The attributes it asks of what it's nested in, if its selector is `&` and attributes that
    /// are only present or not (`&[data-pressed]`, `&[data-selected][data-hovered]`): their names,
    /// as written. `None` for any other selector (`&:hover`, `&[data-size=lg]`, `& svg`).
    pub fn attributes(&self) -> Option<Vec<&str>> {
        let mut rest = self.selector.strip_prefix('&')?;
        let mut names = Vec::new();
        while !rest.is_empty() {
            let inside = rest.strip_prefix('[')?;
            let end = inside.find(']')?;
            let name = inside[..end].trim();
            if name.is_empty() || !name.bytes().all(crate::is_name_byte) {
                return None;
            }
            names.push(name);
            rest = &inside[end + 1..];
        }
        (!names.is_empty()).then_some(names)
    }

    /// A property's value, as written: the last declaration of it in this rule's own block.
    pub fn get(&self, property: &str) -> Option<&str> {
        let decl = self.decls.iter().rev().find(|decl| decl.name == property)?;
        Some(&decl.value)
    }
}

/// A sheet's rules, with what's around them (theme blocks, at-rules, comments) passed over.
pub fn rules(text: &str) -> Result<Vec<Rule>, SheetError> {
    let mut cur = Cursor { text, at: 0 };
    if text.starts_with('\u{feff}') {
        cur.at = '\u{feff}'.len_utf8();
    }
    let mut rules = Vec::new();
    loop {
        cur.trivia()?;
        match cur.byte() {
            None => return Ok(rules),
            Some(b'@') => {
                cur.top_at_rule()?;
            }
            Some(b'}') => return Err(cur.error("a rule (this `}` closes nothing)")),
            Some(_) => rules.push(cur.style_rule(0)?),
        }
    }
}

impl Cursor<'_> {
    /// A rule, from its selector to past its `}`.
    fn style_rule(&mut self, depth: usize) -> Result<Rule, SheetError> {
        if depth >= DEPTH {
            return Err(self.error("rules nested less deep"));
        }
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
                Some(b'{') if parens == 0 => break,
                Some(b';' | b'}') if parens == 0 => return Err(self.error("`{`")),
                _ => self.lenient(&mut parens)?,
            }
        }
        let selector = self.text[start..self.at].trim().to_string();
        if selector.is_empty() {
            return Err(self.error("a selector before this `{`"));
        }
        let open = self.at;
        self.at += 1;
        let (mut decls, mut rules, mut at_rules) = (Vec::new(), Vec::new(), Vec::new());
        loop {
            self.trivia()?;
            match self.byte() {
                None => {
                    return Err(SheetError {
                        at: open,
                        wanted: "a `}` for this `{`",
                    });
                }
                Some(b'}') => break,
                // (An empty declaration, as CSS allows.)
                Some(b';') => self.at += 1,
                Some(b'@') => at_rules.push(self.at_rule()?),
                Some(_) if self.declares()? => decls.push(self.style_decl()?),
                Some(_) => rules.push(self.style_rule(depth + 1)?),
            }
        }
        self.at += 1;
        Ok(Rule {
            selector,
            decls,
            rules,
            at_rules,
            span: start..self.at,
        })
    }

    /// Whether what's here in a block is a declaration (not a nested rule): it starts with `--`,
    /// or its `;` (or its block's `}`) comes before any `{`.
    fn declares(&self) -> Result<bool, SheetError> {
        if self.text[self.at..].starts_with("--") {
            return Ok(true);
        }
        let mut ahead = Cursor {
            text: self.text,
            at: self.at,
        };
        let mut parens = 0usize;
        loop {
            match ahead.byte() {
                None | Some(b';' | b'}') if parens == 0 => return Ok(true),
                None => return Ok(true),
                Some(b'{') if parens == 0 => return Ok(false),
                _ => ahead.lenient(&mut parens)?,
            }
        }
    }

    /// A declaration in a rule's block, `name: value;` (its `;` optional before the block's `}`).
    fn style_decl(&mut self) -> Result<Decl, SheetError> {
        let start = self.at;
        let bytes = &self.text.as_bytes()[start..];
        let len = bytes
            .iter()
            .take_while(|b| crate::is_name_byte(**b))
            .count();
        if len == 0 {
            return Err(self.error("a property (`name: value;`) or a rule"));
        }
        self.at += len;
        let name_span = start..self.at;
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

    /// An at-rule in a rule's block, from its `@` to past its `}` or `;`: named and kept.
    fn at_rule(&mut self) -> Result<AtRule, SheetError> {
        let start = self.at;
        self.at += 1;
        let name = self.at_name();
        if name.is_empty() {
            return Err(self.error("an at-rule's name"));
        }
        let name = self.text[name].to_string();
        if matches!(name.as_str(), "name" | "input") {
            return Err(SheetError {
                at: start,
                wanted: crate::CUT_NAME_INPUT,
            });
        }
        let prelude_start = self.at;
        let mut parens = 0usize;
        let body = loop {
            match self.byte() {
                None | Some(b'}') if parens == 0 => break None,
                None => break None,
                Some(b';') if parens == 0 => break None,
                Some(b'{') if parens == 0 => break Some(self.at),
                _ => self.lenient(&mut parens)?,
            }
        };
        let prelude = self.text[prelude_start..self.at].trim().to_string();
        let body = match body {
            Some(open) => {
                self.skip_block()?;
                Some(self.text[open + 1..self.at - 1].to_string())
            }
            None => {
                self.eat(b';');
                None
            }
        };
        Ok(AtRule {
            name,
            prelude,
            body,
            span: start..self.at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUTTON: &str = "/* a button */\n@palette[dark] { --accent: #b9f; }\n@import 'flex';\n\n.button {\n  background: color-mix(in oklab, var(--accent) 18%, transparent); // its ground\n  color: var(--accent);\n  --gap: { a: b };\n  outline: 0 solid transparent;\n\n  @compose { flex-row; }\n  @media (hover: hover) { &:hover { color: red; } }\n\n  &[data-pressed] {\n    background: color-mix(in oklab, var(--accent) 32%, transparent);\n  }\n\n  &[data-selected][ data-hovered ] { filter: brightness(1.12); }\n  &[data-size=lg] { font-size: 18px }\n  & svg, a:hover { width: 1rem; }\n}\n\n.badge { padding: 2px 4px; }\n@keyframes spin { from { rotate: 0turn; } }\n";

    #[test]
    fn reads_rules_with_what_is_nested_in_them() {
        let rules = rules(BUTTON).unwrap();
        assert_eq!(rules.len(), 2);
        let button = &rules[0];
        assert_eq!(button.selector, ".button");
        assert_eq!(button.class(), Some("button"));
        let names: Vec<&str> = button.decls.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["background", "color", "--gap", "outline"]);
        assert_eq!(
            button.get("background"),
            Some("color-mix(in oklab, var(--accent) 18%, transparent)")
        );
        assert_eq!(button.get("--gap"), Some("{ a: b }"));
        assert_eq!(button.get("outline"), Some("0 solid transparent"));
        assert_eq!(button.rules.len(), 4);
        assert_eq!(button.at_rules.len(), 2);
        // The last declaration in a block may go without its `;`.
        assert_eq!(button.rules[2].get("font-size"), Some("18px"));
        assert_eq!(rules[1].class(), Some("badge"));
        assert_eq!(rules[1].get("padding"), Some("2px 4px"));
        assert_eq!(&BUTTON[rules[1].span()], ".badge { padding: 2px 4px; }");
    }

    #[test]
    fn reads_states_as_attributes() {
        let rules = rules(".b {\n  &[data-pressed] { color: red; }\n  &[data-selected][ data-hovered ] { color: blue }\n  &[data-size=lg] { }\n  &:hover { }\n  & svg, a:hover { width: 1rem; }\n}").unwrap();
        let nested = &rules[0].rules;
        assert_eq!(nested.len(), 5);
        assert_eq!(nested[0].attributes(), Some(vec!["data-pressed"]));
        assert_eq!(nested[0].get("color"), Some("red"));
        assert_eq!(
            nested[1].attributes(),
            Some(vec!["data-selected", "data-hovered"])
        );
        assert_eq!(nested[1].get("color"), Some("blue"));
        // A value asked of an attribute, a pseudo-class, a combinator: not states.
        assert_eq!(nested[2].attributes(), None);
        assert_eq!(nested[3].attributes(), None);
        assert_eq!(nested[4].selector, "& svg, a:hover");
        assert_eq!(nested[4].attributes(), None);
        assert_eq!(nested[4].class(), None);
        assert_eq!(rules[0].attributes(), None);
    }

    #[test]
    fn keeps_at_rules_unread() {
        let rules = rules(".b {\n  @compose { flex-row; cursor-pointer; }\n  @media (hover: hover) { &:hover { color: red; } }\n  @inject { background; }\n  @foo bar;\n  color: red;\n}").unwrap();
        let at: Vec<(&str, &str, Option<&str>)> = rules[0]
            .at_rules
            .iter()
            .map(|a| (a.name.as_str(), a.prelude.as_str(), a.body.as_deref()))
            .collect();
        assert_eq!(
            at,
            [
                ("compose", "", Some(" flex-row; cursor-pointer; ")),
                ("media", "(hover: hover)", Some(" &:hover { color: red; } ")),
                ("inject", "", Some(" background; ")),
                ("foo", "bar", None),
            ]
        );
        assert_eq!(rules[0].get("color"), Some("red"));
    }

    #[test]
    fn the_last_declaration_of_a_property_is_its_value() {
        let rules = rules(".b { color: red; color: blue; ; }").unwrap();
        assert_eq!(rules[0].decls.len(), 2);
        assert_eq!(rules[0].get("color"), Some("blue"));
        assert_eq!(rules[0].get("background"), None);
    }

    #[test]
    fn passes_over_theme_blocks_and_top_level_at_rules() {
        // A brace in a string or a comment in a block passed over is text, as the compiler has it.
        let text = "@import 'x';\n@mode[dark] { --a: 1; }\n@constants[mode] { --b: 2 }\n@keyframes k { to { x: 1 } }\n@layer theme;\n@layer base { .r { x: \"}\" } // }\n /* } */ }\n.a { x: 1 }\n";
        let rules = rules(text).unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].get("x"), Some("1"));
        // And the theme's reader passes over the rules.
        assert_eq!(crate::Sheet::parse(text).unwrap().blocks.len(), 2);
    }

    #[test]
    fn says_where_a_sheet_doesnt_read() {
        let wanted = |text: &str| rules(text).unwrap_err().wanted;
        assert_eq!(wanted(".a { color: red;"), "a `}` for this `{`");
        assert_eq!(wanted(".a { color red; }"), "`:`");
        assert_eq!(wanted(".a"), "a block (`{ … }`)");
        assert_eq!(wanted("}"), "a rule (this `}` closes nothing)");
        assert_eq!(wanted(".a { color: rgb(1, 2; }"), "`)`");
        assert_eq!(wanted(".a { color: rgb(1, 2;"), "a `)` for this `(`");
        assert_eq!(wanted(".a { /* open }"), "the comment's end (`*/`)");
        assert_eq!(wanted(".a { @ { } }"), "an at-rule's name");
        let deep = format!("{}{}", ".a {".repeat(DEPTH + 1), "}".repeat(DEPTH + 1));
        assert_eq!(wanted(&deep), "rules nested less deep");
        let fits = format!("{}{}", ".a {".repeat(DEPTH), "}".repeat(DEPTH));
        assert!(rules(&fits).is_ok());
        let err = rules(".a {\n  color red;\n}").unwrap_err();
        assert_eq!(err.line_col(".a {\n  color red;\n}"), (2, 9));
    }

    #[test]
    fn reads_what_the_compilers_fixtures_hold() {
        // Strings, comments and brackets in selectors and values don't end them early.
        let text = ".a[data-x=\"{\"] { content: \"}\"; background: url(//host/a.png); /* } */ }\n.b { x: 1 }";
        let rules = rules(text).unwrap();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].selector, ".a[data-x=\"{\"]");
        assert_eq!(rules[0].get("content"), Some("\"}\""));
        assert_eq!(rules[0].get("background"), Some("url(//host/a.png)"));
    }
}
