//! The class names of a scoped project's files.
//!
//! With `"resolution": "scoped"` two files may each have a class of one name, and both can be on one
//! page. So a class is written as its name and its file's tag ([`tag`]): `.title` of one file is
//! `.title_rwJfCZ`, of another `.title_x07Lqe`. A selector's class is the file's own, or that of a file
//! it imports; one that's neither, such as a `.dark` the app puts on the page, is written as it is.
//!
//! [`Names`] puts the names in once a file is checked, before its rules and class lists are made.
//! Errors, exports and `@inject` variables have the name as the source has it.

use crate::ast::{CssRule, MediaBlock, PseudoSelectorBlock, Span};
use crate::lower::{interned, ResolvedAtBlock, ResolvedComponent, ResolvedNestedCssRule};
use crate::module_loader::ImportRegistry;
use crate::prod::{rename, rename_selector};
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

/// A component's classes, its options' and compounds' too, each with the name it's written with.
pub type Written = Arc<[(Arc<str>, Arc<str>)]>;

/// What the classes a file can name are written with.
pub struct Names {
    /// Its own.
    own: HashMap<Arc<str>, Arc<str>>,
    /// Those of the files it imports.
    imported: HashMap<Arc<str>, Arc<str>>,
}

impl Names {
    /// The names in the file at `path`, whose own components are `components`.
    pub fn new(path: &Path, components: &[ResolvedComponent<'_>], imports: &ImportRegistry) -> Self {
        let tag = tag(path);
        let own = components
            .iter()
            .flat_map(classes)
            .map(|class| (Arc::from(class), format!("{class}_{tag}").into()))
            .collect();
        Names { own, imported: imports.written().cloned().collect() }
    }

    /// The names of `component`'s classes, one of the file's own.
    pub fn of(&self, component: &ResolvedComponent<'_>) -> Written {
        classes(component).filter_map(|class| self.own.get_key_value(class)).map(|(k, v)| (k.clone(), v.clone())).collect()
    }

    /// `component`, one of the file's own or an outside class it composes, with the names in. An
    /// imported class in a `@compose` keeps the name the registry has it by.
    pub fn component<'a>(&self, component: &ResolvedComponent<'a>) -> ResolvedComponent<'a> {
        let mut c = component.clone();
        self.class(&mut c.scoped_name);
        self.composed(&mut c.base_composed, &mut c.compose_spans);
        self.states(&mut c.pseudo_blocks);
        self.nested(&mut c.nested_css_rules);
        self.at_blocks(&mut c.media_queries);
        for option in c.variants.values_mut().flat_map(|options| options.values_mut()) {
            self.class(&mut option.scoped_class);
            self.composed(&mut option.composed, &mut option.compose_spans);
            self.states(&mut option.conditional_blocks);
            self.nested(&mut option.nested_css_rules);
            self.at_blocks(&mut option.media_queries);
        }
        for compound in &mut c.compound_variants {
            self.class(&mut compound.scoped_class);
            self.states(&mut compound.conditional_blocks);
            self.nested(&mut compound.nested_css_rules);
            self.at_blocks(&mut compound.media_queries);
        }
        c
    }

    /// A top-level rule with the names in.
    pub fn css_rule<'a>(&self, rule: &CssRule<'a>) -> CssRule<'a> {
        let mut rule = rule.clone();
        if !rule.selector.trim_start().starts_with('@') {
            self.borrowed(&mut rule.selector);
        }
        rule
    }

    /// A top-level at-rule block with the names in.
    pub fn media<'a>(&self, block: &MediaBlock<'a>) -> MediaBlock<'a> {
        MediaBlock { body: self.css(&block.body), ..block.clone() }
    }

    /// CSS written as it is, with the names in.
    pub fn css(&self, css: &str) -> Cow<'static, str> {
        rename(css, &mut |class| self.name(class), &mut |_| None).into()
    }

    /// What `class` is written with in a selector, if not as it is.
    fn name(&self, class: &str) -> Option<String> {
        self.own.get(class).or_else(|| self.imported.get(class)).map(|name| name.to_string())
    }

    fn class(&self, class: &mut String) {
        if let Some(name) = self.own.get(class.as_str()) {
            *class = name.to_string();
        }
    }

    fn composed(&self, tokens: &mut [String], spans: &mut HashMap<String, Span>) {
        for token in tokens {
            if let Some(at) = spans.remove(token.as_str()) {
                self.class(token);
                spans.insert(token.clone(), at);
            } else {
                self.class(token);
            }
        }
    }

    fn states(&self, blocks: &mut [PseudoSelectorBlock<'_>]) {
        for block in blocks {
            self.borrowed(&mut block.selector);
        }
    }

    fn nested(&self, rules: &mut [ResolvedNestedCssRule<'_>]) {
        for rule in rules {
            rule.css_selector = rename_selector(&rule.css_selector, &mut |class| self.name(class));
        }
    }

    fn at_blocks(&self, blocks: &mut [ResolvedAtBlock<'_>]) {
        for block in blocks {
            self.states(&mut block.pseudo_blocks);
            self.nested(&mut block.nested_css_rules);
        }
    }

    fn borrowed(&self, selector: &mut &str) {
        let renamed = rename_selector(selector, &mut |class| self.name(class));
        if renamed != *selector {
            *selector = interned(renamed);
        }
    }
}

/// A component's classes: its own, its options' and its compounds'.
fn classes<'c>(c: &'c ResolvedComponent<'_>) -> impl Iterator<Item = &'c str> {
    let options = c.variants.values().flat_map(|options| options.values()).map(|o| o.scoped_class.as_str());
    let compounds = c.compound_variants.iter().map(|x| x.scoped_class.as_str());
    std::iter::once(c.scoped_name.as_str()).chain(options).chain(compounds)
}

/// What ends the names of a file's classes, after a `_`: six characters hashed from its package's name and
/// its path in the package, so they're the same on every machine. In no package, its path from its
/// `ccss.json`'s folder; with neither, its whole path.
fn tag(path: &Path) -> String {
    let path = crate::paths::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let (root, package) = match crate::paths::package(path.parent().unwrap_or(&path)) {
        Some(package) => (package.folder.clone(), package.name.clone()),
        None => {
            let config = crate::references::nearest_config(&path);
            (config.as_deref().and_then(Path::parent).unwrap_or(Path::new("")).to_path_buf(), String::new())
        }
    };
    let inside = path.strip_prefix(&root).unwrap_or(&path);
    crate::atomize::encode_base62_6(seahash::hash(format!("{package}\0{}", inside.display()).as_bytes()))
}
