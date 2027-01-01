use crate::ast::{ConstantsBlock, CssRule, KeyframesBlock, MediaBlock, ThemeBlock, TokensBlock};
use crate::atomize::{AtomizedComponent, AtomizedDocument};
use crate::kept::KeptRule;
use crate::lower::{ClassEmissionMode, ResolvedComponent, ResolvedOption};
use std::collections::{BTreeMap, HashMap};

/// A file's production CSS apart from its atoms (see [`crate::prod`]): keyframes, tokens and
/// theme blocks (unlayered: they set custom properties on `:root` and never compete with a
/// component's rules), its rules by layer (see [`crate::layers`]), and its `!important`
/// declarations, unlayered.
#[derive(Default)]
pub struct FileCss {
    pub head: String,
    pub layered: std::collections::BTreeMap<crate::layers::LayerKey, String>,
    pub important: String,
}

/// What the chain plan asks of a file's rules that aren't atoms: those [`file_css`] writes in
/// layers.
pub fn kept_rules(atomized: &AtomizedDocument, css_rules: &[CssRule<'_>], media: &[MediaBlock<'_>]) -> Vec<KeptRule> {
    let top = css_rules.iter().filter(|r| !r.selector.trim_start().starts_with('@')).filter_map(|r| {
        let selector = r.selector.trim();
        let props = r.properties.iter().filter(|p| !p.important).map(|p| p.key.to_string()).collect();
        KeptRule::new(crate::layers::LayerKey::top_level(selector), selector, props)
    });
    let nested = atomized.nested_css_rules.iter().filter_map(|r| {
        let props = r.properties.iter().filter(|(_, _, important)| !important).map(|(k, ..)| k.clone()).collect();
        KeptRule::new(r.layer, &r.css_selector, props)
    });
    top.chain(nested).chain(media.iter().flat_map(|m| KeptRule::of_body(&m.body))).collect()
}

/// The parts of one file's production CSS that aren't atoms.
pub fn file_css(
    atomized: &AtomizedDocument,
    css_rules: &[CssRule<'_>],
    keyframes: &[KeyframesBlock<'_>],
    media: &[MediaBlock<'_>],
    tokens: &[TokensBlock<'_>],
    constants: &[ConstantsBlock<'_>],
    themes: &[ThemeBlock<'_>],
) -> FileCss {
    use crate::layers::LayerKey;

    let mut f = FileCss::default();
    let (layered, important) = (&mut f.layered, &mut f.important);
    let mut rule = |key: LayerKey, at: &[String], selector: &str, props: &[(String, String, bool)]| {
        let (imp, normal): (Vec<_>, Vec<_>) = props.iter().partition(|p| p.2);
        // The layer's entry only for a rule with declarations: an empty entry is written as an
        // empty `@layer …{}` block, and its name listed in the order.
        let normal = (!normal.is_empty()).then(|| (normal, layered.entry(key).or_default()));
        for (decls, out) in normal.into_iter().chain([(imp, &mut *important)]) {
            if decls.is_empty() {
                continue;
            }
            let mut body = format!("{selector} {{\n");
            for (k, v, i) in decls {
                body.push_str(&format!("  {}: {}{};\n", k, v, if *i { " !important" } else { "" }));
            }
            body.push_str("}\n");
            out.push_str(&wrap_at(at, &body));
        }
    };

    for r in css_rules {
        // An `@property` statement's type, as the block's `syntax` descriptor, and the defaults of
        // the descriptors it leaves out ([`CssRule::missing_descriptors`]), first.
        let syntax = r.syntax_descriptor().map(|value| ("syntax".to_string(), value, false));
        let props: Vec<_> = syntax
            .into_iter()
            .chain(r.missing_descriptors().into_iter().map(|(k, v)| (k.to_string(), v.to_string(), false)))
            .chain(r.properties.iter().map(|p| (p.key.to_string(), p.value.to_string(), p.important)))
            .collect();
        rule(LayerKey::top_level(r.selector.trim()), &[], r.selector.trim(), &props);
    }
    for r in &atomized.nested_css_rules {
        rule(r.layer, &r.at, &r.css_selector, &r.properties);
    }
    // A top-level at-rule block's rules, each in the layer its own selector gives it.
    for mb in media {
        for (selector, text) in crate::layers::split_rules(&mb.body) {
            layered
                .entry(LayerKey::top_level(&selector))
                .or_default()
                .push_str(&format!("{} {} {{\n{}\n}}\n", mb.keyword, mb.condition.trim(), text));
        }
    }

    let head = &mut f.head;
    for kf in keyframes {
        head.push_str(&format!("@keyframes {} {}\n", kf.name, kf.body));
    }
    // @constants and @constants[axis] both emit always-on `:root` vars;
    // the axis on a constants block is a routing label only, not a selector.
    let props = |head: &mut String, props: &[crate::ast::Property<'_>]| {
        for prop in props {
            let imp = if prop.important { " !important" } else { "" };
            head.push_str(&format!("  {}: {}{};\n", prop.key, prop.value, imp));
        }
        head.push_str("}\n");
    };
    for tb in tokens {
        head.push_str(":root {\n");
        props(head, &tb.properties);
    }
    for cb in constants {
        head.push_str(":root {\n");
        props(head, &cb.properties);
    }
    for theme in themes {
        head.push_str(&format!(":root[data-theme-{}=\"{}\"] {{\n", theme.axis, theme.variant));
        props(head, &theme.properties);
    }
    f
}

/// An atom's rule: in its at-rules, without its layer.
pub fn atom_css(name: &str, util: &crate::atomize::UtilityClass) -> String {
    let sel = util.selector.as_deref().map(|s| s.strip_prefix('&').unwrap_or(s)).unwrap_or("");
    wrap_at(&util.at, &format!(".{}{}{} {{ {}: {}; }}", name, sel, util.guard, util.key, util.value))
}

/// A chain atom's rule (see [`crate::chains`]): in its at-rules, without its layer.
pub fn chain_atom_css(name: &str, atom: &crate::chains::PlanAtom) -> String {
    let d = &atom.decl;
    wrap_at(&d.at, &format!(".{}{} {{ {}: {}; }}", name, d.rest, d.key, d.value))
}

/// The production stylesheet of one file built alone: its `@layer` order statement, then
/// what [`file_css`] gives, its atoms each in its layer, and the `!important` declarations,
/// unlayered.
pub fn emit_utilities_css(
    atomized: &AtomizedDocument,
    css_rules: &[CssRule<'_>],
    keyframes: &[KeyframesBlock<'_>],
    media: &[MediaBlock<'_>],
    tokens: &[TokensBlock<'_>],
    constants: &[ConstantsBlock<'_>],
    themes: &[ThemeBlock<'_>],
) -> String {
    let FileCss { head, mut layered, important } =
        file_css(atomized, css_rules, keyframes, media, tokens, constants, themes);
    for util in atomized.utilities.values() {
        layered.entry(util.layer).or_default().push_str(&atom_css(&util.name, util));
    }

    let mut out = crate::layers::statement_with_atoms(layered.keys(), atomized.chain_atoms.values().map(|a| a.layer));
    out.push_str(&head);
    for (key, body) in &layered {
        out.push_str(&format!("@layer {} {{\n{}}}\n", key.name(), body));
    }
    // The chain plan's atoms, each in its layer (see `crate::chains`).
    let mut by_layer: BTreeMap<crate::layers::AtomLayer, String> = BTreeMap::new();
    for (name, atom) in &atomized.chain_atoms {
        by_layer.entry(atom.layer).or_default().push_str(&chain_atom_css(name, atom));
    }
    for (layer, body) in &by_layer {
        out.push_str(&format!("@layer {} {{\n{body}}}\n", layer.name()));
    }
    out.push_str(&important);
    out
}

/// A rule inside its at-rules, outermost first: `@media a {\n@supports b {\nrule}\n}\n`.
pub(crate) fn wrap_at(at: &[String], rule: &str) -> String {
    let mut out = String::new();
    for a in at {
        out.push_str(a);
        out.push_str(" {\n");
    }
    out.push_str(rule);
    for _ in at {
        out.push_str("}\n");
    }
    out
}

/// The `@ccss-lang/runtime` import (`createResolver`, `ClassValue`, `CCSSDef`) is only
/// needed when at least one component is emitted as a resolver function. A file of
/// purely static classes emits no function and must not pull in an unused import.
fn any_variant<F: Fn(usize) -> ClassEmissionMode>(count: usize, mode_at: F) -> bool {
    (0..count).any(|i| mode_at(i) == ClassEmissionMode::Variant)
}

fn atomized_needs_runtime(components: &[AtomizedComponent]) -> bool {
    any_variant(components.len(), |i| components[i].emission_mode())
}

fn resolved_needs_runtime(components: &[ResolvedComponent<'_>]) -> bool {
    any_variant(components.len(), |i| components[i].emission_mode())
}

fn to_pascal_case(s: &str) -> String {
    s.split('-')
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                None => String::new(),
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
            }
        })
        .collect()
}

/// A variant or option name as an object key: bare when it's a JavaScript
/// identifier, quoted otherwise (`"layer-2"`). Names are ccss idents, so they
/// hold no quote or backslash to escape.
fn ts_key(name: &str) -> String {
    let ident = name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
    if ident { name.to_string() } else { format!("\"{name}\"") }
}

/// The name a component's module exports it by: `buttonStyles` for `.button`.
pub fn export_name(name: &str) -> String {
    format!("{}Styles", to_camel_case(name))
}

fn to_camel_case(s: &str) -> String {
    s.split('-')
        .enumerate()
        .map(|(i, part)| {
            if i == 0 {
                part.to_string()
            } else {
                let mut chars = part.chars();
                match chars.next() {
                    None => String::new(),
                    Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                }
            }
        })
        .collect()
}

/// A variant is boolean when every key is "true" or "false",
/// allowing the resolver to accept plain `boolean` at call sites.
fn is_boolean_variant(options: &indexmap::IndexMap<String, Vec<String>>) -> bool {
    !options.is_empty() && options.keys().all(|k| k == "true" || k == "false")
}

fn emit_component_body(component: &AtomizedComponent, out: &mut String) {
    let name = crate::lower::base_name(&component.selector);
    let ident = to_camel_case(name);
    let pascal = to_pascal_case(name);
    let props_type = format!("{pascal}StylesProps");

    // Static class: the full class string is known at build time, so it's a
    // plain string constant — no def object, no props type, no resolver call.
    if component.emission_mode() == ClassEmissionMode::Static {
        let class_str = component.base_classes.join(" ");
        out.push_str(&format!("export const {ident}Styles = \"{class_str}\";\n"));
        return;
    }

    out.push_str(&format!("export const _{ident} = {{\n"));

    if !component.base_classes.is_empty() {
        let base = component.base_classes.join(" ");
        out.push_str(&format!("  base: \"{base}\",\n"));
    }

    if !component.variants.is_empty() {
        out.push_str("  variants: {\n");
        for (vname, options) in &component.variants {
            let vname = ts_key(vname);
            out.push_str(&format!("    {vname}: {{\n"));
            for (oname, classes) in options {
                let oname = ts_key(oname);
                let cls = classes.join(" ");
                out.push_str(&format!("      {oname}: \"{cls}\",\n"));
            }
            out.push_str("    },\n");
        }
        out.push_str("  },\n");
    }

    if !component.compound_variants.is_empty() {
        out.push_str("  compound: [\n");
        for cv in &component.compound_variants {
            let add = cv.class_refs.join(" ");
            let when_parts: Vec<String> = cv
                .selectors
                .iter()
                .map(|s| format!("{}: \"{}\"", ts_key(&s.variant_name), s.option_name))
                .collect();
            let when = when_parts.join(", ");
            out.push_str(&format!("    {{ when: {{ {when} }}, add: \"{add}\" }},\n"));
        }
        out.push_str("  ],\n");
    }

    // One chain per property (see `crate::chains`): per list, the resolver adds the classes
    // of the last entry whose slot is on (0 the base, then each option, then each compound).
    if !component.chain.is_empty() {
        out.push_str("  chain: [\n");
        for list in &component.chain {
            let items: Vec<String> = list.iter().map(|(slot, cls)| format!("{slot}, \"{cls}\"")).collect();
            out.push_str(&format!("    [{}],\n", items.join(", ")));
        }
        out.push_str("  ],\n");
    }

    out.push_str("};\n\n");

    if component.variants.is_empty() {
        out.push_str(&format!("export type {props_type} = Record<never, never>;\n\n"));
    } else {
        out.push_str(&format!("export type {props_type} = {{\n"));
        for (vname, options) in &component.variants {
            let vname = ts_key(vname);
            if is_boolean_variant(options) {
                out.push_str(&format!("  {vname}?: boolean;\n"));
            } else {
                let keys: Vec<String> = options.keys().map(|k| format!("\"{k}\"")).collect();
                out.push_str(&format!("  {vname}?: {};\n", keys.join(" | ")));
            }
        }
        out.push_str("};\n\n");
    }

    out.push_str(&format!("export const {ident}Styles = (props?: {props_type}, ...extras: ClassValue[]) => createResolver(_{ident})(props, ...extras);\n"));
}

pub fn emit_component_ts(component: &AtomizedComponent) -> String {
    let mut out = String::new();
    out.push_str("// --- generated by ccss - do not edit ---\n");
    if component.emission_mode() == ClassEmissionMode::Variant {
        out.push_str(
            "import { createResolver, type ClassValue } from \"@ccss-lang/runtime\";\n\n",
        );
    }
    emit_component_body(component, &mut out);
    out
}

/// Emit a single combined TypeScript module for all components in a .ccss file.
/// This is what the vite plugin reads when a .ccss file is imported — all component
/// resolvers are available as named exports from a single import.
pub fn emit_file_ts(components: &[AtomizedComponent]) -> String {
    emit_file_ts_with_imports(components, &[])
}

/// Same as [`emit_file_ts`] but prepends one bare side-effect import per
/// `@import` declaration, ahead of the runtime import. The paths are written
/// verbatim — the importing path is whatever the user wrote in source — so
/// Vite's `resolveId` hook (which resolves `.ccss` relative to its
/// importer) finds them without further plumbing.
pub fn emit_file_ts_with_imports(components: &[AtomizedComponent], imports: &[String]) -> String {
    let mut out = String::new();
    out.push_str("// --- generated by ccss - do not edit ---\n");
    for path in imports {
        out.push_str(&format!("import \"{}\";\n", escape_double_quotes(path)));
    }
    if atomized_needs_runtime(components) {
        out.push_str(
            "import { createResolver, type ClassValue } from \"@ccss-lang/runtime\";\n",
        );
    }
    out.push('\n');
    for component in components {
        emit_component_body(component, &mut out);
        out.push('\n');
    }
    out
}

/// `s` with `\` and `"` escaped, as a JS double-quoted string literal needs them.
fn escape_double_quotes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(c),
        }
    }
    out
}

fn emit_component_dts_body(component: &AtomizedComponent, out: &mut String) {
    let name = crate::lower::base_name(&component.selector);
    let ident = to_camel_case(name);
    let pascal = to_pascal_case(name);
    let props_type = format!("{pascal}StylesProps");

    // Static class: a string constant. No def object, no props type — IntelliSense
    // shows `xStyles: string` and rejects call expressions.
    if component.emission_mode() == ClassEmissionMode::Static {
        out.push_str(&format!("export declare const {ident}Styles: string;\n"));
        return;
    }

    out.push_str(&format!("export declare const _{ident}: CCSSDef;\n\n"));

    if component.variants.is_empty() {
        out.push_str(&format!("export type {props_type} = Record<never, never>;\n\n"));
    } else {
        out.push_str(&format!("export type {props_type} = {{\n"));
        for (vname, options) in &component.variants {
            let vname = ts_key(vname);
            if is_boolean_variant(options) {
                out.push_str(&format!("  {vname}?: boolean;\n"));
            } else {
                let keys: Vec<String> = options.keys().map(|k| format!("\"{k}\"")).collect();
                out.push_str(&format!("  {vname}?: {};\n", keys.join(" | ")));
            }
        }
        out.push_str("};\n\n");
    }

    out.push_str(&format!(
        "export declare const {ident}Styles: (props?: {props_type}, ...extras: ClassValue[]) => string;\n"
    ));
}

/// Emit a `.d.ts` declaration file for all components in a `.ccss` file.
/// Written to `<stem>.d.ts` beside the generated `.ts`; the vite plugin copies it into its `types/`
/// mirror of the sources as `<stem>.ccss.d.ts`, for TypeScript's allowArbitraryExtensions lookup.
pub fn emit_file_dts(components: &[AtomizedComponent]) -> String {
    let mut out = String::new();
    out.push_str("// --- generated by ccss - do not edit ---\n");
    if atomized_needs_runtime(components) {
        out.push_str("import type { CCSSDef, ClassValue } from \"@ccss-lang/runtime\";\n");
    }
    out.push('\n');
    for component in components {
        emit_component_dts_body(component, &mut out);
        out.push('\n');
    }
    out
}

// ── Dev-mode emitters ─────────────────────────────────────────────────────────
//
// These operate directly on `ResolvedComponent` (the IR produced by lower.rs)
// and emit **stable class names** — names derived from component and variant
// names only, never from property values.
//
// Consequence: changing `margin: 4px` → `8px` never changes the TS output,
// so the vite plugin can do a CSS-only HMR swap without a page reload.

/// Returns true when every option key in a variant is "true" or "false",
/// meaning the TypeScript prop type can be `boolean` instead of a union.
fn is_boolean_variant_resolved(options: &indexmap::IndexMap<&str, ResolvedOption<'_>>) -> bool {
    !options.is_empty() && options.keys().all(|k| *k == "true" || *k == "false")
}

/// Cross-file dev registry: imported component `scoped_name` → the chain of
/// monoclass names it contributes when composed. The dev-mode analogue of the
/// prod [`crate::module_loader::ImportRegistry`] (which stores atom hashes); built
/// transitively by the module loader and consulted for non-local compose tokens.
pub type DevRegistry = indexmap::IndexMap<std::sync::Arc<str>, std::sync::Arc<[String]>>;

/// Resolve one dev compose token, appending its expansion to `out`:
///   * a **local** component → its transitive dev chain (recurse);
///   * an **imported** component (in `dev_imports`) → its stored dev chain;
///   * anything else → the literal token (a leaf utility / external class).
fn resolve_dev_token(
    token: &str,
    out: &mut Vec<String>,
    components: &[ResolvedComponent<'_>],
    index: &HashMap<&str, usize>,
    dev_imports: &DevRegistry,
    memo: &mut HashMap<usize, Vec<String>>,
    stack: &mut Vec<usize>,
) {
    if let Some(&j) = index.get(token) {
        let v = resolve_dev(j, components, index, dev_imports, memo, stack);
        out.extend(v);
    } else if let Some(chain) = dev_imports.get(token) {
        out.extend(chain.iter().cloned());
    } else {
        out.push(token.to_string());
    }
}

/// Dev-mode counterpart of the prod compose resolver: expand component `i` to
/// the transitive list of monoclass names it contributes when composed —
/// `[composed (recursively expanded)...] [own name]`. The name is there though the component has no
/// rule of its own: another's can name it, in any file (`.card { .title { … } }`).
///
/// Spans both scopes (local component index ∪ `dev_imports`). Cycles are broken
/// by returning empty for a revisited node.
fn resolve_dev(
    i: usize,
    components: &[ResolvedComponent<'_>],
    index: &HashMap<&str, usize>,
    dev_imports: &DevRegistry,
    memo: &mut HashMap<usize, Vec<String>>,
    stack: &mut Vec<usize>,
) -> Vec<String> {
    if let Some(v) = memo.get(&i) {
        return v.clone();
    }
    if stack.contains(&i) {
        return Vec::new();
    }
    stack.push(i);
    let c = &components[i];
    let mut out = Vec::new();
    for tok in &c.base_composed {
        resolve_dev_token(tok, &mut out, components, index, dev_imports, memo, stack);
    }
    out.push(c.scoped_name.clone());
    stack.pop();
    memo.insert(i, out.clone());
    out
}

/// Expand a list of dev compose tokens (transitively over local components and
/// the dev import registry), used as the prefix of a base or variant-option
/// class string.
pub(crate) fn expand_dev_tokens(
    tokens: &[String],
    components: &[ResolvedComponent<'_>],
    index: &HashMap<&str, usize>,
    dev_imports: &DevRegistry,
    memo: &mut HashMap<usize, Vec<String>>,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = Vec::new();
    for tok in tokens {
        resolve_dev_token(tok, &mut out, components, index, dev_imports, memo, &mut stack);
    }
    out
}

/// Compute each component's dev monoclass chain (the names it contributes when
/// composed), for building a cross-file [`DevRegistry`]. Mirrors the prod
/// registry built by the module loader, but with scoped-name leaves.
pub fn dev_resolve_all(
    components: &[ResolvedComponent<'_>],
    dev_imports: &DevRegistry,
) -> Vec<(String, Vec<String>)> {
    let index = build_dev_index(components);
    let mut memo: HashMap<usize, Vec<String>> = HashMap::new();
    let mut out = Vec::with_capacity(components.len());
    for i in 0..components.len() {
        let mut stack = Vec::new();
        let chain = resolve_dev(i, components, &index, dev_imports, &mut memo, &mut stack);
        out.push((components[i].scoped_name.clone(), chain));
    }
    out
}

/// The classes a component's class lists hold in dev: those it composes, all the way down, then its
/// own. Production's lists hold atoms in place of them, and those of them a rule names
/// ([`crate::atomize::anchor_named`]).
pub struct ListNames {
    pub base: Vec<String>,
    /// By variant, then by option, in the order written.
    pub options: Vec<Vec<Vec<String>>>,
    /// Each compound's own class.
    pub compounds: Vec<String>,
}

/// [`ListNames`] of each of `components`.
pub fn list_names(components: &[ResolvedComponent<'_>], dev_imports: &DevRegistry) -> Vec<ListNames> {
    let index = build_dev_index(components);
    let mut memo: HashMap<usize, Vec<String>> = HashMap::new();
    let mut lists = Vec::with_capacity(components.len());
    for c in components {
        let mut list = |composed: &[String], own: &str| {
            let mut names = expand_dev_tokens(composed, components, &index, dev_imports, &mut memo);
            names.push(own.to_string());
            names
        };
        lists.push(ListNames {
            base: list(&c.base_composed, &c.scoped_name),
            options: c
                .variants
                .values()
                .map(|options| options.values().map(|o| list(&o.composed, &o.scoped_class)).collect())
                .collect(),
            compounds: c.compound_variants.iter().map(|x| x.scoped_class.clone()).collect(),
        });
    }
    lists
}

pub(crate) fn build_dev_index<'c>(components: &'c [ResolvedComponent<'_>]) -> HashMap<&'c str, usize> {
    components
        .iter()
        .enumerate()
        .map(|(i, c)| (c.scoped_name.as_str(), i))
        .collect()
}

fn emit_dev_component_body(component: &ResolvedComponent<'_>, names: &ListNames, out: &mut String) {
    let name = crate::lower::base_name(component.selector);
    let ident = to_camel_case(name);
    let pascal = to_pascal_case(name);
    let props_type = format!("{pascal}StylesProps");

    let base_str = names.base.join(" ");

    // Static class: emit a string constant. Stable across value edits because it
    // is derived from the scoped name only — never from property values.
    if component.emission_mode() == ClassEmissionMode::Static {
        out.push_str(&format!("export const {ident}Styles = \"{base_str}\";\n"));
        return;
    }

    out.push_str(&format!("export const _{ident} = {{\n"));

    out.push_str(&format!("  base: \"{base_str}\",\n"));

    if !component.variants.is_empty() {
        out.push_str("  variants: {\n");
        for ((vname, options), lists) in component.variants.iter().zip(&names.options) {
            let vname = ts_key(vname);
            out.push_str(&format!("    {vname}: {{\n"));
            for (oname, list) in options.keys().zip(lists) {
                let oname = ts_key(oname);
                out.push_str(&format!("      {oname}: \"{}\",\n", list.join(" ")));
            }
            out.push_str("    },\n");
        }
        out.push_str("  },\n");
    }

    if !component.compound_variants.is_empty() {
        out.push_str("  compound: [\n");
        for cv in &component.compound_variants {
            let when_parts: Vec<String> = cv
                .selectors
                .iter()
                .map(|s| format!("{}: \"{}\"", ts_key(s.variant_name), s.option_name))
                .collect();
            let when = when_parts.join(", ");
            out.push_str(&format!("    {{ when: {{ {when} }}, add: \"{}\" }},\n", cv.scoped_class));
        }
        out.push_str("  ],\n");
    }

    out.push_str("};\n\n");

    if component.variants.is_empty() {
        out.push_str(&format!("export type {props_type} = Record<never, never>;\n\n"));
    } else {
        out.push_str(&format!("export type {props_type} = {{\n"));
        for (vname, options) in &component.variants {
            let vname = ts_key(vname);
            if is_boolean_variant_resolved(options) {
                out.push_str(&format!("  {vname}?: boolean;\n"));
            } else {
                let keys: Vec<String> = options.keys().map(|k| format!("\"{k}\"")).collect();
                out.push_str(&format!("  {vname}?: {};\n", keys.join(" | ")));
            }
        }
        out.push_str("};\n\n");
    }

    out.push_str(&format!(
        "export const {ident}Styles = (props?: {props_type}, ...extras: ClassValue[]) => createResolver(_{ident})(props, ...extras);\n"
    ));
}

/// Emit a combined TypeScript module for all components in dev mode.
///
/// Class name strings use stable identifiers (`scoped_name`, `scoped_class`)
/// derived from component/variant names.  The exported API — function names,
/// prop types — is identical to the prod output so consumers are unaffected.
pub fn emit_dev_file_ts(components: &[ResolvedComponent<'_>]) -> String {
    emit_dev_file_ts_with_imports(components, &[], &DevRegistry::default())
}

/// Dev-mode counterpart of [`emit_file_ts_with_imports`]. Side-effect imports
/// are needed in dev too so the imported file's monoclass CSS (`.material-base
/// { ... }`) actually loads in the browser.
pub fn emit_dev_file_ts_with_imports(
    components: &[ResolvedComponent<'_>],
    imports: &[String],
    dev_imports: &DevRegistry,
) -> String {
    let mut out = String::new();
    out.push_str("// --- generated by ccss - do not edit ---\n");
    for path in imports {
        out.push_str(&format!("import \"{}\";\n", escape_double_quotes(path)));
    }
    if resolved_needs_runtime(components) {
        out.push_str(
            "import { createResolver, type ClassValue } from \"@ccss-lang/runtime\";\n",
        );
    }
    out.push('\n');
    for (component, names) in components.iter().zip(list_names(components, dev_imports)) {
        emit_dev_component_body(component, &names, &mut out);
        out.push('\n');
    }
    out
}

fn emit_dev_component_dts_body(component: &ResolvedComponent<'_>, out: &mut String) {
    let name = crate::lower::base_name(component.selector);
    let ident = to_camel_case(name);
    let pascal = to_pascal_case(name);
    let props_type = format!("{pascal}StylesProps");

    if component.emission_mode() == ClassEmissionMode::Static {
        out.push_str(&format!("export declare const {ident}Styles: string;\n"));
        return;
    }

    out.push_str(&format!("export declare const _{ident}: CCSSDef;\n\n"));

    if component.variants.is_empty() {
        out.push_str(&format!("export type {props_type} = Record<never, never>;\n\n"));
    } else {
        out.push_str(&format!("export type {props_type} = {{\n"));
        for (vname, options) in &component.variants {
            let vname = ts_key(vname);
            if is_boolean_variant_resolved(options) {
                out.push_str(&format!("  {vname}?: boolean;\n"));
            } else {
                let keys: Vec<String> = options.keys().map(|k| format!("\"{k}\"")).collect();
                out.push_str(&format!("  {vname}?: {};\n", keys.join(" | ")));
            }
        }
        out.push_str("};\n\n");
    }

    out.push_str(&format!(
        "export declare const {ident}Styles: (props?: {props_type}, ...extras: ClassValue[]) => string;\n"
    ));
}

/// Emit a `.d.ts` declaration for all components in dev mode.
///
/// The type content is identical to the prod `.d.ts` — types depend only on
/// variant/option names, not on CSS values.
pub fn emit_dev_file_dts(components: &[ResolvedComponent<'_>]) -> String {
    let mut out = String::new();
    out.push_str("// --- generated by ccss - do not edit ---\n");
    if resolved_needs_runtime(components) {
        out.push_str("import type { CCSSDef, ClassValue } from \"@ccss-lang/runtime\";\n");
    }
    out.push('\n');
    for component in components {
        emit_dev_component_dts_body(component, &mut out);
        out.push('\n');
    }
    out
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::atomize::{AtomizedCompound, AtomizedDocument, CompoundSelector, UtilityClass};
    use crate::layers::{LayerKey, Role};
    use indexmap::IndexMap;

    fn make_utilities() -> IndexMap<String, UtilityClass> {
        let mut m = IndexMap::new();
        m.insert(
            "u-abc123".to_string(),
            UtilityClass {
                name: "u-abc123".to_string(),
                key: "color".to_string(),
                value: "purple".to_string(),
                selector: None,
                guard: String::new(),
                at: vec![],
                layer: LayerKey::component(".badge", 0, Role::Own, 0),
            },
        );
        m
    }

    fn flat_component() -> AtomizedComponent {
        AtomizedComponent {
            selector: ".badge".to_string(),
            scoped_name: "badge".to_string(),
            base_classes: vec!["u-abc123".to_string(), "u-def456".to_string()],
            variants: IndexMap::new(),
            compound_variants: vec![],
            emission_mode: ClassEmissionMode::Static,
            rank: 0,
            chain: Vec::new(),
        }
    }

    fn variant_component() -> AtomizedComponent {
        let mut style = IndexMap::new();
        style.insert("primary".to_string(), vec!["u-aB3x9z".to_string()]);
        style.insert(
            "secondary".to_string(),
            vec!["u-aB3x9z".to_string(), "u-cD4y8w".to_string()],
        );
        let mut variants = IndexMap::new();
        variants.insert("style".to_string(), style);

        AtomizedComponent {
            selector: ".button".to_string(),
            scoped_name: "button".to_string(),
            base_classes: vec!["u-base12".to_string()],
            variants,
            compound_variants: vec![AtomizedCompound {
                selectors: vec![CompoundSelector {
                    variant_name: "style".to_string(),
                    option_name: "primary".to_string(),
                }],
                class_refs: vec!["u-comp56".to_string()],
            }],
            emission_mode: ClassEmissionMode::Variant,
            rank: 0,
            chain: Vec::new(),
        }
    }

    #[test]
    fn test_emit_utilities_css_contains_rule() {
        let atomized = AtomizedDocument {
            utilities: make_utilities(),
            components: vec![],
            nested_css_rules: vec![],
            chain_atoms: IndexMap::new(),
            left_out: Default::default(),
        };
        let css = emit_utilities_css(&atomized, &[], &[], &[], &[], &[], &[]);
        assert!(css.contains(".u-abc123 { color: purple; }"));
    }

    #[test]
    fn test_emit_utilities_css_atom_under_at_rule() {
        let mut utilities = IndexMap::new();
        let layer = LayerKey::component(".nav-link", 0, Role::Own, 1).for_property("max-width");
        utilities.insert(
            "u-mq1".to_string(),
            UtilityClass {
                name: "u-mq1".to_string(),
                key: "max-width".to_string(),
                value: "100px".to_string(),
                selector: None,
                guard: String::new(),
                at: vec!["@media (min-width: 769px)".to_string()],
                layer,
            },
        );
        let atomized = AtomizedDocument { utilities, components: vec![], nested_css_rules: vec![], chain_atoms: IndexMap::new(), left_out: Default::default() };
        let css = emit_utilities_css(&atomized, &[], &[], &[], &[], &[], &[]);
        assert!(
            css.contains(&format!("@layer {} {{\n@media (min-width: 769px) {{\n.u-mq1 {{ max-width: 100px; }}}}\n}}", layer.name())),
            "the atom must sit in its at-rule, in its layer: {css}"
        );
    }

    #[test]
    fn test_emit_utilities_css_conditional_selector() {
        let mut utilities = IndexMap::new();
        utilities.insert(
            "u-hover1".to_string(),
            UtilityClass {
                name: "u-hover1".to_string(),
                key: "filter".to_string(),
                value: "brightness(1.04)".to_string(),
                selector: Some("&:hover".to_string()),
                guard: String::new(),
                at: vec![],
                layer: LayerKey::component(".a:hover", 0, Role::Own, 1),
            },
        );
        let atomized = AtomizedDocument { utilities, components: vec![], nested_css_rules: vec![], chain_atoms: IndexMap::new(), left_out: Default::default() };
        let css = emit_utilities_css(&atomized, &[], &[], &[], &[], &[], &[]);
        assert!(css.contains(".u-hover1:hover { filter: brightness(1.04); }"), "conditional utility must include selector suffix: {css}");
    }

    #[test]
    fn test_emit_utilities_css_with_keyframes() {
        let atomized = AtomizedDocument { utilities: make_utilities(), components: vec![], nested_css_rules: vec![], chain_atoms: IndexMap::new(), left_out: Default::default() };
        let kf = KeyframesBlock { name: "shake", body: "{ from { transform: translateX(0); } to { transform: translateX(4px); } }".into() };
        let css = emit_utilities_css(&atomized, &[], &[kf], &[], &[], &[], &[]);
        assert!(css.contains("@keyframes shake {"), "missing keyframes rule");
        assert!(css.contains("translateX"), "missing keyframes body");
        assert!(css.contains(".u-abc123 { color: purple; }"), "utility classes must follow keyframes");
        // keyframes must come before utility classes
        assert!(css.find("@keyframes").unwrap() < css.find(".u-abc123").unwrap());
    }

    #[test]
    fn test_emit_utilities_css_tokens_block() {
        use crate::ast::{Property, Span, TokensBlock};
        const Z: Span = Span { start: 0, end: 0 };
        let tokens = vec![TokensBlock {
            properties: vec![
                Property { key: "--space-sm", value: "0.5rem", important: false, span: Z },
                Property { key: "--radius-md", value: "8px", important: false, span: Z },
            ],
        }];
        let atomized = AtomizedDocument { utilities: IndexMap::new(), components: vec![], nested_css_rules: vec![], chain_atoms: IndexMap::new(), left_out: Default::default() };
        let css = emit_utilities_css(&atomized, &[], &[], &[], &tokens, &[], &[]);
        assert!(css.contains(":root {"), "missing :root block");
        assert!(css.contains("--space-sm: 0.5rem;"), "missing space token");
        assert!(css.contains("--radius-md: 8px;"), "missing radius token");
    }

    #[test]
    fn test_emit_utilities_css_constants_block() {
        use crate::ast::{ConstantsBlock, Property, Span};
        const Z: Span = Span { start: 0, end: 0 };
        let constants = vec![ConstantsBlock {
            axis: "spacing",
            properties: vec![Property { key: "--card-margin", value: "8px", important: false, span: Z }],
            span: Z,
        }];
        let atomized = AtomizedDocument { utilities: IndexMap::new(), components: vec![], nested_css_rules: vec![], chain_atoms: IndexMap::new(), left_out: Default::default() };
        let css = emit_utilities_css(&atomized, &[], &[], &[], &[], &constants, &[]);
        // Axis-scoped constants emit a plain :root block, not a data-theme selector.
        assert!(css.contains(":root {"), "missing :root block:\n{css}");
        assert!(css.contains("--card-margin: 8px;"), "missing constant var:\n{css}");
        assert!(!css.contains("data-theme"), "constants must not emit a data-theme selector:\n{css}");
    }

    #[test]
    fn test_emit_flat_component_ts() {
        // A component with no variants is a *static* class: emit a string constant,
        // not a resolver function.
        let ts = emit_component_ts(&flat_component());
        assert!(
            ts.contains("export const badgeStyles = \"u-abc123 u-def456\";"),
            "static class must export a plain string constant: {ts}"
        );
        // No resolver machinery for a static class.
        assert!(!ts.contains("createResolver"), "static class must not call createResolver");
        assert!(
            !ts.contains("@ccss-lang/runtime"),
            "static-only module must not import the runtime"
        );
        assert!(!ts.contains("export const _badge"), "static class must not emit a def object");
        assert!(!ts.contains("BadgeStylesProps"), "static class must not emit a props type");
        assert!(!ts.contains("=>"), "static class must not be a function");
    }

    #[test]
    fn test_emit_variant_component_ts_structure() {
        let ts = emit_component_ts(&variant_component());
        assert!(
            ts.contains(
                "import { createResolver, type ClassValue } from \"@ccss-lang/runtime\""
            ),
            "missing import"
        );
        assert!(ts.contains("export const _button"), "missing exported data object");
        assert!(ts.contains("export type ButtonStylesProps"), "missing exported props type");
        assert!(
            ts.contains("(props?: ButtonStylesProps, ...extras: ClassValue[]) => createResolver(_button)(props, ...extras)"),
            "missing lazy resolver"
        );
        assert!(ts.contains("compound"), "missing compound array");
        assert!(!ts.contains("export function"), "should not have inline resolver function");
        assert!(!ts.contains("type VariantProps"), "should not use old VariantProps name");
    }

    // ── dev-mode emitter tests ────────────────────────────────────────────────

    fn dev_component<'a>() -> crate::lower::ResolvedComponent<'a> {
        use crate::ast::{PseudoSelectorBlock, Span};
        use crate::lower::{ResolvedCompound, ResolvedOption};
        const Z: Span = Span { start: 0, end: 0 };
        fn prop<'a>(k: &'a str, v: &'a str) -> crate::ast::Property<'a> {
            crate::ast::Property { key: k, value: v, important: false, span: Z }
        }

        let mut style_opts: indexmap::IndexMap<&'a str, ResolvedOption<'a>> = indexmap::IndexMap::new();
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
            properties: vec![prop("color", "white")],
            conditional_blocks: vec![PseudoSelectorBlock {
                selector: "&:hover",
                properties: vec![prop("opacity", "0.9")],
                inject_blocks: vec![],
                compose_blocks: vec![],
                nested_records: vec![],
                span: Z,
            }],
            nested_css_rules: vec![],
            media_queries: vec![],
            span: Z,
        });
        let mut variants = indexmap::IndexMap::new();
        variants.insert("style", style_opts);

        crate::lower::ResolvedComponent {
            selector: ".button",
            scoped_name: "button".to_string(),
            base_properties: vec![prop("border", "1px solid #000")],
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
                properties: vec![prop("font-weight", "bold")],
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
    fn test_emit_dev_ts_uses_stable_class_names() {
        let ts = emit_dev_file_ts(&[dev_component()]);
        // Base uses scoped_name
        assert!(ts.contains("base: \"button\""), "dev TS must use scoped_name as base");
        // Variants use scoped_class
        assert!(ts.contains("\"button--style-primary\""), "dev TS must use scoped_class for variants");
        assert!(ts.contains("\"button--style-secondary\""));
        // Compound uses scoped_class
        assert!(ts.contains("\"button--style-primary--intent-action\""));
        // No hashed utility names
        assert!(!ts.contains("u-"), "dev TS must not contain hashed utility class names");
    }

    #[test]
    fn test_emit_dev_ts_stable_on_value_change() {
        use crate::ast::Span;
        use crate::lower::ResolvedComponent;
        const Z: Span = Span { start: 0, end: 0 };
        fn prop<'a>(k: &'a str, v: &'a str) -> crate::ast::Property<'a> {
            crate::ast::Property { key: k, value: v, important: false, span: Z }
        }

        // Same structure, different margin value
        let make = |margin: &'static str| ResolvedComponent {
            selector: ".card",
            scoped_name: "card".to_string(),
            base_properties: vec![prop("margin", margin)],
            pseudo_blocks: vec![],
            media_queries: vec![],
            variants: indexmap::IndexMap::new(),
            compound_variants: vec![],
            nested_css_rules: vec![],
            base_composed: vec![],
            compose_spans: Default::default(),
            span: Z,
        };
        let ts_v1 = emit_dev_file_ts(&[make("4px")]);
        let ts_v2 = emit_dev_file_ts(&[make("8px")]);
        assert_eq!(ts_v1, ts_v2, "TS output must not change when only CSS values change");
    }

    #[test]
    fn test_emit_dev_ts_same_api_shape_as_prod() {
        // The exported function and type names must match what consumers expect.
        let ts = emit_dev_file_ts(&[dev_component()]);
        assert!(ts.contains("export const _button"), "missing data object export");
        assert!(ts.contains("export type ButtonStylesProps"), "missing props type export");
        assert!(ts.contains("export const buttonStyles"), "missing resolver export");
        assert!(ts.contains(
            "import { createResolver, type ClassValue } from \"@ccss-lang/runtime\""
        ));
    }

    /// Dev mode flattens a local compose chain (top → mid → leaf): `top`'s list has `leaf`'s
    /// class, and `mid`'s too, though `mid` sets nothing itself.
    #[test]
    fn test_emit_dev_transitive_compose() {
        use crate::ast::Span;
        use crate::lower::ResolvedComponent;
        const Z: Span = Span { start: 0, end: 0 };
        fn prop(k: &'static str, v: &'static str) -> crate::ast::Property<'static> {
            crate::ast::Property { key: k, value: v, important: false, span: Z }
        }
        fn mk(
            sel: &'static str,
            name: &str,
            props: Vec<crate::ast::Property<'static>>,
            composed: Vec<String>,
        ) -> ResolvedComponent<'static> {
            ResolvedComponent {
                selector: sel,
                scoped_name: name.to_string(),
                base_properties: props,
                pseudo_blocks: vec![],
                media_queries: vec![],
                variants: indexmap::IndexMap::new(),
                compound_variants: vec![],
                nested_css_rules: vec![],
                base_composed: composed,
                compose_spans: Default::default(),
                span: Z,
            }
        }
        let leaf = mk(".leaf", "leaf", vec![prop("color", "red")], vec![]);
        let mid = mk(".mid", "mid", vec![], vec!["leaf".to_string()]);
        let top = mk(".top", "top", vec![prop("padding", "4px")], vec!["mid".to_string()]);
        let ts = emit_dev_file_ts(&[leaf, mid, top]);
        assert!(
            ts.contains(r#"export const topStyles = "leaf mid top";"#),
            "transitive dev chain must flatten to 'leaf mid top'; got:\n{ts}"
        );
    }

    #[test]
    fn test_emit_dev_dts_matches_structural_types() {
        let dts = emit_dev_file_dts(&[dev_component()]);
        assert!(dts.contains("export declare const _button: CCSSDef;"));
        assert!(dts.contains("export type ButtonStylesProps"));
        assert!(dts.contains("\"primary\" | \"secondary\""), "variant option string literals");
        assert!(dts.contains("export declare const buttonStyles"));
        // No class name strings — .d.ts is purely structural
        assert!(!dts.contains("button--style-primary"), "dts must not embed class name strings");
    }

    // ── static (string-constant) emission ─────────────────────────────────────

    #[test]
    fn test_emit_static_dts_is_plain_string() {
        let dts = emit_file_dts(&[flat_component()]);
        assert!(
            dts.contains("export declare const badgeStyles: string;"),
            "static class .d.ts must declare a string: {dts}"
        );
        assert!(!dts.contains("CCSSDef"), "static-only .d.ts must not reference CCSSDef");
        assert!(
            !dts.contains("@ccss-lang/runtime"),
            "static-only .d.ts must not import the runtime"
        );
        assert!(!dts.contains("=>"), "static class must not be declared as a function");
    }

    #[test]
    fn test_emit_mixed_file_has_string_and_function() {
        // A file with one static and one variant class imports the runtime once and
        // emits the matching shape for each export.
        let ts = emit_file_ts(&[flat_component(), variant_component()]);
        assert!(ts.contains("export const badgeStyles = \"u-abc123 u-def456\";"), "static export: {ts}");
        assert!(
            ts.contains("export const buttonStyles = (props?: ButtonStylesProps, ...extras: ClassValue[]) => createResolver(_button)"),
            "variant export: {ts}"
        );
        // The runtime import is present exactly once because a variant class needs it.
        assert_eq!(
            ts.matches("@ccss-lang/runtime").count(),
            1,
            "runtime imported exactly once"
        );

        let dts = emit_file_dts(&[flat_component(), variant_component()]);
        assert!(dts.contains("export declare const badgeStyles: string;"));
        assert!(dts.contains("export declare const buttonStyles: (props?: ButtonStylesProps"));
    }

    #[test]
    fn test_emit_dev_static_string() {
        use crate::ast::Span;
        use crate::lower::ResolvedComponent;
        const Z: Span = Span { start: 0, end: 0 };
        fn prop<'a>(k: &'a str, v: &'a str) -> crate::ast::Property<'a> {
            crate::ast::Property { key: k, value: v, important: false, span: Z }
        }
        let card = ResolvedComponent {
            selector: ".card",
            scoped_name: "card".to_string(),
            base_properties: vec![prop("padding", "4px")],
            pseudo_blocks: vec![],
            media_queries: vec![],
            variants: indexmap::IndexMap::new(),
            compound_variants: vec![],
            nested_css_rules: vec![],
            base_composed: vec![],
            compose_spans: Default::default(),
            span: Z,
        };
        let ts = emit_dev_file_ts(&[card]);
        assert!(ts.contains("export const cardStyles = \"card\";"), "dev static string: {ts}");
        assert!(!ts.contains("createResolver"), "dev static must not call createResolver");
        assert!(
            !ts.contains("@ccss-lang/runtime"),
            "dev static-only must not import runtime"
        );

        // .d.ts mirrors the prod shape.
        let card2 = ResolvedComponent {
            selector: ".card",
            scoped_name: "card".to_string(),
            base_properties: vec![prop("padding", "4px")],
            pseudo_blocks: vec![],
            media_queries: vec![],
            variants: indexmap::IndexMap::new(),
            compound_variants: vec![],
            nested_css_rules: vec![],
            base_composed: vec![],
            compose_spans: Default::default(),
            span: Z,
        };
        let dts = emit_dev_file_dts(&[card2]);
        assert!(dts.contains("export declare const cardStyles: string;"), "dev static dts: {dts}");
    }
}
