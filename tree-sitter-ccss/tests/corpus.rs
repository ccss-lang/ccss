//! The grammar reads what the compiler takes with no error: the repository's own .ccss files, and
//! those in the directories `CCSS_CORPUS` names (as `PATH` names its own), an app's say. lang-ccss's
//! corpus test reads the same files with the CodeMirror grammar.

use std::path::{Path, PathBuf};

use tree_sitter::{Node, Parser, Query, Tree};

fn parse(src: &str) -> Tree {
    let mut parser = Parser::new();
    parser.set_language(&tree_sitter_ccss::LANGUAGE.into()).unwrap();
    parser.parse(src, None).unwrap()
}

/// Every node of a tree, a parent before its children.
fn nodes(tree: &Tree) -> Vec<Node<'_>> {
    let mut all = vec![tree.root_node()];
    let mut i = 0;
    while i < all.len() {
        let mut cursor = all[i].walk();
        let children: Vec<_> = all[i].children(&mut cursor).collect();
        all.extend(children);
        i += 1;
    }
    all
}

/// The texts of a kind of node, in order.
fn texts<'s>(src: &'s str, kind: &str) -> Vec<&'s str> {
    let tree = parse(src);
    assert!(!tree.root_node().has_error(), "{src:?}: {}", tree.root_node());
    let mut found: Vec<_> = nodes(&tree)
        .into_iter()
        .filter(|node| node.kind() == kind)
        .map(|node| node.byte_range())
        .collect();
    found.sort_by_key(|range| range.start);
    found.into_iter().map(|range| &src[range]).collect()
}

/// Every .ccss file under a directory, but for installed packages and build output.
fn files(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy();
        if path.is_dir() {
            if !name.starts_with('.') && name != "node_modules" && name != "target" {
                files(&path, found);
            }
        } else if name.ends_with(".ccss") {
            found.push(path);
        }
    }
}

#[test]
fn every_file_is_read_without_an_error() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut found = Vec::new();
    files(repo, &mut found);
    assert!(found.iter().any(|path| path.ends_with("fixtures/edges.ccss")));
    if let Some(corpus) = std::env::var_os("CCSS_CORPUS") {
        std::env::split_paths(&corpus).for_each(|dir| files(&dir, &mut found));
    }
    let mut wrong = Vec::new();
    for path in &found {
        let src = std::fs::read_to_string(path).unwrap();
        let tree = parse(&src);
        if let Some(node) = nodes(&tree).into_iter().find(|n| n.is_error() || n.is_missing()) {
            let at = node.start_position();
            let line = src.lines().nth(at.row).unwrap_or_default();
            wrong.push(format!("{}:{}: {line}", path.display(), at.row + 1));
        }
    }
    assert!(wrong.is_empty(), "{} of {} files:\n{}", wrong.len(), found.len(), wrong.join("\n"));
}

/// Neovim refuses the whole file for one node the grammar doesn't have.
#[test]
fn the_highlight_query_names_only_nodes_of_the_grammar() {
    let query = include_str!("../queries/highlights.scm");
    if let Err(e) = Query::new(&tree_sitter_ccss::LANGUAGE.into(), query) {
        panic!("queries/highlights.scm: {e}");
    }
}

#[test]
fn a_double_slash_in_brackets_or_a_string_is_text() {
    let src = r#".a {
  background: url(//h/a.png) no-repeat; // one
  grid-template-columns: [a//b] 1fr;
  content: "// x" '/* y */';
}
a[href^=//h] { color: red; } // two"#;
    assert_eq!(texts(src, "comment"), ["// one", "// two"]);
    assert_eq!(texts(src, "url_value"), ["//h/a.png"]);
    assert_eq!(texts(src, "string_value"), [r#""// x""#, "'/* y */'"]);
}

#[test]
fn a_hash_is_a_color_only_if_all_of_it_is() {
    let src = "@a[b] { --x: #fff; --y: #facade-x; --z: #12345678 #main; }";
    assert_eq!(texts(src, "color_value"), ["#fff", "#12345678"]);
    assert_eq!(texts(src, "plain_value"), ["#facade-x", "#main"]);
}

#[test]
fn a_name_and_a_colon_are_a_declaration_or_a_selector_by_what_ends_them() {
    let src = ".a { b:hover, c:focus { color:red; } color:hover; d:is(e) }";
    assert_eq!(texts(src, "selector"), ["b:hover", "c:focus"]);
    assert_eq!(texts(src, "css_property_key"), ["color", "color", "d"]);
}

/// Valid CSS that lang-ccss's grammar, from @lezer/css, has no rule for.
#[test]
fn less_common_css_is_read() {
    texts(".a { color: red; }\nli:nth-child(2n + 1 of .odd, :hover) { gap: 0; }", "selector");
    texts("@font-face { unicode-range: U+4??, u+0-7F; }", "at_rule");
    let src = "@a[b] { --x: if(media(print): black; else: white); --y: if; }";
    assert_eq!(texts(src, "function_name"), ["if", "media"]);
}

#[test]
fn an_at_rules_name_with_a_bracket_after_it_is_a_themes_axis() {
    let src = "@layers[dark] { --a: 1; } @constants[size] { --b: 2; } @page x { margin: 0; }";
    assert_eq!(texts(src, "theme_axis"), ["@layers", "size"]);
    assert_eq!(texts(src, "at_keyword"), ["@page"]);
}

/// A name or a value half typed leaves the last declaration as it is.
#[test]
fn a_half_typed_line_keeps_the_ones_after_it() {
    for (src, key) in [
        ("@a[b] {\n  --x: 1;\n  --\n  --y: 2;\n  --z: 3;\n}", "css_variable_key"),
        (".a {\n  color: red;\n  gap: var(--\n  margin: 0;\n  gap: 1px;\n}", "css_property_key"),
    ] {
        let tree = parse(src);
        assert!(tree.root_node().has_error(), "{src:?}");
        let last = nodes(&tree)
            .into_iter()
            .filter(|node| node.kind() == key)
            .max_by_key(|node| node.start_byte())
            .unwrap();
        assert_eq!(last.start_position().row, 4, "{src:?}: {}", tree.root_node());
    }
}
