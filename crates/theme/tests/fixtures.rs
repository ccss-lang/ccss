//! An application's theme sheets, and a user's: each reads, and an edit of any one property changes
//! that and nothing else.

use ccss_theme::{Block, Sheet};

const FIXTURES: [(&str, &str); 5] = [
    ("palette", include_str!("fixtures/palette.ccss")),
    ("mode", include_str!("fixtures/mode.ccss")),
    ("effects", include_str!("fixtures/effects.ccss")),
    ("corners", include_str!("fixtures/corners.ccss")),
    ("spacing", include_str!("fixtures/spacing.ccss")),
];

/// Every declaration, as (axis, variant, name, value): what a sheet means, less how it's written.
fn meaning(sheet: &Sheet) -> Vec<(String, Option<String>, String, String)> {
    sheet
        .blocks
        .iter()
        .flat_map(|b| {
            b.decls.iter().map(|d| {
                (
                    b.axis.clone(),
                    b.variant.clone(),
                    d.name.clone(),
                    d.value.clone(),
                )
            })
        })
        .collect()
}

/// Each declaration that holds (the last of its name in its block), with its block.
fn holding(sheet: &Sheet) -> Vec<(&Block, &ccss_theme::Decl)> {
    sheet
        .blocks
        .iter()
        .flat_map(|b| {
            b.decls
                .iter()
                .enumerate()
                .filter(|(i, d)| !b.decls[i + 1..].iter().any(|e| e.name == d.name))
                .map(move |(_, d)| (b, d))
        })
        .collect()
}

#[test]
fn each_reads_and_reprints_byte_for_byte() {
    let mut blocks = 0;
    for (name, text) in FIXTURES {
        let sheet = Sheet::parse(text).unwrap_or_else(|e| {
            let (line, col) = e.line_col(text);
            panic!("{name}.ccss:{line}:{col}: {e}")
        });
        assert_eq!(sheet.text(), text, "{name}");
        assert!(!sheet.blocks.is_empty(), "{name}");
        for block in &sheet.blocks {
            assert_eq!(block.axis, name, "{name}: every block is the file's axis");
            for decl in &block.decls {
                assert_eq!(text[decl.value_span()], decl.value, "{name} {}", decl.name);
                assert_eq!(text[decl.name_span()], decl.name);
            }
            // Setting each property to what it is changes nothing.
            let mut same = sheet.clone();
            for decl in &block.decls {
                same.set(
                    &block.axis,
                    block.variant.as_deref().unwrap(),
                    &decl.name,
                    &decl.value,
                );
            }
            assert_eq!(same.text(), text, "{name}: a no-op set changed the text");
        }
        blocks += sheet.blocks.len();
    }
    assert!(blocks >= 10);
    let mode = Sheet::parse(FIXTURES[1].1).unwrap();
    assert_eq!(mode.variants("mode"), ["dark", "light"]);
    assert_eq!(
        mode.get("mode", "dark", "--accent-contrast"),
        Some("oklch(from var(--accent-solid) clamp(0, (0.58 - l) * 1000, 1) 0 0)")
    );
    assert_eq!(mode.get("mode", "dark", "--accent"), Some("var(--blue)"));
    assert_eq!(
        mode.get("mode", "dark", "--text-muted"),
        Some("color-mix(in oklab, var(--foreground) 72%, transparent)")
    );
}

#[test]
fn set_in_place_changes_only_that_value() {
    for (name, text) in FIXTURES {
        let sheet = Sheet::parse(text).unwrap();
        for (block, decl) in holding(&sheet) {
            let variant = block.variant.as_deref().unwrap();
            let mut edited = sheet.clone();
            edited.set(
                &block.axis,
                variant,
                &decl.name,
                "color-mix(in oklab, var(--x) 5%, red)",
            );
            let span = decl.value_span();
            let expected = format!(
                "{}color-mix(in oklab, var(--x) 5%, red){}",
                &text[..span.start],
                &text[span.end..]
            );
            assert_eq!(edited.text(), expected, "{name} {variant} {}", decl.name);
        }
    }
}

#[test]
fn set_of_a_new_property_adds_one_line_at_the_blocks_end() {
    for (name, text) in FIXTURES {
        let sheet = Sheet::parse(text).unwrap();
        for block in &sheet.blocks {
            let variant = block.variant.as_deref().unwrap();
            let mut edited = sheet.clone();
            edited.set(&block.axis, variant, "--brand-new", "1px");
            // Before the `}`'s line, indented as the last property's.
            let close_line = text[..block.span().end].rfind('\n').unwrap() + 1;
            let expected = format!(
                "{}  --brand-new: 1px;\n{}",
                &text[..close_line],
                &text[close_line..]
            );
            assert_eq!(edited.text(), expected, "{name} {variant}");
            let mut meant = meaning(&sheet);
            let at = meant
                .iter()
                .rposition(|m| m.0 == block.axis && m.1 == block.variant)
                .unwrap();
            meant.insert(
                at + 1,
                (
                    block.axis.clone(),
                    block.variant.clone(),
                    "--brand-new".into(),
                    "1px".into(),
                ),
            );
            assert_eq!(meaning(&edited), meant);
        }
        // A new variant: a block of its own, after a blank line.
        let mut edited = sheet.clone();
        edited.set(name, "new", "--x", "1");
        assert_eq!(
            edited.text(),
            format!("{text}\n@{name}[new] {{\n  --x: 1;\n}}\n"),
            "{name}"
        );
    }
}

#[test]
fn unset_takes_out_only_that_property() {
    for (name, text) in FIXTURES {
        let sheet = Sheet::parse(text).unwrap();
        for (block, decl) in holding(&sheet) {
            let variant = block.variant.as_deref().unwrap();
            let mut edited = sheet.clone();
            assert!(edited.unset(&block.axis, variant, &decl.name));
            let new = edited.text();
            // The lines before and after its line are untouched…
            let span = decl.span();
            let line_start = text[..span.start].rfind('\n').unwrap() + 1;
            let line_end = span.end + text[span.end..].find('\n').unwrap() + 1;
            assert!(new.starts_with(&text[..line_start]), "{name} {}", decl.name);
            assert!(new.ends_with(&text[line_end..]), "{name} {}", decl.name);
            // …and its line is gone, or (a comment after it) is that comment, indented as it was.
            let left = &new[line_start..new.len() - (text.len() - line_end)];
            let after = text[span.end..line_end].trim();
            if after.is_empty() {
                assert_eq!(left, "", "{name} {}", decl.name);
            } else {
                assert_eq!(
                    left,
                    format!("{}{after}\n", &text[line_start..span.start]),
                    "{name} {}",
                    decl.name
                );
            }
            let mut meant = meaning(&sheet);
            meant.retain(|m| !(m.0 == block.axis && m.1 == block.variant && m.2 == decl.name));
            assert_eq!(meaning(&edited), meant);
        }
    }
}

#[test]
fn rename_changes_only_those_names() {
    for (name, text) in FIXTURES {
        let sheet = Sheet::parse(text).unwrap();
        for (_, decl) in holding(&sheet) {
            let mut edited = sheet.clone();
            let mut spans: Vec<_> = sheet
                .blocks
                .iter()
                .flat_map(|b| &b.decls)
                .filter(|d| d.name == decl.name)
                .map(|d| d.name_span())
                .collect();
            assert_eq!(edited.rename(&decl.name, "--renamed"), spans.len());
            spans.reverse();
            let mut expected = text.to_string();
            for span in spans {
                expected.replace_range(span, "--renamed");
            }
            assert_eq!(edited.text(), expected, "{name} {}", decl.name);
        }
    }
}

#[test]
fn remove_takes_out_only_that_block() {
    for (name, text) in FIXTURES {
        let sheet = Sheet::parse(text).unwrap();
        for block in &sheet.blocks {
            let variant = block.variant.as_deref().unwrap();
            let mut edited = sheet.clone();
            assert!(edited.remove(&block.axis, variant));
            let span = block.span();
            let expected = format!("{}{}", &text[..span.start], &text[span.end + 1..]);
            assert_eq!(edited.text(), expected, "{name} {variant}");
            assert!(edited.block(&block.axis, Some(variant)).is_none());
        }
    }
}

/// A sheet as a user might keep it: comments everywhere, spacing their own, blocks closed on
/// their last property's line, a block on one line, rules that aren't themes around them.
const USERS: &str = "\
/* adjustments */
// (ccss's comments too)

@palette[cobalt-dark]{
    --accent:#ff0000 ;   /* redder */
    --pattern :  url(\"/images/a b.png\");
    --background: color-mix(in oklab,
                            var(--foreground) 4%,
                            black) }

.not-a-theme { color: red }

@effects[soft] { --effect-blur: 30px; --effect-edge: 0.5 }
@keyframes pulse { from { opacity: 0 } to { opacity: 1 } }

@constants[palette] {
  --radius: 4px; }
@corners[default] {
\t--corner-radius: 16px;  // rounder
\t/* --corner-shadow: 0; */
}
";

#[test]
fn a_users_sheet() {
    let mut sheet = Sheet::parse(USERS).unwrap();
    assert_eq!(sheet.text(), USERS);
    assert_eq!(
        sheet.get("palette", "cobalt-dark", "--accent"),
        Some("#ff0000")
    );
    assert_eq!(
        sheet.get("palette", "cobalt-dark", "--pattern"),
        Some("url(\"/images/a b.png\")")
    );
    assert_eq!(
        sheet.get("palette", "cobalt-dark", "--background"),
        Some(
            "color-mix(in oklab,\n                            var(--foreground) 4%,\n                            black)"
        )
    );
    assert_eq!(sheet.get("effects", "soft", "--effect-edge"), Some("0.5"));
    assert_eq!(sheet.block("palette", None).unwrap().decls[0].value, "4px");
    assert_eq!(
        sheet.get("corners", "default", "--corner-radius"),
        Some("16px")
    );
    assert_eq!(sheet.get("corners", "default", "--corner-shadow"), None);

    // Each edit changes what it names, and the text is otherwise as it was.
    sheet.set(
        "palette",
        "cobalt-dark",
        "--accent",
        "oklch(from var(--purple) max(l, 0.62) c h)",
    );
    let mut expected = USERS.replace(
        "--accent:#ff0000 ;",
        "--accent:oklch(from var(--purple) max(l, 0.62) c h) ;",
    );
    assert_eq!(sheet.text(), expected);

    sheet.set("palette", "cobalt-dark", "--foreground", "#eee");
    expected = expected.replace(
        "                            black) }",
        "                            black);\n    --foreground: #eee; }",
    );
    assert_eq!(sheet.text(), expected);

    sheet.set("effects", "soft", "--effect-sheen", "0.1");
    expected = expected.replace(
        "--effect-edge: 0.5 }",
        "--effect-edge: 0.5; --effect-sheen: 0.1; }",
    );
    assert_eq!(sheet.text(), expected);

    sheet.set("corners", "default", "--corner-shadow", "0.2");
    expected = expected.replace(
        "\t/* --corner-shadow: 0; */\n}",
        "\t/* --corner-shadow: 0; */\n\t--corner-shadow: 0.2;\n}",
    );
    assert_eq!(sheet.text(), expected);

    assert!(sheet.unset("palette", "cobalt-dark", "--pattern"));
    expected = expected.replace("    --pattern :  url(\"/images/a b.png\");\n", "");
    assert_eq!(sheet.text(), expected);

    assert!(sheet.unset("corners", "default", "--corner-radius"));
    expected = expected.replace("\t--corner-radius: 16px;  // rounder\n", "\t// rounder\n");
    assert_eq!(sheet.text(), expected);

    assert_eq!(sheet.rename("--radius", "--corner"), 1);
    expected = expected.replace("  --radius: 4px; }", "  --corner: 4px; }");
    assert_eq!(sheet.text(), expected);

    assert!(sheet.remove("effects", "soft"));
    expected = expected.replace(
        "@effects[soft] { --effect-blur: 30px; --effect-edge: 0.5; --effect-sheen: 0.1; }\n",
        "",
    );
    assert_eq!(sheet.text(), expected);

    // A new block is indented as the last one is (here, with a tab).
    sheet.set("spacing", "default", "--row-gap", "6px");
    expected.push_str("\n@spacing[default] {\n\t--row-gap: 6px;\n}\n");
    assert_eq!(sheet.text(), expected);
    assert_eq!(sheet.variants("palette"), ["cobalt-dark"]);
}
