//! The `:not()` guards both builds write from a component's state order, and the compile error
//! where its lists rank a pair both ways (G1 to G4 as `compiler/src/guards.rs` defines them).

use ccss_compiler::{atomize, emit, guards, lower, tsgen, CCSSDocument};
use std::collections::HashMap;
use std::{fs, process::Command};

struct Built {
    prod: String,
    classes: HashMap<String, Vec<String>>,
    variants: HashMap<String, Vec<String>>,
    dev: String,
}

fn build(src: &str) -> Built {
    let doc = CCSSDocument::parse(src).expect("parse");
    let resolved = lower::lower(doc).expect("lower");
    guards::validate(&resolved.components).expect("no state order conflict");
    let atomized = atomize::atomize(&resolved);
    let prod = tsgen::emit_utilities_css(&atomized, &[], &[], &[], &[], &[], &[]);
    let classes = atomized.components.iter().map(|c| (c.scoped_name.clone(), c.base_classes.clone())).collect();
    let variants = atomized
        .components
        .iter()
        .flat_map(|c| {
            c.variants.iter().flat_map(move |(g, opts)| {
                opts.iter().map(move |(o, list)| (format!("{}.{g}={o}", c.scoped_name), list.clone()))
            })
        })
        .collect();
    let dev = emit::emit_dev_css(&resolved.components, &[], &[], &[], &[], &[], &[]);
    Built { prod, classes, variants, dev }
}

fn errors(src: &str) -> Vec<String> {
    let doc = CCSSDocument::parse(src).expect("parse");
    let resolved = lower::lower(doc).expect("lower");
    guards::validate(&resolved.components)
        .err()
        .unwrap_or_default()
        .into_iter()
        .map(|(_, e)| e)
        .collect()
}

/// The atom in `list` whose rule declares `decl`.
fn atom<'a>(css: &str, list: &'a [String], decl: &str) -> &'a str {
    let tail = format!(" {{ {decl}; }}");
    list.iter()
        .find(|c| {
            css.match_indices(&format!(".{c}")).any(|(i, m)| {
                let rest = &css[i + m.len()..];
                rest.find(&tail).is_some_and(|j| !rest[..j].contains(['{', '}', ' ']))
            })
        })
        .unwrap_or_else(|| panic!("no atom with {decl:?} in {list:?}:\n{css}"))
}

fn layer_of(css: &str, needle: &str) -> String {
    let at = css.find(needle).unwrap_or_else(|| panic!("{needle:?} not in:\n{css}"));
    let open = css[..at].rfind("@layer ").expect("rule outside any layer");
    css[open + 7..].split(|c: char| c == '{' || c.is_whitespace()).next().unwrap().to_string()
}

#[test]
fn g1_a_later_state_block_guards_an_earlier_one_where_they_set_one_property_differently() {
    let b = build(
        ".btn { &[data-hovered] { background-color: grey; color: black; } \
         &[data-pressed] { background-color: blue; color: black; } }",
    );
    // The rule splits: the property both set differently is guarded, the other isn't.
    assert!(b.dev.contains(".btn[data-hovered]:where(:not([data-pressed])) {\n  background-color: grey;\n}"), "{}", b.dev);
    assert!(b.dev.contains(".btn[data-hovered] {\n  color: black;\n}"), "{}", b.dev);
    assert!(b.dev.contains(".btn[data-pressed] {\n  background-color: blue;"), "{}", b.dev);
    // Both parts keep the layer of the unguarded selector.
    assert_eq!(layer_of(&b.dev, ".btn[data-hovered]:where("), layer_of(&b.dev, ".btn[data-hovered] {"), "{}", b.dev);

    let grey = atom(&b.prod, &b.classes["btn"], "background-color: grey");
    let black = b.classes["btn"]
        .iter()
        .find(|c| b.prod.contains(&format!(".{c}[data-hovered] {{ color: black; }}")))
        .unwrap_or_else(|| panic!("{}", b.prod));
    assert!(b.prod.contains(&format!(".{grey}[data-hovered]:not([data-pressed]) {{")), "{}", b.prod);
    assert_eq!(layer_of(&b.prod, &format!(".{grey}[")), layer_of(&b.prod, &format!(".{black}[")), "{}", b.prod);
}

/// The parts of a block that splits are rules of one layer: a guard with a weight of its own would
/// let `padding` beat the `padding-left` written after it.
#[test]
fn g1_the_parts_of_a_block_keep_its_order_in_dev() {
    let b = build(".btn { &:hover { padding: 1px; padding-left: 2px; } &[data-pressed] { padding: 3px; } }");
    let guarded = b.dev.find(".btn:hover:where(:not([data-pressed])) {\n  padding: 1px;\n}").unwrap_or_else(|| panic!("{}", b.dev));
    let after = b.dev.find(".btn:hover {\n  padding-left: 2px;\n}").unwrap_or_else(|| panic!("{}", b.dev));
    assert!(guarded < after, "{}", b.dev);
}

#[test]
fn g1_no_guard_where_both_blocks_set_the_same_value() {
    let b = build(".btn { &[data-hovered] { color: black; } &[data-pressed] { color: black; } }");
    assert!(!b.dev.contains(":not("), "{}", b.dev);
    assert!(!b.prod.contains(":not("), "{}", b.prod);
}

#[test]
fn g2_a_block_naming_more_states_wins_by_specificity_unguarded() {
    for src in [
        ".btn { &[data-hovered][data-pressed] { color: red; } &[data-hovered] { color: blue; } }",
        ".btn { &[data-hovered] { color: blue; } &[data-hovered][data-pressed] { color: red; } }",
    ] {
        let b = build(src);
        assert!(!b.dev.contains(":not("), "{}", b.dev);
        assert!(!b.prod.contains(":not("), "{}", b.prod);
    }
}

#[test]
fn states_that_cannot_both_hold_need_no_guard() {
    for src in [
        ".btn { &[data-size=\"s\"] { gap: 1px; } &[data-size=\"l\"] { gap: 2px; } }",
        ".btn { &:enabled { color: black; } &:disabled { color: grey; } }",
    ] {
        let b = build(src);
        assert!(!b.dev.contains(":not("), "{}", b.dev);
    }
}

#[test]
fn pseudo_elements_are_not_states() {
    let b = build(".btn { &[data-hovered] { color: grey; } &::before { color: blue; } }");
    assert!(!b.dev.contains(":not("), "{}", b.dev);
}

#[test]
fn g3_the_components_order_guards_an_options_state_block() {
    let b = build(
        ".btn { &[data-hovered] { background-color: grey; } &[data-pressed] { background-color: blue; } \
         @variants { tone { quiet { &[data-hovered] { background-color: silver; } } } } }",
    );
    // The option's hovered block would beat the base's pressed one by its layer; the order
    // puts pressed above hovered, so it's guarded.
    assert!(b.dev.contains(".btn--tone-quiet[data-hovered]:where(:not([data-pressed])) {\n  background-color: silver;"), "{}", b.dev);
    let silver = atom(&b.prod, &b.variants["btn.tone=quiet"], "background-color: silver");
    assert!(b.prod.contains(&format!(".{silver}[data-hovered]:not([data-pressed]) {{")), "{}", b.prod);
    // The guard names the base's state, always on the element: no class needed.
    assert!(!b.variants["btn.tone=quiet"].contains(&"btn--tone-quiet".to_string()), "{:?}", b.variants);
}

#[test]
fn g3_an_order_the_layers_already_give_needs_no_guard() {
    let b = build(
        ".btn { &[data-pressed] { background-color: blue; } &[data-hovered] { background-color: grey; } \
         @variants { tone { quiet { &[data-hovered] { background-color: silver; } } } } }",
    );
    assert!(b.dev.contains(".btn--tone-quiet[data-hovered] {"), "{}", b.dev);
    assert!(!b.dev.contains(".btn--tone-quiet[data-hovered]:where("), "{}", b.dev);
    // The base's own pair is guarded as G1 has it.
    assert!(b.dev.contains(".btn[data-pressed]:where(:not([data-hovered])) {"), "{}", b.dev);
}

#[test]
fn g3_across_variant_groups_a_guard_names_the_options_class() {
    let b = build(
        ".btn { &[data-hovered] { color: black; } &[data-pressed] { color: white; } \
         @variants { tone { quiet { &[data-pressed] { background-color: blue; } } } \
                     size { s { &[data-hovered] { background-color: grey; } } } } }",
    );
    // size comes later, so its hovered block would win; the order puts pressed above.
    assert!(
        b.dev.contains(".btn--size-s[data-hovered]:where(:not(.btn--tone-quiet[data-pressed])) {\n  background-color: grey;"),
        "{}",
        b.dev
    );
    let grey = atom(&b.prod, &b.variants["btn.size=s"], "background-color: grey");
    assert!(b.prod.contains(&format!(".{grey}[data-hovered]:not(.btn--tone-quiet[data-pressed]) {{")), "{}", b.prod);
    // Production gives the element the class the guard names.
    assert_eq!(b.variants["btn.tone=quiet"][0], "btn--tone-quiet", "{:?}", b.variants);
    assert!(!b.variants["btn.size=s"].contains(&"btn--size-s".to_string()), "{:?}", b.variants);
}

#[test]
fn g4_nothing_is_guarded_across_at_rules_or_against_a_compound() {
    let b = build(
        ".btn { &[data-hovered] { color: grey; } &[data-pressed] { color: blue; } \
         @media (forced-colors: active) { &[data-hovered] { color: highlight; } } \
         @variants { tone { loud { gap: 1px; } } size { s { gap: 2px; } } \
         @compound { tone[loud], size[s] { &[data-hovered] { color: red; } } } } }",
    );
    assert!(b.dev.contains("@media (forced-colors: active) {\n  .btn[data-hovered] {"), "{}", b.dev);
    assert!(b.dev.contains(".btn--tone-loud--size-s[data-hovered] {"), "{}", b.dev);
    assert!(b.dev.contains(".btn[data-hovered]:where(:not([data-pressed])) {"), "{}", b.dev);
}

#[test]
fn g1_holds_inside_a_compound_and_an_at_rule_block() {
    let b = build(
        ".btn { @media (forced-colors: active) { &[data-hovered] { color: highlight; } &[data-pressed] { color: canvas; } } \
         @variants { tone { loud { gap: 1px; } } size { s { gap: 2px; } } \
         @compound { tone[loud], size[s] { &[data-hovered] { color: red; } &[data-pressed] { color: blue; } } } } }",
    );
    assert!(b.dev.contains("@media (forced-colors: active) {\n  .btn[data-hovered]:where(:not([data-pressed])) {"), "{}", b.dev);
    assert!(b.dev.contains(".btn--tone-loud--size-s[data-hovered]:where(:not([data-pressed])) {"), "{}", b.dev);
}

#[test]
fn an_important_declaration_is_guarded_without_gaining_specificity() {
    let b = build(".btn { &[data-hovered] { color: grey !important; } &[data-pressed] { color: blue !important; } }");
    assert!(b.dev.contains(".btn[data-hovered]:where(:not([data-pressed])) {\n  color: grey !important;"), "{}", b.dev);
    assert!(b.prod.contains(".btn[data-hovered]:where(:not([data-pressed])) {\n  color: grey !important;"), "{}", b.prod);
}

#[test]
fn a_later_composed_component_still_overrides_a_guarded_state() {
    let b = build(
        ".a { &[data-hovered] { color: grey; } &[data-pressed] { color: blue; } } \
         .b { &[data-hovered] { color: red; } } \
         .c { @compose { a; b; } }",
    );
    let grey = atom(&b.prod, &b.classes["a"], "color: grey");
    assert!(b.prod.contains(&format!(".{grey}[data-hovered]:not([data-pressed])")), "{}", b.prod);
    assert!(!b.classes["c"].contains(&grey.to_string()), "b's hovered color overrides a's: {:?}", b.classes["c"]);
}

#[test]
fn a_pair_ranked_both_ways_where_each_decides_a_value_is_an_error() {
    let errs = errors(
        ".btn { &[data-hovered] { color: grey; } &[data-pressed] { color: blue; } \
         @variants { tone { quiet { &[data-pressed] { color: navy; } &[data-hovered] { color: silver; } } } } }",
    );
    assert_eq!(errs.len(), 1, "{errs:?}");
    let e = &errs[0];
    assert!(e.contains("[data-hovered]") && e.contains("[data-pressed]") && e.contains("both ways"), "{e}");
    assert!(e.contains("the base") && e.contains("@variants tone quiet") && e.contains("color"), "{e}");
}

#[test]
fn a_pair_ranked_both_ways_is_no_error_where_one_side_decides_nothing() {
    let src = ".btn { &[data-hovered] { color: grey; } &[data-pressed] { color: blue; } \
               @variants { tone { quiet { &[data-pressed] { color: navy; } &[data-hovered] { color: navy; } } } } }";
    assert!(errors(src).is_empty());
    // The order is the base's, where the pair decides a value.
    let b = build(src);
    assert!(b.dev.contains(".btn[data-hovered]:where(:not([data-pressed])) {"), "{}", b.dev);
}

#[test]
fn each_at_rule_context_and_each_compound_has_its_own_order() {
    for src in [
        ".btn { &[data-hovered] { color: grey; } &[data-pressed] { color: blue; } \
         @media (forced-colors: active) { &[data-pressed] { color: canvas; } &[data-hovered] { color: highlight; } } }",
        ".btn { &[data-hovered] { color: grey; } &[data-pressed] { color: blue; } \
         @variants { tone { loud { gap: 1px; } } size { s { gap: 2px; } } \
         @compound { tone[loud], size[s] { &[data-pressed] { color: navy; } &[data-hovered] { color: red; } } } } }",
    ] {
        assert!(errors(src).is_empty(), "{src}");
    }
}

#[test]
fn the_build_fails_on_a_state_order_conflict_in_both_builds() {
    let dir = std::env::temp_dir().join(format!("ccss_guards_conflict_{}", std::process::id()));
    fs::remove_dir_all(&dir).ok();
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("button.ccss"),
        ".btn { &[data-hovered] { color: grey; } &[data-pressed] { color: blue; } \
         @variants { tone { quiet { &[data-pressed] { color: navy; } &[data-hovered] { color: silver; } } } } }",
    )
    .unwrap();
    for dev in [false, true] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ccss"));
        cmd.arg(dir.join("button.ccss"));
        if dev {
            cmd.arg("--dev");
        }
        let out = cmd.output().expect("run ccss");
        assert!(!out.status.success(), "dev={dev}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("ordered both ways"), "dev={dev}: {err}");
    }
}

#[test]
fn a_pair_a_hand_written_not_makes_exclusive_is_no_conflict() {
    // the conflict above, with the option's hovered block guarded by hand: hovered and pressed
    // can't both hold there, so the option ranks nothing and there's nothing to refuse
    let src = ".btn { &[data-hovered] { color: grey; } &[data-pressed] { color: blue; } \
               @variants { tone { quiet { &[data-pressed] { color: navy; } \
               &[data-hovered]:not([data-pressed]) { color: silver; } } } } }";
    assert!(errors(src).is_empty(), "{:?}", errors(src));
    let b = build(src);
    assert!(b.dev.contains("[data-hovered]:not([data-pressed])"), "{}", b.dev);
    assert!(!b.dev.contains(":not([data-pressed]):not("), "the hand-written guard is not guarded again: {}", b.dev);
    let dir = std::env::temp_dir().join(format!("ccss_guards_hand_written_{}", std::process::id()));
    fs::remove_dir_all(&dir).ok();
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("button.ccss"), src).unwrap();
    for dev in [false, true] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ccss"));
        cmd.arg(dir.join("button.ccss"));
        if dev {
            cmd.arg("--dev");
        }
        let out = cmd.output().expect("run ccss");
        assert!(out.status.success(), "dev={dev}: {}", String::from_utf8_lossy(&out.stderr));
    }
}

const CYCLE: &str = ".btn { &[data-a] { color: red; } &[data-b] { color: blue; } \
    @variants { tone { quiet { &[data-b] { color: navy; } &[data-c] { color: grey; } } } \
                size { s { &[data-c] { color: silver; } &[data-a] { color: pink; } } } } }";

#[test]
fn a_cycle_of_three_states_is_a_warning_not_an_error() {
    assert!(errors(CYCLE).is_empty());
    let doc = CCSSDocument::parse(CYCLE).expect("parse");
    let resolved = lower::lower(doc).expect("lower");
    let ws: Vec<String> = guards::warnings(&resolved.components)
        .into_iter()
        .map(|(_, w)| w)
        .collect();
    assert_eq!(ws.len(), 1, "{ws:?}");
    assert!(ws[0].contains("[data-a], [data-b] and [data-c]") && ws[0].contains("cycle"), "{}", ws[0]);
    // No guard across lists for the three; each list still guards its own pair (G1).
    let b = build(CYCLE);
    assert!(b.dev.contains(".btn[data-a]:where(:not([data-b])) {"), "{}", b.dev);
    assert!(b.dev.contains(".btn--size-s[data-c]:where(:not([data-a])) {"), "{}", b.dev);
    assert!(!b.dev.contains(":not(.btn--"), "{}", b.dev);
    assert!(guards::warnings(&lower::lower(CCSSDocument::parse(".btn { &[data-a] { color: red; } &[data-b] { color: blue; } }").unwrap()).unwrap().components).is_empty());
}

#[test]
fn the_build_prints_the_cycle_warning_and_succeeds() {
    let dir = std::env::temp_dir().join(format!("ccss_guards_cycle_{}", std::process::id()));
    fs::remove_dir_all(&dir).ok();
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("button.ccss"), CYCLE).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ccss")).arg(dir.join("button.ccss")).output().expect("run ccss");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("warning:") && err.contains("ranked in a cycle"), "{err}");
}

#[test]
fn a_shorthand_against_a_longhand_across_lists_is_counted_not_guarded() {
    let src = ".btn { &[data-hovered] { background-color: grey; } &[data-pressed] { background-color: blue; } \
               @variants { tone { quiet { &[data-hovered] { background: silver; } } } } }";
    let resolved = lower::lower(CCSSDocument::parse(src).unwrap()).unwrap();
    let found = guards::name_overlaps(&resolved.components[0]);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].1, "the order puts pressed above the option's hovered: {found:?}");
    assert!(found[0].0.contains("background") && found[0].0.contains("background-color"), "{found:?}");
    let b = build(src);
    assert!(!b.dev.contains("btn--tone-quiet[data-hovered]:where("), "{}", b.dev);
}
