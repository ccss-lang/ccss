use crate::ast::{ConstantsBlock, CssRule, KeyframesBlock, MediaBlock, Property, PseudoSelectorBlock, ThemeBlock, TokensBlock};
use crate::order::{compose_copies, place, role_at, Body, Build, Copied, Copies, Placed, What};
use crate::atomize::{compose_ranks, state_suffix};
use crate::guards::{Container, GuardPlan, ListRef};
use crate::layers::{LayerKey, Role, Tier};
use crate::lower::ResolvedComponent;
use crate::module_loader::ImportRegistry;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};

fn write_properties(out: &mut String, props: &[Property<'_>]) {
    for p in props {
        out.push_str("  ");
        out.push_str(p.key);
        out.push_str(": ");
        out.push_str(p.value);
        if p.important {
            out.push_str(" !important");
        }
        out.push_str(";\n");
    }
}

fn write_rule(out: &mut String, selector: &str, props: &[Property<'_>]) {
    out.push_str(selector);
    out.push_str(" {\n");
    write_properties(out, props);
    out.push_str("}\n");
}

// A rule inside its at-rules, hoisted: `@media a { @supports b { selector { props } } }`.
// Dev mode does not run Lightning CSS, so nested at-rules are lowered here rather
// than passed through in nested form. The hoisted output works in all browsers.
fn write_at_rule(out: &mut String, at: &[&str], selector: &str, props: &[Property<'_>]) {
    if at.is_empty() {
        return write_rule(out, selector, props);
    }
    for (d, a) in at.iter().enumerate() {
        out.push_str(&"  ".repeat(d));
        out.push_str(a);
        out.push_str(" {\n");
    }
    let mut rule = String::new();
    write_rule(&mut rule, selector, props);
    let pad = "  ".repeat(at.len());
    for line in rule.lines() {
        out.push_str(&pad);
        out.push_str(line);
        out.push('\n');
    }
    for d in (0..at.len()).rev() {
        out.push_str(&"  ".repeat(d));
        out.push_str("}\n");
    }
}

/// One rule of a component as the dev build writes it, with its layer key (the
/// same key the production build gives the atoms made from it).
pub(crate) struct DevRule<'c, 'a> {
    pub key: LayerKey,
    pub selector: String,
    /// The at-rules around the rule, outermost first (empty for none).
    pub at: &'c [&'a str],
    pub props: Cow<'c, [Property<'a>]>,
}

/// A state block's rules: one, or (when a guard covers some of its declarations, see
/// [`crate::guards`]) one per guard, all in the layer its unguarded selector gives it.
#[allow(clippy::too_many_arguments)]
fn push_state<'c, 'a>(
    rules: &mut Vec<DevRule<'c, 'a>>,
    plan: &GuardPlan,
    list: ListRef,
    idx: usize,
    block: &'c PseudoSelectorBlock<'a>,
    key: LayerKey,
    selector: String,
    at: &'c [&'a str],
) {
    match plan.split(list, idx, block) {
        None => rules.push(DevRule { key, selector, at, props: Cow::Borrowed(&block.properties) }),
        Some(parts) => {
            for (guard, props) in parts {
                let selector = format!("{selector}{}", weightless(&guard));
                rules.push(DevRule { key, selector, at, props: Cow::Owned(props) });
            }
        }
    }
}

/// `guard`, adding no specificity: a rule of the layer, another of the block's or another
/// component's, is weighed as the block is written.
fn weightless(guard: &str) -> String {
    if guard.starts_with(":not(") { format!(":where({guard})") } else { guard.to_string() }
}

/// Put one list of a body ([`place`]) in `rules`: `lead` is the body's selector, `k` the body for the
/// guard plan, `copies` the composed rules the body writes again ([`compose_copies`]).
fn push_placed<'c, 'a>(
    rules: &mut Vec<DevRule<'c, 'a>>,
    plan: &GuardPlan,
    k: Container,
    body: &Body<'c, 'a>,
    lead: &str,
    copies: &'c [Copied<'a>],
    p: Placed<'a>,
) {
    match p.what {
        What::Decls { mi, props } => {
            rules.push(DevRule { key: p.key, selector: lead.to_string(), at: body.at(mi), props: Cow::Owned(props) })
        }
        What::State { mi, bi } => {
            let block = &body.states(mi)[bi];
            let selector = format!("{lead}{}", state_suffix(block.selector));
            push_state(rules, plan, ListRef::new(k, mi), bi, block, p.key, selector, body.at(mi));
        }
        What::Nested { mi, ri } => {
            let rule = &body.nested(mi)[ri];
            rules.push(DevRule { key: p.key, selector: rule.css_selector.clone(), at: body.at(mi), props: Cow::Borrowed(&rule.properties) });
        }
        What::Copy(c) => {
            let m = &copies[c];
            let selector = format!("{}{}", m.selector(lead), weightless(&m.guard));
            rules.push(DevRule { key: p.key, selector, at: &m.at, props: Cow::Borrowed(&m.props) });
        }
    }
}

/// A component's rules: what it writes before its `@variants` block, in the order written (its
/// declarations, state blocks, nested rules, at-rule blocks, and the composed rules it writes again
/// where its `@compose` is, `copies`), each variant option and each compound variant (each in its own
/// order), then what it writes after `@variants`. Each rule's layer comes from [`place`].
pub(crate) fn dev_rules<'c, 'a>(
    component: &'c ResolvedComponent<'a>,
    rank: u32,
    copies: &'c Copies<'a>,
) -> Vec<DevRule<'c, 'a>> {
    // Use scoped_name (not the raw selector) so nested components like "header-nav-bar"
    // emit ".header-nav-bar {}" which matches the class string the TS resolver returns.
    let base_sel = format!(".{}", component.scoped_name);
    let mut rules = Vec::new();
    let plan = copies.plan(component);
    let body = Body::of_component(component);
    let (before, after): (Vec<_>, Vec<_>) = place(&body, &base_sel, rank, role_at(component), &copies.base)
        .into_iter()
        .partition(|p| !matches!(p.key.tier, Tier::Component { role: Role::After, .. }));
    for p in before {
        push_placed(&mut rules, &plan, Container::Base, &body, &base_sel, &copies.base, p);
    }
    for (gi, (_variant_name, options)) in component.variants.iter().enumerate() {
        for (oi, (_option_name, option)) in options.iter().enumerate() {
            let opt_sel = format!(".{}", option.scoped_class);
            let body = Body::of_option(option);
            let copies = copies.option(gi, oi);
            for p in place(&body, &opt_sel, rank, |_| Role::Variant(gi as u32), copies) {
                push_placed(&mut rules, &plan, Container::Option(gi, oi), &body, &opt_sel, copies, p);
            }
        }
    }
    for (xi, cv) in component.compound_variants.iter().enumerate() {
        let cx_sel = format!(".{}", cv.scoped_class);
        let body = Body::of_compound(cv);
        for p in place(&body, &cx_sel, rank, |_| Role::Compound(xi as u32), &[]) {
            push_placed(&mut rules, &plan, Container::Compound(xi), &body, &cx_sel, &[], p);
        }
    }
    for p in after {
        push_placed(&mut rules, &plan, Container::Base, &body, &base_sel, &copies.base, p);
    }
    rules
}

/// A component's dev CSS without layers, in the dev build's rule order.
pub fn emit_component(component: &ResolvedComponent<'_>) -> String {
    let mut out = String::new();
    for (i, rule) in dev_rules(component, 0, &Copies::default()).iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        write_at_rule(&mut out, rule.at, &rule.selector, &rule.props);
    }
    out
}

pub fn emit_document(components: &[ResolvedComponent<'_>]) -> String {
    components
        .iter()
        .map(emit_component)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Emit a complete dev-mode CSS file for a resolved document, with the
/// compose depths taken from the local components alone.
pub fn emit_dev_css(
    components: &[ResolvedComponent<'_>],
    css_rules: &[CssRule<'_>],
    keyframes: &[KeyframesBlock<'_>],
    media: &[MediaBlock<'_>],
    tokens: &[TokensBlock<'_>],
    constants: &[ConstantsBlock<'_>],
    themes: &[ThemeBlock<'_>],
) -> String {
    emit_dev_css_with_imports(components, css_rules, keyframes, media, tokens, constants, themes, None)
}

/// Emit a complete dev-mode CSS file for a resolved document.
///
/// Dev mode uses **stable monoclass selectors** whose names come from the
/// component name and variant/option names — never from property values.
/// This guarantees that changing a CSS value (e.g. `margin: 4px` → `8px`)
/// never alters the generated TS module, enabling pure CSS-swap HMR without
/// page reloads.
///
/// Every rule sits in the layer its [`LayerKey`] names, the same layer the
/// production build puts its atoms in, so the two builds settle every conflict
/// alike and neither depends on the order sheets load in. Keyframes, tokens and
/// theme blocks stay unlayered, as do `!important` declarations (split into a
/// rule of their own after the layers). `imports` supplies the compose depth of
/// components defined in other files, and what they put on an element
/// ([`compose_copies`]).
#[allow(clippy::too_many_arguments)]
pub fn emit_dev_css_with_imports(
    components: &[ResolvedComponent<'_>],
    css_rules: &[CssRule<'_>],
    keyframes: &[KeyframesBlock<'_>],
    media: &[MediaBlock<'_>],
    tokens: &[TokensBlock<'_>],
    constants: &[ConstantsBlock<'_>],
    themes: &[ThemeBlock<'_>],
    imports: Option<&ImportRegistry>,
) -> String {
    // One block per layer: rules sharing a layer keep their order inside it,
    // and the cascade orders the blocks by layer wherever they sit.
    let mut blocks: BTreeMap<LayerKey, String> = BTreeMap::new();
    let mut important = String::new();
    let mut layered = |key: LayerKey, at: &[&str], selector: &str, props: &[Property<'_>]| {
        let (imp, normal): (Vec<Property<'_>>, Vec<Property<'_>>) = props.iter().cloned().partition(|p| p.important);
        let mut rule = String::new();
        // An empty rule still goes in (an option with no declarations of its
        // own keeps its class visible in the sheet); it changes nothing.
        if !normal.is_empty() || imp.is_empty() {
            write_at_rule(&mut rule, at, selector, &normal);
            blocks.entry(key).or_default().push_str(&rule);
        }
        if !imp.is_empty() {
            write_at_rule(&mut important, at, selector, &imp);
        }
    };

    // An `@property` rule that registers nothing is written outside the layers, as it's written:
    // it has nothing to order ([`CssRule::registers_nothing`]).
    let mut bare = String::new();
    for rule in css_rules {
        let syntax = rule.syntax_descriptor();
        let props: Vec<Property<'_>> = syntax
            .as_deref()
            .map(|value| Property { key: "syntax", value, important: false, span: rule.span })
            .into_iter()
            .chain(rule.missing_descriptors().into_iter().map(|(key, value)| Property {
                key,
                value,
                important: false,
                span: rule.span,
            }))
            .chain(rule.properties.iter().cloned())
            .collect();
        if rule.is_bare_property() {
            bare.push_str(&format!("{} {{}}\n", rule.selector.trim()));
        } else if rule.registers_nothing() {
            write_rule(&mut bare, rule.selector.trim(), &props);
        } else {
            layered(LayerKey::top_level(rule.selector.trim()), &[], rule.selector.trim(), &props);
        }
    }
    let ranks = compose_ranks(components, imports);
    let none = HashSet::new();
    let copies = compose_copies(components, &ranks, imports, imports.map_or(&none, |r| &r.over), false, Build::Dev).copies;
    for ((component, rank), copies) in components.iter().zip(&ranks).zip(&copies) {
        for rule in dev_rules(component, *rank, copies) {
            layered(rule.key, rule.at, &rule.selector, &rule.props);
        }
    }
    drop(layered);
    // A top-level at-rule block's rules, each in the layer its own selector gives
    // it: above every component's rule of the same specificity, as written.
    for mb in media {
        for (selector, text) in crate::layers::split_rules(&mb.body) {
            blocks
                .entry(LayerKey::top_level(&selector))
                .or_default()
                .push_str(&format!("{} {} {{\n{}\n}}\n", mb.keyword, mb.condition.trim(), text));
        }
    }

    let mut out = crate::layers::statement(blocks.keys());
    out.push_str(&bare);
    for kf in keyframes {
        out.push_str(&format!("@keyframes {} {}\n", kf.name, kf.body));
    }
    // @constants and @constants[axis] both emit always-on `:root` vars.
    for tb in tokens {
        out.push_str(":root {\n");
        for prop in &tb.properties {
            let imp = if prop.important { " !important" } else { "" };
            out.push_str(&format!("  {}: {}{};\n", prop.key, prop.value, imp));
        }
        out.push_str("}\n");
    }
    for cb in constants {
        out.push_str(":root {\n");
        for prop in &cb.properties {
            let imp = if prop.important { " !important" } else { "" };
            out.push_str(&format!("  {}: {}{};\n", prop.key, prop.value, imp));
        }
        out.push_str("}\n");
    }
    for theme in themes {
        out.push_str(&format!(":root[data-theme-{}=\"{}\"] {{\n", theme.axis, theme.variant));
        for prop in &theme.properties {
            let imp = if prop.important { " !important" } else { "" };
            out.push_str(&format!("  {}: {}{};\n", prop.key, prop.value, imp));
        }
        out.push_str("}\n");
    }
    for (key, rules) in &blocks {
        out.push_str(&format!("@layer {} {{\n{}}}\n", key.name(), rules));
    }
    out.push_str(&important);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{Property, PseudoSelectorBlock, Span, TokensBlock, ThemeBlock};
    use crate::lower::{ResolvedCompound, ResolvedDocument, ResolvedOption};
    use indexmap::IndexMap;

    const Z: Span = Span { start: 0, end: 0 };

    fn prop<'a>(key: &'a str, value: &'a str) -> Property<'a> {
        Property { key, value, important: false, span: Z }
    }

    fn example_component<'a>() -> ResolvedComponent<'a> {
        let mut style_opts: IndexMap<&'a str, ResolvedOption<'a>> = IndexMap::new();
        style_opts.insert("primary", ResolvedOption {
            scoped_class: "button--style-primary".to_string(),
            composed: vec![],
            compose_spans: Default::default(),
            properties: vec![prop("color", "purple")],
            conditional_blocks: vec![],
            nested_css_rules: vec![],
            media_queries: vec![],
            span: Z,
        });
        style_opts.insert("secondary", ResolvedOption {
            scoped_class: "button--style-secondary".to_string(),
            composed: vec![],
            compose_spans: Default::default(),
            properties: vec![prop("color", "white"), prop("background", "purple")],
            conditional_blocks: vec![],
            nested_css_rules: vec![],
            media_queries: vec![],
            span: Z,
        });

        let mut variants: IndexMap<&'a str, IndexMap<&'a str, ResolvedOption<'a>>> =
            IndexMap::new();
        variants.insert("style", style_opts);

        ResolvedComponent {
            selector: ".button",
            scoped_name: "button".to_string(),
            base_properties: vec![prop("border", "1px solid #000"), prop("border-radius", "4px")],
            pseudo_blocks: vec![PseudoSelectorBlock {
                selector: ":focus",
                properties: vec![prop("outline", "none")],
                inject_blocks: vec![],
                compose_blocks: vec![],
                nested_records: vec![],
                span: Z,
            }],
            media_queries: vec![],
            variants,
            compound_variants: vec![ResolvedCompound {
                selectors: vec![],
                scoped_class: "button--style-primary--intent-action".to_string(),
                properties: vec![prop("text-size", "200%")],
                conditional_blocks: vec![],
                nested_css_rules: vec![],
                media_queries: vec![],
                span: Z,
            }],
            nested_css_rules: vec![],
            base_composed: vec![],
            compose_spans: Default::default(),
            span: Z,
        }
    }

    #[test]
    fn test_emit_component_contains_expected_selectors() {
        let component = example_component();
        let css = emit_component(&component);

        assert!(css.contains(".button {"), "missing base selector");
        assert!(css.contains(".button:focus {"), "missing pseudo block selector");
        assert!(css.contains(".button--style-primary {"), "missing variant option selector");
        assert!(
            css.contains(".button--style-primary--intent-action {"),
            "missing compound variant selector"
        );
    }

    #[test]
    fn test_emit_important_property() {
        let component = ResolvedComponent {
            selector: ".test",
            scoped_name: "test".to_string(),
            base_properties: vec![Property { key: "color", value: "red", important: true, span: Z }],
            pseudo_blocks: vec![],
            media_queries: vec![],
            variants: IndexMap::new(),
            compound_variants: vec![],
            nested_css_rules: vec![],
            base_composed: vec![],
            compose_spans: Default::default(),
            span: Z,
        };

        let css = emit_component(&component);
        assert!(css.contains("color: red !important;"), "missing !important suffix");
    }

    #[test]
    fn test_emit_document_joins_components() {
        let doc = ResolvedDocument { components: vec![example_component(), example_component()] };
        let css = emit_document(&doc.components);
        assert_eq!(css.matches(".button {").count(), 2);
    }

    #[test]
    fn test_emit_component_variant_conditional_block() {
        let mut style_opts: IndexMap<&str, ResolvedOption<'_>> = IndexMap::new();
        style_opts.insert("primary", ResolvedOption {
            scoped_class: "btn--style-primary".to_string(),
            composed: vec![],
            compose_spans: Default::default(),
            properties: vec![prop("background", "blue")],
            conditional_blocks: vec![PseudoSelectorBlock {
                selector: "&:hover",
                properties: vec![prop("background", "darkblue")],
                inject_blocks: vec![],
                compose_blocks: vec![],
                nested_records: vec![],
                span: Z,
            }],
            nested_css_rules: vec![],
            media_queries: vec![],
            span: Z,
        });
        let mut variants = IndexMap::new();
        variants.insert("style", style_opts);

        let component = ResolvedComponent {
            selector: ".btn",
            scoped_name: "btn".to_string(),
            base_properties: vec![],
            pseudo_blocks: vec![],
            media_queries: vec![],
            variants,
            compound_variants: vec![],
            nested_css_rules: vec![],
            base_composed: vec![],
            compose_spans: Default::default(),
            span: Z,
        };
        let css = emit_component(&component);
        assert!(css.contains(".btn--style-primary {"), "missing variant base rule");
        assert!(css.contains(".btn--style-primary:hover {"), "missing variant conditional rule");
        assert!(css.contains("background: darkblue;"), "missing hover value");
    }

    /// An option's state block is as specific as the component's own: its layer puts it over that
    /// one, and leaves a caller's class, in a layer above, over both.
    #[test]
    fn test_emit_variant_focus_visible_is_as_specific_as_the_components() {
        let mut opts: IndexMap<&str, ResolvedOption<'_>> = IndexMap::new();
        opts.insert("action", ResolvedOption {
            scoped_class: "button--variant-action".to_string(),
            composed: vec![],
            compose_spans: Default::default(),
            properties: vec![prop("background", "var(--color-action)")],
            conditional_blocks: vec![PseudoSelectorBlock {
                selector: ":focus-visible",
                properties: vec![prop("outline", "2px solid blue")],
                inject_blocks: vec![],
                compose_blocks: vec![],
                nested_records: vec![],
                span: Z,
            }],
            nested_css_rules: vec![],
            media_queries: vec![],
            span: Z,
        });
        let mut variants = IndexMap::new();
        variants.insert("variant", opts);

        let component = ResolvedComponent {
            selector: ".button",
            scoped_name: "button".to_string(),
            base_properties: vec![],
            pseudo_blocks: vec![],
            media_queries: vec![],
            variants,
            compound_variants: vec![],
            nested_css_rules: vec![],
            base_composed: vec![],
            compose_spans: Default::default(),
            span: Z,
        };
        let css = emit_component(&component);
        assert!(css.contains(".button--variant-action {"), "missing variant base rule");
        assert!(
            css.contains("\n.button--variant-action:focus-visible {"),
            "an option's state block follows its own class alone; got:\n{css}"
        );
    }

    #[test]
    fn test_emit_dev_css_pass_through_blocks() {
        let doc = ResolvedDocument { components: vec![] };
        let tokens = vec![TokensBlock {
            properties: vec![prop("--space-sm", "0.5rem")],
        }];
        let themes = vec![ThemeBlock {
            axis: "palette",
            variant: "dark",
            properties: vec![prop("--bg", "#000")],
            span: crate::ast::Span { start: 0, end: 0 },
        }];
        let css = emit_dev_css(&doc.components, &[], &[], &[], &tokens, &[], &themes);
        assert!(css.contains(":root {"), "missing :root block");
        assert!(css.contains("--space-sm: 0.5rem;"), "missing token");
        assert!(css.contains(":root[data-theme-palette=\"dark\"] {"), "missing theme block");
        assert!(css.contains("--bg: #000;"), "missing theme var");
    }

    #[test]
    fn test_emit_component_uses_scoped_name_not_raw_selector() {
        // For nested components selector and scoped_name differ; the CSS must
        // use scoped_name so it matches the class string the TS resolver returns.
        let component = ResolvedComponent {
            selector: ".nav-bar",            // raw selector from CCSS source
            scoped_name: "header-nav-bar".to_string(), // fully-scoped name from lower
            base_properties: vec![prop("display", "flex")],
            pseudo_blocks: vec![],
            media_queries: vec![],
            variants: IndexMap::new(),
            compound_variants: vec![],
            nested_css_rules: vec![],
            base_composed: vec![],
            compose_spans: Default::default(),
            span: Z,
        };
        let css = emit_component(&component);
        assert!(css.contains(".header-nav-bar {"), "must use scoped_name; got: {css}");
        assert!(!css.contains(".nav-bar {"), "must not use raw selector; got: {css}");
    }

    #[test]
    fn test_emit_dev_css_value_change_does_not_change_selectors() {
        let make_doc = |margin: &'static str| ResolvedDocument {
            components: vec![ResolvedComponent {
                selector: ".card",
                scoped_name: "card".to_string(),
                base_properties: vec![prop("margin", margin)],
                pseudo_blocks: vec![],
                media_queries: vec![],
                variants: IndexMap::new(),
                compound_variants: vec![],
                nested_css_rules: vec![],
                base_composed: vec![],
                compose_spans: Default::default(),
                span: Z,
            }],
        };
        let css_v1 = emit_dev_css(&make_doc("4px").components, &[], &[], &[], &[], &[], &[]);
        let css_v2 = emit_dev_css(&make_doc("8px").components, &[], &[], &[], &[], &[], &[]);
        assert!(css_v1.contains(".card {"), "v1 missing selector; got: {css_v1}");
        assert!(css_v2.contains(".card {"), "v2 missing selector; got: {css_v2}");
        assert!(!css_v1.contains("u-"), "dev CSS must not use hashed utility names; got: {css_v1}");
        // The selectors are identical; only the property value differs
        let v1_selector_line = css_v1.lines().find(|l| l.contains(".card")).unwrap();
        let v2_selector_line = css_v2.lines().find(|l| l.contains(".card")).unwrap();
        assert_eq!(v1_selector_line, v2_selector_line, "selector line must be unchanged across value edits");
    }

    // ── Nested CSS rule emission tests ────────────────────────────────────────

    #[test]
    fn test_emit_component_with_nested_css_rules() {
        use crate::lower::ResolvedNestedCssRule;
        let component = ResolvedComponent {
            selector: ".list-box",
            scoped_name: "list-box".to_string(),
            base_properties: vec![prop("padding", "1rem")],
            pseudo_blocks: vec![],
            media_queries: vec![],
            variants: IndexMap::new(),
            compound_variants: vec![],
            nested_css_rules: vec![
                ResolvedNestedCssRule {
                    css_selector: ".list-box > ul".to_string(),
                    properties: vec![prop("list-style", "none")],
                    composed: vec![],
                    span: Z,
                },
                ResolvedNestedCssRule {
                    css_selector: ".list-box li".to_string(),
                    properties: vec![prop("padding", "0.25rem")],
                    composed: vec![],
                    span: Z,
                },
            ],
            base_composed: vec![],
            compose_spans: Default::default(),
            span: Z,
        };
        let css = emit_component(&component);
        assert!(css.contains(".list-box {"), "missing base rule");
        assert!(css.contains(".list-box > ul {"), "missing nested CSS rule 1");
        assert!(css.contains("list-style: none;"), "missing nested rule 1 property");
        assert!(css.contains(".list-box li {"), "missing nested CSS rule 2");
        assert!(css.contains("padding: 0.25rem;"), "missing nested rule 2 property");
    }

    #[test]
    fn test_emit_dev_css_top_level_css_rules() {
        use crate::ast::CssRule;
        let doc = ResolvedDocument { components: vec![] };
        let css_rules = vec![CssRule {
            selector: ".list-box > ul",
            syntax: None,
            properties: vec![prop("list-style", "none")],
            span: Z,
        }];
        let css = emit_dev_css(&doc.components, &css_rules, &[], &[], &[], &[], &[]);
        assert!(css.contains(".list-box > ul {"), "missing top-level css_rule selector");
        assert!(css.contains("list-style: none;"), "missing top-level css_rule property");
    }

    // ── Media query emission tests ────────────────────────────────────────────

    /// Component-scoped @media blocks are hoisted: @media condition { .scoped-name { } }
    #[test]
    fn test_emit_component_media_query_hoisted() {
        use crate::lower::ResolvedAtBlock;
        let component = ResolvedComponent {
            selector: ".nav-link",
            scoped_name: "nav-link".to_string(),
            base_properties: vec![prop("color", "red")],
            pseudo_blocks: vec![],
            media_queries: vec![ResolvedAtBlock {
                at: vec!["@media (min-width: 769px)"],
                properties: vec![prop("max-width", "100px")],
                pseudo_blocks: vec![],
                nested_css_rules: vec![],
                compose_blocks: vec![],
                span: Z,
            }],
            variants: IndexMap::new(),
            compound_variants: vec![],
            nested_css_rules: vec![],
            base_composed: vec![],
            compose_spans: Default::default(),
            span: Z,
        };
        let css = emit_component(&component);

        assert!(css.contains(".nav-link {"), "missing base rule");
        assert!(css.contains("@media (min-width: 769px)"), "missing @media block");
        assert!(css.contains("  .nav-link {"), "media block must nest scoped selector");
        assert!(css.contains("    max-width: 100px;"), "missing property inside media block");
        // The @media block must appear after the base rule.
        let base_pos = css.find(".nav-link {").unwrap();
        let media_pos = css.find("@media").unwrap();
        assert!(media_pos > base_pos, "@media must come after base rule");
    }

    /// Multiple @media blocks on one component are all emitted.
    #[test]
    fn test_emit_component_multiple_media_queries() {
        use crate::lower::ResolvedAtBlock;
        let at_block = |at, p| ResolvedAtBlock { at: vec![at], properties: vec![p], pseudo_blocks: vec![], nested_css_rules: vec![], compose_blocks: vec![], span: Z };
        let component = ResolvedComponent {
            selector: ".nav",
            scoped_name: "nav".to_string(),
            base_properties: vec![prop("display", "flex")],
            pseudo_blocks: vec![],
            media_queries: vec![
                at_block("@media (min-width: 481px)", prop("max-width", "100px")),
                at_block("@media (min-width: 1025px)", prop("max-width", "400px")),
            ],
            variants: IndexMap::new(),
            compound_variants: vec![],
            nested_css_rules: vec![],
            base_composed: vec![],
            compose_spans: Default::default(),
            span: Z,
        };
        let css = emit_component(&component);
        assert!(css.contains("@media (min-width: 481px)"), "missing first @media");
        assert!(css.contains("@media (min-width: 1025px)"), "missing second @media");
        assert_eq!(css.matches("max-width: 100px;").count(), 1);
        assert_eq!(css.matches("max-width: 400px;").count(), 1);
    }
}
