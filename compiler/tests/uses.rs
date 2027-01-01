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

/// A contradiction nobody can see isn't one to report: see `Set::order_shows`.
#[test]
fn a_contradiction_that_doesnt_show_is_left() {
    let unmet = |x: &str, y: &str| {
        let src = format!(".x {{ {x} }} .y {{ {y} }}");
        let both = uses(&[("xStyles", "yStyles"), ("yStyles", "xStyles")]);
        build_used(&sources(&[("a.ccss", &src)]), &References::default(), &both).unwrap().imports.uses.unmet.len()
    };
    assert_eq!(unmet("display: flex; gap: 1px;", "display: flex; margin: 0;"), 0);
    assert_eq!(unmet("display: flex; gap: 1px;", "display: flex; gap: 2px;"), 1);
    // In one class alone it has another value at some widths, which the other class can undo.
    assert_eq!(unmet("gap: 1px; @media (width > 40rem) { gap: 2px; }", "gap: 1px;"), 1);
    assert_eq!(unmet("padding: 0;", "padding-left: 0;"), 1);
    // Specificity settles it, or an `!important`.
    assert_eq!(unmet("&:hover { color: red; }", "color: blue;"), 0);
    assert_eq!(unmet("&:hover { color: red; }", "&:hover { color: blue; }"), 1);
    assert_eq!(unmet("color: red !important;", "color: blue;"), 0);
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

/// Two that say the same look alike in either order.
#[test]
fn a_met_pair_that_agrees_is_left() {
    let files = [("a.ccss", ".row { display: flex; } .bar { display: flex; }")];
    assert!(unordered(&files, &[], &["row bar"]).is_empty());
}

/// The warnings of declarations outside the order, as `<file>:<line>: <message>`, as a build and the
/// daemon's give them.
fn unkept(files: &[(&str, &str)], pairs: &[(&str, &str)]) -> Vec<String> {
    let sources = sources(files);
    let said = |warnings: &std::collections::HashMap<PathBuf, Vec<String>>| {
        let short = |w: &String| {
            let (file, place, message) = ccss_compiler::diag::read(w).unwrap();
            format!("{file}:{}: {message}", place.unwrap().0)
        };
        let mut all: Vec<String> = warnings.values().flatten().map(short).collect();
        all.sort();
        all
    };
    let one = said(&build_used(&sources, &References::default(), &uses(pairs)).unwrap().imports.uses.warnings);
    let mut project = ccss_compiler::incremental::IncrementalProject::new();
    for (path, src) in &sources {
        project.set_file(path.clone(), src.clone()).unwrap();
    }
    let references = References::default();
    let held = project.build_used(&|_| Some(&references), &uses(pairs)).unwrap();
    assert_eq!(one, said(&held.imports.uses.warnings));
    one
}

#[test]
fn two_importants_that_meet_are_said_where_the_first_is() {
    let b = ("b.ccss", ".b { color: blue !important; }");
    let said = "`color` is `!important` here and in `.b`, which meets this class on one element, and ccss doesn't put \
                two `!important`s in order. Without them, the one written later wins";
    let composed = ("a.ccss", ".a {\n  @compose { b; }\n  color: red !important;\n}");
    assert_eq!(unkept(&[composed, b], &[]), [format!("a.ccss:3: {said}")]);
    // Said once, where the app puts the two together as well.
    assert_eq!(unkept(&[composed, b], &[("aStyles", "bStyles")]), [format!("a.ccss:3: {said}")]);
    let apart = ("a.ccss", ".a { color: red !important; }");
    assert_eq!(unkept(&[apart, b], &[("aStyles", "bStyles"), ("bStyles", "aStyles")]), [format!("a.ccss:1: {said}")]);
    assert!(unkept(&[apart, b], &[]).is_empty());
}

#[test]
fn two_importants_one_class_composes_are_said_at_its_compose() {
    let files = [("a.ccss", ".x { margin: 0 !important; } .y { margin-top: 1px !important; }\n.both {\n  @compose { x; y; }\n}")];
    let said = unkept(&files, &[]);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].starts_with("a.ccss:3: `.y` and `.x` both set `margin-top` with `!important`, and ccss "), "{said:?}");
}

#[test]
fn importants_that_need_no_order_are_left() {
    let left = |a: &str, b: &str| {
        let files = format!(".a {{ {a} }} .b {{ {b} }}");
        assert!(unkept(&[("a.ccss", &files)], &[("aStyles", "bStyles")]).is_empty(), "{files}");
    };
    left("color: red !important;", "color: blue;");
    left("color: red !important;", "color: red !important;");
    left("color: red !important;", "margin: 0 !important;");
    left("&:hover { color: red !important; }", "color: blue !important;");
    left("&::before { color: red !important; }", "&::after { color: blue !important; }");
}

const TIGHT: (&str, &str) = ("t.ccss", ".tight { padding: 0; &:hover { color: blue; } }");

#[test]
fn a_rule_written_outside_its_class_is_said_where_it_wins() {
    let files = [("b.ccss", ".button { padding: 8px; }\n.button:hover { color: red; }"), TIGHT];
    let pairs = [("tightStyles", "buttonStyles")];
    assert_eq!(unkept(&files, &pairs), [
        "b.ccss:2: `.button:hover` is written outside `.button`, so its `color` wins over the one in `.tight`, which is \
         written to win over `.button`. Write it in `.button`, as `&:hover { … }`"
    ]);
    assert!(unkept(&files, &[]).is_empty());
    assert!(unkept(&files, &[("buttonStyles", "tightStyles")]).is_empty());
    let inside = [("b.ccss", ".button { padding: 8px; &:hover { color: red; } }"), TIGHT];
    assert!(unkept(&inside, &pairs).is_empty());
    // It sets nothing `.tight` does, sets it to the same, or is the more specific.
    for rule in [".button:hover { margin: 0; }", ".button:hover { color: blue; }", ".button:hover:focus { color: red; }"] {
        assert!(unkept(&[("b.ccss", &format!(".button {{ padding: 8px; }} {rule}")), TIGHT], &pairs).is_empty(), "{rule}");
    }
}

#[test]
fn a_class_in_an_at_rule_at_the_files_top_is_said_too() {
    let button = |rest: &str| format!(".button {{ padding: 8px; }}\n@media (width < 40rem) {{ {rest} }}");
    let said = |rest: &str| unkept(&[("b.ccss", &button(rest)), TIGHT], &[("tightStyles", "buttonStyles")]);
    let found = said(".button { padding: 4px; }");
    assert_eq!(found.len(), 1);
    assert!(found[0].starts_with("b.ccss:2: `.button` is written outside"), "{found:?}");
    assert!(found[0].ends_with("Write the `@media` in `.button`, with the declarations in it"), "{found:?}");
    assert!(said(".button:hover { color: red; }")[0].ends_with("with `&:hover { … }` in it"));
    assert!(said(".card .button { padding: 4px; }").is_empty());
}

/// A composer's own are written to win over what it composes from its `@compose` on.
#[test]
fn a_rule_outside_a_composed_class_is_said() {
    let said = |cta: &str| unkept(&[("a.ccss", &format!(".button {{ margin: 0; }} .button:hover {{ color: red; }}\n{cta}"))], &[]);
    assert_eq!(said(".cta { @compose { button; } &:hover { color: blue; } }").len(), 1);
    assert!(said(".cta { &:hover { color: blue; } @compose { button; } }").is_empty());
    assert!(said(".cta { @compose { button; } color: blue; }").is_empty());
}
