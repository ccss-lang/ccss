//! `@compose` puts what the composed class writes where the `@compose` is, its state blocks and
//! nested rules too: what's written before it loses, what's written after it wins, and of two
//! composed classes the later one wins. Each test builds files with the CLI, then reads which value
//! an element gets with the sheets loaded in every order, as a browser would: layers first (the
//! order the statements establish), then specificity, then position.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ccss-ties-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Builds every `(name, source)` into `out` (dev, or production with its whole sheet in `out`), as
/// one project.
fn build(dir: &Path, files: &[(&str, &str)], dev: bool) -> PathBuf {
    build_as("--build", dir, files, dev)
}

/// [`build`], or, with `mode` `--batch`, each file resolved with those it imports.
fn build_as(mode: &str, dir: &Path, files: &[(&str, &str)], dev: bool) -> PathBuf {
    for (name, src) in files {
        fs::write(dir.join(name), src).unwrap();
    }
    let out = dir.join(if dev { "dev" } else { "prod" });
    let mut args = vec![mode.to_string(), "--src-dir".into(), dir.display().to_string()];
    if dev {
        args.push("--dev".into());
    } else {
        args.extend(["--sheet-out".into(), out.display().to_string(), "--prefix".into(), "p".into()]);
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_ccss"))
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run ccss");
    let input: String = files.iter().map(|(n, _)| format!("{}\t{}\n", dir.join(n).display(), out.display())).collect();
    child.stdin.as_mut().unwrap().write_all(input.as_bytes()).unwrap();
    let res = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&res.stdout);
    assert!(res.status.success() && !stdout.contains("ERR"), "{stdout}{}", String::from_utf8_lossy(&res.stderr));
    out
}

fn read(p: &Path) -> String {
    fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// A rule: its layer, its selector, its declarations.
type Rule = (String, String, Vec<(String, String)>);

/// A sheet's rules, and the layer names its statements list.
fn parse(css: &str) -> (Vec<String>, Vec<Rule>) {
    let (mut names, mut rules) = (Vec::new(), Vec::new());
    let mut stack: Vec<String> = Vec::new(); // the at-rule preludes around the cursor
    let mut s = css;
    loop {
        s = s.trim_start();
        if s.is_empty() {
            break;
        }
        if let Some(rest) = s.strip_prefix('}') {
            stack.pop();
            s = rest;
            continue;
        }
        let end = s.find(['{', ';', '}']).expect("unterminated");
        let pre = s[..end].trim();
        if s[end..].starts_with(';') {
            if let Some(list) = pre.strip_prefix("@layer ") {
                names.extend(list.split(',').map(|n| n.trim().to_string()));
            }
            s = &s[end + 1..];
        } else if pre.starts_with('@') {
            stack.push(pre.to_string());
            s = &s[end + 1..];
        } else {
            let close = s.find('}').unwrap();
            let decls: Vec<(String, String)> = s[end + 1..close]
                .split(';')
                .filter_map(|d| d.split_once(':'))
                .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
                .collect();
            let layer = stack.iter().rev().find_map(|p| p.strip_prefix("@layer ")).unwrap_or("").to_string();
            for sel in pre.split(',') {
                rules.push((layer.clone(), sel.trim().to_string(), decls.clone()));
            }
            s = &s[close + 1..];
        }
    }
    (names, rules)
}

/// The rank of each layer the statements establish, lowest first: siblings by first appearance,
/// and a layer's own rules after all of its sublayers. Unlayered rules rank above every layer.
fn layer_ranks(names: &[String]) -> BTreeMap<String, usize> {
    #[derive(Default)]
    struct Node(Vec<(String, Node)>);
    let mut root = Node::default();
    for name in names {
        let mut node = &mut root;
        for seg in name.split('.') {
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
    let mut order = Vec::new();
    walk(&root, "", &mut order);
    let n = order.len();
    order.into_iter().enumerate().map(|(i, l)| (l, i)).chain([(String::new(), n)]).collect()
}

/// The specificity of a compound selector of classes and pseudo-classes, if an element with
/// `classes` (and `:hover` and `:active` when `hovered`) matches it. A guard is `:not(…)` of one
/// compound, alone or in `:where(…)`.
fn matches(sel: &str, classes: &HashSet<&str>, hovered: bool) -> Option<u32> {
    let mut n = 0;
    let mut s = sel;
    while !s.is_empty() {
        let (kind, rest) = s.split_at(1);
        let end = match (rest.find('('), rest.find(['.', ':'])) {
            (Some(open), next) if next.is_none_or(|next| open < next) => {
                let mut depth = 0;
                rest.find(|c| {
                    depth += i32::from(c == '(') - i32::from(c == ')');
                    c == ')' && depth == 0
                })? + 1
            }
            (_, next) => next.unwrap_or(rest.len()),
        };
        let name = &rest[..end];
        let inside = |f: &str| name.strip_prefix(f).and_then(|a| a.strip_suffix(')'));
        n += match kind {
            "." if classes.contains(name) => 1,
            ":" if hovered && matches!(name, "hover" | "active") => 1,
            ":" => match (inside("where("), inside("not(")) {
                (Some(arg), _) => matches(arg, classes, hovered).map(|_| 0)?,
                (_, Some(arg)) if matches(arg, classes, hovered).is_none() => 1,
                _ => return None,
            },
            _ => return None,
        };
        s = &rest[end..];
    }
    Some(n)
}

/// The value `prop` gets on an element with `classes`, with `sheets` loaded in this order.
fn drawn(sheets: &[String], classes: &[&str], hovered: bool, prop: &str) -> Option<String> {
    let classes: HashSet<&str> = classes.iter().copied().collect();
    let (mut names, mut rules) = (Vec::new(), Vec::new());
    for css in sheets {
        let (n, r) = parse(css);
        names.extend(n);
        rules.extend(r);
    }
    let ranks = layer_ranks(&names);
    rules
        .iter()
        .enumerate()
        .filter_map(|(i, (layer, sel, decls))| {
            let spec = matches(sel, &classes, hovered)?;
            // a one-value `padding` or `margin` sets each side
            let v = decls.iter().rev().find(|(k, _)| k == prop || prop.strip_prefix(k.as_str()).is_some_and(|t| t.starts_with('-')))?;
            Some(((ranks[layer.as_str()], spec, i), v.1.clone()))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, v)| v)
}

/// The value in every order the sheets can load in; panics if the order changes it.
fn drawn_in_any_order(sheets: &[String], classes: &[&str], hovered: bool, prop: &str) -> String {
    let mut seen = Vec::new();
    let n = sheets.len();
    let mut idx: Vec<usize> = (0..n).collect();
    // every permutation (Heap's algorithm), three or four sheets here
    let mut c = vec![0; n];
    let mut emit = |idx: &[usize]| {
        let order: Vec<String> = idx.iter().map(|&i| sheets[i].clone()).collect();
        seen.push(drawn(&order, classes, hovered, prop).unwrap_or_else(|| panic!("no {prop}")));
    };
    emit(&idx);
    let mut i = 0;
    while i < n {
        if c[i] < i {
            if i % 2 == 0 { idx.swap(0, i) } else { idx.swap(c[i], i) }
            emit(&idx);
            c[i] += 1;
            i = 0;
        } else {
            c[i] = 0;
            i += 1;
        }
    }
    assert!(seen.iter().all(|v| *v == seen[0]), "the load order changes {prop}: {seen:?}");
    seen.remove(0)
}

fn dev_sheets(out: &Path, stems: &[&str]) -> Vec<String> {
    stems.iter().map(|s| read(&out.join(format!("{s}.utilities.css")))).collect()
}

/// The classes production gives a static component.
fn prod_classes(out: &Path, stem: &str, ident: &str) -> Vec<String> {
    let ts = read(&out.join(format!("{stem}.ts")));
    let list = ts.split(&format!("{ident}Styles = \"")).nth(1).and_then(|s| s.split('"').next()).unwrap_or_else(|| panic!("{ts}"));
    list.split(' ').map(str::to_string).collect()
}

const A: &str = ".a { padding: 1px; }";
const B: &str = ".b { padding: 2px; }";

#[test]
fn the_later_target_wins_in_dev_whichever_sheet_loads_first() {
    let dir = temp_dir("later");
    let x = "@import './a.ccss';\n@import './b.ccss';\n.x { @compose { a; b; } color: red; }";
    let files = [("a.ccss", A), ("b.ccss", B), ("x.ccss", x)];
    let dev = build(&dir, &files, true);
    let sheets = dev_sheets(&dev, &["a", "b", "x"]);
    assert_eq!(drawn_in_any_order(&sheets, &["a", "b", "x"], false, "padding"), "2px");
    // the tie is settled on the composer only: an element with both classes and no composer
    // is as it was
    assert!(sheets[2].contains(".x {\n  padding: 2px;"), "{}", sheets[2]);

    let prod = build(&dir, &files, false);
    let whole = read(&prod.join("ccss.css"));
    let classes = prod_classes(&prod, "x", "x");
    let cs: Vec<&str> = classes.iter().map(String::as_str).collect();
    assert_eq!(drawn(&[whole], &cs, false, "padding").as_deref(), Some("2px"), "production, as before");
}

#[test]
fn listing_the_targets_the_other_way_round_flips_the_winner() {
    let dir = temp_dir("flip");
    let x = "@import './a.ccss';\n@import './b.ccss';\n.x { @compose { b; a; } }";
    let files = [("a.ccss", A), ("b.ccss", B), ("x.ccss", x)];
    let dev = build(&dir, &files, true);
    assert_eq!(drawn_in_any_order(&dev_sheets(&dev, &["a", "b", "x"]), &["b", "a", "x"], false, "padding"), "1px");
    let prod = build(&dir, &files, false);
    let classes = prod_classes(&prod, "x", "x");
    let cs: Vec<&str> = classes.iter().map(String::as_str).collect();
    assert_eq!(drawn(&[read(&prod.join("ccss.css"))], &cs, false, "padding").as_deref(), Some("1px"));
}

#[test]
fn targets_in_the_composers_own_file_tie_the_same_way() {
    let dir = temp_dir("local");
    // b's rule first in the sheet: without the tie rule, a's would win by position
    let src = format!("{B}\n{A}\n.x {{ @compose {{ a; b; }} }}");
    let dev = build(&dir, &[("all.ccss", &src)], true);
    assert_eq!(drawn_in_any_order(&dev_sheets(&dev, &["all"]), &["a", "b", "x"], false, "padding"), "2px");
}

#[test]
fn the_composers_own_declaration_still_wins() {
    let dir = temp_dir("own");
    let x = "@import './a.ccss';\n@import './b.ccss';\n.x { @compose { a; b; } padding: 3px; }";
    let dev = build(&dir, &[("a.ccss", A), ("b.ccss", B), ("x.ccss", x)], true);
    assert_eq!(drawn_in_any_order(&dev_sheets(&dev, &["a", "b", "x"]), &["a", "b", "x"], false, "padding"), "3px");
}

#[test]
fn an_earlier_targets_state_still_beats_the_later_targets_base() {
    let dir = temp_dir("state");
    let a = ".a { padding: 1px; &:hover { padding: 5px; } }";
    let x = "@import './a.ccss';\n@import './b.ccss';\n.x { @compose { a; b; } }";
    let files = [("a.ccss", a), ("b.ccss", B), ("x.ccss", x)];
    let dev = build(&dir, &files, true);
    let sheets = dev_sheets(&dev, &["a", "b", "x"]);
    assert_eq!(drawn_in_any_order(&sheets, &["a", "b", "x"], true, "padding"), "5px");
    assert_eq!(drawn_in_any_order(&sheets, &["a", "b", "x"], false, "padding"), "2px");
    let prod = build(&dir, &files, false);
    let classes = prod_classes(&prod, "x", "x");
    let cs: Vec<&str> = classes.iter().map(String::as_str).collect();
    assert_eq!(drawn(&[read(&prod.join("ccss.css"))], &cs, true, "padding").as_deref(), Some("5px"), "as in production");
}

#[test]
fn a_top_level_rule_naming_the_later_target_still_wins() {
    let dir = temp_dir("top");
    let b = ".b { padding: 2px; }\n@media (min-width: 0px) { .b { padding: 9px; } }";
    let x = "@import './a.ccss';\n@import './b.ccss';\n.x { @compose { a; b; } }";
    let dev = build(&dir, &[("a.ccss", A), ("b.ccss", b), ("x.ccss", x)], true);
    // the test reads every @media as holding
    assert_eq!(drawn_in_any_order(&dev_sheets(&dev, &["a", "b", "x"]), &["a", "b", "x"], false, "padding"), "9px");
}

#[test]
fn a_nested_compose_ties_through_the_flattened_chain() {
    let dir = temp_dir("nested");
    let y = "@import './a.ccss';\n@import './b.ccss';\n.y { @compose { a; b; } }";
    let x = "@import './y.ccss';\n.x { @compose { y; } }";
    let dev = build(&dir, &[("a.ccss", A), ("b.ccss", B), ("y.ccss", y), ("x.ccss", x)], true);
    assert_eq!(drawn_in_any_order(&dev_sheets(&dev, &["a", "b", "y", "x"]), &["a", "b", "y", "x"], false, "padding"), "2px");
}

#[test]
fn a_longhand_after_a_shorthand_ties_on_its_side_only() {
    let dir = temp_dir("longhand");
    let b = ".b { padding-left: 4px; }";
    let x = "@import './a.ccss';\n@import './b.ccss';\n.x { @compose { a; b; } }";
    let dev = build(&dir, &[("a.ccss", A), ("b.ccss", b), ("x.ccss", x)], true);
    let sheets = dev_sheets(&dev, &["a", "b", "x"]);
    assert_eq!(drawn_in_any_order(&sheets, &["a", "b", "x"], false, "padding-left"), "4px");
    assert!(!sheets[2].contains("padding: 1px"), "a's shorthand isn't repeated: {}", sheets[2]);
}

// CSS's order across at-rules: a declaration under `@supports` or `@media` is a rule like any
// other, so where its condition holds, the one written later wins, as Chrome draws it. Each `drawn`
// here takes every at-rule as holding.

const EARLY_AT: &str = ".early { @supports (display: grid) { padding: 1px; } }";
const LATE: &str = ".late { padding: 2px; }";

/// What production gives `.ident` from `stem`, drawn on its whole sheet.
fn prod_drawn(prod: &Path, stem: &str, ident: &str, prop: &str) -> Option<String> {
    let classes = prod_classes(prod, stem, ident);
    let cs: Vec<&str> = classes.iter().map(String::as_str).collect();
    drawn(&[read(&prod.join("ccss.css"))], &cs, false, prop)
}

#[test]
fn an_earlier_targets_at_rule_declaration_loses_to_the_later_targets_plain_one() {
    let dir = temp_dir("at-later");
    let x = "@import './early.ccss';\n@import './late.ccss';\n.x { @compose { early; late; } }";
    let files = [("early.ccss", EARLY_AT), ("late.ccss", LATE), ("x.ccss", x)];
    let dev = build(&dir, &files, true);
    assert_eq!(drawn_in_any_order(&dev_sheets(&dev, &["early", "late", "x"]), &["early", "late", "x"], false, "padding"), "2px");
    let prod = build(&dir, &files, false);
    assert_eq!(prod_drawn(&prod, "x", "x", "padding").as_deref(), Some("2px"));
}

#[test]
fn a_later_targets_at_rule_declaration_beats_the_earlier_targets_plain_one() {
    let dir = temp_dir("at-earlier");
    let x = "@import './early.ccss';\n@import './late.ccss';\n.x { @compose { late; early; } }";
    let files = [("early.ccss", EARLY_AT), ("late.ccss", LATE), ("x.ccss", x)];
    let dev = build(&dir, &files, true);
    assert_eq!(drawn_in_any_order(&dev_sheets(&dev, &["early", "late", "x"]), &["late", "early", "x"], false, "padding"), "1px");
    let prod = build(&dir, &files, false);
    assert_eq!(prod_drawn(&prod, "x", "x", "padding").as_deref(), Some("1px"));
}

#[test]
fn inside_one_class_a_declaration_written_after_an_at_rule_block_beats_it() {
    let dir = temp_dir("own-after");
    let src = ".box { @supports (display: grid) { padding: 1px; } padding: 2px; }";
    let dev = build(&dir, &[("box.ccss", src)], true);
    assert_eq!(drawn_in_any_order(&dev_sheets(&dev, &["box"]), &["box"], false, "padding"), "2px");
    let prod = build(&dir, &[("box.ccss", src)], false);
    assert_eq!(prod_drawn(&prod, "box", "box", "padding").as_deref(), Some("2px"));
}

#[test]
fn inside_one_class_an_at_rule_block_written_after_a_declaration_beats_it() {
    let dir = temp_dir("own-before");
    let src = ".box { padding: 2px; @supports (display: grid) { padding: 1px; } }";
    let dev = build(&dir, &[("box.ccss", src)], true);
    assert_eq!(drawn_in_any_order(&dev_sheets(&dev, &["box"]), &["box"], false, "padding"), "1px");
    let prod = build(&dir, &[("box.ccss", src)], false);
    assert_eq!(prod_drawn(&prod, "box", "box", "padding").as_deref(), Some("1px"));
}

#[test]
fn a_state_block_later_in_its_own_class_still_loses_to_a_later_targets_state() {
    // `a`'s `:hover` comes after another state block of its weight, so it sits above `b`'s
    // `:hover` by position in its own class; `@compose { a; b; }` still lets `b` win
    let dir = temp_dir("state-position");
    let a = ".a { &[data-a] { padding: 3px; } &:hover { padding: 1px; } }";
    let b = ".b { &:hover { padding: 2px; } }";
    let x = "@import './a.ccss';\n@import './b.ccss';\n.x { @compose { a; b; } }";
    let files = [("a.ccss", a), ("b.ccss", b), ("x.ccss", x)];
    let dev = build(&dir, &files, true);
    assert_eq!(drawn_in_any_order(&dev_sheets(&dev, &["a", "b", "x"]), &["a", "b", "x"], true, "padding"), "2px");
    let prod = build(&dir, &files, false);
    let classes = prod_classes(&prod, "x", "x");
    let cs: Vec<&str> = classes.iter().map(String::as_str).collect();
    assert_eq!(drawn(&[read(&prod.join("ccss.css"))], &cs, true, "padding").as_deref(), Some("2px"));
}

// `@compose` places the composed component's declarations where it's written: a component is lists
// of declarations in the order written, and `@compose` puts the composed component's lists there.
// What the composer writes before a `@compose` loses to the composed declarations, what it writes
// after beats them, as if they were written there.

/// What `stem`'s class draws for `prop` in both builds: the dev build's in every sheet order (one
/// sheet per file; `classes` is the dev class string), production's from its sheet.
fn both(name: &str, files: &[(&str, &str)], classes: &[&str], stem: &str, prop: &str) -> (String, Option<String>) {
    let dir = temp_dir(name);
    let stems: Vec<&str> = files.iter().map(|(f, _)| f.trim_end_matches(".ccss")).collect();
    let dev = build(&dir, files, true);
    let d = drawn_in_any_order(&dev_sheets(&dev, &stems), classes, false, prop);
    let prod = build(&dir, files, false);
    (d, prod_drawn(&prod, stem, stem, prop))
}

const G: &str = ".g { gap: 2px; }";

#[test]
fn a_declaration_written_before_compose_loses_to_the_composed_one() {
    let s = "@import './g.ccss';\n.s { gap: 4px; @compose { g; } }";
    let (dev, prod) = both("before-compose", &[("g.ccss", G), ("s.ccss", s)], &["g", "s"], "s", "gap");
    assert_eq!((dev.as_str(), prod.as_deref()), ("2px", Some("2px")));
}

#[test]
fn a_declaration_written_after_compose_beats_the_composed_one() {
    let s = "@import './g.ccss';\n.s { gap: 4px; @compose { g; } gap: 5px; }";
    let (dev, prod) = both("after-compose", &[("g.ccss", G), ("s.ccss", s)], &["g", "s"], "s", "gap");
    assert_eq!((dev.as_str(), prod.as_deref()), ("5px", Some("5px")));
}

#[test]
fn an_at_rule_block_written_before_compose_loses_to_the_composed_declaration() {
    let s = "@import './g.ccss';\n.s { @media (min-width: 1px) { gap: 4px; } @compose { g; } }";
    let (dev, prod) = both("media-before-compose", &[("g.ccss", G), ("s.ccss", s)], &["g", "s"], "s", "gap");
    assert_eq!((dev.as_str(), prod.as_deref()), ("2px", Some("2px")));
}

#[test]
fn a_composed_at_rule_declaration_beats_what_is_written_before_compose() {
    let g = ".g { @supports (display: grid) { gap: 2px; } }";
    let s = "@import './g.ccss';\n.s { gap: 4px; @compose { g; } }";
    let (dev, prod) = both("composed-at", &[("g.ccss", g), ("s.ccss", s)], &["g", "s"], "s", "gap");
    assert_eq!((dev.as_str(), prod.as_deref()), ("2px", Some("2px")));
}

#[test]
fn a_later_composed_component_beats_an_earlier_one_that_composes_more() {
    // `deep` composes, so it sits a compose depth above `shallow`; listed first, it still loses
    let files = [
        ("d0.ccss", ".d0 { gap: 1px; }"),
        ("deep.ccss", "@import './d0.ccss';\n.deep { @compose { d0; } gap: 3px; }"),
        ("shallow.ccss", ".shallow { gap: 2px; }"),
        ("x.ccss", "@import './deep.ccss';\n@import './shallow.ccss';\n.x { @compose { deep; shallow; } }"),
    ];
    let (dev, prod) = both("depths", &files, &["d0", "deep", "shallow", "x"], "x", "gap");
    assert_eq!((dev.as_str(), prod.as_deref()), ("2px", Some("2px")));
}

#[test]
fn a_composed_component_keeps_its_own_order_when_composed() {
    // `g` writes 1px before composing `h`'s 2px: `g` draws 2px, and so does what composes it
    let files = [
        ("h.ccss", ".h { gap: 2px; }"),
        ("g.ccss", "@import './h.ccss';\n.g { gap: 1px; @compose { h; } }"),
        ("s.ccss", "@import './g.ccss';\n.s { gap: 4px; @compose { g; } }"),
    ];
    let (dev, prod) = both("nested-order", &files, &["h", "g", "s"], "s", "gap");
    assert_eq!((dev.as_str(), prod.as_deref()), ("2px", Some("2px")));
    let (dev, prod) = both("nested-order-g", &files[..2], &["h", "g"], "g", "gap");
    assert_eq!((dev.as_str(), prod.as_deref()), ("2px", Some("2px")));
}

// `@compose` inside an at-rule block: the composed class's declarations are copied into the block
// where the `@compose` is written.

#[test]
fn compose_in_an_at_rule_block_applies_under_it() {
    let x = ".pad4 { padding: 4px; }\n.x { padding: 1px; @media (min-width: 1px) { @compose { pad4; } } }";
    let (dev, prod) = both("compose-in-media", &[("x.ccss", x)], &["x"], "x", "padding");
    assert_eq!((dev.as_str(), prod.as_deref()), ("4px", Some("4px")));
}

#[test]
fn compose_in_an_at_rule_block_sits_among_its_declarations_where_written() {
    let before = ".pad4 { padding: 4px; }\n.x { @media (min-width: 1px) { @compose { pad4; } padding: 2px; } }";
    let (dev, prod) = both("compose-media-before", &[("x.ccss", before)], &["x"], "x", "padding");
    assert_eq!((dev.as_str(), prod.as_deref()), ("2px", Some("2px")));
    let after = ".pad4 { padding: 4px; }\n.x { @media (min-width: 1px) { padding: 2px; @compose { pad4; } } }";
    let (dev, prod) = both("compose-media-after", &[("x.ccss", after)], &["x"], "x", "padding");
    assert_eq!((dev.as_str(), prod.as_deref()), ("4px", Some("4px")));
}

#[test]
fn compose_in_a_variant_options_at_rule_block_is_copied_in() {
    let dir = temp_dir("compose-option-media");
    let x = ".pad4 { padding: 4px; }\n\
             .x { padding: 1px; @variants { size { big { @media (min-width: 1px) { @compose { pad4; } } } } } }";
    let dev = build(&dir, &[("x.ccss", x)], true);
    let css = read(&dev.join("x.utilities.css"));
    assert!(css.contains("@media (min-width: 1px) {\n  .x--size-big {\n    padding: 4px;"), "{css}");
}

#[test]
fn compose_in_a_compounds_at_rule_block_is_an_error() {
    let src = ".pad4 { padding: 4px; }\n\
               .x { @variants { a { on { color: red; } } b { on { color: blue; } } \
               @compound { a[on], b[on] { @media (min-width: 1px) { @compose { pad4; } } } } } }";
    let doc = ccss_compiler::CCSSDocument::parse(src).expect("parse");
    let errs = ccss_compiler::lower::lower(doc).expect_err("a compound composes nothing");
    assert!(errs.iter().any(|e| e.message == ccss_compiler::diag::COMPOSE_IN_COMPOUND), "{errs:?}");
}

// At-rule blocks inside a nested selector: as CSS nesting reads them, the block holds the selector
// around what's written in it, where it's written.

/// What an element with `.c` and `extra` (hovered if `hovered`) draws for `prop` in both builds of
/// `src`, written as `c.ccss`.
fn nested(name: &str, src: &str, extra: &[&str], hovered: bool, prop: &str) -> (Option<String>, Option<String>) {
    let dir = temp_dir(name);
    let dev = build(&dir, &[("c.ccss", src)], true);
    let cs: Vec<&str> = ["c"].iter().chain(extra).copied().collect();
    let d = drawn(&dev_sheets(&dev, &["c"]), &cs, hovered, prop);
    let prod = build(&dir, &[("c.ccss", src)], false);
    let mut classes = prod_classes(&prod, "c", "c");
    classes.extend(extra.iter().map(|e| e.to_string()));
    let cs: Vec<&str> = classes.iter().map(String::as_str).collect();
    (d, drawn(&[read(&prod.join("ccss.css"))], &cs, hovered, prop))
}

#[test]
fn an_at_rule_block_in_a_nested_selector_applies_under_it() {
    let src = ".c { &.on { padding: 1px; @media (min-width: 1px) { padding: 4px; } } }";
    let four = (Some("4px".to_string()), Some("4px".to_string()));
    assert_eq!(nested("nested-media", src, &["on"], false, "padding"), four);
    let deeper = ".c { &.on { &.x { @media (min-width: 1px) { padding: 4px; } } } }";
    assert_eq!(nested("nested-media-deeper", deeper, &["on", "x"], false, "padding"), four);
}

#[test]
fn a_declaration_after_an_at_rule_block_in_a_nested_selector_beats_it() {
    // CSS keeps a declaration after a nested rule in place (a nested declarations rule)
    let src = ".c { &.on { @media (min-width: 1px) { padding: 4px; } padding: 1px; } }";
    let one = (Some("1px".to_string()), Some("1px".to_string()));
    assert_eq!(nested("nested-media-then-decl", src, &["on"], false, "padding"), one);
}

#[test]
fn a_state_block_in_a_nested_selectors_at_rule_block_is_the_selectors_state() {
    let src = ".c { &.on { @media (min-width: 1px) { &:hover { padding: 4px; } } padding: 1px; } }";
    let four = (Some("4px".to_string()), Some("4px".to_string()));
    assert_eq!(nested("nested-media-state", src, &["on"], true, "padding"), four);
    let one = (Some("1px".to_string()), Some("1px".to_string()));
    assert_eq!(nested("nested-media-state-off", src, &["on"], false, "padding"), one);
}

/// A nested rule holding only an at-rule block, or nothing, writes nothing of its own: no empty
/// rule in dev, no empty `@layer …{}` in production, and no layer of its own in the order. Production
/// writes no empty block for a top-level rule written empty, or a state block holding only a nested
/// rule, either.
#[test]
fn a_nested_rule_with_nothing_of_its_own_writes_no_empty_rule() {
    let src = ".c { color: red; > li { @media (min-width: 1px) { padding: 4px; } } &.on { &.x { @supports (display: grid) { gap: 1px; } } } > i {} &:focus { > b { margin: 0; } } }\n.d:focus-visible {}";
    let dir = temp_dir("nested-nothing-own");
    let dev = read(&build(&dir, &[("c.ccss", src)], true).join("c.utilities.css"));
    let prod = read(&build(&dir, &[("c.ccss", src)], false).join("ccss.css"));
    // Dev keeps a top-level rule written empty, as written.
    let (_, rules) = parse(&dev);
    let empty: Vec<&str> = rules.iter().filter(|(_, _, ds)| ds.is_empty()).map(|(_, s, _)| s.as_str()).collect();
    assert_eq!(empty, [".d:focus-visible"], "dev: an empty nested rule\n{dev}");
    assert!(!prod.contains("{}"), "prod: an empty block\n{prod}");
    for (which, css) in [("dev", &dev), ("prod", &prod)] {
        for d in ["padding:", "gap:"] {
            assert!(css.replace(' ', "").contains(d), "{which}: {d} not written\n{css}");
        }
    }
}

#[test]
fn compose_in_a_nested_selectors_at_rule_block_is_an_error() {
    let src = ".pad4 { padding: 4px; }\n.c { > li { @media (min-width: 1px) { @compose { pad4; } } } }";
    let err = ccss_compiler::CCSSDocument::parse(src).expect_err("@compose has no class to go on here");
    assert!(err.to_string().contains("inside a nested selector"), "{err}");
}

// What a variant option composes is written after what the base composes, and a class composed
// twice counts where it's written last (the later composed class wins in dev and production alike,
// under `@supports` and `@media` too).

/// What production draws for `prop` on `.x` with its one option on: the classes the runtime's
/// resolver adds (the base's, the option's, and each chain's last entry whose slot is on), on the
/// whole sheet.
fn prod_with_option(prod: &Path, hovered: bool, prop: &str) -> Option<String> {
    let ts = read(&prod.join("x.ts"));
    let text = |key: &str| ts.split(&format!("{key}: \"")).nth(1).and_then(|s| s.split('"').next());
    let mut classes: Vec<&str> = [text("base"), text("sm")].into_iter().flatten().collect();
    if let Some(chain) = ts.split("chain: [").nth(1).and_then(|s| s.split("\n  ],").next()) {
        for list in chain.lines().filter_map(|l| l.trim().strip_prefix('[')) {
            // `0, "a", 1, "b"],`: slots 0 and 1 are on
            classes.extend(list.split('"').skip(1).step_by(2).last());
        }
    }
    let classes: Vec<&str> = classes.iter().flat_map(|c| c.split(' ')).collect();
    drawn(&[read(&prod.join("ccss.css"))], &classes, hovered, prop)
}

/// What `.x`, declared by `x` beside `files`, draws for `prop` with its option `sm` on, in dev in any
/// sheet order (`composed`: the classes its string holds before its own) and in production.
fn with_option(name: &str, files: &[(&str, &str)], x: &str, composed: &[&str], hovered: bool, prop: &str) -> (String, String) {
    let dir = temp_dir(name);
    let files: Vec<(&str, &str)> = files.iter().copied().chain([("x.ccss", x)]).collect();
    let stems: Vec<&str> = files.iter().map(|(f, _)| f.trim_end_matches(".ccss")).collect();
    let classes: Vec<&str> = composed.iter().copied().chain(["x", "x--size-sm"]).collect();
    let dev = build(&dir, &files, true);
    let d = drawn_in_any_order(&dev_sheets(&dev, &stems), &classes, hovered, prop);
    let p = prod_with_option(&build(&dir, &files, false), hovered, prop);
    (d, p.expect("production sets it"))
}

fn twice(value: &str) -> (String, String) {
    (value.to_string(), value.to_string())
}

#[test]
fn an_options_composed_class_beats_the_bases() {
    // `b`'s sheet has nothing to say it's later: composed the other way round, `a` wins
    let files = [("a.ccss", A), ("b.ccss", B)];
    let x = ".x { @compose { b; } @variants { size { sm { @compose { a; } } } } }";
    assert_eq!(with_option("opt", &files, x, &["b", "a"], false, "padding"), twice("1px"));
    let x = ".x { @compose { a; } @variants { size { sm { @compose { b; } } } } }";
    assert_eq!(with_option("opt-flip", &files, x, &["a", "b"], false, "padding"), twice("2px"));
}

#[test]
fn an_options_composed_class_beats_the_bases_at_rule_declaration() {
    let files = [("early.ccss", EARLY_AT), ("late.ccss", LATE)];
    let x = ".x { @compose { early; } @variants { size { sm { @compose { late; } } } } }";
    assert_eq!(with_option("opt-at", &files, x, &["early", "late"], false, "padding"), twice("2px"));
}

#[test]
fn an_options_composed_class_beats_what_the_base_composes_from_a_composer() {
    // `y` composes, so its own declarations sit a depth above `a`'s
    let y = ".y { @compose { b; } padding: 5px; }";
    let files = [("a.ccss", A), ("b.ccss", B), ("y.ccss", y)];
    let x = ".x { @compose { y; } @variants { size { sm { @compose { a; } } } } }";
    assert_eq!(with_option("opt-deep", &files, x, &["b", "y", "a"], false, "padding"), twice("1px"));
}

#[test]
fn an_options_composed_class_beats_what_the_class_writes_before_its_variants() {
    let x = ".x { padding: 9px; @variants { size { sm { @compose { a; } } } } }";
    assert_eq!(with_option("opt-own", &[("a.ccss", A)], x, &["a"], false, "padding"), twice("1px"));
    // and loses to what the option writes itself
    let x = ".x { padding: 9px; @variants { size { sm { @compose { a; } padding: 3px; } } } }";
    assert_eq!(with_option("opt-own-last", &[("a.ccss", A)], x, &["a"], false, "padding"), twice("3px"));
}

#[test]
fn an_options_composed_state_beats_the_bases() {
    // `a`'s second hover rule sits above `b`'s only one by its place in `a`
    let a = ".a { &:hover { padding: 0; } @supports (display: grid) { &:hover { padding: 1px; } } }";
    let b = ".b { &:hover { padding: 2px; } }";
    let files = [("a.ccss", a), ("b.ccss", b)];
    let x = ".x { @compose { a; } @variants { size { sm { @compose { b; } } } } }";
    assert_eq!(with_option("opt-state", &files, x, &["a", "b"], true, "padding"), twice("2px"));
}

#[test]
fn a_class_composed_twice_counts_where_it_is_last() {
    // `y` settles `a; b` for `b`, and `x`, which holds `y`'s classes too, takes `a` after it
    let y = ".y { @compose { a; b; } }";
    let x = ".x { @compose { y; a; } }";
    let files = [("a.ccss", A), ("b.ccss", B), ("y.ccss", y), ("x.ccss", x)];
    let drawn = both("twice", &files, &["a", "b", "y", "a", "x"], "x", "padding");
    assert_eq!(drawn, ("1px".to_string(), Some("1px".to_string())));
}

// What a composed class writes in state blocks and nested rules is placed as its declarations are.

/// [`both`] on an element that is hovered and pressed and has the class `on` too.
fn both_on(name: &str, files: &[(&str, &str)], composed: &[&str], prop: &str) -> (String, String) {
    let dir = temp_dir(name);
    let stems: Vec<&str> = files.iter().map(|(f, _)| f.trim_end_matches(".ccss")).collect();
    let classes: Vec<&str> = composed.iter().copied().chain(["x", "on"]).collect();
    let dev = drawn_in_any_order(&dev_sheets(&build(&dir, files, true), &stems), &classes, true, prop);
    let prod = build(&dir, files, false);
    let mut classes = prod_classes(&prod, "x", "x");
    classes.push("on".into());
    let classes: Vec<&str> = classes.iter().map(String::as_str).collect();
    (dev, drawn(&[read(&prod.join("ccss.css"))], &classes, true, prop).expect("production sets it"))
}

#[test]
fn a_composed_state_or_nested_rule_is_where_the_compose_is() {
    for (kind, block) in [("state", "&:hover"), ("nested", "&.on")] {
        let g = format!(".g {{ {block} {{ gap: 2px; }} }}");
        let before = format!(".x {{ {block} {{ gap: 4px; }} @compose {{ g; }} }}");
        let files = [("g.ccss", g.as_str()), ("x.ccss", &before)];
        assert_eq!(both_on(&format!("{kind}-before"), &files, &["g"], "gap"), twice("2px"), "{kind}, written before");
        let after = format!(".x {{ @compose {{ g; }} {block} {{ gap: 4px; }} }}");
        let files = [("g.ccss", g.as_str()), ("x.ccss", &after)];
        assert_eq!(both_on(&format!("{kind}-after"), &files, &["g"], "gap"), twice("4px"), "{kind}, written after");
    }
}

#[test]
fn of_two_composed_classes_nested_rules_the_later_ones_wins() {
    let files = |x| [("a.ccss", ".a { &.on { padding: 1px; } }"), ("b.ccss", ".b { &.on { padding: 2px; } }"), ("x.ccss", x)];
    assert_eq!(both_on("two-nested", &files(".x { @compose { a; b; } }"), &["a", "b"], "padding"), twice("2px"));
    assert_eq!(both_on("two-nested-flip", &files(".x { @compose { b; a; } }"), &["b", "a"], "padding"), twice("1px"));
}

#[test]
fn compose_is_in_place_in_an_option_and_after_the_variants() {
    let x = ".x { @variants { size { sm { padding: 3px; @compose { a; } } } } }";
    assert_eq!(with_option("opt-in-place", &[("a.ccss", A)], x, &["a"], false, "padding"), twice("1px"));
    let x = ".x { @compose { a; } @variants { size { sm { padding: 3px; } } } }";
    assert_eq!(with_option("before-variants", &[("a.ccss", A)], x, &["a"], false, "padding"), twice("3px"));
    let x = ".x { @variants { size { sm { padding: 3px; } } } @compose { a; } }";
    assert_eq!(with_option("after-variants", &[("a.ccss", A)], x, &["a"], false, "padding"), twice("1px"));
}

#[test]
fn a_composed_state_takes_its_place_in_the_order_of_the_classs_states() {
    // composed after the class's `:active`, `a`'s `:hover` is the later state, in an option too
    let files = [("a.ccss", ".a { &:hover { padding: 1px; } }")];
    let x = ".x { &:active { padding: 2px; } @compose { a; } @variants { size { sm { &:active { padding: 3px; } } } } }";
    assert_eq!(with_option("states", &files, x, &["a"], true, "padding"), twice("1px"));
    let x = ".x { @compose { a; } &:active { padding: 2px; } @variants { size { sm { &:active { padding: 3px; } } } } }";
    assert_eq!(with_option("states-before", &files, x, &["a"], true, "padding"), twice("3px"));
}

#[test]
fn a_composed_state_never_makes_a_class_with_an_order_of_its_own_an_error() {
    // `a` writes `:active` then `:hover`, `x` the other way round: `x`'s own order holds
    let files = [
        ("a.ccss", ".a { &:active { padding: 1px; } &:hover { padding: 2px; } }"),
        ("x.ccss", ".x { @compose { a; } &:hover { padding: 3px; } &:active { padding: 4px; } }"),
    ];
    assert_eq!(both_on("own-order", &files, &["a"], "padding"), twice("4px"));
}

#[test]
fn in_scoped_resolution_compose_is_where_it_is_written() {
    let files = [
        ("g.ccss", ".g { gap: 2px; &:hover { gap: 3px; } }"),
        ("y.ccss", "@import './g.ccss';\n.y { gap: 1px; @compose { g; } }"),
        ("x.ccss", "@import './g.ccss';\n@import './y.ccss';\n.x { gap: 4px; &:hover { gap: 5px; } @compose { y; } }"),
    ];
    for (hovered, gap) in [(false, "2px"), (true, "3px")] {
        assert_eq!(scoped("scoped-place", &files, &["g", "y", "x"], "x", hovered, "gap"), twice(gap));
    }
}

/// What the last of `classes`, `stem`'s, draws for `prop` in scoped resolution, in dev in any sheet
/// order (`classes`: its class string, less each file's tag) and in production.
fn scoped(
    name: &str,
    files: &[(&str, &str)],
    classes: &[&str],
    stem: &str,
    hovered: bool,
    prop: &str,
) -> (String, String) {
    let dir = temp_dir(name);
    let stems: Vec<&str> = files.iter().map(|(n, _)| n.trim_end_matches(".ccss")).collect();
    let dev = build_as("--batch", &dir, files, true);
    let last = classes.last().unwrap();
    let written = prod_classes(&dev, stem, last);
    let untagged: Vec<&str> = written.iter().map(|c| c.rsplit_once('_').expect("a tag").0).collect();
    assert_eq!(untagged, classes);
    let written: Vec<&str> = written.iter().map(String::as_str).collect();
    let prod = build_as("--batch", &dir, files, false);
    let list = prod_classes(&prod, stem, last);
    let list: Vec<&str> = list.iter().map(String::as_str).collect();
    (
        drawn_in_any_order(&dev_sheets(&dev, &stems), &written, hovered, prop),
        drawn(&[read(&prod.join("ccss.css"))], &list, hovered, prop).unwrap_or_default(),
    )
}

/// In scoped resolution, a class a file only nests isn't declared there: composing it, in that file
/// or in one that imports both, takes the one its declaration is imported from, whichever import
/// comes first.
#[test]
fn a_class_only_nested_doesnt_replace_an_imported_one() {
    let title = ("t.ccss", ".title { margin: 1px; }");
    let nests = ("a.ccss", "@import './t.ccss';\n.card { .title { color: red; } }\n.big { @compose { title; } }");
    assert_eq!(scoped("nested-own", &[title, nests], &["title", "big"], "a", false, "margin"), twice("1px"));
    let card = ("card.ccss", ".card { .title { color: red; } }");
    // `below` brings `t` through its own import
    let below = ("below.ccss", "@import './t.ccss';\n.other { gap: 1px; }");
    for (i, imports) in [["t", "card"], ["card", "t"], ["below", "card"], ["card", "below"]].iter().enumerate() {
        let [a, b] = imports;
        let page = format!("@import './{a}.ccss';\n@import './{b}.ccss';\n.page {{ @compose {{ title; }} }}");
        let files = [title, card, below, ("page.ccss", page.as_str())];
        let name = format!("nested-imported-{i}");
        assert_eq!(scoped(&name, &files, &["title", "page"], "page", false, "margin"), twice("1px"), "{imports:?}");
    }
}

/// A block copies a composed class's declarations in the order they're written, those it composes
/// itself where its own `@compose` is, as a class that composes it draws them.
#[test]
fn a_block_copies_what_a_composed_class_composes_where_its_written() {
    let zero = ("zero.ccss", ".zero { padding: 1px; }");
    for (name, one, padding) in [
        ("copied-after", ".one { padding: 2px; @compose { zero; } }", "1px"),
        ("copied-before", ".one { @compose { zero; } padding: 2px; }", "2px"),
        ("copied-between", ".one { padding: 2px; @compose { zero; } padding: 3px; }", "3px"),
    ] {
        let files = [zero, ("one.ccss", one), ("x.ccss", ".x { &:hover { @compose { one; } } }")];
        assert_eq!(both_on(name, &files, &[], "padding"), twice(padding), "{one}");
        let whole = [zero, ("one.ccss", one), ("x.ccss", ".x { @compose { one; } }")];
        assert_eq!(both_on(name, &whole, &["zero", "one"], "padding"), twice(padding), "{one}");
    }
}

#[test]
fn a_composed_classes_at_rule_blocks_keep_apart() {
    // `a`'s and `b`'s blocks are two, as pasted: neither ranks `:active` against `:hover`, so `a`,
    // composed again last, wins
    let files = [
        ("a.ccss", ".a { @media (min-width: 1px) { &:active { padding: 1px; } } }"),
        ("b.ccss", ".b { @media (min-width: 1px) { &:hover { padding: 2px; } } }"),
        ("c.ccss", ".c { @compose { a; b; } }"),
        ("x.ccss", ".x { @compose { c; a; } }"),
    ];
    assert_eq!(both_on("blocks-apart", &files, &["a", "b", "c", "a"], "padding"), twice("1px"));
}

#[test]
fn a_state_on_both_sides_of_another_isnt_ranked_against_it() {
    // with `a`'s `:hover` before the `:active` and the class's after it, the option's `:active` isn't
    // held back, as when `a`'s block is written there
    let files = [("a.ccss", ".a { &:hover { color: red; } }")];
    let x = ".x { @compose { a; } &:active { color: blue; padding: 2px; } &:hover { padding: 4px; } \
             @variants { size { sm { &:active { padding: 3px; } } } } }";
    assert_eq!(with_option("both-sides", &files, x, &["a"], true, "padding"), twice("3px"));
}
