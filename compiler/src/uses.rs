//! Which classes meet on one element where the app puts them together, and which of them wins.
//!
//! CSS gives a class list no order: of two classes that set one property, the rule written later
//! wins, wherever each class stands in the list. ccss orders the rules so that the list reads as
//! written: a class passed to a component (`buttonStyles(props, className)`) wins over the
//! component's own, and of two classes joined in one list, the later. A build can order only the
//! pairs it knows of, so whoever reads the app's code (the Vite plugin) says which there are, a line
//! each: `USE\t<the class that wins>\t<the other>`, by the names their modules export.
//!
//! A pair is one more edge in the order `@compose` gives ([`crate::atomize::compose_ranks`]): the
//! winner's layers go above the other's in both builds. Production's atoms are shared between
//! classes, so its plan also orders theirs, pair by pair ([`crate::chains::plan`]). Two classes that
//! set nothing in common need no order, and get none: it could only stand in the way of another pair's.
//!
//! What can't be read from the code is seen in the page: a dev server says which class lists its
//! elements have, a line each (`MET\t<class list>`), and is told which pairs in them nothing orders.

use crate::atomize::{same_element_suffix, state_suffix};
use crate::chains::{pseudo_element, DeclFacts};
use crate::layers::{covers, specificity, split_top_level, Spec};
use crate::lower::ResolvedComponent;
use crate::module_loader::compose_tokens;
use crate::order::{cut, Body};
use crate::tsgen::export_name;
use std::collections::{HashMap, HashSet};

/// How an app uses its classes.
#[derive(Clone, Debug, Default)]
pub struct Uses {
    /// The pairs its code puts together, as (the winner, the other), by export name.
    pairs: Vec<(String, String)>,
    /// The class lists its elements have had in the page.
    met: Vec<String>,
}

impl Uses {
    /// Take `line` if it's a `USE` or a `MET` line. Whether it was one.
    pub fn read(&mut self, line: &str) -> bool {
        if let Some((over, under)) = line.strip_prefix("USE\t").and_then(|rest| rest.split_once('\t')) {
            self.pairs.push((over.to_string(), under.to_string()));
        } else if let Some(list) = line.strip_prefix("MET\t") {
            self.met.push(list.to_string());
        } else {
            return false;
        }
        true
    }

    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty() && self.met.is_empty()
    }
}

/// Every component's rank, with [`Uses`] counted, and the pairs it could and couldn't keep.
#[derive(Debug, Default)]
pub struct Ranked {
    /// By component: 0 for one above nothing, else one more than the highest it's above.
    pub ranks: Vec<u32>,
    /// The pairs kept, as (the winner, the other), by component.
    pub over: Vec<(usize, usize)>,
    /// The pairs whose other already has to win over the winner: it composes it, or the app puts
    /// the two together both ways.
    pub unmet: Vec<(usize, usize)>,
    /// The pairs met in the page that no `USE` line is for, and whose order would show.
    pub unordered: Vec<Unordered>,
}

/// Two classes met on one element that nothing orders.
#[derive(Clone, Debug, PartialEq)]
pub struct Unordered {
    /// The component whose class comes later in the list.
    pub later: String,
    pub earlier: String,
    /// A property both set, by rules of one specificity.
    pub prop: String,
    /// The first class list they were met in.
    pub list: String,
}

/// Rank `components` by what each composes and by `uses`. What a component composes is under it
/// whatever the app does with the two; of two pairs that contradict each other, the first is kept.
pub fn rank(components: &[ResolvedComponent<'_>], uses: &Uses) -> Ranked {
    let by_name: HashMap<&str, usize> = components.iter().enumerate().map(|(i, c)| (c.scoped_name.as_str(), i)).collect();
    let mut under: Vec<Vec<usize>> = components
        .iter()
        .map(|c| compose_tokens(c).into_iter().filter_map(|t| by_name.get(t).copied()).collect())
        .collect();
    let mut out = Ranked::default();
    if !uses.is_empty() {
        let composed = under.clone();
        let mut sets = Sets { components, composed: &composed, of: HashMap::new() };
        let by_export: HashMap<String, usize> =
            components.iter().enumerate().map(|(i, c)| (export_name(&c.scoped_name), i)).collect();
        let mut seen = HashSet::new();
        for (over, other) in &uses.pairs {
            let (Some(&a), Some(&b)) = (by_export.get(over), by_export.get(other)) else { continue };
            if a == b || !seen.insert((a, b)) || sets.shared(a, b, |_, _| true).is_none() {
                continue;
            }
            if reaches(&under, b, a) {
                out.unmet.push((a, b));
            } else {
                under[a].push(b);
                out.over.push((a, b));
            }
        }
        // Production writes a rule that isn't atoms (`> svg` in `.card`) once, by the class it's
        // written in: what the winner composes has to be over the other too, for its rules to be.
        // After every pair, so it's never at the cost of one.
        for &(a, b) in &out.over {
            let (mut stack, mut had) = (composed[a].clone(), HashSet::new());
            while let Some(c) = stack.pop() {
                if had.insert(c) {
                    stack.extend(&composed[c]);
                    if !reaches(&under, b, c) && sets.shared(c, b, |x, _| x.by_class).is_some() {
                        under[c].push(b);
                    }
                }
            }
        }
        for list in &uses.met {
            let on = applied(list, &by_name, &composed);
            for (n, &a) in on.iter().enumerate() {
                for &b in &on[..n] {
                    // Specificity settles the rest, in both builds.
                    if seen.insert((a, b))
                        && let Some(prop) = sets.shared(a, b, |x, y| x.spec == y.spec)
                    {
                        let name = |i: usize| components[i].scoped_name.to_string();
                        out.unordered.push(Unordered { later: name(a), earlier: name(b), prop, list: list.clone() });
                    }
                }
            }
        }
    }
    out.ranks = depths(&under);
    out
}

/// The components whose classes the dev build's class list `list` holds, in its order, but for those
/// there only as part of another, which composes them. A component with an option's class there
/// (`button--size-l`) was put there itself: a `@compose` brings the class alone.
fn applied(list: &str, by_name: &HashMap<&str, usize>, composed: &[Vec<usize>]) -> Vec<usize> {
    let mut on: Vec<(usize, bool)> = Vec::new();
    for class in list.split_ascii_whitespace() {
        let option_of = || class.rmatch_indices("--").find_map(|(at, _)| by_name.get(&class[..at]));
        let (i, with_option) = match by_name.get(class) {
            Some(&i) => (i, false),
            None => match option_of() {
                Some(&i) => (i, true),
                None => continue,
            },
        };
        match on.iter_mut().find(|(j, _)| *j == i) {
            Some((_, option)) => *option |= with_option,
            None => on.push((i, with_option)),
        }
    }
    let part = |i: usize| on.iter().any(|&(j, _)| j != i && reaches(composed, j, i));
    on.iter().filter(|&&(i, option)| option || !part(i)).map(|&(i, _)| i).collect()
}

/// Where a component's rule sets its properties.
#[derive(Clone, PartialEq, Eq, Hash)]
struct On {
    /// On another element, one its nested rules select.
    other: bool,
    /// On this pseudo-element (`::before`), if any.
    pseudo: String,
    spec: Spec,
    /// Production keeps the rule by the component's class: it isn't made of atoms.
    by_class: bool,
}

/// A property a component's rules set, and where.
struct Set<'x> {
    prop: &'x str,
    on: On,
    says: DeclFacts,
}

/// What each component sets, itself and by what it composes, worked out for those asked about.
struct Sets<'c, 'x> {
    components: &'c [ResolvedComponent<'x>],
    composed: &'c [Vec<usize>],
    of: HashMap<usize, Vec<Set<'c>>>,
}

impl Sets<'_, '_> {
    /// A property of `a`'s that `b` sets too, wholly or in part, whatever the at-rule, by rules that
    /// `meet`.
    fn shared(&mut self, a: usize, b: usize, meet: fn(&On, &On) -> bool) -> Option<String> {
        self.find(a);
        self.find(b);
        let (a, b) = (&self.of[&a], &self.of[&b]);
        let same = |x: &Set, y: &Set| {
            x.on.other == y.on.other
                && meet(&x.on, &y.on)
                && !x.says.apart(&y.says)
                && (x.says.overlaps(&y.says) || covers(x.prop, y.prop) || covers(y.prop, x.prop))
        };
        a.iter().find(|x| b.iter().any(|y| same(x, y))).map(|x| x.prop.to_string())
    }

    fn find(&mut self, i: usize) {
        if self.of.contains_key(&i) {
            return;
        }
        let (mut stack, mut seen, mut had) = (vec![i], HashSet::new(), HashSet::new());
        let mut out = Vec::new();
        while let Some(j) = stack.pop() {
            if seen.insert(j) {
                stack.extend(&self.composed[j]);
                let c = &self.components[j];
                let options = c.variants.values().flat_map(|g| g.values()).map(|o| (Body::of_option(o), &o.scoped_class));
                let compounds = c.compound_variants.iter().map(|x| (Body::of_compound(x), &x.scoped_class));
                for (body, class) in std::iter::once((Body::of_component(c), &c.scoped_name)).chain(options).chain(compounds) {
                    let lead = format!(".{class}");
                    each(&body, &lead, |prop, on| {
                        if had.insert((prop, on.clone())) {
                            out.push(Set { prop, on: on.clone(), says: DeclFacts::new(prop, &on.pseudo) });
                        }
                    });
                }
            }
        }
        self.of.insert(i, out);
    }
}

/// Whether `to` is under `from`, directly or through others.
fn reaches(under: &[Vec<usize>], from: usize, to: usize) -> bool {
    let (mut stack, mut seen) = (vec![from], vec![false; under.len()]);
    while let Some(i) = stack.pop() {
        if i == to {
            return true;
        }
        if !std::mem::replace(&mut seen[i], true) {
            stack.extend(&under[i]);
        }
    }
    false
}

/// Every declaration of `body`, whose class is `lead`: its property, and where each selector of its
/// rule sets it.
fn each<'c>(body: &Body<'c, '_>, lead: &str, mut declared: impl FnMut(&'c str, &On)) {
    let mut rule = |selector: &str, by_class: bool, properties: &mut dyn Iterator<Item = &'c str>| {
        let on: Vec<On> = split_top_level(selector, ',').into_iter().map(|s| on(s, lead, by_class)).collect();
        properties.for_each(|prop| on.iter().for_each(|on| declared(prop, on)));
    };
    for mi in std::iter::once(None).chain((0..body.at_blocks.len()).map(Some)) {
        rule(lead, false, &mut body.props(mi).iter().map(|p| p.key));
        for block in body.states(mi) {
            let selector = format!("{lead}{}", state_suffix(block.selector));
            rule(&selector, false, &mut block.properties.iter().map(|p| p.key));
        }
        for nested in body.nested(mi) {
            let by_class = same_element_suffix(&nested.css_selector, lead).is_none();
            rule(&nested.css_selector, by_class, &mut nested.properties.iter().map(|p| p.key));
        }
    }
}

/// Where `selector`, one with no list, sets what its rule does, for the class `lead`.
fn on(selector: &str, lead: &str, by_class: bool) -> On {
    // What's after the last combinator.
    let subject = [' ', '>', '+', '~']
        .into_iter()
        .fold(selector.trim(), |s, combinator| split_top_level(s, combinator).pop().unwrap_or(s).trim());
    let pseudo = pseudo_element(subject).to_string();
    On { other: cut(subject, lead).len() == 1, pseudo, spec: specificity(selector), by_class }
}

/// By node, the longest way down from it. A cycle (of `@compose`s, reported elsewhere) counts as
/// ending where it closes.
fn depths(under: &[Vec<usize>]) -> Vec<u32> {
    fn depth(i: usize, under: &[Vec<usize>], memo: &mut [Option<u32>], open: &mut [bool]) -> u32 {
        if let Some(d) = memo[i] {
            return d;
        }
        if std::mem::replace(&mut open[i], true) {
            return 0;
        }
        let d = under[i].iter().map(|&j| depth(j, under, memo, open) + 1).max().unwrap_or(0);
        open[i] = false;
        memo[i] = Some(d);
        d
    }
    let mut memo = vec![None; under.len()];
    let mut open = vec![false; under.len()];
    (0..under.len()).map(|i| depth(i, under, &mut memo, &mut open)).collect()
}
