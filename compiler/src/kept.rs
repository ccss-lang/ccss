//! The rules production keeps as written beside its atoms: a nested rule that isn't only of the
//! class's own element (`.dark .dot`, `.dot:hover, .dot:focus`, `.card > .title`) and every
//! top-level one. Each stays in the layer the dev build gives it, above `ccss.o`, where the atoms
//! are. So an atom that wins in dev over a kept rule its element can match has to leave `ccss.o` for
//! its own dev layer: [`Kept`] tells the chain plan ([`crate::chains`]) which do.

use crate::chains::{DeclFacts, SlotKind};
use crate::layers::{split_rules, split_top_level, LayerKey};
use crate::outside::without_comments;
use crate::prod::{block_end, prelude_end, string_end};
use crate::tsgen::ListNames;
use std::collections::{BTreeSet, HashMap, HashSet};

/// A rule production keeps as written, its selector without comments, with the properties it sets,
/// those `!important` left out: they're unlayered, and beat every atom that isn't.
#[derive(Clone, Debug)]
pub struct KeptRule {
    pub key: LayerKey,
    pub selector: String,
    pub props: Vec<String>,
}

impl KeptRule {
    /// The rule, unless no atom could lose to it: one that sets nothing, or names no class, and so
    /// sits below every atom.
    pub fn new(key: LayerKey, selector: &str, props: Vec<String>) -> Option<KeptRule> {
        let atoms_win = (key.spec.0, key.spec.1) == (0, 0);
        (!props.is_empty() && !atoms_win).then(|| KeptRule { key, selector: without_comments(selector), props })
    }

    /// The rules in the body of a top-level at-rule block, which is kept as text.
    pub fn of_body(body: &str) -> Vec<KeptRule> {
        let mut out = Vec::new();
        for (selector, text) in split_rules(body) {
            read(&without_comments(&text), None, LayerKey::top_level(&selector), &mut out);
        }
        out
    }
}

/// The rules of `text`, which holds no comments, all in the layer `key` gives, those nested in one too. `parent` is the
/// selector `text` is nested in.
fn read(text: &str, parent: Option<&str>, key: LayerKey, out: &mut Vec<KeptRule>) {
    let (mut i, mut props) = (0, Vec::new());
    while i < text.len() {
        let (end, term) = prelude_end(text, i);
        let head = text[i..end].trim();
        if term != b'{' {
            if let Some((prop, value)) = head.split_once(':')
                && !value.trim_end().to_ascii_lowercase().ends_with("important")
            {
                props.push(prop.trim().to_string());
            }
            i = end + 1;
            continue;
        }
        let close = block_end(text, end);
        let inner = &text[end + 1..(close - 1).max(end + 1)];
        if head.starts_with("--") {
            props.push(head.split(':').next().unwrap_or(head).trim().to_string());
        } else if head.starts_with('@') {
            read(inner, parent, key, out);
        } else {
            let selector = match parent {
                None => head.to_string(),
                Some(p) if head.contains('&') => head.replace('&', &format!(":is({p})")),
                Some(p) => format!(":is({p}) {head}"),
            };
            read(inner, Some(&selector), key, out);
        }
        i = close;
    }
    out.extend(parent.and_then(|selector| KeptRule::new(key, selector, props)));
}

/// The end of what the bracket or parenthesis at `i` opens, past the one closing it.
fn closed(b: &[u8], mut i: usize) -> usize {
    let mut depth = 0;
    while i < b.len() {
        match b[i] {
            b'"' | b'\'' => {
                i = string_end(b, i);
                continue;
            }
            b'\\' => i += 1,
            b'(' | b'[' => depth += 1,
            b')' | b']' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    b.len()
}

/// What a selector's last compound asks of the element it selects: the classes it names, and its
/// states and pseudo-element (`.card > .title:hover::before` is `title` and `:hover::before`).
fn subject(selector: &str) -> (Vec<&str>, String) {
    let s = selector.trim();
    let b = s.as_bytes();
    // the end of an identifier from `i`, escapes included
    let ident = |mut i: usize| {
        while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'-' | b'_' | b'\\') || !b[i].is_ascii()) {
            i += if b[i] == b'\\' { 2 } else { 1 };
        }
        i.min(b.len())
    };
    let (mut classes, mut rest, mut i) = (Vec::new(), String::new(), 0);
    while i < b.len() {
        match b[i] {
            b'.' => {
                let end = ident(i + 1);
                classes.push(&s[i + 1..end]);
                i = end;
            }
            b'[' | b':' => {
                let start = i;
                if b[i] == b':' {
                    i += if b.get(i + 1) == Some(&b':') { 2 } else { 1 };
                    i = ident(i);
                }
                if matches!(b.get(i), Some(b'[' | b'(')) {
                    i = closed(b, i);
                }
                rest.push_str(&s[start..i]);
            }
            b'#' => i = ident(i + 1),
            c if c.is_ascii_whitespace() || matches!(c, b'>' | b'+' | b'~') => {
                classes.clear();
                rest.clear();
                i += 1;
            }
            // a type, `*` or a namespace: which elements a class is put on isn't known
            _ => i = ident(i).max(i + 1),
        }
    }
    (classes, rest)
}

/// One declaration of a kept rule, for one of its selectors.
pub(crate) struct Entry<'k> {
    key: LayerKey,
    /// The classes its last compound names that some component's element holds in dev.
    classes: Vec<&'k str>,
    facts: DeclFacts,
}

/// A build's kept rules, by the elements they can match.
pub struct Kept<'k> {
    names: &'k [ListNames],
    /// Whether they're every file's. A file built alone doesn't know the others' rules, so its
    /// atoms keep the very layers dev gives them ([`Kept::gather`]).
    whole: bool,
    /// By layer, the lowest first.
    entries: Vec<Entry<'k>>,
    /// The entries naming no such class, which can match any element, by each longhand they set
    /// and each box family they write a side of.
    any: HashMap<String, Vec<usize>>,
    /// The others, by each of their classes.
    of_class: HashMap<&'k str, Vec<usize>>,
}

/// A kept declaration that can match a component's element, and for each class of the component's it
/// needs beside the base's, the slots that hold it.
type Held<'a, 'k> = (&'a Entry<'k>, Vec<Vec<usize>>);

impl<'k> Kept<'k> {
    /// `names` are the classes each component's lists hold in dev, by component.
    /// `whole` says whether `rules` are a whole build's.
    pub fn new(rules: &'k [KeptRule], names: &'k [ListNames], whole: bool) -> Kept<'k> {
        let held: HashSet<&str> = if rules.is_empty() { HashSet::new() } else { names.iter().flat_map(all_names).collect() };
        let mut entries = Vec::new();
        for r in rules {
            for selector in split_top_level(&r.selector, ',') {
                let (classes, rest) = subject(selector);
                let classes: Vec<&str> = classes.into_iter().filter(|c| held.contains(c)).collect();
                entries.extend(r.props.iter().map(|p| Entry { key: r.key, classes: classes.clone(), facts: DeclFacts::new(p, &rest) }));
            }
        }
        entries.sort_by_key(|e| e.key);
        let mut kept = Kept { names, whole, entries, any: HashMap::new(), of_class: HashMap::new() };
        for (i, e) in kept.entries.iter().enumerate() {
            for class in &e.classes {
                kept.of_class.entry(class).or_default().push(i);
            }
            if e.classes.is_empty() {
                for name in e.facts.sets() {
                    let list = kept.any.entry(name.to_string()).or_default();
                    if list.last() != Some(&i) {
                        list.push(i);
                    }
                }
            }
        }
        kept
    }

    /// The lowest layer of a rule that can match any element and there sets some of what `facts`
    /// sets.
    pub(crate) fn lowest(&self, facts: &DeclFacts) -> Option<LayerKey> {
        let meets = |i: &&usize| self.entries[**i].facts.meets(facts);
        if facts.sets().any(|name| name == "all") {
            return self.any.values().filter_map(|list| list.iter().find(meets)).map(|&i| self.entries[i].key).min();
        }
        facts.sets().chain(["all"]).filter_map(|name| self.any.get(name)?.iter().find(meets)).map(|&i| self.entries[i].key).min()
    }

    /// In a whole build, give atoms' dev layers with no kept rule between them one name, so an atom
    /// in two of them is written once: which of two atoms in such layers wins is the chain plan's
    /// to order, by sublayers.
    pub(crate) fn gather<'r>(&self, layers: impl Iterator<Item = &'r mut LayerKey>) {
        if !self.whole {
            return;
        }
        let mut top = None;
        let mut above = Vec::new();
        for key in layers {
            match self.entries.get(self.entries.partition_point(|e| e.key < *key)) {
                Some(e) => *key = e.key,
                None => {
                    top = top.max(Some(*key));
                    above.push(key);
                }
            }
        }
        for key in above {
            *key = top.unwrap_or(*key);
        }
    }

    /// The declarations of rules naming a class of component `ci`, whose slots are `kinds`. Another
    /// class they name, of none of its slots, is another component's, which its element may have too.
    pub(crate) fn of_component(&self, ci: usize, kinds: &[SlotKind]) -> Vec<Held<'_, 'k>> {
        let Some(names) = self.names.get(ci) else { return Vec::new() };
        if !all_names(names).any(|n| self.of_class.contains_key(n)) {
            return Vec::new();
        }
        let mut slots: HashMap<&str, Vec<usize>> = HashMap::new();
        for (si, kind) in kinds.iter().enumerate() {
            let list = match *kind {
                SlotKind::Base => names.base.as_slice(),
                SlotKind::Option(g, o) => names.options[g][o].as_slice(),
                SlotKind::Compound(x) => std::slice::from_ref(&names.compounds[x]),
            };
            for name in list {
                slots.entry(name).or_default().push(si);
            }
        }
        let entries: BTreeSet<usize> = slots.keys().filter_map(|name| self.of_class.get(name)).flatten().copied().collect();
        let held = |i: usize| {
            let entry = &self.entries[i];
            // the base's slot is always on
            let needs = entry.classes.iter().filter_map(|c| slots.get(c)).filter(|slots| !slots.contains(&0));
            (entry, needs.cloned().collect())
        };
        entries.into_iter().map(held).collect()
    }
}

/// Whether a kept declaration of `held` sits below `key` and can meet a declaration of slot `slot`
/// with `facts`. `together` says whether two slots can be on at once.
pub(crate) fn below(held: &[Held<'_, '_>], key: LayerKey, slot: usize, facts: &DeclFacts, together: impl Fn(usize, usize) -> bool) -> bool {
    held.iter().any(|(e, needs)| {
        e.key < key && needs.iter().all(|slots| slots.iter().any(|&s| together(s, slot))) && e.facts.meets(facts)
    })
}

fn all_names(names: &ListNames) -> impl Iterator<Item = &str> {
    names.base.iter().chain(names.options.iter().flatten().flatten()).chain(&names.compounds).map(String::as_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_selectors_last_compound_is_what_it_selects() {
        let of = |s| {
            let (classes, rest) = subject(s);
            format!("{} {rest}", classes.join("+"))
        };
        assert_eq!(of(".dark .dot"), "dot ");
        assert_eq!(of(".card:hover > .title.on:focus::before"), "title+on :focus::before");
        assert_eq!(of(".card > *"), " ");
        assert_eq!(of("a.dot[href=\"a b.c\"]:not(.x, :is(.y > .z))"), "dot [href=\"a b.c\"]:not(.x, :is(.y > .z))");
        assert_eq!(of(".sm\\:p-4:hover"), "sm\\:p-4 :hover");
    }

    #[test]
    fn an_at_rules_body_is_read_nested_rules_too() {
        let read: Vec<(String, String)> = KeptRule::of_body(
            "{ .a { color: red; margin: 0 !important; &:hover { padding: 0 } > b { gap: 1px } } \
               @supports (color: red) { .b, .c { --x: { a: b }; width: 1px } } p { color: red } \
               .d::before /* c */ { /* why; */ gap: 1px; /* no */ margin: 0 !important /* d */ } }",
        )
        .into_iter()
        .map(|r| (r.selector, r.props.join(" ")))
        .collect();
        let want = [(":is(.a):hover", "padding"), (":is(.a) > b", "gap"), (".a", "color"), (".b, .c", "--x width"), (".d::before", "gap")];
        assert_eq!(read, want.map(|(s, p)| (s.to_string(), p.to_string())));
    }
}
