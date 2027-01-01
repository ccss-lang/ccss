//! One chain per property: the plan a component's resolver and the production layers are
//! written from.

use ccss_compiler::chains::{self, Plan, SlotKind};
use ccss_compiler::kept::{Kept, KeptRule};
use ccss_compiler::layers::AtomLayer;
use ccss_compiler::{atomize, lower, tsgen, CCSSDocument};

fn plan(src: &str) -> Plan {
    plan_and_kept(src).0
}

/// The plan, and the rules it keeps as written.
fn plan_and_kept(src: &str) -> (Plan, Vec<KeptRule>) {
    let doc = CCSSDocument::parse(src).expect("parse");
    let (media, css_rules) = (doc.media.clone(), doc.css_rules.clone());
    let resolved = lower::lower(doc).expect("lower");
    let atomized = atomize::atomize(&resolved);
    let names = tsgen::list_names(&resolved.components, &tsgen::DevRegistry::default());
    let kept = tsgen::kept_rules(&atomized, &css_rules, &media);
    let plan = chains::plan(&atomized, None, &Kept::new(&kept, &names, false), &[]).expect("plan");
    (plan, kept)
}

/// The name and layer of the atom writing `value` after `rest`.
fn atom<'p>(p: &'p Plan, rest: &str, value: &str) -> (&'p str, AtomLayer) {
    let (name, a) = p
        .atoms
        .iter()
        .find(|(_, a)| a.decl.rest == rest && a.decl.value == value)
        .unwrap_or_else(|| panic!("no atom {rest} {value}: {:?}", p.atoms));
    (name, a.layer)
}

fn slot(p: &Plan, kind: SlotKind) -> usize {
    p.components[0].slot_kinds.iter().position(|k| *k == kind).expect("slot")
}

#[test]
fn an_option_and_the_base_setting_one_property_are_one_chain() {
    let p = plan(".btn { color: grey; @variants { tone { quiet { color: navy; } loud { color: red; } } } }");
    let c = &p.components[0];
    let (grey, _) = atom(&p, "", "grey");
    let (navy, _) = atom(&p, "", "navy");
    assert!(c.slots.iter().all(|s| s.is_empty()), "no class is added on its own: {:?}", c.slots);
    assert_eq!(c.chains.len(), 1, "{:?}", c.chains);
    let ch = &c.chains[0];
    assert_eq!(ch[0], (0, grey.to_string()));
    assert!(ch.contains(&(slot(&p, SlotKind::Option(0, 0)), navy.to_string())), "{ch:?}");
    assert!(p.atoms.values().all(|a| a.layer == AtomLayer::Chain(0)), "one chain's atoms never meet: no order");
}

#[test]
fn a_state_sits_in_a_layer_above_the_plain_declaration_it_overrides() {
    let p = plan(".btn { color: grey; &[data-hovered] { color: blue; } }");
    let (grey, g) = atom(&p, "", "grey");
    let (blue, b) = atom(&p, "[data-hovered]", "blue");
    assert!(b > g, "{p:?}");
    let base = &p.components[0].slots[0];
    assert!(base.contains(&grey.to_string()) && base.contains(&blue.to_string()), "{base:?}");
}

#[test]
fn states_a_guard_keeps_apart_need_no_order() {
    let p = plan(".btn { &[data-hovered] { color: grey; } &[data-pressed] { color: blue; } }");
    let (_, g) = atom(&p, "[data-hovered]:not([data-pressed])", "grey");
    let (_, b) = atom(&p, "[data-pressed]", "blue");
    assert_eq!((g, b), (AtomLayer::Chain(0), AtomLayer::Chain(0)), "{p:?}");
    assert!(p.stats.pairs_exclusive >= 1);
}

#[test]
fn a_shorthand_and_a_longhand_it_holds_are_ordered() {
    let p = plan(".btn { padding: 4px; &[data-hovered] { padding-top: 8px; } }");
    let (_, wide) = atom(&p, "", "4px");
    let (_, narrow) = atom(&p, "[data-hovered]", "8px");
    assert!(narrow > wide, "{p:?}");
}

#[test]
fn a_broader_declaration_ranked_above_cuts_the_chain() {
    // the option's at-rule colour is outranked by the compound's plain one, which applies
    // wherever it does: when the compound is on, the at-rule chain adds nothing
    let p = plan(
        ".btn { @variants { tone { quiet { @media (min-width: 40em) { color: navy; } } } \
                           size { s { padding: 1px; } } \
                           @compound { tone[quiet], size[s] { color: red; } } } }",
    );
    let c = &p.components[0];
    let (navy, _) = atom(&p, "", "navy");
    let x = slot(&p, SlotKind::Compound(0));
    let ch = c.chains.iter().find(|ch| ch.iter().any(|(_, cl)| cl.contains(navy))).expect("chain");
    assert_eq!(ch.last(), Some(&(x, String::new())), "{ch:?}");
}

#[test]
fn the_base_an_option_and_a_compound_each_keep_their_entry() {
    // the base's colour loses to the option's whenever the option is on, and the compound's
    // whenever the compound is; nothing drops the base (no slot is always on above it)
    let p = plan(
        ".btn { color: grey; @variants { tone { quiet { color: navy; } } size { s { padding: 1px; } } \
                @compound { tone[quiet], size[s] { color: red; } } } }",
    );
    let ch = &p.components[0].chains[0];
    assert_eq!(ch.len(), 3, "{ch:?}");
}

#[test]
fn a_physical_shorthand_and_a_logical_side_are_ordered() {
    // the base's `padding: 0`, the option's `padding-inline-end`
    let p = plan(".face { padding: 0; @variants { kind { trigger { padding-inline-end: 4px; } } } }");
    let (_, wide) = atom(&p, "", "0");
    let (_, side) = atom(&p, "", "4px");
    assert!(side > wide, "{p:?}");
    // Spectrum CSS's button: `margin: 0` then `margin-block` in one block
    let p = plan(".btn { margin: 0; margin-block: 2px; }");
    let (_, wide) = atom(&p, "", "0");
    let (_, side) = atom(&p, "", "2px");
    assert!(side > wide, "{p:?}");
}

#[test]
fn within_a_block_the_order_written_decides() {
    // Spectrum CSS's accordion item: a narrower shorthand, then a wider one over it
    let p = plan(".item { &:first-child { border-block-start: 1px solid transparent; border-width: 3px; } }");
    let (_, side) = atom(&p, ":first-child", "1px solid transparent");
    let (_, wide) = atom(&p, ":first-child", "3px");
    assert!(wide > side, "{p:?}");
}

#[test]
fn white_space_and_text_wrap_keep_the_order_written() {
    // Tailwind's `text-nowrap whitespace-pre-wrap`, where `white-space`
    // sets `text-wrap-mode` again after `text-wrap` did; and the two the other way round
    let p = plan(".a { text-wrap: nowrap; white-space: pre-wrap; } .b { white-space: pre; text-wrap: wrap; }");
    let (_, first) = atom(&p, "", "nowrap");
    let (_, second) = atom(&p, "", "pre-wrap");
    assert!(second > first, "{p:?}");
    let (_, first) = atom(&p, "", "pre");
    let (_, second) = atom(&p, "", "wrap");
    assert!(second > first, "{p:?}");
}

/// `.a { x: first; y: second }` and `.b { y: third; x: fourth }`: each keeps its order.
fn both_ways(x: &str, y: &str) {
    let p = plan(&format!(".a {{ {x}: first; {y}: second; }} .b {{ {y}: third; {x}: fourth; }}"));
    let layer = |value: &str| p.atoms.values().find(|a| a.decl.value == value).map(|a| a.layer);
    for (earlier, later) in [("first", "second"), ("third", "fourth")] {
        let over = layer(later).unwrap_or_else(|| panic!("{x}, {y}: no atom {later}"));
        // one the later leaves nothing of has no atom
        assert!(layer(earlier).is_none_or(|under| under < over), "{x}, {y}: {p:?}");
    }
}

#[test]
fn an_old_name_and_the_current_one_keep_the_order_written() {
    for (old, new) in [
        ("grid-gap", "gap"),
        ("grid-row-gap", "gap"),
        ("grid-gap", "row-gap"),
        ("grid-column-gap", "column-gap"),
        ("word-wrap", "overflow-wrap"),
        ("page-break-before", "break-before"),
        ("page-break-after", "break-after"),
        ("page-break-inside", "break-inside"),
        ("-webkit-box-shadow", "box-shadow"),
        ("-webkit-mask-image", "mask"),
        ("-webkit-text-stroke", "-webkit-text-stroke-width"),
    ] {
        both_ways(old, new);
    }
}

#[test]
fn a_shorthand_and_what_it_sets_keep_the_order_written() {
    for (short, long) in [
        ("overscroll-behavior", "overscroll-behavior-x"),
        ("text-emphasis", "text-emphasis-color"),
        ("offset", "offset-path"),
        ("caret", "caret-color"),
        ("scroll-timeline", "scroll-timeline-axis"),
        ("contain-intrinsic-size", "contain-intrinsic-height"),
        ("font", "font-variant"),
        ("columns", "column-height"),
        ("corner-shape", "corner-bottom-left-shape"),
        ("mask-position", "-webkit-mask-position-x"),
    ] {
        both_ways(short, long);
    }
}

#[test]
fn one_value_under_two_names_needs_no_order() {
    let p = plan(".a { -webkit-user-select: none; user-select: none; }");
    let layers: Vec<AtomLayer> = p.atoms.values().map(|a| a.layer).collect();
    assert_eq!(layers.len(), 2, "both are written: {p:?}");
    assert_eq!(layers[0], layers[1], "{p:?}");
}

#[test]
fn an_option_wins_over_the_base_under_the_propertys_other_name() {
    let p = plan(".a { gap: 8px; @variants { size { s { grid-gap: 4px; } } } }");
    let (_, base) = atom(&p, "", "8px");
    let (_, option) = atom(&p, "", "4px");
    assert!(option > base, "{p:?}");
}

/// A nested rule that still selects the component's element (`:lang()`, a guard written with
/// `:not()`) is atoms in the chains; one reaching another element is kept as written, naming the
/// component's class.
#[test]
fn a_nested_rule_on_the_element_itself_is_atoms() {
    let src = ".btn { font-family: sans; &:lang(ja) { font-family: han; } \
               @variants { size { XL { font-family: big; &:lang(ja) { font-family: big-han; } } } } }";
    let p = plan(src);
    let (_, plain) = atom(&p, "", "sans");
    let (_, ja) = atom(&p, ":lang(ja)", "han");
    let (_, xl_ja) = atom(&p, ":lang(ja)", "big-han");
    assert!(ja > plain, "the language's rule over the plain one, as dev ranks them: {p:?}");
    assert!(xl_ja >= ja, "{p:?}");
    let doc = atomize::atomize(&lower::lower(CCSSDocument::parse(src).unwrap()).unwrap());
    assert!(doc.nested_css_rules.is_empty(), "nothing kept as written");
    let c = &doc.components[0];
    assert!(!c.base_classes.iter().any(|t| t == "btn"), "no rule names the class: {:?}", c.base_classes);
    assert!(!c.variants["size"]["XL"].iter().any(|t| t.contains("XL")), "{:?}", c.variants);
}

#[test]
fn a_nested_rule_reaching_another_element_is_kept_as_written() {
    let src = ".btn { color: red; & svg { fill: blue; } &:has(> svg) { gap: 2px; } }";
    let doc = atomize::atomize(&lower::lower(CCSSDocument::parse(src).unwrap()).unwrap());
    let kept: Vec<&str> = doc.nested_css_rules.iter().map(|r| r.css_selector.as_str()).collect();
    assert_eq!(kept, [".btn svg"], "`:has(> svg)` still selects the element itself");
    assert!(doc.components[0].base_classes.iter().any(|t| t == "btn"), "the kept rule names the class");
    assert!(doc.utilities.values().any(|u| u.selector.as_deref() == Some(":has(> svg)") && u.key == "gap"));
}

/// A rule kept as written sits in its dev layer, above `ccss.o`: an atom that wins over it in dev
/// has to sit above it too.
#[test]
fn an_atom_sits_above_the_kept_rules_it_wins_over() {
    for (src, rest) in [
        (".dot { &:before, &:after { color: red; } &:after { color: lime; } }", ":after"),
        (".dot { &:hover, &:focus { color: red; } &:focus { color: lime; } }", ":focus"),
        (".dot { .dark & { color: red; } &[data-x] { color: lime; } }", "[data-x]"),
        (".leaf { &[data-x]::after { color: lime; } } .leaf::after { color: red; }", "[data-x]::after"),
        (".leaf { &[data-x]:hover { color: lime; } } @media (width > 1px) { .leaf:hover { color: red; } }", "[data-x]:hover"),
        // a rule that can match any element
        (".icon { &[data-x] { color: lime; } } .btn { svg { color: red; } }", "[data-x]"),
        // it names another component's class too, which its element may have
        (".big { gap: 1px; } .btn { &.big { color: red; } &[data-x][data-y] { color: lime; } }", "[data-x][data-y]"),
        (".big { gap: 1px; } .btn { &[data-x][data-y] { color: lime; } } .btn.big { color: red; }", "[data-x][data-y]"),
        // with comments
        (".leaf { &[data-x][data-y] { color: lime; } } @media print { .leaf[data-x] /* a */ { /* b */ color: red; } }", "[data-x][data-y]"),
        (".leaf { &[data-x][data-y]::before { color: lime; } } .leaf::before /* a */ { color: red; }", "[data-x][data-y]::before"),
        // the class it names is held through `@compose`
        (".a { .dark & { color: red; } } .b { @compose { a; } &[data-x] { color: lime; } }", "[data-x]"),
    ] {
        let (p, kept) = plan_and_kept(src);
        let (_, layer) = atom(&p, rest, "lime");
        assert_eq!(kept.len(), 1, "{src}: {kept:?}");
        assert!(matches!(layer, AtomLayer::Dev(key, _) if key > kept[0].key), "{src}: {layer:?}, {kept:?}");
    }
}

#[test]
fn an_atom_no_kept_rule_loses_to_stays_below_them_all() {
    for (src, rest) in [
        // it loses in dev too
        (".dot { color: lime; &:hover, &:focus { color: red; } }", ""),
        // another property, another pseudo-element, another class's element
        (".dot { .dark & { margin: 0; } &[data-x] { color: lime; } }", "[data-x]"),
        (".dot { &:hover, &:focus { color: red; } &[data-x]::before { color: lime; } }", "[data-x]::before"),
        (".dot { &[data-x] { color: lime; } } .title { gap: 0; } .card .title { color: red; }", "[data-x]"),
    ] {
        let (p, kept) = plan_and_kept(src);
        assert!(!kept.is_empty(), "{src}");
        assert_eq!(atom(&p, rest, "lime").1, AtomLayer::Chain(0), "{src}: {kept:?}");
    }
}

#[test]
fn what_wins_over_an_atom_above_a_kept_rule_goes_above_it_too() {
    // the kept rule sets `padding-left` alone: only the atom between them meets both
    let p = plan(".dot { .dark & { padding-left: 1px; } &[data-x] { padding: 2px; } &[data-x][data-y] { padding-top: 3px; } }");
    let ((_, middle), (_, top)) = (atom(&p, "[data-x]", "2px"), atom(&p, "[data-x][data-y]", "3px"));
    assert!(matches!(middle, AtomLayer::Dev(..)) && top > middle, "{p:?}");
}

#[test]
fn a_pseudo_element_written_with_one_colon_is_the_same_one() {
    let p = plan(".dot { &::before { color: red; } &[data-x]:before { color: lime; } }");
    assert!(atom(&p, "[data-x]:before", "lime").1 > atom(&p, "::before", "red").1, "{p:?}");
    let p = plan(".dot { &:before { color: red; } &::before { color: lime; } }");
    assert_eq!(p.atoms.len(), 1, "the first never shows: {p:?}");
}

#[test]
fn all_is_ordered_against_what_it_resets() {
    let p = plan(".btn { all: unset; &:hover { color: red; } }");
    assert!(atom(&p, ":hover", "red").1 > atom(&p, "", "unset").1, "{p:?}");
    // an option's takes the base's place, a custom property aside
    let p = plan(".btn { color: red; --x: blue; @variants { tone { bare { all: unset; } } } }");
    let (red, blue) = (atom(&p, "", "red").0, atom(&p, "", "blue").0);
    let c = &p.components[0];
    assert_eq!(c.chains, [vec![(0, red.to_string()), (slot(&p, SlotKind::Option(0, 0)), String::new())]], "{p:?}");
    assert_eq!(c.slots[0], [blue], "{p:?}");
}
