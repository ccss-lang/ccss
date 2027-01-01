//! `:not()` guards for state blocks, generated from the order an author writes them in: a later
//! state block wins over an earlier one where both match, CSS's own meaning at equal specificity,
//! so the order already declares what a guard says. Across lists (G3) a component has one state
//! order, which holds inside its variant options too (otherwise an author repeats a base state
//! inside each option where the base's block should win).
//!
//! A *state block* names one state: one pseudo-class or attribute selector after `&` (`&:hover`,
//! `&[data-pressed]`). A block naming two or more (`&[data-a][data-b]`) wins over one naming
//! fewer by specificity (G2) and is neither ranked nor guarded; a block naming a pseudo-element
//! styles another element and stays out too.
//!
//! **The state order.** A *scope* is an at-rule context (none, or the at-rules around a block,
//! outermost first) together with either the base and its variant options, or one `@compound`.
//! Each list of state blocks written together (a block's own, or one of its at-rule blocks')
//! ranks every two of them: the later wins where both match. A scope's order is every such
//! ranking, closed transitively. Two lists that rank a pair both ways, each where its two blocks
//! set one property to different values, are a compile error ([`conflicts`]).
//!
//! **The guards** ([`GuardPlan`]):
//! - G1, one list: an earlier state block is guarded by each later one, for the properties both
//!   set to different values (`&[data-hovered]:not([data-pressed])`); its other properties stay
//!   unguarded, so its rule splits.
//! - G3, across lists of one scope that can apply together (the base with any option; options of
//!   different variant groups): where the scope's order ranks the pair against the cascade (the
//!   base's state above an option's, or an earlier group's above a later one's), the block the
//!   cascade would let win is guarded by the other. Where the order agrees with the cascade, or
//!   doesn't rank the pair, the layers settle it. A guard naming another option's
//!   state names that option's class too (`:not(.button--tone-quiet[data-pressed])`), which the
//!   production build then keeps in the option's class list.
//! - What a component composes counts as its own, written where the `@compose` is
//!   ([`ComposedState`]): a composed state ranks and is ranked, and a composed declaration is
//!   guarded in the copy the component writes of it ([`crate::order::compose_copies`]). Where a
//!   composed state would make the order go both ways, the component's own lists decide, and it's
//!   no error: the composed component may be written elsewhere, for others too.
//! - G4: nothing is guarded across at-rule contexts or against a `@compound`, whose blocks win
//!   over its options' by their layers.
//!
//! A guard adds its argument's specificity. The layer key is computed from the selector without
//! it, so a rule keeps its layer; an `!important` declaration, which sits outside the layers, is
//! guarded with `:where(:not(…))` so its specificity doesn't change either. So is every guard in
//! dev, where rules of one layer count by specificity, then by position.

use crate::ast::{Property, PseudoSelectorBlock, Span};
use crate::layers::live_declarations;
use crate::lower::ResolvedComponent;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Where a list of state blocks sits in its component.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Container {
    Base,
    /// A variant option: (group index, option index), in definition order.
    Option(usize, usize),
    /// A `@compound`, by index.
    Compound(usize),
}

/// One list of state blocks written together: a container's own, or those of one of its
/// at-rule blocks (by index in its `media_queries`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ListRef {
    pub container: Container,
    pub at_block: Option<usize>,
}

impl ListRef {
    pub fn new(container: Container, at_block: Option<usize>) -> Self {
        ListRef { container, at_block }
    }
}

const LEGACY_ELEMENTS: [&str; 4] = [":before", ":after", ":first-line", ":first-letter"];

/// The states a state block's selector names (`&[data-a]:hover` → `[data-a]`, `:hover`), or
/// `None` when it names a pseudo-element or something else than states.
pub fn states(selector: &str) -> Option<Vec<&str>> {
    let s = selector.trim();
    let s = s.strip_prefix('&').unwrap_or(s);
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let start = i;
        match b[i] {
            b'[' => i += s[i..].find(']')? + 1,
            b':' => {
                if b.get(i + 1) == Some(&b':') {
                    return None;
                }
                i += 1;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'-' || b[i] == b'_') {
                    i += 1;
                }
                if i == start + 1 {
                    return None;
                }
            }
            _ => return None,
        }
        let seg = &s[start..i];
        if LEGACY_ELEMENTS.iter().any(|e| e.eq_ignore_ascii_case(seg)) {
            return None;
        }
        out.push(seg);
    }
    (!out.is_empty()).then_some(out)
}

/// `[name=value]` → (name, value), quotes dropped; `None` for other attribute selectors.
fn attr_equals(s: &str) -> Option<(&str, &str)> {
    let inner = s.strip_prefix('[')?.strip_suffix(']')?;
    let eq = inner.find('=')?;
    let name = inner[..eq].trim();
    if name.ends_with(['~', '|', '^', '$', '*']) {
        return None;
    }
    let v = inner[eq + 1..].trim();
    let v = v.strip_suffix(" i").or_else(|| v.strip_suffix(" s")).unwrap_or(v).trim();
    let v = v.trim_matches(|c| c == '"' || c == '\'');
    Some((name, v))
}

/// Two states that can't both hold: one attribute with two values, or a pair of opposite
/// pseudo-classes. They need no rank.
pub fn exclusive(a: &str, b: &str) -> bool {
    if let (Some((an, av)), Some((bn, bv))) = (attr_equals(a), attr_equals(b)) {
        return an == bn && av != bv;
    }
    const OPPOSITE: [(&str, &str); 7] = [
        (":enabled", ":disabled"),
        (":valid", ":invalid"),
        (":user-valid", ":user-invalid"),
        (":required", ":optional"),
        (":read-only", ":read-write"),
        (":in-range", ":out-of-range"),
        (":link", ":visited"),
    ];
    let (a, b) = (a.to_ascii_lowercase(), b.to_ascii_lowercase());
    OPPOSITE.iter().any(|(x, y)| (a == *x && b == *y) || (a == *y && b == *x))
}

/// A declaration a component composes under one state: in the state order it counts as written where
/// the `@compose` is, in the list around it, or, under at-rules, in a list of its own there.
pub(crate) struct ComposedState<'a> {
    /// What [`GuardPlan::composed`] calls it.
    pub n: usize,
    pub container: Container,
    /// Which at-rule block of a composed component's it's in, if it's in one: a list of its own,
    /// numbered past the container's at-rule blocks.
    pub at_block: Option<usize>,
    /// Where the `@compose` is written.
    pub pos: usize,
    pub at: Vec<&'a str>,
    /// Its state, as [`states`] gives one.
    pub state: &'a str,
    pub prop: Property<'a>,
}

/// A single-state block of one list.
struct Entry<'c, 'a> {
    list: ListRef,
    idx: usize,
    /// Its [`ComposedState::n`], for a composed declaration (its `idx` then says nothing).
    composed: Option<usize>,
    pos: usize,
    rank: Rank,
    state: &'a str,
    props: Vec<&'c Property<'a>>,
}

/// Where the cascade puts a list among a scope's: an option above the base, a later variant
/// group above an earlier one, a later at-rule block above an earlier one with the same at-rules.
/// The container's place, then the at-rule block's, by where it's written.
type Rank = (usize, usize, usize);

fn rank(l: ListRef, pos: usize) -> Rank {
    let c = match l.container {
        Container::Base => 0,
        Container::Option(g, _) => 1 + g,
        Container::Compound(_) => 0,
    };
    l.at_block.map_or((c, 0, 0), |i| (c, 1 + pos, i))
}

/// The properties two blocks both set to different values (or one `!important` and not the other).
fn differ<'a>(x: &[&Property<'a>], y: &[&Property<'a>]) -> Vec<&'a str> {
    let mut out: Vec<&'a str> = x
        .iter()
        .filter(|p| y.iter().any(|q| q.key == p.key && (q.value.trim() != p.value.trim() || q.important != p.important)))
        .map(|p| p.key)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

type Scope = (Vec<String>, Option<usize>);

/// Every list of state blocks in a component, with where it's written (an at-rule block's), its
/// at-rule context and scope (`None` for the base and its options, `Some(x)` for `@compound` x).
fn lists<'c, 'a>(c: &'c ResolvedComponent<'a>) -> Vec<(ListRef, usize, Scope, &'c [PseudoSelectorBlock<'a>])> {
    let at = |v: &[&str]| v.iter().map(|s| s.trim().to_string()).collect::<Vec<_>>();
    let mut out = Vec::new();
    out.push((ListRef::new(Container::Base, None), 0, (vec![], None), &c.pseudo_blocks[..]));
    for (mi, mq) in c.media_queries.iter().enumerate() {
        out.push((ListRef::new(Container::Base, Some(mi)), mq.span.start, (at(&mq.at), None), &mq.pseudo_blocks[..]));
    }
    for (gi, (_, options)) in c.variants.iter().enumerate() {
        for (oi, (_, opt)) in options.iter().enumerate() {
            let k = Container::Option(gi, oi);
            out.push((ListRef::new(k, None), 0, (vec![], None), &opt.conditional_blocks[..]));
            for (mi, mq) in opt.media_queries.iter().enumerate() {
                out.push((ListRef::new(k, Some(mi)), mq.span.start, (at(&mq.at), None), &mq.pseudo_blocks[..]));
            }
        }
    }
    for (xi, cx) in c.compound_variants.iter().enumerate() {
        let k = Container::Compound(xi);
        out.push((ListRef::new(k, None), 0, (vec![], Some(xi)), &cx.conditional_blocks[..]));
        for (mi, mq) in cx.media_queries.iter().enumerate() {
            out.push((ListRef::new(k, Some(mi)), mq.span.start, (at(&mq.at), Some(xi)), &mq.pseudo_blocks[..]));
        }
    }
    out
}

/// A scope's single-state blocks, `composed` ones among them, by list in definition order.
fn entries<'c, 'a>(c: &'c ResolvedComponent<'a>, composed: &'c [ComposedState<'a>]) -> BTreeMap<Scope, Vec<Entry<'c, 'a>>> {
    let mut out: BTreeMap<Scope, Vec<Entry<'c, 'a>>> = BTreeMap::new();
    for (list, pos, scope, blocks) in lists(c) {
        for (idx, block) in blocks.iter().enumerate() {
            if let Some(st) = states(block.selector).filter(|st| st.len() == 1) {
                out.entry(scope.clone()).or_default().push(Entry {
                    list,
                    idx,
                    composed: None,
                    pos: block.span.start,
                    rank: rank(list, pos),
                    state: st[0],
                    props: live_declarations(&block.properties),
                });
            }
        }
    }
    for s in composed {
        let list = ListRef::new(s.container, s.at_block);
        let at = s.at.iter().map(|a| a.trim().to_string()).collect();
        out.entry((at, None)).or_default().push(Entry {
            list,
            idx: 0,
            composed: Some(s.n),
            pos: s.pos,
            rank: rank(list, s.pos),
            state: s.state,
            props: vec![&s.prop],
        });
    }
    if !composed.is_empty() {
        for es in out.values_mut() {
            es.sort_by_key(|e| (e.rank, e.pos));
        }
    }
    out
}

/// One list's ranking of two states: the later one wins.
struct Writing<'a> {
    list: ListRef,
    winner: &'a str,
    loser: &'a str,
    /// The properties both blocks set to different values: where the ranking decides something.
    props: Vec<&'a str>,
    /// Whether the component writes both itself.
    own: bool,
}

fn writings<'a>(es: &[Entry<'_, 'a>]) -> Vec<Writing<'a>> {
    let mut out = Vec::new();
    for (i, l) in es.iter().enumerate() {
        for w in &es[i + 1..] {
            if w.list == l.list && w.state != l.state && !exclusive(w.state, l.state) {
                let own = l.composed.is_none() && w.composed.is_none();
                out.push(Writing { list: l.list, winner: w.state, loser: l.state, props: differ(&l.props, &w.props), own });
            }
        }
    }
    out
}

/// The scope's order: (loser, winner) pairs, closed transitively. A pair takes the direction
/// of the lists where it decides a value; where composed states make two lists decide it both ways,
/// that of the component's own; where it decides none, the direction every list writes it in (as
/// `tools/state-ranks.py` reads a rank). A pair ranked both ways, directly or
/// through a longer cycle, is left out, as unranked. Also returns each longer cycle's states (a
/// direct pair ranked both ways is [`conflicts`]' error, or decides nothing).
fn order<'a>(ws: &[Writing<'a>]) -> (BTreeSet<(&'a str, &'a str)>, Vec<Vec<&'a str>>) {
    /// Whether a pair's first state wins: as written, where that decides a value, and of those,
    /// where the component writes both; and the lists that decide one.
    #[derive(Default)]
    struct Ways {
        all: BTreeSet<bool>,
        mattering: BTreeSet<bool>,
        own: BTreeSet<bool>,
        lists: BTreeSet<ListRef>,
    }
    // by pair (a, b), a < b
    let mut ways: BTreeMap<(&'a str, &'a str), Ways> = BTreeMap::new();
    for w in ws {
        let (a, b, a_wins) = if w.loser < w.winner { (w.loser, w.winner, false) } else { (w.winner, w.loser, true) };
        let e = ways.entry((a, b)).or_default();
        e.all.insert(a_wins);
        if !w.props.is_empty() {
            e.mattering.insert(a_wins);
            e.lists.insert(w.list);
            if w.own {
                e.own.insert(a_wins);
            }
        }
    }
    let mut above: BTreeSet<(&'a str, &'a str)> = BTreeSet::new();
    for ((a, b), w) in ways {
        let dir = match (w.mattering.len(), w.lists.len()) {
            (0, _) => w.all,
            // one list deciding it both ways writes a state on both sides of the other: no rank
            (1, _) | (_, 1) => w.mattering,
            _ => w.own,
        };
        if dir.len() == 1 {
            above.insert(if dir.contains(&true) { (b, a) } else { (a, b) });
        }
    }
    loop {
        let mut more = Vec::new();
        for &(a, b) in &above {
            for &(c, d) in &above {
                if b == c && a != d && !above.contains(&(a, d)) {
                    more.push((a, d));
                }
            }
        }
        if more.is_empty() {
            break;
        }
        above.extend(more);
    }
    let both: Vec<(&str, &str)> = above.iter().filter(|(a, b)| above.contains(&(*b, *a))).cloned().collect();
    // In the closure, two states rank each other both ways exactly when one cycle holds both.
    let mut cycles: Vec<Vec<&'a str>> = Vec::new();
    for &(a, _) in &both {
        if cycles.iter().any(|c| c.contains(&a)) {
            continue;
        }
        let mut c: Vec<&'a str> = both.iter().filter(|(x, _)| *x == a).map(|(_, y)| *y).collect();
        c.push(a);
        c.sort_unstable();
        c.dedup();
        cycles.push(c);
    }
    for p in both {
        above.remove(&p);
    }
    (above, cycles)
}

/// Can two containers' blocks apply together? Options of one variant group exclude each other.
pub(crate) fn together(a: Container, b: Container) -> bool {
    match (a, b) {
        (Container::Option(g1, o1), Container::Option(g2, o2)) => g1 != g2 || o1 == o2,
        (Container::Compound(x1), Container::Compound(x2)) => x1 == x2,
        _ => true,
    }
}

/// Which guard each property of each state block is written with.
#[derive(Clone, Default, Debug)]
pub struct GuardPlan {
    /// (list, block index) → property → the states (with a marker class) it is guarded by.
    guards: HashMap<(ListRef, usize), BTreeMap<String, BTreeSet<String>>>,
    /// The same of each composed declaration that is guarded, by its [`ComposedState::n`].
    composed: HashMap<usize, BTreeSet<String>>,
    /// The variant options (group, option) whose class a guard names.
    pub markers: BTreeSet<(usize, usize)>,
}

impl GuardPlan {
    /// The plan of a component, `composed` what it composes under one state.
    pub(crate) fn build<'a>(c: &ResolvedComponent<'a>, composed: &[ComposedState<'a>]) -> Self {
        let mut plan = GuardPlan::default();
        for es in entries(c, composed).values() {
            let ws = writings(es);
            let (above, _) = order(&ws);
            for l in es {
                for w in es {
                    if std::ptr::eq(l, w) || l.state == w.state || exclusive(l.state, w.state) || !together(l.list.container, w.list.container) {
                        continue;
                    }
                    let wins = if l.list == w.list {
                        // A composed one and another of its list are settled by their layers
                        // ([`crate::order`]).
                        l.composed.is_none() && w.composed.is_none() && w.idx > l.idx
                    } else {
                        // Only where the scope's order goes against the cascade.
                        above.contains(&(l.state, w.state)) && w.rank < l.rank
                    };
                    if !wins {
                        continue;
                    }
                    let props = differ(&l.props, &w.props);
                    if props.is_empty() {
                        continue;
                    }
                    let mut item = String::new();
                    if let (Container::Option(g, o), true) = (w.list.container, w.list.container != l.list.container) {
                        let (_, opts) = c.variants.get_index(g).expect("option group");
                        let (_, opt) = opts.get_index(o).expect("option");
                        item.push('.');
                        item.push_str(&opt.scoped_class);
                        plan.markers.insert((g, o));
                    }
                    item.push_str(w.state);
                    if let Some(n) = l.composed {
                        plan.composed.entry(n).or_default().insert(item);
                        continue;
                    }
                    let block = plan.guards.entry((l.list, l.idx)).or_default();
                    for p in props {
                        block.entry(p.to_string()).or_default().insert(item.clone());
                    }
                }
            }
        }
        plan
    }

    /// The guard of the composed declaration `n` ([`ComposedState::n`]), where it has one.
    pub(crate) fn composed(&self, n: usize) -> Option<String> {
        self.composed.get(&n).map(|items| format!(":not({})", items.iter().cloned().collect::<Vec<_>>().join(",")))
    }

    /// A state block's rules: (guard to append to its selector, the declarations written with
    /// it), its live declarations grouped in the order they're written. `None` when nothing in
    /// the block is guarded: it's one rule.
    pub fn split<'a>(&self, list: ListRef, idx: usize, block: &PseudoSelectorBlock<'a>) -> Option<Vec<(String, Vec<Property<'a>>)>> {
        let guards = self.guards.get(&(list, idx))?;
        let mut parts: Vec<(String, Vec<Property<'a>>)> = Vec::new();
        for p in live_declarations(&block.properties) {
            let guard = match guards.get(p.key) {
                None => String::new(),
                Some(items) => {
                    let list = items.iter().cloned().collect::<Vec<_>>().join(",");
                    if p.important { format!(":where(:not({list}))") } else { format!(":not({list})") }
                }
            };
            match parts.iter_mut().find(|(g, _)| *g == guard) {
                Some((_, ps)) => ps.push(p.clone()),
                None => parts.push((guard, vec![p.clone()])),
            }
        }
        Some(parts)
    }
}

/// G3's compile error: in one scope, two lists rank a pair of states both ways, each
/// where its two blocks set one property to different values.
pub fn conflicts(c: &ResolvedComponent<'_>) -> Vec<String> {
    let mut out = Vec::new();
    for ((at, cx), es) in entries(c, &[]) {
        let ws = writings(&es);
        let mut seen = BTreeSet::new();
        for a in ws.iter().filter(|w| !w.props.is_empty()) {
            for b in ws.iter().filter(|w| !w.props.is_empty()) {
                if a.winner == b.loser && a.loser == b.winner && a.list != b.list {
                    let key = if a.winner < b.winner { (a.winner, a.loser) } else { (b.winner, b.loser) };
                    if !seen.insert(key) {
                        continue;
                    }
                    let context = match (at.is_empty(), cx) {
                        (true, None) => String::new(),
                        (false, None) => format!(" under {}", at.join(" ")),
                        (true, Some(_)) => " in one @compound".to_string(),
                        (false, Some(_)) => format!(" in one @compound under {}", at.join(" ")),
                    };
                    out.push(format!(
                        "'{}': states {} and {} are ordered both ways{}: {} writes {} after {} (both set {}), {} writes {} after {} (both set {}). \
                         A component has one state order (each at-rule context and each @compound its own): write the two in one order, \
                         or give the case where both hold a block naming both ({}{}).",
                        c.selector,
                        a.loser,
                        a.winner,
                        context,
                        where_(c, a.list),
                        a.winner,
                        a.loser,
                        a.props.join(", "),
                        where_(c, b.list),
                        b.winner,
                        b.loser,
                        b.props.join(", "),
                        a.loser,
                        a.winner,
                    ));
                }
            }
        }
    }
    out
}

/// Warnings: three or more states in one scope that its lists rank in a cycle (each pair ranked
/// one way, the whole not). Guards leave them to the layers; no corpus has one.
pub fn cycles(c: &ResolvedComponent<'_>) -> Vec<String> {
    let mut out = Vec::new();
    for ((at, cx), es) in entries(c, &[]) {
        let ws = writings(&es);
        for states in order(&ws).1 {
            let context = match (at.is_empty(), cx) {
                (true, None) => String::new(),
                (false, None) => format!(" under {}", at.join(" ")),
                (true, Some(_)) => " in one @compound".to_string(),
                (false, Some(_)) => format!(" in one @compound under {}", at.join(" ")),
            };
            let (last, rest) = states.split_last().expect("a cycle has states");
            out.push(format!(
                "'{}': states {} and {last} are ranked in a cycle{context}: each pair has an order, the \
                 three or more together have none, so no guard is written between them and the layers \
                 decide as before. Write them in one order to rank them.",
                c.selector,
                rest.join(", "),
            ));
        }
    }
    out
}

/// State blocks in two lists of one scope that can apply together and set one longhand under two
/// names (a shorthand and a longhand it holds, or two shorthands sharing one), which guards, matching
/// properties by name, don't see. Each pair once: (where, whether the scope's order goes against the
/// cascade there, so that the order and the layers draw differently).
pub fn name_overlaps(c: &ResolvedComponent<'_>) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    for es in entries(c, &[]).values() {
        let (above, _) = order(&writings(es));
        for (i, l) in es.iter().enumerate() {
            for w in &es[i + 1..] {
                if l.list == w.list || l.state == w.state || exclusive(l.state, w.state) || !together(l.list.container, w.list.container) {
                    continue;
                }
                let shared = l.props.iter().find_map(|p| {
                    let lp = crate::layers::longhands(p.key);
                    w.props
                        .iter()
                        .find(|q| q.key != p.key && crate::layers::longhands(q.key).iter().any(|x| lp.contains(x)))
                        .map(|q| (p.key, q.key))
                });
                let Some((p, q)) = shared else { continue };
                let against = |x: &Entry<'_, '_>, y: &Entry<'_, '_>| {
                    above.contains(&(x.state, y.state)) && y.rank < x.rank
                };
                out.push((
                    format!("'{}': {} {} {p} / {} {} {q}", c.selector, where_(c, l.list), l.state, where_(c, w.list), w.state),
                    against(l, w) || against(w, l),
                ));
            }
        }
    }
    out
}

/// For the count beside [`name_overlaps`]: the component's single-state blocks, and how many of
/// them set a shorthand (a property with longhands other than itself).
pub fn state_blocks_with_shorthands(c: &ResolvedComponent<'_>) -> (usize, usize) {
    let es: Vec<_> = entries(c, &[]).into_values().flatten().collect();
    let short = es
        .iter()
        .filter(|e| e.props.iter().any(|p| crate::layers::longhands(p.key) != [p.key.trim().to_ascii_lowercase()]))
        .count();
    (es.len(), short)
}

/// The [`cycles`] warnings for a set of components, each with its component's span.
pub fn warnings(components: &[ResolvedComponent<'_>]) -> Vec<(Span, String)> {
    components
        .iter()
        .flat_map(|c| cycles(c).into_iter().map(move |w| (c.span, w)))
        .collect()
}

/// G3's compile errors ([`conflicts`]) for a set of components, each with its component's span.
pub fn validate(components: &[ResolvedComponent<'_>]) -> Result<(), Vec<(Span, String)>> {
    let errors: Vec<(Span, String)> = components
        .iter()
        .flat_map(|c| conflicts(c).into_iter().map(move |e| (c.span, e)))
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn where_(c: &ResolvedComponent<'_>, l: ListRef) -> String {
    let mut s = match l.container {
        Container::Base => "the base".to_string(),
        Container::Option(g, o) => {
            let (v, opts) = c.variants.get_index(g).expect("option group");
            let (o, _) = opts.get_index(o).expect("option");
            format!("@variants {v} {o}")
        }
        Container::Compound(x) => {
            let cx = &c.compound_variants[x];
            let names: Vec<String> = cx.selectors.iter().map(|s| format!("{}[{}]", s.variant_name, s.option_name)).collect();
            format!("@compound {}", names.join(" "))
        }
    };
    if let Some(mi) = l.at_block {
        let at = match l.container {
            Container::Base => &c.media_queries[mi].at,
            Container::Option(g, o) => &c.variants.get_index(g).unwrap().1.get_index(o).unwrap().1.media_queries[mi].at,
            Container::Compound(x) => &c.compound_variants[x].media_queries[mi].at,
        };
        s.push_str(&format!(" ({})", at.join(" ")));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_of_a_selector() {
        assert_eq!(states("&:hover"), Some(vec![":hover"]));
        assert_eq!(states("[data-pressed]"), Some(vec!["[data-pressed]"]));
        assert_eq!(states("&[data-a][data-b=\"x\"]:focus-visible"), Some(vec!["[data-a]", "[data-b=\"x\"]", ":focus-visible"]));
        assert_eq!(states("&::before"), None);
        assert_eq!(states("&[data-x]::after"), None);
        assert_eq!(states("&:before"), None);
    }

    #[test]
    fn exclusive_states() {
        assert!(exclusive("[data-tone=a]", "[data-tone=\"b\"]"));
        assert!(!exclusive("[data-tone=a]", "[data-tone='a']"));
        assert!(!exclusive("[data-tone]", "[data-tone=a]"));
        assert!(!exclusive("[data-a=x]", "[data-b=y]"));
        assert!(exclusive(":enabled", ":disabled"));
        assert!(!exclusive(":hover", ":active"));
    }
}
