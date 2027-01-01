//! The order of a component's rules, as CSS reads a stylesheet: of two rules of equal
//! specificity, the one written later wins.
//!
//! A body (a component's, a variant option's or a compound variant's) is lists of declarations in
//! the order written: its own declarations, its state blocks, its nested rules, its at-rule
//! blocks. [`place`] gives each list its [`LayerKey`] in that order, so the dev build and
//! production settle every conflict inside a body as CSS would settle the same rules written in
//! the same order. A run of declarations is one list until a list of the same specificity is
//! written inside it: `padding: 1px; @media (…) { padding: 2px; } padding: 3px;` is three lists,
//! and the last wins wherever it applies.
//!
//! `@compose` puts what the composed component writes, its state blocks and nested rules too,
//! where the `@compose` is written. The composed component keeps its own rules, a compose depth
//! below, and its element carries both classes; where something the composer's element gets before
//! a composed declaration would beat it by its layer (the composer's own, or an earlier composed
//! component's), the composer writes the composed declaration again, in its own layers, where its
//! `@compose` is ([`compose_copies`]).

use crate::ast::{Property, PseudoSelectorBlock, Span};
use crate::atomize::{same_element_suffix, state_suffix};
use crate::chains::DeclFacts;
use crate::guards::{states, together, ComposedState, Container, GuardPlan, ListRef};
use crate::layers::{covers, live_declarations, renamed, specificity, LayerKey, Role, Spec, Tier, LONGHAND};
use crate::lower::{ResolvedAtBlock, ResolvedComponent, ResolvedCompound, ResolvedNestedCssRule, ResolvedOption};
use crate::module_loader::ImportRegistry;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// What one body holds: its declarations, state blocks, nested rules and at-rule blocks, each at-rule
/// block holding the first three.
pub(crate) struct Body<'c, 'a> {
    pub props: &'c [Property<'a>],
    pub states: &'c [PseudoSelectorBlock<'a>],
    pub nested: &'c [ResolvedNestedCssRule<'a>],
    pub at_blocks: &'c [ResolvedAtBlock<'a>],
}

impl<'c, 'a> Body<'c, 'a> {
    pub fn of_component(c: &'c ResolvedComponent<'a>) -> Self {
        Body { props: &c.base_properties, states: &c.pseudo_blocks, nested: &c.nested_css_rules, at_blocks: &c.media_queries }
    }

    pub fn of_option(o: &'c ResolvedOption<'a>) -> Self {
        Body { props: &o.properties, states: &o.conditional_blocks, nested: &o.nested_css_rules, at_blocks: &o.media_queries }
    }

    pub fn of_compound(x: &'c ResolvedCompound<'a>) -> Self {
        Body { props: &x.properties, states: &x.conditional_blocks, nested: &x.nested_css_rules, at_blocks: &x.media_queries }
    }

    /// The declarations of the body (`None`) or of its at-rule block `mi`.
    pub fn props(&self, mi: Option<usize>) -> &'c [Property<'a>] {
        mi.map_or(self.props, |m| &self.at_blocks[m].properties)
    }

    pub fn states(&self, mi: Option<usize>) -> &'c [PseudoSelectorBlock<'a>] {
        mi.map_or(self.states, |m| &self.at_blocks[m].pseudo_blocks)
    }

    pub fn nested(&self, mi: Option<usize>) -> &'c [ResolvedNestedCssRule<'a>] {
        mi.map_or(self.nested, |m| &self.at_blocks[m].nested_css_rules)
    }

    /// Whether a declaration of the body, or of a rule in it, is `!important`.
    pub fn has_important(&self) -> bool {
        (0..self.at_blocks.len()).map(Some).chain([None]).any(|mi| {
            let states = self.states(mi).iter().flat_map(|b| &b.properties);
            let nested = self.nested(mi).iter().flat_map(|r| &r.properties);
            self.props(mi).iter().chain(states).chain(nested).any(|p| p.important)
        })
    }

    /// The at-rules around what's in at-rule block `mi`, none for the body's own.
    pub fn at(&self, mi: Option<usize>) -> &'c [&'a str] {
        mi.map_or(&[], |m| &self.at_blocks[m].at)
    }
}

/// One list of a body, in the body (`mi: None`) or in its at-rule block `mi`.
pub(crate) enum What<'a> {
    /// Declarations of the body's own selector, written together.
    Decls { mi: Option<usize>, props: Vec<Property<'a>> },
    /// State block `bi`.
    State { mi: Option<usize>, bi: usize },
    /// Nested rule `ri`.
    Nested { mi: Option<usize>, ri: usize },
    /// Composed rule `k` of the body's [`compose_copies`], where its `@compose` is written.
    Copy(usize),
}

pub(crate) struct Placed<'a> {
    pub key: LayerKey,
    pub what: What<'a>,
}

/// Where a component's own lists sit: [`Role::Own`] before its `@variants` block (the first
/// option or compound written), [`Role::After`] after it.
pub(crate) fn role_at(c: &ResolvedComponent<'_>) -> impl Fn(usize) -> Role {
    let options = c.variants.values().flat_map(|g| g.values().map(|o| o.span.start));
    let variants = options.chain(c.compound_variants.iter().map(|x| x.span.start)).min();
    move |pos| if variants.is_some_and(|v| pos > v) { Role::After } else { Role::Own }
}

/// A body's lists in the order written, each with its layer key: `rank` the compose depth, the
/// role from `role_at` (by where the list is written), the position counted per role and
/// specificity. `lead` is the body's selector as the dev build writes it (`.button`,
/// `.button--size-l`). `copies` are the composed rules the body writes again ([`compose_copies`]), in
/// order: each is a list of its own where its `@compose` is written. An empty body still has its
/// declarations' list, first.
pub(crate) fn place<'a>(
    body: &Body<'_, 'a>,
    lead: &str,
    rank: u32,
    role_at: impl Fn(usize) -> Role,
    copies: &[Copied<'_>],
) -> Vec<Placed<'a>> {
    enum Ev {
        Decl(Option<usize>, usize),
        State(Option<usize>, usize),
        Nested(Option<usize>, usize),
        Copy(usize),
    }
    let mut evs: Vec<(usize, Ev)> = Vec::new();
    for mi in std::iter::once(None).chain((0..body.at_blocks.len()).map(Some)) {
        evs.extend(body.props(mi).iter().enumerate().map(|(j, p)| (p.span.start, Ev::Decl(mi, j))));
        evs.extend(body.states(mi).iter().enumerate().map(|(bi, b)| (b.span.start, Ev::State(mi, bi))));
        // A nested rule with nothing of its own takes no place, so no layer: one whose at-rule
        // blocks the parser lifted beside it (`> li { @media (…) { … } }`), or one written empty.
        // Placed, it would be an empty rule in dev and an empty `@layer …{}` in production.
        evs.extend(
            body.nested(mi)
                .iter()
                .enumerate()
                .filter(|(_, r)| !r.properties.is_empty() || !r.composed.is_empty())
                .map(|(ri, r)| (r.span.start, Ev::Nested(mi, ri))),
        );
    }
    evs.extend(copies.iter().enumerate().map(|(k, m)| (m.pos, Ev::Copy(k))));
    evs.sort_by_key(|(pos, _)| *pos);

    let lead_spec = specificity(lead);
    // per role and specificity: the next position, and the list that took the last one
    let mut next: HashMap<(Role, Spec), u32> = HashMap::new();
    let mut last: HashMap<(Role, Spec), usize> = HashMap::new();
    // per declaration list (the body's, an at-rule block's): its open run, an index into `out`
    let mut open: HashMap<Option<usize>, usize> = HashMap::new();
    let mut out: Vec<Placed<'a>> = Vec::new();
    let push = |out: &mut Vec<Placed<'a>>,
                next: &mut HashMap<(Role, Spec), u32>,
                last: &mut HashMap<(Role, Spec), usize>,
                role: Role,
                spec: Spec,
                what: What<'a>| {
        let n = next.entry((role, spec)).or_insert(0);
        let sub = *n;
        *n += 1;
        last.insert((role, spec), out.len());
        out.push(Placed { key: LayerKey { spec, tier: Tier::Component { rank, role, sub }, width: LONGHAND }, what });
    };
    if body.props.is_empty() {
        push(&mut out, &mut next, &mut last, role_at(0), lead_spec, What::Decls { mi: None, props: Vec::new() });
    }
    for (pos, ev) in evs {
        let role = role_at(pos);
        match ev {
            Ev::Decl(mi, j) => {
                let prop = body.props(mi)[j].clone();
                // a run goes on until a list of its specificity is written inside it
                if let Some(&i) = open.get(&mi)
                    && last.get(&(role, lead_spec)) == Some(&i)
                    && let What::Decls { props, .. } = &mut out[i].what
                {
                    props.push(prop);
                    continue;
                }
                open.insert(mi, out.len());
                push(&mut out, &mut next, &mut last, role, lead_spec, What::Decls { mi, props: vec![prop] });
            }
            Ev::State(mi, bi) => {
                let spec = specificity(&format!("{lead}{}", state_suffix(body.states(mi)[bi].selector)));
                push(&mut out, &mut next, &mut last, role, spec, What::State { mi, bi });
            }
            Ev::Nested(mi, ri) => {
                let spec = specificity(&body.nested(mi)[ri].css_selector);
                push(&mut out, &mut next, &mut last, role, spec, What::Nested { mi, ri });
            }
            Ev::Copy(k) => {
                let spec = specificity(&copies[k].selector(lead));
                push(&mut out, &mut next, &mut last, role, spec, What::Copy(k));
            }
        }
    }
    out
}

/// A selector cut where it names the class it's written in, so it can be written in another:
/// `.button:hover > .icon` is `["", ":hover > .icon"]`. `["", ""]` is the class alone.
type Around<S> = Vec<S>;

/// A declaration a component's element gets by the component's base, its own or a composed one,
/// as a composer of the component weighs it. `!important` ones aren't among them: they're unlayered.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Fact<S> {
    /// The layer its rule sits in.
    key: LayerKey,
    /// The at-rules around its rule, outermost first.
    at: Vec<S>,
    /// Which at-rule block of the component it's written in, by number, if in one: a composed
    /// component's are numbered past the component's own.
    at_block: Option<usize>,
    around: Around<S>,
    /// The `:not()` its state block has after it ([`crate::guards`]), empty for none.
    guard: String,
    prop: S,
    value: S,
}

impl Fact<String> {
    fn lent(&self) -> Fact<&str> {
        Fact {
            key: self.key,
            at: self.at.iter().map(String::as_str).collect(),
            at_block: self.at_block,
            around: self.around.iter().map(String::as_str).collect(),
            guard: self.guard.clone(),
            prop: &self.prop,
            value: &self.value,
        }
    }
}

impl<'x> Fact<&'x str> {
    pub fn owned(&self) -> Fact<String> {
        let own = |l: &[&str]| l.iter().map(|s| s.to_string()).collect();
        Fact {
            key: self.key,
            at: own(&self.at),
            at_block: self.at_block,
            around: own(&self.around),
            guard: self.guard.clone(),
            prop: self.prop.to_string(),
            value: self.value.to_string(),
        }
    }

    /// Whether `later`, written after this one, leaves nothing of it in effect: it selects the same,
    /// applies wherever this one does, and sets all this one sets.
    fn replaced_by(&self, later: &Self) -> bool {
        later.around == self.around
            && (later.guard.is_empty() || later.guard == self.guard)
            && later.at.iter().all(|a| self.at.contains(a))
            && covers(later.prop, self.prop)
    }

    /// What follows the class in its selector, where that is the class's own element: `:hover`.
    fn on_element(&self) -> Option<&'x str> {
        match self.around[..] {
            ["", rest] if rest.is_empty() || same_element_suffix(rest, "").is_some() => Some(rest),
            _ => None,
        }
    }

    /// The one state of the element its rule is under, if it's a state block's.
    fn state(&self) -> Option<&'x str> {
        self.on_element().filter(|rest| states(rest).is_some_and(|s| s.len() == 1))
    }

    /// What it sets, and in which states of the element.
    fn says(&self) -> DeclFacts {
        DeclFacts::new(self.prop, &format!("{}{}", self.on_element().unwrap_or(""), self.guard))
    }

    /// Whether the two say the same of the same elements.
    fn same(&self, other: &Self) -> bool {
        self.prop == other.prop
            && self.value == other.value
            && self.around == other.around
            && self.guard == other.guard
            && self.at == other.at
    }
}

/// `selector` cut where it names `class` (`.button`, `.button--size-l`), outside quotes.
pub(crate) fn cut<'x>(selector: &'x str, class: &str) -> Vec<&'x str> {
    let continues = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '\\') || !c.is_ascii();
    let b = selector.as_bytes();
    let (mut out, mut from, mut i, mut quote) = (Vec::new(), 0, 0, None);
    while i < b.len() {
        match (quote, b[i]) {
            (_, b'\\') => i += 1,
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, q @ (b'"' | b'\'')) => quote = Some(q),
            (None, b'.') if selector[i..].starts_with(class) && !selector[i + class.len()..].starts_with(continues) => {
                out.push(&selector[from..i]);
                i += class.len();
                from = i;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(&selector[from..]);
    out
}

/// A rule of a composed component, or the part of one, that its composer writes again where the
/// `@compose` naming the component is: something the composer's element gets before it would
/// otherwise beat it by its layer.
#[derive(Clone, Debug)]
pub(crate) struct Copied<'x> {
    /// Where the `@compose` token is written in the composer.
    pub pos: usize,
    pub at: Vec<&'x str>,
    around: Around<&'x str>,
    /// The `:not()` after its selector, empty for none.
    pub guard: String,
    pub props: Vec<Property<'x>>,
}

impl Copied<'_> {
    /// Its selector in the composer, without its guard: `lead` as in [`place`].
    pub fn selector(&self, lead: &str) -> String {
        self.around.join(lead)
    }
}

/// The composed rules a component writes again: its base's, and each variant option's.
#[derive(Clone, Debug, Default)]
pub(crate) struct Copies<'x> {
    /// Its guards, for a component that composes: they count the states it composes.
    plan: Option<GuardPlan>,
    pub base: Vec<Copied<'x>>,
    /// By variant group and option, in definition order; empty where no option composes.
    options: Vec<Vec<Vec<Copied<'x>>>>,
}

impl<'x> Copies<'x> {
    /// The guards of `c`, the component these are of.
    pub fn plan(&self, c: &ResolvedComponent<'_>) -> Cow<'_, GuardPlan> {
        self.plan.as_ref().map_or_else(|| Cow::Owned(GuardPlan::build(c, &[])), Cow::Borrowed)
    }

    /// Those of option `oi` of variant group `gi`.
    pub fn option(&self, gi: usize, oi: usize) -> &[Copied<'x>] {
        self.options.get(gi).map_or(&[], |group| &group[oi])
    }
}

/// Whose class lists [`compose_copies`] settles.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Build {
    /// Every class a component composes, by name, each with all its rules.
    Dev,
    /// Atoms, without those a later one replaces ([`crate::atomize`]).
    Prod,
}

/// What [`compose_copies`] works out.
pub(crate) struct Composed<'x> {
    /// By component, the composed rules it writes again.
    pub copies: Vec<Copies<'x>>,
    /// By name, what a composed component's element gets, for its composers in other files.
    pub facts: HashMap<&'x str, Vec<Fact<&'x str>>>,
}

/// A body of a component, with what its selectors are written with ([`place`]).
struct Part<'c, 'x> {
    container: Container,
    body: Body<'c, 'x>,
    lead: String,
    /// The `@compose` tokens written in it, and where each is.
    composed: &'c [String],
    compose_spans: Option<&'c HashMap<String, Span>>,
}

/// The declarations of a body in the order written, each with where that is, in the layers
/// [`place`] gives them, `copies` among them.
fn written<'x>(
    part: &Part<'x, 'x>,
    plan: &GuardPlan,
    rank: u32,
    role_at: &dyn Fn(usize) -> Role,
    copies: &[Copied<'x>],
) -> Vec<(usize, Fact<&'x str>)> {
    let body = &part.body;
    let mut out: Vec<(usize, Fact<&'x str>)> = Vec::new();
    let mut add = |pos: usize, key: LayerKey, (at, at_block): (&[&'x str], Option<usize>), around: &[&'x str], guard: &str, p: &Property<'x>| {
        if !p.important {
            let (at, around, guard) = (at.to_vec(), around.to_vec(), guard.to_string());
            let fact = Fact { key, at, at_block, around, guard, prop: p.key, value: p.value };
            out.push((pos, fact));
        }
    };
    for p in place(body, &part.lead, rank, role_at, copies) {
        match p.what {
            What::Decls { mi, props } => {
                for q in live_declarations(&props) {
                    add(q.span.start, p.key, (body.at(mi), mi), &["", ""], "", q);
                }
            }
            What::State { mi, bi } => {
                let block = &body.states(mi)[bi];
                let around = ["", state_suffix(block.selector)];
                let rules = plan.split(ListRef::new(part.container, mi), bi, block);
                let rules = rules.unwrap_or_else(|| vec![(String::new(), block.properties.clone())]);
                for (guard, props) in &rules {
                    for q in live_declarations(props) {
                        add(block.span.start, p.key, (body.at(mi), mi), &around, guard, q);
                    }
                }
            }
            What::Nested { mi, ri } => {
                let rule = &body.nested(mi)[ri];
                let around = cut(&rule.css_selector, &part.lead);
                for q in live_declarations(&rule.properties) {
                    add(rule.span.start, p.key, (body.at(mi), mi), &around, "", q);
                }
            }
            What::Copy(k) => {
                let m = &copies[k];
                for q in &m.props {
                    add(m.pos, p.key, (&m.at, None), &m.around, &m.guard, q);
                }
            }
        }
    }
    out.sort_by_key(|(pos, _)| *pos);
    out
}

/// A declaration a component's element gets, where it reads in the component.
struct Entry<'x> {
    container: Container,
    role: Role,
    pos: usize,
    /// For a composed one, which `@compose` token of the component it comes by.
    token: Option<usize>,
    /// Whether the component writes it again.
    copied: bool,
    /// The guard the component's state order gives a composed one, if it does: it's for the copy.
    guard: Option<String>,
    /// Its rule, in the layer that beats what's before it: the component's own, or, while
    /// `copied` is false, the composed component's.
    fact: Fact<&'x str>,
    /// The layer the composed component gives it.
    from: LayerKey,
    spec: Spec,
    says: DeclFacts,
    /// Whether its rule selects the component's own element, not another by it.
    element: bool,
}

impl<'x> Entry<'x> {
    fn new(part: &Part, role: Role, pos: usize, token: Option<usize>, fact: Fact<&'x str>) -> Self {
        let rest = fact.on_element();
        // A composed state or nested rule reads as the option's own: `.x--size-l:hover`.
        let spec = match (token, part.container) {
            (Some(_), Container::Option(..)) => specificity(&fact.around.join(&part.lead)),
            _ => fact.key.spec,
        };
        Entry {
            container: part.container,
            role,
            pos,
            token,
            copied: false,
            guard: None,
            from: fact.key,
            spec,
            says: fact.says(),
            element: rest.is_some(),
            fact,
        }
    }

    /// Whether this one and `other` can set one value of one element at once, differently. One of the
    /// component's element and one of another by it (`& > *`) count as never doing so.
    fn conflicts(&self, other: &Self) -> bool {
        self.element == other.element
            && together(self.container, other.container)
            && self.says.overlaps(&other.says)
            && !(self.element && self.says.apart(&other.says))
            && !self.fact.same(&other.fact)
            && !(self.fact.value == other.fact.value && renamed(self.fact.prop, other.fact.prop))
    }

    /// Whether the layers let this one, which reads before `later`, beat it. A composed component
    /// settles its own declarations. In production, of two composed components' declarations at one
    /// compose depth, the option's wins over the base's ([`crate::chains`]), whatever their layers:
    /// between two parts of the component, the depth alone has to decide. Production also leaves an
    /// atom out of a class list where a later one of the list, as deep or less, replaces it.
    fn beats(&self, later: &Self, build: Build) -> bool {
        let left_out = build == Build::Prod
            && self.token.is_some()
            && !self.copied
            && self.element
            && self.container == later.container
            && self.fact.key.depth() <= later.fact.key.depth()
            && self.fact.replaced_by(&later.fact);
        if left_out {
            false
        } else if self.container == later.container && self.token == later.token {
            self.copied
        } else {
            self.over(later)
        }
    }

    /// Whether this one's layer isn't below `other`'s, as [`Self::beats`] has it.
    fn over(&self, other: &Self) -> bool {
        if self.container == other.container {
            self.fact.key >= other.fact.key
        } else {
            self.fact.key.depth() >= other.fact.key.depth()
        }
    }
}

/// For every component, the composed rules it writes again where its `@compose` is, and what a
/// composer of it is to weigh. A component's element gets, in the order they read, its own
/// declarations and, where each `@compose` is, all the composed component's: of its base, its state
/// blocks, its nested rules and its at-rule blocks. A composed one that something earlier would beat
/// by its layer (the composer's own, a depth above; an earlier composed component's, at a depth or
/// position above, or in the same layer of a sheet that may load later) is written again in the
/// composer's layers, so it wins where it applies, and what reads after it still beats it.
///
/// A component reads in this order: what it writes before its `@variants`, its variant groups in
/// definition order, its compounds, and what it writes after `@variants`. Specificity comes first,
/// as [`place`] gives it: a state composed in an option counts as the option's own.
///
/// The component's order of states ([`crate::guards`]) counts the states it composes. A composed
/// declaration it guards is written again with the guard, and its own rule stays below without one:
/// where the guard holds it back, every composed one before it has to beat that rule too.
///
/// `all` gives every component's facts, for files not read yet; otherwise those of the components
/// composed here.
///
/// `over` are the components the app puts over others ([`crate::uses`]). In dev the element of one
/// carries the classes it composes too, whose rules may sit under those of the class it's put over: it
/// writes all it composes again. In production the plan orders what they set ([`crate::chains`]).
pub(crate) fn compose_copies<'x>(
    components: &'x [ResolvedComponent<'x>],
    ranks: &[u32],
    imports: Option<&'x ImportRegistry>,
    over: &HashSet<Arc<str>>,
    all: bool,
    build: Build,
) -> Composed<'x> {
    let index: HashMap<&str, usize> = components.iter().enumerate().map(|(i, c)| (c.scoped_name.as_str(), i)).collect();
    let tokens_of = |c: &'x ResolvedComponent<'x>| {
        c.base_composed.iter().chain(c.variants.values().flat_map(|g| g.values()).flat_map(|o| &o.composed))
    };
    let composed: HashSet<&str> = components.iter().flat_map(tokens_of).map(String::as_str).collect();
    let mut order: Vec<usize> = (0..components.len()).collect();
    order.sort_by_key(|&i| ranks[i]);
    let mut copies: Vec<Copies<'x>> = vec![Copies::default(); components.len()];
    let mut facts: HashMap<&'x str, Vec<Fact<&'x str>>> = HashMap::new();
    for i in order {
        let c = &components[i];
        let composes = tokens_of(c).next().is_some();
        let exported = all || composed.contains(c.scoped_name.as_str());
        if !composes && !exported {
            continue;
        }
        let rank = ranks[i];
        let lead = format!(".{}", c.scoped_name);
        let base = Part {
            container: Container::Base,
            body: Body::of_component(c),
            lead,
            composed: &c.base_composed,
            compose_spans: Some(&c.compose_spans),
        };
        let base_role = role_at(c);
        if composes {
            let mut parts = vec![base];
            for (gi, group) in c.variants.values().enumerate() {
                for (oi, o) in group.values().enumerate() {
                    parts.push(Part {
                        container: Container::Option(gi, oi),
                        body: Body::of_option(o),
                        lead: format!(".{}", o.scoped_class),
                        composed: &o.composed,
                        compose_spans: Some(&o.compose_spans),
                    });
                }
            }
            for (xi, x) in c.compound_variants.iter().enumerate() {
                parts.push(Part {
                    container: Container::Compound(xi),
                    body: Body::of_compound(x),
                    lead: format!(".{}", x.scoped_class),
                    composed: &[],
                    compose_spans: None,
                });
            }
            // what each part's tokens put on the element, with which token it is and where that's written
            let mut got: Vec<Vec<(usize, usize, Fact<&'x str>)>> = Vec::new();
            let mut token = 0;
            // each composed at-rule block (its token's, by its number there) numbered past the parts' own
            let own_blocks = parts.iter().map(|p| p.body.at_blocks.len()).max().unwrap_or(0);
            let mut blocks: HashMap<(usize, usize), usize> = HashMap::new();
            for part in &parts {
                let mut of_part = Vec::new();
                for (k, t) in part.composed.iter().enumerate() {
                    token += 1;
                    if part.composed[..k].contains(t) {
                        continue;
                    }
                    let pos = part.compose_spans.and_then(|at| at.get(t)).map_or(0, |s| s.start);
                    let of_token: Option<Vec<Fact<&'x str>>> = match index.contains_key(t.as_str()) {
                        true => facts.get(t.as_str()).cloned(),
                        false => imports.and_then(|r| r.facts(build).get(t.as_str())).map(|l| l.iter().map(Fact::lent).collect()),
                    };
                    for mut f in of_token.unwrap_or_default() {
                        let next = own_blocks + blocks.len();
                        f.at_block = f.at_block.map(|b| *blocks.entry((token, b)).or_insert(next));
                        of_part.push((token, pos, f));
                    }
                }
                got.push(of_part);
            }
            let mut under_states: Vec<ComposedState<'x>> = Vec::new();
            let mut n = 0;
            for (part, of_part) in parts.iter().zip(&got) {
                for (_, pos, f) in of_part {
                    if let Some(state) = f.state() {
                        let prop = Property { key: f.prop, value: f.value, important: false, span: Span { start: *pos, end: *pos } };
                        under_states.push(ComposedState {
                            n,
                            container: part.container,
                            at_block: f.at_block,
                            pos: *pos,
                            at: f.at.clone(),
                            state,
                            prop,
                        });
                    }
                    n += 1;
                }
            }
            let plan = GuardPlan::build(c, &under_states);
            let mut entries: Vec<Entry<'x>> = Vec::new();
            let mut n = 0;
            for (part, of_part) in parts.iter().zip(got) {
                let role = |pos: usize| match part.container {
                    Container::Base => base_role(pos),
                    Container::Option(gi, _) => Role::Variant(gi as u32),
                    Container::Compound(xi) => Role::Compound(xi as u32),
                };
                for (pos, fact) in written(part, &plan, rank, &role, &[]) {
                    entries.push(Entry::new(part, role(pos), pos, None, fact));
                }
                for (token, pos, f) in of_part {
                    entries.push(Entry { guard: plan.composed(n), ..Entry::new(part, role(pos), pos, Some(token), f) });
                    n += 1;
                }
            }
            // as the component reads, then as the cascade orders that: by specificity first
            entries.sort_by_key(|e| (e.role, e.pos));
            let own = |e: &Entry, n: usize| LayerKey {
                spec: e.spec,
                tier: Tier::Component { rank, role: e.role, sub: n as u32 },
                width: LONGHAND,
            };
            let reads: Vec<LayerKey> = entries.iter().enumerate().map(|(n, e)| own(e, n)).collect();
            let mut by: Vec<usize> = (0..entries.len()).collect();
            by.sort_by_key(|&n| reads[n]);
            let put_over = build == Build::Dev && over.contains(c.scoped_name.as_str());
            let mut again: Vec<bool> = entries.iter().map(|e| put_over && e.token.is_some()).collect();
            for (k, &n) in by.iter().enumerate().filter(|(_, n)| entries[**n].guard.is_some()) {
                again[n] = true;
                for &q in by[..k].iter().filter(|q| entries[**q].token.is_some()) {
                    again[q] |= entries[n].over(&entries[q]) && entries[n].conflicts(&entries[q]);
                }
            }
            for e in &mut entries {
                if let Some(guard) = &e.guard {
                    e.fact.guard += guard;
                    e.says = e.fact.says();
                }
            }
            for (k, &n) in by.iter().enumerate() {
                let e = &entries[n];
                let written_again = e.token.is_some()
                    && (again[n] || by[..k].iter().any(|&q| entries[q].beats(e, build) && entries[q].conflicts(e)))
                    // one that something later replaces wherever it applies needn't win
                    && !by[k + 1..].iter().any(|&y| {
                        let y = &entries[y];
                        (y.container == e.container || y.container == Container::Base) && e.fact.replaced_by(&y.fact)
                    });
                if e.token.is_none() || written_again {
                    entries[n].copied = written_again;
                    entries[n].fact.key = reads[n];
                }
            }
            copies[i] = copied(&entries, c);
            if exported {
                // as the component reads: what it writes in the layers it writes it in, and a composed
                // one that isn't written again in its own
                let own = written(&parts[0], &plan, rank, &base_role, &copies[i].base);
                let read = entries.iter().filter(|e| e.container == Container::Base).map(|e| {
                    let written = own.iter().find(|(pos, f)| *pos == e.pos && f.same(&e.fact));
                    let key = written.filter(|_| e.token.is_none() || e.copied).map_or(e.fact.key, |(_, f)| f.key);
                    Fact { key, ..e.fact.clone() }
                });
                facts.insert(c.scoped_name.as_str(), live(read.collect()));
            }
            copies[i].plan = Some(plan);
        } else {
            facts.insert(c.scoped_name.as_str(), live(written(&base, &GuardPlan::build(c, &[]), rank, &base_role, &[]).into_iter().map(|(_, f)| f).collect()));
        }
    }
    Composed { copies, facts }
}

/// The declarations some later one doesn't replace, in the order they read. One in a state stays: a
/// composer's order of states can hold the later one back ([`crate::guards`]).
fn live(read: Vec<Fact<&str>>) -> Vec<Fact<&str>> {
    let dead: Vec<bool> = (0..read.len())
        .map(|n| read[n].state().is_none() && read[n + 1..].iter().any(|later| read[n].replaced_by(later)))
        .collect();
    read.into_iter().zip(dead).filter(|(_, dead)| !dead).map(|(f, _)| f).collect()
}

/// The entries a component writes again, as rules: those of one composed rule, side by side, are one.
fn copied<'x>(entries: &[Entry<'x>], c: &ResolvedComponent<'_>) -> Copies<'x> {
    let mut out = Copies { plan: None, base: Vec::new(), options: c.variants.values().map(|g| vec![Vec::new(); g.len()]).collect() };
    let mut last: Option<&Entry> = None;
    for e in entries.iter().filter(|e| e.copied) {
        let list = match e.container {
            Container::Option(gi, oi) => &mut out.options[gi][oi],
            _ => &mut out.base,
        };
        let f = &e.fact;
        let prop = Property { key: f.prop, value: f.value, important: false, span: Span { start: e.pos, end: e.pos } };
        let one = last.is_some_and(|l| {
            (l.token, l.from) == (e.token, e.from) && (&l.fact.at, &l.fact.around, &l.fact.guard) == (&f.at, &f.around, &f.guard)
        });
        match list.last_mut().filter(|_| one) {
            Some(rule) => rule.props.push(prop),
            None => list.push(Copied { pos: e.pos, at: f.at.clone(), around: f.around.clone(), guard: f.guard.clone(), props: vec![prop] }),
        }
        last = Some(e);
    }
    out
}
