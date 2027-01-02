//! Writing an `@inject` variable's value where the variable would be read (`ccss.json`'s
//! `"inline": "injected"`), in a production build of a whole tree.
//!
//! `@inject` mints a variable for each property it names, so a theme can set it. Many are set to
//! the same thing by every variant: `--button-background: var(--accent)` in `light` and in `dark`,
//! whose `--accent`s differ. [`plan`] finds those, lowering writes their value as the property's
//! ([`value`]), and their definitions are left out of the themes ([`kept`]). Dev keeps every
//! variable, so a theme file's edit shows without the components' CSS changing.
//!
//! A variable is written out only where that draws the same, as long as a variant of every axis is
//! on, and nothing outside the `.ccss` files and the reference sheets sets or reads it:
//!
//! - every variant of an axis sets it, or `@constants` does, and all to one value;
//! - its name is nowhere else in the project, nor in a reference sheet;
//! - the value means at any element what it means at `:root`, where the theme sets it ([`moves`]):
//!   each variable it reads is set on `:root` alone;
//! - the value is one the property takes. A variable's invalid value makes its property `unset`,
//!   where a declaration with an invalid value is dropped, and a rule under it shows.
//!
//! `unset` is the value theme sync gives a variable until it's filled in. The property is `unset`
//! then either way (css-variables-1 section 3, "invalid at computed-value time"), so that's written out too.

use crate::ast::{is_at_property, Property, Span};
use crate::index::custom_properties;
use crate::references::References;
use crate::{lower, CCSSDocument};
use lightningcss::properties::{Property as Parsed, PropertyId};
use lightningcss::stylesheet::{ParserOptions, PrinterOptions};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::OnceLock;

static VALUES: OnceLock<HashMap<String, String>> = OnceLock::new();

/// Sets what [`plan`] found for this process, once, before the build that writes it.
pub fn set(values: HashMap<String, String>) {
    let _ = VALUES.set(values);
}

/// The value written in place of `var(<name>)`, if the variable is one this process writes out.
pub fn value(name: &str) -> Option<&'static str> {
    VALUES.get()?.get(name).map(String::as_str)
}

/// Whether this process writes any variable out.
pub fn any() -> bool {
    VALUES.get().is_some_and(|values| !values.is_empty())
}

/// A theme block's declarations, less those of the variables this process writes out.
pub fn kept<'a>(properties: &[Property<'a>]) -> Vec<Property<'a>> {
    properties.iter().filter(|p| value(p.key).is_none()).cloned().collect()
}

/// What the theme blocks set one variable to.
#[derive(Default)]
struct Set<'s> {
    values: HashSet<&'s str>,
    important: bool,
    times: usize,
    constant: bool,
    /// The variants that set it, by axis.
    variants: HashMap<&'s str, HashSet<&'s str>>,
}

/// How often a project names a custom property, and how often it declares it there.
#[derive(Default, Clone, Copy)]
struct Named {
    times: usize,
    declared: usize,
}

/// Each `@inject` variable of the project `sources` that can be written out, with its value. Empty
/// where a file doesn't parse: the build says why.
pub fn plan(sources: &[(PathBuf, String)], references: &References) -> HashMap<String, String> {
    let mut docs = Vec::with_capacity(sources.len());
    for (_, src) in sources {
        match CCSSDocument::parse(src) {
            Ok(doc) => docs.push(doc),
            Err(_) => return HashMap::new(),
        }
    }

    let mut named: HashMap<&str, Named> = HashMap::new();
    for (_, src) in sources {
        for (span, declares) in custom_properties(src) {
            let n = named.entry(&src[span.start..span.end]).or_default();
            n.times += 1;
            n.declared += usize::from(declares);
        }
    }
    // A reference sheet can set a variable on any element, and read one anywhere.
    let mut outside: HashSet<&str> = HashSet::new();
    for sheet in &references.sheets {
        outside.extend(custom_properties(&sheet.text).iter().map(|(span, _)| &sheet.text[span.start..span.end]));
    }

    let mut axes: HashMap<&str, HashSet<&str>> = HashMap::new();
    let mut sets: HashMap<&str, Set> = HashMap::new();
    // How often a rule on `:root` alone, or an `@property` rule that leaves the variable
    // inherited, declares each.
    let mut elsewhere: HashMap<&str, usize> = HashMap::new();
    for doc in &docs {
        let constants = doc.tokens.iter().map(|b| &b.properties).chain(doc.constants.iter().map(|b| &b.properties));
        for (place, properties) in constants
            .map(|p| (None, p))
            .chain(doc.themes.iter().map(|t| (Some((t.axis, t.variant)), &t.properties)))
        {
            if let Some((axis, variant)) = place {
                axes.entry(axis).or_default().insert(variant);
            }
            for p in properties {
                let set = sets.entry(p.key).or_default();
                set.values.insert(p.value.trim());
                set.important |= p.important;
                set.times += 1;
                match place {
                    Some((axis, variant)) => {
                        set.variants.entry(axis).or_default().insert(variant);
                    }
                    None => set.constant = true,
                }
            }
        }
        for rule in &doc.css_rules {
            if is_at_property(rule.selector) {
                let inherits = !rule.properties.iter().any(|p| {
                    p.key.eq_ignore_ascii_case("inherits") && !p.value.trim().eq_ignore_ascii_case("true")
                });
                // One that registers nothing says a script sets the variable.
                if inherits && !rule.registers_nothing() {
                    for (span, _) in custom_properties(rule.selector) {
                        *elsewhere.entry(&rule.selector[span.start..span.end]).or_default() += 1;
                    }
                }
            } else if rule.selector.trim() == ":root" {
                for p in rule.properties.iter().filter(|p| p.key.starts_with("--")) {
                    *elsewhere.entry(p.key).or_default() += 1;
                }
            }
        }
    }
    let on_root = |name: &str| {
        let set = sets.get(name).map_or(0, |s| s.times) + elsewhere.get(name).copied().unwrap_or(0);
        set > 0 && !outside.contains(name) && named.get(name).is_some_and(|n| n.declared == set)
    };

    let mut known: HashSet<String> = HashSet::new();
    for doc in &docs {
        known.extend(lower::top_level_identities(doc));
    }
    // The variables minted, each with the properties it's minted for.
    let mut minted: BTreeMap<String, HashSet<String>> = BTreeMap::new();
    for token in docs.into_iter().flat_map(|doc| lower::injected(doc, &known)) {
        minted.entry(token.var_name).or_default().insert(token.property);
    }

    let mut values = HashMap::new();
    for (name, properties) in minted {
        let Some(set) = sets.get(name.as_str()) else { continue };
        let everywhere =
            set.constant || set.variants.iter().any(|(axis, variants)| axes[axis].len() == variants.len());
        let once = !set.important && set.values.len() == 1;
        let unnamed = !outside.contains(name.as_str()) && named.get(name.as_str()).is_some_and(|n| n.times == set.times);
        if !(everywhere && once && unnamed) {
            continue;
        }
        let value = *set.values.iter().next().expect("one value");
        let Some(reads) = moves(value) else { continue };
        let drawn = match reads.is_empty() {
            true => value.eq_ignore_ascii_case("unset") || properties.iter().all(|p| takes(p, value)),
            false => reads.iter().all(|read| on_root(read)),
        };
        if drawn {
            values.insert(name, value.to_string());
        }
    }
    values
}

/// Functions whose result can depend on the element, or the property or the sheet, they're written
/// in, so a value with one isn't moved: what's substituted at `:root` (css-values-5's arbitrary
/// substitution functions, less `var()` and `env()`), a random number shared by name, and a URL,
/// which is relative to its sheet and which a bundler rewrites from the file it's in.
const PLACED: [&str; 11] = [
    "attr", "if", "ident", "image", "image-set", "-webkit-image-set", "inherit", "random", "random-item", "src", "url",
];

/// The variables `value` reads, or `None` where the value can mean something else at an element than
/// at `:root`: a CSS-wide keyword other than `unset`, a function of [`PLACED`], a custom function
/// (`--f()`), or a custom property's name outside `var()`.
fn moves(value: &str) -> Option<Vec<&str>> {
    let keyword = ["initial", "inherit", "revert", "revert-layer", "revert-rule"];
    if value.is_empty() || value.contains('!') || keyword.iter().any(|k| value.eq_ignore_ascii_case(k)) {
        return None;
    }
    let b = value.as_bytes();
    let word = |at: usize| {
        let start = b[..at].iter().rposition(|c| !(c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))).map_or(0, |i| i + 1);
        &value[start..at]
    };
    for (at, _) in value.match_indices('(') {
        let name = word(at);
        if name.starts_with("--") || PLACED.iter().any(|f| name.eq_ignore_ascii_case(f)) {
            return None;
        }
    }
    let reads = crate::index::var_uses(value);
    let names = custom_properties(value).len();
    (reads.len() == names).then(|| reads.iter().map(|r| slice(value, r.span)).collect())
}

fn slice(text: &str, span: Span) -> &str {
    &text[span.start..span.end]
}

/// Whether `property` is known to take `value`, which holds no `var()`. Lightning CSS reads what it
/// doesn't know, in a property it does, as unparsed, and a length without its unit, which browsers
/// drop, as one in `px`.
fn takes(property: &str, value: &str) -> bool {
    let Ok(parsed) = Parsed::parse_string(PropertyId::from(property), value, ParserOptions::default()) else {
        return false;
    };
    let px = |css: &str| css.to_ascii_lowercase().matches("px").count();
    !matches!(parsed, Parsed::Unparsed(_) | Parsed::Custom(_))
        && parsed.value_to_css_string(PrinterOptions::default()).is_ok_and(|css| px(&css) <= px(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What [`plan`] writes out of the files `sources`, as `name: value` lines in order.
    fn planned(sources: &[&str]) -> String {
        let files: Vec<(PathBuf, String)> =
            sources.iter().enumerate().map(|(i, s)| (PathBuf::from(format!("{i}.ccss")), s.to_string())).collect();
        let mut lines: Vec<String> =
            plan(&files, &References::default()).into_iter().map(|(name, value)| format!("{name}: {value}")).collect();
        lines.sort();
        lines.join("\n")
    }

    const CARD: &str = ".card { @inject { background; } }";

    #[test]
    fn a_variable_every_variant_sets_alike_is_written_out() {
        let themes = "@palette[light] { --accent: red; --card-background: var(--accent); }
            @palette[dark] { --accent: blue; --card-background: var(--accent); }";
        assert_eq!(planned(&[CARD, themes]), "--card-background: var(--accent)");
    }

    #[test]
    fn a_variable_the_variants_set_apart_stays() {
        assert_eq!(planned(&[CARD, "@palette[light] { --card-background: red; } @palette[dark] { --card-background: blue; }"]), "");
        // One variant of the axis doesn't set it.
        assert_eq!(planned(&[CARD, "@palette[light] { --card-background: red; } @palette[dark] { --other: blue; }"]), "");
        // A constant a variant overrides.
        assert_eq!(planned(&[CARD, "@constants { --card-background: red; } @palette[dark] { --card-background: blue; }"]), "");
    }

    #[test]
    fn a_constant_and_an_unfilled_variable_are_written_out() {
        assert_eq!(planned(&[CARD, "@constants { --card-background: red; }"]), "--card-background: red");
        assert_eq!(planned(&[CARD, "@constants[palette] { --card-background: red; }"]), "--card-background: red");
        assert_eq!(planned(&[CARD, "@palette[light] { --card-background: unset; }"]), "--card-background: unset");
    }

    #[test]
    fn a_variable_named_elsewhere_stays() {
        let themes = "@palette[light] { --card-background: red; }";
        assert_eq!(planned(&[CARD, themes]), "--card-background: red");
        for other in [
            ".other { color: var(--card-background); }",
            ".other { --card-background: blue; }",
            "@property --card-background;",
            "@media print { :root { --card-background: white; } }",
            "@palette[dim] { --shade: var(--card-background); }",
        ] {
            assert_eq!(planned(&[CARD, themes, other]), "", "{other}");
        }
        // A comment names nothing.
        assert_eq!(planned(&[CARD, themes, "/* --card-background: blue; */ .other { color: red; }"]), "--card-background: red");
    }

    #[test]
    fn a_value_that_reads_a_variable_set_below_the_root_stays() {
        let themes = "@palette[light] { --accent: red; --card-background: var(--accent); }";
        assert_eq!(planned(&[CARD, themes]), "--card-background: var(--accent)");
        assert_eq!(planned(&[CARD, themes, ":root { --accent: blue; }"]), "--card-background: var(--accent)");
        assert_eq!(planned(&[CARD, themes, "@property --accent <color>: red;"]), "--card-background: var(--accent)");
        for other in [
            ".other { --accent: blue; }",
            ":root.dim { --accent: blue; }",
            "@property --accent;",
            "@property --accent { syntax: \"<color>\"; inherits: false; initial-value: red; }",
        ] {
            assert_eq!(planned(&[CARD, themes, other]), "", "{other}");
        }
    }

    #[test]
    fn a_value_that_depends_on_where_its_written_stays() {
        for value in ["inherit", "initial", "url(paper.png)", "attr(data-x type(<color>))", "--tint(red)", "image-set(\"a.png\" 1x)"] {
            assert_eq!(planned(&[CARD, &format!("@constants {{ --card-background: {value}; }}")]), "", "{value}");
        }
    }

    #[test]
    fn a_value_its_property_doesnt_take_stays() {
        assert_eq!(planned(&[CARD, "@constants { --card-background: 12px solid; }"]), "");
        assert_eq!(planned(&[".card { @inject { width; } }", "@constants { --card-width: 12; }"]), "");
    }
}
