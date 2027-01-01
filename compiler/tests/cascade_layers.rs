//! The cascade order both builds give a sheet's rules, read back from the CSS
//! they write: the `@layer` statement (which layer outranks which) and the layer
//! each rule sits in. Each test is a conflict that, without the layers, the order
//! the sheets load in would settle (tools/cascade-check.py checks the same in Chrome).

use ccss_compiler::{atomize, emit, lower, tsgen, CCSSDocument};
use std::collections::HashMap;

/// Both builds of one source: (production CSS, its class lists by component),
/// and the dev CSS.
struct Built {
    prod: String,
    classes: HashMap<String, Vec<String>>,
    variants: HashMap<String, Vec<String>>,
    /// A compound's classes by `component.index`.
    compounds: HashMap<String, Vec<String>>,
    dev: String,
}

fn build(src: &str) -> Built {
    let doc = CCSSDocument::parse(src).expect("parse");
    let (media, css_rules, keyframes) = (doc.media.clone(), doc.css_rules.clone(), doc.keyframes.clone());
    let resolved = lower::lower(doc).expect("lower");
    let mut atomized = atomize::atomize(&resolved);
    let top: Vec<String> = css_rules
        .iter()
        .map(|r| r.selector.to_string())
        .chain(media.iter().flat_map(|m| ccss_compiler::layers::split_rules(&m.body).into_iter().map(|(s, _)| s)))
        .collect();
    let names = tsgen::list_names(&resolved.components, &tsgen::DevRegistry::default());
    atomize::anchor_referenced(&mut atomized, &names, &top);
    let prod = tsgen::emit_utilities_css(&atomized, &css_rules, &keyframes, &media, &[], &[], &[]);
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
    let compounds = atomized
        .components
        .iter()
        .flat_map(|c| {
            c.compound_variants.iter().enumerate().map(move |(i, x)| (format!("{}.{i}", c.scoped_name), x.class_refs.clone()))
        })
        .collect();
    let dev = emit::emit_dev_css(&resolved.components, &css_rules, &keyframes, &media, &[], &[], &[]);
    Built { prod, classes, variants, compounds, dev }
}

/// Every layer the statement declares, in the order the cascade ranks them
/// (lowest first): siblings by first appearance, and a layer's own rules after
/// all of its sublayers. Rebuilt from the statement alone, as a browser would.
fn layer_order(css: &str) -> Vec<String> {
    let stmt = css.lines().next().unwrap_or("");
    let names = stmt.strip_prefix("@layer ").and_then(|s| s.strip_suffix(';')).expect("sheet opens with @layer");
    #[derive(Default)]
    struct Node(Vec<(String, Node)>);
    let mut root = Node::default();
    for name in names.split(',') {
        let mut node = &mut root;
        for seg in name.trim().split('.') {
            let i = match node.0.iter().position(|(n, _)| n == seg) {
                Some(i) => i,
                None => {
                    node.0.push((seg.to_string(), Node::default()));
                    node.0.len() - 1
                }
            };
            node = &mut node.0[i].1;
        }
    }
    fn walk(node: &Node, prefix: &str, out: &mut Vec<String>) {
        for (seg, child) in &node.0 {
            let full = if prefix.is_empty() { seg.clone() } else { format!("{prefix}.{seg}") };
            walk(child, &full, out);
            out.push(full);
        }
    }
    let mut out = Vec::new();
    walk(&root, "", &mut out);
    out
}

/// The layer whose block holds a rule containing `needle`.
fn layer_of(css: &str, needle: &str) -> String {
    let at = css.find(needle).unwrap_or_else(|| panic!("{needle:?} not in:\n{css}"));
    let open = css[..at].rfind("@layer ").expect("rule outside any layer");
    css[open + 7..].split(|c: char| c == '{' || c.is_whitespace()).next().unwrap().to_string()
}

/// True when the rule containing `a` outranks the one containing `b`.
fn outranks(css: &str, a: &str, b: &str) -> bool {
    let order = layer_order(css);
    let pos = |n: &str| order.iter().position(|x| x == n).unwrap_or_else(|| panic!("{n} undeclared in {order:?}"));
    pos(&layer_of(css, a)) > pos(&layer_of(css, b))
}

/// The atom in `list` whose rule declares `decl`, e.g. `width: 2rem` (its
/// selector may carry a state: `.u-x:hover { … }`).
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

#[test]
fn a_variant_outranks_the_base_it_overrides() {
    let b = build(".btn { width: fit-content; @variants { size { big { width: 2rem; } } } }");
    let base = atom(&b.prod, &b.classes["btn"], "width: fit-content");
    let big = atom(&b.prod, &b.variants["btn.size=big"], "width: 2rem");
    assert!(outranks(&b.prod, &format!(".{big} "), &format!(".{base} ")), "{}", b.prod);
    assert!(outranks(&b.dev, ".btn--size-big {", ".btn {"), "{}", b.dev);
}

#[test]
fn a_later_variant_group_outranks_an_earlier_one() {
    let b = build(
        ".btn { @variants { tone { warn { color: orange; } } state { off { color: grey; } } } }",
    );
    let warn = atom(&b.prod, &b.variants["btn.tone=warn"], "color: orange");
    let off = atom(&b.prod, &b.variants["btn.state=off"], "color: grey");
    assert!(outranks(&b.prod, &format!(".{off} "), &format!(".{warn} ")), "{}", b.prod);
}

#[test]
fn a_components_at_rule_block_sits_where_it_is_written() {
    // CSS's order: the block beats what's written before it, and an option written after it
    // beats the block (the option's class is in its own rule, written later)
    let b = build(
        ".card { color: red; @media (max-width: 10px) { color: blue; } \
         @variants { tone { dim { color: grey; } } } }",
    );
    let red = atom(&b.prod, &b.classes["card"], "color: red");
    let grey = atom(&b.prod, &b.variants["card.tone=dim"], "color: grey");
    // The block's declarations are atoms under the at-rule, in the class list.
    atom(&b.prod, &b.classes["card"], "color: blue");
    assert!(outranks(&b.prod, "color: blue", &format!(".{red} ")), "{}", b.prod);
    assert!(outranks(&b.prod, &format!(".{grey} "), "color: blue"), "{}", b.prod);
    assert!(outranks(&b.dev, ".card--tone-dim {", "color: blue"), "{}", b.dev);
    // written after `@variants`, the block beats the option
    let b = build(
        ".card { color: red; @variants { tone { dim { color: grey; } } } \
         @media (max-width: 10px) { color: blue; } }",
    );
    let grey = atom(&b.prod, &b.variants["card.tone=dim"], "color: grey");
    assert!(outranks(&b.prod, "color: blue", &format!(".{grey} ")), "{}", b.prod);
    assert!(outranks(&b.dev, "color: blue", ".card--tone-dim {"), "{}", b.dev);
}

#[test]
fn a_top_level_media_block_outranks_the_component_it_names() {
    let b = build(
        ".drawer { transition: transform 1s; }\n\
         @media (prefers-reduced-motion: reduce) { .drawer { transition: none; } }",
    );
    assert_eq!(b.classes["drawer"][0], "drawer", "production must give the element the class the rule names");
    let moving = atom(&b.prod, &b.classes["drawer"], "transition: transform 1s");
    assert!(outranks(&b.prod, "transition: none", &format!(".{moving} ")), "{}", b.prod);
    // In dev too, where the block is written outside the component it names.
    assert!(outranks(&b.dev, "transition: none", "transition: transform 1s"), "{}", b.dev);
}

#[test]
fn top_level_supports_and_container_blocks_keep_their_keyword_and_rank() {
    let b = build(
        ".card { gap: 0; }\n\
         @supports (display: grid) { .card { gap: 1px; } }\n\
         @container (width > 20rem) { .card { gap: 2px; } }",
    );
    let zero = atom(&b.prod, &b.classes["card"], "gap: 0");
    for (css, under) in [(&b.prod, format!(".{zero} ")), (&b.dev, "gap: 0".to_string())] {
        assert!(css.contains("@supports (display: grid) {"), "{css}");
        assert!(css.contains("@container (width > 20rem) {"), "{css}");
        assert!(outranks(css, "gap: 1px", &under), "{css}");
        assert!(outranks(css, "gap: 2px", &under), "{css}");
    }
}

#[test]
fn a_longhand_after_its_shorthand_outranks_it_in_any_sheet() {
    let b = build(".a { font: inherit; font-size: 0.8rem; }");
    let font = atom(&b.prod, &b.classes["a"], "font: inherit");
    let size = atom(&b.prod, &b.classes["a"], "font-size: 0.8rem");
    assert!(layer_of(&b.prod, &format!(".{font} ")).ends_with(".w0"), "{}", b.prod);
    assert!(outranks(&b.prod, &format!(".{size} "), &format!(".{font} ")), "{}", b.prod);
}

#[test]
fn a_declaration_a_later_one_replaces_is_dropped() {
    let b = build(".a { color: red; border-left: 0; color: var(--a-color); border: 1px solid; }");
    let list = &b.classes["a"];
    assert_eq!(list.len(), 2, "only the last color and the border are in effect: {list:?}\n{}", b.prod);
    assert!(!b.prod.contains("color: red"), "{}", b.prod);
}

#[test]
fn a_component_outranks_what_it_composes() {
    let b = build(".base { border: 1px solid red; color: red; } .btn { @compose { base; } border-color: blue; color: blue; }");
    let border = atom(&b.prod, &b.classes["btn"], "border: 1px solid red");
    let blue = atom(&b.prod, &b.classes["btn"], "border-color: blue");
    assert!(outranks(&b.prod, &format!(".{blue} "), &format!(".{border} ")), "{}", b.prod);
    // A composed atom the composer replaces outright can't apply: it's dropped.
    assert!(!b.classes["btn"].iter().any(|c| b.prod.contains(&format!(".{c} {{ color: red; }}"))), "{:?}", b.classes["btn"]);
    assert!(outranks(&b.dev, ".btn {", ".base {"), "{}", b.dev);
}

#[test]
fn a_composed_state_keeps_its_specificity_over_the_composers_base() {
    let b = build(".ring { &:focus-visible { outline: 2px solid; } } .btn { @compose { ring; } outline: none; }");
    let ring = atom(&b.prod, &b.classes["btn"], "outline: 2px solid");
    let none = atom(&b.prod, &b.classes["btn"], "outline: none");
    assert!(outranks(&b.prod, &format!(".{ring}:focus-visible"), &format!(".{none} ")), "{}", b.prod);
}

#[test]
fn of_two_components_composed_side_by_side_the_later_wins() {
    let b = build(".x { padding: 1px; } .y { padding: 2px; } .z { @compose { x; y; } }");
    let z = &b.classes["z"];
    assert!(!z.contains(&b.classes["x"][0]), "x's padding is overridden by y's: {z:?}");
    assert!(z.contains(&b.classes["y"][0]), "{z:?}");
}

#[test]
fn important_declarations_stay_unlayered() {
    let b = build(".a { cursor: col-resize !important; color: red; }");
    let last_layer = b.prod.rfind("@layer ").unwrap();
    let imp = b.prod.find("cursor: col-resize !important").unwrap();
    let close = last_layer + b.prod[last_layer..].find("}\n").unwrap();
    assert!(imp > close, "the important declaration must follow every layer block:\n{}", b.prod);
    assert!(b.dev.rfind("cursor: col-resize !important").unwrap() > b.dev.rfind("@layer ").unwrap(), "{}", b.dev);
}

#[test]
fn a_sheet_with_only_tokens_has_no_layers() {
    let doc = CCSSDocument::parse("@constants { --a: 1px; }").unwrap();
    let tokens = doc.tokens.clone();
    let resolved = lower::lower(doc).unwrap();
    let atomized = atomize::atomize(&resolved);
    let css = tsgen::emit_utilities_css(&atomized, &[], &[], &[], &tokens, &[], &[]);
    assert!(!css.contains("@layer"), "{css}");
}

/// What a comment in a selector holds changes nothing: not the rule's layer, nor what it selects, in
/// dev and in production. `%` is where the comment goes.
#[test]
fn a_comment_in_a_selector_changes_nothing() {
    let sources = [
        ".a::after % { color: red; } .a { gap: 0; &[data-x]::after { color: blue; } }",
        ".a %, .b:hover { color: red; } .a { gap: 0; } .b { gap: 0; }",
        "@media (min-width: 1px) { .a % > i { color: red; } } .a { gap: 0; }",
        ".a { > i % { color: red; } .b, % .c { color: blue; } .dark % & { gap: 1px; } }",
        ".a { &[data-x]%[data-y] { color: red; } color: blue; &:hover %, &:focus { gap: 1px; } }",
        ".a { > ul { % li { color: red; } % .b & { color: blue; } } }",
        ".a { @media (min-width: 1px) { &[data-x] % > i { color: red; } } }",
        ".a { gap: 0; @variants { t { q { > i % { color: red; } &:hover %, &:focus { gap: 1px; } } } } }",
    ];
    let flat = |css: &str| {
        let mut out = String::new();
        let mut rest = css;
        while let Some((before, after)) = rest.split_once("/*") {
            out.push_str(before);
            rest = after.split_once("*/").unwrap().1;
        }
        out.push_str(rest);
        let out: String = out.chars().filter(|c| !c.is_whitespace()).collect();
        // an atom's name hashes how its state is written, with the `&` or without
        let mut atoms = out.split(".u-");
        let first = atoms.next().unwrap().to_string();
        atoms.fold(first, |css, atom| css + ".u-" + &atom[6..])
    };
    for source in sources {
        let without = build(&source.replace('%', ""));
        for comment in ["/* .s.t */", "/* , & { } ( */", "/* & ::before */", "/* it's [ */", "/**/"] {
            let with = build(&source.replace('%', comment));
            assert_eq!(flat(&with.dev), flat(&without.dev), "{source} {comment}");
            assert_eq!(flat(&with.prod), flat(&without.prod), "{source} {comment}");
        }
    }
}

#[test]
fn a_compound_holds_state_blocks_nested_rules_and_at_rule_blocks() {
    let b = build(
        ".btn { @variants { tone { loud { &[data-hovered] { color: red; } } } size { s { gap: 1px; } } \
         @compound { tone[loud], size[s] { &[data-hovered] { color: blue; } & > i { width: 1px; } \
         @media (forced-colors: active) { &[data-hovered] { color: highlight; } } } } } }",
    );
    let cx = &b.compounds["btn.0"];
    let red = atom(&b.prod, &b.variants["btn.tone=loud"], "color: red");
    let blue = atom(&b.prod, cx, "color: blue");
    let forced = atom(&b.prod, cx, "color: highlight");
    assert!(outranks(&b.prod, &format!(".{blue}["), &format!(".{red}[")), "{}", b.prod);
    assert!(outranks(&b.prod, &format!(".{forced}["), &format!(".{blue}[")), "{}", b.prod);
    // The nested rule names the compound's class: production puts it in the compound's class list.
    assert!(b.prod.contains(".btn--tone-loud--size-s > i"), "{}", b.prod);
    assert_eq!(cx[0], "btn--tone-loud--size-s", "{cx:?}");
    assert!(!b.classes["btn"].contains(&"btn".to_string()), "{:?}", b.classes["btn"]);
    assert!(outranks(&b.dev, "color: blue", "color: red"), "{}", b.dev);
    assert!(outranks(&b.dev, "color: highlight", "color: blue"), "{}", b.dev);
    assert!(b.dev.contains(".btn--tone-loud--size-s[data-hovered] {"), "{}", b.dev);
    assert!(b.dev.contains(".btn--tone-loud--size-s > i {"), "{}", b.dev);
}

#[test]
fn a_variants_media_block_outranks_the_options_own_state_block() {
    let b = build(
        ".btn { @variants { tone { loud { &[data-hovered] { color: red; } \
         @media (forced-colors: active) { &[data-hovered] { color: highlight; } } } } } }",
    );
    let red = atom(&b.prod, &b.variants["btn.tone=loud"], "color: red");
    let forced = atom(&b.prod, &b.variants["btn.tone=loud"], "color: highlight");
    assert!(outranks(&b.prod, &format!(".{forced}["), &format!(".{red}[")), "{}", b.prod);
    assert!(outranks(&b.dev, "color: highlight", "color: red"), "{}", b.dev);
    assert!(b.dev.contains("@media (forced-colors: active) {\n  .btn--tone-loud[data-hovered] {"), "{}", b.dev);
}

/// A class nested in a variant option is the option's rule: what a later variant, or the class after
/// its `@variants`, writes for the same element beats it.
#[test]
fn a_class_nested_in_an_option_has_the_options_place() {
    let b = build(
        ".card { @variants { tone { q { .icon { color: red; } } } size { s { > .icon { color: green; } } } } \
         &:hover .icon { color: blue; } } .icon { margin: 0; }",
    );
    for css in [&b.dev, &b.prod] {
        assert!(outranks(css, ".card--size-s > .icon", ".card--tone-q .icon"), "{css}");
        assert!(outranks(css, ".card:hover .icon", ".card--tone-q .icon"), "{css}");
    }
}
