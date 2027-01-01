//! The queries Helix and Zed read this grammar with (editors/helix, editors/zed), run as they run
//! them.

use std::path::{Path, PathBuf};

use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator, Tree};

const HELIX: &str = "helix/queries/ccss";
const ZED: &str = "zed/languages/ccss";

fn editors() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("editors")
}

fn query(dir: &str, file: &str) -> Query {
    let src = std::fs::read_to_string(editors().join(dir).join(file)).unwrap();
    Query::new(&tree_sitter_ccss::LANGUAGE.into(), &src)
        .unwrap_or_else(|e| panic!("{dir}/{file}: {e}"))
}

fn parse(src: &str) -> Tree {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_ccss::LANGUAGE.into())
        .unwrap();
    let tree = parser.parse(src, None).unwrap();
    assert!(
        !tree.root_node().has_error(),
        "{src:?}: {}",
        tree.root_node()
    );
    tree
}

/// The text in pieces, each with its capture: of those around a character, the innermost node's, and
/// of a node's, the last. A piece with none has an empty name.
fn colors<'s>(query: &Query, src: &'s str) -> Vec<(&'s str, String)> {
    let tree = parse(src);
    let mut captures = Vec::new();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(query, tree.root_node(), src.as_bytes());
    while let Some(found) = matches.next() {
        for (i, capture) in found.captures().iter().enumerate() {
            let name = query.capture_names()[capture.index as usize];
            if !name.starts_with('_') {
                captures.push((capture.node.byte_range(), (found.pattern_index, i), name));
            }
        }
    }
    // The widest first, so that what's written last over a character is what it's coloured.
    captures.sort_by_key(|(range, order, _)| (std::cmp::Reverse(range.len()), *order));
    let mut of = vec![None; src.len()];
    for (i, (range, ..)) in captures.iter().enumerate() {
        of[range.clone()].fill(Some(i));
    }
    let mut pieces = Vec::new();
    let mut start = 0;
    for end in 1..=src.len() {
        if end == src.len() || of[end] != of[start] {
            let name = of[start].map(|i: usize| captures[i].2).unwrap_or_default();
            pieces.push((&src[start..end], name.to_string()));
            start = end;
        }
    }
    pieces
}

/// An editor refuses a whole file for one node the grammar doesn't have.
#[test]
fn every_query_names_only_nodes_of_the_grammar() {
    for dir in [HELIX, ZED] {
        for entry in std::fs::read_dir(editors().join(dir)).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            if name.ends_with(".scm") {
                query(dir, &name);
            }
        }
    }
}

#[test]
fn no_text_is_left_without_a_color() {
    let src = include_str!("../../packages/lang-ccss/test/fixtures/edges.ccss");
    for dir in [HELIX, ZED] {
        let mut plain = colors(&query(dir, "highlights.scm"), src);
        // The `//` of `[a//b]` is text, and has none in Neovim either.
        plain.retain(|(text, color)| color.is_empty() && !["", "//"].contains(&text.trim()));
        assert!(plain.is_empty(), "{dir}: {plain:?}");
    }
}

#[test]
fn a_name_has_the_color_the_editors_css_gives_it() {
    let src = r#"@import 'a.ccss';
@palette[dark] { --ink: #fff; }
.card {
  @compose { focus; }
  @inject { gap; }
  color: var(--ink) solid 2px;
  li:nth-child(odd):hover > &[data-x="y"] { margin: 0; }
  @variants { size { big { margin: 0; } } }
}"#;
    let (helix, zed) = (
        colors(&query(HELIX, "highlights.scm"), src),
        colors(&query(ZED, "highlights.scm"), src),
    );
    for (text, in_helix, in_zed) in [
        ("@import", "keyword", "keyword"),
        ("'a.ccss'", "string", "string"),
        ("@palette", "keyword", "keyword"),
        ("dark", "type.enum.variant", "variant"),
        ("--ink", "variable", "variable"),
        ("#fff", "string.special", "string.special"),
        ("card", "label", "selector.class"),
        ("focus", "label", "selector.class"),
        ("gap", "variable.other.member", "property"),
        ("color", "variable.other.member", "property"),
        ("var", "function", "function"),
        ("solid", "constant", "constant.builtin"),
        ("2", "constant.numeric.integer", "number"),
        ("px", "keyword", "type.unit"),
        ("li", "tag", "tag"),
        ("nth-child", "attribute", "selector.pseudo"),
        ("odd", "constant", "constant.builtin"),
        ("hover", "attribute", "selector.pseudo"),
        ("&", "tag", "tag"),
        ("data-x", "attribute", "attribute"),
        ("size", "type.enum", "enum"),
        ("big", "type.enum.variant", "variant"),
    ] {
        for (editor, colors, expected) in [("Helix", &helix, in_helix), ("Zed", &zed, in_zed)] {
            let found: Vec<_> = colors.iter().filter(|(piece, _)| *piece == text).collect();
            assert!(!found.is_empty(), "{text}");
            assert!(
                found.iter().all(|(_, color)| color == expected),
                "{editor}: {found:?}, not {expected}"
            );
        }
    }
}

/// Zed's outline: the names of each item, with what comes before them.
#[test]
fn zeds_outline_has_each_part_of_a_file() {
    let src = "@palette[dark] { --ink: #fff; } @constants { --a: 1; } @media (hover: hover) { a, b { gap: 0; } }
.card { &:hover { gap: 0; } @variants { size { big { gap: 0; } } @compound { size[big] { gap: 0; } } } }";
    let (query, tree) = (query(ZED, "outline.scm"), parse(src));
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(&query, tree.root_node(), src.as_bytes());
    let mut items = Vec::new();
    while let Some(found) = matches.next() {
        let item = query.capture_index_for_name("item").unwrap();
        let start = found
            .captures()
            .iter()
            .find(|c| c.index == item)
            .unwrap()
            .node
            .start_byte();
        let names = found
            .captures()
            .iter()
            .filter(|c| c.index != item)
            .map(|c| &src[c.node.byte_range()]);
        items.push((start, names.collect::<Vec<_>>().join(" ")));
    }
    items.sort();
    let items: Vec<_> = items.iter().map(|(_, name)| name.as_str()).collect();
    assert_eq!(
        items,
        [
            "@palette [ dark ]",
            "--ink",
            "@constants",
            "--a",
            "@media (hover: hover)",
            "a , b",
            ".card",
            "&:hover",
            "size",
            "big",
            "size[big]"
        ]
    );
}

/// The queries go with the grammar at the commit each editor fetches.
#[test]
fn both_editors_fetch_the_same_grammar() {
    let rev = |file: &str| {
        let src = std::fs::read_to_string(editors().join(file)).unwrap();
        let (_, rest) = src
            .split_once("rev = \"")
            .unwrap_or_else(|| panic!("{file}: no rev"));
        rest.split_once('"').unwrap().0.to_string()
    };
    assert_eq!(rev("helix/languages.toml"), rev("zed/extension.toml"));
}
