use crate::ast::{Property, PseudoSelectorBlock, Span};
use crate::guards::{Container, GuardPlan, ListRef};
use crate::layers::{live_declarations, LayerKey, Role};
use crate::lower::{ClassEmissionMode, ResolvedComponent, ResolvedDocument};
use crate::order::{compose_copies, place, role_at, Body, Build, Copied, Copies, Placed, What};
use crate::module_loader::ImportRegistry;
use crate::tsgen::ListNames;
use indexmap::IndexMap;
use std::collections::{HashMap, HashSet};

const BASE62: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";

#[derive(Clone, Debug)]
pub struct UtilityClass {
    pub name: String,
    pub key: String,
    pub value: String,
    /// CSS selector suffix to append after the class name, e.g. `":hover"`, `"[data-checked]"`.
    /// `None` for unconditional utilities.
    pub selector: Option<String>,
    /// A `:not()` written after the selector (see [`crate::guards`]), empty for none: the atom
    /// applies where its state holds and a state the component ranks above it doesn't.
    pub guard: String,
    /// The at-rules around the atom's rule, outermost first (`@media (…)`), empty for none.
    pub at: Vec<String>,
    /// The cascade layer the atom is written in (see [`crate::layers`]).
    pub layer: LayerKey,
}

/// A non-atomizable CSS rule carrying a fully-resolved selector and its
/// properties.  Collected from all component `nested_css_rules` so they can be
/// emitted verbatim in the utilities CSS file.
pub struct RawCssRule {
    pub css_selector: String,
    pub properties: Vec<(String, String, bool)>, // (key, value, important)
    pub layer: LayerKey,
    /// The at-rules around the rule, outermost first, empty for none.
    pub at: Vec<String>,
}

/// The declarations of composed classes that no class list holds, since a later one in the list
/// overrides them: one for each list it's left out of, and its bytes, minified.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LeftOut {
    pub declarations: usize,
    pub bytes: usize,
}

pub struct AtomizedDocument {
    pub utilities: IndexMap<String, UtilityClass>,
    pub components: Vec<AtomizedComponent>,
    /// Non-atomizable nested CSS rules collected from all components, with
    /// those inside at-rule blocks. Emitted verbatim to the utilities CSS output;
    /// a class one names is put in that class's list ([`anchor_named`]), as is one a
    /// top-level rule or `@media` block names, so the rule matches in production.
    pub nested_css_rules: Vec<RawCssRule>,
    /// Atoms the chain plan writes (see [`crate::chains`]), by class name, each in its layer;
    /// empty until [`crate::chains::apply`] runs.
    pub chain_atoms: IndexMap<String, crate::chains::PlanAtom>,
    /// What composing left out of the class lists ([`LeftOut`]).
    pub left_out: LeftOut,
}

pub struct AtomizedComponent {
    pub selector: String,
    pub scoped_name: String,
    pub base_classes: Vec<String>,
    pub variants: IndexMap<String, IndexMap<String, Vec<String>>>,
    pub compound_variants: Vec<AtomizedCompound>,
    /// Static vs variant export classification, carried over verbatim from the
    /// `ResolvedComponent` so prod codegen agrees with the IR analysis.
    pub emission_mode: ClassEmissionMode,
    /// Compose depth: 0 for a component that composes nothing, else one more than
    /// the deepest component it composes. Part of each of its rules' layer key.
    pub rank: u32,
    /// The resolver's chains (see [`crate::chains`]): per list, (slot, classes) entries.
    pub chain: Vec<Vec<(usize, String)>>,
}

impl AtomizedDocument {
    /// Drop every component after the first `n`, and the atoms only they had: the outside classes
    /// a file writes with its own ([`crate::outside`]) have no export, so of theirs the file needs
    /// what its own class lists name.
    pub fn keep_components(&mut self, n: usize) {
        if n >= self.components.len() {
            return;
        }
        self.components.truncate(n);
        let used: HashSet<&str> = self.components.iter().flat_map(crate::prod::tokens).collect();
        self.utilities.retain(|name, _| used.contains(name.as_str()));
    }
}

impl AtomizedComponent {
    pub fn emission_mode(&self) -> ClassEmissionMode {
        self.emission_mode
    }
}

pub struct AtomizedCompound {
    pub selectors: Vec<CompoundSelector>,
    pub class_refs: Vec<String>,
}

pub struct CompoundSelector {
    pub variant_name: String,
    pub option_name: String,
}

pub(crate) fn util_name(
    key: &str,
    value: &str,
    selector: Option<&str>,
    at: &[&str],
    layer: &LayerKey,
) -> String {
    let mut bytes = Vec::with_capacity(key.len() + value.len() + 4);
    bytes.extend_from_slice(key.as_bytes());
    bytes.push(0);
    bytes.extend_from_slice(value.as_bytes());
    bytes.push(0);
    if let Some(sel) = selector {
        bytes.extend_from_slice(sel.as_bytes());
    }
    // An atom under at-rules is another atom (hashed so a file without at-rules
    // keeps its names).
    for a in at {
        bytes.push(1);
        bytes.extend_from_slice(a.as_bytes());
    }
    // The same declaration in two layers is two atoms: each must sit at its own
    // place in the cascade.
    bytes.push(0);
    layer.hash_into(&mut bytes);
    let n = seahash::hash(&bytes);
    format!("u-{}", encode_base62_6(n))
}

/// An atom's class name from its hash (see [`util_name`]).
pub(crate) fn encode_name(n: u64) -> String {
    format!("u-{}", encode_base62_6(n))
}

pub(crate) fn encode_base62_6(n: u64) -> String {
    let mut digits = [b'0'; 6];
    let mut n = n;
    for slot in digits.iter_mut().rev() {
        *slot = BASE62[(n % 62) as usize];
        n /= 62;
    }
    String::from_utf8(digits.to_vec()).unwrap()
}

fn intern_property(
    prop: &Property<'_>,
    selector: Option<&str>,
    guard: &str,
    at: &[&str],
    layer: LayerKey,
    utilities: &mut IndexMap<String, UtilityClass>,
) -> String {
    let layer = layer.for_property(prop.key);
    // The guard is part of the name only under a state; unguarded, it's empty.
    let hashed = selector.map(|s| format!("{s}{guard}"));
    let name = util_name(prop.key, prop.value, hashed.as_deref(), at, &layer);
    utilities.entry(name.clone()).or_insert_with(|| UtilityClass {
        name: name.clone(),
        key: prop.key.to_string(),
        value: prop.value.to_string(),
        selector: selector.map(String::from),
        guard: guard.to_string(),
        at: at.iter().map(|a| a.to_string()).collect(),
        layer,
    });
    name
}

/// A block's declarations that become atoms: those still in effect ([`live_declarations`]) that
/// aren't `!important` ([`important_rules`]).
fn atom_declarations<'p, 'a>(props: &'p [Property<'a>]) -> impl Iterator<Item = &'p Property<'a>> {
    live_declarations(props).into_iter().filter(|p| !p.important)
}

/// A component's `!important` declarations, in the rules the dev build writes them in, in its order.
/// They're outside the layers, where a tie in specificity goes to the later rule: an atom has no
/// such place, since other classes share it and any sheet may hold it.
fn important_rules(component: &ResolvedComponent<'_>, rank: u32, copies: &Copies<'_>) -> Vec<RawCssRule> {
    let options = component.variants.values().flat_map(|options| options.values()).map(Body::of_option);
    let compounds = component.compound_variants.iter().map(Body::of_compound);
    if !std::iter::once(Body::of_component(component)).chain(options).chain(compounds).any(|b| b.has_important()) {
        return Vec::new();
    }
    let mut rules = Vec::new();
    for rule in crate::emit::dev_rules(component, rank, copies) {
        let important = rule.props.iter().filter(|p| p.important);
        let properties: Vec<_> = important.map(|p| (p.key.to_string(), p.value.to_string(), true)).collect();
        if !properties.is_empty() {
            let at = rule.at.iter().map(|a| a.to_string()).collect();
            rules.push(RawCssRule { css_selector: rule.selector, properties, layer: rule.key, at });
        }
    }
    rules
}

/// Intern the declarations of a block that become atoms ([`atom_declarations`]) into one layer.
fn intern_block(
    props: &[Property<'_>],
    selector: Option<&str>,
    at: &[&str],
    layer: LayerKey,
    utilities: &mut IndexMap<String, UtilityClass>,
    out: &mut Vec<String>,
) {
    for prop in atom_declarations(props) {
        out.push(intern_property(prop, selector, "", at, layer, utilities));
    }
}

/// Intern a state block's declarations: as [`intern_block`] does, or, where the component's
/// state order guards some of them (see [`crate::guards`]), each under its guard, all in the
/// layer the unguarded selector gives the block.
#[allow(clippy::too_many_arguments)]
fn intern_state(
    plan: &GuardPlan,
    list: ListRef,
    idx: usize,
    block: &PseudoSelectorBlock<'_>,
    at: &[&str],
    layer: LayerKey,
    utilities: &mut IndexMap<String, UtilityClass>,
    out: &mut Vec<String>,
) {
    match plan.split(list, idx, block) {
        None => intern_block(&block.properties, Some(block.selector), at, layer, utilities, out),
        Some(parts) => {
            for (guard, props) in &parts {
                for prop in atom_declarations(props) {
                    out.push(intern_property(prop, Some(block.selector), guard, at, layer, utilities));
                }
            }
        }
    }
}

/// Intern one list of a body ([`place`]) into `out`: `lead` is what its state blocks and nested
/// rules follow (`.button`, `.button--size-l`), `k` the body for the guard plan, `copies`
/// the composed rules the body writes again ([`compose_copies`]). Returns whether a nested rule was
/// kept as written ([`place_nested`]).
#[allow(clippy::too_many_arguments)]
fn intern_placed(
    plan: &GuardPlan,
    k: Container,
    body: &Body<'_, '_>,
    lead: &str,
    copies: &[Copied<'_>],
    p: Placed<'_>,
    utilities: &mut IndexMap<String, UtilityClass>,
    out: &mut Vec<String>,
    kept: &mut Vec<RawCssRule>,
) -> bool {
    match p.what {
        What::Decls { mi, props } => intern_block(&props, None, body.at(mi), p.key, utilities, out),
        What::State { mi, bi } => {
            intern_state(plan, ListRef::new(k, mi), bi, &body.states(mi)[bi], body.at(mi), p.key, utilities, out)
        }
        What::Nested { mi, ri } => {
            let rule = &body.nested(mi)[ri];
            return place_nested(&rule.css_selector, "", &rule.properties, lead, p.key, body.at(mi), utilities, out, kept);
        }
        What::Copy(c) => {
            let m = &copies[c];
            let sel = m.selector(lead);
            if sel == lead {
                intern_block(&m.props, None, &m.at, p.key, utilities, out);
            } else {
                return place_nested(&sel, &m.guard, &m.props, lead, p.key, &m.at, utilities, out, kept);
            }
        }
    }
    false
}

/// A state block's selector as the dev build writes it after the component's
/// class: the leading `&` dropped.
pub(crate) fn state_suffix(selector: &str) -> &str {
    selector.strip_prefix('&').unwrap_or(selector)
}

/// The part of `sel` after `lead` (a container's class, `.button--size-l`), when that
/// part still selects the container's element: pseudo-classes, attributes, a pseudo-element, with
/// no combinator, class, id or list outside parentheses and brackets (`:lang(ja)`,
/// `:is(:lang(ja),:lang(ko))`, `[data-hovered]:not([data-disabled])`). Such a rule's declarations
/// are atoms like a state block's, which the chain plan orders with the rest; the prototype's
/// chains (`chains()` in tools/s2-check.py) carry them the same way.
pub(crate) fn same_element_suffix<'s>(sel: &'s str, lead: &str) -> Option<&'s str> {
    let rest = sel.strip_prefix(lead)?;
    let first = rest.chars().next()?;
    if first.is_alphanumeric() || first == '-' || first == '_' || first == '\\' || !first.is_ascii() {
        return None; // `lead` ends inside a longer name
    }
    let b = rest.as_bytes();
    let (mut depth, mut i) = (0i32, 0);
    while i < b.len() {
        match b[i] {
            q @ (b'"' | b'\'') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'\\' => i += 1,
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth -= 1,
            c if depth == 0 && (c.is_ascii_whitespace() || b">+~.&*,#|".contains(&c)) => return None,
            _ => {}
        }
        i += 1;
    }
    (depth == 0).then_some(rest)
}

/// A nested rule of the container whose classes are `lead`, by its selector and declarations: atoms
/// when it still selects the container's element (see [`same_element_suffix`]), under `guard`, else
/// kept as written, less its `!important` declarations ([`important_rules`]). Returns whether it was
/// kept: a kept rule names the container's classes, which its class list must then hold.
#[allow(clippy::too_many_arguments)]
fn place_nested(
    selector: &str,
    guard: &str,
    props: &[Property<'_>],
    lead: &str,
    key: LayerKey,
    at: &[&str],
    utilities: &mut IndexMap<String, UtilityClass>,
    out: &mut Vec<String>,
    kept: &mut Vec<RawCssRule>,
) -> bool {
    match same_element_suffix(selector, lead) {
        Some(suffix) => {
            for prop in atom_declarations(props) {
                out.push(intern_property(prop, Some(suffix), guard, at, key, utilities));
            }
            false
        }
        None => {
            kept.push(RawCssRule {
                css_selector: selector.to_string(),
                properties: props.iter().filter(|p| !p.important).map(|p| (p.key.to_string(), p.value.to_string(), false)).collect(),
                layer: key,
                at: at.iter().map(|a| a.to_string()).collect(),
            });
            true
        }
    }
}

/// Compose depth of every component: 0 for one that composes nothing, else one
/// more than the deepest component it composes, from its base or from any
/// variant option. An imported component's depth comes from the registry. A
/// cycle (reported by [`validate_compose`]) is cut where it closes.
pub fn compose_ranks(components: &[ResolvedComponent<'_>], imports: Option<&ImportRegistry>) -> Vec<u32> {
    // A whole project's are worked out over all of it, with how the app uses its classes.
    if let Some(project) = imports.filter(|r| r.project) {
        return components.iter().map(|c| project.rank(&c.scoped_name).unwrap_or(0)).collect();
    }
    let index: HashMap<&str, usize> =
        components.iter().enumerate().map(|(i, c)| (c.scoped_name.as_str(), i)).collect();
    fn rank_of(
        i: usize,
        components: &[ResolvedComponent<'_>],
        index: &HashMap<&str, usize>,
        imports: Option<&ImportRegistry>,
        memo: &mut Vec<Option<u32>>,
        stack: &mut Vec<usize>,
    ) -> u32 {
        if let Some(r) = memo[i] {
            return r;
        }
        if stack.contains(&i) {
            return 0;
        }
        stack.push(i);
        let c = &components[i];
        let tokens = c.base_composed.iter().chain(
            c.variants.values().flat_map(|opts| opts.values().flat_map(|o| o.composed.iter())),
        );
        let mut rank = 0;
        for tok in tokens {
            let below = if let Some(&j) = index.get(tok.as_str()) {
                Some(rank_of(j, components, index, imports, memo, stack))
            } else {
                imports.and_then(|r| r.rank(tok))
            };
            if let Some(b) = below {
                rank = rank.max(b + 1);
            }
        }
        stack.pop();
        memo[i] = Some(rank);
        rank
    }
    let mut memo = vec![None; components.len()];
    (0..components.len())
        .map(|i| rank_of(i, components, &index, imports, &mut memo, &mut Vec::new()))
        .collect()
}

pub fn atomize(doc: &ResolvedDocument<'_>) -> AtomizedDocument {
    atomize_with_imports(&doc.components, None)
}

/// Per-component intermediate produced by Pass A: the component's *own*
/// already-interned utility hashes plus its raw (unresolved) `@compose` tokens.
/// Reference resolution happens in Pass B against the local index + import registry.
struct CompShell {
    selector: String,
    scoped_name: String,
    emission_mode: ClassEmissionMode,
    /// True when nested CSS / @media rules require the scoped name as an anchor class.
    needs_anchor: bool,
    /// Raw root-level `@compose` tokens, in source order.
    base_composed: Vec<String>,
    /// Interned utility hashes for base properties + pseudo blocks.
    own_base_utils: Vec<String>,
    /// variant_name → option_name → (raw composed tokens, own interned utility hashes).
    variants: IndexMap<String, IndexMap<String, OptionShell>>,
}

struct OptionShell {
    composed: Vec<String>,
    /// The option's own atoms, led by its scoped class when a rule of its own
    /// names that class (a nested rule: `.button--size-l svg`).
    own_utils: Vec<String>,
}

/// Read-only context for transitive `@compose` resolution (Pass B).
struct ResolveCtx<'a> {
    shells: &'a [CompShell],
    /// scoped_name → index into `shells`, for resolving local compose tokens.
    index: &'a HashMap<String, usize>,
    imports: Option<&'a ImportRegistry>,
    /// This document's atoms, for pruning (with the registry's for imported ones).
    utilities: &'a IndexMap<String, UtilityClass>,
    left_out: std::cell::Cell<LeftOut>,
}

impl ResolveCtx<'_> {
    fn atom(&self, name: &str) -> Option<&UtilityClass> {
        self.utilities.get(name).or_else(|| self.imports.and_then(|r| r.atoms.get(name)).map(|a| &**a))
    }

    /// Drop from a class list every atom that a later atom in it overrides: the
    /// same state, at-rules that hold wherever the earlier atom's do, a property
    /// covering it, and a compose depth at least as high ([`LayerKey::depth`]). Two
    /// components composed side by side at the same depth would otherwise be settled by
    /// their layers' roles, an at-rule block above plain declarations, or by the sheet that
    /// loaded last; dropping the earlier atom settles it the way the source reads, as CSS
    /// reads it: `@compose { a; b; }` lets `b` win wherever `b`'s declaration holds, even
    /// over `a`'s under `@supports`. An atom a later one overrides by layer anyway is
    /// dropped too: it could never apply. The first `composed` of the list came by composing:
    /// those dropped are tallied in [`Self::left_out`], but not one the composer writes again.
    fn prune(&self, list: Vec<String>, composed: usize) -> Vec<String> {
        let level = |u: &UtilityClass| u.layer.depth();
        fn state(u: &UtilityClass) -> Option<&str> {
            u.selector.as_deref().map(state_suffix)
        }
        let atoms: Vec<Option<&UtilityClass>> = list.iter().map(|c| self.atom(c)).collect();
        let dead = |(i, x): (usize, &Option<&UtilityClass>)| {
            let Some(x) = x else { return false };
            atoms[i + 1..].iter().flatten().any(|y| {
                state(y) == state(x)
                    && (y.guard.is_empty() || y.guard == x.guard)
                    && y.at.iter().all(|a| x.at.contains(a))
                    && level(y) >= level(x)
                    && crate::layers::covers(&y.key, &x.key)
            })
        };
        let dead: Vec<bool> = atoms.iter().enumerate().map(dead).collect();
        let written_again = |i: usize, x: &UtilityClass| {
            atoms.iter().enumerate().skip(composed.max(i + 1)).filter(|(j, _)| !dead[*j]).any(|(_, y)| {
                y.is_some_and(|y| {
                    (state(y), &y.guard, &y.at) == (state(x), &x.guard, &x.at)
                        && (&y.key, &y.value) == (&x.key, &x.value)
                })
            })
        };
        let mut left_out = self.left_out.get();
        let mut kept = Vec::with_capacity(list.len());
        for (i, class) in list.iter().enumerate() {
            match atoms[i] {
                Some(atom) if dead[i] => {
                    if i < composed && !written_again(i, atom) {
                        left_out.declarations += 1;
                        left_out.bytes += atom.key.len() + ":;".len() + atom.value.len();
                    }
                }
                _ => kept.push(class.clone()),
            }
        }
        self.left_out.set(left_out);
        kept
    }

    /// Resolve one `@compose` token, appending its expansion to `out`:
    ///   * a **local** component name → that component's fully-resolved base classes
    ///     (recursive, so deep compose chains flatten completely);
    ///   * an **imported** component name → its already-atomized class list;
    ///   * anything else → the literal token (a validation pass reports these as
    ///     unknown references; passing through keeps atomize infallible).
    fn resolve_token(
        &self,
        token: &str,
        out: &mut Vec<String>,
        memo: &mut HashMap<usize, Vec<String>>,
        stack: &mut Vec<usize>,
    ) {
        if let Some(&j) = self.index.get(token) {
            out.extend(self.resolve_base(j, memo, stack));
        } else if let Some(expanded) = self.imports.and_then(|r| r.lookup(token)) {
            out.extend(expanded.iter().cloned());
        } else {
            out.push(token.to_string());
        }
    }

    /// Fully-resolved base class list for component `i`, memoized.
    ///
    /// Order: `[anchor?] [composed (transitively expanded)...] [own utilities...]`,
    /// matching the single-pass layout — composed styles come before the
    /// component's own atoms so its own declarations win on equal specificity.
    ///
    /// A compose cycle (a → b → a) is broken by returning an empty expansion for
    /// the revisited node; the cycle itself is reported by `validate_compose`.
    fn resolve_base(
        &self,
        i: usize,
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
        let shell = &self.shells[i];
        let mut out = Vec::new();
        if shell.needs_anchor {
            out.push(shell.scoped_name.clone());
        }
        for token in &shell.base_composed {
            self.resolve_token(token, &mut out, memo, stack);
        }
        let composed = out.len();
        out.extend(shell.own_base_utils.iter().cloned());
        let out = self.prune(out, composed);
        stack.pop();
        memo.insert(i, out.clone());
        out
    }

    /// Expand a variant option's compose tokens (transitively), used as the
    /// prefix of that option's class list.
    fn expand_tokens(
        &self,
        tokens: &[String],
        memo: &mut HashMap<usize, Vec<String>>,
    ) -> Vec<String> {
        let mut out = Vec::new();
        let mut stack = Vec::new();
        for token in tokens {
            self.resolve_token(token, &mut out, memo, &mut stack);
        }
        out
    }
}

/// Resolve every `@compose` token before flattening it into `base_classes` /
/// variant option class lists.
///
/// Resolution is **transitive** and spans two scopes:
///   * **local** — a token naming another component in the same document expands
///     to that component's fully-resolved class list, so chains like
///     `toggle-item → action-button → button-secondary → {leaf utilities}` flatten
///     all the way down. Without this, an intermediate compose-only class (which
///     emits no CSS under its own name) silently contributes nothing.
///   * **imported** — a token naming a component of another file expands to that
///     component's atoms (from the registry the module loader builds), since in
///     prod a class's own name has no declarations.
///
/// Done in two passes so reference resolution never races utility interning:
/// Pass A interns every component's own declarations (completing the shared
/// `utilities` map); Pass B walks the compose graph over already-interned atoms.
pub fn atomize_with_imports(
    components: &[ResolvedComponent<'_>],
    imports: Option<&ImportRegistry>,
) -> AtomizedDocument {
    let ranks = compose_ranks(components, imports);
    let none = HashSet::new();
    let copies = compose_copies(components, &ranks, imports, imports.map_or(&none, |r| &r.over), false, Build::Prod).copies;
    atomize_composed(components, &ranks, &copies, imports)
}

/// [`atomize_with_imports`], for a caller that has the components' compose depths and the composed
/// rules each writes again.
pub(crate) fn atomize_composed(
    components: &[ResolvedComponent<'_>],
    ranks: &[u32],
    copies: &[Copies<'_>],
    imports: Option<&ImportRegistry>,
) -> AtomizedDocument {
    let mut utilities: IndexMap<String, UtilityClass> = IndexMap::new();
    let mut nested_css_rules: Vec<RawCssRule> = Vec::new();

    // ── Pass A: intern every component's own utilities; collect shells. ──────
    let mut shells: Vec<CompShell> = Vec::with_capacity(components.len());
    let mut compounds: Vec<Vec<AtomizedCompound>> = Vec::with_capacity(components.len());
    let mut shell_ranks: Vec<u32> = Vec::with_capacity(components.len());
    let mut index: HashMap<String, usize> = HashMap::with_capacity(components.len());

    for (ci, component) in components.iter().enumerate() {
        let rank = ranks[ci];
        // Each atom's layer key is computed from the selector the dev build gives
        // its rule (see `crate::layers`), so production settles conflicts as dev does.
        let base_sel = format!(".{}", component.scoped_name);
        let plan = copies[ci].plan(component);
        let important = important_rules(component, rank, &copies[ci]);
        let in_important = ClassRefs::new(important.iter().map(|r| r.css_selector.as_str()));

        // The component's own atoms, in the order written (before and after its `@variants`
        // block alike), the composed rules it writes again where its `@compose` is among them.
        let mut own_base_utils: Vec<String> = Vec::new();
        let body = Body::of_component(component);
        let mut base_names_class = in_important.references(&component.scoped_name);
        for p in place(&body, &base_sel, rank, role_at(component), &copies[ci].base) {
            base_names_class |= intern_placed(
                &plan, Container::Base, &body, &base_sel, &copies[ci].base, p,
                &mut utilities, &mut own_base_utils, &mut nested_css_rules,
            );
        }

        // Variant options: own utilities now; compose tokens kept raw for Pass B.
        let mut variant_shells: IndexMap<String, IndexMap<String, OptionShell>> = IndexMap::new();
        for (gi, (vname, options)) in component.variants.iter().enumerate() {
            let mut option_map: IndexMap<String, OptionShell> = IndexMap::new();
            for (oi, (oname, option)) in options.iter().enumerate() {
                let mut own_utils: Vec<String> = Vec::new();
                let lead = format!(".{}", option.scoped_class);
                let body = Body::of_option(option);
                let mut names_class = in_important.references(&option.scoped_class);
                let copies = copies[ci].option(gi, oi);
                for p in place(&body, &lead, rank, |_| Role::Variant(gi as u32), copies) {
                    names_class |= intern_placed(
                        &plan, Container::Option(gi, oi), &body, &lead, copies, p,
                        &mut utilities, &mut own_utils, &mut nested_css_rules,
                    );
                }
                // A nested rule kept as written names the option's class, and so does a guard
                // naming one of its states (`:not(.button--tone-quiet[data-pressed])`).
                if names_class || plan.markers.contains(&(gi, oi)) {
                    own_utils.insert(0, option.scoped_class.clone());
                }
                option_map.insert(
                    oname.to_string(),
                    OptionShell { composed: option.composed.clone(), own_utils },
                );
            }
            variant_shells.insert(vname.to_string(), option_map);
        }

        // Compound variants carry no compose tokens: finalize them here, in their own order.
        let mut compound_variants = Vec::new();
        for (xi, cv) in component.compound_variants.iter().enumerate() {
            let mut classes = Vec::new();
            let lead = format!(".{}", cv.scoped_class);
            let body = Body::of_compound(cv);
            let mut names_class = in_important.references(&cv.scoped_class);
            for p in place(&body, &lead, rank, |_| Role::Compound(xi as u32), &[]) {
                names_class |= intern_placed(
                    &plan, Container::Compound(xi), &body, &lead, &[], p,
                    &mut utilities, &mut classes, &mut nested_css_rules,
                );
            }
            // A nested rule kept as written names the compound's class.
            if names_class {
                classes.insert(0, cv.scoped_class.clone());
            }
            let sels = cv
                .selectors
                .iter()
                .map(|s| CompoundSelector {
                    variant_name: s.variant_name.to_string(),
                    option_name: s.option_name.to_string(),
                })
                .collect();
            compound_variants.push(AtomizedCompound { selectors: sels, class_refs: classes });
        }

        drop(in_important);
        nested_css_rules.extend(important);

        index.insert(component.scoped_name.clone(), shells.len());
        compounds.push(compound_variants);
        shell_ranks.push(rank);
        shells.push(CompShell {
            selector: component.selector.to_string(),
            scoped_name: component.scoped_name.clone(),
            emission_mode: component.emission_mode(),
            needs_anchor: base_names_class,
            base_composed: component.base_composed.clone(),
            own_base_utils,
            variants: variant_shells,
        });
    }

    // ── Pass B: resolve compose graph over already-interned atoms. ───────────
    let ctx =
        ResolveCtx { shells: &shells, index: &index, imports, utilities: &utilities, left_out: Default::default() };
    let mut memo: HashMap<usize, Vec<String>> = HashMap::new();
    let mut components = Vec::with_capacity(shells.len());

    for (i, shell) in shells.iter().enumerate() {
        let mut stack = Vec::new();
        let base_classes = ctx.resolve_base(i, &mut memo, &mut stack);

        let mut variants_map: IndexMap<String, IndexMap<String, Vec<String>>> = IndexMap::new();
        for (vname, options) in &shell.variants {
            let mut option_map: IndexMap<String, Vec<String>> = IndexMap::new();
            for (oname, opt) in options {
                let mut classes = ctx.expand_tokens(&opt.composed, &mut memo);
                let composed = classes.len();
                classes.extend(opt.own_utils.iter().cloned());
                option_map.insert(oname.clone(), ctx.prune(classes, composed));
            }
            variants_map.insert(vname.clone(), option_map);
        }

        components.push(AtomizedComponent {
            selector: shell.selector.clone(),
            scoped_name: shell.scoped_name.clone(),
            base_classes,
            variants: variants_map,
            compound_variants: std::mem::take(&mut compounds[i]),
            emission_mode: shell.emission_mode,
            rank: shell_ranks[i],
            chain: Vec::new(),
        });
    }

    let left_out = ctx.left_out.get();

    // A component targeted by a descendant rule (e.g. `.button:hover
    // .button-icon` from a state-nested class) must carry its stable scoped class
    // so the rule matches in prod, where the element otherwise has only atom
    // hashes. Anchor any component whose scoped name is referenced by a nested
    // rule. (The rule's owner already anchors via `needs_anchor`.)
    let refs = ClassRefs::new(nested_css_rules.iter().map(|r| r.css_selector.as_str()));
    for comp in &mut components {
        let referenced = refs.references(&comp.scoped_name);
        if referenced && !comp.base_classes.iter().any(|c| c == &comp.scoped_name) {
            comp.base_classes.insert(0, comp.scoped_name.clone());
        }
    }

    AtomizedDocument { utilities, components, nested_css_rules, chain_atoms: IndexMap::new(), left_out }
}

/// [`anchor_named`] for a file built alone: the rules are its nested ones, those of `selectors`,
/// its top-level ones, and its atoms'.
pub fn anchor_referenced(atomized: &mut AtomizedDocument, names: &[ListNames], selectors: &[String]) {
    let nested = atomized.nested_css_rules.iter().map(|r| r.css_selector.as_str());
    let states = states_naming_classes(&atomized.components, &atomized.utilities);
    let refs = ClassRefs::new(nested.chain(selectors.iter().map(String::as_str)).chain(states));
    anchor_named(&mut atomized.components, names, &|class| refs.references(class));
}

/// What follows the class in the rules of the atoms that `components`' lists hold, where it names a
/// class: a state (`:has(.icon)`), or the guard after one.
pub(crate) fn states_naming_classes<'u>(
    components: &[AtomizedComponent],
    utilities: &'u IndexMap<String, UtilityClass>,
) -> HashSet<&'u str> {
    let atoms = components.iter().flat_map(crate::prod::tokens).filter_map(|name| utilities.get(name));
    atoms.flat_map(|atom| [atom.selector.as_deref().unwrap_or(""), &atom.guard]).filter(|s| s.contains('.')).collect()
}

/// Put in each class list the classes dev's holds (`names`, one for each of `components`) that a
/// rule names, by `named`: the rule then matches the elements it matches in dev, where production
/// otherwise gives them only atoms.
pub fn anchor_named(components: &mut [AtomizedComponent], names: &[ListNames], named: &dyn Fn(&str) -> bool) {
    let anchor = |list: &mut Vec<String>, names: &[String]| {
        let mut missing: Vec<String> = Vec::new();
        for name in names {
            if named(name) && !list.contains(name) && !missing.contains(name) {
                missing.push(name.clone());
            }
        }
        list.splice(0..0, missing);
    };
    for (component, names) in components.iter_mut().zip(names) {
        anchor(&mut component.base_classes, &names.base);
        for (options, names) in component.variants.values_mut().zip(&names.options) {
            for (list, names) in options.values_mut().zip(names) {
                anchor(list, names);
            }
        }
        for (compound, name) in component.compound_variants.iter_mut().zip(&names.compounds) {
            anchor(&mut compound.class_refs, std::slice::from_ref(name));
        }
    }
}

/// The classes a set of selectors references, read in one pass over them, so asking
/// for each component costs a lookup rather than a scan of every selector (components ×
/// selectors, with a string made for each).
pub(crate) struct ClassRefs<'s> {
    selectors: Vec<&'s str>,
    /// The run of class-name characters after each `.` of each selector.
    names: HashSet<&'s str>,
}

impl<'s> ClassRefs<'s> {
    pub(crate) fn new(selectors: impl IntoIterator<Item = &'s str>) -> Self {
        let selectors: Vec<&'s str> = selectors.into_iter().collect();
        let mut names = HashSet::new();
        for s in &selectors {
            let b = s.as_bytes();
            for (dot, _) in s.match_indices('.') {
                let start = dot + 1;
                // The run ends at an ASCII byte or a UTF-8 lead byte: a char boundary.
                let end = b[start..]
                    .iter()
                    .position(|&c| !is_class_byte(c))
                    .map_or(b.len(), |n| start + n);
                names.insert(&s[start..end]);
            }
        }
        Self { selectors, names }
    }

    /// Whether any of the selectors references `.<class>` at a class-name boundary:
    /// the answer [`selector_references_class`] gives over each. A name made only of
    /// class-name characters is found where a run equals it; any other name, by the scan.
    pub(crate) fn references(&self, class: &str) -> bool {
        if class.bytes().all(is_class_byte) {
            self.names.contains(class)
        } else {
            self.selectors
                .iter()
                .any(|s| selector_references_class(s, class))
        }
    }
}

/// A character that continues a class name, for [`selector_references_class`]'s boundary.
fn is_class_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'-' || c == b'_'
}

/// True when `selector` references `.<class>` at a class-name boundary (so
/// `.button` does not spuriously match inside `.button-icon`).
pub(crate) fn selector_references_class(selector: &str, class: &str) -> bool {
    let needle = format!(".{class}");
    let mut from = 0;
    while let Some(pos) = selector[from..].find(&needle) {
        let i = from + pos;
        let after = i + needle.len();
        let boundary = selector[after..]
            .chars()
            .next()
            .map(|c| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(true);
        if boundary {
            return true;
        }
        from = after;
    }
    false
}

/// The class a message of [`validate_compose`] says is unknown, if it says so of one.
pub fn unknown_class(message: &str) -> Option<&str> {
    let (class, _) = message.strip_prefix("unknown composed class '")?.split_once("' in ")?;
    Some(class)
}

/// The class whose variant option the `@compose` token `tok` would name, in the ways one is written:
/// `button[intent=danger]`, `button(danger)`, `button.danger`, `button--intent-danger`.
fn option_of(tok: &str) -> Option<&str> {
    let tok = tok.strip_prefix('.').unwrap_or(tok);
    let end = [tok.find(['[', '(', '.']), tok.find("--")].into_iter().flatten().min()?;
    Some(&tok[..end])
}

/// The classes a file's `@compose` reaches, for what the error for an unknown one advises.
#[derive(Clone, Copy)]
pub enum Reach {
    /// Every `.ccss` file's under the source root: `"resolution": "global"`.
    Project,
    /// Its own and those of the files it `@import`s: `"resolution": "scoped"`.
    Imports,
    /// The same, in a project whose resolution is global: `ccss <file>` without `--global`.
    Alone,
}

/// Validate every `@compose` token against the local component set, the
/// import registry and `outside`, the outside classes the file composes, and
/// detect compose cycles among local components. Returns one message per problem,
/// each a build error:
///   * an **unknown** token — not a local component, one of the registry's or an outside
///     class: a typo, a class defined nowhere or, in scoped resolution, a missing `@import`;
///   * a **compose cycle** (`a → b → a`).
///
/// Kept separate from [`atomize_with_imports`] (which stays infallible and
/// breaks cycles silently) so the resolver never threads a `Result`; this is the
/// single gate that turns those conditions into build errors.
pub fn validate_compose(
    components: &[ResolvedComponent<'_>],
    outside: &[ResolvedComponent<'_>],
    imports: Option<&ImportRegistry>,
    reach: Reach,
) -> Result<(), Vec<(Span, String)>> {
    let local: HashMap<&str, usize> = components
        .iter()
        .enumerate()
        .map(|(i, c)| (c.scoped_name.as_str(), i))
        .collect();

    let mut errors: Vec<(Span, String)> = Vec::new();
    let known = |tok: &str| {
        local.contains_key(tok)
            || imports.and_then(|r| r.lookup(tok)).is_some()
            || outside.iter().any(|c| c.scoped_name == tok)
    };
    // In global (no-imports) mode the registry already spans every project file,
    // so an unknown token is a typo / missing definition — not a missing import.
    let hint = match reach {
        Reach::Project => {
            "It is not defined in this file, any other .ccss file under the source root, or a reference sheet."
        }
        Reach::Imports => "If it is defined in another .ccss file, add an `@import` for that file.",
        Reach::Alone => {
            "Only this file and those it `@import`s were read: `--global` reads the project's others too."
        }
    };
    // The error for unknown `tok`, written in `place`. It's said at the token when the token's
    // place is known (`own`), and names the nearest class it could be: the file's own in source
    // order, then the imported ones. Otherwise it's said at the class (`class`) and names none,
    // as a replacement said there would replace the class's name. One that's a known class's
    // variant option, or a known class with its `.`, says that, unless it's nearer another class
    // (`card--lagre`, with a `card--large`).
    let unknown = |tok: &str, place: String, own: Option<&Span>, class: Span| {
        let names = components
            .iter()
            .map(|c| c.scoped_name.as_str())
            .chain(imports.into_iter().flat_map(|r| r.components.keys().map(|k| &**k)))
            .filter(|name| !crate::outside::is_minted(name));
        let near = crate::checks::nearest(tok, names);
        let option = option_of(tok).filter(|class| known(class) && near.is_none_or(|near| near == *class));
        if let Some(class_of) = option {
            let whole = crate::diag::whole_class(class_of);
            return (*own.unwrap_or(&class), format!("unknown composed class '{tok}' in {place}: {whole}"));
        }
        let Some(&at) = own else {
            return (class, format!("unknown composed class '{tok}' in {place}. {hint}"));
        };
        if let Some(bare) = tok.strip_prefix('.').filter(|bare| known(bare)) {
            let meant = crate::diag::did_you_mean(bare);
            let message =
                format!("unknown composed class '{tok}' in {place}: a class has no `.` here; {meant}");
            return (at, message);
        }
        let message = match near {
            Some(close) => format!(
                "unknown composed class '{tok}' in {place}; {} {hint}",
                crate::diag::did_you_mean(close)
            ),
            None => format!("unknown composed class '{tok}' in {place}. {hint}"),
        };
        (at, message)
    };

    for c in components {
        for tok in &c.base_composed {
            if !known(tok) {
                let place = format!("'{}'", c.selector);
                errors.push(unknown(tok, place, c.compose_spans.get(tok), c.span));
            }
        }
        for (vname, opts) in &c.variants {
            for (oname, opt) in opts {
                for tok in &opt.composed {
                    if !known(tok) {
                        let place = format!("'{}' @variants {vname}.{oname}", c.selector);
                        errors.push(unknown(tok, place, opt.compose_spans.get(tok), c.span));
                    }
                }
            }
        }
    }

    // Cycle detection over local base_composed edges (0=unvisited 1=active 2=done).
    let mut state = vec![0u8; components.len()];
    let mut path: Vec<usize> = Vec::new();
    for i in 0..components.len() {
        if state[i] == 0 {
            detect_compose_cycle(i, components, &local, &mut state, &mut path, &mut errors);
        }
    }

    errors.sort_by(|a, b| (a.0.start, &a.1).cmp(&(b.0.start, &b.1)));
    errors.dedup();
    if errors.is_empty() { Ok(()) } else { Err(errors) }
}

/// Errors or warnings about a file's source, each with the span it's said at.
pub type Findings = Vec<(Span, String)>;

/// The checks one file's resolved components must pass before ccss writes the file's output, in
/// the order the build runs them: every `@compose` token ([`validate_compose`]), then each
/// component's one state order ([`crate::guards::validate`]). The first that fails gives the
/// errors. When both pass, the state order's warnings ([`crate::guards::warnings`]). The build
/// and the language server both call this, so the editor reports what the build does. `outside`:
/// the outside classes the file composes, where they aren't in `imports`.
pub fn validate_file(
    components: &[ResolvedComponent<'_>],
    outside: &[ResolvedComponent<'_>],
    imports: Option<&ImportRegistry>,
    reach: Reach,
) -> Result<Findings, Findings> {
    validate_compose(components, outside, imports, reach)?;
    crate::guards::validate(components)?;
    Ok(crate::guards::warnings(components))
}

fn detect_compose_cycle(
    i: usize,
    components: &[ResolvedComponent<'_>],
    local: &HashMap<&str, usize>,
    state: &mut [u8],
    path: &mut Vec<usize>,
    errors: &mut Vec<(Span, String)>,
) {
    state[i] = 1;
    path.push(i);
    for tok in &components[i].base_composed {
        if let Some(&j) = local.get(tok.as_str()) {
            match state[j] {
                1 => {
                    let cycle: Vec<&str> = path
                        .iter()
                        .skip_while(|&&k| k != j)
                        .map(|&k| components[k].scoped_name.as_str())
                        .collect();
                    errors.push((
                        components[j].span,
                        format!(
                            "compose cycle: {} -> {}",
                            cycle.join(" -> "),
                            components[j].scoped_name
                        ),
                    ));
                }
                0 => detect_compose_cycle(j, components, local, state, path, errors),
                _ => {}
            }
        }
    }
    path.pop();
    state[i] = 2;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{Property, Span};
    use crate::lower::{ResolvedComponent, ResolvedDocument};

    const Z: Span = Span { start: 0, end: 0 };

    fn prop<'a>(key: &'a str, value: &'a str) -> Property<'a> {
        Property { key, value, important: false, span: Z }
    }

    fn bare_component<'a>(selector: &'a str, props: Vec<Property<'a>>) -> ResolvedComponent<'a> {
        ResolvedComponent {
            selector,
            scoped_name: selector.trim_start_matches(['.', '#']).to_string(),
            base_composed: vec![],
            compose_spans: Default::default(),
            base_properties: props,
            pseudo_blocks: vec![],
            media_queries: vec![],
            variants: IndexMap::new(),
            compound_variants: vec![],
            nested_css_rules: vec![],
            span: Z,
        }
    }

    #[test]
    fn test_same_property_deduplicates() {
        let doc = ResolvedDocument {
            components: vec![
                bare_component(".a", vec![prop("color", "red")]),
                bare_component(".b", vec![prop("color", "red")]),
            ],
        };
        let atomized = atomize(&doc);
        assert_eq!(atomized.utilities.len(), 1, "same property must produce one utility");
        assert_eq!(
            atomized.components[0].base_classes,
            atomized.components[1].base_classes,
            "both components must reference the same utility class",
        );
    }

    #[test]
    fn test_different_properties_different_names() {
        let layer = LayerKey::component(".a", 0, Role::Own, 0);
        assert_ne!(util_name("color", "red", None, &[], &layer), util_name("color", "blue", None, &[], &layer));
    }

    /// A multi-hop local compose chain (top → mid → leaf) flattens completely:
    /// `top` inherits `leaf`'s atom even though `mid` carries no CSS of its own.
    #[test]
    fn test_transitive_local_compose_flattens() {
        let leaf = bare_component(".leaf", vec![prop("color", "red")]);
        let mut mid = bare_component(".mid", vec![]);
        mid.base_composed = vec!["leaf".to_string()];
        let mut top = bare_component(".top", vec![prop("padding", "4px")]);
        top.base_composed = vec!["mid".to_string()];
        let doc = ResolvedDocument { components: vec![leaf, mid, top] };
        let atomized = atomize(&doc);

        let leaf_hash = atomized.components[0].base_classes[0].clone();
        let top_base = &atomized.components[2].base_classes;
        assert!(
            top_base.contains(&leaf_hash),
            "top must inherit leaf's atom transitively through mid; got {top_base:?}"
        );
        assert_eq!(top_base.len(), 2, "leaf color + top padding; got {top_base:?}");
        assert!(top_base[0] == leaf_hash, "composed atoms precede own utilities; got {top_base:?}");
    }

    /// A compose cycle does not hang `atomize` (it breaks the loop) and is
    /// reported by `validate_compose`.
    #[test]
    fn test_validate_compose_detects_cycle() {
        let mut a = bare_component(".a", vec![]);
        a.base_composed = vec!["b".to_string()];
        let mut b = bare_component(".b", vec![]);
        b.base_composed = vec!["a".to_string()];
        let doc = ResolvedDocument { components: vec![a, b] };

        let _ = atomize(&doc); // must terminate
        let errs =
            validate_compose(&doc.components, &[], None, Reach::Imports).expect_err("cycle must be reported");
        assert!(
            errs.iter().any(|(_, e)| e.contains("compose cycle")),
            "got {errs:?}"
        );
    }

    /// A token that names neither a local component nor an imported one is an error.
    #[test]
    fn test_validate_compose_unknown_token() {
        let mut a = bare_component(".a", vec![]);
        a.base_composed = vec!["nope".to_string()];
        let doc = ResolvedDocument { components: vec![a] };
        let errs = validate_compose(&doc.components, &[], None, Reach::Imports).expect_err("unknown token must error");
        assert!(
            errs.iter()
                .any(|(_, e)| e.contains("unknown composed class 'nope'")),
            "got {errs:?}"
        );
    }

    /// An unknown token's error names the nearest class, one edit from `crad` here, and none when
    /// no class is near.
    #[test]
    fn an_unknown_token_names_the_nearest_class() {
        let src = ".card { color: red; }\n.a { @compose { crad; zzzzzz; } }\n";
        let doc = lower_src(src);
        let errs = validate_compose(&doc.components, &[], None, Reach::Project).expect_err("unknown tokens");
        let named: Vec<Option<&str>> =
            errs.iter().map(|(_, m)| crate::diag::suggestion(m)).collect();
        assert_eq!(named, [Some("card"), None], "got {errs:?}");
    }

    /// An unknown token's error is said at the token: one in the class's own `@compose`, and one
    /// in a variant option's.
    #[test]
    fn an_unknown_token_is_said_at_the_token() {
        let src = ".a {\n  @compose { nope; }\n  \
                   @variants { tone { quiet { @compose { gone; } } } }\n}\n";
        let doc = lower_src(src);
        let errs = validate_compose(&doc.components, &[], None, Reach::Project).expect_err("unknown tokens");
        let at: Vec<&str> = errs.iter().map(|(span, _)| &src[span.start..span.end]).collect();
        assert_eq!(at, ["nope", "gone"], "got {errs:?}");
    }

    #[test]
    fn test_layer_produces_different_name() {
        let own = LayerKey::component(".a", 0, Role::Own, 0);
        let variant = LayerKey::component(".a-v", 0, Role::Variant(0), 0);
        assert_ne!(
            util_name("color", "red", None, &[], &own),
            util_name("color", "red", None, &[], &variant),
        );
    }

    #[test]
    fn test_selector_produces_different_name() {
        let layer = LayerKey::component(".a", 0, Role::Own, 0);
        assert_ne!(
            util_name("color", "red", None, &[], &layer),
            util_name("color", "red", Some("&:hover"), &[], &layer),
        );
    }

    #[test]
    fn test_conditional_utilities_in_base_classes() {
        use crate::ast::PseudoSelectorBlock;
        let doc = ResolvedDocument {
            components: vec![ResolvedComponent {
                selector: ".btn",
                scoped_name: "btn".to_string(),
                base_composed: vec![],
                compose_spans: Default::default(),
                base_properties: vec![prop("color", "red")],
                pseudo_blocks: vec![PseudoSelectorBlock {
                    selector: "&:hover",
                    properties: vec![prop("filter", "brightness(1.04)")],
                    inject_blocks: vec![],
                    compose_blocks: vec![],
                    nested_records: vec![],
                    span: Z,
                }],
                media_queries: vec![],
                variants: IndexMap::new(),
                compound_variants: vec![],
                nested_css_rules: vec![],
                span: Z,
            }],
        };
        let atomized = atomize(&doc);
        // Both the base property and the conditional property must be in base_classes
        assert_eq!(atomized.components[0].base_classes.len(), 2);
        // The conditional utility class must be in the utilities map
        assert_eq!(atomized.utilities.len(), 2);
        let hover_util = atomized.utilities.values().find(|u| u.selector.is_some()).unwrap();
        assert_eq!(hover_util.selector.as_deref(), Some("&:hover"));
        assert_eq!(hover_util.key, "filter");
    }

    /// A component with no base properties but a nested CSS rule (like
    /// `.checkbox-input { &:focus-visible + .checkbox-control { ... } }`) must
    /// include its scoped name as a base class so the element is matchable by
    /// the emitted CSS rule in prod mode.
    #[test]
    fn test_component_with_only_nested_css_rule_gets_anchor_class() {
        use crate::lower::ResolvedNestedCssRule;
        let doc = ResolvedDocument {
            components: vec![ResolvedComponent {
                selector: ".checkbox-input",
                scoped_name: "checkbox-input".to_string(),
                base_composed: vec![],
                compose_spans: Default::default(),
                base_properties: vec![],
                pseudo_blocks: vec![],
                media_queries: vec![],
                variants: IndexMap::new(),
                compound_variants: vec![],
                nested_css_rules: vec![ResolvedNestedCssRule {
                    css_selector: ".checkbox-input:focus-visible + .checkbox-control".to_string(),
                    properties: vec![prop("outline", "2px solid blue")],
                    composed: vec![],
                    span: Z,
                }],
                span: Z,
            }],
        };
        let atomized = atomize(&doc);
        assert_eq!(
            atomized.components[0].base_classes,
            vec!["checkbox-input"],
            "scoped name must be the anchor class when nested CSS rules are present"
        );
        assert_eq!(atomized.nested_css_rules.len(), 1);
        assert!(atomized.utilities.is_empty(), "no utility classes for a property-free component");
    }

    /// A component with both base properties AND nested CSS rules must include the
    /// scoped name at the front of base_classes (before utility classes).
    #[test]
    fn test_component_with_props_and_nested_rule_gets_anchor_class_first() {
        use crate::lower::ResolvedNestedCssRule;
        let doc = ResolvedDocument {
            components: vec![ResolvedComponent {
                selector: ".widget",
                scoped_name: "widget".to_string(),
                base_composed: vec![],
                compose_spans: Default::default(),
                base_properties: vec![prop("display", "flex")],
                pseudo_blocks: vec![],
                media_queries: vec![],
                variants: IndexMap::new(),
                compound_variants: vec![],
                nested_css_rules: vec![ResolvedNestedCssRule {
                    css_selector: ".widget > span".to_string(),
                    properties: vec![prop("color", "red")],
                    composed: vec![],
                    span: Z,
                }],
                span: Z,
            }],
        };
        let atomized = atomize(&doc);
        assert_eq!(
            atomized.components[0].base_classes[0], "widget",
            "anchor class must be first in base_classes"
        );
        assert_eq!(atomized.components[0].base_classes.len(), 2);
    }

    fn lower_src(src: &str) -> ResolvedDocument<'_> {
        crate::lower::lower(crate::CCSSDocument::parse(src).expect("parse")).expect("lower")
    }

    /// A component's @media block is atomized like its other blocks: atoms under
    /// the at-rule, in the component's class list, with no anchor class.
    #[test]
    fn test_media_block_atoms_carry_their_at_rules() {
        let doc = lower_src(".nav-link { color: red; @media (min-width: 769px) { max-width: 100px; } }");
        let atomized = atomize(&doc);
        let base = &atomized.components[0].base_classes;
        assert_eq!(base.len(), 2, "{base:?}");
        assert!(!base.contains(&"nav-link".to_string()), "no anchor needed: {base:?}");
        let atom = &atomized.utilities[&base[1]];
        assert_eq!(atom.key, "max-width");
        assert_eq!(atom.at, vec!["@media (min-width: 769px)".to_string()]);
        assert!(atomized.utilities[&base[0]].at.is_empty());
    }

    /// A vendor-prefixed property parses, and `@supports` and `@container` blocks
    /// nest like `@media`, keyword kept.
    #[test]
    fn test_vendor_prefix_and_supports_and_container_blocks() {
        let doc = lower_src(
            ".a { -webkit-font-smoothing: antialiased; \
             @supports (contain-intrinsic-width: 1px) { @container (height < 25rem) { contain: inline-size; } } }",
        );
        let atomized = atomize(&doc);
        let base = &atomized.components[0].base_classes;
        assert_eq!(base.len(), 2, "{base:?}");
        assert_eq!(atomized.utilities[&base[0]].key, "-webkit-font-smoothing");
        let atom = &atomized.utilities[&base[1]];
        assert_eq!(atom.key, "contain");
        assert_eq!(atom.at, vec!["@supports (contain-intrinsic-width: 1px)".to_string(), "@container (height < 25rem)".to_string()]);
    }

    /// The same declaration under two at-rules is two atoms, and two at-rule
    /// blocks sit in two layers, the later above.
    #[test]
    fn test_multiple_media_blocks_are_distinct_atoms_in_order() {
        let doc = lower_src(
            ".nav { @media (min-width: 481px) { max-width: 1px; } @media (min-width: 1025px) { max-width: 1px; } }",
        );
        let atomized = atomize(&doc);
        let base = &atomized.components[0].base_classes;
        assert_eq!(base.len(), 2, "{base:?}");
        let (a, b) = (&atomized.utilities[&base[0]], &atomized.utilities[&base[1]]);
        assert_eq!(a.at, vec!["@media (min-width: 481px)".to_string()]);
        assert_eq!(b.at, vec!["@media (min-width: 1025px)".to_string()]);
        assert!(a.layer < b.layer);
    }

    /// A state block inside an @media block: an atom with both the state and the
    /// at-rule, above the component's own state block of that specificity.
    #[test]
    fn test_state_block_inside_media_block() {
        let doc = lower_src(
            ".b { &[data-x] { color: red; } @media (forced-colors: active) { &[data-x] { color: highlight; } } }",
        );
        let atomized = atomize(&doc);
        let base = &atomized.components[0].base_classes;
        assert_eq!(base.len(), 2, "{base:?}");
        let (own, forced) = (&atomized.utilities[&base[0]], &atomized.utilities[&base[1]]);
        assert_eq!(forced.selector.as_deref(), Some("&[data-x]"));
        assert_eq!(forced.at, vec!["@media (forced-colors: active)".to_string()]);
        assert_eq!(own.layer.spec, forced.layer.spec);
        assert!(own.layer < forced.layer, "the at-rule block comes after the block it's written in");
    }

    /// An @media block in a variant option: its atoms join the option's class
    /// list, after the option's own state blocks of the same specificity.
    #[test]
    fn test_media_block_in_variant_option() {
        let doc = lower_src(
            ".b { @variants { tone { loud { color: red; &[data-x] { color: blue; } \
             @media (forced-colors: active) { color: canvastext; &[data-x] { color: highlight; } } } } } }",
        );
        let atomized = atomize(&doc);
        let loud = &atomized.components[0].variants["tone"]["loud"];
        assert_eq!(loud.len(), 4, "{loud:?}");
        let atoms: Vec<&UtilityClass> = loud.iter().map(|c| &atomized.utilities[c]).collect();
        assert!(atoms[2].at == vec!["@media (forced-colors: active)".to_string()] && atoms[2].selector.is_none());
        assert_eq!(atoms[3].selector.as_deref(), Some("&[data-x]"));
        assert!(atoms[1].layer < atoms[3].layer);
        assert!(atoms[0].layer < atoms[2].layer);
    }

    /// A rule nested in a variant option names the option's class: production puts it in the
    /// option's class list, so the rule applies.
    #[test]
    fn test_nested_rule_in_variant_option_names_its_classes() {
        let doc = lower_src(".box { @variants { size { L { color: red; &:lang(ja) svg { width: 1px; } } } } }");
        let atomized = atomize(&doc);
        let c = &atomized.components[0];
        assert!(!c.base_classes.contains(&"box".to_string()), "{:?}", c.base_classes);
        let l = &c.variants["size"]["L"];
        assert_eq!(l.first().map(String::as_str), Some("box--size-L"), "{l:?}");
        assert!(atomized.nested_css_rules.iter().any(|r| r.css_selector.starts_with(".box--size-L")));
    }

    /// `ClassRefs` answers as a scan with `selector_references_class` over every selector
    /// would, for each class: boundaries, compound and descendant selectors, a dot in an
    /// attribute's value, non-ASCII and escaped names, the empty name and a trailing dot.
    #[test]
    fn class_refs_answer_as_the_scan_does() {
        let selectors = [
            ".button:hover .button-icon",
            ".a.b > .c_d",
            ".x-1:not(.y)",
            "a[href$=\".pdf\"]",
            ".café .caf",
            ".a\\:b",
            ".end.",
            "..dd",
            ".-lead",
            "#id .z9",
        ];
        let classes = [
            "button",
            "button-icon",
            "icon",
            "a",
            "b",
            "c",
            "c_d",
            "x",
            "x-1",
            "y",
            "pdf",
            "caf",
            "café",
            "a\\:b",
            "a\\",
            "end",
            "",
            "dd",
            "-lead",
            "lead",
            "z9",
            "id",
            "absent",
        ];
        for n in 0..=selectors.len() {
            let some = &selectors[..n];
            let refs = ClassRefs::new(some.iter().copied());
            for class in classes {
                let scan = some.iter().any(|s| selector_references_class(s, class));
                assert_eq!(refs.references(class), scan, "{class:?} in {some:?}");
            }
        }
        // the table reaches both answers on both paths
        let all = ClassRefs::new(selectors.iter().copied());
        assert!(all.references("button") && !all.references("icon"));
        assert!(all.references("café") && !all.references("absent"));
    }
}
