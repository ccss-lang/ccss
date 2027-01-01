//! One chain per property: how the production resolver chooses a component's classes (the
//! prototype is `chains()` in `tools/s2-check.py`).
//!
//! A component's resolver has slots: its base (always on), each variant option and each
//! compound. The atomizer fills each slot with atoms in the layers the dev build gives their
//! rules. Here, per (at-rules, selector after the class, property), the atoms of every slot form
//! one chain, in the order of those layers, and the resolver adds only the last entry whose slot
//! is on: two atoms of one chain never meet on an element, so they need no order.
//!
//! - A declaration of an overlapping property under a broader condition (no at-rule or state
//!   the chain's lacks) that outranks some entries becomes an empty entry (a cut): when its slot
//!   is on, the chain adds nothing, and the broader atom wins by being alone.
//! - An entry that never wins (a later entry's slot is on whenever its slot is) is dropped. A
//!   chain of one entry is a plain class of its slot. Chains of one shape (the same slots in the
//!   same order) share one list.
//! - An atom that wins over a rule kept as written ([`crate::kept`]), or over an atom that does, is
//!   written in its own dev layer. The rest share the layers of `ccss.o`, below every kept rule.
//! - Atoms of two chains that can still meet (one under a state or an at-rule the other lacks,
//!   or a shorthand against a longhand it holds) are ordered by layers, from the dev build's
//!   ranks. Where components disagree on a pair's order (a cycle), the order most pairs agree on
//!   is kept and the atom at the end that runs against it is written again for its component,
//!   then for its slot.
//!
//! Entries rank as the dev build's layers order their rules and, within a block, as written.
//!
//! An atom's name hashes its declaration and its layer, so two plans (two files built apart)
//! never give one name two places in the cascade. Tokens that aren't atoms (anchor classes) stay
//! plain classes of their slot.

use crate::atomize::{AtomizedDocument, UtilityClass};
use crate::kept::{below, Kept};
use crate::layers::{covers, longhands, renamed, AtomLayer, LayerKey};
use indexmap::IndexMap;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

/// A resolver slot: the base, a variant option (group, option) or a compound, by index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SlotKind {
    Base,
    Option(usize, usize),
    Compound(usize),
}

/// A declaration as production writes it, after the atom's class.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Decl {
    pub at: Vec<String>,
    /// The selector after the class: state, guard, pseudo-element (`[data-hovered]:not(…)`).
    pub rest: String,
    pub key: String,
    pub value: String,
}

/// An atom of the plan: one declaration in one layer.
#[derive(Clone, Debug)]
pub struct PlanAtom {
    pub decl: Decl,
    pub layer: AtomLayer,
}

#[derive(Clone, Debug, Default)]
pub struct PlanComponent {
    /// Each slot's kind, in the runtime's order: the base, the options (in the order the
    /// resolver's `def.variants` iterates them), then the compounds.
    pub slot_kinds: Vec<SlotKind>,
    /// The classes each slot adds on its own, by slot.
    pub slots: Vec<Vec<String>>,
    /// The chains, one list per shape: per entry, (slot, classes), `""` for a cut.
    pub chains: Vec<Vec<(usize, String)>>,
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub chains: usize,
    pub shapes: usize,
    pub pairs_ordered: usize,
    pub pairs_exclusive: usize,
    pub copies_per_component: usize,
    pub copies_per_slot: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Plan {
    /// Atoms by class name.
    pub atoms: IndexMap<String, PlanAtom>,
    /// One per [`AtomizedDocument::components`], in order.
    pub components: Vec<PlanComponent>,
    pub stats: Stats,
}

/// The order a JS object's keys iterate in: integer-like keys ascending, then the rest as written.
pub fn js_key_order<S: AsRef<str>>(keys: &[S]) -> Vec<usize> {
    let index = |k: &str| -> Option<u32> {
        let ok = !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit()) && (k == "0" || !k.starts_with('0'));
        ok.then(|| k.parse::<u64>().ok()).flatten().filter(|n| *n < u32::MAX as u64).map(|n| n as u32)
    };
    let mut ints: Vec<(u32, usize)> = keys.iter().enumerate().filter_map(|(i, k)| index(k.as_ref()).map(|n| (n, i))).collect();
    ints.sort();
    let mut out: Vec<usize> = ints.into_iter().map(|(_, i)| i).collect();
    out.extend((0..keys.len()).filter(|i| index(keys[*i].as_ref()).is_none()));
    out
}

/// Where the first pseudo-element of a selector tail is, its argument left out, and its name with
/// two colons: the four that may be written with one (`:before`) are the same with either.
fn find_element(rest: &str) -> Option<(usize, usize, &str)> {
    const ONE_COLON: [&str; 4] = ["::before", "::after", "::first-line", "::first-letter"];
    let mut from = 0;
    while let Some(i) = rest[from..].find(':').map(|i| from + i) {
        let colons = if rest[i + 1..].starts_with(':') { 2 } else { 1 };
        let name = &rest[i + colons..];
        let end = i + colons + name.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')).unwrap_or(name.len());
        if let Some(element) = ONE_COLON.into_iter().find(|e| e[2..].eq_ignore_ascii_case(&rest[i + colons..end])) {
            return Some((i, end, element));
        }
        if colons == 2 {
            return Some((i, end, &rest[i..end]));
        }
        from = end;
    }
    None
}

/// The first pseudo-element of a selector tail (`::before`), empty for none.
pub(crate) fn pseudo_element(rest: &str) -> &str {
    find_element(rest).map_or("", |(_, _, name)| name)
}

/// A selector tail without its pseudo-elements: the condition it puts on the element.
fn condition(rest: &str) -> String {
    let mut out = String::new();
    let mut s = rest;
    while let Some((i, mut end, _)) = find_element(s) {
        out.push_str(&s[..i]);
        if s[end..].starts_with('(') {
            end += s[end..].find(')').map_or(s.len() - end, |e| e + 1);
        }
        s = &s[end..];
    }
    out.push_str(s);
    out
}

/// The languages of a condition made only of `:lang()` (or `:is()` of them), else None.
fn langs(cond: &str) -> Option<BTreeSet<String>> {
    let inner = match cond.strip_prefix(":is(").and_then(|s| s.strip_suffix(')')) {
        Some(s) => s,
        None => cond,
    };
    let mut out = BTreeSet::new();
    let mut s = inner;
    if s.is_empty() {
        return None;
    }
    while !s.is_empty() {
        let body = s.strip_prefix(":lang(")?;
        let close = body.find(')')?;
        for l in body[..close].split(',') {
            out.insert(l.trim().trim_matches('"').to_ascii_lowercase());
        }
        s = body[close + 1..].trim_start_matches(',');
    }
    Some(out)
}

/// Two conditions no element meets at once: languages with different primary subtags.
fn exclusive_langs(a: &str, b: &str) -> bool {
    let (Some(la), Some(lb)) = (langs(a), langs(b)) else { return false };
    let primary = |l: &BTreeSet<String>| l.iter().map(|x| x.split('-').next().unwrap_or("").to_string()).collect::<BTreeSet<_>>();
    primary(&la).is_disjoint(&primary(&lb))
}

/// The index just past the `)` closing the `(` at `open`, or the end of `s`.
fn close(s: &str, open: usize) -> usize {
    let mut depth = 0;
    for (i, c) in s[open..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return open + i + 1;
                }
            }
            _ => {}
        }
    }
    s.len()
}

/// A selector list's items, split at its top-level commas.
fn items(list: &str) -> Vec<&str> {
    let (mut out, mut depth, mut from) = (Vec::new(), 0i32, 0);
    for (i, c) in list.char_indices() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                out.push(list[from..i].trim());
                from = i + 1;
            }
            _ => {}
        }
    }
    out.push(list[from..].trim());
    out.retain(|x| !x.is_empty());
    out
}

/// The simple selectors a condition requires (outside `:not()`), and those its `:not()` lists
/// exclude (an item naming a class, an option marker, is left out: it says nothing alone).
fn requires_excludes(cond: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let (mut req, mut exc) = (BTreeSet::new(), BTreeSet::new());
    let mut s = cond;
    while !s.is_empty() {
        let end = if s.starts_with('[') {
            s.find(']').map_or(s.len(), |e| e + 1)
        } else if let Some(tail) = s.strip_prefix(':') {
            let name = tail.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')).map_or(s.len(), |e| e + 1);
            if s[name..].starts_with('(') { close(s, name) } else { name }
        } else {
            s.char_indices().skip(1).find(|(_, c)| *c == '[' || *c == ':').map_or(s.len(), |(i, _)| i)
        };
        let simple = &s[..end];
        match simple.strip_prefix(":not(").and_then(|x| x.strip_suffix(')')) {
            Some(list) => {
                exc.extend(items(list).into_iter().filter(|x| !x.contains('.')).map(str::to_string));
            }
            None => {
                req.insert(simple.to_string());
            }
        }
        s = &s[end..];
    }
    (req, exc)
}

/// Two conditions a guard keeps apart: one's `:not()` excludes a state the other requires.
fn exclusive_guards(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let ((ra, ea), (rb, eb)) = (requires_excludes(a), requires_excludes(b));
    !ea.is_disjoint(&rb) || !eb.is_disjoint(&ra)
}

/// [`general_in`], with each declaration's condition worked out here.
#[cfg(test)]
fn general(y: &Decl, x: &Decl) -> bool {
    general_in(y, x, &condition(&y.rest), &condition(&x.rest))
}

/// `y` applies wherever `x` does: no at-rule `x` lacks, and no condition, `x`'s condition, or
/// language ranges covering every language of `x`'s (`zh` covers `zh-HK`). `cy` and `cx` are their
/// conditions ([`condition`]), worked out once.
fn general_in(y: &Decl, x: &Decl, cy: &str, cx: &str) -> bool {
    if !y.at.iter().all(|a| x.at.contains(a)) {
        return false;
    }
    if cy.is_empty() || cy == cx {
        return true;
    }
    match (langs(cy), langs(cx)) {
        (Some(ly), Some(lx)) => lx.iter().all(|a| ly.iter().any(|b| a == b || a.starts_with(&format!("{b}-")))),
        _ => false,
    }
}

/// A side of a box a longhand writes: a physical one, or a logical one (`block-start`, `inline`,
/// a logical corner), which lands on a physical side the writing mode chooses.
#[derive(Clone, Debug, PartialEq)]
enum Side {
    Physical(&'static str),
    Logical(String),
}

/// The box families a longhand writes, with the side it writes in each: `padding-inline-end`
/// writes padding on a logical side, `width` the size on the physical x axis.
fn box_sides(p: &str) -> Vec<(String, Side)> {
    let size = |family: &str, side: Side| vec![(family.to_string(), side)];
    match p {
        "top" | "right" | "bottom" | "left" => {
            let side = ["top", "right", "bottom", "left"].into_iter().find(|x| *x == p).unwrap();
            return size("inset", Side::Physical(side));
        }
        "width" | "min-width" | "max-width" => return size(&p.replace("width", "size"), Side::Physical("x")),
        "height" | "min-height" | "max-height" => return size(&p.replace("height", "size"), Side::Physical("y")),
        "inline-size" | "min-inline-size" | "max-inline-size" => return size(&p.replace("inline-", ""), Side::Logical("inline".into())),
        "block-size" | "min-block-size" | "max-block-size" => return size(&p.replace("block-", ""), Side::Logical("block".into())),
        "contain-intrinsic-width" => return size("contain-intrinsic-size", Side::Physical("x")),
        "contain-intrinsic-height" => return size("contain-intrinsic-size", Side::Physical("y")),
        "contain-intrinsic-inline-size" => return size("contain-intrinsic-size", Side::Logical("inline".into())),
        "contain-intrinsic-block-size" => return size("contain-intrinsic-size", Side::Logical("block".into())),
        _ => {}
    }
    for family in ["overflow", "overscroll-behavior"] {
        if let Some(axis) = p.strip_prefix(family).and_then(|r| r.strip_prefix('-')) {
            return match axis {
                "x" => size(family, Side::Physical("x")),
                "y" => size(family, Side::Physical("y")),
                "inline" | "block" => size(family, Side::Logical(axis.into())),
                _ => vec![],
            };
        }
    }
    for (family, before, after) in [("border-radius", "border-", "-radius"), ("corner-shape", "corner-", "-shape")] {
        if let Some(corner) = p.strip_prefix(before).and_then(|r| r.strip_suffix(after)) {
            return match corner {
                "top-left" | "top-right" | "bottom-right" | "bottom-left" => {
                    let c = ["top-left", "top-right", "bottom-right", "bottom-left"].into_iter().find(|x| *x == corner).unwrap();
                    size(family, Side::Physical(c))
                }
                "start-start" | "start-end" | "end-start" | "end-end" => size(family, Side::Logical(corner.into())),
                _ => vec![],
            };
        }
    }
    const BOX: [&str; 6] = ["scroll-margin", "scroll-padding", "margin", "padding", "inset", "border"];
    let Some((pre, rest)) = BOX.iter().find_map(|b| p.strip_prefix(b).and_then(|r| r.strip_prefix('-')).map(|r| (*b, r))) else {
        return vec![];
    };
    let (side, kinds): (&str, Vec<&str>) = match (pre, rest.rsplit_once('-')) {
        ("border", Some((side, k))) if ["width", "style", "color"].contains(&k) => (side, vec![k]),
        ("border", _) => (rest, vec!["width", "style", "color"]),
        _ => (rest, vec![""]),
    };
    let side = match side {
        "top" => Side::Physical("top"),
        "right" => Side::Physical("right"),
        "bottom" => Side::Physical("bottom"),
        "left" => Side::Physical("left"),
        "block" | "inline" | "block-start" | "block-end" | "inline-start" | "inline-end" => Side::Logical(side.into()),
        _ => return vec![],
    };
    kinds.into_iter().map(|k| (if k.is_empty() { pre.to_string() } else { format!("{pre}-{k}") }, side.clone())).collect()
}

/// Two sides of one family that can be the same: physical ones only if equal, logical ones if
/// equal or one holds the other (`block` holds `block-start`), a logical one and a physical one
/// always (the writing mode decides).
fn same_side(a: &Side, b: &Side) -> bool {
    match (a, b) {
        (Side::Physical(x), Side::Physical(y)) => x == y,
        (Side::Logical(x), Side::Logical(y)) => {
            x == y || x.strip_prefix(y.as_str()).is_some_and(|r| r.starts_with('-')) || y.strip_prefix(x.as_str()).is_some_and(|r| r.starts_with('-'))
        }
        _ => true,
    }
}

/// Every box side some longhand of `longhands` writes: [`box_sides`] of each, once.
fn sides_of(longhands: &[String]) -> Vec<(String, Side)> {
    longhands.iter().flat_map(|l| box_sides(l)).collect()
}

/// Whether two lists of longhands can set one value of an element, given each list's box sides
/// ([`sides_of`]): a longhand in common, or a side one of `a`'s longhands writes and a side one of
/// `b`'s writes, in the same family, that can be the same.
fn overlap_sides(a: &[String], sa: &[(String, Side)], b: &[String], sb: &[(String, Side)]) -> bool {
    a.iter().any(|x| b.contains(x))
        || sa
            .iter()
            .any(|(fx, x)| sb.iter().any(|(fy, y)| fx == fy && same_side(x, y)))
}

/// What the pair loop, and [`crate::order`], ask of a declaration, worked out once: its longhands
/// and the box sides they write, its pseudo-element and its condition.
pub(crate) struct DeclFacts {
    longhands: Vec<String>,
    sides: Vec<(String, Side)>,
    pseudo: String,
    condition: String,
}

impl DeclFacts {
    /// `prop`'s, in a rule with `rest` after the class.
    pub fn new(prop: &str, rest: &str) -> DeclFacts {
        let longhands = longhands(prop);
        let sides = sides_of(&longhands);
        DeclFacts { longhands, sides, pseudo: pseudo_element(rest).to_string(), condition: condition(rest) }
    }

    /// Whether the two never apply to one element or pseudo-element at once, whatever the at-rules.
    pub fn apart(&self, other: &DeclFacts) -> bool {
        self.pseudo != other.pseudo
            || exclusive_langs(&self.condition, &other.condition)
            || exclusive_guards(&self.condition, &other.condition)
    }

    /// Whether the two can set one value of an element: [`overlap_sides`] of their longhands, or
    /// `all` and any property but a custom one.
    pub fn overlaps(&self, other: &DeclFacts) -> bool {
        let all = |a: &DeclFacts, b: &DeclFacts| a.longhands == ["all"] && !b.longhands[0].starts_with("--");
        all(self, other) || all(other, self) || overlap_sides(&self.longhands, &self.sides, &other.longhands, &other.sides)
    }

    /// Whether the two can set one value of one element or pseudo-element at once.
    pub fn meets(&self, other: &DeclFacts) -> bool {
        self.overlaps(other) && !self.apart(other)
    }

    /// The names that find what this can overlap with: two declarations that do share one, `all`
    /// aside. They're its longhands and the box families it writes a side of.
    pub fn sets(&self) -> impl Iterator<Item = &str> {
        self.longhands.iter().map(String::as_str).chain(self.sides.iter().map(|(family, _)| family.as_str()))
    }
}

/// Whether the two give one property one value under two of its names (`-webkit-user-select: none`
/// and `user-select: none`), so that it's no matter which wins.
fn says_twice(x: &Decl, y: &Decl) -> bool {
    x.value == y.value && renamed(&x.key, &y.key)
}

/// Where the dev build puts a slot's declaration in the cascade: its layer's depth; for one of a
/// composed component, the slot; its layer; where it's written in the block. Of two composed
/// components' declarations at one depth, the later slot's wins, wherever each sits in its own
/// component.
type Rank = ((crate::layers::Spec, u32), usize, LayerKey, usize);
/// A chain's key: its at-rules, its selector after the class, its property.
type ChainKey = (Vec<String>, String, String);
/// A chain: per entry, its slot and its declaration, `None` for a cut.
type Chain = Vec<(usize, Option<usize>)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Node {
    Shared(usize),
    Component(usize, usize),
    Slot(usize, usize, usize),
}

impl Node {
    fn decl(self) -> usize {
        match self {
            Node::Shared(d) | Node::Component(d, _) | Node::Slot(d, _, _) => d,
        }
    }
}

/// A declaration of a component: (component, slot, declaration).
type Use = (usize, usize, usize);

/// Two declarations an element can have at once, the second to win.
struct Pair {
    lo: Use,
    hi: Use,
}

/// The dev layer of an atom that leaves `ccss.o`, by its number among the layers of those that do,
/// from 1 (0 for one that stays), and which copy of the atom it is.
type Placed = (usize, Node);

/// The strongly connected components of more than one node (iterative Tarjan).
fn cycles<N: Copy + Ord + std::hash::Hash>(nodes: &[N], edges: &HashMap<N, BTreeSet<N>>) -> Vec<Vec<N>> {
    let mut index: HashMap<N, usize> = HashMap::new();
    let mut low: HashMap<N, usize> = HashMap::new();
    let mut on_stack: HashSet<N> = HashSet::new();
    let mut stack: Vec<N> = Vec::new();
    let mut out = Vec::new();
    let mut next = 0;
    let empty = BTreeSet::new();
    for &root in nodes {
        if index.contains_key(&root) {
            continue;
        }
        let mut work: Vec<(N, Vec<N>, usize)> = Vec::new();
        index.insert(root, next);
        low.insert(root, next);
        next += 1;
        stack.push(root);
        on_stack.insert(root);
        work.push((root, edges.get(&root).unwrap_or(&empty).iter().copied().collect(), 0));
        while let Some((v, succ, i)) = work.last_mut() {
            let v = *v;
            if *i < succ.len() {
                let w = succ[*i];
                *i += 1;
                if let std::collections::hash_map::Entry::Vacant(e) = index.entry(w) {
                    e.insert(next);
                    low.insert(w, next);
                    next += 1;
                    stack.push(w);
                    on_stack.insert(w);
                    work.push((w, edges.get(&w).unwrap_or(&empty).iter().copied().collect(), 0));
                } else if on_stack.contains(&w) {
                    let lw = index[&w];
                    let lv = low.get_mut(&v).unwrap();
                    *lv = (*lv).min(lw);
                }
            } else {
                work.pop();
                if let Some((u, _, _)) = work.last() {
                    let lv = low[&v];
                    let lu = low.get_mut(u).unwrap();
                    *lu = (*lu).min(lv);
                }
                if low[&v] == index[&v] {
                    let mut comp = Vec::new();
                    while let Some(w) = stack.pop() {
                        on_stack.remove(&w);
                        comp.push(w);
                        if w == v {
                            break;
                        }
                    }
                    if comp.len() > 1 {
                        comp.sort();
                        out.push(comp);
                    }
                }
            }
        }
    }
    out
}

fn atom_name(decl: &Decl, layer: AtomLayer) -> String {
    let mut bytes = Vec::new();
    for part in [&decl.key, &decl.value, &decl.rest] {
        bytes.extend_from_slice(part.as_bytes());
        bytes.push(0);
    }
    for a in &decl.at {
        bytes.push(1);
        bytes.extend_from_slice(a.as_bytes());
    }
    let depth = match layer {
        AtomLayer::Chain(depth) => {
            bytes.push(2);
            depth
        }
        AtomLayer::Dev(key, depth) => {
            bytes.push(3);
            key.hash_into(&mut bytes);
            depth
        }
    };
    bytes.extend_from_slice(&(depth as u64).to_le_bytes());
    crate::atomize::encode_name(seahash::hash(&bytes))
}

/// The chain plan for a document's components. `registry` holds atoms the components' lists
/// name from other files (cross-file `@compose`), `kept` the rules the build keeps as written.
/// `over` are the components the app puts together, by index, the winner first ([`crate::uses`]):
/// what they set is ordered as one component's is, by specificity, then the winner's last. Errors
/// only if a cycle can't be split.
pub fn plan(
    doc: &AtomizedDocument,
    registry: Option<&HashMap<Arc<str>, Arc<UtilityClass>>>,
    kept: &Kept<'_>,
    over: &[(usize, usize)],
) -> Result<Plan, String> {
    let atom = |name: &str| doc.utilities.get(name).or_else(|| registry.and_then(|r| r.get(name)).map(|a| &**a));
    let mut decls: IndexMap<Decl, ()> = IndexMap::new();
    let mut facts: Vec<DeclFacts> = Vec::new();
    let mut plan = Plan::default();
    let mut pairs: Vec<Pair> = Vec::new();
    // per component, its chains: (slot, the declaration, or None for a cut) by rank
    let mut chain_of: Vec<Vec<Chain>> = Vec::new();
    // per component of a pair in `over`, its entries
    let mut entries_of: HashMap<usize, Vec<(Rank, usize, usize)>> = over.iter().flat_map(|&(a, b)| [(a, Vec::new()), (b, Vec::new())]).collect();
    // per declaration, the lowest layer of a kept rule that any element can match and that sets
    // some of the same; per component, its declarations' ranks
    let mut lowest: Vec<Option<LayerKey>> = Vec::new();
    let mut ranks: Vec<BTreeMap<(usize, usize), Rank>> = Vec::new();
    // the declarations that win over a kept rule
    let mut above_kept: Vec<Use> = Vec::new();

    for comp in &doc.components {
        // slots, in the runtime's order
        let mut kinds = vec![SlotKind::Base];
        let mut lists: Vec<&Vec<String>> = vec![&comp.base_classes];
        let mut conds: Vec<BTreeMap<usize, usize>> = vec![BTreeMap::new()];
        let groups: Vec<&String> = comp.variants.keys().collect();
        for gi in js_key_order(&groups) {
            let opts = &comp.variants[gi];
            let names: Vec<&String> = opts.keys().collect();
            for oi in js_key_order(&names) {
                kinds.push(SlotKind::Option(gi, oi));
                lists.push(&opts[oi]);
                conds.push(BTreeMap::from([(gi, oi)]));
            }
        }
        for (xi, cx) in comp.compound_variants.iter().enumerate() {
            kinds.push(SlotKind::Compound(xi));
            lists.push(&cx.class_refs);
            let c = cx
                .selectors
                .iter()
                .filter_map(|s| {
                    let gi = comp.variants.get_index_of(&s.variant_name)?;
                    let oi = comp.variants[gi].get_index_of(&s.option_name)?;
                    Some((gi, oi))
                })
                .collect();
            conds.push(c);
        }

        // entries: the best rank of each (slot, declaration)
        let mut plain: Vec<Vec<String>> = vec![Vec::new(); kinds.len()];
        let mut best: BTreeMap<(usize, usize), Rank> = BTreeMap::new();
        let mut seq = 0usize;
        for (si, list) in lists.iter().enumerate() {
            for name in list.iter() {
                let u = atom(name);
                match u {
                    Some(u) => {
                        let decl = Decl {
                            at: u.at.clone(),
                            rest: format!("{}{}", u.selector.as_deref().map(|s| s.strip_prefix('&').unwrap_or(s)).unwrap_or(""), u.guard),
                            key: u.key.clone(),
                            value: u.value.clone(),
                        };
                        let (di, new) = decls.insert_full(decl, ());
                        if new.is_none() {
                            let d = decls.get_index(di).unwrap().0;
                            facts.push(DeclFacts::new(&d.key, &d.rest));
                            lowest.push(kept.lowest(&facts[di]));
                        }
                        // Within a block, the order written: no width tier (a narrower shorthand
                        // above a wider one), which keeps a shared atom's place in the atomizer's
                        // layers; here the pairs and copies keep it.
                        let mut layer = u.layer;
                        layer.width = crate::layers::LONGHAND;
                        let depth = layer.depth();
                        let slot = if depth.1 < comp.rank { si } else { 0 };
                        let rank = (depth, slot, layer, seq);
                        seq += 1;
                        let e = best.entry((si, di)).or_insert(rank);
                        if rank > *e {
                            *e = rank;
                        }
                    }
                    None => {
                        if !plain[si].contains(name) {
                            plain[si].push(name.clone());
                        }
                    }
                }
            }
        }
        let decl = |di: usize| decls.get_index(di).unwrap().0;
        let meet = |a: usize, b: usize| conds[a].iter().all(|(g, o)| conds[b].get(g).is_none_or(|o2| o2 == o));
        let implies = |a: usize, b: usize| conds[b].iter().all(|(g, o)| conds[a].get(g) == Some(o));

        // pairs and cuts, among entries of one pseudo-element whose properties overlap
        let mut entries: Vec<(Rank, usize, usize)> = best.iter().map(|(&(si, di), &r)| (r, si, di)).collect();
        entries.sort();
        let ci = plan.components.len();
        let held = kept.of_component(ci, &kinds);
        above_kept.extend(entries.iter().filter_map(|&((_, _, layer, _), si, di)| {
            let wins = lowest[di].is_some_and(|key| key < layer) || below(&held, layer, si, &facts[di], meet);
            wins.then_some((ci, si, di))
        }));
        ranks.push(best);
        let chain_key = |di: usize| -> ChainKey {
            let d = decl(di);
            (d.at.clone(), d.rest.clone(), d.key.clone())
        };
        let mut cuts: BTreeMap<ChainKey, BTreeMap<usize, Rank>> = BTreeMap::new();
        for i in 0..entries.len() {
            let (_, sx, dx) = entries[i];
            let (x, fx) = (decl(dx), &facts[dx]);
            for &(ry, sy, dy) in &entries[i + 1..] {
                let (y, fy) = (decl(dy), &facts[dy]);
                if (&x.at, &x.rest, &x.key) == (&y.at, &y.rest, &y.key) || fx.pseudo != fy.pseudo {
                    continue;
                }
                let overlap = x.key.eq_ignore_ascii_case(&y.key) || fx.overlaps(fy);
                if !overlap || !meet(sx, sy) || says_twice(x, y) {
                    continue;
                }
                if general_in(y, x, &fy.condition, &fx.condition) && covers(&y.key, &x.key) {
                    let c = cuts.entry(chain_key(dx)).or_default().entry(sy).or_insert(ry);
                    if ry > *c {
                        *c = ry;
                    }
                } else if (x.at == y.at && exclusive_langs(&fx.condition, &fy.condition))
                    || exclusive_guards(&fx.condition, &fy.condition)
                {
                    plan.stats.pairs_exclusive += 1;
                } else {
                    pairs.push(Pair { lo: (ci, sx, dx), hi: (ci, sy, dy) });
                }
            }
        }

        // chains: per key, entries and cuts by rank, the ones that never win dropped
        let mut by_key: BTreeMap<ChainKey, Vec<(Rank, usize, Option<usize>)>> = BTreeMap::new();
        for &(r, si, di) in &entries {
            by_key.entry(chain_key(di)).or_default().push((r, si, Some(di)));
        }
        let mut chains = Vec::new();
        for (k, mut ch) in by_key {
            if let Some(c) = cuts.get(&k) {
                ch.extend(c.iter().map(|(&si, &r)| (r, si, None)));
            }
            ch.sort();
            let mut live: Chain = Vec::new();
            for (i, &(_, si, d)) in ch.iter().enumerate() {
                if ch[i + 1..].iter().any(|&(_, s2, _)| implies(si, s2)) {
                    continue;
                }
                live.push((si, d));
            }
            while live.first().is_some_and(|e| e.1.is_none()) {
                live.remove(0);
            }
            if !live.is_empty() {
                chains.push(live);
            }
        }
        chain_of.push(chains);
        if let Some(kept) = entries_of.get_mut(&ci) {
            *kept = entries;
        }
        plan.components.push(PlanComponent { slot_kinds: kinds, slots: plain, chains: Vec::new() });
    }

    // two components the app puts together: every pair of their declarations that can meet, and
    // each one's against the rules kept for the other
    for &(a, b) in over {
        for (of, other) in [(a, b), (b, a)] {
            let held = kept.of_component(other, &plan.components[other].slot_kinds);
            let wins = |&&((_, _, layer, _), _, d): &&(Rank, usize, usize)| below(&held, layer, 0, &facts[d], |_, _| true);
            above_kept.extend(entries_of[&of].iter().filter(wins).map(|&(_, si, d)| (of, si, d)));
        }
        for &(ra, sa, da) in &entries_of[&a] {
            let (x, fx) = (decls.get_index(da).unwrap().0, &facts[da]);
            for &(rb, sb, db) in &entries_of[&b] {
                let (y, fy) = (decls.get_index(db).unwrap().0, &facts[db]);
                if da == db || fx.pseudo != fy.pseudo || says_twice(x, y) || !(x.key.eq_ignore_ascii_case(&y.key) || fx.overlaps(fy)) {
                    continue;
                }
                if (x.at == y.at && exclusive_langs(&fx.condition, &fy.condition)) || exclusive_guards(&fx.condition, &fy.condition) {
                    continue;
                }
                let (winner, other) = ((a, sa, da), (b, sb, db));
                let wins = ra.0.0 >= rb.0.0;
                pairs.push(if wins { Pair { lo: other, hi: winner } } else { Pair { lo: winner, hi: other } });
            }
        }
    }

    // the layers: pairs of live atoms, cycles split by copies
    let alive: HashSet<Use> = chain_of
        .iter()
        .enumerate()
        .flat_map(|(ci, chs)| chs.iter().flatten().filter_map(move |&(si, d)| d.map(|d| (ci, si, d))))
        .collect();
    let mut own_comp: HashSet<(usize, usize)> = HashSet::new();
    let mut own_slot: HashSet<(usize, usize)> = HashSet::new();
    let live_pairs: Vec<&Pair> = pairs.iter().filter(|p| alive.contains(&p.lo) && alive.contains(&p.hi)).collect();
    plan.stats.pairs_ordered = live_pairs.len();
    // the dev layer of each that leaves `ccss.o`: those above a kept rule, and those above them
    let mut raised: HashMap<Use, LayerKey> = HashMap::new();
    above_kept.retain(|at| alive.contains(at));
    if !above_kept.is_empty() {
        let mut higher: HashMap<Use, Vec<Use>> = HashMap::new();
        for p in &live_pairs {
            higher.entry(p.lo).or_default().push(p.hi);
        }
        while let Some(at) = above_kept.pop() {
            if raised.insert(at, ranks[at.0][&(at.1, at.2)].2).is_none() {
                above_kept.extend(higher.get(&at).into_iter().flatten().filter(|hi| !raised.contains_key(hi)));
            }
        }
    }
    kept.gather(raised.values_mut());
    let mut dev_layers: Vec<LayerKey> = raised.values().copied().collect();
    dev_layers.sort();
    dev_layers.dedup();
    let raised: HashMap<Use, usize> =
        raised.into_iter().map(|(at, key)| (at, 1 + dev_layers.partition_point(|k| *k < key))).collect();
    let node = |own_comp: &HashSet<(usize, usize)>, own_slot: &HashSet<(usize, usize)>, at: Use| -> Placed {
        let (ci, si, d) = at;
        let copy = if own_slot.contains(&(d, ci)) {
            Node::Slot(d, ci, si)
        } else if own_comp.contains(&(d, ci)) {
            Node::Component(d, ci)
        } else {
            Node::Shared(d)
        };
        (raised.get(&at).copied().unwrap_or(0), copy)
    };
    let (nodes, edges) = loop {
        let mut nodes: Vec<Placed> = alive.iter().map(|&at| node(&own_comp, &own_slot, at)).collect();
        nodes.sort();
        nodes.dedup();
        let mut edges: HashMap<Placed, BTreeSet<Placed>> = HashMap::new();
        for p in &live_pairs {
            let a = node(&own_comp, &own_slot, p.lo);
            let b = node(&own_comp, &own_slot, p.hi);
            if a != b {
                edges.entry(a).or_default().insert(b);
                    }
        }
        let cyc = cycles(&nodes, &edges);
        if cyc.is_empty() {
            break (nodes, edges);
        }
        // the order most pairs agree on is kept; an end that runs against it is split
        let comp_of: HashMap<Placed, usize> = cyc.iter().enumerate().flat_map(|(i, c)| c.iter().map(move |n| (*n, i))).collect();
        let inner: Vec<(Placed, Placed, usize, usize)> = live_pairs
            .iter()
            .filter_map(|p| {
                let a = node(&own_comp, &own_slot, p.lo);
                let b = node(&own_comp, &own_slot, p.hi);
                (a != b && comp_of.contains_key(&a) && comp_of.get(&a) == comp_of.get(&b)).then_some((a, b, p.lo.0, p.hi.0))
            })
            .collect();
        let mut votes: HashMap<(Placed, Placed), i64> = HashMap::new();
        for &(a, b, ..) in &inner {
            *votes.entry((a, b)).or_default() += 1;
        }
        let mut pos: HashMap<Placed, usize> = HashMap::new();
        for c in &cyc {
            let score = |n: &Placed| c.iter().map(|m| votes.get(&(*n, *m)).unwrap_or(&0) - votes.get(&(*m, *n)).unwrap_or(&0)).sum::<i64>();
            let mut order: Vec<Placed> = c.clone();
            order.sort_by_key(|n| (-score(n), *n));
            for (i, n) in order.into_iter().enumerate() {
                pos.insert(n, i);
            }
        }
        // the later end of a pair running against that order gets its own copy, for its
        // component, then for each of its slots; failing that, the earlier end
        let mut bumped = false;
        for later in [true, false] {
            for &(a, b, ca, cb) in &inner {
                if pos[&a] <= pos[&b] {
                    continue;
                }
                let ((_, end), ci) = if later { (b, cb) } else { (a, ca) };
                match end {
                    Node::Shared(d) if own_comp.insert((d, ci)) => {
                        plan.stats.copies_per_component += 1;
                        bumped = true;
                    }
                    Node::Component(d, _) if own_slot.insert((d, ci)) => {
                        plan.stats.copies_per_slot += 1;
                        bumped = true;
                    }
                    _ => {}
                }
            }
            if bumped {
                break;
            }
        }
        if !bumped {
            return Err("chains: a cycle among atoms no copy removes".into());
        }
    };

    // each atom's layer: of `ccss.o`, the longest path from an atom nothing orders below; else its
    // dev layer, or a sublayer above the last atom it's above
    let mut indeg: HashMap<Placed, usize> = HashMap::new();
    for bs in edges.values() {
        for b in bs {
            *indeg.entry(*b).or_default() += 1;
        }
    }
    let start = |n: &Placed| match n.0 {
        0 => AtomLayer::Chain(0),
        number => AtomLayer::Dev(dev_layers[number - 1], 0),
    };
    let mut layer: HashMap<Placed, AtomLayer> = nodes.iter().map(|n| (*n, start(n))).collect();
    let mut queue: Vec<Placed> = nodes.iter().copied().filter(|n| !indeg.contains_key(n)).collect();
    while let Some(v) = queue.pop() {
        if let Some(bs) = edges.get(&v) {
            for &w in bs {
                let above = match layer[&v] {
                    AtomLayer::Chain(n) => AtomLayer::Chain(n + 1),
                    AtomLayer::Dev(key, n) => AtomLayer::Dev(key, n + 1),
                };
                let lw = layer.get_mut(&w).unwrap();
                *lw = (*lw).max(above);
                let i = indeg.get_mut(&w).unwrap();
                *i -= 1;
                if *i == 0 {
                    queue.push(w);
                }
            }
        }
    }
    let mut names: HashMap<Placed, String> = HashMap::new();
    for n in &nodes {
        let d = decls.get_index(n.1.decl()).unwrap().0;
        let name = atom_name(d, layer[n]);
        plan.atoms.entry(name.clone()).or_insert_with(|| PlanAtom { decl: d.clone(), layer: layer[n] });
        names.insert(*n, name);
    }

    // each component's slots and chain lists
    for (ci, chains) in chain_of.iter().enumerate() {
        let pc = &mut plan.components[ci];
        let mut shapes: IndexMap<Vec<(usize, bool)>, Vec<Vec<String>>> = IndexMap::new();
        for ch in chains {
            let name = |si: usize, d: usize| names[&node(&own_comp, &own_slot, (ci, si, d))].clone();
            if let [(si, Some(d))] = ch.as_slice() {
                let n = name(*si, *d);
                if !pc.slots[*si].contains(&n) {
                    pc.slots[*si].push(n);
                }
                continue;
            }
            plan.stats.chains += 1;
            let shape: Vec<(usize, bool)> = ch.iter().map(|(si, d)| (*si, d.is_none())).collect();
            let lists = shapes.entry(shape).or_insert_with(|| vec![Vec::new(); ch.len()]);
            for (i, (si, d)) in ch.iter().enumerate() {
                if let Some(d) = d {
                    let n = name(*si, *d);
                    if !lists[i].contains(&n) {
                        lists[i].push(n);
                    }
                }
            }
        }
        plan.stats.shapes += shapes.len();
        pc.chains = shapes
            .into_iter()
            .map(|(shape, lists)| shape.iter().zip(lists).map(|((si, _), l)| (*si, l.join(" "))).collect())
            .collect();
    }
    Ok(plan)
}

/// Write a plan into the document it was made from: each slot's class list becomes the plan's,
/// each component gets its chains, and the plan's atoms replace the document's.
pub fn apply(doc: &mut AtomizedDocument, plan: Plan) {
    for (comp, pc) in doc.components.iter_mut().zip(plan.components) {
        for (classes, kind) in pc.slots.into_iter().zip(pc.slot_kinds) {
            match kind {
                SlotKind::Base => comp.base_classes = classes,
                SlotKind::Option(g, o) => comp.variants[g][o] = classes,
                SlotKind::Compound(x) => comp.compound_variants[x].class_refs = classes,
            }
        }
        comp.chain = pc.chains;
    }
    doc.utilities.clear();
    doc.chain_atoms = plan.atoms;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_objects_iterate_integer_keys_first() {
        assert_eq!(js_key_order(&["S", "2", "M", "1", "01"]), vec![3, 1, 0, 2, 4]);
        assert_eq!(js_key_order(&["true", "false"]), vec![0, 1]);
    }

    #[test]
    fn languages_and_conditions() {
        assert_eq!(pseudo_element("[data-x]::before"), "::before");
        assert_eq!(condition("[data-x]::before"), "[data-x]");
        assert_eq!(condition("::part(x):hover"), ":hover");
        assert_eq!(pseudo_element("[data-x]:hover:before"), "::before");
        assert_eq!(condition(":hover:before"), ":hover");
        assert_eq!(pseudo_element(":first-child"), "");
        assert!(exclusive_langs(":lang(ar)", ":is(:lang(he),:lang(fa))"));
        assert!(!exclusive_langs(":lang(zh)", ":lang(zh-HK)"));
        let d = |rest: &str| Decl { at: vec![], rest: rest.into(), key: "color".into(), value: "red".into() };
        assert!(general(&d(":lang(zh)"), &d(":lang(zh-HK)")));
        assert!(!general(&d(":lang(zh-HK)"), &d(":lang(zh)")));
        assert!(general(&d(""), &d("[data-x]")));
        assert!(!general(&d("[data-x]"), &d("")));
    }

    #[test]
    fn logical_and_physical_sides_overlap() {
        let o = |a: &str, b: &str| DeclFacts::new(a, "").overlaps(&DeclFacts::new(b, ""));
        assert!(o("padding", "padding-inline-end"));
        assert!(o("all", "color") && o("border", "all") && !o("all", "--x"));
        assert!(o("margin", "margin-block"));
        assert!(o("width", "inline-size"));
        assert!(o("border-top-color", "border-inline-start"));
        assert!(o("border-radius", "border-end-start-radius"));
        assert!(o("inset", "inset-inline"));
        assert!(o("scroll-margin-block", "scroll-margin-block-end"));
        assert!(o("corner-top-shape", "corner-start-end-shape"));
        assert!(o("word-wrap", "overflow-wrap") && o("-webkit-mask", "mask-image"));
        assert!(!o("grid-row-gap", "column-gap"));
        assert!(!o("padding-top", "padding-left"));
        assert!(!o("padding-inline-start", "padding-block-start"));
        assert!(!o("width", "height"));
        assert!(!o("margin", "padding-inline"));
        assert!(!o("border-top-color", "border-inline-start-width"));
        assert!(!o("grid-row-start", "padding-inline-start"));
    }

    #[test]
    fn guards_keep_states_apart() {
        assert!(exclusive_guards("[data-hovered]:not([data-pressed],[data-disabled])", "[data-pressed]"));
        assert!(!exclusive_guards("[data-hovered]:not([data-pressed])", "[data-selected]"));
        assert!(!exclusive_guards("[data-hovered]:not(.btn--quiet[data-pressed])", "[data-pressed]"));
        assert!(exclusive_guards(":hover", ":focus:not(:hover)"));
        let (r, e) = requires_excludes(":lang(ar)[data-x]:not([data-y])");
        assert_eq!((r.len(), e.len()), (2, 1));
        let (r, e) = requires_excludes(":is(:lang(a),:lang(b))[data-x]:not(:is([data-y],[data-z]))");
        assert_eq!(r, BTreeSet::from([":is(:lang(a),:lang(b))".to_string(), "[data-x]".to_string()]));
        assert_eq!(e, BTreeSet::from([":is([data-y],[data-z])".to_string()]));
    }

    #[test]
    fn cycles_are_found() {
        let (a, b) = (Node::Shared(0), Node::Shared(1));
        let edges = HashMap::from([(a, BTreeSet::from([b])), (b, BTreeSet::from([a]))]);
        assert_eq!(cycles(&[a, b], &edges), vec![vec![a, b]]);
        let edges = HashMap::from([(a, BTreeSet::from([b]))]);
        assert!(cycles(&[a, b], &edges).is_empty());
    }
}
