//! Project symbol inventory the language server completes against.
//!
//! Two lists are collected per file and unioned across the project: declared
//! custom properties (`--name:` declarations) and theme axes with their variants.
//! The component class names come from the project's lowering ([`merge`]). Static
//! CSS vocabulary (property names, pseudo-classes, global keywords) lives in
//! [`crate::css_vocab`].
//!
//! The incremental project caches each file's lists next to its lowered IR and
//! refreshes only those of the files that changed.

use crate::CCSSDocument;
use std::collections::{BTreeMap, BTreeSet};

/// Symbols collected from a single `.ccss` file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileSymbols {
    /// Declared custom properties (with the leading `--`), e.g. `--button-color`.
    pub custom_props: Vec<String>,
    /// `(axis, variant)` pairs declared via `@<axis>[<variant>]` theme blocks.
    pub axes: Vec<(String, String)>,
}

/// The whole-project symbol inventory: unioned, de-duplicated, sorted for stable
/// completion output.
#[derive(Debug, Clone, Default)]
pub struct ProjectSymbols {
    /// Top-level component class names (the importable `*Styles` resolvers), the
    /// targets a bare `@compose { … }` token resolves to.
    pub components: Vec<String>,
    /// Every declared custom property across the project, for `var(--…)`.
    pub custom_props: Vec<String>,
    /// `axis -> sorted variants`, for `@<axis>[<variant>]` completion.
    pub axes: Vec<(String, Vec<String>)>,
}

/// Collect the per-file symbol lists. `src` is scanned lexically for custom-prop
/// declarations; theme axes are read from the already-parsed document.
pub fn file_symbols(src: &str, doc: &CCSSDocument<'_>) -> FileSymbols {
    FileSymbols {
        custom_props: custom_props_in(src),
        axes: doc
            .themes
            .iter()
            .map(|t| (t.axis.to_string(), t.variant.to_string()))
            .collect(),
    }
}

/// Scan source text for custom-property *declarations* and return their names
/// (with the leading `--`), sorted and de-duplicated.
///
/// A declaration is `--<ident>` followed by optional inline whitespace then `:`.
/// `var(--x)` usages never match — a usage is followed by `)`, `,`, or whitespace
/// before any `:`, never the `:` itself. The scan is lexical, so it finds
/// custom props wherever they're declared: components, `:root`, `@constants`, and the
/// `@<axis>[<variant>]` theme blocks (which is where `@inject`'s minted
/// `--<component>-<prop>` vars live once theme-sync has populated them).
pub fn custom_props_in(src: &str) -> Vec<String> {
    let bytes = src.as_bytes();
    let mut out = BTreeSet::new();
    let mut i = 0;
    while i + 2 < bytes.len() {
        if bytes[i] == b'-' && bytes[i + 1] == b'-' && is_ident_start(bytes[i + 2]) {
            let start = i;
            let mut j = i + 2;
            while j < bytes.len() && is_ident_byte(bytes[j]) {
                j += 1;
            }
            // Optional inline whitespace, then a `:` makes it a declaration.
            let mut k = j;
            while k < bytes.len() && (bytes[k] == b' ' || bytes[k] == b'\t') {
                k += 1;
            }
            if k < bytes.len() && bytes[k] == b':' {
                out.insert(src[start..j].to_string());
            }
            i = j;
        } else {
            i += 1;
        }
    }
    out.into_iter().collect()
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

/// Merge per-file symbol lists plus the project-wide component name set into a
/// single sorted [`ProjectSymbols`].
pub fn merge<'a>(
    components: impl IntoIterator<Item = &'a String>,
    files: impl IntoIterator<Item = &'a FileSymbols>,
) -> ProjectSymbols {
    let mut comps: BTreeSet<String> = BTreeSet::new();
    comps.extend(components.into_iter().cloned());

    let mut props: BTreeSet<String> = BTreeSet::new();
    let mut axes: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for f in files {
        props.extend(f.custom_props.iter().cloned());
        for (axis, variant) in &f.axes {
            axes.entry(axis.clone()).or_default().insert(variant.clone());
        }
    }

    ProjectSymbols {
        components: comps.into_iter().collect(),
        custom_props: props.into_iter().collect(),
        axes: axes
            .into_iter()
            .map(|(a, vs)| (a, vs.into_iter().collect()))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_declarations_not_usages() {
        let src = ".a { color: var(--accent); --local-x: 4px; }\n\
                   @palette[dark] { --button-color: red; --color-accent: blue; }";
        assert_eq!(
            custom_props_in(src),
            vec![
                "--button-color".to_string(),
                "--color-accent".to_string(),
                "--local-x".to_string(),
            ]
        );
    }

    #[test]
    fn ignores_bare_var_usage() {
        // No declaration here — only a usage — so nothing is collected.
        assert!(custom_props_in(".a { box-shadow: var(--shadow-1); }").is_empty());
    }

    #[test]
    fn dedups_and_sorts() {
        let src = "--b: 1; --a: 2; --b: 3;";
        assert_eq!(custom_props_in(src), vec!["--a".to_string(), "--b".to_string()]);
    }

    #[test]
    fn handles_whitespace_before_colon() {
        assert_eq!(custom_props_in("--x  : 1;"), vec!["--x".to_string()]);
    }

    #[test]
    fn merge_unions_axes_and_props() {
        let f1 = FileSymbols {
            custom_props: vec!["--a".into()],
            axes: vec![("palette".into(), "dark".into())],
        };
        let f2 = FileSymbols {
            custom_props: vec!["--b".into(), "--a".into()],
            axes: vec![("palette".into(), "light".into())],
        };
        let comps = vec!["button".to_string(), "switch".to_string()];
        let m = merge(&comps, [&f1, &f2]);
        assert_eq!(m.components, vec!["button", "switch"]);
        assert_eq!(m.custom_props, vec!["--a", "--b"]);
        assert_eq!(m.axes, vec![("palette".to_string(), vec!["dark".into(), "light".into()])]);
    }
}
