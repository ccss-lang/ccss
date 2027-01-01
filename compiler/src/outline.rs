//! A file's outline, for an editor's list of what's in it: its classes with their state blocks, nested
//! rules and variants, its at-rule blocks, and the custom properties each declares.

use pest::iterators::Pair;

use crate::index::slice_span;
use crate::{Rule, Span};

/// What an entry of the outline is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A rule: a class, a state block, any other selector.
    Rule,
    /// An at-rule block: a theme's variant, `@constants`, `@media`, `@keyframes`.
    Block,
    /// A variant of a class (`size`).
    Variant,
    /// An option of one (`small`), or a compound's options (`size[small], tone[loud]`).
    Option,
    /// A custom property's declaration, or its `@property` rule.
    Property,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// As written, on one line.
    pub name: String,
    pub kind: Kind,
    /// All of it, to its `}` or its `;`.
    pub span: Span,
    /// Its name, where the cursor goes: a class's without its `.`.
    pub name_span: Span,
    pub children: Vec<Entry>,
}

/// The outline of `src`, in order; `None` where it doesn't parse.
pub fn outline(src: &str) -> Option<Vec<Entry>> {
    let mut entries = Vec::new();
    add(src, crate::parse_file(src).ok()?, &mut entries)?;
    Some(entries)
}

/// Add what `pair` is in the outline to `entries`, or, where it isn't an entry itself (a list of
/// nodes, `@variants`), what's in it.
fn add(src: &str, pair: Pair<Rule>, entries: &mut Vec<Entry>) -> Option<()> {
    let span = Span {
        start: pair.as_span().start(),
        end: pair.as_span().end(),
    };
    let kind = match pair.as_rule() {
        Rule::record
        | Rule::nested_record
        | Rule::cond_sel_block
        | Rule::nested_css_rule
        | Rule::css_rule => Kind::Rule,
        Rule::media_block_inner | Rule::tokens_block => Kind::Block,
        Rule::variant_definition_block => Kind::Variant,
        Rule::variant_option_block | Rule::compound_variant_definition_block => Kind::Option,
        Rule::property | Rule::property_statement => Kind::Property,
        // Their insides are written out as they are, and not read as rules.
        Rule::keyframes_block | Rule::media_block | Rule::layer_block => Kind::Block,
        Rule::theme_block | Rule::constants_block => {
            entries.push(theme(src, span)?);
            return Some(());
        }
        Rule::file
        | Rule::ast_node_list
        | Rule::nested_css_rule_body
        | Rule::property_list
        | Rule::variants_block
        | Rule::compound_variants_block => {
            return pair
                .into_inner()
                .try_for_each(|inner| add(src, inner, entries));
        }
        _ => return Some(()),
    };
    // Its name is what's before its `{`, or before the `:` of a declaration.
    let head = match pair.as_rule() {
        Rule::keyframes_block | Rule::media_block | Rule::layer_block => {
            let body = pair.clone().into_inner().next_back()?;
            &src[span.start..body.as_span().start()]
        }
        Rule::tokens_block => &src[span.start..span.start + "@constants".len()],
        Rule::property_statement => {
            let name = pair
                .clone()
                .into_inner()
                .find(|p| p.as_rule() == Rule::property_name)?;
            &src[span.start..name.as_span().end()]
        }
        _ => pair.clone().into_inner().next()?.as_str(),
    };
    let head = head.trim();
    let kind = match kind {
        Kind::Property if !head.starts_with("--") && !head.starts_with('@') => return Some(()),
        Kind::Rule if crate::ast::is_at_property(head) => Kind::Property,
        kind => kind,
    };
    let mut children = Vec::new();
    pair.into_inner()
        .try_for_each(|inner| add(src, inner, &mut children))?;
    entries.push(Entry {
        name: head.split_whitespace().collect::<Vec<_>>().join(" "),
        kind,
        span,
        name_span: slice_span(src, head.trim_start_matches('.')),
        children,
    });
    Some(())
}

/// A theme's variant, or an axis's constants, with its declarations.
fn theme(src: &str, span: Span) -> Option<Entry> {
    let block = crate::read_theme_block(src, span).ok()?;
    let named = block.variant.as_deref().unwrap_or(&block.axis);
    let open = src[span.start..].find('[')? + span.start + 1;
    let start = src[open..].find(named)? + open;
    let declaration = |decl: &ccss_theme::Decl| Entry {
        name: decl.name.clone(),
        kind: Kind::Property,
        span: Span {
            start: decl.span().start,
            end: decl.span().end,
        },
        name_span: Span {
            start: decl.name_span().start,
            end: decl.name_span().end,
        },
        children: Vec::new(),
    };
    Some(Entry {
        name: format!("@{}[{named}]", block.keyword()),
        kind: Kind::Block,
        span,
        name_span: Span {
            start,
            end: start + named.len(),
        },
        children: block.decls.iter().map(declaration).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each entry as `<name>`, indented by its depth, with where its name is if that isn't its name
    /// as written.
    fn listed(src: &str) -> String {
        fn list(src: &str, entries: &[Entry], depth: usize, out: &mut String) {
            for e in entries {
                assert!(
                    e.span.start <= e.name_span.start && e.name_span.end <= e.span.end,
                    "{e:?}"
                );
                let at = &src[e.name_span.start..e.name_span.end];
                let at = if at == e.name {
                    String::new()
                } else {
                    format!(" <- {at:?}")
                };
                out.push_str(&format!(
                    "{}{} {:?}{at}\n",
                    "  ".repeat(depth),
                    e.name,
                    e.kind
                ));
                list(src, &e.children, depth + 1, out);
            }
        }
        let mut out = String::new();
        list(src, &outline(src).unwrap(), 0, &mut out);
        out
    }

    #[test]
    fn a_files_outline_is_its_rules_blocks_and_custom_properties() {
        let src = "\
@import './a.ccss';
@property --size { syntax: '<length>'; inherits: true; initial-value: 0px; }
@property --bare;
@constants { --gap: 4px; }
@constants[palette] { --line: 1px; }
@palette [dark] { --accent: red; /* c */ --ink: blue; }
.card {
  color: red;
  --own: 1px;
  &:hover { .title { color: red; } }
  .title { color: blue; }
  > ul,
  > ol { li { color: red; } }
  @media (width > 40rem) { &:focus { color: red; } }
  @compose { ring; }
  @variants {
    size { small { &:hover { color: red; } } large {} }
    @compound { size[small], tone[loud] { color: red; } }
  }
}
:root { --page: 1px; color: red; }
@media print { a { color: red; } }
@keyframes spin { to { rotate: 1turn; } }
@layer base { a { color: red; } }
";
        let expected = "\
@property --size Property
@property --bare Property
@constants Block
  --gap Property
@constants[palette] Block <- \"palette\"
  --line Property
@palette[dark] Block <- \"dark\"
  --accent Property
  --ink Property
.card Rule <- \"card\"
  --own Property
  &:hover Rule
    .title Rule <- \"title\"
  .title Rule <- \"title\"
  > ul, > ol Rule <- \"> ul,\\n  > ol\"
    li Rule
  @media (width > 40rem) Block
    &:focus Rule
  size Variant
    small Option
      &:hover Rule
    large Option
  size[small], tone[loud] Option
:root Rule
  --page Property
@media print Block
@keyframes spin Block
@layer base Block
";
        assert_eq!(listed(src), expected);
        assert_eq!(outline(".a {"), None);
    }
}
