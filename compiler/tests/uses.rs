//! Classes the app puts on one element (`USE` lines): the one passed in, or later in the list, wins
//! in both builds, whatever else the project has and whichever sheet loads first.

use ccss_compiler::module_loader::{build_used, GlobalBuild};
use ccss_compiler::references::References;
use ccss_compiler::uses::{rank, Uses};
use std::path::PathBuf;

fn uses(pairs: &[(&str, &str)]) -> Uses {
    let mut uses = Uses::default();
    for (over, under) in pairs {
        assert!(uses.read(&format!("USE\t{over}\t{under}")));
    }
    uses
}

fn sources(files: &[(&str, &str)]) -> Vec<(PathBuf, String)> {
    files.iter().map(|(name, src)| (PathBuf::from(name), src.to_string())).collect()
}

fn rank_of(build: &GlobalBuild, name: &str) -> u32 {
    build.imports.registry.rank(name).unwrap()
}

const BUTTON: &str = ".button { @variants { size { m { padding: 8px; } } } }";

#[test]
fn a_line_that_isnt_a_use_is_left() {
    let mut uses = Uses::default();
    assert!(!uses.read("/a/b.ccss\t/out"));
    assert!(uses.is_empty());
}

#[test]
fn a_class_passed_in_ranks_over_the_components() {
    let files = sources(&[("a.ccss", ".tight { padding: 0; }"), ("b.ccss", BUTTON)]);
    let build = build_used(&files, &References::default(), &uses(&[("tightStyles", "buttonStyles")])).unwrap();
    assert!(rank_of(&build, "tight") > rank_of(&build, "button"));
    assert_eq!(build.imports.uses.over, [("tight".to_string(), "button".to_string())]);
}

#[test]
fn a_chain_of_uses_ranks_in_order() {
    let files = sources(&[("a.ccss", ".page { padding: 0; } .icon { padding: 1px; }"), ("b.ccss", BUTTON)]);
    let pairs = uses(&[("pageStyles", "iconStyles"), ("iconStyles", "buttonStyles")]);
    let build = build_used(&files, &References::default(), &pairs).unwrap();
    assert!(rank_of(&build, "page") > rank_of(&build, "icon"));
    assert!(rank_of(&build, "icon") > rank_of(&build, "button"));
}

#[test]
fn a_component_stays_over_what_it_composes_whatever_the_app_does() {
    let files = sources(&[("a.ccss", ".flat { padding: 0; } .button { @compose { flat; } padding: 8px; }")]);
    let build = build_used(&files, &References::default(), &uses(&[("flatStyles", "buttonStyles")])).unwrap();
    assert!(rank_of(&build, "button") > rank_of(&build, "flat"));
    assert_eq!(build.imports.uses.unmet, [("flat".to_string(), "button".to_string())]);
}

#[test]
fn of_two_uses_that_contradict_the_first_is_kept() {
    let files = sources(&[("a.ccss", ".x { padding: 0; } .y { padding: 1px; }")]);
    let build =
        build_used(&files, &References::default(), &uses(&[("xStyles", "yStyles"), ("yStyles", "xStyles")])).unwrap();
    assert!(rank_of(&build, "x") > rank_of(&build, "y"));
    assert_eq!(build.imports.uses.unmet, [("y".to_string(), "x".to_string())]);
}

#[test]
fn a_use_of_a_class_the_project_doesnt_have_is_left() {
    let files = sources(&[("b.ccss", BUTTON)]);
    let build = build_used(&files, &References::default(), &uses(&[("goneStyles", "buttonStyles")])).unwrap();
    assert!(build.imports.uses.over.is_empty() && build.imports.uses.unmet.is_empty());
}

#[test]
fn with_no_uses_ranks_are_compose_depths() {
    let files = sources(&[("a.ccss", ".flat { padding: 0; } .button { @compose { flat; } }")]);
    let build = build_used(&files, &References::default(), &Uses::default()).unwrap();
    assert_eq!(rank(&build.combined, &Uses::default()).ranks, [0, 1]);
}

/// Two classes that set nothing alike need no order, and take none from a pair that does.
#[test]
fn a_pair_that_sets_nothing_alike_is_left() {
    let files = sources(&[("a.ccss", ".glow { box-shadow: none; svg { padding: 0; } }"), ("b.ccss", BUTTON)]);
    let build = build_used(&files, &References::default(), &uses(&[("glowStyles", "buttonStyles")])).unwrap();
    assert!(build.imports.uses.over.is_empty() && build.imports.uses.unmet.is_empty());
}

/// What a class composes counts as set by it, and a shorthand sets its longhands.
#[test]
fn a_pair_that_meets_in_a_composed_class_is_ordered() {
    let files = sources(&[("a.ccss", ".flush { padding-left: 0; } .cell { @compose { flush; } }"), ("b.ccss", BUTTON)]);
    let build = build_used(&files, &References::default(), &uses(&[("cellStyles", "buttonStyles")])).unwrap();
    assert_eq!(build.imports.uses.over, [("cell".to_string(), "button".to_string())]);
}

/// Rules on the class's own element meet however they name it: in a list, or under another's state.
#[test]
fn a_pair_that_meets_in_a_list_or_a_context_is_ordered() {
    let over = |mine: &str| {
        let files = sources(&[("a.ccss", mine), ("b.ccss", ".button { &:hover { color: red; } > svg { padding: 0; } }")]);
        build_used(&files, &References::default(), &uses(&[("mineStyles", "buttonStyles")])).unwrap().imports.uses.over.len()
    };
    assert_eq!(over(".mine { &:hover, &:focus { color: blue; } }"), 1);
    assert_eq!(over(".mine { [data-dark] & { color: blue; } }"), 1);
    assert_eq!(over(".mine { &:hover, > svg { padding: 1px; } }"), 1);
    assert_eq!(over(".mine { > svg { color: blue; } &:hover { padding: 1px; } }"), 0);
}

/// The pairs the class lists `met` have that nothing orders, as `later > earlier: property`.
fn unordered(files: &[(&str, &str)], pairs: &[(&str, &str)], met: &[&str]) -> Vec<String> {
    let mut uses = uses(pairs);
    for list in met {
        assert!(uses.read(&format!("MET\t{list}")));
    }
    let files = sources(files);
    let build = build_used(&files, &References::default(), &uses).unwrap();
    build.imports.uses.unordered.iter().map(|u| format!("{} > {}: {}", u.later, u.earlier, u.prop)).collect()
}

#[test]
fn a_met_pair_that_no_use_orders_is_said_once() {
    let files = [("a.ccss", ".tight { padding: 0; }"), ("b.ccss", BUTTON)];
    let met = ["button button--size-m tight", "button tight", "other tight"];
    assert_eq!(unordered(&files, &[], &met), ["tight > button: padding"]);
    assert!(unordered(&files, &[("tightStyles", "buttonStyles")], &met).is_empty());
    // The other way round is ordered too, but not as this element has them.
    assert_eq!(unordered(&files, &[("tightStyles", "buttonStyles")], &["tight button"]), ["button > tight: padding"]);
}

/// A class in the list because another composes it isn't one the app put there.
#[test]
fn a_met_class_another_composes_is_left() {
    let files = [("a.ccss", ".flat { padding: 0; } .card { @compose { flat; } } .tight { margin: 0; }"), ("b.ccss", BUTTON)];
    assert!(unordered(&files, &[], &["flat card tight"]).is_empty());
    assert_eq!(unordered(&files, &[], &["button flat card"]), ["card > button: padding"]);
}

/// Rules of two specificities are ordered by those, in both builds.
#[test]
fn a_met_pair_that_specificity_orders_is_left() {
    let files = [("a.ccss", ".hot { &:hover { color: red; } } .warm { &:hover { color: blue; } } .ink { color: black; }")];
    assert!(unordered(&files, &[], &["ink hot"]).is_empty());
    assert_eq!(unordered(&files, &[], &["warm hot"]), ["hot > warm: color"]);
}
