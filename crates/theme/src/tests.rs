use super::*;

const SHEET: &str = "/* palettes */\n@palette[dark] {\n  /* base */\n  --a: rgb(1, 2, 3);\n  --b: var(--a); /* same */\n}\n\n@constants[palette] {\n  --c: 4px;\n}\n@keyframes spin { from { x: 1; } }\n.x { color: red; }\n@effects[soft] { --blur: 18px }\n";

#[test]
fn reads_variants_constants_and_passes_over_the_rest() {
    let sheet = Sheet::parse(SHEET).unwrap();
    assert_eq!(sheet.blocks.len(), 3);
    assert_eq!(sheet.get("palette", "dark", "--a"), Some("rgb(1, 2, 3)"));
    assert_eq!(sheet.get("palette", "dark", "--b"), Some("var(--a)"));
    assert_eq!(sheet.block("palette", None).unwrap().decls[0].value, "4px");
    assert_eq!(sheet.get("effects", "soft", "--blur"), Some("18px"));
    assert_eq!(sheet.variants("palette"), ["dark"]);
    let multi = Sheet::parse("@motion[x] {\n  --t: a 1ms,\n    b 2ms;\n}\n").unwrap();
    assert_eq!(multi.get("motion", "x", "--t"), Some("a 1ms,\n    b 2ms"));
    assert!(Sheet::parse("@palette[dark] { color: red; }").is_err());
    assert!(Sheet::parse("@palette[dark] { --a: 1;").is_err());
    assert!(Sheet::parse("/* open").is_err());
}

#[test]
fn edits_keep_what_is_around_them() {
    let mut sheet = Sheet::parse(SHEET).unwrap();
    sheet.set("palette", "dark", "--a", "#fff");
    assert!(
        sheet
            .text()
            .contains("  --a: #fff;\n  --b: var(--a); /* same */\n")
    );
    sheet.set("palette", "dark", "--d", "1px");
    assert!(
        sheet
            .text()
            .contains("  --b: var(--a); /* same */\n  --d: 1px;\n}\n")
    );
    // A block closed on the same line as its last property.
    sheet.set("effects", "soft", "--edge", "0.4");
    assert_eq!(sheet.get("effects", "soft", "--edge"), Some("0.4"));
    assert_eq!(sheet.get("effects", "soft", "--blur"), Some("18px"));
    // A new block, at the end.
    sheet.set("palette", "light", "--a", "black");
    assert!(
        sheet
            .text()
            .ends_with("\n@palette[light] {\n  --a: black;\n}\n")
    );
    assert!(
        sheet
            .text()
            .starts_with("/* palettes */\n@palette[dark] {\n  /* base */\n")
    );
    assert!(sheet.remove("palette", "light"));
    assert!(!sheet.remove("palette", "light"));
    assert_eq!(sheet.get("palette", "light", "--a"), None);
    let mut empty = Sheet::default();
    empty.set("effects", "soft", "--blur", "20px");
    assert_eq!(empty.text(), "@effects[soft] {\n  --blur: 20px;\n}\n");
}

#[test]
fn a_property_taken_out_takes_its_line() {
    let mut sheet = Sheet::parse(
        "@palette[a] {\n  --tint: rgba(0, 0, 0, 0.95);\n  --pattern: dots; /* mine */\n}\n@effects[x] { --tint: 1; --b: 2 }\n",
    )
    .unwrap();
    assert!(sheet.unset("palette", "a", "--tint"));
    assert_eq!(
        sheet.text(),
        "@palette[a] {\n  --pattern: dots; /* mine */\n}\n@effects[x] { --tint: 1; --b: 2 }\n"
    );
    assert!(!sheet.unset("palette", "a", "--tint"));
    assert!(sheet.unset("effects", "x", "--tint"));
    assert_eq!(sheet.get("effects", "x", "--b"), Some("2"));
    assert_eq!(sheet.get("effects", "x", "--tint"), None);
    assert!(!sheet.unset("palette", "none", "--tint"));
}

#[test]
fn renames_keep_values_and_what_is_around_them() {
    let mut sheet = Sheet::parse(
        "@palette[a] {\n  --old: red; /* mine */\n  --b: var(--old);\n}\n@palette[b] { --old: blue }\n",
    )
    .unwrap();
    assert_eq!(sheet.rename("--old", "--new"), 2);
    assert_eq!(
        sheet.text(),
        "@palette[a] {\n  --new: red; /* mine */\n  --b: var(--old);\n}\n@palette[b] { --new: blue }\n"
    );
    assert_eq!(sheet.get("palette", "b", "--new"), Some("blue"));
    assert_eq!(sheet.rename("--old", "--new"), 0);
}

// ── Values ──────────────────────────────────────────────────────────────────────────────────

/// A sheet of one property with `value`, as written.
fn one(value: &str) -> String {
    format!("@palette[a] {{\n  --x: {value};\n}}\n")
}

#[test]
fn values_are_kept_exactly_as_written() {
    for value in [
        "color-mix(in oklab, var(--foreground) 72%, transparent)",
        "oklch(from var(--accent) max(l, 0.62) c h)",
        "oklch(from var(--accent-solid) clamp(0, (0.58 - l) * 1000, 1) 0 0)",
        "var(--x, fallback)",
        "var(--x, color-mix(in oklab, var(--y, red) 50%, blue))",
        "url(\"/a/b c.png\")",
        "url('/a;b}c.png')",
        "url(data:image/png;base64,iVBOR==)",
        "url(//host/a.png)",
        "\"a \\\" quote; and a } brace\"",
        "a 1ms,\n  b 2ms",
        "top-left top-right bottom-right bottom-left",
        "[a] {b; c}",
        "red !important",
        "a /* inside */ b",
        "1e3",
        "→ ünïcödé",
    ] {
        let text = one(value);
        let sheet = Sheet::parse(&text).unwrap_or_else(|e| panic!("{value:?}: {e}"));
        assert_eq!(sheet.get("palette", "a", "--x"), Some(value), "{value:?}");
        assert_eq!(sheet.text(), text);
        let decl = &sheet.blocks[0].decls[0];
        assert_eq!(&text[decl.value_span()], value);
        assert_eq!(&text[decl.name_span()], "--x");
        assert_eq!(&text[decl.span()], format!("--x: {value};"));
    }
}

#[test]
fn a_value_is_trimmed_of_whitespace_and_comments_at_its_ends() {
    let sheet = Sheet::parse(
        "@a[b] {\n  --x:   /* lead */ red /* trail */  ;\n  --y:\n    1px\n    2px\n  ;\n  --z: ;\n  --w: blue /* why */\n}\n",
    )
    .unwrap();
    assert_eq!(sheet.get("a", "b", "--x"), Some("red"));
    assert_eq!(sheet.get("a", "b", "--y"), Some("1px\n    2px"));
    assert_eq!(sheet.get("a", "b", "--z"), Some(""));
    assert_eq!(sheet.get("a", "b", "--w"), Some("blue"));
}

#[test]
fn line_comments_are_comments_outside_brackets_only() {
    let sheet = Sheet::parse(
        "// a sheet\n@a[b] {\n  // don't: an apostrophe in a comment\n  --x: url(//host/x.png); // x\n  --y: 1;\n}\n",
    )
    .unwrap();
    assert_eq!(sheet.get("a", "b", "--x"), Some("url(//host/x.png)"));
    assert_eq!(sheet.get("a", "b", "--y"), Some("1"));
}

// ── What's around blocks ────────────────────────────────────────────────────────────────────

#[test]
fn passes_over_other_rules_and_a_component_file() {
    let text = "@import './tokens.ccss'\n@import \"b.ccss\";\n@charset \"utf-8\";\n\
                @constants { --bare: 1; }\n@media (min-width: 1px) { .a { b: c } }\n\
                @keyframes k { 0% { opacity: 0 } }\na[href=\"{\"] { color: red }\n\
                .button {\n  color: red;\n  &:hover { color: blue; }\n  @inject { color; }\n}\n\
                @palette[dark] { --button-color: red; }\n@constants[spacing] { --gap: 4px; }\n";
    let sheet = Sheet::parse(text).unwrap();
    assert_eq!(sheet.blocks.len(), 2);
    assert_eq!(sheet.get("palette", "dark", "--button-color"), Some("red"));
    let constants = sheet.block("spacing", None).unwrap();
    assert_eq!(constants.keyword(), "constants");
    assert_eq!(
        sheet.block("palette", Some("dark")).unwrap().keyword(),
        "palette"
    );
    assert_eq!(
        Sheet::parse("\u{feff}@a[b] { --x: 1 }")
            .unwrap()
            .get("a", "b", "--x"),
        Some("1")
    );
}

#[test]
fn name_and_input_are_errors() {
    const WANTED: &str = "no `@name` or `@input` (they aren't part of ccss)";
    // Where each is written: at the top of a sheet, and in a rule's block (rules only).
    for (text, at) in [
        ("@name button\n.button { color: red }\n", 0),
        ("@palette[dark] { --a: 1 }\n@input text\n", 26),
    ] {
        let err = Sheet::parse(text).unwrap_err();
        assert_eq!((err.at, err.wanted), (at, WANTED), "{text:?}");
        let err = crate::rules(text).unwrap_err();
        assert_eq!((err.at, err.wanted), (at, WANTED), "{text:?}");
    }
    let err = crate::rules(".a {\n  @name b\n  color: red;\n}\n").unwrap_err();
    assert_eq!((err.at, err.wanted), (7, WANTED));
}

#[test]
fn use_is_an_error() {
    let text = "@import 'a.ccss';\n@use 'b.ccss'\n@palette[dark] { --a: 1 }\n";
    let err = Sheet::parse(text).unwrap_err();
    assert_eq!(
        (err.at, err.wanted),
        (18, "`@import` (`@use` isn't part of ccss)")
    );
    let err = crate::rules(text).unwrap_err();
    assert_eq!(
        (err.at, err.wanted),
        (18, "`@import` (`@use` isn't part of ccss)")
    );
}

#[test]
fn tokens_is_an_error() {
    const WANTED: &str = "`@constants` (`@tokens` isn't part of ccss)";
    // Bare, and an axis's, at the top of a sheet; and an axis's read where it is.
    for (text, at) in [
        ("@palette[dark] { --a: 1 }\n@tokens { --z: 1; }\n", 26),
        ("@tokens [spacing] { --gap: 4px; }\n", 0),
    ] {
        let err = Sheet::parse(text).unwrap_err();
        assert_eq!((err.at, err.wanted), (at, WANTED), "{text:?}");
        let err = crate::rules(text).unwrap_err();
        assert_eq!((err.at, err.wanted), (at, WANTED), "{text:?}");
    }
    let err = Block::parse_at("x @tokens[spacing] { }", 2).unwrap_err();
    assert_eq!((err.at, err.wanted), (2, WANTED));
    // An axis may begin with the word.
    let sheet = Sheet::parse("@tokens-scale[dense] { --a: 1 }\n").unwrap();
    assert_eq!(sheet.get("tokens-scale", "dense", "--a"), Some("1"));
}

#[test]
fn parse_at_reads_one_block_where_it_is() {
    let text = ".x { color: red }\n@palette[dark] { --a: 1; } trailing { }";
    let at = text.find('@').unwrap();
    let block = Block::parse_at(text, at).unwrap();
    assert_eq!(block.axis, "palette");
    assert_eq!(block.variant.as_deref(), Some("dark"));
    assert_eq!(&text[block.span()], "@palette[dark] { --a: 1; }");
    assert_eq!(&text[block.decls[0].span()], "--a: 1;");
    assert_eq!(
        Block::parse_at(text, 0),
        Err(SheetError {
            at: 0,
            wanted: "`@`"
        })
    );
    assert_eq!(
        Block::parse_at(text, text.len() + 5).unwrap_err().wanted,
        "`@`"
    );
}

// ── Errors ──────────────────────────────────────────────────────────────────────────────────

#[test]
fn errors_say_where_and_what_was_wanted() {
    let err = |text: &str| Sheet::parse(text).unwrap_err();
    assert_eq!(
        err("@a[b] { --x: 1; color: red; }"),
        SheetError {
            at: 16,
            wanted: "a custom property (`--name: value;`)"
        }
    );
    assert_eq!(
        err("@a[b] { --x 1; }"),
        SheetError {
            at: 12,
            wanted: "`:`"
        }
    );
    assert_eq!(
        err("@a[b] { --x: 1;"),
        SheetError {
            at: 6,
            wanted: "a `}` for this `{`"
        }
    );
    assert_eq!(
        err("@a[b] { --x: rgb(1, 2 }"),
        SheetError {
            at: 22,
            wanted: "`)`"
        }
    );
    assert_eq!(
        err("@a[b] { --x: rgb(1, 2"),
        SheetError {
            at: 16,
            wanted: "a `)` for this `(`"
        }
    );
    assert_eq!(
        err("@a[b] { --x: 1) }"),
        SheetError {
            at: 14,
            wanted: "an opening bracket before this closing one"
        }
    );
    assert_eq!(
        err("@a[b] { --x: \"open; }"),
        SheetError {
            at: 13,
            wanted: "the string's closing quote"
        }
    );
    assert_eq!(
        err("@a[b] { --x: 1 /* open }"),
        SheetError {
            at: 15,
            wanted: "the comment's end (`*/`)"
        }
    );
    assert_eq!(
        err("@a[] { }"),
        SheetError {
            at: 3,
            wanted: "a variant's name"
        }
    );
    assert_eq!(
        err("@constants[] { }"),
        SheetError {
            at: 11,
            wanted: "an axis's name"
        }
    );
    assert_eq!(
        err("@a[b { }"),
        SheetError {
            at: 5,
            wanted: "`]`"
        }
    );
    assert_eq!(
        err("@a[b] --x: 1;"),
        SheetError {
            at: 6,
            wanted: "`{`"
        }
    );
    assert_eq!(
        err("}"),
        SheetError {
            at: 0,
            wanted: "a rule (this `}` closes nothing)"
        }
    );
    assert_eq!(
        err("--x: 1;"),
        SheetError {
            at: 6,
            wanted: "`{`"
        }
    );
    assert_eq!(
        err(".x { color: red"),
        SheetError {
            at: 3,
            wanted: "a `}` for this `{`"
        }
    );
    let e = err("/* ok */\n@a[b] {\n  --ü: 1;\n  x\n}");
    assert_eq!(e.wanted, "a custom property (`--name: value;`)");
    assert_eq!(e.line_col("/* ok */\n@a[b] {\n  --ü: 1;\n  x\n}"), (4, 3));
    assert_eq!(
        e.to_string(),
        format!(
            "a custom property (`--name: value;`) wanted at byte {}",
            e.at
        )
    );
}

/// A `//` comment can't be in a declaration, between its name and its end: one there is an error
/// at its `//`, in a theme block and in a rule, whether on the value's line or a later one, between
/// the name and its `:`, or straight after a `:` (a URL's). In brackets a `//` is the value's.
#[test]
fn a_line_comment_in_a_declaration_is_an_error_at_it() {
    const IN_VALUE: &str = "a `;` before a `//` comment, or a URL in `url(…)` or in quotes";
    const BEFORE_COLON: &str = "`:` (a `//` comment goes after the declaration's `;`)";
    for (text, at, wanted) in [
        ("@a[b] { --x: red // c\n}", 17, IN_VALUE),
        ("@a[b] {\n  --x: red\n  // c\n}", 21, IN_VALUE),
        ("@a[b] { --x: https://h/x; }", 19, IN_VALUE),
        ("@a[b] { --x // c\n: red; }", 12, BEFORE_COLON),
    ] {
        assert_eq!(
            Sheet::parse(text).unwrap_err(),
            SheetError { at, wanted },
            "{text:?}"
        );
    }
    for (text, at, wanted) in [
        (".a { color: red // c\n}", 16, IN_VALUE),
        (".a { color // c\n: red; }", 11, BEFORE_COLON),
    ] {
        assert_eq!(
            crate::rules(text).unwrap_err(),
            SheetError { at, wanted },
            "{text:?}"
        );
    }
    let err = Sheet::parse("@a[b] { --x: url(//h/a.png) // c\n;\n}").unwrap_err();
    assert_eq!(err.at, 28);
    let sheet = Sheet::parse("@a[b] { --x: url(//h/a.png); // c\n}").unwrap();
    assert_eq!(sheet.get("a", "b", "--x"), Some("url(//h/a.png)"));
}

// ── set ─────────────────────────────────────────────────────────────────────────────────────

#[test]
fn set_in_place_changes_only_the_value() {
    let mut sheet = Sheet::parse("@a[b] {\n  --x:   red /* why */ ;   /* after */\n}\n").unwrap();
    sheet.set(
        "a",
        "b",
        "--x",
        "color-mix(in oklab, var(--y) 50%, transparent)",
    );
    assert_eq!(
        sheet.text(),
        "@a[b] {\n  --x:   color-mix(in oklab, var(--y) 50%, transparent) /* why */ ;   /* after */\n}\n"
    );
    // An empty value gets one where it would go.
    let mut sheet = Sheet::parse("@a[b] { --x: ; }").unwrap();
    sheet.set("a", "b", "--x", "1");
    assert_eq!(sheet.text(), "@a[b] { --x: 1; }");
}

#[test]
fn set_appends_in_the_blocks_own_style() {
    let set = |text: &str| {
        let mut sheet = Sheet::parse(text).unwrap();
        sheet.set("a", "b", "--new", "1");
        sheet.text().to_string()
    };
    // Its `}` on a line of its own: a line before it, indented as the last.
    assert_eq!(
        set("@a[b] {\n    --x: 0;\n}\n"),
        "@a[b] {\n    --x: 0;\n    --new: 1;\n}\n"
    );
    assert_eq!(
        set("@a[b] {\n\t--x: 0\n}\n"),
        "@a[b] {\n\t--x: 0;\n\t--new: 1;\n}\n"
    );
    // Closed on its last property's line (which lacks its `;`): kept so.
    assert_eq!(
        set("@a[b] {\n  --x: 0;\n  --y: 1 }\n"),
        "@a[b] {\n  --x: 0;\n  --y: 1;\n  --new: 1; }\n"
    );
    assert_eq!(
        set("@a[b] {\n  --y: 1; /* c */ }\n"),
        "@a[b] {\n  --y: 1; /* c */\n  --new: 1; }\n"
    );
    // A multi-line value, and a comment after the last property, at the block's end.
    assert_eq!(
        set("@a[b] {\n  --t: a 1ms,\n      b 2ms;\n  /* more */\n}\n"),
        "@a[b] {\n  --t: a 1ms,\n      b 2ms;\n  /* more */\n  --new: 1;\n}\n"
    );
    // All on one line: on that line.
    assert_eq!(set("@a[b] { --x: 0 }"), "@a[b] { --x: 0; --new: 1; }");
    assert_eq!(set("@a[b] {--x: 0}"), "@a[b] {--x: 0; --new: 1; }");
    // Empty.
    assert_eq!(set("@a[b] {}"), "@a[b] { --new: 1; }");
    assert_eq!(set("@a[b] { }"), "@a[b] { --new: 1; }");
    assert_eq!(set("@a[b] {\n}\n"), "@a[b] {\n  --new: 1;\n}\n");
    assert_eq!(
        set("@a[b] {\n    /* to fill */\n}\n"),
        "@a[b] {\n    /* to fill */\n    --new: 1;\n}\n"
    );
    // Windows line breaks stay so.
    assert_eq!(
        set("@a[b] {\r\n  --x: 0;\r\n}\r\n"),
        "@a[b] {\r\n  --x: 0;\r\n  --new: 1;\r\n}\r\n"
    );
}

#[test]
fn set_adds_a_block_after_a_blank_line_indented_as_the_sheets() {
    let add = |text: &str| {
        let mut sheet = Sheet::parse(text).unwrap();
        sheet.set("a", "new", "--x", "1");
        sheet.text().to_string()
    };
    assert_eq!(
        add("@a[b] {\n  --x: 0;\n}"),
        "@a[b] {\n  --x: 0;\n}\n\n@a[new] {\n  --x: 1;\n}\n"
    );
    assert_eq!(
        add("@a[b] {\n  --x: 0;\n}\n\n"),
        "@a[b] {\n  --x: 0;\n}\n\n@a[new] {\n  --x: 1;\n}\n"
    );
    assert_eq!(
        add("@a[b] {\n\t--x: 0;\n}\n"),
        "@a[b] {\n\t--x: 0;\n}\n\n@a[new] {\n\t--x: 1;\n}\n"
    );
    assert_eq!(add("/* mine */"), "/* mine */\n\n@a[new] {\n  --x: 1;\n}\n");
}

#[test]
fn try_set_refuses_what_is_not_one_value_and_leaves_the_sheet() {
    let text = "@a[b] {\n  --x: 0;\n}\n";
    let mut sheet = Sheet::parse(text).unwrap();
    let refused = [
        (
            "a",
            "b",
            "--x",
            "red; --y: 1",
            SheetError {
                at: 3,
                wanted: "a value without a `;` or `}` outside brackets and strings",
            },
        ),
        (
            "a",
            "b",
            "--x",
            "red }",
            SheetError {
                at: 4,
                wanted: "a value without a `;` or `}` outside brackets and strings",
            },
        ),
        (
            "a",
            "b",
            "--x",
            "rgb(1, 2",
            SheetError {
                at: 3,
                wanted: "a `)` for this `(`",
            },
        ),
        (
            "a",
            "b",
            "--x",
            "\"open",
            SheetError {
                at: 0,
                wanted: "the string's closing quote",
            },
        ),
        (
            "a",
            "b",
            "--x",
            "red // why",
            SheetError {
                at: 4,
                wanted: "a `;` before a `//` comment, or a URL in `url(…)` or in quotes",
            },
        ),
        (
            "a",
            "b",
            "--x",
            "red\\",
            SheetError {
                at: 3,
                wanted: "a character after `\\`",
            },
        ),
        (
            "a",
            "b",
            "--x",
            "red /* open",
            SheetError {
                at: 4,
                wanted: "the comment's end (`*/`)",
            },
        ),
        (
            "a",
            "b",
            "x",
            "1",
            SheetError {
                at: 0,
                wanted: "a custom property's name (`--name`)",
            },
        ),
        (
            "a",
            "b",
            "--x y",
            "1",
            SheetError {
                at: 3,
                wanted: "a custom property's name (`--name`)",
            },
        ),
        (
            "a",
            "my palette",
            "--x",
            "1",
            SheetError {
                at: 2,
                wanted: "a variant's name",
            },
        ),
        (
            "2a",
            "b",
            "--x",
            "1",
            SheetError {
                at: 0,
                wanted: "an axis's name",
            },
        ),
        (
            "constants",
            "b",
            "--x",
            "1",
            SheetError {
                at: 0,
                wanted: "an axis's name (`constants` and `tokens` aren't)",
            },
        ),
    ];
    for (axis, variant, name, value, err) in refused {
        assert_eq!(
            sheet.try_set(axis, variant, name, value),
            Err(err),
            "{axis} {variant} {name} {value:?}"
        );
        assert_eq!(sheet.text(), text);
    }
    // Brackets and strings may hold what would end a value, and a `/* */` comment may be inside
    // one.
    sheet
        .try_set("a", "b", "--x", "url(\"a;b}\") /* c */\n  , d")
        .unwrap();
    assert_eq!(
        sheet.get("a", "b", "--x"),
        Some("url(\"a;b}\") /* c */\n  , d")
    );
    // Whitespace around a value isn't kept.
    sheet.try_set("a", "b", "--x", "  1  ").unwrap();
    assert_eq!(sheet.text(), "@a[b] {\n  --x: 1;\n}\n");
}

#[test]
#[should_panic(expected = "a custom property's name")]
fn set_panics_on_what_try_set_refuses() {
    Sheet::default().set("a", "b", "x", "1");
}

// ── unset, remove, rename ───────────────────────────────────────────────────────────────────

#[test]
fn unset_keeps_what_shares_the_line() {
    let unset = |text: &str, name: &str| {
        let mut sheet = Sheet::parse(text).unwrap();
        assert!(sheet.unset("a", "b", name));
        sheet.text().to_string()
    };
    assert_eq!(
        unset("@a[b] {\n  --x: 1;  /* about x */\n  --y: 2;\n}\n", "--x"),
        "@a[b] {\n  /* about x */\n  --y: 2;\n}\n"
    );
    assert_eq!(
        unset("@a[b] {\n  --x: 1; --y: 2;\n}\n", "--y"),
        "@a[b] {\n  --x: 1;\n}\n"
    );
    assert_eq!(
        unset("@a[b] { --x: 1; --y: 2 }", "--y"),
        "@a[b] { --x: 1; }"
    );
    assert_eq!(unset("@a[b] { --x: 1; --y: 2 }", "--x"), "@a[b] { --y: 2 }");
    assert_eq!(
        unset("@a[b] {\n  --t: a,\n    b;\n  --y: 2;\n}\n", "--t"),
        "@a[b] {\n  --y: 2;\n}\n"
    );
    assert_eq!(
        unset("@a[b] {\r\n  --x: 1;\r\n  --y: 2;\r\n}\r\n", "--x"),
        "@a[b] {\r\n  --y: 2;\r\n}\r\n"
    );
    // Every declaration of it.
    assert_eq!(
        unset("@a[b] { --x: 1; --x: 2; --y: 3 }", "--x"),
        "@a[b] { --y: 3 }"
    );
}

#[test]
fn remove_takes_the_block_and_its_newline() {
    let mut sheet = Sheet::parse("/* a */\n@a[b] {\n  --x: 1;\n}\n@a[c] { --x: 2 }\n").unwrap();
    assert!(sheet.remove("a", "b"));
    assert_eq!(sheet.text(), "/* a */\n@a[c] { --x: 2 }\n");
    assert!(sheet.remove("a", "c"));
    assert_eq!(sheet.text(), "/* a */\n");
    // Sharing its line: its line stays.
    let mut sheet = Sheet::parse("/* a */ @a[b] { --x: 1 } /* b */\n").unwrap();
    assert!(sheet.remove("a", "b"));
    assert_eq!(sheet.text(), "/* a */ /* b */\n");
    // The constants aren't a variant's.
    let mut sheet = Sheet::parse("@constants[a] { --x: 1 }\n").unwrap();
    assert!(!sheet.remove("a", "constants"));
}

#[test]
fn try_rename_refuses_a_name_that_is_not_one() {
    let mut sheet = Sheet::parse("@a[b] { --x: 1 }").unwrap();
    assert_eq!(
        sheet.try_rename("--x", "y"),
        Err(SheetError {
            at: 0,
            wanted: "a custom property's name (`--name`)"
        })
    );
    assert_eq!(sheet.try_rename("--x", "--y"), Ok(1));
    assert_eq!(sheet.text(), "@a[b] { --y: 1 }");
    // Constants too.
    let mut sheet = Sheet::parse("@constants[a] { --x: 1 }").unwrap();
    assert_eq!(sheet.rename("--x", "--y"), 1);
    assert_eq!(sheet.block("a", None).unwrap().decls[0].name, "--y");
}

// ── A variant written twice ─────────────────────────────────────────────────────────────────

#[test]
fn a_variant_in_two_blocks_reads_as_css_would() {
    let text = "@a[b] {\n  --x: 1;\n  --y: 1;\n}\n@a[c] { --x: 9 }\n@a[b] {\n  --x: 2;\n}\n";
    let mut sheet = Sheet::parse(text).unwrap();
    assert_eq!(sheet.variants("a"), ["b", "c"]);
    assert_eq!(sheet.get("a", "b", "--x"), Some("2"));
    assert_eq!(sheet.get("a", "b", "--y"), Some("1"));
    assert_eq!(sheet.block("a", Some("b")).unwrap().decls.len(), 2);
    // set: the declaration that holds; a new one, in the last block (so it holds).
    sheet.set("a", "b", "--x", "3");
    sheet.set("a", "b", "--z", "4");
    assert_eq!(
        sheet.text(),
        "@a[b] {\n  --x: 1;\n  --y: 1;\n}\n@a[c] { --x: 9 }\n@a[b] {\n  --x: 3;\n  --z: 4;\n}\n"
    );
    assert!(sheet.unset("a", "b", "--x"));
    assert_eq!(sheet.get("a", "b", "--x"), None);
    assert!(sheet.remove("a", "b"));
    assert_eq!(sheet.text(), "@a[c] { --x: 9 }\n");
}
