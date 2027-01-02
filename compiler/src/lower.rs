use crate::{AstNode, CCSSDocument, CCSSRuleSet};
use crate::ast::{
    ComposeBlock, CompoundSelector, MediaQuery, NestedCssRule, NestedRecord, Property,
    PseudoSelectorBlock, Span, VariantsBlock,
};
use crate::outside;
use crate::references::References;
use indexmap::IndexMap;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::sync::{LazyLock, Mutex, PoisonError};

/// `text`, kept until the process ends, once however often it's asked for: a minted
/// `var(--…)` value, which the lowered IR borrows. A long-lived process (the language server,
/// the dev daemon) lowers a file again at each change; one copy of each distinct value keeps
/// that from growing with the number of changes, only with the number of distinct values.
pub(crate) fn interned<'a>(text: String) -> &'a str {
    static KEPT: LazyLock<Mutex<HashSet<&'static str>>> = LazyLock::new(Default::default);
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(&kept) = kept.get(text.as_str()) {
        return kept;
    }
    let text: &'static str = Box::leak(text.into_boxed_str());
    kept.insert(text);
    text
}

/// What an `@inject` sets its property to: the variable it mints, or the variable's value where the
/// build writes that out ([`crate::inline`]).
fn minted<'a>(var_name: &str) -> &'a str {
    crate::inline::value(var_name).unwrap_or_else(|| interned(format!("var({var_name})")))
}

// ── Output types ──────────────────────────────────────────────────────────────

#[derive(Debug)]
pub struct ResolvedDocument<'a> {
    pub components: Vec<ResolvedComponent<'a>>,
}

/// One CSS variable minted by an `@inject`. The registry of these (one per
/// injected property, per scope) is what the theme-sync step consumes to
/// populate the per-variant `@<axis>[variant]` blocks: `property` routes the
/// token to its axis (via `ccss.json`), `component` groups it under its class,
/// and `var_name` is written verbatim as `--…: unset;`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InjectedToken {
    /// The minted variable name, e.g. `--button-variant-secondary-color`.
    pub var_name: String,
    /// The CSS property the token themes, e.g. `color`.
    pub property: String,
    /// The scoped component the token belongs to, e.g. `button` (or `switch-control`).
    pub component: String,
    /// Sub-group within the component for theme-sync's headers: `Some("variant - caution")`
    /// for a variant inject, `None` for base/pseudo injects (rendered under `/* button */`).
    pub group: Option<String>,
    /// The `@inject` block that mints it, in its file's source: where the editor finds the
    /// variable a property in that block is set to.
    pub block: Span,
}

/// How a component's `*Styles` export should be emitted by downstream codegen.
///
/// Decided once, here in the IR, so every consumer (prod TS, dev TS, `.d.ts`,
/// editor tooling) agrees on the exported shape.
///
///   * `Static`  — the class declares no variants and needs no runtime
///     selection; its full class string is known at build time, so it is
///     emitted as a plain `string` constant.
///   * `Variant` — the class declares one or more variants (or compound
///     variants); resolving its class string requires the caller's props, so
///     it is emitted as a resolver function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClassEmissionMode {
    Static,
    Variant,
}

#[derive(Debug, Clone)]
pub struct ResolvedComponent<'a> {
    pub selector: &'a str,
    pub scoped_name: String,
    /// Composed class tokens from root-level `@compose` blocks, in source order.
    /// Their classes come before the component's own in its class string.
    pub base_composed: Vec<String>,
    /// Where each of `base_composed` is last written: its rules sit there, and an error about the
    /// token is said there.
    pub compose_spans: HashMap<String, Span>,
    pub base_properties: Vec<Property<'a>>,
    pub pseudo_blocks: Vec<PseudoSelectorBlock<'a>>,
    /// `@media` / `@supports` / `@container` blocks written in the component body.
    pub media_queries: Vec<ResolvedAtBlock<'a>>,
    /// variant_name → option_name → ResolvedOption (insertion order preserved)
    pub variants: IndexMap<&'a str, IndexMap<&'a str, ResolvedOption<'a>>>,
    pub compound_variants: Vec<ResolvedCompound<'a>>,
    /// Nested CSS rules (combinators, element names, etc.) whose selectors have
    /// been resolved against this component's CSS selector. Production atomizes one
    /// only if it selects the component's own element ([`crate::atomize`]).
    pub nested_css_rules: Vec<ResolvedNestedCssRule<'a>>,
    pub span: Span,
}

impl ResolvedComponent<'_> {
    /// Whether nothing is written in it, as in one made for a class that's only nested
    /// ([`synthesize_missing_identities`]).
    pub fn is_empty(&self) -> bool {
        self.base_composed.is_empty()
            && self.base_properties.is_empty()
            && self.pseudo_blocks.is_empty()
            && self.media_queries.is_empty()
            && self.variants.is_empty()
            && self.compound_variants.is_empty()
            && self.nested_css_rules.is_empty()
    }

    /// Classify this component as a static (string) or variant (function) export.
    ///
    /// A component is `Static` only when it declares no variants and no compound
    /// variants — the two sources of runtime selection. Everything else
    /// (base properties, pseudo blocks, nested rules, composed tokens, scoped
    /// `@media`) resolves to a fixed class string at build time and does not
    /// require a resolver.
    pub fn emission_mode(&self) -> ClassEmissionMode {
        if self.variants.is_empty() && self.compound_variants.is_empty() {
            ClassEmissionMode::Static
        } else {
            ClassEmissionMode::Variant
        }
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedOption<'a> {
    pub scoped_class: String,
    /// Composed class tokens from `@compose` blocks inside this variant option, in source order.
    /// Their classes come before the option's own in its class string.
    pub composed: Vec<String>,
    /// Where each of `composed` is last written, as in [`ResolvedComponent::compose_spans`].
    pub compose_spans: HashMap<String, Span>,
    pub properties: Vec<Property<'a>>,
    pub conditional_blocks: Vec<PseudoSelectorBlock<'a>>,
    pub nested_css_rules: Vec<ResolvedNestedCssRule<'a>>,
    /// `@media` / `@supports` / `@container` blocks written in the option.
    pub media_queries: Vec<ResolvedAtBlock<'a>>,
    pub span: Span,
}

/// An at-rule block (`@media`, `@supports`, `@container`) of a component or a variant option,
/// lowered: its declarations and state blocks as written, its other selectors
/// resolved against the enclosing block's selector. Among the enclosing block's
/// rules of the same specificity, its rules count where the at-rule block is
/// written ([`crate::order`]).
#[derive(Debug, Clone)]
pub struct ResolvedAtBlock<'a> {
    /// The at-rules around the block, outermost first, keyword included.
    pub at: Vec<&'a str>,
    pub properties: Vec<Property<'a>>,
    pub pseudo_blocks: Vec<PseudoSelectorBlock<'a>>,
    pub nested_css_rules: Vec<ResolvedNestedCssRule<'a>>,
    /// `@compose` blocks in the at-rule block: [`inline_contextual_composes`] copies the composed
    /// classes' declarations into `properties` where each is written, and empties this.
    pub compose_blocks: Vec<ComposeBlock<'a>>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ResolvedCompound<'a> {
    pub selectors: Vec<CompoundSelector<'a>>,
    pub scoped_class: String,
    pub properties: Vec<Property<'a>>,
    /// State blocks written in the compound: `.base.compound:hover`.
    pub conditional_blocks: Vec<PseudoSelectorBlock<'a>>,
    /// Nested rules, resolved against `.base.compound`.
    pub nested_css_rules: Vec<ResolvedNestedCssRule<'a>>,
    /// `@media` / `@supports` / `@container` blocks written in the compound.
    pub media_queries: Vec<ResolvedAtBlock<'a>>,
    pub span: Span,
}

/// A nested CSS rule whose selector has been resolved against the parent
/// component's CSS selector.
#[derive(Debug, Clone)]
pub struct ResolvedNestedCssRule<'a> {
    pub css_selector: String,
    pub properties: Vec<Property<'a>>,
    /// `@compose` tokens to inline into this rule (contextual compose), each with where it's
    /// written. [`inline_contextual_composes`] copies the composed components' base properties
    /// into `properties` and empties this.
    pub composed: Vec<(String, Span)>,
    pub span: Span,
}

// ── Error type ────────────────────────────────────────────────────────────────

#[derive(Debug)]
pub struct LowerError {
    pub message: String,
    pub span: Span,
}

impl fmt::Display for LowerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

// ── Name helpers ──────────────────────────────────────────────────────────────

pub(crate) fn base_name(selector: &str) -> &str {
    selector.trim_start_matches(['.', '#'])
}

/// Derive a theme-token suffix from a pseudo/attribute selector:
/// `&:hover` → `hover`, `:focus-visible` → `focus-visible`, `&[data-pressed]`
/// → `data-pressed`. Alphanumerics and hyphens are kept (lowercased); every
/// other run of characters (`&`, `:`, `[`, `]`, `=`, quotes, spaces) collapses
/// to a single hyphen, and leading/trailing hyphens are trimmed.
fn pseudo_suffix(selector: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in selector.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if ch == '-' || ch == '_' {
            out.push('-');
            prev_dash = false;
        } else if !out.is_empty() && !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

/// Fold any `@inject` blocks inside a pseudo/attribute block into synthesized
/// `var()` properties, minting `--<component>-<prop>[-<option>]-<pseudo>` and
/// recording each token. Injected vars are placed before the block's explicit
/// declarations so an explicit value still wins the cascade.
/// `variant`: `Some((group, option))` when this pseudo block sits inside a variant
/// option (e.g. `("variant", "caution")`), `None` for a base-level pseudo.
fn fold_pseudo_injects<'a>(
    block: &mut PseudoSelectorBlock<'a>,
    component: &str,
    variant: Option<(&str, &str)>,
    tokens: &mut Vec<InjectedToken>,
) {
    if block.inject_blocks.is_empty() {
        return;
    }
    let suffix = pseudo_suffix(block.selector);
    let mut injected: Vec<Property<'a>> = Vec::new();
    for ib in &block.inject_blocks {
        for &prop in &ib.properties {
            let (var_name, group) = match variant {
                Some((vname, opt)) => (
                    format!("--{}-{}-{}-{}-{}", component, vname, opt, prop, suffix),
                    Some(format!("{vname} - {opt}")),
                ),
                None => (format!("--{}-{}-{}", component, prop, suffix), None),
            };
            let value: &'a str = minted(&var_name);
            tokens.push(InjectedToken {
                var_name,
                property: prop.to_string(),
                component: component.to_string(),
                group,
                block: ib.span,
            });
            injected.push(Property { key: prop, value, important: false, span: ib.span });
        }
    }
    injected.append(&mut block.properties);
    block.properties = injected;
}

/// The selectors of a list, each trimmed (`&:hover, [data-pressed]`).
fn split_selectors_top_level(sel: &str) -> Vec<&str> {
    crate::layers::split_top_level(sel, ',').into_iter().map(str::trim).collect()
}

/// Resolve a single (non-comma) selector against the parent CSS selector.
///
/// Cases:
///   `& > ul` / `& + &`  → all `&` replaced with parent  (handles every position)
///   `+ p` / `> li`       → `<parent> + p`  (leading combinator — implicit `&`)
///   `[attr]` / `:ps`     → `<parent>[attr]`  (direct modifier, no space)
///   `.parent > ul`       → `.parent > ul`    (fully qualified — emitted as-is)
///   `ul`                 → `<parent> ul`     (relative descendant)
fn resolve_single_selector(parent_css: &str, sel: &str) -> String {
    let sel = sel.trim();
    if sel.contains('&') {
        // Replace ALL occurrences — handles `& + &`, `.foo &`, `& > & > *`, etc.
        sel.replace('&', parent_css)
    } else if matches!(sel.as_bytes().first(), Some(b'+' | b'>' | b'~')) {
        // Leading combinator (`+ p`, `> li`, `~ span`) — the CSS nesting spec
        // prepends an implicit `&`, so this is `<parent> <combinator> rest`.
        format!("{} {}", parent_css, sel)
    } else if sel.starts_with('[') || sel.starts_with(':') {
        // Attribute selector ([attr]) or pseudo (:hover) without & — append directly,
        // consistent with cond_sel_block behavior and CSS nesting spec.
        format!("{}{}", parent_css, sel)
    } else if is_absolute_wrt(sel, parent_css) {
        sel.to_string()
    } else {
        format!("{} {}", parent_css, sel)
    }
}

/// Resolve a CSS selector (which may be comma-separated) against the parent.
/// Each comma-separated part is expanded independently, then rejoined with ",\n".
fn resolve_css_selector(parent_css: &str, sel: &str) -> String {
    let sel = sel.trim();
    let parts = split_selectors_top_level(sel);
    if parts.len() == 1 {
        resolve_single_selector(parent_css, parts[0])
    } else {
        parts
            .iter()
            .map(|part| resolve_single_selector(parent_css, part))
            .collect::<Vec<_>>()
            .join(",\n")
    }
}

/// Recursively lower a `NestedCssRule` into flat `ResolvedNestedCssRule`s, without the comments in
/// its selector: what's in one isn't the selector's, a comma, an `&` or a `::before` as little as
/// a class.
/// Each child is resolved relative to this rule's resolved selector so that
/// arbitrary-depth nesting produces the correct CSS selectors.
///
/// Validates each expanded selector part and pushes a `LowerError` (with the
/// original selector and parent for context) when a dangling combinator or empty
/// part is detected, so the error is caught before reaching the CSS compiler.
fn lower_nested_css_rule<'a>(
    parent_css: &str,
    nr: NestedCssRule<'a>,
    out: &mut Vec<ResolvedNestedCssRule<'a>>,
    errors: &mut Vec<LowerError>,
    owner: &str,
    tokens: &mut Vec<InjectedToken>,
) {
    let original_sel = &outside::without_comments(nr.selector);
    let css_selector = resolve_css_selector(parent_css, original_sel);

    for part in split_selectors_top_level(&css_selector) {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            errors.push(LowerError {
                message: format!(
                    "empty selector part after expansion \
                     (original: {:?}, parent: {:?})",
                    original_sel, parent_css
                ),
                span: nr.span,
            });
        } else if matches!(trimmed.as_bytes().last(), Some(&b'>') | Some(&b'+') | Some(&b'~')) {
            errors.push(LowerError {
                message: format!(
                    "dangling combinator in selector {:?} expanded from {:?} under {:?}",
                    trimmed, original_sel, parent_css
                ),
                span: nr.span,
            });
        }
    }

    // @inject inside a descendant rule (e.g. `svg { @inject { width } }`) mints a
    // var scoped to the resolved selector (`--button-svg-width`) and emits it as a
    // property; the token is registered under the owning component for theme-sync.
    let mut properties: Vec<Property<'a>> = Vec::new();
    if !nr.inject_blocks.is_empty() {
        let scope = pseudo_suffix(&css_selector);
        for ib in &nr.inject_blocks {
            for &prop in &ib.properties {
                let var_name = format!("--{}-{}", scope, prop);
                let value: &'a str = minted(&var_name);
                tokens.push(InjectedToken {
                    var_name,
                    property: prop.to_string(),
                    component: owner.to_string(),
                    group: None,
                    block: ib.span,
                });
                properties.push(Property { key: prop, value, important: false, span: ib.span });
            }
        }
    }
    properties.extend(nr.properties);
    out.push(ResolvedNestedCssRule {
        css_selector: css_selector.clone(),
        properties,
        composed: Vec::new(),
        span: nr.span,
    });
    for child in nr.children {
        if !check_at_rule_fallback(&child, errors) {
            lower_nested_css_rule(&css_selector, child, out, errors, owner, tokens);
        }
    }
}

/// Return true when `sel` starts with `parent` followed by a CSS boundary
/// character (space, combinator, pseudo, attribute, class, or id sigil).
/// Prevents false matches like `.list` matching `.list-box`.
fn is_absolute_wrt(sel: &str, parent: &str) -> bool {
    if !sel.starts_with(parent) {
        return false;
    }
    match sel.as_bytes().get(parent.len()) {
        None => true, // exact match
        Some(&b) => matches!(b, b' ' | b'>' | b'+' | b'~' | b':' | b'[' | b'.' | b'#'),
    }
}

fn scoped_class(selector: &str, variant: &str, option: &str) -> String {
    format!("{}--{}-{}", base_name(selector), variant, option)
}

fn compound_scoped_class(selector: &str, pairs: &[(&str, &str)]) -> String {
    let parts: String = pairs
        .iter()
        .map(|(v, o)| format!("--{}-{}", v, o))
        .collect();
    format!("{}{}", base_name(selector), parts)
}

/// Lower an at-rule block written in a block whose selector is `parent_css` (a
/// component's `.button`, an option's `.button--size-l`).
fn lower_at_block<'a>(
    mq: MediaQuery<'a>,
    parent_css: &str,
    owner: &str,
    errors: &mut Vec<LowerError>,
    tokens: &mut Vec<InjectedToken>,
) -> ResolvedAtBlock<'a> {
    let place = format!("`{}`", mq.at.last().copied().unwrap_or("@media"));
    check_declarations_only(&mq.pseudo_blocks, &place, errors);
    let mut nested_css_rules = Vec::new();
    for nr in mq.nested_css_rules {
        if !check_at_rule_fallback(&nr, errors) {
            lower_nested_css_rule(parent_css, nr, &mut nested_css_rules, errors, owner, tokens);
        }
    }
    ResolvedAtBlock {
        at: mq.at,
        properties: mq.properties,
        pseudo_blocks: mq.pseudo_blocks,
        nested_css_rules,
        compose_blocks: mq.compose_blocks,
        span: mq.span,
    }
}

/// State blocks in an at-rule block or a compound hold declarations only.
fn check_declarations_only(blocks: &[PseudoSelectorBlock<'_>], place: &str, errors: &mut Vec<LowerError>) {
    for b in blocks {
        let what = if !b.inject_blocks.is_empty() {
            Some("@inject")
        } else if !b.compose_blocks.is_empty() {
            Some("@compose")
        } else if !b.nested_records.is_empty() {
            Some("a nested class")
        } else {
            None
        };
        if let Some(what) = what {
            errors.push(LowerError {
                message: format!(
                    "{what} inside a state block inside {place} is not supported; \
                     only declarations are"
                ),
                span: b.span,
            });
        }
    }
}

/// Detect when an at-rule block failed to parse and fell through to `nested_css_rule`.
/// Returns `true` and pushes a diagnostic if the selector matches a known at-rule keyword.
fn check_at_rule_fallback(rule: &NestedCssRule<'_>, errors: &mut Vec<LowerError>) -> bool {
    let (trimmed, span) = (rule.selector.trim(), rule.span);
    let of_defaults = |r: &&NestedCssRule<'_>| r.selector.starts_with("@default");
    let in_variants = trimmed == "@variants";
    let defaults = rule.children.iter().filter(|_| in_variants).chain([rule]).find(of_defaults);
    if let Some(defaults) = defaults {
        errors.push(LowerError {
            message: format!(
                "`{}` isn't part of ccss: a variant left out of a call applies none of its options, \
                 so the look without it goes in the class itself",
                defaults.selector.trim()
            ),
            span: defaults.span,
        });
        true
    } else if trimmed == "@variants" || trimmed.starts_with("@variants ") {
        errors.push(LowerError {
            message: "@variants block could not be parsed: each axis in it holds options, each \
                      written `<name> { … }`"
                .to_string(),
            span,
        });
        true
    } else if trimmed == "@compose" || trimmed.starts_with("@compose ") {
        errors.push(LowerError {
            message: "@compose block could not be parsed. Each entry must be one class token per \
                      statement. Use `focusRing; px-4;` instead of `focusRing px-4;`."
                .to_string(),
            span,
        });
        true
    } else if trimmed == "@layer" || trimmed.starts_with("@layer ") {
        errors.push(LowerError {
            message: format!(
                "`@layer` inside a rule isn't part of ccss: {}",
                crate::layers::owns_the_order()
            ),
            span,
        });
        true
    } else if trimmed == "@scope"
        || trimmed.starts_with("@scope ")
        || trimmed.starts_with("@scope(")
    {
        errors.push(LowerError {
            message: "`@scope` isn't supported yet".to_string(),
            span,
        });
        true
    } else if trimmed.starts_with('@') {
        // Any other at-rule would be written as a selector (`.button @container …`),
        // which is invalid CSS the browser drops whole.
        let keyword = trimmed.split(|c: char| c.is_whitespace() || c == '(').next().unwrap_or(trimmed);
        errors.push(LowerError {
            message: format!(
                "`{keyword}` is not supported here: a component, a variant option and a nested \
                 selector can hold `@media`, `@supports` and `@container` blocks, around \
                 declarations and selectors"
            ),
            span,
        });
        true
    } else {
        false
    }
}

/// Give every contextually-styled class an identity. A class targeted by a
/// descendant rule (e.g. `.nav-tree-item[data-expanded] .nav-tree-chevron`) needs
/// a component so a resolver puts its scoped class on the element. If that class
/// is defined at the top level, that component is it; otherwise an empty identity
/// component is synthesized, one for all the places the class is nested.
///
/// `known` says whether a name's identity is declared in another file the document's names are
/// resolved with: any of the project's, or, in scoped resolution, one it imports. Synthesizing one
/// here would mint a duplicate component, which trips the global uniqueness guard, or, in scoped
/// resolution, stands in for the imported one with nothing in it.
fn synthesize_missing_identities<'a>(
    components: &mut Vec<ResolvedComponent<'a>>,
    contextual_children: &[(String, &'a str, Span)],
    known: &dyn Fn(&str) -> bool,
) {
    let existing: HashSet<&str> = components.iter().map(|c| c.scoped_name.as_str()).collect();
    let to_add: Vec<(String, &'a str, Span)> = {
        let mut seen: HashSet<&str> = HashSet::new();
        contextual_children
            .iter()
            .filter(|(name, _, _)| {
                !existing.contains(name.as_str())
                    && !known(name.as_str())
                    && seen.insert(name.as_str())
            })
            .cloned()
            .collect()
    };
    for (name, selector, span) in to_add {
        components.push(ResolvedComponent {
            selector,
            scoped_name: name,
            base_composed: Vec::new(),
            compose_spans: HashMap::new(),
            base_properties: Vec::new(),
            pseudo_blocks: Vec::new(),
            media_queries: Vec::new(),
            variants: IndexMap::new(),
            compound_variants: Vec::new(),
            nested_css_rules: Vec::new(),
            span,
        });
    }
}

/// Whose rules: the component's own, or those of a variant option, by variant and option.
type Of = Option<(usize, usize)>;

/// The nested rules and the at-rule blocks written in a component, or in an option of it.
fn rules_of<'c, 'a>(
    c: &'c mut ResolvedComponent<'a>,
    of: Of,
) -> (&'c mut Vec<ResolvedNestedCssRule<'a>>, &'c mut Vec<ResolvedAtBlock<'a>>) {
    match of {
        None => (&mut c.nested_css_rules, &mut c.media_queries),
        Some((vi, oi)) => {
            let option = &mut c.variants[vi][oi];
            (&mut option.nested_css_rules, &mut option.media_queries)
        }
    }
}

/// A class nested in a component: the variant and option it's written in, if in one, what its
/// selector adds to the component's (`.button--size-l:hover`), the state its injected variables
/// are named by, and the class.
type NestedIn<'a> = (Option<(&'a str, &'a str)>, String, String, NestedRecord<'a>);

/// Resolve contextual `@compose` (collected as `composed` tokens on descendant
/// rules) by inlining the composed components' flattened base properties into the
/// rule. Runs after all components are lowered so the full graph is available.
///
/// Rules: only **local** components inline (imported/unknown → error, since their
/// raw properties aren't available); a composed component with its own
/// variants/compound/state styles is rejected (only context-free base inlines);
/// compose cycles are caught and reported. Composed properties go where the `@compose` is
/// written among the rule's declarations, as if written there: a declaration written after it
/// wins, one written before it loses.
///
/// Public so the whole-program build can run it ONCE over the merged component set
/// — that is what makes cross-file contextual `@compose` resolve (the composed
/// component may live in another file). Single-file lowering runs it internally.
///
/// Returns, for each error it pushes onto `errors`, in order, the index in `components` of the
/// component it's found in: in a merged set, the file to say it in.
pub fn inline_contextual_composes<'a>(
    components: &mut [ResolvedComponent<'a>],
    errors: &mut Vec<LowerError>,
) -> Vec<usize> {
    let first = errors.len();
    let mut owners = Vec::new();
    let index: HashMap<String, usize> = components
        .iter()
        .enumerate()
        .map(|(i, c)| (c.scoped_name.clone(), i))
        .collect();

    // Where a resolved property list gets spliced back in (phase 2).
    #[derive(Clone, Copy, PartialEq)]
    enum Target {
        Rule(Of, usize),                      // nested_css_rules[ri]
        PseudoBase(usize),                    // component.pseudo_blocks[pi]
        PseudoVariant(usize, usize, usize),   // variants[vi].options[oi].conditional_blocks[ci]
        AtBase(usize),                        // component.media_queries[mi]
        AtRule(Of, usize, usize),             // media_queries[mi].nested_css_rules[ri]
        AtVariant(usize, usize, usize),       // variants[vi].options[oi].media_queries[mi]
    }

    // Phase 1 (read-only): resolve composed tokens to a property list per site, with where
    // the `@compose` is written there.
    let mut resolutions: Vec<(usize, Target, usize, Vec<Property<'a>>)> = Vec::new();
    // Each token's errors are said where the token is written.
    let resolve = |tokens: Vec<(&str, Span)>, errors: &mut Vec<LowerError>| {
        let mut props: Vec<Property<'a>> = Vec::new();
        let mut stack: Vec<usize> = Vec::new();
        for (token, at) in tokens {
            resolve_compose_props(token, components, &index, &mut props, &mut stack, errors, at);
        }
        props
    };
    /// A block's tokens, each with where it's written.
    fn written<'b>(cb: &ComposeBlock<'b>) -> Vec<(&'b str, Span)> {
        cb.tokens.iter().copied().zip(cb.token_spans.iter().copied()).collect()
    }
    for (i, component) in components.iter().enumerate() {
        let before = errors.len();
        let options = component.variants.values().enumerate().flat_map(|(vi, options)| {
            options.values().enumerate().map(move |(oi, o)| (Some((vi, oi)), &o.nested_css_rules, &o.media_queries))
        });
        for (of, rules, at_blocks) in std::iter::once((None, &component.nested_css_rules, &component.media_queries)).chain(options) {
            // Contextual descendant rules (`.owner:hover .child { @compose }`).
            for (ri, rule) in rules.iter().enumerate() {
                for (t, at) in &rule.composed {
                    let props = resolve(vec![(t.as_str(), *at)], errors);
                    resolutions.push((i, Target::Rule(of, ri), at.start, props));
                }
            }
            // Descendant rules in at-rule blocks (a nested class's `@media`).
            for (mi, mq) in at_blocks.iter().enumerate() {
                for (ri, rule) in mq.nested_css_rules.iter().enumerate() {
                    for (t, at) in &rule.composed {
                        let props = resolve(vec![(t.as_str(), *at)], errors);
                        resolutions.push((i, Target::AtRule(of, mi, ri), at.start, props));
                    }
                }
            }
        }
        // The component's at-rule blocks (`@media (…) { @compose }`): by value, as a state's.
        for (mi, mq) in component.media_queries.iter().enumerate() {
            for cb in &mq.compose_blocks {
                let props = resolve(written(cb), errors);
                resolutions.push((i, Target::AtBase(mi), cb.span.start, props));
            }
        }
        // Component-level state blocks (`&[data-focus-visible] { @compose }`). A
        // state can't add a class, so the composed component's base props are copied
        // into the state rule (composition-by-value, not by-reference).
        for (pi, pb) in component.pseudo_blocks.iter().enumerate() {
            for cb in &pb.compose_blocks {
                let props = resolve(written(cb), errors);
                resolutions.push((i, Target::PseudoBase(pi), cb.span.start, props));
            }
        }
        // State blocks inside variant options (`action { &:hover { @compose } }`).
        for vi in 0..component.variants.len() {
            let (_, opts) = component.variants.get_index(vi).unwrap();
            for oi in 0..opts.len() {
                let (_, opt) = opts.get_index(oi).unwrap();
                for (ci, cb_block) in opt.conditional_blocks.iter().enumerate() {
                    for cb in &cb_block.compose_blocks {
                        let props = resolve(written(cb), errors);
                        resolutions.push((i, Target::PseudoVariant(vi, oi, ci), cb.span.start, props));
                    }
                }
                for (mi, mq) in opt.media_queries.iter().enumerate() {
                    for cb in &mq.compose_blocks {
                        let props = resolve(written(cb), errors);
                        resolutions.push((i, Target::AtVariant(vi, oi, mi), cb.span.start, props));
                    }
                }
            }
        }
        owners.resize(owners.len() + errors.len() - before, i);
    }
    debug_assert_eq!(owners.len(), errors.len() - first);

    // Phase 2 (mutate): splice each resolved list in where its `@compose` is written among the
    // site's declarations, as if written there (what follows it wins), and clear the consumed
    // compose source so it isn't re-applied or emitted. A site's lists come one after another,
    // in the order written.
    let mut resolutions = resolutions.into_iter().peekable();
    while let Some((i, target, pos, props)) = resolutions.next() {
        let mut lists = vec![(pos, props)];
        while let Some((_, _, pos, props)) = resolutions.next_if(|r| r.0 == i && r.1 == target) {
            lists.push((pos, props));
        }
        let site = match target {
            Target::Rule(of, ri) => {
                let rule = &mut rules_of(&mut components[i], of).0[ri];
                rule.composed.clear();
                &mut rule.properties
            }
            Target::PseudoBase(pi) => {
                let pb = &mut components[i].pseudo_blocks[pi];
                pb.compose_blocks.clear();
                &mut pb.properties
            }
            Target::PseudoVariant(vi, oi, ci) => {
                let (_, opts) = components[i].variants.get_index_mut(vi).unwrap();
                let (_, opt) = opts.get_index_mut(oi).unwrap();
                let cb_block = &mut opt.conditional_blocks[ci];
                cb_block.compose_blocks.clear();
                &mut cb_block.properties
            }
            Target::AtBase(mi) => {
                let mq = &mut components[i].media_queries[mi];
                mq.compose_blocks.clear();
                &mut mq.properties
            }
            Target::AtRule(of, mi, ri) => {
                let rule = &mut rules_of(&mut components[i], of).1[mi].nested_css_rules[ri];
                rule.composed.clear();
                &mut rule.properties
            }
            Target::AtVariant(vi, oi, mi) => {
                let (_, opts) = components[i].variants.get_index_mut(vi).unwrap();
                let (_, opt) = opts.get_index_mut(oi).unwrap();
                let mq = &mut opt.media_queries[mi];
                mq.compose_blocks.clear();
                &mut mq.properties
            }
        };
        // An at-rule block's declarations are ordered by where each is written
        // (`crate::order`): the copies are written where their `@compose` is.
        if matches!(target, Target::AtBase(_) | Target::AtVariant(..)) {
            for (pos, props) in &mut lists {
                for p in props {
                    p.span = Span { start: *pos, end: *pos };
                }
            }
        }
        let own = std::mem::take(site);
        let mut lists = lists.into_iter().peekable();
        for p in own {
            while let Some((_, props)) = lists.next_if(|(pos, _)| *pos < p.span.start) {
                site.extend(props);
            }
            site.push(p);
        }
        site.extend(lists.flat_map(|(_, props)| props));
    }
    owners
}

/// Append component `token`'s flattened base properties to `out`, in the order written: those of
/// each class it composes where its `@compose` is. Cycle- and error-guarded; see
/// [`inline_contextual_composes`].
fn resolve_compose_props<'a>(
    token: &str,
    components: &[ResolvedComponent<'a>],
    index: &HashMap<String, usize>,
    out: &mut Vec<Property<'a>>,
    stack: &mut Vec<usize>,
    errors: &mut Vec<LowerError>,
    span: Span,
) {
    let Some(&j) = index.get(token) else {
        // The nearest class, for a token written at `span` (not one a composed class composes).
        let names =
            components.iter().map(|c| c.scoped_name.as_str()).filter(|name| !outside::is_minted(name));
        let close = if stack.is_empty() { crate::checks::nearest(token, names) } else { None };
        let close = close.map_or(String::new(), |n| format!("; {}", crate::diag::did_you_mean(n)));
        errors.push(LowerError {
            message: format!(
                "@compose '{token}' in a state context: only local components can be inlined \
                 contextually (imported/unknown components are not supported here){close}"
            ),
            span,
        });
        return;
    };
    if stack.contains(&j) {
        errors.push(LowerError {
            message: format!("compose cycle through '{token}' in a contextual @compose"),
            span,
        });
        return;
    }
    let c = &components[j];
    let has: Vec<&str> = [
        ("variants", c.variants.is_empty() && c.compound_variants.is_empty()),
        ("state blocks", c.pseudo_blocks.is_empty()),
        ("at-rule blocks", c.media_queries.is_empty()),
        ("nested rules", c.nested_css_rules.is_empty()),
    ]
    .into_iter()
    .filter_map(|(what, none)| (!none).then_some(what))
    .collect();
    if !has.is_empty() {
        // One composed by the class written here is named with it.
        let through = stack.first().map_or(String::new(), |&first| {
            format!(", which '{}' composes,", components[first].scoped_name)
        });
        errors.push(LowerError {
            message: format!(
                "'{token}'{through} can't be composed here: in a state block, a nested rule or an \
                 at-rule block, @compose copies a class's declarations, and this one has {} too; \
                 compose it in the class's own @compose, or put the declarations to copy in a class \
                 of their own",
                has.join(" and ")
            ),
            span,
        });
        return;
    }
    stack.push(j);
    let at = |t: &String| c.compose_spans.get(t).map_or(0, |s| s.start);
    let mut composed: Vec<&String> = c.base_composed.iter().collect();
    composed.sort_by_key(|t| at(t));
    let mut composed = composed.into_iter().peekable();
    for p in &c.base_properties {
        while let Some(t) = composed.next_if(|t| at(t) < p.span.start) {
            resolve_compose_props(t, components, index, out, stack, errors, span);
        }
        out.push(Property { key: p.key, value: p.value, important: p.important, span: p.span });
    }
    for t in composed {
        resolve_compose_props(t, components, index, out, stack, errors, span);
    }
    stack.pop();
}

// ── Entry point ───────────────────────────────────────────────────────────────

/// Lower a parsed `CCSSDocument` into a `ResolvedDocument`.
/// All errors are collected before returning; does not short-circuit.
pub fn lower<'a>(doc: CCSSDocument<'a>) -> Result<ResolvedDocument<'a>, Vec<LowerError>> {
    lower_with_tokens(doc).map(|(resolved, _tokens)| resolved)
}

/// Like [`lower`], but with a set of identity names declared elsewhere in the
/// project (other files, in global mode). A nested class with one of these names
/// already has its identity there, so none is synthesized for it here (it would
/// collide).
pub fn lower_with_extern_identities<'a>(
    doc: CCSSDocument<'a>,
    extern_top_level: &HashSet<String>,
) -> Result<ResolvedDocument<'a>, Vec<LowerError>> {
    lower_with_tokens_known(doc, extern_top_level).map(|(resolved, _tokens)| resolved)
}

/// The theme tokens `doc` mints, each with its `@inject` block, as [`lower_deferred`] mints them
/// with the same `extern_top_level`. A document with lowering errors gives the tokens of what it
/// could lower.
pub fn injected(doc: CCSSDocument<'_>, extern_top_level: &HashSet<String>) -> Vec<InjectedToken> {
    lower_collect(doc, &|name| extern_top_level.contains(name)).1
}

/// Collect the base (literal) names of every top-level ruleset in a document.
/// These are the canonical identities a nested class of the same name styles.
pub fn top_level_identities(doc: &CCSSDocument<'_>) -> HashSet<String> {
    doc.rulesets.iter().map(|r| base_name(r.selector).to_string()).collect()
}

/// Like [`lower`], but also returns the registry of theme tokens minted by every
/// `@inject` in the document, in source order. The theme-sync step consumes this
/// to keep the per-variant `@<axis>[variant]` blocks populated.
pub fn lower_with_tokens<'a>(
    doc: CCSSDocument<'a>,
) -> Result<(ResolvedDocument<'a>, Vec<InjectedToken>), Vec<LowerError>> {
    lower_with_tokens_known(doc, &HashSet::new())
}

/// Like [`lower_with_tokens`], but with `extern_top_level` naming identities
/// declared in *other* files (global mode): a nested class with one of these names
/// gets no synthesized identity here.
pub fn lower_with_tokens_known<'a>(
    doc: CCSSDocument<'a>,
    extern_top_level: &HashSet<String>,
) -> Result<(ResolvedDocument<'a>, Vec<InjectedToken>), Vec<LowerError>> {
    let (mut components, tokens, mut errors) =
        lower_collect(doc, &|name| extern_top_level.contains(name));

    // Resolve contextual `@compose` now that every (local) component is available.
    // Single-file resolution: only same-document composes can resolve here.
    inline_contextual_composes(&mut components, &mut errors);

    if errors.is_empty() {
        Ok((ResolvedDocument { components }, tokens))
    } else {
        Err(errors)
    }
}

/// Like [`lower_with_extern_identities`], for a document that composes classes of the reference
/// sheets `references` too ([`crate::outside`]): they're resolved with its own, and given beside them,
/// each once. `known` says whether a class is declared in another file
/// ([`synthesize_missing_identities`]), and `elsewhere` where the project has a class of a name
/// outside the document.
pub fn lower_composing<'a>(
    doc: CCSSDocument<'a>,
    known: &dyn Fn(&str) -> bool,
    references: &References,
    elsewhere: &dyn Fn(&str) -> Option<String>,
) -> Result<(ResolvedDocument<'a>, Vec<ResolvedComponent<'a>>), Vec<LowerError>> {
    let (mut components, _, mut errors) = lower_collect(doc, known);
    let own = components.len();
    let names: HashSet<String> = components.iter().map(|c| c.scoped_name.clone()).collect();
    let project = |name: &str| match names.contains(name) {
        true => Some("this file".to_string()),
        false => elsewhere(name),
    };
    let mut found = Vec::new();
    let outside = outside::resolve(&mut components, &vec![Some(references); own], &project, &mut found);
    components.extend(outside.into_iter().map(|c| c.component));
    if found.is_empty() {
        inline_contextual_composes(&mut components, &mut errors);
    }
    errors.extend(found.into_iter().map(|(_, e)| e));
    if !errors.is_empty() {
        return Err(errors);
    }
    let outside = components.split_off(own);
    Ok((ResolvedDocument { components }, outside))
}

/// Like [`lower_with_tokens_known`], but leaves contextual `@compose` UNRESOLVED
/// (`composed` tokens / `compose_blocks` retained). The whole-program build lowers
/// each file this way, merges, then runs [`inline_contextual_composes`] once over
/// the full set so a contextual `@compose` can reference a component in another
/// file. Single-file callers must use [`lower_with_tokens_known`] instead.
pub fn lower_deferred<'a>(
    doc: CCSSDocument<'a>,
    extern_top_level: &HashSet<String>,
) -> Result<(ResolvedDocument<'a>, Vec<InjectedToken>), Vec<LowerError>> {
    let (components, tokens, errors) = lower_collect(doc, &|name| extern_top_level.contains(name));
    if errors.is_empty() {
        Ok((ResolvedDocument { components }, tokens))
    } else {
        Err(errors)
    }
}

/// Lower every ruleset and synthesize missing identities, but leave contextual
/// `@compose` unresolved. Shared by [`lower_with_tokens_known`] (which then inlines
/// same-document composes) and [`lower_deferred`] (which defers to the merged set).
fn lower_collect<'a>(
    doc: CCSSDocument<'a>,
    known: &dyn Fn(&str) -> bool,
) -> (Vec<ResolvedComponent<'a>>, Vec<InjectedToken>, Vec<LowerError>) {
    let mut components = Vec::new();
    let mut errors = Vec::new();
    let mut tokens = Vec::new();
    let mut contextual_children: Vec<(String, &str, Span)> = Vec::new();

    for ruleset in doc.rulesets {
        components.push(lower_ruleset(
            ruleset,
            &mut errors,
            &mut tokens,
            &mut contextual_children,
        ));
    }

    // A class styled contextually but defined nowhere needs a synthesized identity;
    // one defined at the top level, here or in another file (`known`), has its own.
    synthesize_missing_identities(&mut components, &contextual_children, known);

    (components, tokens, errors)
}

/// Where a nested class is written: the selector it's nested in, the component its
/// rules are lowered into, and the parts its `@inject` variables are named from.
struct Nesting<'s> {
    /// The selector the class is nested in: `.card`, `.card:hover`,
    /// `.card--size-s`, or an enclosing nested class's `.card .title`.
    parent: &'s str,
    /// The top-level component the rules are lowered into.
    owner: &'s str,
    /// A variable's name so far: the owner, then each enclosing nested class.
    path: &'s str,
    /// The context's part of its variables' names (`hover`, `variant-action`), or
    /// empty.
    state: &'s str,
}

/// `prop: var(--<path>-<prop>[-<state>])`, its token recorded under `owner`.
fn nested_inject<'a>(
    path: &str,
    state: &str,
    owner: &str,
    prop: &'a str,
    span: Span,
    tokens: &mut Vec<InjectedToken>,
) -> Property<'a> {
    let var_name = if state.is_empty() {
        format!("--{path}-{prop}")
    } else {
        format!("--{path}-{prop}-{state}")
    };
    let value: &'a str = minted(&var_name);
    tokens.push(InjectedToken {
        var_name,
        property: prop.to_string(),
        component: owner.to_string(),
        group: None,
        block: span,
    });
    Property {
        key: prop,
        value,
        important: false,
        span,
    }
}

/// Lower a nested class as CSS nesting reads it: `.card { .title { … } }` is
/// `.card .title { … }`, a descendant rule on the owning component (contextual
/// styles don't atomize). The class's identity, a resolver that puts it on the
/// element, is its top-level definition, or the one `synthesize_missing_identities`
/// mints when it has none.
///
/// Inside the class, as in CSS: declarations, state blocks (`.card .title:hover`),
/// nested classes (`.card .title .icon`), nested selectors (`.card .title svg`) and
/// `@media`/`@supports`/`@container` (an at-rule block around `.card .title`).
/// `@inject` mints `--<owner>-<class…>-<prop>[-<state>]` into the rule, and
/// `@compose` inlines the composed component's declarations (resolved later, where
/// the component graph is available), since a context can't add a class to an
/// element. `@variants` is an error: a variant belongs to the class itself, so it's
/// declared where the class is, at the top level.
fn lower_nested_class<'a>(
    at: &Nesting<'_>,
    nr: NestedRecord<'a>,
    rules: &mut Vec<ResolvedNestedCssRule<'a>>,
    at_blocks: &mut Vec<ResolvedAtBlock<'a>>,
    contextual_children: &mut Vec<(String, &'a str, Span)>,
    tokens: &mut Vec<InjectedToken>,
    errors: &mut Vec<LowerError>,
) {
    let child = base_name(nr.selector);
    contextual_children.push((child.to_string(), nr.selector, nr.span));
    let sel = format!("{} .{}", at.parent, child);
    let path = format!("{}-{}", at.path, child);
    let inner = Nesting {
        parent: &sel,
        owner: at.owner,
        path: &path,
        state: at.state,
    };
    let mut own = ResolvedNestedCssRule {
        css_selector: sel.clone(),
        properties: Vec::new(),
        composed: Vec::new(),
        span: nr.span,
    };
    let first = rules.len();
    let blocks: Vec<usize> = nr.nodes.iter().filter_map(|n| match n {
        AstNode::MediaQuery(mq) => Some(mq.span.start),
        _ => None,
    }).collect();
    for node in nr.nodes {
        match node {
            AstNode::Property(p) => own.properties.push(p),
            AstNode::InjectBlock(ib) => {
                for prop in ib.properties {
                    own.properties.push(nested_inject(&path, at.state, at.owner, prop, ib.span, tokens));
                }
            }
            AstNode::ComposeBlock(cb) => {
                own.composed.extend(cb.tokens.iter().zip(&cb.token_spans).map(|(t, at)| (t.to_string(), *at)));
            }
            AstNode::PseudoSelectorBlock(b) => {
                let pseudo = b.selector.strip_prefix('&').unwrap_or(b.selector);
                let state_sel = format!("{sel}{pseudo}");
                let state = match (at.state, pseudo_suffix(b.selector)) {
                    ("", s) => s,
                    (outer, s) => format!("{outer}-{s}"),
                };
                // Injected variables before the block's own declarations, so a
                // declaration written there still wins (as `fold_pseudo_injects`).
                let mut properties = Vec::new();
                for ib in &b.inject_blocks {
                    for &prop in &ib.properties {
                        properties.push(nested_inject(
                            &path, &state, at.owner, prop, ib.span, tokens,
                        ));
                    }
                }
                properties.extend(b.properties);
                let composed: Vec<(String, Span)> = b
                    .compose_blocks
                    .iter()
                    .flat_map(|cb| {
                        cb.tokens.iter().zip(&cb.token_spans).map(|(t, at)| (t.to_string(), *at))
                    })
                    .collect();
                if !properties.is_empty() || !composed.is_empty() {
                    rules.push(ResolvedNestedCssRule {
                        css_selector: state_sel.clone(),
                        properties,
                        composed,
                        span: b.span,
                    });
                }
                let in_state = Nesting {
                    parent: &state_sel,
                    owner: at.owner,
                    path: &path,
                    state: &state,
                };
                for r in b.nested_records {
                    lower_nested_class(
                        &in_state,
                        r,
                        rules,
                        at_blocks,
                        contextual_children,
                        tokens,
                        errors,
                    );
                }
            }
            AstNode::NestedRecord(r) => {
                lower_nested_class(
                    &inner,
                    r,
                    rules,
                    at_blocks,
                    contextual_children,
                    tokens,
                    errors,
                );
            }
            AstNode::NestedCssRule(r) => {
                if !check_at_rule_fallback(&r, errors) {
                    lower_nested_css_rule(&sel, r, rules, errors, at.owner, tokens);
                }
            }
            AstNode::MediaQuery(mq) => {
                // The block's declarations and states are the class's, inside it.
                let mut block = lower_at_block(mq, &sel, at.owner, errors, tokens);
                let mut own_rules = Vec::new();
                let composed: Vec<(String, Span)> = std::mem::take(&mut block.compose_blocks)
                    .iter()
                    .flat_map(|cb| cb.tokens.iter().map(|t| t.to_string()).zip(cb.token_spans.iter().copied()))
                    .collect();
                let own = ResolvedNestedCssRule {
                    css_selector: sel.clone(),
                    properties: std::mem::take(&mut block.properties),
                    composed,
                    span: block.span,
                };
                own_rules.extend(runs(own, &blocks));
                for b in block.pseudo_blocks.drain(..) {
                    if !b.properties.is_empty() {
                        let pseudo = b.selector.strip_prefix('&').unwrap_or(b.selector);
                        own_rules.push(ResolvedNestedCssRule {
                            css_selector: format!("{sel}{pseudo}"),
                            properties: b.properties,
                            composed: Vec::new(),
                            span: b.span,
                        });
                    }
                }
                own_rules.append(&mut block.nested_css_rules);
                block.nested_css_rules = own_rules;
                at_blocks.push(block);
            }
            AstNode::VariantsBlock(vb) => errors.push(LowerError {
                message: format!(
                    "@variants can't be declared in the nested class '.{child}' (in '{}'): \
                     a nested class is styled where it sits, as in CSS, and a variant \
                     belongs to the class itself. Declare '.{child}' with its @variants \
                     at the top level, and keep its styles here",
                    at.parent
                ),
                span: vb.span,
            }),
        }
    }
    // The class's own rule comes before the rules nested in it, as in CSS.
    rules.splice(first..first, runs(own, &blocks));
}

/// A nested class's own rule, cut where an at-rule block of the class is written (`blocks`: where
/// each starts), so what's written after the block counts after it, as in CSS. None for a rule
/// that holds nothing.
fn runs<'a>(rule: ResolvedNestedCssRule<'a>, blocks: &[usize]) -> Vec<ResolvedNestedCssRule<'a>> {
    let ResolvedNestedCssRule { css_selector, properties, composed, span } = rule;
    let run = |at: Span| blocks.iter().filter(|&&block| block < at.start).count();
    let starting = |at: Span| ResolvedNestedCssRule {
        css_selector: css_selector.clone(),
        properties: Vec::new(),
        composed: Vec::new(),
        span: if run(at) == run(span) { span } else { at },
    };
    let mut out: BTreeMap<usize, ResolvedNestedCssRule<'a>> = BTreeMap::new();
    for p in properties {
        out.entry(run(p.span)).or_insert_with(|| starting(p.span)).properties.push(p);
    }
    for (token, at) in composed {
        out.entry(run(at)).or_insert_with(|| starting(at)).composed.push((token, at));
    }
    out.into_values().collect()
}

/// Lower one top-level ruleset into its `ResolvedComponent`. Class identity is the
/// literal author-given name. A nested class is a descendant rule on the component,
/// as CSS reads it ([`lower_nested_class`]); its name goes into
/// `contextual_children` so it gets an identity.
fn lower_ruleset<'a>(
    ruleset: CCSSRuleSet<'a>,
    errors: &mut Vec<LowerError>,
    tokens: &mut Vec<InjectedToken>,
    contextual_children: &mut Vec<(String, &'a str, Span)>,
) -> ResolvedComponent<'a> {
    let selector = ruleset.selector;
    let span = ruleset.span;

    // Identity = the literal class name. `.switch { .control {} }` → `control`,
    // not `switch-control`. Global uniqueness is enforced (module_loader); nesting
    // expresses relationship via descendant rules, not the name.
    let scoped_name = base_name(selector).to_string();

    let mut base_composed: Vec<String> = Vec::new();
    let mut compose_spans: HashMap<String, Span> = HashMap::new();
    let mut base_properties = Vec::new();
    let mut pseudo_blocks = Vec::new();
    let mut media_queries: Vec<ResolvedAtBlock<'a>> = Vec::new();
    let mut variants: IndexMap<&'a str, IndexMap<&'a str, ResolvedOption<'a>>> = IndexMap::new();
    let mut compound_variants = Vec::new();
    // Each entry pairs a nested record with the CSS context it was written in: the
    // selector suffix appended after `.<owner>` (e.g. ":hover", or
    // ".<owner>--variant-x" for a variant option, or "" at the component body), and
    // that context's part of an `@inject` variable's name ("hover", "variant-x").
    let mut nested_records: Vec<NestedIn<'a>> = Vec::new();
    let mut nested_css_rules: Vec<ResolvedNestedCssRule<'a>> = Vec::new();

    for node in ruleset.nodes {
        match node {
            AstNode::Property(p) => base_properties.push(p),
            AstNode::PseudoSelectorBlock(mut b) => {
                fold_pseudo_injects(&mut b, &scoped_name, None, tokens);
                // Nested classes under a pseudo carry that pseudo as their state
                // context, e.g. `&:hover { .icon {} }` → ctx ":hover".
                let ctx = b.selector.strip_prefix('&').unwrap_or(b.selector).to_string();
                let state = pseudo_suffix(b.selector);
                for nr in b.nested_records.drain(..) {
                    nested_records.push((None, ctx.clone(), state.clone(), nr));
                }
                pseudo_blocks.push(b);
            }
            AstNode::MediaQuery(mq) => {
                let parent_css = format!(".{}", scoped_name);
                media_queries.push(lower_at_block(mq, &parent_css, &scoped_name, errors, tokens));
            }
            AstNode::ComposeBlock(cb) => {
                for (token, at) in cb.tokens.into_iter().zip(cb.token_spans) {
                    compose_spans.insert(token.to_string(), at);
                    base_composed.push(token.to_string());
                }
            }
            AstNode::InjectBlock(ib) => {
                // Mint a scoped variable per subscribed property and wire it as a
                // synthesized base property: `prop: var(--<scoped_name>-<prop>)`.
                // Pushing here preserves source order, so an explicit `prop: …`
                // written after the @inject still wins the cascade.
                // The synthesized value is owned; it's interned ([`interned`]) to
                // satisfy the borrowed Property<'a> shape.
                for prop in ib.properties {
                    let var_name = format!("--{}-{}", scoped_name, prop);
                    let value: &'a str =
                        minted(&var_name);
                    tokens.push(InjectedToken {
                        var_name,
                        property: prop.to_string(),
                        component: scoped_name.clone(),
                        group: None,
                        block: ib.span,
                    });
                    base_properties.push(Property {
                        key: prop,
                        value,
                        important: false,
                        span: ib.span,
                    });
                }
            }
            AstNode::VariantsBlock(vb) => {
                // Pass scoped_name (not the raw selector) so variant class names
                // use the full prefix: "switch-control--size-sm" not "control--size-sm".
                lower_variants_block(vb, &scoped_name, &mut variants, &mut compound_variants, errors, tokens, &mut nested_records);
            }
            AstNode::NestedRecord(nr) => nested_records.push((None, String::new(), String::new(), nr)),
            AstNode::NestedCssRule(nr) => {
                if check_at_rule_fallback(&nr, errors) {
                    // Already reported as a diagnostic — skip CSS emission.
                } else {
                    let parent_css = format!(".{}", scoped_name);
                    lower_nested_css_rule(&parent_css, nr, &mut nested_css_rules, errors, &scoped_name, tokens);
                }
            }
        }
    }

    let mut component = ResolvedComponent {
        selector,
        scoped_name: scoped_name.clone(),
        base_composed,
        compose_spans,
        base_properties,
        pseudo_blocks,
        media_queries,
        variants,
        compound_variants,
        nested_css_rules,
        span,
    };

    // Each nested class is a descendant rule on this component, as CSS nesting
    // reads it: `.switch { .thumb {} }` is `.switch .thumb`, in a state
    // `.switch:hover .thumb`, in a variant option, whose rule it then is,
    // `.switch--size-s .thumb`.
    // The class needs an identity, a resolver that puts it on the element, for the
    // rule to match: its top-level definition, in this file or another; when it has
    // none, `synthesize_missing_identities` mints one once for the document.
    for (option, ctx, state, nr) in nested_records {
        let parent = if option.is_some() { ctx } else { format!(".{scoped_name}{ctx}") };
        let at = Nesting {
            parent: &parent,
            owner: &scoped_name,
            path: &scoped_name,
            state: &state,
        };
        let of = option.and_then(|(v, o)| {
            let vi = component.variants.get_index_of(v)?;
            Some((vi, component.variants[vi].get_index_of(o)?))
        });
        let (rules, at_blocks) = rules_of(&mut component, of);
        lower_nested_class(
            &at,
            nr,
            rules,
            at_blocks,
            contextual_children,
            tokens,
            errors,
        );
    }

    component
}

fn lower_variants_block<'a>(
    vb: VariantsBlock<'a>,
    selector: &str,
    variants: &mut IndexMap<&'a str, IndexMap<&'a str, ResolvedOption<'a>>>,
    compound_variants: &mut Vec<ResolvedCompound<'a>>,
    errors: &mut Vec<LowerError>,
    tokens: &mut Vec<InjectedToken>,
    nested_records: &mut Vec<NestedIn<'a>>,
) {
    if vb.variants.is_empty() {
        errors.push(LowerError {
            message: "@variants block is empty".to_string(),
            span: vb.span,
        });
        return;
    }

    for vdef in vb.variants {
        let vname = vdef.name;
        let mut option_map: IndexMap<&'a str, ResolvedOption<'a>> = IndexMap::new();
        for opt in vdef.variants {
            let sc = scoped_class(selector, vname, opt.name);
            // An option is a class of its own, as specific as the component's: its layer, not another
            // class in the selector, puts it over the component's own rules, and leaves a class the
            // app puts over the component ([`crate::uses`]) over its options too.
            let parent_css = format!(".{sc}");
            let mut opt_nested_css_rules = Vec::new();
            for nr in opt.nested_css_rules {
                if !check_at_rule_fallback(&nr, errors) {
                    lower_nested_css_rule(&parent_css, nr, &mut opt_nested_css_rules, errors, selector, tokens);
                }
            }
            let opt_media: Vec<ResolvedAtBlock<'a>> = opt.media_queries.into_iter()
                .map(|mq| lower_at_block(mq, &parent_css, selector, errors, tokens))
                .collect();
            // Flatten all @compose blocks in the variant option into a single ordered list.
            let composed: Vec<String> = opt.compose_blocks.iter()
                .flat_map(|cb| cb.tokens.iter().map(|t| t.to_string()))
                .collect();
            let mut opt_compose_spans: HashMap<String, Span> = HashMap::new();
            for cb in &opt.compose_blocks {
                for (token, at) in cb.tokens.iter().zip(&cb.token_spans) {
                    opt_compose_spans.insert(token.to_string(), *at);
                }
            }
            // Synthesize injected theme vars for this option, grouped by variant:
            //   --<component>-<group>-<option>-<property>   (e.g. --button-variant-caution-color)
            // The group is in the name so options that share a name across variant
            // groups (e.g. variant.default and size.default) never collide.
            // The AST splits explicit props and @inject into separate vecs, losing their
            // relative source order, so injected vars are emitted *first* and explicit
            // declarations after them — explicit CSS always wins the cascade.
            let group = format!("{vname} - {}", opt.name);
            let mut properties: Vec<Property<'a>> = Vec::new();
            for ib in &opt.inject_blocks {
                for &prop in &ib.properties {
                    let var_name = format!("--{}-{}-{}-{}", selector, vname, opt.name, prop);
                    let value: &'a str =
                        minted(&var_name);
                    tokens.push(InjectedToken {
                        var_name,
                        property: prop.to_string(),
                        component: selector.to_string(),
                        group: Some(group.clone()),
                        block: ib.span,
                    });
                    properties.push(Property { key: prop, value, important: false, span: ib.span });
                }
            }
            properties.extend(opt.properties);
            // Fold pseudo-level @inject (e.g. secondary { &:hover { @inject {color} } })
            // → --<component>-<group>-<option>-<property>-<pseudo>.
            let mut conditional_blocks = opt.conditional_blocks;
            for cb in &mut conditional_blocks {
                fold_pseudo_injects(cb, selector, Some((vname, opt.name)), tokens);
                // Nested class under a state *inside a variant option* folds both the
                // variant selector and the pseudo into its context, so the rule reads
                // `.btn--variant-action:hover .btn-icon` — applying only in that
                // variant + state. (`sc` is the option's class.)
                let pseudo = cb.selector.strip_prefix('&').unwrap_or(cb.selector);
                let ctx = format!(".{}{}", sc, pseudo);
                let state = format!("{vname}-{}-{}", opt.name, pseudo_suffix(cb.selector));
                for nr in cb.nested_records.drain(..) {
                    nested_records.push((Some((vname, opt.name)), ctx.clone(), state.clone(), nr));
                }
            }
            // Nested classes written directly in a variant option carry the option's
            // class as context: `.<option> .<child>`, styling the child only in this variant.
            let opt_ctx = format!(".{}", sc);
            let opt_state = format!("{vname}-{}", opt.name);
            for nr in opt.nested_records {
                nested_records.push((Some((vname, opt.name)), opt_ctx.clone(), opt_state.clone(), nr));
            }
            option_map.insert(opt.name, ResolvedOption {
                scoped_class: sc,
                composed,
                compose_spans: opt_compose_spans,
                properties,
                conditional_blocks,
                nested_css_rules: opt_nested_css_rules,
                media_queries: opt_media,
                span: opt.span,
            });
        }
        variants.insert(vname, option_map);
    }

    for cv in vb.compound {
        let mut valid = true;
        for sel in &cv.selectors {
            // The nearest name of `names` to `name`, as the end of its error.
            let close = |name: &str, names: Vec<&str>| {
                crate::checks::nearest(name, names)
                    .map_or(String::new(), |n| format!("; {}", crate::diag::did_you_mean(n)))
            };
            match variants.get(sel.variant_name) {
                None => {
                    let close = close(sel.variant_name, variants.keys().copied().collect());
                    errors.push(LowerError {
                        message: format!(
                            "compound variant references unknown variant '{}'{close}",
                            sel.variant_name
                        ),
                        span: sel.span,
                    });
                    valid = false;
                }
                Some(opt_map) if !opt_map.contains_key(sel.option_name) => {
                    let close = close(sel.option_name, opt_map.keys().copied().collect());
                    errors.push(LowerError {
                        message: format!(
                            "compound variant references unknown option '{}' on variant \
                             '{}'{close}",
                            sel.option_name, sel.variant_name
                        ),
                        span: sel.option_span,
                    });
                    valid = false;
                }
                _ => {}
            }
        }

        if valid {
            let pairs: Vec<(&str, &str)> = cv.selectors.iter()
                .map(|s| (s.variant_name, s.option_name))
                .collect();
            let sc = compound_scoped_class(selector, &pairs);
            // Like an option's.
            let parent_css = format!(".{sc}");
            check_declarations_only(&cv.conditional_blocks, "`@compound`", errors);
            let mut nested_css_rules = Vec::new();
            for nr in cv.nested_css_rules {
                if !check_at_rule_fallback(&nr, errors) {
                    lower_nested_css_rule(&parent_css, nr, &mut nested_css_rules, errors, selector, tokens);
                }
            }
            let media_queries = cv.media_queries.into_iter()
                .map(|mq| {
                    // a compound composes nothing, as at its top level
                    for cb in &mq.compose_blocks {
                        errors.push(LowerError {
                            message: crate::diag::COMPOSE_IN_COMPOUND.to_string(),
                            span: cb.span,
                        });
                    }
                    let mut block = lower_at_block(mq, &parent_css, selector, errors, tokens);
                    block.compose_blocks.clear();
                    block
                })
                .collect();
            compound_variants.push(ResolvedCompound {
                selectors: cv.selectors,
                scoped_class: sc,
                properties: cv.properties,
                conditional_blocks: cv.conditional_blocks,
                nested_css_rules,
                media_queries,
                span: cv.span,
            });
        }
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AstNode, CCSSDocument, CCSSRuleSet};
    use crate::ast::*;

    const Z: Span = Span { start: 0, end: 0 };

    fn prop<'a>(key: &'a str, value: &'a str) -> Property<'a> {
        Property { key, value, important: false, span: Z }
    }

    #[test]
    fn a_minted_value_is_kept_once() {
        let first = interned("var(--interned-once)".to_string());
        let second = interned("var(--interned-once)".to_string());
        assert_eq!(first, "var(--interned-once)");
        assert!(std::ptr::eq(first, second), "the second ask is given the first copy");
    }

    fn example_doc<'a>() -> CCSSDocument<'a> {
        CCSSDocument {
            imports: vec![],
            keyframes: vec![],
            media: vec![],
            tokens: vec![],
            constants: vec![],
            themes: vec![],
            css_rules: vec![],
            app_layer: vec![],
            warnings: vec![],
            rulesets: vec![CCSSRuleSet {
                selector: ".button",
                span: Z,
                nodes: vec![
                    AstNode::Property(prop("border", "1px solid #000")),
                    AstNode::Property(prop("border-radius", "4px")),
                    AstNode::Property(prop("font-size", "1rem")),
                    AstNode::Property(prop("background", "var(--bg-primary)")),
                    AstNode::Property(prop("color", "#dfdfdf")),
                    AstNode::PseudoSelectorBlock(PseudoSelectorBlock {
                        selector: ":focus",
                        properties: vec![prop("outline", "none")],
                        inject_blocks: vec![],
                        compose_blocks: vec![],
                        nested_records: vec![],
                        span: Z,
                    }),
                    AstNode::PseudoSelectorBlock(PseudoSelectorBlock {
                        selector: ":focus-visible",
                        properties: vec![prop("outline", "2px solid yellow")],
                        inject_blocks: vec![],
                        compose_blocks: vec![],
                        nested_records: vec![],
                        span: Z,
                    }),
                    AstNode::VariantsBlock(VariantsBlock {
                        span: Z,
                        variants: vec![
                            VariantDefinition {
                                name: "style",
                                span: Z,
                                variants: vec![
                                    VariantOption {
                                        name: "primary",
                                        properties: vec![prop("color", "purple")],
                                        conditional_blocks: vec![],
                                        nested_css_rules: vec![],
                                        compose_blocks: vec![],
                                        inject_blocks: vec![],
                                        nested_records: vec![],
                                        media_queries: vec![],
                                        span: Z,
                                    },
                                    VariantOption {
                                        name: "secondary",
                                        properties: vec![
                                            prop("color", "white"),
                                            prop("background", "purple"),
                                        ],
                                        conditional_blocks: vec![],
                                        nested_css_rules: vec![],
                                        compose_blocks: vec![],
                                        inject_blocks: vec![],
                                        nested_records: vec![],
                                        media_queries: vec![],
                            span: Z,
                                    },
                                ],
                            },
                            VariantDefinition {
                                name: "intent",
                                span: Z,
                                variants: vec![
                                    VariantOption {
                                        name: "action",
                                        properties: vec![prop("color", "red")],
                                        conditional_blocks: vec![],
                                        nested_css_rules: vec![],
                                        compose_blocks: vec![],
                                        inject_blocks: vec![],
                                        nested_records: vec![],
                                        media_queries: vec![],
                            span: Z,
                                    },
                                    VariantOption {
                                        name: "link",
                                        properties: vec![prop("color", "blue")],
                                        conditional_blocks: vec![],
                                        nested_css_rules: vec![],
                                        compose_blocks: vec![],
                                        inject_blocks: vec![],
                                        nested_records: vec![],
                                        media_queries: vec![],
                            span: Z,
                                    },
                                ],
                            },
                        ],
                        compound: vec![CompoundVariant {
                            span: Z,
                            conditional_blocks: vec![],
                            nested_css_rules: vec![],
                            media_queries: vec![],
                            selectors: vec![
                                CompoundSelector {
                                    variant_name: "style",
                                    option_name: "primary",
                                    option_span: Z,
                                    span: Z,
                                },
                                CompoundSelector {
                                    variant_name: "intent",
                                    option_name: "action",
                                    option_span: Z,
                                    span: Z,
                                },
                            ],
                            properties: vec![prop("text-size", "200%")],
                        }],
                    }),
                ],
            }],
        }
    }

    #[test]
    fn test_happy_path() {
        let resolved = lower(example_doc()).expect("lowering should succeed");
        assert_eq!(resolved.components.len(), 1);
        let c = &resolved.components[0];

        assert_eq!(c.selector, ".button");
        assert_eq!(c.scoped_name, "button");
        assert_eq!(c.base_properties.len(), 5);
        assert_eq!(c.pseudo_blocks.len(), 2);

        assert_eq!(c.variants["style"]["primary"].scoped_class,   "button--style-primary");
        assert_eq!(c.variants["style"]["secondary"].scoped_class, "button--style-secondary");
        assert_eq!(c.variants["intent"]["action"].scoped_class,   "button--intent-action");
        assert_eq!(c.variants["intent"]["link"].scoped_class,     "button--intent-link");

        assert_eq!(c.compound_variants.len(), 1);
        assert_eq!(c.compound_variants[0].scoped_class, "button--style-primary--intent-action");
    }

    #[test]
    fn test_unknown_variant_error() {
        let doc = CCSSDocument {
            imports: vec![],
            keyframes: vec![],
            media: vec![],
            tokens: vec![],
            constants: vec![],
            themes: vec![],
            css_rules: vec![],
            app_layer: vec![],
            warnings: vec![],
            rulesets: vec![CCSSRuleSet {
                selector: ".btn",
                span: Z,
                nodes: vec![AstNode::VariantsBlock(VariantsBlock {
                    span: Z,
                    variants: vec![VariantDefinition {
                        name: "size",
                        span: Z,
                        variants: vec![VariantOption {
                            name: "sm",
                            properties: vec![],
                            conditional_blocks: vec![],
                            nested_css_rules: vec![],
                            compose_blocks: vec![],
                            inject_blocks: vec![],
                            nested_records: vec![],
                            media_queries: vec![],
                            span: Z,
                        }],
                    }],
                    compound: vec![CompoundVariant {
                        span: Z,
                        conditional_blocks: vec![],
                        nested_css_rules: vec![],
                        media_queries: vec![],
                        selectors: vec![CompoundSelector {
                            variant_name: "nonexistent",
                            option_name: "sm",
                            option_span: Span { start: 10, end: 25 },
                            span: Span { start: 10, end: 25 },
                        }],
                        properties: vec![],
                    }],
                })],
            }],
        };

        let errors = lower(doc).expect_err("should fail");
        assert_eq!(errors.len(), 1);
        assert!(errors[0].message.contains("unknown variant 'nonexistent'"));
        assert_eq!(errors[0].span, Span { start: 10, end: 25 });
    }

    #[test]
    fn test_unknown_option_error() {
        let doc = CCSSDocument {
            imports: vec![],
            keyframes: vec![],
            media: vec![],
            tokens: vec![],
            constants: vec![],
            themes: vec![],
            css_rules: vec![],
            app_layer: vec![],
            warnings: vec![],
            rulesets: vec![CCSSRuleSet {
                selector: ".btn",
                span: Z,
                nodes: vec![AstNode::VariantsBlock(VariantsBlock {
                    span: Z,
                    variants: vec![VariantDefinition {
                        name: "size",
                        span: Z,
                        variants: vec![VariantOption {
                            name: "sm",
                            properties: vec![],
                            conditional_blocks: vec![],
                            nested_css_rules: vec![],
                            compose_blocks: vec![],
                            inject_blocks: vec![],
                            nested_records: vec![],
                            media_queries: vec![],
                            span: Z,
                        }],
                    }],
                    compound: vec![CompoundVariant {
                        span: Z,
                        conditional_blocks: vec![],
                        nested_css_rules: vec![],
                        media_queries: vec![],
                        selectors: vec![CompoundSelector {
                            variant_name: "size",
                            option_name: "xl",
                            option_span: Span { start: 5, end: 15 },
                            span: Span { start: 5, end: 15 },
                        }],
                        properties: vec![],
                    }],
                })],
            }],
        };

        let errors = lower(doc).expect_err("should fail");
        assert_eq!(errors.len(), 1);
        assert!(errors[0].message.contains("unknown option 'xl'"));
        assert!(errors[0].message.contains("variant 'size'"));
        assert_eq!(errors[0].span, Span { start: 5, end: 15 });
    }

    #[test]
    fn test_multiple_errors_collected() {
        let doc = CCSSDocument {
            imports: vec![],
            keyframes: vec![],
            media: vec![],
            tokens: vec![],
            constants: vec![],
            themes: vec![],
            css_rules: vec![],
            app_layer: vec![],
            warnings: vec![],
            rulesets: vec![CCSSRuleSet {
                selector: ".btn",
                span: Z,
                nodes: vec![AstNode::VariantsBlock(VariantsBlock {
                    span: Z,
                    variants: vec![VariantDefinition {
                        name: "size",
                        span: Z,
                        variants: vec![VariantOption {
                            name: "sm",
                            properties: vec![],
                            conditional_blocks: vec![],
                            nested_css_rules: vec![],
                            compose_blocks: vec![],
                            inject_blocks: vec![],
                            nested_records: vec![],
                            media_queries: vec![],
                            span: Z,
                        }],
                    }],
                    compound: vec![
                        // Error 1: unknown variant
                        CompoundVariant {
                            span: Z,
                            conditional_blocks: vec![],
                            nested_css_rules: vec![],
                            media_queries: vec![],
                            selectors: vec![CompoundSelector {
                                variant_name: "ghost",
                                option_name: "sm",
                                option_span: Span { start: 1, end: 10 },
                                span: Span { start: 1, end: 10 },
                            }],
                            properties: vec![],
                        },
                        // Error 2: unknown option on a known variant
                        CompoundVariant {
                            span: Z,
                            conditional_blocks: vec![],
                            nested_css_rules: vec![],
                            media_queries: vec![],
                            selectors: vec![CompoundSelector {
                                variant_name: "size",
                                option_name: "xxl",
                                option_span: Span { start: 20, end: 30 },
                                span: Span { start: 20, end: 30 },
                            }],
                            properties: vec![],
                        },
                    ],
                })],
            }],
        };

        let errors = lower(doc).expect_err("should fail");
        assert_eq!(errors.len(), 2, "both errors must be collected");
        assert!(errors[0].message.contains("unknown variant 'ghost'"));
        assert!(errors[1].message.contains("unknown option 'xxl'"));
    }

    #[test]
    fn test_nested_selector_becomes_descendant_rule() {
        let doc = CCSSDocument {
            imports: vec![],
            keyframes: vec![],
            media: vec![],
            tokens: vec![],
            constants: vec![],
            themes: vec![],
            css_rules: vec![],
            app_layer: vec![],
            warnings: vec![],
            rulesets: vec![CCSSRuleSet {
                selector: ".switch",
                span: Z,
                nodes: vec![
                    AstNode::Property(prop("display", "inline-flex")),
                    AstNode::NestedRecord(NestedRecord {
                        selector: ".control",
                        nodes: vec![AstNode::Property(prop("width", "2rem"))],
                        span: Z,
                    }),
                    AstNode::NestedRecord(NestedRecord {
                        selector: ".thumb",
                        nodes: vec![AstNode::Property(prop("height", "1rem"))],
                        span: Z,
                    }),
                ],
            }],
        };

        let resolved = lower(doc).expect("should succeed");
        assert_eq!(resolved.components.len(), 3, "root + two identities");
        let switch = &resolved.components[0];
        assert_eq!(switch.scoped_name, "switch");
        assert_eq!(switch.base_properties.len(), 1);
        // As CSS reads nesting: descendant rules on the owner, in source order.
        let rules: Vec<(&str, &str)> = switch
            .nested_css_rules
            .iter()
            .map(|r| (r.css_selector.as_str(), r.properties[0].key))
            .collect();
        assert_eq!(
            rules,
            vec![(".switch .control", "width"), (".switch .thumb", "height")]
        );
        // Each nested class gets an empty identity, under its literal name.
        for (c, name) in resolved.components[1..].iter().zip(["control", "thumb"]) {
            assert_eq!(c.scoped_name, name);
            assert!(c.base_properties.is_empty() && c.nested_css_rules.is_empty());
        }
    }

    #[test]
    fn test_variants_in_a_nested_class_are_an_error() {
        let doc = CCSSDocument {
            imports: vec![],
            keyframes: vec![],
            media: vec![],
            tokens: vec![],
            constants: vec![],
            themes: vec![],
            css_rules: vec![],
            app_layer: vec![],
            warnings: vec![],
            rulesets: vec![CCSSRuleSet {
                selector: ".switch",
                span: Z,
                nodes: vec![AstNode::NestedRecord(NestedRecord {
                    selector: ".control",
                    span: Z,
                    nodes: vec![AstNode::VariantsBlock(VariantsBlock {
                        span: Z,
                        variants: vec![VariantDefinition {
                            name: "size",
                            span: Z,
                            variants: vec![VariantOption {
                                name: "sm",
                                properties: vec![prop("width", "1rem")],
                                conditional_blocks: vec![],
                                nested_css_rules: vec![],
                                compose_blocks: vec![],
                                inject_blocks: vec![],
                                nested_records: vec![],
                                media_queries: vec![],
                            span: Z,
                            }],
                        }],
                        compound: vec![],
                    })],
                })],
            }],
        };

        // A variant belongs to the class itself, declared at the top level.
        let errors = lower(doc).expect_err("@variants in a nested class must error");
        assert_eq!(errors.len(), 1, "{errors:?}");
        let m = &errors[0].message;
        assert!(
            m.contains("@variants") && m.contains("'.control'") && m.contains("top level"),
            "{m}"
        );
    }

    #[test]
    fn test_deeply_nested_selectors() {
        let doc = CCSSDocument {
            imports: vec![],
            keyframes: vec![],
            media: vec![],
            tokens: vec![],
            constants: vec![],
            themes: vec![],
            css_rules: vec![],
            app_layer: vec![],
            warnings: vec![],
            rulesets: vec![CCSSRuleSet {
                selector: ".switch",
                span: Z,
                nodes: vec![AstNode::NestedRecord(NestedRecord {
                    selector: ".control",
                    span: Z,
                    nodes: vec![AstNode::NestedRecord(NestedRecord {
                        selector: ".icon",
                        nodes: vec![AstNode::Property(prop("color", "red"))],
                        span: Z,
                    })],
                })],
            }],
        };

        let resolved = lower(doc).expect("should succeed");
        assert_eq!(resolved.components.len(), 3);
        // Deeply nested classes are each their own literal identity (no prefixing).
        assert_eq!(resolved.components[0].scoped_name, "switch");
        assert_eq!(resolved.components[1].scoped_name, "control");
        assert_eq!(resolved.components[2].scoped_name, "icon");
    }

    // ── Nested CSS rule lowering tests ────────────────────────────────────────

    #[test]
    fn test_nested_css_rule_amp_combinator_resolved() {
        use crate::ast::NestedCssRule;
        let doc = CCSSDocument {
            imports: vec![], keyframes: vec![], media: vec![],
            tokens: vec![], constants: vec![], themes: vec![], css_rules: vec![], app_layer: vec![],
            warnings: vec![],
            rulesets: vec![CCSSRuleSet {
                selector: ".list-box",
                span: Z,
                nodes: vec![AstNode::NestedCssRule(NestedCssRule {
                    selector: "& > ul",
                    properties: vec![prop("list-style", "none")],
                    inject_blocks: vec![],
                    children: vec![],
                    span: Z,
                })],
            }],
        };
        let resolved = lower(doc).expect("should succeed");
        assert_eq!(resolved.components.len(), 1);
        let c = &resolved.components[0];
        assert_eq!(c.nested_css_rules.len(), 1);
        assert_eq!(c.nested_css_rules[0].css_selector, ".list-box > ul");
        assert_eq!(c.nested_css_rules[0].properties[0].key, "list-style");
    }

    #[test]
    fn test_nested_css_rule_bare_element_relative() {
        use crate::ast::NestedCssRule;
        let doc = CCSSDocument {
            imports: vec![], keyframes: vec![], media: vec![],
            tokens: vec![], constants: vec![], themes: vec![], css_rules: vec![], app_layer: vec![],
            warnings: vec![],
            rulesets: vec![CCSSRuleSet {
                selector: ".list-box",
                span: Z,
                nodes: vec![AstNode::NestedCssRule(NestedCssRule {
                    selector: "ul",
                    properties: vec![prop("list-style", "none")],
                    inject_blocks: vec![],
                    children: vec![],
                    span: Z,
                })],
            }],
        };
        let resolved = lower(doc).expect("should succeed");
        assert_eq!(resolved.components[0].nested_css_rules[0].css_selector, ".list-box ul");
    }

    #[test]
    fn test_nested_css_rule_fully_qualified_emitted_as_is() {
        use crate::ast::NestedCssRule;
        let doc = CCSSDocument {
            imports: vec![], keyframes: vec![], media: vec![],
            tokens: vec![], constants: vec![], themes: vec![], css_rules: vec![], app_layer: vec![],
            warnings: vec![],
            rulesets: vec![CCSSRuleSet {
                selector: ".list-box",
                span: Z,
                nodes: vec![AstNode::NestedCssRule(NestedCssRule {
                    selector: ".list-box > ul",
                    properties: vec![prop("list-style", "none")],
                    inject_blocks: vec![],
                    children: vec![],
                    span: Z,
                })],
            }],
        };
        let resolved = lower(doc).expect("should succeed");
        // ".list-box > ul" starts with ".list-box" → treated as absolute
        assert_eq!(resolved.components[0].nested_css_rules[0].css_selector, ".list-box > ul");
    }

    #[test]
    fn test_nested_css_rule_not_confused_with_different_prefix() {
        use crate::ast::NestedCssRule;
        // ".list" parent + ".list-box > ul" nested: ".list-box" starts with ".list"
        // but "-box" follows, so it is NOT treated as absolute — relative descendant.
        let doc = CCSSDocument {
            imports: vec![], keyframes: vec![], media: vec![],
            tokens: vec![], constants: vec![], themes: vec![], css_rules: vec![], app_layer: vec![],
            warnings: vec![],
            rulesets: vec![CCSSRuleSet {
                selector: ".list",
                span: Z,
                nodes: vec![AstNode::NestedCssRule(NestedCssRule {
                    selector: ".list-box > ul",
                    properties: vec![prop("color", "red")],
                    inject_blocks: vec![],
                    children: vec![],
                    span: Z,
                })],
            }],
        };
        let resolved = lower(doc).expect("should succeed");
        // ".list-box" does NOT follow ".list" with a valid CSS boundary char → relative
        assert_eq!(resolved.components[0].nested_css_rules[0].css_selector, ".list .list-box > ul");
    }

    #[test]
    fn test_nested_css_rule_inside_nested_component() {
        use crate::ast::NestedCssRule;
        // .switch { .control { ul { ... } } } → `.switch .control ul`, as in CSS.
        let doc = CCSSDocument {
            imports: vec![], keyframes: vec![], media: vec![],
            tokens: vec![], constants: vec![], themes: vec![], css_rules: vec![], app_layer: vec![],
            warnings: vec![],
            rulesets: vec![CCSSRuleSet {
                selector: ".switch",
                span: Z,
                nodes: vec![AstNode::NestedRecord(NestedRecord {
                    selector: ".control",
                    span: Z,
                    nodes: vec![AstNode::NestedCssRule(NestedCssRule {
                        selector: "ul",
                        properties: vec![prop("list-style", "none")],
                        inject_blocks: vec![],
                        children: vec![],
                        span: Z,
                    })],
                })],
            }],
        };
        let resolved = lower(doc).expect("should succeed");
        let switch = &resolved.components[0];
        // `.switch .control` has no declarations of its own, so no rule.
        assert_eq!(switch.nested_css_rules.len(), 1);
        assert_eq!(
            switch.nested_css_rules[0].css_selector,
            ".switch .control ul"
        );
        assert_eq!(resolved.components[1].scoped_name, "control");
    }

    // ── Recursive (deep) nested CSS rule lowering tests ───────────────────────

    fn make_doc_with_rule<'a>(
        selector: &'a str,
        nodes: Vec<AstNode<'a>>,
    ) -> CCSSDocument<'a> {
        CCSSDocument {
            imports: vec![], keyframes: vec![], media: vec![],
            tokens: vec![], constants: vec![], themes: vec![], css_rules: vec![], app_layer: vec![],
            warnings: vec![],
            rulesets: vec![CCSSRuleSet { selector, span: Z, nodes }],
        }
    }

    #[test]
    fn test_deep_nested_css_rule_two_levels() {
        // .list-box { ul { li { color: red; } } }
        // → .list-box ul, .list-box ul li
        let doc = make_doc_with_rule(".list-box", vec![AstNode::NestedCssRule(NestedCssRule {
            selector: "ul",
            properties: vec![prop("margin", "0")],
            inject_blocks: vec![],
            children: vec![NestedCssRule {
                selector: "li",
                properties: vec![prop("color", "red")],
                inject_blocks: vec![],
                children: vec![],
                span: Z,
            }],
            span: Z,
        })]);
        let resolved = lower(doc).expect("should succeed");
        let rules = &resolved.components[0].nested_css_rules;
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].css_selector, ".list-box ul");
        assert_eq!(rules[0].properties[0].key, "margin");
        assert_eq!(rules[1].css_selector, ".list-box ul li");
        assert_eq!(rules[1].properties[0].key, "color");
    }

    #[test]
    fn test_deep_nested_css_rule_three_levels() {
        // .page { section { ul { li { padding: 0; } } } }
        // → .page section, .page section ul, .page section ul li
        let doc = make_doc_with_rule(".page", vec![AstNode::NestedCssRule(NestedCssRule {
            selector: "section",
            properties: vec![],
            inject_blocks: vec![],
            children: vec![NestedCssRule {
                selector: "ul",
                properties: vec![],
                inject_blocks: vec![],
                children: vec![NestedCssRule {
                    selector: "li",
                    properties: vec![prop("padding", "0")],
                    inject_blocks: vec![],
                    children: vec![],
                    span: Z,
                }],
                span: Z,
            }],
            span: Z,
        })]);
        let resolved = lower(doc).expect("should succeed");
        let rules = &resolved.components[0].nested_css_rules;
        assert_eq!(rules.len(), 3);
        assert_eq!(rules[0].css_selector, ".page section");
        assert_eq!(rules[1].css_selector, ".page section ul");
        assert_eq!(rules[2].css_selector, ".page section ul li");
        assert_eq!(rules[2].properties[0].key, "padding");
    }

    #[test]
    fn test_deep_nested_css_rule_amp_then_descendant() {
        // .btn { & > ul { li { color: red; } } }
        // → .btn > ul, .btn > ul li
        let doc = make_doc_with_rule(".btn", vec![AstNode::NestedCssRule(NestedCssRule {
            selector: "& > ul",
            properties: vec![],
            inject_blocks: vec![],
            children: vec![NestedCssRule {
                selector: "li",
                properties: vec![prop("color", "red")],
                inject_blocks: vec![],
                children: vec![],
                span: Z,
            }],
            span: Z,
        })]);
        let resolved = lower(doc).expect("should succeed");
        let rules = &resolved.components[0].nested_css_rules;
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].css_selector, ".btn > ul");
        assert_eq!(rules[1].css_selector, ".btn > ul li");
    }

    #[test]
    fn test_deep_nested_css_rule_multiple_siblings() {
        // .nav { ul { li { color: red; } a { color: blue; } } }
        // → .nav ul, .nav ul li, .nav ul a
        let doc = make_doc_with_rule(".nav", vec![AstNode::NestedCssRule(NestedCssRule {
            selector: "ul",
            properties: vec![prop("margin", "0")],
            inject_blocks: vec![],
            children: vec![
                NestedCssRule {
                    selector: "li",
                    properties: vec![prop("color", "red")],
                    inject_blocks: vec![],
                    children: vec![],
                    span: Z,
                },
                NestedCssRule {
                    selector: "a",
                    properties: vec![prop("color", "blue")],
                    inject_blocks: vec![],
                    children: vec![],
                    span: Z,
                },
            ],
            span: Z,
        })]);
        let resolved = lower(doc).expect("should succeed");
        let rules = &resolved.components[0].nested_css_rules;
        assert_eq!(rules.len(), 3);
        assert_eq!(rules[0].css_selector, ".nav ul");
        assert_eq!(rules[1].css_selector, ".nav ul li");
        assert_eq!(rules[2].css_selector, ".nav ul a");
    }

    #[test]
    fn test_deep_nested_css_rule_fully_qualified_with_child() {
        // .list-box { .list-box > ul { li { color: red; } } }
        // Parent ".list-box > ul" is absolute wrt ".list-box", emitted as-is.
        // Child "li" is relative to ".list-box > ul".
        let doc = make_doc_with_rule(".list-box", vec![AstNode::NestedCssRule(NestedCssRule {
            selector: ".list-box > ul",
            properties: vec![],
            inject_blocks: vec![],
            children: vec![NestedCssRule {
                selector: "li",
                properties: vec![prop("color", "red")],
                inject_blocks: vec![],
                children: vec![],
                span: Z,
            }],
            span: Z,
        })]);
        let resolved = lower(doc).expect("should succeed");
        let rules = &resolved.components[0].nested_css_rules;
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].css_selector, ".list-box > ul");
        assert_eq!(rules[1].css_selector, ".list-box > ul li");
    }

    // ── split_selectors_top_level ─────────────────────────────────────────────

    #[test]
    fn test_split_single_selector() {
        assert_eq!(split_selectors_top_level("&:hover"), vec!["&:hover"]);
    }

    #[test]
    fn test_split_two_selectors() {
        assert_eq!(
            split_selectors_top_level("&:focus-visible, [data-pressed]"),
            vec!["&:focus-visible", "[data-pressed]"]
        );
    }

    #[test]
    fn test_split_trims_whitespace() {
        assert_eq!(
            split_selectors_top_level("  &:hover ,  &:focus  "),
            vec!["&:hover", "&:focus"]
        );
    }

    #[test]
    fn test_split_ignores_commas_inside_parens() {
        // :is() contains a comma — must not split there
        assert_eq!(
            split_selectors_top_level(":is(:hover, :focus), [data-active]"),
            vec![":is(:hover, :focus)", "[data-active]"]
        );
    }

    #[test]
    fn test_split_nested_parens() {
        assert_eq!(
            split_selectors_top_level(":not(:is(a, b)), span"),
            vec![":not(:is(a, b))", "span"]
        );
    }

    // ── comma-selector resolution ─────────────────────────────────────────────

    #[test]
    fn test_resolve_comma_selector_amp_and_bare() {
        // .button { &:focus-visible, [data-pressed] { ... } }
        // → ".button:focus-visible,\n.button[data-pressed]"
        let result = resolve_css_selector(".button", "&:focus-visible, [data-pressed]");
        assert_eq!(result, ".button:focus-visible,\n.button[data-pressed]");
    }

    #[test]
    fn test_resolve_comma_both_amp() {
        let result = resolve_css_selector(".btn", "&:hover, &:focus-visible");
        assert_eq!(result, ".btn:hover,\n.btn:focus-visible");
    }

    #[test]
    fn test_resolve_comma_neither_amp() {
        // Both are relative descendants
        let result = resolve_css_selector(".nav", "ul, ol");
        assert_eq!(result, ".nav ul,\n.nav ol");
    }

    #[test]
    fn test_resolve_comma_mixed_absolute_and_relative() {
        // ".nav ul" starts with ".nav" — absolute; "ol" is relative
        let result = resolve_css_selector(".nav", ".nav ul, ol");
        assert_eq!(result, ".nav ul,\n.nav ol");
    }

    #[test]
    fn test_resolve_comma_ignores_parens() {
        // :is() comma must not split; both parts are direct modifiers (no space)
        let result = resolve_css_selector(".btn", ":is(:hover, :focus), [data-active]");
        assert_eq!(result, ".btn:is(:hover, :focus),\n.btn[data-active]");
    }

    // ── end-to-end lowering with comma selectors ──────────────────────────────

    #[test]
    fn test_lower_comma_selector_nested_css_rule() {
        // .button { &:focus-visible, [data-pressed] { background: red; } }
        let doc = make_doc_with_rule(".button", vec![AstNode::NestedCssRule(NestedCssRule {
            selector: "&:focus-visible, [data-pressed]",
            properties: vec![prop("background", "red")],
            inject_blocks: vec![],
            children: vec![],
            span: Z,
        })]);
        let resolved = lower(doc).expect("should succeed");
        let rules = &resolved.components[0].nested_css_rules;
        assert_eq!(rules.len(), 1);
        assert_eq!(
            rules[0].css_selector,
            ".button:focus-visible,\n.button[data-pressed]"
        );
        assert_eq!(rules[0].properties[0].key, "background");
    }

    #[test]
    fn test_lower_comma_selector_deep_nesting() {
        // .button { .child { &:hover, &:focus-visible { ... } } }
        // → .button .child:hover,\n.button .child:focus-visible
        let doc = CCSSDocument {
            imports: vec![], keyframes: vec![], media: vec![],
            tokens: vec![], constants: vec![], themes: vec![], css_rules: vec![], app_layer: vec![],
            warnings: vec![],
            rulesets: vec![CCSSRuleSet {
                selector: ".button",
                span: Z,
                nodes: vec![AstNode::NestedRecord(NestedRecord {
                    selector: ".child",
                    span: Z,
                    nodes: vec![AstNode::NestedCssRule(NestedCssRule {
                        selector: "&:hover, &:focus-visible",
                        properties: vec![prop("color", "blue")],
                        inject_blocks: vec![],
                        children: vec![],
                        span: Z,
                    })],
                })],
            }],
        };
        let resolved = lower(doc).expect("should succeed");
        let button = &resolved.components[0];
        assert_eq!(button.nested_css_rules.len(), 1);
        assert_eq!(
            button.nested_css_rules[0].css_selector,
            ".button .child:hover,\n.button .child:focus-visible"
        );
    }

    #[test]
    fn test_lower_comma_selector_three_parts() {
        let doc = make_doc_with_rule(".btn", vec![AstNode::NestedCssRule(NestedCssRule {
            selector: "&:hover, &:focus, &:active",
            properties: vec![prop("opacity", "0.8")],
            inject_blocks: vec![],
            children: vec![],
            span: Z,
        })]);
        let resolved = lower(doc).expect("should succeed");
        let rules = &resolved.components[0].nested_css_rules;
        assert_eq!(rules[0].css_selector, ".btn:hover,\n.btn:focus,\n.btn:active");
    }

    // ── & replacement — all positions ─────────────────────────────────────────

    #[test]
    fn test_resolve_amp_only_at_start() {
        // `& > ul` — & only at start
        assert_eq!(resolve_single_selector(".btn", "& > ul"), ".btn > ul");
    }

    #[test]
    fn test_resolve_amp_at_end() {
        // `& + &` — & appears twice; both must be replaced
        assert_eq!(resolve_single_selector(".btn", "& + &"), ".btn + .btn");
    }

    #[test]
    fn test_resolve_amp_child_combinator_both_sides() {
        assert_eq!(resolve_single_selector(".btn", "& > &"), ".btn > .btn");
    }

    #[test]
    fn test_resolve_amp_in_middle() {
        assert_eq!(resolve_single_selector(".list", ".foo & .bar"), ".foo .list .bar");
    }

    #[test]
    fn test_resolve_amp_general_sibling_combinator() {
        assert_eq!(resolve_single_selector(".item", "& ~ &"), ".item ~ .item");
    }

    // ── leading combinator (implicit &) ───────────────────────────────────────

    #[test]
    fn test_resolve_leading_adjacent_sibling_combinator() {
        // `+ p` → `<parent> + p` (CSS nesting prepends implicit `&`)
        assert_eq!(resolve_single_selector(".button", "+ p"), ".button + p");
    }

    #[test]
    fn test_resolve_leading_child_combinator() {
        assert_eq!(resolve_single_selector(".menu", "> li"), ".menu > li");
    }

    #[test]
    fn test_resolve_leading_general_sibling_combinator() {
        assert_eq!(resolve_single_selector(".card", "~ span"), ".card ~ span");
    }

    // ── end-to-end lowering with & + & ────────────────────────────────────────

    #[test]
    fn test_lower_adjacent_sibling_amp_amp() {
        // .button { & + & { margin-left: 8px; } }
        // → ".button + .button": every `&` is replaced, not only a leading one
        let doc = make_doc_with_rule(".button", vec![AstNode::NestedCssRule(NestedCssRule {
            selector: "& + &",
            properties: vec![prop("margin-left", "8px")],
            inject_blocks: vec![],
            children: vec![],
            span: Z,
        })]);
        let resolved = lower(doc).expect("should succeed");
        let rules = &resolved.components[0].nested_css_rules;
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].css_selector, ".button + .button");
    }

    #[test]
    fn test_lower_general_sibling_amp_amp() {
        let doc = make_doc_with_rule(".item", vec![AstNode::NestedCssRule(NestedCssRule {
            selector: "& ~ &",
            properties: vec![prop("border-top", "1px solid #ccc")],
            inject_blocks: vec![],
            children: vec![],
            span: Z,
        })]);
        let resolved = lower(doc).expect("should succeed");
        assert_eq!(resolved.components[0].nested_css_rules[0].css_selector, ".item ~ .item");
    }

    #[test]
    fn test_lower_amp_wildcard_child() {
        // & > * — wildcard child selector
        let doc = make_doc_with_rule(".grid", vec![AstNode::NestedCssRule(NestedCssRule {
            selector: "& > *",
            properties: vec![prop("flex", "1")],
            inject_blocks: vec![],
            children: vec![],
            span: Z,
        })]);
        let resolved = lower(doc).expect("should succeed");
        assert_eq!(resolved.components[0].nested_css_rules[0].css_selector, ".grid > *");
    }

    #[test]
    fn test_lower_grouped_with_combinator_in_comma_list() {
        // .button { &:focus-visible, [data-pressed] { ... } }
        // → two parts, both correctly expanded
        let doc = make_doc_with_rule(".button", vec![AstNode::NestedCssRule(NestedCssRule {
            selector: "&:focus-visible, [data-pressed]",
            properties: vec![prop("outline", "2px solid blue")],
            inject_blocks: vec![],
            children: vec![],
            span: Z,
        })]);
        let resolved = lower(doc).expect("should succeed");
        let rules = &resolved.components[0].nested_css_rules;
        assert_eq!(rules.len(), 1);
        assert_eq!(
            rules[0].css_selector,
            ".button:focus-visible,\n.button[data-pressed]"
        );
    }

    #[test]
    fn test_lower_grouped_both_amp_forms() {
        // &:focus-visible, &[data-pressed] — both parts use &
        let doc = make_doc_with_rule(".btn", vec![AstNode::NestedCssRule(NestedCssRule {
            selector: "&:focus-visible, &[data-pressed]",
            properties: vec![prop("outline", "2px solid blue")],
            inject_blocks: vec![],
            children: vec![],
            span: Z,
        })]);
        let resolved = lower(doc).expect("should succeed");
        assert_eq!(
            resolved.components[0].nested_css_rules[0].css_selector,
            ".btn:focus-visible,\n.btn[data-pressed]"
        );
    }

    // ── selectors in variant options ──────────────────────────────────────────

    /// An option's nested rules follow its own class alone: they're as specific as the component's
    /// (0,2,0), and over them by their layer, so a class passed in can still go over both.
    #[test]
    fn test_variant_focus_visible_follows_the_options_class() {
        let doc = make_doc_with_rule(".button", vec![AstNode::VariantsBlock(VariantsBlock {
            span: Z,
            variants: vec![VariantDefinition {
                name: "variant",
                span: Z,
                variants: vec![VariantOption {
                    name: "action",
                    properties: vec![prop("background", "var(--color-action)")],
                    conditional_blocks: vec![],
                    nested_css_rules: vec![NestedCssRule {
                        selector: "&:focus-visible",
                        properties: vec![prop("outline", "2px solid blue")],
                        inject_blocks: vec![],
                        children: vec![],
                        span: Z,
                    }],
                    compose_blocks: vec![],
                    inject_blocks: vec![],
                    nested_records: vec![],
                    media_queries: vec![],
                    span: Z,
                }],
            }],
            compound: vec![],
        })]);

        let resolved = lower(doc).expect("should succeed");
        let opt = &resolved.components[0].variants["variant"]["action"];
        assert_eq!(opt.nested_css_rules.len(), 1);
        assert_eq!(
            opt.nested_css_rules[0].css_selector,
            ".button--variant-action:focus-visible",
            "must follow the option's class"
        );
    }

    #[test]
    fn test_variant_data_attribute_follows_the_options_class() {
        let doc = make_doc_with_rule(".button", vec![AstNode::VariantsBlock(VariantsBlock {
            span: Z,
            variants: vec![VariantDefinition {
                name: "variant",
                span: Z,
                variants: vec![VariantOption {
                    name: "action",
                    properties: vec![],
                    conditional_blocks: vec![],
                    nested_css_rules: vec![NestedCssRule {
                        selector: "[data-pressed]",
                        properties: vec![prop("outline", "2px solid blue")],
                        inject_blocks: vec![],
                        children: vec![],
                        span: Z,
                    }],
                    compose_blocks: vec![],
                    inject_blocks: vec![],
                    nested_records: vec![],
                    media_queries: vec![],
                    span: Z,
                }],
            }],
            compound: vec![],
        })]);

        let resolved = lower(doc).expect("should succeed");
        let opt = &resolved.components[0].variants["variant"]["action"];
        assert_eq!(
            opt.nested_css_rules[0].css_selector,
            ".button--variant-action[data-pressed]",
            "a bare attribute selector must follow the option's class"
        );
    }

    #[test]
    fn test_variant_comma_grouped_selector_follows_the_options_class_in_all_parts() {
        // &:focus-visible, [data-pressed]: both parts must follow the option's class
        let doc = make_doc_with_rule(".button", vec![AstNode::VariantsBlock(VariantsBlock {
            span: Z,
            variants: vec![VariantDefinition {
                name: "variant",
                span: Z,
                variants: vec![VariantOption {
                    name: "action",
                    properties: vec![],
                    conditional_blocks: vec![],
                    nested_css_rules: vec![NestedCssRule {
                        selector: "&:focus-visible, [data-pressed]",
                        properties: vec![prop("outline", "2px solid blue")],
                        inject_blocks: vec![],
                        children: vec![],
                        span: Z,
                    }],
                    compose_blocks: vec![],
                    inject_blocks: vec![],
                    nested_records: vec![],
                    media_queries: vec![],
                    span: Z,
                }],
            }],
            compound: vec![],
        })]);

        let resolved = lower(doc).expect("should succeed");
        let opt = &resolved.components[0].variants["variant"]["action"];
        assert_eq!(opt.nested_css_rules.len(), 1);
        let sel = &opt.nested_css_rules[0].css_selector;
        assert!(
            sel.contains(".button--variant-action:focus-visible"),
            "the focus-visible part must follow the option's class; got: {sel}"
        );
        assert!(
            sel.contains(".button--variant-action[data-pressed]"),
            "the data-pressed part must follow the option's class; got: {sel}"
        );
    }

    // ── dangling combinator detection ─────────────────────────────────────────

    #[test]
    fn test_dangling_combinator_produces_lower_error() {
        // A selector that ends with a combinator after expansion must produce
        // a LowerError rather than silently emitting invalid CSS.
        let doc = make_doc_with_rule(".btn", vec![AstNode::NestedCssRule(NestedCssRule {
            selector: "& +",   // bare trailing combinator — invalid
            properties: vec![prop("color", "red")],
            inject_blocks: vec![],
            children: vec![],
            span: Z,
        })]);
        let errors = lower(doc).expect_err("should fail on dangling combinator");
        assert!(!errors.is_empty(), "must report at least one error");
        let msg = &errors[0].message;
        assert!(
            msg.contains("dangling combinator") || msg.contains("empty selector"),
            "unexpected error message: {msg}"
        );
    }

    // ── @variants grammar-fallback detection ─────────────────────────────────────

    /// When a broken @variants block falls through the PEG grammar and is re-parsed
    /// as a nested CSS rule with selector "@variants", lower() must report a clear
    /// error instead of emitting invalid CSS with "@variants" as a selector fragment.
    #[test]
    fn test_at_variants_nested_css_rule_fallback_produces_error() {
        // Simulate what the parser produces when @variants fails to parse:
        // a NestedCssRule whose selector is the literal string "@variants".
        let doc = make_doc_with_rule(".btn", vec![AstNode::NestedCssRule(NestedCssRule {
            selector: "@variants",
            properties: vec![],
            inject_blocks: vec![],
            children: vec![],
            span: Span { start: 10, end: 50 },
        })]);
        let errors = lower(doc).expect_err("should fail when @variants falls back to nested_css_rule");
        assert!(!errors.is_empty(), "must report at least one error");
        let msg = &errors[0].message;
        assert!(
            msg.contains("@variants"),
            "error must mention @variants; got: {msg}"
        );
        assert!(
            msg.contains("could not be parsed") || msg.contains("syntax error"),
            "error must indicate a parse failure; got: {msg}"
        );
    }

    /// Trailing whitespace in the selector (as css_selector is atomic and includes it)
    /// must still trigger the @variants detection.
    #[test]
    fn test_at_variants_selector_with_trailing_whitespace_detected() {
        let doc = make_doc_with_rule(".btn", vec![AstNode::NestedCssRule(NestedCssRule {
            selector: "@variants ",  // trailing space from atomic css_selector rule
            properties: vec![],
            inject_blocks: vec![],
            children: vec![],
            span: Z,
        })]);
        let errors = lower(doc).expect_err("should fail");
        assert!(!errors.is_empty());
        assert!(errors[0].message.contains("@variants"));
    }

    // ── bare nested same-name reference resolves to a top-level identity ─────────

    fn comp_names<'b>(d: &'b ResolvedDocument<'_>) -> Vec<&'b str> {
        d.components.iter().map(|c| c.scoped_name.as_str()).collect()
    }
    /// The nested rules of a component, then those of its options.
    fn rule_selectors<'a>(d: &'a ResolvedDocument<'_>, comp: &str) -> Vec<&'a str> {
        let rules = |c: &'a ResolvedComponent<'_>| {
            let options = c.variants.values().flat_map(|g| g.values()).flat_map(|o| &o.nested_css_rules);
            c.nested_css_rules.iter().chain(options).map(|r| r.css_selector.as_str()).collect()
        };
        d.components.iter().find(|c| c.scoped_name == comp).map(rules).unwrap_or_default()
    }

    #[test]
    fn bare_nested_unknown_name_is_a_descendant_rule_with_an_identity() {
        // `.switch { .thumb {} }` reads as CSS reads it, `.switch .thumb`; `thumb`,
        // declared nowhere at the top level, gets one empty identity for its resolver.
        let doc = CCSSDocument::parse(".switch { display: flex; .thumb { width: 10px; } }")
            .expect("parse");
        let resolved = lower(doc).expect("lower");
        assert_eq!(comp_names(&resolved), vec!["switch", "thumb"]);
        assert_eq!(rule_selectors(&resolved, "switch"), vec![".switch .thumb"]);
        let thumb = resolved
            .components
            .iter()
            .find(|c| c.scoped_name == "thumb")
            .unwrap();
        assert!(
            thumb.base_properties.is_empty(),
            "thumb's width is the rule's, not its own"
        );
    }

    #[test]
    fn bare_nested_known_name_becomes_contextual_descendant_rule() {
        // `.ripple` is declared top-level; the bare `.ripple` nested in `.card` is a
        // contextual reference → `.card .ripple`, not a second `ripple` component.
        let doc = CCSSDocument::parse(
            ".ripple { background: gray; } .card { .ripple { background: green; } }",
        )
        .expect("parse");
        let resolved = lower(doc).expect("lower");
        let mut names = comp_names(&resolved);
        names.sort();
        assert_eq!(names, vec!["card", "ripple"], "exactly one ripple identity");
        assert_eq!(rule_selectors(&resolved, "card"), vec![".card .ripple"]);
    }

    #[test]
    fn bare_nested_known_name_in_variant_is_scoped_to_the_option() {
        let doc = CCSSDocument::parse(
            ".ripple { background: gray; } \
             .button { @variants { variant { secondary { .ripple { background: red; } } } } }",
        )
        .expect("parse");
        let resolved = lower(doc).expect("lower");
        assert_eq!(
            rule_selectors(&resolved, "button"),
            vec![".button--variant-secondary .ripple"]
        );
    }

    #[test]
    fn extern_identity_resolves_contextually_without_synthesizing_a_duplicate() {
        // Mirrors global mode: `.ripple` lives in another file (extern), and this
        // file only references it. The reference must NOT synthesize a local `ripple`
        // identity (that would collide with the real one across files).
        let extern_ids: HashSet<String> = ["ripple".to_string()].into_iter().collect();
        let doc = CCSSDocument::parse(".card { .ripple { background: green; } }").expect("parse");
        let resolved = lower_with_extern_identities(doc, &extern_ids).expect("lower");
        assert_eq!(comp_names(&resolved), vec!["card"], "no synthesized ripple");
        assert_eq!(rule_selectors(&resolved, "card"), vec![".card .ripple"]);
    }

    #[test]
    fn nested_classes_are_descendant_rules_at_every_depth() {
        // Every nested class is a descendant rule, whether its identity is this
        // file's (`own`), another file's (`ext`) or nowhere's (`fresh`, synthesized
        // once); nesting deeper adds to the selector, as in CSS.
        let extern_ids: HashSet<String> = ["ext".to_string()].into_iter().collect();
        let doc = CCSSDocument::parse(
            ".own { color: gray; } \
             .card { .own { color: red; } .ext { color: blue; } \
                     .fresh { color: green; .own { color: pink; } .ext { color: tan; } } }",
        )
        .expect("parse");
        let resolved = lower_with_extern_identities(doc, &extern_ids).expect("lower");
        let mut names = comp_names(&resolved);
        names.sort();
        assert_eq!(
            names,
            vec!["card", "fresh", "own"],
            "no ext identity here, one own"
        );
        assert_eq!(
            rule_selectors(&resolved, "card"),
            vec![
                ".card .own",
                ".card .ext",
                ".card .fresh",
                ".card .fresh .own",
                ".card .fresh .ext"
            ]
        );
        assert!(rule_selectors(&resolved, "fresh").is_empty());
    }

    #[test]
    fn compose_inside_a_state_block_inlines_the_composed_props() {
        // `.x { &[data-on] { @compose { ring; } } }` — a state can't add a class, so
        // `ring`'s base props are copied into the state rule's properties.
        let doc = CCSSDocument::parse(
            ".ring { outline: 2px solid red; outline-offset: 2px; } \
             .x { &[data-on] { @compose { ring; } } }",
        )
        .expect("parse");
        let resolved = lower(doc).expect("lower");
        let x = resolved.components.iter().find(|c| c.scoped_name == "x").unwrap();
        let block = &x.pseudo_blocks[0];
        assert_eq!(block.selector, "&[data-on]");
        let decls: Vec<(&str, &str)> =
            block.properties.iter().map(|p| (p.key, p.value)).collect();
        assert_eq!(decls, vec![("outline", "2px solid red"), ("outline-offset", "2px")]);
        assert!(block.compose_blocks.is_empty(), "compose source consumed");
    }

    /// A contextual `@compose` error for an unknown token names the nearest class, but not for a
    /// token a composed class composes: that error is said at the token written here, which a
    /// replacement would replace.
    #[test]
    fn a_contextual_compose_error_names_the_nearest_class_for_its_own_token() {
        let src = ".card { color: red; }\n.wrap { @compose { gone; } }\n\
                   .x { &:hover { @compose { crad; wrap; } } }\n";
        let errs = lower(CCSSDocument::parse(src).expect("parse")).expect_err("unknown tokens");
        let named: Vec<(&str, Option<&str>)> = errs
            .iter()
            .map(|e| (&src[e.span.start..e.span.end], crate::diag::suggestion(&e.message)))
            .collect();
        assert_eq!(named, [("crad", Some("card")), ("wrap", None)], "got {errs:?}");
    }

    /// A compound that names an unknown variant or option is said at that name, with the nearest
    /// variant or option of the class.
    #[test]
    fn a_compound_error_is_said_at_the_unknown_name_with_the_nearest() {
        let src = ".b {\n  @variants {\n    size { sm { gap: 1px; } lg { gap: 2px; } }\n    \
                   tone { quiet { color: gray; } }\n    \
                   @compound { sise[lg], tone[quiet] { color: red; } \
                   size[lgg], tone[quiet] { color: blue; } }\n  }\n}\n";
        let errs = lower(CCSSDocument::parse(src).expect("parse")).expect_err("unknown names");
        let named: Vec<(&str, Option<&str>)> = errs
            .iter()
            .map(|e| (&src[e.span.start..e.span.start + 4], crate::diag::suggestion(&e.message)))
            .collect();
        assert_eq!(named, [("sise", Some("size")), ("lgg]", Some("lg"))], "got {errs:?}");
    }

    /// A contextual `@compose` error is said at its token: in a class's state block, in a
    /// variant option's state block, in a nested class, and in a nested class's state block.
    #[test]
    fn a_contextual_compose_error_is_said_at_its_token() {
        let src = ".x {\n  &:hover { @compose { aa; } }\n  \
                   @variants { tone { quiet { &:focus { @compose { bb; } } } } }\n  \
                   .icon { @compose { cc; } &:active { @compose { dd; } } }\n}\n";
        let errs = lower(CCSSDocument::parse(src).expect("parse")).expect_err("unknown tokens");
        let mut at: Vec<&str> = errs.iter().map(|e| &src[e.span.start..e.span.end]).collect();
        at.sort();
        assert_eq!(at, ["aa", "bb", "cc", "dd"], "got {errs:?}");
    }

    #[test]
    fn explicit_decl_after_compose_in_state_block_wins() {
        let doc = CCSSDocument::parse(
            ".ring { outline: 2px solid red; } \
             .x { &[data-on] { @compose { ring; } outline: 4px dashed blue; } }",
        )
        .expect("parse");
        let resolved = lower(doc).expect("lower");
        let x = resolved.components.iter().find(|c| c.scoped_name == "x").unwrap();
        // The composed prop goes where `@compose` is; the explicit one comes after and wins.
        let outlines: Vec<&str> = x.pseudo_blocks[0]
            .properties
            .iter()
            .filter(|p| p.key == "outline")
            .map(|p| p.value)
            .collect();
        assert_eq!(outlines, vec!["2px solid red", "4px dashed blue"]);
    }

    #[test]
    fn explicit_decl_before_compose_in_state_block_loses() {
        let doc = CCSSDocument::parse(
            ".ring { outline: 2px solid red; } .dot { color: red; } \
             .x { &[data-on] { outline: 4px dashed blue; @compose { ring; } gap: 1px; @compose { dot; } } }",
        )
        .expect("parse");
        let resolved = lower(doc).expect("lower");
        let x = resolved.components.iter().find(|c| c.scoped_name == "x").unwrap();
        // each composed list where its `@compose` is written: the composed outline comes last
        let props: Vec<(&str, &str)> = x.pseudo_blocks[0].properties.iter().map(|p| (p.key, p.value)).collect();
        assert_eq!(
            props,
            [("outline", "4px dashed blue"), ("outline", "2px solid red"), ("gap", "1px"), ("color", "red")]
        );
    }

    #[test]
    fn compose_a_stateful_component_into_a_state_block_is_rejected() {
        let doc = CCSSDocument::parse(
            ".stateful { color: blue; &:hover { color: green; } } \
             .x { &[data-on] { @compose { stateful; } } }",
        )
        .expect("parse");
        let errors = lower(doc).expect_err("should reject");
        assert!(errors.iter().any(|e| e.message.contains("stateful")), "{errors:?}");
    }

    #[test]
    fn contextual_child_with_no_identity_anywhere_is_synthesized() {
        // A name that is neither top-level nor extern, only ever styled under a
        // state context, still gets one synthesized identity so a resolver exists.
        let doc = CCSSDocument::parse(".menu { &:hover { .item { color: red; } } }").expect("parse");
        let resolved = lower(doc).expect("lower");
        let mut names = comp_names(&resolved);
        names.sort();
        assert_eq!(names, vec!["item", "menu"]);
        assert_eq!(rule_selectors(&resolved, "menu"), vec![".menu:hover .item"]);
    }

    #[test]
    fn a_state_in_a_nested_class_keeps_its_inject_compose_and_classes() {
        // `.card { .title { &:hover { … } } }` is `.card .title:hover`, holding what a
        // state holds: an injected variable, a composed class's declarations, and a
        // class nested in it (`.card .title:hover .icon`).
        let doc = CCSSDocument::parse(
            ".ring { outline: 1px solid; } \
             .card { .title { &:hover { @inject { color; } @compose { ring; } \
                                        .icon { opacity: 1; } } } }",
        )
        .expect("parse");
        let (resolved, tokens) = lower_with_tokens(doc).expect("lower");
        assert_eq!(
            rule_selectors(&resolved, "card"),
            vec![".card .title:hover", ".card .title:hover .icon"]
        );
        let card = resolved
            .components
            .iter()
            .find(|c| c.scoped_name == "card")
            .unwrap();
        let decls: Vec<(&str, &str)> = card.nested_css_rules[0]
            .properties
            .iter()
            .map(|p| (p.key, p.value))
            .collect();
        assert!(decls.contains(&("outline", "1px solid")), "{decls:?}");
        assert!(
            decls.contains(&("color", "var(--card-title-color-hover)")),
            "{decls:?}"
        );
        let vars: Vec<(&str, &str)> = tokens
            .iter()
            .map(|t| (t.var_name.as_str(), t.component.as_str()))
            .collect();
        assert_eq!(vars, vec![("--card-title-color-hover", "card")]);
        let mut names = comp_names(&resolved);
        names.sort();
        assert_eq!(names, vec!["card", "icon", "ring", "title"]);
    }

    #[test]
    fn an_at_rule_in_a_nested_class_wraps_its_rules() {
        // `.card { .title { @media … { color: red; &:hover { … } svg { … } } } }`:
        // an at-rule block on the owner around `.card .title`, its state and its
        // nested selector, after the owner's own at-rule blocks.
        let doc = CCSSDocument::parse(
            ".card { @media (hover: none) { gap: 0; } \
                     .title { color: blue; \
                              @media (min-width: 600px) { color: red; \
                                                          &:hover { color: green; } \
                                                          svg { fill: red; } } } }",
        )
        .expect("parse");
        let resolved = lower(doc).expect("lower");
        let card = resolved
            .components
            .iter()
            .find(|c| c.scoped_name == "card")
            .unwrap();
        assert_eq!(rule_selectors(&resolved, "card"), vec![".card .title"]);
        assert_eq!(card.media_queries.len(), 2);
        let block = &card.media_queries[1];
        assert_eq!(block.at, vec!["@media (min-width: 600px)"]);
        assert!(block.properties.is_empty() && block.pseudo_blocks.is_empty());
        let rules: Vec<(&str, &str)> = block
            .nested_css_rules
            .iter()
            .map(|r| (r.css_selector.as_str(), r.properties[0].value))
            .collect();
        assert_eq!(
            rules,
            vec![
                (".card .title", "red"),
                (".card .title:hover", "green"),
                (".card .title svg", "red")
            ]
        );
    }

    #[test]
    fn an_at_rule_in_a_nested_selector_wraps_it() {
        // `> li { @media … { … } }` is `@media … { .card > li { … } }`, as CSS nesting reads it;
        // around a nested selector in an at-rule block, the outer at-rules come first.
        let doc = CCSSDocument::parse(
            ".card { > li { gap: 1px; \
                            @media (min-width: 600px) { gap: 2px; &:hover { color: red; } span { fill: red; } } \
                            gap: 3px; } \
                     @supports (display: grid) { > p { @media (hover: hover) { color: blue; } } } }",
        )
        .expect("parse");
        let resolved = lower(doc).expect("lower");
        let card = resolved.components.iter().find(|c| c.scoped_name == "card").unwrap();
        let gaps: Vec<&str> = card.nested_css_rules.iter().map(|r| r.properties[0].value).collect();
        assert_eq!(rule_selectors(&resolved, "card"), vec![".card > li", ".card > li"]);
        assert_eq!(gaps, vec!["1px", "3px"], "the declaration after the block is a rule of its own");
        type Block<'s> = (Vec<&'s str>, Vec<(&'s str, &'s str)>);
        let blocks: Vec<Block> = card
            .media_queries
            .iter()
            .map(|b| {
                let rules = b.nested_css_rules.iter().filter(|r| !r.properties.is_empty());
                (b.at.clone(), rules.map(|r| (r.css_selector.as_str(), r.properties[0].value)).collect())
            })
            .filter(|(_, rules): &(_, Vec<_>)| !rules.is_empty())
            .collect();
        assert_eq!(
            blocks,
            vec![
                (
                    vec!["@media (min-width: 600px)"],
                    vec![(".card > li", "2px"), (".card > li:hover", "red"), (".card > li span", "red")]
                ),
                (vec!["@supports (display: grid)", "@media (hover: hover)"], vec![(".card > p", "blue")]),
            ]
        );
    }

    #[test]
    fn a_nested_class_in_a_variant_option_is_scoped_to_it() {
        // In an option, as in CSS: `.button--size-s .icon`; its variable is
        // named off the group and option, as an option's own variables are.
        let doc = CCSSDocument::parse(
            ".button { @variants { size { s { .icon { width: 1rem; @inject { color; } } } } } }",
        )
        .expect("parse");
        let (resolved, tokens) = lower_with_tokens(doc).expect("lower");
        assert_eq!(
            rule_selectors(&resolved, "button"),
            vec![".button--size-s .icon"]
        );
        let vars: Vec<&str> = tokens.iter().map(|t| t.var_name.as_str()).collect();
        assert_eq!(vars, vec!["--button-icon-color-size-s"]);
    }

    #[test]
    fn a_nested_class_in_a_variant_option_composes_by_value() {
        let doc = CCSSDocument::parse(
            ".pad { padding: 1px; } .button { @variants { size { s { \
             .icon { @compose { pad; } @media (min-width: 1px) { @compose { pad; } } } } } } }",
        )
        .expect("parse");
        let resolved = lower(doc).expect("lower");
        let button = resolved.components.iter().find(|c| c.scoped_name == "button").unwrap();
        let option = &button.variants["size"]["s"];
        let in_media = &option.media_queries[0].nested_css_rules;
        for rule in option.nested_css_rules.iter().chain(in_media) {
            assert_eq!(rule.css_selector, ".button--size-s .icon");
            let decls: Vec<(&str, &str)> = rule.properties.iter().map(|p| (p.key, p.value)).collect();
            assert_eq!(decls, [("padding", "1px")]);
        }
        assert_eq!((option.nested_css_rules.len(), in_media.len()), (1, 1));
    }
}
