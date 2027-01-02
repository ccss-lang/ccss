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

use crate::ast::{Property, Span};
use crate::atomize::{same_element_suffix, state_suffix};
use crate::chains::{pseudo_element, DeclFacts};
use crate::kept::KeptRule;
use crate::layers::{covers, specificity, split_top_level, Spec};
use crate::lower::ResolvedComponent;
use crate::module_loader::{compose_tokens, PassThrough};
use crate::order::{cut, Body};
use crate::tsgen::export_name;
use std::collections::{HashMap, HashSet};
use std::path::Path;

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

    /// The pairs, by component, but for those of a class `components` doesn't have.
    fn of(&self, components: &[ResolvedComponent<'_>]) -> Vec<(usize, usize)> {
        if self.pairs.is_empty() {
            return Vec::new();
        }
        let by_export: HashMap<String, usize> =
            components.iter().enumerate().map(|(i, c)| (export_name(&c.scoped_name), i)).collect();
        let found = |(over, other): &(String, String)| Some((*by_export.get(over)?, *by_export.get(other)?));
        self.pairs.iter().filter_map(found).filter(|(a, b)| a != b).collect()
    }
}

/// Every component's rank, with [`Uses`] counted, and the pairs it could and couldn't keep.
#[derive(Debug, Default)]
pub struct Ranked {
    /// By component: 0 for one above nothing, else one more than the highest it's above.
    pub ranks: Vec<u32>,
    /// The pairs kept, as (the winner, the other), by component.
    pub over: Vec<(usize, usize)>,
    /// The pairs whose other already has to win over the winner (it composes it, or the app puts
    /// the two together both ways), where that shows.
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
    /// A property both set, by rules of one specificity, each its own way.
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
        let mut seen = HashSet::new();
        for (a, b) in uses.of(components) {
            if !seen.insert((a, b)) || sets.shared(a, b, |_, _| true).is_none() {
                continue;
            }
            if reaches(&under, b, a) {
                if sets.shared(a, b, |x, y| x.order_shows(y)).is_some() {
                    out.unmet.push((a, b));
                }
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
                    if !reaches(&under, b, c) && sets.shared(c, b, |x, _| x.on.by_class).is_some() {
                        under[c].push(b);
                    }
                }
            }
        }
        for list in &uses.met {
            let on = applied(list, &by_name, &composed);
            for (n, &a) in on.iter().enumerate() {
                for &b in &on[..n] {
                    if seen.insert((a, b))
                        && let Some(prop) = sets.shared(a, b, |x, y| x.order_shows(y))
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

/// A property a component's rules set, to what, and where.
struct Set<'x> {
    prop: &'x str,
    value: &'x str,
    important: bool,
    on: On,
    says: DeclFacts,
}

impl<'x> Set<'x> {
    fn new(p: &'x Property<'_>, on: &On) -> Set<'x> {
        Set { prop: p.key, value: p.value, important: p.important, on: on.clone(), says: DeclFacts::new(p.key, &on.pseudo) }
    }

    /// Whether the two can set one value of one element, wholly or in part, whatever the at-rule.
    fn meets(&self, other: &Set) -> bool {
        self.on.other == other.on.other
            && !self.says.apart(&other.says)
            && (self.says.overlaps(&other.says) || covers(self.prop, other.prop) || covers(other.prop, self.prop))
    }

    fn differs(&self, other: &Set) -> bool {
        (self.prop, self.value) != (other.prop, other.value)
    }

    /// Whether an element with both looks different with the two the other way round. It doesn't
    /// where they say the same, or where specificity or an `!important` settles it, in both builds.
    /// Two `!important`s keep no order to begin with.
    fn order_shows(&self, other: &Set) -> bool {
        self.on.spec == other.on.spec && !self.important && !other.important && self.differs(other)
    }
}

/// What each component sets, itself and by what it composes, worked out for those asked about.
struct Sets<'c, 'x> {
    components: &'c [ResolvedComponent<'x>],
    composed: &'c [Vec<usize>],
    of: HashMap<usize, Vec<Set<'c>>>,
}

impl Sets<'_, '_> {
    /// A property of `a`'s that `b` sets too, wholly or in part, whatever the at-rule, by declarations
    /// that `meet`.
    fn shared(&mut self, a: usize, b: usize, meet: fn(&Set, &Set) -> bool) -> Option<String> {
        self.find(a);
        self.find(b);
        let (a, b) = (&self.of[&a], &self.of[&b]);
        a.iter().find(|x| b.iter().any(|y| meet(x, y) && x.meets(y))).map(|x| x.prop.to_string())
    }

    fn find(&mut self, i: usize) {
        if self.of.contains_key(&i) {
            return;
        }
        let (mut had, mut out) = (HashSet::new(), Vec::new());
        for j in with_composed(self.composed, i) {
            own(&self.components[j], |p, on| {
                if had.insert((p.key, p.value, p.important, on.clone())) {
                    out.push(Set::new(p, on));
                }
            });
        }
        self.of.insert(i, out);
    }
}

/// `i`, then all it composes, directly or through others.
fn with_composed(composed: &[Vec<usize>], i: usize) -> Vec<usize> {
    let (mut stack, mut seen, mut out) = (vec![i], HashSet::new(), Vec::new());
    while let Some(j) = stack.pop() {
        if seen.insert(j) {
            out.push(j);
            stack.extend(&composed[j]);
        }
    }
    out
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

/// Every declaration `c` itself writes, in its options and compounds too, and where it sets it.
fn own<'c, 'x>(c: &'c ResolvedComponent<'x>, mut declared: impl FnMut(&'c Property<'x>, &On)) {
    let options = c.variants.values().flat_map(|g| g.values()).map(|o| (Body::of_option(o), &o.scoped_class));
    let compounds = c.compound_variants.iter().map(|x| (Body::of_compound(x), &x.scoped_class));
    for (body, class) in std::iter::once((Body::of_component(c), &c.scoped_name)).chain(options).chain(compounds) {
        each(&body, &format!(".{class}"), &mut declared);
    }
}

/// Every declaration of `body`, whose class is `lead`, and where each selector of its rule sets it.
fn each<'c, 'x>(body: &Body<'c, 'x>, lead: &str, mut declared: impl FnMut(&'c Property<'x>, &On)) {
    let mut rule = |selector: &str, by_class: bool, properties: &'c [Property<'x>]| {
        let on: Vec<On> = split_top_level(selector, ',').into_iter().map(|s| on(s, lead, by_class)).collect();
        properties.iter().for_each(|p| on.iter().for_each(|on| declared(p, on)));
    };
    for mi in std::iter::once(None).chain((0..body.at_blocks.len()).map(Some)) {
        rule(lead, false, body.props(mi));
        for block in body.states(mi) {
            let selector = format!("{lead}{}", state_suffix(block.selector));
            rule(&selector, false, &block.properties);
        }
        for nested in body.nested(mi) {
            let by_class = same_element_suffix(&nested.css_selector, lead).is_none();
            rule(&nested.css_selector, by_class, &nested.properties);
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

// ── What isn't put in order ──────────────────────────────────────────────────

/// Where a warning is said: in a component's file, or in the file.
pub(crate) enum Said<'p> {
    Component(usize),
    File(&'p Path),
}

/// The warnings for classes that meet on one element, by `@compose` or as `uses` says, where a
/// declaration is outside the order ccss keeps, each at the declaration or the rule:
/// - two `!important`s, which are in no layer: of two alike in specificity, the one whose sheet
///   loads last wins ([`importants`]);
/// - a class's rule written outside it, at a file's top: its layer is over every class's, so it wins
///   over a class that's to win over its own ([`written_outside`]).
///
/// The first `project` of `components` are the project's own, and `files` the rest of what its files
/// hold.
pub(crate) fn unkept<'p>(
    components: &[ResolvedComponent<'_>],
    project: usize,
    uses: &Uses,
    files: &[(&'p Path, &'p PassThrough<'_>)],
) -> Vec<(Said<'p>, Span, String)> {
    let marked = marked(components);
    let by_name: HashMap<&str, usize> = components.iter().enumerate().map(|(i, c)| (c.scoped_name.as_str(), i)).collect();
    let rules = class_rules(&by_name, files);
    if marked.is_empty() && rules.is_empty() {
        return Vec::new();
    }
    let index = |t: &str| by_name.get(t).copied();
    let composed: Vec<Vec<usize>> =
        components.iter().map(|c| compose_tokens(c).into_iter().filter_map(index).collect()).collect();
    let met = uses.of(components);
    let mut out = importants(components, project, &index, &composed, &met, &marked);
    out.extend(written_outside(components, project, &index, &composed, &met, &rules));
    out
}

/// What each component that has an `!important` sets with one, itself, and where.
fn marked<'c>(components: &'c [ResolvedComponent<'_>]) -> HashMap<usize, Vec<(Set<'c>, Span)>> {
    let mut out: HashMap<usize, Vec<(Set, Span)>> = HashMap::new();
    for (i, c) in components.iter().enumerate() {
        own(c, |p, on| {
            if p.important {
                out.entry(i).or_default().push((Set::new(p, on), p.span));
            }
        });
    }
    out
}

/// The `!important`s of two classes that meet: each pair of classes once.
fn importants<'p>(
    components: &[ResolvedComponent<'_>],
    project: usize,
    index: &dyn Fn(&str) -> Option<usize>,
    composed: &[Vec<usize>],
    met: &[(usize, usize)],
    marked: &HashMap<usize, Vec<(Set<'_>, Span)>>,
) -> Vec<(Said<'p>, Span, String)> {
    const ORDER: &str = "ccss doesn't put two `!important`s in order. Without them, the one written later wins";
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    // A property of `a`'s that `b` sets another way, and where `a` does.
    let mut clash = |a: usize, b: usize| -> Option<(&str, &Span)> {
        let (x, y) = (marked.get(&a)?, marked.get(&b)?);
        if a == b || !seen.insert((a.min(b), a.max(b))) {
            return None;
        }
        let alike = |x: &Set| y.iter().any(|(y, _)| x.on.spec == y.on.spec && x.differs(y) && x.meets(y));
        x.iter().find(|(x, _)| alike(x)).map(|(x, span)| (x.prop, span))
    };
    let here = |prop: &str, other: usize| {
        let other = &components[other].scoped_name;
        format!("`{prop}` is `!important` here and in `.{other}`, which meets this class on one element, and {ORDER}")
    };
    if marked.is_empty() {
        return out;
    }
    for (i, c) in components[..project].iter().enumerate() {
        for &j in &with_composed(composed, i)[1..] {
            if let Some((prop, span)) = clash(i, j) {
                out.push((Said::Component(i), *span, here(prop, j)));
            }
        }
        // Two it composes, in its base or in it and one option.
        let options = c.variants.values().flat_map(|g| g.values());
        let lists = std::iter::once((&[][..], &c.compose_spans)).chain(options.map(|o| (&o.composed[..], &o.compose_spans)));
        for (more, spans) in lists {
            let tokens: Vec<&String> = c.base_composed.iter().chain(more).collect();
            for (n, later) in tokens.iter().enumerate() {
                for earlier in &tokens[..n] {
                    let (Some(a), Some(b)) = (index(later), index(earlier)) else { continue };
                    for &j in &with_composed(composed, a) {
                        for &k in &with_composed(composed, b) {
                            if reaches(composed, j, k) || reaches(composed, k, j) {
                                continue; // said where the one composes the other
                            }
                            if let Some((prop, _)) = clash(j, k) {
                                let span = spans.get(*later).or(c.compose_spans.get(*later)).unwrap_or(&c.span);
                                let (j, k) = (&components[j].scoped_name, &components[k].scoped_name);
                                let message = format!("`.{j}` and `.{k}` both set `{prop}` with `!important`, and {ORDER}");
                                out.push((Said::Component(i), *span, message));
                            }
                        }
                    }
                }
            }
        }
    }
    for &(a, b) in met {
        for &j in &with_composed(composed, a) {
            for &k in &with_composed(composed, b) {
                // Said in the project's own file, where one of the two is a reference sheet's.
                let (j, k) = if j < project { (j, k) } else { (k, j) };
                if j < project && let Some((prop, span)) = clash(j, k) {
                    out.push((Said::Component(j), *span, here(prop, k)));
                }
            }
        }
    }
    out
}

/// A rule at a file's top that could be written in the class it's for: `.button:hover { … }`, or
/// `.button { … }` in an at-rule.
struct ClassRule<'p> {
    file: &'p Path,
    span: &'p Span,
    /// The at-rule it's in, if in one.
    at: Option<&'p str>,
    selector: String,
    /// What the selector has after the class.
    suffix: String,
    class: usize,
    spec: Spec,
    /// The properties it sets, and to what where that's read.
    sets: Vec<(String, Option<&'p str>)>,
}

fn class_rules<'p>(by_name: &HashMap<&str, usize>, files: &[(&'p Path, &'p PassThrough<'_>)]) -> Vec<ClassRule<'p>> {
    let mut out = Vec::new();
    let mut add = |file: &'p Path, span: &'p Span, at, list: &str, sets: Vec<(String, Option<&'p str>)>| {
        for selector in split_top_level(list, ',').into_iter().map(str::trim) {
            let Some(name) = selector.strip_prefix('.') else { continue };
            let end = name.find(|c: char| !c.is_alphanumeric() && c != '-' && c != '_').unwrap_or(name.len());
            let (Some(&class), lead) = (by_name.get(&name[..end]), &selector[..end + 1]) else { continue };
            let suffix = if selector == lead { Some("") } else { same_element_suffix(selector, lead) };
            let Some(suffix) = suffix else { continue };
            let (selector, suffix, spec) = (selector.to_string(), suffix.to_string(), specificity(list));
            out.push(ClassRule { file, span, at, selector, suffix, class, spec, sets: sets.clone() });
        }
    };
    for (file, rest) in files {
        for rule in rest.css_rules.iter().filter(|r| r.selector.contains('.')) {
            let sets = rule.properties.iter().filter(|p| !p.important).map(|p| (p.key.to_string(), Some(p.value)));
            add(file, &rule.span, None, rule.selector, sets.collect());
        }
        for block in &rest.media {
            for rule in KeptRule::of_body(&block.body) {
                let sets = rule.props.into_iter().map(|p| (p, None)).collect();
                add(file, &block.span, Some(block.keyword), &rule.selector, sets);
            }
        }
    }
    out
}

/// The `rules` of a class that win over a class written to win over it: one the app puts after it, or
/// one that composes it. Each with each such class once.
fn written_outside<'p>(
    components: &[ResolvedComponent<'_>],
    project: usize,
    index: &dyn Fn(&str) -> Option<usize>,
    composed: &[Vec<usize>],
    met: &[(usize, usize)],
    rules: &[ClassRule<'p>],
) -> Vec<(Said<'p>, Span, String)> {
    let mut out = Vec::new();
    for rule in rules {
        let lead = format!(".{}", components[rule.class].scoped_name);
        let on = on(&rule.selector, &lead, false);
        // Whether the rule sets what `p` does, set where `at` says, another way.
        let sets = |p: &Property<'_>, at: &On| {
            let theirs = Set::new(p, at);
            !p.important
                && at.spec == rule.spec
                && rule.sets.iter().any(|(prop, value)| {
                    let ours = Set { prop, value: value.unwrap_or(""), important: false, on: on.clone(), says: DeclFacts::new(prop, &on.pseudo) };
                    ours.differs(&theirs) && ours.meets(&theirs)
                })
        };
        // The class over it, with the source offset its declarations count from: those a composer
        // writes before its `@compose` are under what it composes.
        let mut over: Vec<(usize, usize)> = Vec::new();
        for &(a, b) in met {
            if with_composed(composed, b).contains(&rule.class) {
                let under = with_composed(composed, b);
                over.extend(with_composed(composed, a).into_iter().filter(|w| !under.contains(w)).map(|w| (w, 0)));
            }
        }
        for (i, c) in components[..project].iter().enumerate() {
            let options = c.variants.values().flat_map(|g| g.values()).map(|o| &o.compose_spans);
            let from = std::iter::once(&c.compose_spans)
                .chain(options)
                .flatten()
                .filter(|(token, _)| index(token).is_some_and(|t| with_composed(composed, t).contains(&rule.class)))
                .map(|(_, span)| span.start)
                .max();
            over.extend(from.map(|from| (i, from)));
        }
        let mut seen = HashSet::new();
        for (w, from) in over {
            let mut found = None;
            own(&components[w], |p, at| {
                if found.is_none() && p.span.start >= from && sets(p, at) {
                    found = Some(p.key);
                }
            });
            let Some(prop) = found.filter(|_| seen.insert(w)) else { continue };
            let (selector, over) = (&rule.selector, &components[w].scoped_name);
            let fix = match (rule.at, &rule.suffix[..]) {
                (None, suffix) => format!("Write it in `{lead}`, as `&{suffix} {{ … }}`"),
                (Some(at), "") => format!("Write the `{at}` in `{lead}`, with the declarations in it"),
                (Some(at), suffix) => format!("Write the `{at}` in `{lead}`, with `&{suffix} {{ … }}` in it"),
            };
            let message = format!(
                "`{selector}` is written outside `{lead}`, so its `{prop}` wins over the one in `.{over}`, which is written to win over `{lead}`. {fix}"
            );
            out.push((Said::File(rule.file), *rule.span, message));
        }
    }
    out
}
