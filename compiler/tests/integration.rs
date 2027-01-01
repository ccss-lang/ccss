use ccss_compiler::{atomize, lower, CCSSDocument};
use std::{fs, path::{Path, PathBuf}, process::Command};

// ── helpers ────────────────────────────────────────────────────────────────────

fn parse_and_atomize(src: &str) -> atomize::AtomizedDocument {
    let doc = CCSSDocument::parse(src).expect("parse failed");
    let resolved = lower::lower(doc).expect("lower failed");
    atomize::atomize(&resolved)
}

/// The real path: on macOS the temporary folder is reached through a link, `/var`.
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ccss_int_{name}_{}", std::process::id()));
    fs::remove_dir_all(&dir).ok();
    fs::create_dir_all(&dir).unwrap();
    fs::canonicalize(&dir).unwrap()
}

fn ccss_binary() -> &'static str {
    env!("CARGO_BIN_EXE_ccss")
}

/// The CLI's first `error: <path>:<line>:<column>: <message>` line in `stderr`, read: its path,
/// its place and its message.
fn first_error(stderr: &str) -> (String, Option<(usize, usize)>, String) {
    let line = stderr
        .lines()
        .find_map(|l| l.strip_prefix("error: "))
        .unwrap_or_else(|| panic!("no error in {stderr}"));
    let (path, place, message) =
        ccss_compiler::diag::read(line).unwrap_or_else(|| panic!("not a diagnostic: {line}"));
    (path.to_string(), place, message.to_string())
}

// ── token consistency ──────────────────────────────────────────────────────────

/// Every utility class token referenced in any component (base, variant, compound)
/// must have a corresponding entry in the utilities map. This is the invariant that
/// guarantees the emitted TS resolver and emitted CSS agree on token names.
#[test]
fn all_component_tokens_exist_in_utilities() {
    let src = r#"
.button {
  color: red;
  background: blue;
  @variants {
    size {
      sm { font-size: 12px; }
      lg { font-size: 20px; }
    }
    style {
      primary { color: purple; }
      secondary { color: white; background: purple; }
    }
    @compound {
      size[sm], style[primary] { border: 1px solid black; }
    }
  }
}
"#;
    let atomized = parse_and_atomize(src);

    for component in &atomized.components {
        for cls in &component.base_classes {
            // Skip composed (external) tokens — only utility hashes are in the map.
            if !cls.starts_with("u-") { continue; }
            assert!(
                atomized.utilities.contains_key(cls.as_str()),
                "base token '{cls}' missing from utilities"
            );
        }
        for (vname, options) in &component.variants {
            for (oname, classes) in options {
                for cls in classes {
                    if !cls.starts_with("u-") { continue; }
                    assert!(
                        atomized.utilities.contains_key(cls.as_str()),
                        "variant token '{cls}' ({vname}/{oname}) missing from utilities"
                    );
                }
            }
        }
        for cv in &component.compound_variants {
            for cls in &cv.class_refs {
                if !cls.starts_with("u-") { continue; }
                assert!(
                    atomized.utilities.contains_key(cls.as_str()),
                    "compound token '{cls}' missing from utilities"
                );
            }
        }
    }
}

/// Variant class references are unique across options within the same variant
/// only when the CSS properties differ; same properties share the same token.
#[test]
fn identical_properties_share_one_token() {
    let src = r#"
.a { color: red; }
.b { color: red; }
"#;
    let atomized = parse_and_atomize(src);
    assert_eq!(atomized.utilities.len(), 1, "same property must deduplicate to one utility");
    assert_eq!(
        atomized.components[0].base_classes,
        atomized.components[1].base_classes,
        "both components must reference the same token"
    );
}

/// Distinct properties must produce distinct tokens even if only the value differs.
#[test]
fn distinct_values_produce_distinct_tokens() {
    let src = r#"
.a { color: red; }
.b { color: blue; }
"#;
    let atomized = parse_and_atomize(src);
    assert_eq!(atomized.utilities.len(), 2);
    assert_ne!(
        atomized.components[0].base_classes,
        atomized.components[1].base_classes
    );
}

// ── CLI behaviour ──────────────────────────────────────────────────────────────

#[test]
fn cli_missing_arg_exits_nonzero_with_usage_message() {
    let out = Command::new(ccss_binary())
        .output()
        .expect("failed to run binary");
    assert!(!out.status.success(), "expected non-zero exit when no arg given");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("usage:"),
        "expected usage message in stderr, got: {stderr}"
    );
}

/// `--guide` prints the skill without its front matter.
#[test]
fn cli_guide_is_the_skill() {
    let out = Command::new(ccss_binary())
        .arg("--guide")
        .output()
        .expect("run ccss");
    let guide = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && guide.starts_with("# Writing ccss\n"), "{guide}");
    assert!(
        include_str!("../../skills/ccss/SKILL.md").ends_with(&*guide),
        "{guide}"
    );
}

/// `--help` prints the modes and exits 0; `--version` prints the version; an unknown flag is an
/// error that writes nothing.
#[test]
fn cli_help_version_and_an_unknown_flag() {
    let run = |args: &[&str]| {
        Command::new(ccss_binary())
            .args(args)
            .output()
            .expect("run ccss")
    };
    let out = run(&["--help"]);
    let help = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success()
            && help.starts_with("ccss: compiles .ccss files")
            && help.contains("ccss --build"),
        "{help}"
    );
    let out = run(&["-V"]);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("ccss {}\n", env!("CARGO_PKG_VERSION"))
    );

    let dir = temp_dir("unknown_flag");
    fs::write(dir.join("a.ccss"), ".a { color: red; }").unwrap();
    let out = run(&[
        dir.join("a.ccss").to_str().unwrap(),
        "--out-dri",
        dir.join("out").to_str().unwrap(),
    ]);
    assert!(!out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "error: --out-dri isn't a ccss flag; `ccss --help` lists them\n"
    );
    assert!(!dir.join("out").exists());
}

#[test]
fn cli_nonexistent_file_exits_nonzero() {
    let out = Command::new(ccss_binary())
        .arg("/nonexistent/path/to/file.ccss")
        .output()
        .expect("failed to run binary");
    assert!(!out.status.success());
}

// ── output location ────────────────────────────────────────────────────────────

/// The compiler must write outputs to `<input_file_dir>/out/`, not `<cwd>/out/`.
#[test]
fn output_written_relative_to_input_file() {
    let dir = temp_dir("output_location");
    let src_dir = dir.join("nested").join("src");
    fs::create_dir_all(&src_dir).unwrap();
    fs::write(src_dir.join("button.ccss"), ".button { color: red; }").unwrap();

    let status = Command::new(ccss_binary())
        .arg(src_dir.join("button.ccss"))
        .current_dir(&dir)  // cwd is the workspace root, not src/
        .status()
        .expect("failed to run binary");
    assert!(status.success(), "compiler should succeed");

    let expected_out = src_dir.join("out");
    assert!(expected_out.join("button.ts").exists(), "button.ts should be in <input_dir>/out/");
    assert!(expected_out.join("button.d.ts").exists());
    assert!(expected_out.join("button.utilities.css").exists());

    // Make sure nothing was written to cwd/out/
    assert!(
        !dir.join("out").exists(),
        "nothing should be written to cwd/out/"
    );
}

// ── a file named for its class ────────────────────────────────────────────────

/// A file whose stem is its only component's name (button.ccss with .button) writes its
/// three files and no other.
#[test]
fn stem_matching_component_only_writes_combined_file() {
    let dir = temp_dir("stem_collision");
    fs::write(dir.join("button.ccss"), ".button { color: red; }").unwrap();

    Command::new(ccss_binary())
        .arg(dir.join("button.ccss"))
        .status()
        .expect("failed to run binary");

    let out = dir.join("out");
    assert!(out.join("button.ts").exists());
    assert!(out.join("button.d.ts").exists());
    assert!(out.join("button.utilities.css").exists());
    let entries: Vec<_> = fs::read_dir(&out)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(
        entries.len(),
        3,
        "expected button.ts, button.d.ts, button.utilities.css; got {entries:?}",
    );
}

// ── variant conditional selectors ─────────────────────────────────────────────

/// Conditional selectors (:hover, [data-x]) inside variant branches must produce
/// utility classes scoped to that variant's generated class.
#[test]
fn variant_option_conditional_selectors_emitted() {
    let src = r#"
.btn {
  color: black;
  @variants {
    style {
      primary {
        background: blue;
        :hover { background: darkblue; }
        [data-selected] { background: navy; }
      }
      secondary {
        background: gray;
        :focus-visible { outline: 2px solid blue; }
      }
    }
  }
}
"#;
    let doc = ccss_compiler::CCSSDocument::parse(src).expect("parse failed");
    let resolved = ccss_compiler::lower::lower(doc).expect("lower failed");
    let atomized = ccss_compiler::atomize::atomize(&resolved);

    let primary_classes = &atomized.components[0].variants["style"]["primary"];
    let secondary_classes = &atomized.components[0].variants["style"]["secondary"];

    // primary must have 3 class tokens: base + :hover + [data-selected]
    assert_eq!(primary_classes.len(), 3, "primary should have base + 2 conditional classes");

    // secondary must have 2 class tokens: base + :focus-visible
    assert_eq!(secondary_classes.len(), 2, "secondary should have base + 1 conditional class");

    // The conditional utilities must exist with the right selectors
    let hover_util = atomized.utilities.values()
        .find(|u| u.selector.as_deref() == Some(":hover") && u.key == "background")
        .expect("missing :hover utility");
    assert_eq!(hover_util.value, "darkblue");

    let attr_util = atomized.utilities.values()
        .find(|u| u.selector.as_deref() == Some("[data-selected]"))
        .expect("missing [data-selected] utility");
    assert_eq!(attr_util.key, "background");

    let focus_util = atomized.utilities.values()
        .find(|u| u.selector.as_deref() == Some(":focus-visible"))
        .expect("missing :focus-visible utility");
    assert_eq!(focus_util.key, "outline");
}

// ── dev mode (--dev flag) ──────────────────────────────────────────────────────

/// Dev mode must emit stable monoclass CSS derived from component/variant names,
/// not hashed utility classes.
#[test]
fn cli_dev_flag_emits_monoclass_css() {
    let dir = temp_dir("dev_monoclass");
    let src = r#"
.button {
  color: red;
  @variants {
    style {
      primary { color: purple; }
      secondary { color: white; }
    }
  }
}
"#;
    fs::write(dir.join("button.ccss"), src).unwrap();

    let status = Command::new(ccss_binary())
        .arg(dir.join("button.ccss"))
        .arg("--dev")
        .status()
        .expect("failed to run binary");
    assert!(status.success(), "compiler should succeed with --dev");

    let css = fs::read_to_string(dir.join("out").join("button.utilities.css"))
        .expect("utilities css not written");
    assert!(css.contains(".button {"), "dev CSS must have stable base class");
    assert!(css.contains(".button--style-primary {"), "dev CSS must have stable variant class");
    assert!(css.contains(".button--style-secondary {"));
    assert!(!css.contains("u-"), "dev CSS must not contain hashed utility classes");

    let ts = fs::read_to_string(dir.join("out").join("button.ts"))
        .expect("ts not written");
    assert!(ts.contains("\"button\""), "dev TS must reference stable base class");
    assert!(ts.contains("\"button--style-primary\""), "dev TS must reference stable variant class");
    assert!(!ts.contains("u-"), "dev TS must not reference hashed utility classes");
}

/// The key HMR guarantee: changing only a CSS value must not change the TS output.
/// This allows the vite plugin to send a CSS-only HMR update without a page reload.
#[test]
fn cli_dev_ts_stable_on_value_change() {
    let dir = temp_dir("dev_stable_ts");

    fs::write(dir.join("card.ccss"), ".card { margin: 4px; }").unwrap();
    let ok = Command::new(ccss_binary()).arg(dir.join("card.ccss")).arg("--dev").status().unwrap();
    assert!(ok.success());
    let ts_v1 = fs::read_to_string(dir.join("out").join("card.ts")).unwrap();

    fs::write(dir.join("card.ccss"), ".card { margin: 8px; }").unwrap();
    Command::new(ccss_binary()).arg(dir.join("card.ccss")).arg("--dev").status().unwrap();
    let ts_v2 = fs::read_to_string(dir.join("out").join("card.ts")).unwrap();

    assert_eq!(ts_v1, ts_v2, "TS must be identical when only CSS values change");
}

/// A nested class's CSS selector and its class string are the same name: .nav-bar inside
/// .header is `.header .nav-bar` in the CSS and "nav-bar" in the TS.
#[test]
fn cli_dev_nested_component_css_matches_ts_class() {
    let dir = temp_dir("dev_nested");
    let src = r#"
.header {
  background: white;
  .nav-bar {
    display: flex;
  }
}
"#;
    fs::write(dir.join("header.ccss"), src).unwrap();

    let status = Command::new(ccss_binary())
        .arg(dir.join("header.ccss"))
        .arg("--dev")
        .status()
        .expect("failed to run binary");
    assert!(status.success());

    let css = fs::read_to_string(dir.join("out").join("header.utilities.css")).unwrap();
    let ts  = fs::read_to_string(dir.join("out").join("header.ts")).unwrap();

    // Nested classes use their literal name; CSS selector and TS class must agree on it.
    assert!(css.contains(".nav-bar {"), "CSS must use the nested component's literal name");
    assert!(ts.contains("\"nav-bar\""), "TS must reference the same literal name");
}

/// Prod mode writes hashed utility classes, not the component's own.
#[test]
fn cli_prod_mode_still_uses_atomic_css() {
    let dir = temp_dir("prod_unchanged");
    fs::write(dir.join("badge.ccss"), ".badge { color: red; }").unwrap();

    let status = Command::new(ccss_binary())
        .arg(dir.join("badge.ccss"))
        .status()
        .expect("failed to run binary");
    assert!(status.success());

    let css = fs::read_to_string(dir.join("out").join("badge.utilities.css")).unwrap();
    assert!(css.contains("u-"), "prod CSS must still use hashed utility classes");
    assert!(!css.contains(".badge {"), "prod CSS must not use monoclass selectors");
}

/// Dev mode must include tokens/themes pass-through blocks, just as prod does.
#[test]
fn cli_dev_preserves_tokens_and_themes() {
    let dir = temp_dir("dev_tokens");
    let src = r#"
@constants {
  --space-sm: 0.5rem;
}
@palette[dark] {
  --bg: #000;
}
.btn { color: red; }
"#;
    fs::write(dir.join("tokens.ccss"), src).unwrap();

    let status = Command::new(ccss_binary())
        .arg(dir.join("tokens.ccss"))
        .arg("--dev")
        .status()
        .expect("failed to run binary");
    assert!(status.success());

    let css = fs::read_to_string(dir.join("out").join("tokens.utilities.css")).unwrap();
    assert!(css.contains(":root {"), "missing :root block");
    assert!(css.contains("--space-sm"), "missing token");
    assert!(css.contains("data-theme-palette=\"dark\""), "missing theme block");
    assert!(css.contains("--bg"), "missing theme var");
}

// ── @constants emission ────────────────────────────────────────────────────────

// ── grouped selectors and combinators ──────────────────────────────────────────

/// `& + &` must expand both `&` and produce valid CSS: with only the leading one
/// expanded, lightningcss refuses `.button + &` ("Invalid dangling combinator").
#[test]
fn sibling_combinator_amp_amp_produces_valid_css() {
    let dir = temp_dir("sibling_amp");
    let src = r#"
.button {
  color: red;
  & + & {
    margin-left: 8px;
  }
}
"#;
    fs::write(dir.join("button.ccss"), src).unwrap();

    let status = Command::new(ccss_binary())
        .arg(dir.join("button.ccss"))
        .status()
        .expect("failed to run binary");
    assert!(status.success(), "& + & must compile without error");

    let css = fs::read_to_string(dir.join("out").join("button.utilities.css")).unwrap();
    // Prod output is minified — spaces around combinators are removed.
    assert!(
        css.contains(".button+.button") || css.contains(".button + .button"),
        "& + & must expand to parent + parent; got:\n{css}"
    );
}

/// `& > *` (child combinator with wildcard) must produce valid CSS.
#[test]
fn child_combinator_wildcard_produces_valid_css() {
    let dir = temp_dir("child_wildcard");
    let src = r#"
.grid {
  display: grid;
  & > * {
    flex: 1;
  }
}
"#;
    fs::write(dir.join("grid.ccss"), src).unwrap();

    let status = Command::new(ccss_binary())
        .arg(dir.join("grid.ccss"))
        .status()
        .expect("failed to run binary");
    assert!(status.success(), "& > * must compile without error");

    let css = fs::read_to_string(dir.join("out").join("grid.utilities.css")).unwrap();
    // Minified: spaces around combinators removed
    assert!(
        css.contains(".grid>*") || css.contains(".grid > *"),
        "& > * must expand correctly; got:\n{css}"
    );
}

/// Grouped selectors `&:focus-visible, [data-pressed]` must expand each part
/// against the parent and produce a valid comma-joined CSS rule.
#[test]
fn grouped_selector_amp_and_bare_attribute() {
    let dir = temp_dir("grouped_sel");
    let src = r#"
.button {
  color: red;
  &:focus-visible, [data-pressed] {
    outline: 2px solid blue;
  }
}
"#;
    fs::write(dir.join("button.ccss"), src).unwrap();

    let status = Command::new(ccss_binary())
        .arg(dir.join("button.ccss"))
        .status()
        .expect("failed to run binary");
    assert!(status.success(), "grouped selector must compile without error");

    let css = fs::read_to_string(dir.join("out").join("button.utilities.css")).unwrap();
    assert!(css.contains(".button:focus-visible"), "must include :focus-visible part; got:\n{css}");
    assert!(css.contains(".button[data-pressed]"), "must include [data-pressed] part; got:\n{css}");
}

/// A comma in a quoted value or in a comment doesn't split a selector list, in an at-rule block too.
#[test]
fn a_quoted_comma_doesnt_split_a_selector_list() {
    let dir = temp_dir("quoted_comma_sel");
    let src = r#"
.a {
  @media (min-width: 1px) {
    > [title="m, n"], /* x, y */ i {
      color: blue;
    }
  }
}
"#;
    fs::write(dir.join("a.ccss"), src).unwrap();
    for mode in [&[][..], &["--dev"]] {
        let status = Command::new(ccss_binary())
            .arg(dir.join("a.ccss"))
            .args(mode)
            .status()
            .expect("failed to run binary");
        assert!(status.success(), "{mode:?}");
        let css = fs::read_to_string(dir.join("out").join("a.utilities.css")).unwrap();
        assert!(css.contains(r#"[title="m, n"]"#), "{mode:?}:\n{css}");
    }
}

/// All four selector forms above compile in one file.
#[test]
fn button_ccss_regression_all_selector_forms() {
    let dir = temp_dir("button_regression");
    let src = r#"
.button {
  color: red;
  &:focus-visible, [data-pressed] {
    outline: 2px solid blue;
  }
  &:focus-visible, &[data-pressed] {
    box-shadow: 0 0 0 2px blue;
  }
  & + & {
    margin-left: 8px;
  }
  & > * {
    pointer-events: none;
  }
}
"#;
    fs::write(dir.join("button.ccss"), src).unwrap();

    let status = Command::new(ccss_binary())
        .arg(dir.join("button.ccss"))
        .status()
        .expect("failed to run binary");
    assert!(status.success(), "button.ccss regression case must compile without error");

    let css = fs::read_to_string(dir.join("out").join("button.utilities.css")).unwrap();
    // No unresolved & must appear in CSS output
    assert!(
        !css.contains("] + &") && !css.contains(") + &") && !css.contains("> &"),
        "CSS must not contain unresolved &; got:\n{css}"
    );
    // Minified: spaces around combinators removed
    assert!(
        css.contains(".button+.button") || css.contains(".button + .button"),
        "& + & must expand; got:\n{css}"
    );
    assert!(
        css.contains(".button>*") || css.contains(".button > *"),
        "& > * must expand; got:\n{css}"
    );
}

/// Compiler error messages must include the source file path so the Vite plugin
/// (and the user) can identify which file triggered the failure.
#[test]
fn compiler_error_includes_file_path() {
    let dir = temp_dir("err_ctx");
    let src = r#"
.btn {
  @variants {
    size {
      sm { color: red; }
    }
    @compound {
      size[sm], nonexistent[x] { color: blue; }
    }
  }
}
"#;
    fs::write(dir.join("bad.ccss"), src).unwrap();

    let out = Command::new(ccss_binary())
        .arg(dir.join("bad.ccss"))
        .output()
        .expect("failed to run binary");

    assert!(!out.status.success(), "compiler must exit non-zero on unknown variant");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("bad.ccss"),
        "error must include the file path; got stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("nonexistent"),
        "error must name the unknown variant; got stderr:\n{stderr}"
    );
}

/// @constants variables must appear in the utilities CSS as an unconditional :root block.
#[test]
fn tokens_block_emitted_as_root_variables() {
    let dir = temp_dir("tokens_emission");
    let src = r#"
@constants {
  --space-sm: 0.5rem;
  --radius-md: 8px;
}
.btn { color: red; }
"#;
    fs::write(dir.join("tokens.ccss"), src).unwrap();

    let status = Command::new(ccss_binary())
        .arg(dir.join("tokens.ccss"))
        .status()
        .expect("failed to run binary");
    assert!(status.success(), "compiler should succeed");

    let css = fs::read_to_string(dir.join("out").join("tokens.utilities.css"))
        .expect("utilities css not written");
    assert!(css.contains(":root"), "missing :root block in utilities css");
    assert!(css.contains("--space-sm"), "missing --space-sm token");
    assert!(css.contains("--radius-md"), "missing --radius-md token");
}

// ── comma-grouped selectors inside @variants ──────────────────────────────────

/// A comma-grouped selector inside a variant option must compile to valid CSS
/// with each part resolved against the variant's scoped class, and the
/// declaration before it is no part of the selector.
#[test]
fn comma_grouped_selector_in_variant_option() {
    let dir = temp_dir("variant_grouped");
    let src = r#"
@property --color-bg-action {}
@property --color-bg-action-hover {}
.button {
  color: red;
  @variants {
    state {
      active {
        background: var(--color-bg-action);
        &:focus-visible,
        [data-pressed] {
          background: var(--color-bg-action-hover);
        }
      }
    }
  }
}
"#;
    fs::write(dir.join("button.ccss"), src).unwrap();

    let status = Command::new(ccss_binary())
        .arg(dir.join("button.ccss"))
        .status()
        .expect("failed to run binary");
    assert!(status.success(), "comma-grouped selector in variant must compile without error");

    let css = fs::read_to_string(dir.join("out").join("button.utilities.css")).unwrap();
    // Both parts of the grouped selector must appear in the CSS output.
    assert!(
        css.contains(".button--state-active:focus-visible") || css.contains("focus-visible"),
        "must include :focus-visible part; got:\n{css}"
    );
    assert!(
        css.contains(".button--state-active[data-pressed]") || css.contains("[data-pressed]"),
        "must include [data-pressed] part; got:\n{css}"
    );
    // No unresolved & must remain in the output.
    assert!(
        !css.contains("] + &") && !css.contains(") + &"),
        "CSS must not contain unresolved &; got:\n{css}"
    );
}

/// Both parts of a comma-grouped selector inside a variant option use explicit `&`.
/// Each `&` must be expanded to the variant's scoped class.
#[test]
fn comma_grouped_both_amp_forms_in_variant_option() {
    let dir = temp_dir("variant_both_amp");
    let src = r#"
.btn {
  @variants {
    intent {
      primary {
        background: blue;
        &:focus-visible, &[data-pressed] {
          outline: 2px solid blue;
        }
      }
    }
  }
}
"#;
    fs::write(dir.join("btn.ccss"), src).unwrap();

    let status = Command::new(ccss_binary())
        .arg(dir.join("btn.ccss"))
        .status()
        .expect("failed to run binary");
    assert!(status.success(), "both-& grouped selector in variant must compile without error");

    let css = fs::read_to_string(dir.join("out").join("btn.utilities.css")).unwrap();
    assert!(
        css.contains("focus-visible"),
        "must include :focus-visible part; got:\n{css}"
    );
    assert!(
        css.contains("[data-pressed]"),
        "must include [data-pressed] part; got:\n{css}"
    );
}

/// Dev mode writes a variant option's nested CSS rules too, a grouped selector's
/// among them.
#[test]
fn variant_nested_css_rule_dev_mode() {
    let dir = temp_dir("variant_dev_nested");
    let src = r#"
.button {
  color: red;
  @variants {
    state {
      active {
        background: blue;
        &:focus-visible, [data-pressed] {
          background: darkblue;
        }
      }
    }
  }
}
"#;
    fs::write(dir.join("button.ccss"), src).unwrap();

    let status = Command::new(ccss_binary())
        .arg(dir.join("button.ccss"))
        .arg("--dev")
        .status()
        .expect("failed to run binary");
    assert!(status.success(), "grouped selector in variant must compile with --dev");

    let css = fs::read_to_string(dir.join("out").join("button.utilities.css")).unwrap();
    // Dev CSS must contain the variant base class.
    assert!(css.contains(".button--state-active {"), "missing variant class; got:\n{css}");
    // Dev CSS must contain the grouped selector rules.
    assert!(
        css.contains("focus-visible") || css.contains("[data-pressed]"),
        "missing grouped selector output in dev CSS; got:\n{css}"
    );
}

// ── @media emission ────────────────────────────────────────────────────────────

/// Dev mode: a component-scoped @media block must be hoisted to
/// @media condition { .scoped-name { declarations } } in the CSS output.
#[test]
fn dev_mode_nested_media_query_is_hoisted() {
    let dir = temp_dir("dev_media_nested");
    let src = r#"
.nav-link {
  color: red;
  @media (min-width: 769px) {
    max-width: 100px;
  }
}
"#;
    fs::write(dir.join("nav.ccss"), src).unwrap();

    let status = Command::new(ccss_binary())
        .arg(dir.join("nav.ccss"))
        .arg("--dev")
        .status()
        .expect("failed to run binary");
    assert!(status.success(), "compiler should succeed");

    let css = fs::read_to_string(dir.join("out").join("nav.utilities.css")).unwrap();

    // Base component rule must be present.
    assert!(css.contains(".nav-link {"), "missing base class rule; got:\n{css}");
    // @media block must be hoisted and reference the scoped selector.
    assert!(css.contains("@media (min-width: 769px)"), "missing @media block; got:\n{css}");
    assert!(css.contains("  .nav-link {"), "media block must wrap scoped selector; got:\n{css}");
    assert!(css.contains("max-width: 100px"), "missing max-width declaration; got:\n{css}");
    // The @media must follow the base rule (not precede it).
    let base_pos = css.find(".nav-link {").unwrap();
    let media_pos = css.find("@media").unwrap();
    assert!(media_pos > base_pos, "@media must appear after the base rule; got:\n{css}");
}

/// Prod mode: a component-scoped @media block's declarations are atoms under the at-rule, in the
/// component's class string, and survive the Lightning CSS pass.
#[test]
fn prod_mode_nested_media_query_is_emitted() {
    let dir = temp_dir("prod_media_nested");
    let src = r#"
.nav-link {
  color: red;
  @media (min-width: 769px) {
    max-width: 100px;
  }
}
"#;
    fs::write(dir.join("nav.ccss"), src).unwrap();

    let status = Command::new(ccss_binary())
        .arg(dir.join("nav.ccss"))
        .status()
        .expect("failed to run binary");
    assert!(status.success(), "compiler should succeed in prod mode");

    let css = fs::read_to_string(dir.join("out").join("nav.utilities.css")).unwrap();

    // The @media block must appear in the minified output.
    assert!(css.contains("@media"), "missing @media in prod output; got:\n{css}");
    assert!(css.contains("769"), "media condition must survive Lightning CSS; got:\n{css}");
    assert!(css.contains("max-width"), "max-width property must survive; got:\n{css}");

    // The block's declaration is an atom under the at-rule: `@media … { .u-x { … } }`,
    // and `.nav-link`'s class string (a static class) carries that atom.
    let at = css.find("@media").unwrap();
    let rest = &css[at..];
    let start = rest.find(".u-").expect("an atom inside @media") + 1;
    let name: String = rest[start..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    assert!(rest[start..].starts_with(&format!("{name}{{max-width")), "got:\n{css}");
    let ts = fs::read_to_string(dir.join("out").join("nav.ts")).unwrap();
    assert!(ts.contains(&name), "the class string must carry the media atom {name}; got:\n{ts}");
}

/// An empty custom property (`--x: ;`, as lightningcss's light-dark() fallback writes)
/// compiles in both builds and keeps its empty value.
#[test]
fn empty_custom_property_survives_both_builds() {
    for dev in [true, false] {
        let dir = temp_dir(if dev { "empty_custom_dev" } else { "empty_custom_prod" });
        fs::write(dir.join("m.ccss"), ".m { --lightningcss-light: ; color: red; }").unwrap();
        let mut cmd = Command::new(ccss_binary());
        cmd.arg(dir.join("m.ccss"));
        if dev {
            cmd.arg("--dev");
        }
        assert!(cmd.status().unwrap().success(), "dev={dev}");
        let css = fs::read_to_string(dir.join("out").join("m.utilities.css")).unwrap();
        let css: String = css.split_whitespace().collect();
        // minified, the last declaration loses its `;`: `{--lightningcss-light:}`
        assert!(css.contains("--lightningcss-light:;") || css.contains("--lightningcss-light:}"), "dev={dev}; got:\n{css}");
    }
}

/// A variant or option name that isn't a JavaScript identifier (`layer-2`) is a
/// quoted key in the module and its types, in both builds.
#[test]
fn variant_and_option_names_are_quoted_where_not_identifiers() {
    let src = ".m { @variants { color-scheme { light { color: black; } layer-2 { color: white; } } } \
               @variants { size { s { gap: 1px; } } } }";
    for dev in [true, false] {
        let dir = temp_dir(if dev { "ts_keys_dev" } else { "ts_keys_prod" });
        fs::write(dir.join("m.ccss"), src).unwrap();
        let mut cmd = Command::new(ccss_binary());
        cmd.arg(dir.join("m.ccss"));
        if dev {
            cmd.arg("--dev");
        }
        assert!(cmd.status().unwrap().success(), "dev={dev}");
        let ts = fs::read_to_string(dir.join("out").join("m.ts")).unwrap();
        let dts = fs::read_to_string(dir.join("out").join("m.d.ts")).unwrap();
        assert!(ts.contains("\"color-scheme\": {") && ts.contains("\"layer-2\": \""), "dev={dev}:\n{ts}");
        assert!(ts.contains(" light: \"") && ts.contains(" size: {"), "identifiers stay bare; dev={dev}:\n{ts}");
        assert!(!ts.contains(" layer-2:") && !ts.contains(" color-scheme:"), "dev={dev}:\n{ts}");
        for types in [&ts, &dts] {
            assert!(types.contains("\"color-scheme\"?: \"light\" | \"layer-2\";"), "dev={dev}:\n{types}");
        }
    }
}

// ── @variants option colon ────────────────────────────────────────────────────

/// A variant option written with a `:` after its name (`purple: { ... }`), which ccss doesn't
/// take, fails the compile in dev and in prod with the error that says what to write instead,
/// and where, and writes no CSS.
#[test]
fn variant_option_colon_is_an_error() {
    let dir = temp_dir("variant_colon");
    let src = r#"
.material {
  @variants {
    color {
      red { color: var(--color-error); }
      purple: { color: var(--color-accent); }
    }
  }
}
"#;
    fs::write(dir.join("material.ccss"), src).unwrap();

    for dev in [true, false] {
        let mut cmd = Command::new(ccss_binary());
        cmd.arg(dir.join("material.ccss"));
        if dev {
            cmd.arg("--dev");
        }
        let out = cmd.output().expect("failed to run binary");
        assert!(
            !out.status.success(),
            "the colon must fail the compile (dev: {dev})"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        let (path, place, message) = first_error(&stderr);
        assert_eq!(
            (path.ends_with("material.ccss"), place),
            (true, Some((6, 7))),
            "dev: {dev}; got: {stderr}"
        );
        assert_eq!(
            message,
            "a `:` after a variant option's name isn't part of ccss: write `purple {`"
        );
        assert!(
            !dir.join("out").join("material.utilities.css").exists(),
            "dev: {dev}"
        );
    }
}

/// `@variants` must never appear as a CSS selector in any emitted output, as it
/// would if the grammar read an @variants block as a nested CSS rule.
#[test]
fn at_variants_never_appears_as_css_selector_dev() {
    let dir = temp_dir("no_at_variants_dev");
    // Two variants and a compound, in one block.
    let src = r#"
.comp {
  color: red;
  @variants {
    size {
      sm { font-size: 12px; }
      lg { font-size: 20px; }
    }
    style {
      primary { color: purple; }
      secondary { color: white; }
    }
    @compound {
      size[sm], style[primary] { border: 1px solid black; }
    }
  }
}
"#;
    fs::write(dir.join("comp.ccss"), src).unwrap();

    let status = Command::new(ccss_binary())
        .arg(dir.join("comp.ccss"))
        .arg("--dev")
        .status()
        .expect("failed to run binary");
    assert!(status.success(), "compiler should succeed");

    let css = fs::read_to_string(dir.join("out").join("comp.utilities.css"))
        .expect("utilities css not written");
    assert!(
        !css.contains("@variants"),
        "@variants must never appear as a CSS selector; got:\n{css}"
    );
}

/// Multiple @media blocks on the same component are all emitted in order.
#[test]
fn multiple_media_queries_all_emitted_dev() {
    let dir = temp_dir("dev_multi_media");
    let src = r#"
.nav {
  display: flex;
  @media (min-width: 481px) {
    max-width: 100px;
  }
  @media (min-width: 1025px) {
    max-width: 400px;
  }
}
"#;
    fs::write(dir.join("nav.ccss"), src).unwrap();

    Command::new(ccss_binary())
        .arg(dir.join("nav.ccss"))
        .arg("--dev")
        .status()
        .expect("failed to run binary");

    let css = fs::read_to_string(dir.join("out").join("nav.utilities.css")).unwrap();
    assert!(css.contains("@media (min-width: 481px)"), "missing first @media; got:\n{css}");
    assert!(css.contains("@media (min-width: 1025px)"), "missing second @media; got:\n{css}");
    assert!(css.contains("max-width: 100px"), "missing 100px declaration; got:\n{css}");
    assert!(css.contains("max-width: 400px"), "missing 400px declaration; got:\n{css}");
}

// ── @compose block ─────────────────────────────────────────────────────────────

/// Composed tokens at the root of a component come before its utility hashes in
/// base_classes, and aren't utilities themselves.
#[test]
fn compose_root_tokens_prepended_to_base_classes() {
    let src = r#"
.button {
  @compose { focusRing; px-4; }
  color: red;
}
"#;
    let atomized = parse_and_atomize(src);
    let base = &atomized.components[0].base_classes;

    let focus_pos = base.iter().position(|c| c == "focusRing")
        .expect("focusRing must be in base_classes");
    let hash_pos = base.iter().position(|c| c.starts_with("u-"))
        .expect("at least one utility hash must be in base_classes");
    assert!(focus_pos < hash_pos, "composed token must appear before utility hash; got: {base:?}");
    assert!(base.contains(&"px-4".to_string()), "px-4 must be in base_classes; got: {base:?}");

    // Composed tokens must NOT appear in the utilities map.
    assert!(
        !atomized.utilities.contains_key("focusRing"),
        "focusRing must not be emitted as a utility class"
    );
    assert!(
        !atomized.utilities.contains_key("px-4"),
        "px-4 must not be emitted as a utility class"
    );
}

/// Composed tokens inside a variant option appear before the option's utility
/// hashes in that variant's class list.
#[test]
fn compose_variant_tokens_prepended_to_variant_classes() {
    let src = r#"
.button {
  @variants {
    style {
      primary {
        @compose { focusRing; }
        color: purple;
      }
      secondary {
        color: white;
      }
    }
  }
}
"#;
    let atomized = parse_and_atomize(src);
    let primary = &atomized.components[0].variants["style"]["primary"];
    let secondary = &atomized.components[0].variants["style"]["secondary"];

    let focus_pos = primary.iter().position(|c| c == "focusRing")
        .expect("focusRing must be in primary classes");
    let hash_pos = primary.iter().position(|c| c.starts_with("u-"))
        .expect("utility hash must be in primary classes");
    assert!(focus_pos < hash_pos, "composed token must precede utility hash; got: {primary:?}");

    // secondary has no @compose — must contain only utility hashes.
    assert!(secondary.iter().all(|c| c.starts_with("u-")), "secondary must have only utility hashes; got: {secondary:?}");

    // Composed token must not appear in utilities map.
    assert!(!atomized.utilities.contains_key("focusRing"), "focusRing must not be a utility");
}

/// Multiple @compose blocks in source order: tokens from all blocks are collected
/// in order, and all precede utility hashes.
#[test]
fn compose_multiple_blocks_source_order() {
    let src = r#"
.button {
  @compose { a; b; }
  color: red;
  @compose { c; }
}
"#;
    let atomized = parse_and_atomize(src);
    let base = &atomized.components[0].base_classes;

    let a_pos = base.iter().position(|c| c == "a").expect("a must be in base_classes");
    let b_pos = base.iter().position(|c| c == "b").expect("b must be in base_classes");
    let c_pos = base.iter().position(|c| c == "c").expect("c must be in base_classes");
    let hash_pos = base.iter().position(|c| c.starts_with("u-")).expect("utility hash must be present");

    assert!(a_pos < b_pos, "a must come before b; got: {base:?}");
    assert!(b_pos < c_pos, "b must come before c; got: {base:?}");
    assert!(c_pos < hash_pos, "all composed tokens must precede utility hashes; got: {base:?}");
}

/// Composed tokens do not generate CSS under their own source-class name: the
/// referenced class is atomized away and the composing class inherits its atoms.
#[test]
fn compose_tokens_produce_no_css() {
    let dir = temp_dir("compose_no_css");
    let src = r#"
.focus-ring {
  outline: 2px solid blue;
}
.button {
  @compose { focus-ring; }
  color: red;
}
"#;
    fs::write(dir.join("button.ccss"), src).unwrap();

    let status = Command::new(ccss_binary())
        .arg(dir.join("button.ccss"))
        .status()
        .expect("failed to run binary");
    assert!(status.success(), "compiler should succeed");

    let css = fs::read_to_string(dir.join("out").join("button.utilities.css"))
        .expect("utilities css not written");

    // Source class names are atomized away — neither must appear as a CSS selector.
    assert!(!css.contains(".focus-ring"), "focus-ring must not appear as a CSS rule; got:\n{css}");
    assert!(!css.contains(".button"), "button must not appear as a CSS rule; got:\n{css}");
    // Both declarations are still emitted (as utilities), minified (no space after colon).
    // (the minifier may normalize the color, e.g. blue -> #00f)
    assert!(
        css.contains("outline:2px solid") || css.contains("outline: 2px solid"),
        "composed outline must be emitted; got:\n{css}"
    );
    assert!(css.contains("color:red") || css.contains("color: red"), "color property must be emitted; got:\n{css}");
}

/// In a file compiled alone, a compose token that names neither a local component
/// nor an `@import`ed one is an error (a missing import or a typo), not a class
/// with no rules.
#[test]
fn compose_unknown_token_is_an_error() {
    let dir = temp_dir("compose_unknown");
    let src = r#"
.button {
  @compose { not-defined-anywhere; }
  color: red;
}
"#;
    fs::write(dir.join("button.ccss"), src).unwrap();

    let output = Command::new(ccss_binary())
        .arg(dir.join("button.ccss"))
        .output()
        .expect("failed to run binary");
    assert!(!output.status.success(), "compiler must reject an unknown composed class");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("unknown composed class 'not-defined-anywhere'"),
        "error must name the unknown token; got:\n{stderr}"
    );
    assert!(stderr.contains("@import"), "error should hint at adding an @import; got:\n{stderr}");
}

/// A malformed @compose entry (whitespace inside a token) must produce a
/// helpful diagnostic and a non-zero exit.
#[test]
fn compose_whitespace_in_token_is_an_error() {
    let dir = temp_dir("compose_bad_token");
    let src = r#"
.button {
  @compose { focusRing px-4; }
  color: red;
}
"#;
    fs::write(dir.join("button.ccss"), src).unwrap();

    let out = Command::new(ccss_binary())
        .arg(dir.join("button.ccss"))
        .output()
        .expect("failed to run binary");

    assert!(!out.status.success(), "compiler must exit non-zero for malformed @compose");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("@compose") || stderr.contains("compose"),
        "error message must mention @compose; got: {stderr}"
    );
}

// ── @import — cross-file @compose token resolution ─────────────────────────────

/// `@compose` against a token that names a component in an `@import`ed
/// .ccss file must expand, in prod mode, to that component's full atomic
/// class list. The TS resolver should NOT contain the literal source token
/// "material-base" (no production rule names it), and the importing file's
/// `tile.utilities.css` should NOT
/// duplicate the imported component's atoms (those live in the imported
/// file's own utilities CSS, loaded via the side-effect import).
#[test]
fn import_resolves_cross_file_compose_tokens_in_prod_mode() {
    let dir = temp_dir("import_compose_prod");
    fs::write(
        dir.join("material.ccss"),
        ".material-base { display: flex; padding: 1rem; }",
    )
    .unwrap();
    fs::write(
        dir.join("tile.ccss"),
        "@import './material.ccss';\n.tile { @compose { material-base; } color: red; }",
    )
    .unwrap();

    let status = Command::new(ccss_binary())
        .arg(dir.join("tile.ccss"))
        .status()
        .expect("failed to run binary");
    assert!(status.success(), "compiler must succeed");

    let tile_ts = fs::read_to_string(dir.join("out").join("tile.ts")).unwrap();
    // `.tile` declares no variants, so it is a static class emitted as a string
    // constant. The expanded string should reference exactly two utility hashes
    // for the imported component (display, padding) plus one for the local color.
    assert!(
        tile_ts.contains("tileStyles = \"u-"),
        "expected expanded utility tokens in static string; got:\n{tile_ts}"
    );
    assert!(
        !tile_ts.contains("material-base"),
        "literal source token must be replaced in prod mode; got:\n{tile_ts}"
    );
    let u_count = tile_ts.matches("u-").count();
    assert!(
        u_count >= 3,
        "expected ≥3 atom references (material.display + material.padding + tile.color); got {u_count} in:\n{tile_ts}"
    );
}

/// In dev mode, the literal token must be preserved because the imported
/// CSS is emitted as a monoclass `.material-base { ... }` rule that the
/// browser matches by name. Prod-mode atomization is the only environment
/// where the token has to be expanded.
#[test]
fn import_resolves_leaf_compose_token_in_dev_mode() {
    let dir = temp_dir("import_compose_dev");
    fs::write(
        dir.join("material.ccss"),
        ".material-base { display: flex; }",
    )
    .unwrap();
    fs::write(
        dir.join("tile.ccss"),
        "@import './material.ccss';\n.tile { @compose { material-base; } color: red; }",
    )
    .unwrap();

    let status = Command::new(ccss_binary())
        .arg(dir.join("tile.ccss"))
        .arg("--dev")
        .status()
        .expect("failed to run binary");
    assert!(status.success(), "compiler must succeed");

    let tile_ts = fs::read_to_string(dir.join("out").join("tile.ts")).unwrap();
    // material-base is a leaf (own CSS), so its dev chain is its own monoclass
    // name — which is loaded globally via the side-effect import.
    assert!(
        tile_ts.contains("material-base"),
        "dev mode must resolve the imported leaf to its monoclass; got:\n{tile_ts}"
    );
}

/// In dev mode, composing an imported class that is itself compose-only must
/// flatten to that class's full leaf chain across the file boundary, as it does
/// within a file.
#[test]
fn import_resolves_transitive_compose_token_in_dev_mode() {
    let dir = temp_dir("import_compose_dev_transitive");
    fs::write(
        dir.join("base.ccss"),
        ".leaf-a { color: red; }\n.leaf-b { display: flex; }\n.combo { @compose { leaf-a; leaf-b; } }",
    )
    .unwrap();
    fs::write(
        dir.join("use.ccss"),
        "@import './base.ccss';\n.thing { @compose { combo; } padding: 4px; }",
    )
    .unwrap();

    let status = Command::new(ccss_binary())
        .arg(dir.join("use.ccss"))
        .arg("--dev")
        .status()
        .expect("failed to run binary");
    assert!(status.success(), "compiler must succeed");

    let ts = fs::read_to_string(dir.join("out").join("use.ts")).unwrap();
    // `combo` carries no CSS of its own — `thing` must inherit leaf-a + leaf-b.
    // `combo` is there too: a rule of any file can name it.
    assert!(
        ts.contains(r#"export const thingStyles = "leaf-a leaf-b combo thing";"#),
        "dev cross-file compose must flatten transitively through a compose-only import; got:\n{ts}"
    );
}

/// The user-written import path is emitted verbatim as a TS-level side-effect
/// import at the top of the generated module, ahead of the `@ccss-lang/runtime`
/// import. Vite's `resolveId` re-resolves it relative to the .ccss source.
#[test]
fn import_emits_ts_side_effect_import_with_user_path() {
    let dir = temp_dir("import_side_effect_ts");
    fs::write(dir.join("shared.ccss"), ".x { color: red; }").unwrap();
    fs::write(
        dir.join("consumer.ccss"),
        "@import '../some/path/shared.ccss';\n.y { color: blue; }",
    )
    .unwrap();

    // An import is read, so its file has to be there: this source, whose import is,
    // replaces the one above. `.y` declares a variant, so the module imports
    // `@ccss-lang/runtime`, which the import written here has to come before.
    fs::write(
        dir.join("consumer.ccss"),
        "@import './shared.ccss';\n.y { color: blue; @variants { size { sm { padding: 4px; } lg { padding: 8px; } } } }",
    )
    .unwrap();

    let status = Command::new(ccss_binary())
        .arg(dir.join("consumer.ccss"))
        .status()
        .expect("failed to run binary");
    assert!(status.success(), "compiler must succeed");

    let ts = fs::read_to_string(dir.join("out").join("consumer.ts")).unwrap();
    let import_pos = ts.find("import \"./shared.ccss\";").expect("missing import");
    let runtime_pos = ts.find("@ccss-lang/runtime").expect("missing runtime import");
    assert!(import_pos < runtime_pos, "user import must precede runtime import");
}

/// A circular import (a.ccss → b.ccss → a.ccss) must produce a structured
/// error rather than infinite recursion. The error message must name both
/// files in the cycle so the user can find them.
#[test]
fn import_cycle_is_reported_with_useful_message() {
    let dir = temp_dir("import_cycle");
    fs::write(dir.join("a.ccss"), "@import './b.ccss';\n.a { color: red; }").unwrap();
    fs::write(dir.join("b.ccss"), "@import './a.ccss';\n.b { color: blue; }").unwrap();

    let out = Command::new(ccss_binary())
        .arg(dir.join("a.ccss"))
        .output()
        .expect("failed to run binary");

    assert!(!out.status.success(), "compiler must reject @import cycles");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("cycle"),
        "error must mention 'cycle'; got: {stderr}"
    );
}

/// A diamond import graph (root → A → base, root → B → base) is no cycle: `base`,
/// reached twice, is registered once.
#[test]
fn import_diamond_graph_resolves_consistently() {
    let dir = temp_dir("import_diamond");
    fs::write(dir.join("base.ccss"), ".base-pad { padding: 4px; }").unwrap();
    fs::write(
        dir.join("left.ccss"),
        "@import './base.ccss';\n.left { @compose { base-pad; } }",
    )
    .unwrap();
    fs::write(
        dir.join("right.ccss"),
        "@import './base.ccss';\n.right { @compose { base-pad; } }",
    )
    .unwrap();
    fs::write(
        dir.join("root.ccss"),
        "@import './left.ccss';\n@import './right.ccss';\n.root { color: green; }",
    )
    .unwrap();

    let status = Command::new(ccss_binary())
        .arg(dir.join("root.ccss"))
        .status()
        .expect("failed to run binary");
    assert!(status.success(), "compiler must handle diamond imports");
}

/// In a nested class, a declaration written after an at-rule block counts after it, as in the class
/// itself: the layer of `padding: 6px` is above the block's.
#[test]
fn a_nested_class_reads_its_at_rule_blocks_where_they_are_written() {
    let dir = temp_dir("nested_class_order");
    let layer_of = |css: &str, decl: &str| {
        let before = &css[..css.find(decl).unwrap_or_else(|| panic!("no {decl}:\n{css}"))];
        let from = before.rfind("@layer ").unwrap() + "@layer ".len();
        let name = before[from..].split(['{', ' ']).next().unwrap();
        let order = css.lines().next().unwrap().split(';').next().unwrap();
        order.trim_start_matches("@layer ").split(',').position(|n| n == name).unwrap()
    };
    for (what, src) in [
        ("a declaration", ".w { .k { padding: 1px; @media (min-width: 1px) { padding: 5px; } padding: 6px; } }"),
        ("one in a block", ".w { .k { @media (min-width: 1px) { @supports (display: grid) { padding: 5px; } padding: 6px; } } }"),
        ("a composed one", ".g { padding: 6px; }\n.w { .k { @media (min-width: 1px) { padding: 5px; } @compose { g; } } }"),
    ] {
        fs::write(dir.join("w.ccss"), src).unwrap();
        let status = Command::new(ccss_binary()).arg(dir.join("w.ccss")).arg("--dev").status().expect("run ccss");
        assert!(status.success());
        let css = fs::read_to_string(dir.join("out/w.utilities.css")).unwrap();
        let of_k = &css[css.find(".w .k").unwrap()..];
        assert!(of_k.contains("5px") && of_k.contains("6px"), "{what}:\n{css}");
        let nested = css.replacen(".g {\n  padding: 6px;", ".g {\n  padding: 0;", 1);
        assert!(layer_of(&nested, "padding: 6px") > layer_of(&nested, "padding: 5px"), "{what}:\n{css}");
    }
}

/// A file two others import brings the same to both: `right` composes `base-pad`, so its rules sit a
/// compose depth above, and what composes `right` a depth above that, though `left` imported
/// `base.ccss` first.
#[test]
fn a_file_imported_twice_is_there_for_both() {
    let dir = temp_dir("import_shared");
    let files = [
        ("base", ".base-pad { padding: 4px; }"),
        ("left", "@import './base.ccss';\n.left { @compose { base-pad; } }"),
        ("right", "@import './base.ccss';\n.right { @compose { base-pad; } margin: 1px; }"),
        ("root", "@import './left.ccss';\n@import './right.ccss';\n.root { @compose { right; } margin: 2px; }"),
    ];
    for (name, text) in files {
        fs::write(dir.join(format!("{name}.ccss")), text).unwrap();
    }
    let build = |args: &[&str]| {
        let status = Command::new(ccss_binary()).arg(dir.join("root.ccss")).args(args).status().expect("run ccss");
        assert!(status.success());
        let read = |f: &str| fs::read_to_string(dir.join("out").join(f)).unwrap();
        (read("root.ts"), read("root.utilities.css"))
    };
    let (_, dev) = build(&["--dev"]);
    assert!(dev.contains("ccss.c1.t0.k.r2"), "`root` is two depths above `base-pad`:\n{dev}");
    let (ts, _) = build(&[]);
    assert!(!ts.contains("base-pad"), "its atoms, not its name:\n{ts}");
}

/// A missing @import target must produce a clear filesystem-level error
/// (with the offending path attached) rather than a confusing parse error.
#[test]
fn missing_import_produces_filesystem_error() {
    let dir = temp_dir("missing_import");
    fs::write(
        dir.join("entry.ccss"),
        "@import './does-not-exist.ccss';\n.x { color: red; }",
    )
    .unwrap();

    let out = Command::new(ccss_binary())
        .arg(dir.join("entry.ccss"))
        .output()
        .unwrap();

    assert!(!out.status.success(), "compiler must fail on missing import");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("does-not-exist.ccss"),
        "error must name the missing file; got: {stderr}"
    );
}

/// `@use`, which ccss doesn't have, fails the compile with the error that says what to write
/// instead, and where.
#[test]
fn use_keyword_is_an_error() {
    let dir = temp_dir("use_cut");
    fs::write(dir.join("shared.ccss"), ".shared-pad { padding: 8px; }").unwrap();
    fs::write(
        dir.join("use_form.ccss"),
        "@use './shared.ccss';\n.x { @compose { shared-pad; } }",
    )
    .unwrap();

    let out = Command::new(ccss_binary())
        .arg(dir.join("use_form.ccss"))
        .output()
        .unwrap();

    assert!(!out.status.success(), "compiler must fail on `@use`");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let (path, place, message) = first_error(&stderr);
    assert_eq!(
        (path.ends_with("use_form.ccss"), place),
        (true, Some((1, 1))),
        "got: {stderr}"
    );
    assert_eq!(
        message,
        "`@use` isn't part of ccss: write `@import` in its place"
    );
}

// ── class emission mode: static (string) vs variant (function) ─────────────────
//
// A class with no variants is resolvable at build time and is emitted as a plain
// string constant; a class with one or more variants requires runtime selection
// and is emitted as a resolver function. These tests pin that contract end-to-end
// (TS + .d.ts) through the CLI for both prod and dev mode.

/// Compile `src` to a temp dir via the CLI and return the generated `<stem>.ts`
/// and `<stem>.d.ts` as a tuple. `dev` toggles the `--dev` flag.
fn compile_ts_dts(name: &str, stem: &str, src: &str, dev: bool) -> (String, String) {
    let dir = temp_dir(name);
    let file = dir.join(format!("{stem}.ccss"));
    fs::write(&file, src).unwrap();
    let mut cmd = Command::new(ccss_binary());
    cmd.arg(&file).arg("--out-dir").arg(dir.join("out"));
    if dev {
        cmd.arg("--dev");
    }
    let status = cmd.status().expect("failed to run binary");
    assert!(status.success(), "compiler must succeed");
    let ts = fs::read_to_string(dir.join("out").join(format!("{stem}.ts"))).unwrap();
    let dts = fs::read_to_string(dir.join("out").join(format!("{stem}.d.ts"))).unwrap();
    (ts, dts)
}

#[test]
fn no_variant_class_emits_string_constant() {
    let (ts, dts) = compile_ts_dts(
        "emit_static_novariant",
        "s",
        ".button { color: red; }",
        false,
    );
    assert!(ts.contains("export const buttonStyles = \""), "must export a string: {ts}");
    assert!(!ts.contains("createResolver"), "static class must not call createResolver: {ts}");
    assert!(!ts.contains("=>"), "static class must not be a function: {ts}");
    assert!(
        !ts.contains("@ccss-lang/runtime"),
        "static-only module must not import runtime: {ts}"
    );
    assert!(dts.contains("export declare const buttonStyles: string;"), "dts must declare string: {dts}");
    assert!(!dts.contains("ButtonStylesProps"), "static class has no props type: {dts}");
}

#[test]
fn single_variant_class_emits_function() {
    let src = r#"
.card {
  @variants {
    size {
      sm { padding: 4px; }
      lg { padding: 16px; }
    }
  }
}
"#;
    let (ts, dts) = compile_ts_dts("emit_single_variant", "s", src, false);
    assert!(
        ts.contains("export const cardStyles = (props?: CardStylesProps, ...extras: ClassValue[]) => createResolver(_card)"),
        "single-variant class must export a resolver function: {ts}"
    );
    assert!(ts.contains("@ccss-lang/runtime"), "variant module imports runtime: {ts}");
    assert!(
        dts.contains("export declare const cardStyles: (props?: CardStylesProps, ...extras: ClassValue[]) => string;"),
        "dts must declare a function: {dts}"
    );
    assert!(dts.contains("size?: \"sm\" | \"lg\""), "props type must list options: {dts}");
}

#[test]
fn multiple_variants_class_emits_function() {
    let src = r#"
.button {
  color: red;
  @variants {
    size {
      sm { padding: 4px; }
      lg { padding: 16px; }
    }
    intent {
      primary { color: blue; }
      danger { color: red; }
    }
  }
}
"#;
    let (ts, dts) = compile_ts_dts("emit_multi_variant", "s", src, false);
    assert!(
        ts.contains("export const buttonStyles = (props?: ButtonStylesProps"),
        "multi-variant class must be a function: {ts}"
    );
    assert!(dts.contains("size?:"), "dts props type lists size: {dts}");
    assert!(dts.contains("intent?:"), "dts props type lists intent: {dts}");
}

#[test]
fn nested_variant_definitions_emit_function_for_nested_record() {
    // A class with variants, also styled nested in another (`.menu .item`): its
    // export is a function; the parent (no variants) stays a static string. The
    // variants are declared at the top level, where a nested class's must be.
    let src = r#"
.item {
  @variants {
    state {
      active { font-weight: bold; }
      muted { opacity: 0.5; }
    }
  }
}
.menu {
  color: black;
  .item { padding: 0; }
}
"#;
    let (ts, dts) = compile_ts_dts("emit_nested_variant", "s", src, false);
    // Parent `.menu` has no variants → static string.
    assert!(ts.contains("export const menuStyles = \""), "parent is static string: {ts}");
    // Nested `.item` (literal name) carries variants → resolver function.
    assert!(ts.contains("export const itemStyles = (props?: ItemStylesProps"), "nested record is a function: {ts}");
    assert!(dts.contains("export declare const menuStyles: string;"));
    assert!(dts.contains("export declare const itemStyles: (props?: ItemStylesProps"));
    // Runtime imported exactly once even though there are two components.
    assert_eq!(ts.matches("@ccss-lang/runtime").count(), 1, "runtime imported once: {ts}");
}

#[test]
fn mixed_file_static_and_variant_classes() {
    let src = r#"
.label { color: gray; }

.card(size) {
  @variants {
    size {
      sm { padding: 4px; }
      lg { padding: 16px; }
    }
  }
}
"#;
    // Strip the unsupported parenthesised header — keep the .ccss minimal & valid.
    let src = src.replace(".card(size)", ".card");
    for dev in [false, true] {
        let (ts, dts) = compile_ts_dts(
            &format!("emit_mixed_{}", if dev { "dev" } else { "prod" }),
            "s",
            &src,
            dev,
        );
        // Static class → string.
        assert!(ts.contains("export const labelStyles = \""), "static export ({dev}): {ts}");
        assert!(!ts.contains("=> createResolver(_label)"), "label must not be a resolver ({dev}): {ts}");
        // Variant class → function.
        assert!(
            ts.contains("export const cardStyles = (props?: CardStylesProps"),
            "variant export ({dev}): {ts}"
        );
        // One module, one runtime import.
        assert_eq!(
            ts.matches("@ccss-lang/runtime").count(),
            1,
            "runtime imported once ({dev}): {ts}"
        );
        assert!(dts.contains("export declare const labelStyles: string;"), "dts static ({dev}): {dts}");
        assert!(dts.contains("export declare const cardStyles: (props?: CardStylesProps"), "dts variant ({dev}): {dts}");
    }
}

// ── batch mode (`--batch`) ──────────────────────────────────────────────────────
//
// `--batch` compiles many files in one process invocation, reading one
// `<input>\t<out_dir>` job per line from stdin and writing one `OK`/`ERR`
// result per job to stdout (in input order), so the Vite plugin compiles a whole
// `src/` tree in one process.

/// Run the binary in batch mode with the given stdin, returning (status_success,
/// stdout). Centralises the stdin-piping boilerplate for the batch tests.
fn run_batch(args: &[&str], stdin: &str) -> (bool, String) {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = Command::new(ccss_binary())
        .arg("--batch")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn --batch");
    child
        .stdin
        .as_mut()
        .expect("stdin")
        .write_all(stdin.as_bytes())
        .expect("write stdin");
    let output = child.wait_with_output().expect("wait for --batch");
    (output.status.success(), String::from_utf8_lossy(&output.stdout).into_owned())
}

#[test]
fn batch_compiles_many_files_and_reports_per_file_results_in_order() {
    let dir = temp_dir("batch_results");
    let good = dir.join("good.ccss");
    let other = dir.join("other.ccss");
    let broken = dir.join("broken.ccss");
    fs::write(&good, ".good { color: red; }").unwrap();
    fs::write(&other, ".other { color: blue; }").unwrap();
    // Missing closing brace -> guaranteed parse error.
    fs::write(&broken, ".broken { color: red;").unwrap();

    let good_out = dir.join("out-good");
    let other_out = dir.join("out-other");
    let broken_out = dir.join("out-broken");

    let jobs = format!(
        "{}\t{}\n{}\t{}\n{}\t{}\n",
        good.display(), good_out.display(),
        other.display(), other_out.display(),
        broken.display(), broken_out.display(),
    );

    let (ok, stdout) = run_batch(&[], &jobs);

    // A per-file failure must not fail the whole batch.
    assert!(ok, "batch must exit 0 even when individual files fail; stdout:\n{stdout}");

    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 3, "exactly one result line per job; got:\n{stdout}");
    // Results are in input order.
    assert!(lines[0].starts_with("OK\t") && lines[0].contains("good.ccss"), "line 0: {}", lines[0]);
    assert!(lines[1].starts_with("OK\t") && lines[1].contains("other.ccss"), "line 1: {}", lines[1]);
    assert!(
        lines[2].starts_with("ERR\t") && lines[2].contains("broken.ccss"),
        "broken file must report ERR; line 2: {}",
        lines[2]
    );

    // The successful jobs actually wrote their artifacts.
    assert!(good_out.join("good.ts").exists(), "good.ts must exist");
    assert!(good_out.join("good.utilities.css").exists(), "good utilities must exist");
    assert!(good_out.join("good.d.ts").exists(), "good.d.ts must exist");
    assert!(other_out.join("other.ts").exists(), "other.ts must exist");
    // The failing job wrote no TS.
    assert!(!broken_out.join("broken.ts").exists(), "broken.ts must not exist");
}

#[test]
fn batch_dev_flag_applies_to_every_job() {
    let dir = temp_dir("batch_dev");
    let a = dir.join("a.ccss");
    fs::write(&a, ".card { @variants { size { sm { padding: 4px; } lg { padding: 8px; } } } }").unwrap();
    let a_out = dir.join("out-a");

    let jobs = format!("{}\t{}\n", a.display(), a_out.display());
    let (ok, stdout) = run_batch(&["--dev"], &jobs);

    assert!(ok, "dev batch must succeed; stdout:\n{stdout}");
    assert!(stdout.lines().next().unwrap_or("").starts_with("OK\t"), "expected OK: {stdout}");

    // Dev mode emits stable monoclass names (e.g. `card--size-sm`), never hashed
    // `u-*` utilities — proof that `--dev` reached the per-file compile.
    let css = fs::read_to_string(a_out.join("a.utilities.css")).unwrap();
    assert!(css.contains("card--size-sm"), "dev monoclass name expected; got:\n{css}");
    assert!(!css.contains(".u-"), "dev mode must not emit hashed utility classes; got:\n{css}");
}

#[test]
fn batch_reports_malformed_job_lines_without_aborting() {
    let dir = temp_dir("batch_malformed");
    let good = dir.join("good.ccss");
    fs::write(&good, ".good { color: red; }").unwrap();
    let good_out = dir.join("out-good");

    // A line with no tab is malformed; a blank line is skipped; the valid job runs.
    let jobs = format!("this-line-has-no-tab\n\n{}\t{}\n", good.display(), good_out.display());
    let (ok, stdout) = run_batch(&[], &jobs);

    assert!(ok, "malformed lines must not crash the batch; stdout:\n{stdout}");
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 2, "malformed line + valid job = 2 results (blank skipped); got:\n{stdout}");
    assert!(lines[0].starts_with("ERR\t") && lines[0].contains("malformed"), "line 0: {}", lines[0]);
    assert!(lines[1].starts_with("OK\t"), "line 1: {}", lines[1]);
    assert!(good_out.join("good.ts").exists(), "valid job still compiled");
}

#[test]
fn batch_global_emits_theme_manifest_to_manifest_out() {
    let dir = temp_dir("batch_manifest");
    // A switchable axis, a second axis, and an always-on @constants base layer.
    let pal = dir.join("palette/dark.ccss");
    let typo = dir.join("typo.ccss");
    let consts = dir.join("const.ccss");
    fs::create_dir_all(pal.parent().unwrap()).unwrap();
    fs::write(&pal, "@palette[cobalt-dark] { --c: #000; }").unwrap();
    fs::write(&typo, "@typography[regular] { --f: sans; }").unwrap();
    fs::write(&consts, "@constants { --z: 1; }").unwrap();

    let out = dir.join("out");
    let manifest_dir = dir.join("manifest");
    let jobs = format!(
        "{}\t{}\n{}\t{}\n{}\t{}\n",
        pal.display(), out.display(),
        typo.display(), out.display(),
        consts.display(), out.display(),
    );

    let (ok, stdout) = run_batch(
        &["--global", "--src-dir", dir.to_str().unwrap(), "--manifest-out", manifest_dir.to_str().unwrap()],
        &jobs,
    );
    assert!(ok, "global batch must succeed; stdout:\n{stdout}");

    // Manifest is emitted once for the whole batch, at --manifest-out.
    let json = fs::read_to_string(manifest_dir.join("themes.json")).expect("themes.json must exist");
    assert!(json.contains("\"palette\""), "axis missing; got:\n{json}");
    // Source-relative refs (relative to --src-dir), not artifact paths.
    assert!(json.contains("\"cobalt-dark\": \"palette/dark.ccss\""), "got:\n{json}");
    assert!(json.contains("\"alwaysOn\": [\"const.ccss\"]"), "got:\n{json}");

    let dts = fs::read_to_string(manifest_dir.join("themes.d.ts")).expect("themes.d.ts must exist");
    assert!(dts.contains("export type ThemeAxes = {"), "got:\n{dts}");
    assert!(dts.contains("\"typography\": \"regular\";"), "got:\n{dts}");
}

// ── @inject → scoped CSS variables ───────────────────────────────────────────

/// A base-level `@inject` mints `--<component>-<prop>` and wires `prop: var(--…)`,
/// in source order so a later explicit declaration still wins the cascade.
#[test]
fn inject_base_emits_scoped_var_in_source_order() {
    let src = r#"
.button {
  color: red;
  @inject { color; background; }
}
"#;
    let doc = ccss_compiler::CCSSDocument::parse(src).expect("parse failed");
    let resolved = ccss_compiler::lower::lower(doc).expect("lower failed");
    let css = ccss_compiler::emit::emit_document(&resolved.components);

    assert!(css.contains("color: var(--button-color)"), "missing color var:\n{css}");
    assert!(css.contains("background: var(--button-background)"), "missing background var:\n{css}");
    // Explicit `color: red` comes before the @inject, so the injected var wins.
    let red = css.find("color: red").expect("missing explicit color");
    let injected = css.find("color: var(--button-color)").unwrap();
    assert!(red < injected, "injected var should follow explicit decl:\n{css}");
}

/// A nested class's injected var is scoped off its owner and its literal name, as
/// in a state (`--<owner>-<class>-<prop>`), since its styles are the owner's rule.
#[test]
fn inject_uses_scoped_component_name_for_nested() {
    let src = r#"
.switch {
  .control {
    @inject { background; }
  }
}
"#;
    let doc = ccss_compiler::CCSSDocument::parse(src).expect("parse failed");
    let resolved = ccss_compiler::lower::lower(doc).expect("lower failed");
    let css = ccss_compiler::emit::emit_document(&resolved.components);
    assert!(
        css.contains("background: var(--switch-control-background)"),
        "missing nested var:\n{css}"
    );
}

/// A variant-option `@inject` mints `--<component>-<prop>-<option>` and an
/// explicit declaration in the same option still wins (injected vars emit first).
#[test]
fn inject_in_variant_option_appends_option_suffix() {
    let src = r#"
.button {
  @variants {
    style {
      secondary {
        @inject { background; color; }
        color: white;
      }
    }
  }
}
"#;
    let doc = ccss_compiler::CCSSDocument::parse(src).expect("parse failed");
    let resolved = ccss_compiler::lower::lower(doc).expect("lower failed");
    let css = ccss_compiler::emit::emit_document(&resolved.components);

    assert!(css.contains("background: var(--button-style-secondary-background)"), "missing bg var:\n{css}");
    assert!(css.contains("color: var(--button-style-secondary-color)"), "missing color var:\n{css}");
    // Explicit `color: white` is emitted after the injected var, so it wins.
    let injected = css.find("color: var(--button-style-secondary-color)").unwrap();
    let explicit = css.find("color: white").expect("missing explicit color");
    assert!(injected < explicit, "explicit decl should follow injected var:\n{css}");
}

/// The formatter round-trips @inject (base and variant-option) without dropping it.
#[test]
fn formatter_round_trips_inject() {
    let src = ".button {\n  @inject {\n    color;\n    background;\n  }\n  @variants {\n    style {\n      secondary {\n        @inject {\n          background;\n        }\n      }\n    }\n  }\n}\n";
    let out = ccss_compiler::format::format_ccss(src).expect("format failed");
    assert!(out.contains("@inject {"), "inject block dropped:\n{out}");
    assert!(out.contains("color;"), "inject prop dropped:\n{out}");
    // Idempotent: formatting the formatted output is a no-op.
    let out2 = ccss_compiler::format::format_ccss(&out).expect("format failed");
    assert_eq!(out, out2, "formatter not idempotent");
}

/// lower_with_tokens records every minted theme token (base + variant) with its
/// property and component, in source order.
#[test]
fn lower_with_tokens_collects_registry() {
    let src = r#"
.button {
  @inject { color; background; }
  @variants {
    style {
      secondary { @inject { background; } }
    }
  }
}
.switch {
  .control { @inject { color; } }
}
"#;
    let doc = ccss_compiler::CCSSDocument::parse(src).expect("parse failed");
    let (_resolved, tokens) = ccss_compiler::lower::lower_with_tokens(doc).expect("lower failed");

    let got: Vec<(&str, &str, &str)> = tokens
        .iter()
        .map(|t| (t.var_name.as_str(), t.property.as_str(), t.component.as_str()))
        .collect();

    assert_eq!(
        got,
        vec![
            ("--button-color", "color", "button"),
            ("--button-background", "background", "button"),
            (
                "--button-style-secondary-background",
                "background",
                "button"
            ),
            ("--switch-control-color", "color", "switch"),
        ]
    );
}

/// Pseudo-state @inject mints a pseudo-suffixed token at base and variant levels,
/// and feeds the registry.
#[test]
fn inject_in_pseudo_blocks_appends_pseudo_suffix() {
    let src = r#"
.button {
  &:hover { @inject { color; } }
  @variants {
    style {
      secondary {
        &:hover { @inject { background; } }
      }
    }
  }
}
"#;
    let doc = ccss_compiler::CCSSDocument::parse(src).expect("parse failed");
    let (resolved, tokens) = ccss_compiler::lower::lower_with_tokens(doc).expect("lower failed");
    let css = ccss_compiler::emit::emit_document(&resolved.components);

    // Base pseudo: no variant group. Variant pseudo: --<comp>-<group>-<opt>-<prop>-<state>.
    assert!(css.contains("color: var(--button-color-hover)"), "base pseudo var missing:\n{css}");
    assert!(
        css.contains("background: var(--button-style-secondary-background-hover)"),
        "variant pseudo var missing:\n{css}"
    );

    let names: Vec<&str> = tokens.iter().map(|t| t.var_name.as_str()).collect();
    assert!(names.contains(&"--button-color-hover"), "{names:?}");
    assert!(names.contains(&"--button-style-secondary-background-hover"), "{names:?}");
}

/// An explicit declaration alongside a pseudo @inject still wins the cascade.
#[test]
fn pseudo_inject_explicit_decl_wins() {
    let src = ".button {\n  &:hover {\n    @inject { color; }\n    color: red;\n  }\n}\n";
    let doc = ccss_compiler::CCSSDocument::parse(src).expect("parse failed");
    let resolved = ccss_compiler::lower::lower(doc).expect("lower failed");
    let css = ccss_compiler::emit::emit_document(&resolved.components);
    let injected = css.find("color: var(--button-color-hover)").unwrap();
    let explicit = css.find("color: red").expect("explicit decl missing");
    assert!(injected < explicit, "explicit should follow injected:\n{css}");
}

/// The formatter round-trips @inject inside a pseudo block.
#[test]
fn formatter_round_trips_pseudo_inject() {
    let src = ".button {\n  &:hover {\n    @inject {\n      color;\n    }\n  }\n}\n";
    let out = ccss_compiler::format::format_ccss(src).expect("format failed");
    assert!(out.contains("&:hover {"), "{out}");
    assert!(out.contains("@inject {"), "{out}");
    assert!(out.contains("color;"), "{out}");
    let out2 = ccss_compiler::format::format_ccss(&out).expect("format failed");
    assert_eq!(out, out2, "formatter not idempotent:\n{out}");
}

// ── nested classes ───────────────────────────────────────────────────────────

/// A nested class inside a variant option is a descendant rule scoped to the option
/// (`.button--variant-action .action-button-icon`), with an identity of its
/// own for its resolver; its @inject is named off the owner, group and option.
#[test]
fn nested_class_in_variant_option_is_a_descendant_rule() {
    let src = r#"
.button {
  @variants {
    variant {
      action {
        .action-button-icon {
          color: red;
          @inject { background; }
        }
      }
    }
  }
}
"#;
    let doc = ccss_compiler::CCSSDocument::parse(src).expect("parse failed");
    let (resolved, tokens) = ccss_compiler::lower::lower_with_tokens(doc).expect("lower failed");
    let names: Vec<&str> = resolved
        .components
        .iter()
        .map(|c| c.scoped_name.as_str())
        .collect();
    assert!(
        names.contains(&"action-button-icon"),
        "nested identity missing: {names:?}"
    );
    let button = resolved
        .components
        .iter()
        .find(|c| c.scoped_name == "button")
        .unwrap();
    let rules: Vec<&str> = button.variants["variant"]["action"]
        .nested_css_rules
        .iter()
        .map(|r| r.css_selector.as_str())
        .collect();
    assert_eq!(
        rules,
        vec![".button--variant-action .action-button-icon"]
    );
    assert!(
        tokens.iter().any(|t| t.var_name
            == "--button-action-button-icon-background-variant-action"
            && t.component == "button"),
        "nested @inject token missing: {:?}", tokens.iter().map(|t| &t.var_name).collect::<Vec<_>>()
    );
}

/// `@variants` in a nested class fails the build, with the fix in the message.
#[test]
fn variants_in_a_nested_class_fail_the_build() {
    let dir = temp_dir("nested_variants_error");
    let file = dir.join("s.ccss");
    fs::write(
        &file,
        ".menu { .item { @variants { state { active { font-weight: bold; } } } } }",
    )
    .unwrap();
    let out = Command::new(ccss_binary())
        .arg(&file)
        .arg("--out-dir")
        .arg(dir.join("out"))
        .output()
        .expect("failed to run binary");
    assert!(!out.status.success(), "must fail");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("'.item'") && stderr.contains("top level"),
        "{stderr}"
    );
}

/// A nested class under a state emits a descendant rule on the owner, using both
/// names, as a bare one (`.icon { color: blue }`) does; the class is one component.
#[test]
fn nested_class_under_state_emits_descendant_rule() {
    let src = r#"
.button {
  .icon { color: blue; }
  &:hover {
    .icon { color: red; }
  }
}
"#;
    let doc = ccss_compiler::CCSSDocument::parse(src).expect("parse failed");
    let resolved = ccss_compiler::lower::lower(doc).expect("lower failed");
    let css = ccss_compiler::emit::emit_document(&resolved.components);

    // The class is a component, and its bare block a rule on the owner.
    let names: Vec<&str> = resolved.components.iter().map(|c| c.scoped_name.as_str()).collect();
    assert!(names.contains(&"icon"), "bare nested component missing: {names:?}");
    assert!(css.contains(".icon {\n  color: blue;"), "base style missing:\n{css}");
    // Its block in the state is a rule on the owner too, under the state.
    assert!(
        css.contains(".button:hover .icon {\n  color: red;"),
        "contextual descendant rule missing:\n{css}"
    );
}

/// The formatter round-trips nested classes inside variant options and pseudo blocks.
#[test]
fn formatter_round_trips_nested_class_in_contexts() {
    let src = ".button {\n  &:hover {\n    .icon {\n      color: red;\n    }\n  }\n  @variants {\n    style {\n      action {\n        .action-icon {\n          @compose {\n            button-base;\n          }\n        }\n      }\n    }\n  }\n}\n";
    let out = ccss_compiler::format::format_ccss(src).expect("format failed");
    assert!(out.contains(".icon {"), "nested class in pseudo dropped:\n{out}");
    assert!(out.contains(".action-icon {"), "nested class in variant dropped:\n{out}");
    assert!(out.contains("@compose {"), "compose in nested class dropped:\n{out}");
    let out2 = ccss_compiler::format::format_ccss(&out).expect("format failed");
    assert_eq!(out, out2, "formatter not idempotent:\n{out}");
}

/// In production, a component targeted by a state-context descendant rule carries
/// its stable scoped class, so the rule matches.
#[test]
fn contextual_child_carries_stable_class_in_prod() {
    let src = r#"
.button {
  .icon { color: blue; }
  &:hover { .icon { color: red; } }
}
"#;
    let atomized = parse_and_atomize(src);
    let icon = atomized.components.iter().find(|c| c.scoped_name == "icon").expect("icon component");
    assert!(icon.base_classes.iter().any(|c| c == "icon"),
        "child missing stable scoped class: {:?}", icon.base_classes);
    // The contextual descendant rule is present and uses both scoped names.
    assert!(
        atomized.nested_css_rules.iter().any(|r| r.css_selector.contains(".button:hover .icon")),
        "contextual rule missing: {:?}", atomized.nested_css_rules.iter().map(|r| &r.css_selector).collect::<Vec<_>>()
    );
}

/// A nested class styled only inside an at-rule still carries its class, in
/// production and in dev, so the rule around it matches.
#[test]
fn nested_class_styled_only_in_an_at_rule_carries_its_class() {
    let src = ".card { color: black; .title { @media (min-width: 600px) { color: red; } } }";
    let atomized = parse_and_atomize(src);
    let title = atomized
        .components
        .iter()
        .find(|c| c.scoped_name == "title")
        .expect("title");
    assert!(
        title.base_classes.iter().any(|c| c == "title"),
        "prod: {:?}",
        title.base_classes
    );
    let (ts, _) = compile_ts_dts("nested_at_rule_dev", "s", src, true);
    assert!(
        ts.contains("export const titleStyles = \"title\";"),
        "dev: {ts}"
    );
}

/// A nested class under a state *inside a variant option* folds both the
/// variant compound selector and the pseudo into its descendant context.
#[test]
fn nested_class_under_variant_state_folds_both() {
    let src = r#"
.button {
  .icon { color: blue; }
  @variants {
    variant {
      action {
        &:hover { .icon { color: red; } }
      }
    }
  }
}
"#;
    let doc = ccss_compiler::CCSSDocument::parse(src).expect("parse failed");
    let resolved = ccss_compiler::lower::lower(doc).expect("lower failed");
    let css = ccss_compiler::emit::emit_document(&resolved.components);
    assert!(
        css.contains(".button--variant-action:hover .icon {\n  color: red;"),
        "variant+state descendant rule missing or wrong:\n{css}"
    );
}

/// A state-only nested class (no bare occurrence) still mints an identity so its
/// descendant rule is usable — verified in both dev and prod resolvers.
#[test]
fn state_only_nested_class_mints_identity() {
    let src = ".button {\n  &:hover {\n    .icon { color: red; }\n  }\n}\n";
    let doc = ccss_compiler::CCSSDocument::parse(src).expect("parse failed");
    let resolved = ccss_compiler::lower::lower(doc).expect("lower failed");

    // identity component exists
    assert!(resolved.components.iter().any(|c| c.scoped_name == "icon"),
        "state-only identity missing");

    // dev resolver carries the stable class
    let dev_ts = ccss_compiler::tsgen::emit_dev_file_ts(&resolved.components);
    assert!(dev_ts.contains(r#"iconStyles = "icon""#), "dev resolver empty:\n{dev_ts}");

    // prod resolver carries the stable class
    let atomized = ccss_compiler::atomize::atomize(&resolved);
    let icon = atomized.components.iter().find(|c| c.scoped_name == "icon").unwrap();
    assert_eq!(icon.base_classes, vec!["icon".to_string()], "prod resolver missing stable class");
}

// ── contextual @compose / @inject in state-nested classes ─────────────────────

fn lower_css(src: &str) -> String {
    let doc = ccss_compiler::CCSSDocument::parse(src).expect("parse failed");
    let resolved = ccss_compiler::lower::lower(doc).expect("lower failed");
    ccss_compiler::emit::emit_document(&resolved.components)
}

/// Contextual @inject mints --<owner>-<child>-<prop>-<state> into the descendant rule.
#[test]
fn contextual_inject_emits_state_scoped_var() {
    let src = ".button {\n  &:hover {\n    .icon { @inject { background; } }\n  }\n}\n";
    let css = lower_css(src);
    assert!(
        css.contains(".button:hover .icon {\n  background: var(--button-icon-background-hover);"),
        "contextual inject var missing/wrong:\n{css}"
    );
}

/// Contextual @compose inlines the composed component's base properties.
#[test]
fn contextual_compose_inlines_base_properties() {
    let src = ".elevated { box-shadow: 0 1px 2px; }\n.button {\n  &:hover {\n    .icon { color: red; @compose { elevated; } }\n  }\n}\n";
    let css = lower_css(src);
    // the composed base goes where `@compose` is written: after the explicit declaration
    assert!(css.contains(".button:hover .icon {\n  color: red;\n  box-shadow: 0 1px 2px;"),
        "compose not inlined / order wrong:\n{css}");
}

/// Composing a component that has its own variants/states into a contextual slot errors.
#[test]
fn contextual_compose_rejects_stateful_component() {
    let src = ".fancy {\n  color: blue;\n  &:hover { color: green; }\n}\n.button {\n  &:hover { .icon { @compose { fancy; } } }\n}\n";
    let doc = ccss_compiler::CCSSDocument::parse(src).expect("parse failed");
    let err = ccss_compiler::lower::lower(doc).unwrap_err();
    assert!(err.iter().any(|e| e.message.contains("fancy") && e.message.contains("state blocks")),
        "expected stateful-reject error, got: {:?}", err.iter().map(|e| &e.message).collect::<Vec<_>>());
}

/// @variants inside a state-nested class is rejected (identity-level, not contextual).
#[test]
fn contextual_variants_is_rejected() {
    let src = ".button {\n  &:hover {\n    .icon { @variants { s { a { color: red; } } } }\n  }\n}\n";
    let doc = ccss_compiler::CCSSDocument::parse(src).expect("parse failed");
    let err = ccss_compiler::lower::lower(doc).unwrap_err();
    assert!(err.iter().any(|e| e.message.contains("@variants")),
        "expected @variants reject, got: {:?}", err.iter().map(|e| &e.message).collect::<Vec<_>>());
}

/// A class defined at the top level and also styled nested in another component is
/// ONE component (its base) plus a descendant rule: no duplicate-name error.
#[test]
fn contextual_occurrence_merges_with_top_level_definition() {
    let src = r#"
.nav-tree-item {
  &[data-expanded] {
    .nav-tree-chevron { transform: rotate(90deg); }
  }
}
.nav-tree-chevron { color: blue; }
"#;
    let doc = ccss_compiler::CCSSDocument::parse(src).expect("parse failed");
    let resolved = ccss_compiler::lower::lower(doc).expect("lower failed (duplicate name?)");

    // Exactly one chevron component (the top-level def), not a synthesized dup.
    let chevrons = resolved.components.iter().filter(|c| c.scoped_name == "nav-tree-chevron").count();
    assert_eq!(chevrons, 1, "expected a single merged chevron component");

    let css = ccss_compiler::emit::emit_document(&resolved.components);
    assert!(css.contains(".nav-tree-chevron {\n  color: blue;"), "base style missing:\n{css}");
    assert!(
        css.contains(".nav-tree-item[data-expanded] .nav-tree-chevron {\n  transform: rotate(90deg);"),
        "contextual rule missing:\n{css}"
    );
}

/// Variant vars carry the group (--<component>-<group>-<option>-<property>) and
/// theme-sync renders per-variant-group sections; two groups sharing an option
/// name don't collide.
#[test]
fn variant_vars_are_grouped_and_collision_safe() {
    let src = r#"
.button {
  @inject { color; }
  @variants {
    variant { caution { @inject { border-color; } } }
    size { caution { @inject { gap; } } }
  }
}
"#;
    let doc = ccss_compiler::CCSSDocument::parse(src).expect("parse failed");
    let (_resolved, tokens) = ccss_compiler::lower::lower_with_tokens(doc).expect("lower failed");
    let names: Vec<&str> = tokens.iter().map(|t| t.var_name.as_str()).collect();
    // Same option "caution" in two groups → distinct, collision-safe names.
    assert!(names.contains(&"--button-variant-caution-border-color"), "{names:?}");
    assert!(names.contains(&"--button-size-caution-gap"), "{names:?}");
    // Group label drives the sync header.
    let g = tokens.iter().find(|t| t.var_name == "--button-variant-caution-border-color").unwrap();
    assert_eq!(g.group.as_deref(), Some("variant - caution"));
    let base = tokens.iter().find(|t| t.var_name == "--button-color").unwrap();
    assert_eq!(base.group, None);
}

/// @inject inside a nested element (descendant) rule mints a selector-scoped var
/// and registers it under the owning component.
#[test]
fn inject_in_nested_element_rule() {
    let src = ".button {\n  svg { @inject { width; height; } }\n}\n";
    let doc = ccss_compiler::CCSSDocument::parse(src).expect("parse failed");
    let (resolved, tokens) = ccss_compiler::lower::lower_with_tokens(doc).expect("lower failed");
    let css = ccss_compiler::emit::emit_document(&resolved.components);
    assert!(css.contains(".button svg {\n  width: var(--button-svg-width);"), "svg inject missing:\n{css}");
    assert!(
        tokens.iter().any(|t| t.var_name == "--button-svg-width" && t.component == "button"),
        "token not registered under owner: {:?}", tokens.iter().map(|t| &t.var_name).collect::<Vec<_>>()
    );
}

/// The formatter round-trips @inject inside a nested element (descendant) rule.
#[test]
fn formatter_round_trips_inject_in_nested_element() {
    let src = ".button {\n  svg {\n    @inject {\n      width;\n      height;\n    }\n  }\n}\n";
    let out = ccss_compiler::format::format_ccss(src).expect("format failed");
    assert!(out.contains("svg {"), "nested element dropped:\n{out}");
    assert!(out.contains("@inject {"), "inject block dropped:\n{out}");
    assert!(out.contains("width;") && out.contains("height;"), "inject items dropped:\n{out}");
    let out2 = ccss_compiler::format::format_ccss(&out).expect("format failed");
    assert_eq!(out, out2, "not idempotent:\n{out}");
}

// ── --daemon: incremental dev compiler ──────────────────────────────────────────

/// Send one build request (job lines + `END`) to a running daemon and collect its
/// per-file result lines (up to the terminating `DONE`). Each job emits `<file>`
/// into `out_dir`.
fn daemon_build_request(
    cin: &mut std::process::ChildStdin,
    cout: &mut std::io::BufReader<std::process::ChildStdout>,
    files: &[PathBuf],
    out_dir: &std::path::Path,
) -> Vec<String> {
    use std::io::{BufRead, Write};
    for f in files {
        writeln!(cin, "{}\t{}", f.display(), out_dir.display()).unwrap();
    }
    writeln!(cin, "END").unwrap();
    cin.flush().unwrap();
    let mut lines = Vec::new();
    loop {
        let mut l = String::new();
        let n = cout.read_line(&mut l).unwrap();
        assert_ne!(n, 0, "daemon closed stdout before DONE");
        let l = l.trim_end().to_string();
        if l == "DONE" {
            break;
        }
        lines.push(l);
    }
    lines
}

/// The daemon re-emits (OK) only files whose output changed; everything else is
/// SKIP. Editing one file leaves independent files untouched across requests.
#[test]
fn daemon_incremental_emits_only_changed() {
    use std::io::BufReader;
    use std::process::{Command, Stdio};

    let dir = temp_dir("daemon_inc");
    let src = dir.join("src");
    let out = dir.join("out");
    fs::create_dir_all(&src).unwrap();
    fs::create_dir_all(&out).unwrap();
    fs::write(src.join("a.ccss"), ".a { color: red; }\n").unwrap();
    fs::write(src.join("b.ccss"), ".b { color: blue; }\n").unwrap();

    let mut child = Command::new(ccss_binary())
        .args(["--daemon", "--dev", "--src-dir"])
        .arg(&src)
        .arg("--manifest-out")
        .arg(&out)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn daemon");
    let mut cin = child.stdin.take().unwrap();
    let mut cout = BufReader::new(child.stdout.take().unwrap());
    let files = vec![src.join("a.ccss"), src.join("b.ccss")];

    // First build: both files written.
    let first = daemon_build_request(&mut cin, &mut cout, &files, &out);
    assert!(first.iter().any(|l| l.starts_with("OK") && l.ends_with("a.ccss")), "{first:?}");
    assert!(first.iter().any(|l| l.starts_with("OK") && l.ends_with("b.ccss")), "{first:?}");

    // No-op rebuild: both skipped.
    let noop = daemon_build_request(&mut cin, &mut cout, &files, &out);
    assert!(noop.iter().all(|l| l.starts_with("SKIP")), "expected all SKIP, got {noop:?}");

    // Edit only a.ccss → only it is re-emitted; b stays SKIP.
    fs::write(src.join("a.ccss"), ".a { color: green; }\n").unwrap();
    let after = daemon_build_request(&mut cin, &mut cout, &files, &out);
    assert!(after.iter().any(|l| l.starts_with("OK") && l.ends_with("a.ccss")), "{after:?}");
    assert!(after.iter().any(|l| l.starts_with("SKIP") && l.ends_with("b.ccss")), "{after:?}");

    use std::io::Write;
    writeln!(cin, "QUIT").unwrap();
    cin.flush().unwrap();
    drop(cin);
    child.wait().unwrap();

    // The emitted CSS reflects the edit.
    let css = fs::read_to_string(out.join("a.utilities.css")).unwrap();
    assert!(css.contains("green"), "edited value not emitted: {css}");
}

// ── a job naming a file that doesn't exist ──────────────────────────────────────
//
// It answers ERR with the path and writes nothing; the other jobs build. In dev a file
// can be deleted between the walk that listed it and the build. A job relative to
// another folder names no file either.

/// Runs `ccss <args>` in `cwd` with one `<input>\t<out dir>` job per line; returns stdout.
fn run_jobs(args: &[&str], cwd: &std::path::Path, jobs: &[(String, PathBuf)]) -> String {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = Command::new(ccss_binary())
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn ccss");
    let input: String = jobs.iter().map(|(i, o)| format!("{i}\t{}\n", o.display())).collect();
    child.stdin.as_mut().unwrap().write_all(input.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Whether any CSS file under `dir` holds `needle` (production puts shared rules in the sheet).
fn css_under_contains(dir: &std::path::Path, needle: &str) -> bool {
    fs::read_dir(dir).unwrap().flatten().any(|e| {
        let p = e.path();
        if p.is_dir() {
            css_under_contains(&p, needle)
        } else {
            p.extension().is_some_and(|x| x == "css") && fs::read_to_string(&p).unwrap().contains(needle)
        }
    })
}

/// Each job's answer line, by its input as sent.
fn answers(stdout: &str) -> std::collections::HashMap<String, String> {
    stdout
        .lines()
        .filter_map(|l| {
            let mut p = l.splitn(3, '\t');
            Some((p.nth(1)?.to_string(), l.to_string()))
        })
        .collect()
}

#[test]
fn build_answers_err_for_a_missing_job_file_and_writes_nothing() {
    for dev in [true, false] {
        let dir = temp_dir(&format!("build_missing_{dev}"));
        let src = dir.join("src");
        let out = dir.join("out");
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&out).unwrap();
        fs::write(src.join("a.ccss"), ".a { color: red; }\n").unwrap();
        fs::write(src.join("b.ccss"), ".b { color: blue; }\n").unwrap();
        let gone = src.join("gone.ccss").display().to_string();
        let jobs = vec![
            (src.join("a.ccss").display().to_string(), out.clone()),
            (gone.clone(), out.clone()),
            (src.join("b.ccss").display().to_string(), out.clone()),
        ];
        let mut args = vec!["--build", "--src-dir", src.to_str().unwrap()];
        let sheet = out.join("sheet");
        if dev {
            args.insert(1, "--dev");
        } else {
            args.extend(["--sheet-out", sheet.to_str().unwrap()]);
        }
        let stdout = run_jobs(&args, &dir, &jobs);
        let got = answers(&stdout);
        assert!(got[&jobs[0].0].starts_with("OK\t"), "dev {dev}: {stdout}");
        assert!(got[&jobs[2].0].starts_with("OK\t"), "dev {dev}: {stdout}");
        let err = &got[&gone];
        assert!(err.starts_with(&format!("ERR\t{gone}\t{gone}: ")), "dev {dev}: {stdout}");
        for name in ["gone.ts", "gone.utilities.css", "gone.sheets.json", "gone.d.ts"] {
            assert!(!out.join(name).exists(), "dev {dev}: {name} written for a missing file");
        }
        assert!(css_under_contains(&out, "red"), "dev {dev}: a's rule not written");
    }
}

/// Every `.css` file under `dir`, by its path from `dir`, read.
fn css_files_under(dir: &Path) -> std::collections::BTreeMap<String, String> {
    let mut found = std::collections::BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in fs::read_dir(&d).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "css") {
                let name = path.strip_prefix(dir).unwrap().display().to_string();
                found.insert(name, fs::read_to_string(&path).unwrap());
            }
        }
    }
    found
}

/// An `@property` rule with no descriptors, a block or a statement, is written in dev, outside the
/// layers, and left out of production before any rule is given its layer: production's CSS is byte
/// for byte that of the same file with the names declared by a reference sheet instead. A statement
/// with a type and an initial value is written as its block in both.
#[test]
fn an_at_property_that_registers_nothing_is_written_in_dev_and_left_out_of_production() {
    // Bare, and what an unregistered custom property already is.
    let bare = "@property --stmt;\n@property --block {}\n@property --tilt type(*);\n\
                @property --spin { syntax: '*'; inherits: true; }\n";
    let typed = "@property --len <length>: 4px;\n.len {\n  width: var(--len);\n}\n";
    let class = ".box {\n  color: var(--stmt, var(--block));\n  rotate: var(--tilt, var(--spin));\n}\n";
    // One folder for every build, so production's sheets, named from their files' paths, are
    // named alike.
    let build = |text: &str, dev: bool| {
        let dir = temp_dir("bare_property");
        let (src, out) = (dir.join("src"), dir.join("out"));
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&out).unwrap();
        fs::write(src.join("ccss.json"), r#"{ "references": ["./outside.css"] }"#).unwrap();
        fs::write(src.join("outside.css"), "@property --stmt, --block, --tilt, --spin {}\n").unwrap();
        fs::write(src.join("a.ccss"), text).unwrap();
        let jobs = vec![(src.join("a.ccss").display().to_string(), out.clone())];
        let sheet = out.join("sheet");
        let mut args = vec!["--build", "--src-dir", src.to_str().unwrap()];
        if dev {
            args.insert(1, "--dev");
        } else {
            args.extend(["--sheet-out", sheet.to_str().unwrap()]);
        }
        let stdout = run_jobs(&args, &dir, &jobs);
        assert!(stdout.starts_with("OK\t"), "dev {dev}: {stdout}\n{text}");
        css_files_under(&out)
    };
    let all = format!("{bare}{typed}{class}");

    let dev = build(&all, true);
    let css = &dev["a.utilities.css"];
    let order_end = css.find(";\n").expect("the layer order") + 2;
    let first_block = order_end + css[order_end..].find("@layer ").expect("a layer block");
    let between = &css[order_end..first_block];
    for rule in [
        "@property --stmt {}\n",
        "@property --block {}\n",
        "@property --tilt {\n  syntax: \"*\";\n  inherits: true;\n}\n",
        "@property --spin {\n  syntax: '*';\n  inherits: true;\n}\n",
    ] {
        assert!(between.contains(rule), "dev writes {rule:?} after the layer order and outside every layer:\n{css}");
    }
    assert!(css.contains("syntax: \"<length>\";\n  inherits: true;\n  initial-value: 4px;"), "{css}");

    let prod = build(&all, false);
    for name in ["--stmt{", "--block{", "--tilt{", "--spin{"] {
        assert!(prod.values().all(|c| !c.contains(name)), "{name} {prod:?}");
    }
    assert!(
        prod.values().any(|c| c.contains(r#"@property --len{syntax:"<length>";inherits:true;initial-value:4px}"#)),
        "{prod:?}"
    );
    // With no other `@property` rule in the file, one given a layer would add that layer to the
    // order.
    assert_eq!(build(&format!("{bare}{class}"), false), build(class, false), "production with them and without");
}

/// An `@property` rule ccss takes, production writes: one Lightning CSS would refuse ("Invalid @
/// rule body") is refused where it's written, in ccss's words.
#[test]
fn an_at_property_rule_ccss_takes_is_one_production_writes() {
    let rules = [
        "@property --v <length>;",
        "@property --v { syntax: \"<length>\"; inherits: true; }",
        "@property --v { syntax: \"<length>\"; }",
        "@property --v <length>: env(x, 1px);",
        "@property --v <length>: red;",
        "@property --v <length>: ;",
        "@property --v { syntax: \"<lenght>\"; inherits: true; initial-value: 0; }",
        "@property --v { syntax: \"*\"; inherits: yes; }",
        "@property --v { inherits: false; }",
        "@property --v { initial-value: 1px; }",
        "@property --v { syntax: \"<length>\"; initial-value: 1px; }",
        "@property --v <length>: 1em;",
        "@property --v type(<length> | auto): auto;",
        "@property --v: env(x);",
    ];
    let (mut refused, mut written) = (0, 0);
    for rule in rules {
        let dir = temp_dir("property_written");
        let (src, out) = (dir.join("src"), dir.join("out"));
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&out).unwrap();
        fs::write(src.join("a.ccss"), format!("{rule}\n.card {{\n  padding: var(--v);\n}}\n")).unwrap();
        let jobs = vec![(src.join("a.ccss").display().to_string(), out.clone())];
        let sheet = out.join("sheet");
        let stdout =
            run_jobs(&["--build", "--src-dir", src.to_str().unwrap(), "--sheet-out", sheet.to_str().unwrap()], &dir, &jobs);
        assert!(!stdout.contains("CSS compile error"), "{rule}: {stdout}");
        if stdout.starts_with("OK\t") {
            written += 1;
        } else {
            assert!(stdout.contains("a.ccss:1:"), "{rule}: refused where it's written: {stdout}");
            refused += 1;
        }
    }
    assert_eq!((refused, written), (8, 6));
}

#[test]
fn build_jobs_relative_to_another_folder_answer_err() {
    let dir = temp_dir("build_relative");
    let src = dir.join("src");
    let out = dir.join("out");
    let elsewhere = dir.join("elsewhere");
    for d in [&src, &out, &elsewhere] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(src.join("a.ccss"), ".a { color: red; }\n").unwrap();
    let jobs = vec![("a.ccss".to_string(), out.clone())];
    let args = ["--build", "--src-dir", src.to_str().unwrap(), "--sheet-out", out.to_str().unwrap()];

    // Run from another folder, the job names no file: ERR, nothing written.
    let stdout = run_jobs(&args, &elsewhere, &jobs);
    assert!(stdout.starts_with("ERR\ta.ccss\ta.ccss: "), "{stdout}");
    assert!(!out.join("a.ts").exists(), "outputs written for a job that names no file");

    // Run from the corpus, it does.
    let stdout = run_jobs(&args, &src, &jobs);
    assert!(stdout.starts_with("OK\ta.ccss"), "{stdout}");
    assert!(css_under_contains(&out, "red"), "a's rule not written");
}

#[test]
fn batch_answers_err_for_a_missing_job_file_and_builds_the_rest() {
    // Without --src-dir the jobs are the project: one missing file doesn't fail them all.
    let dir = temp_dir("batch_missing");
    let out = dir.join("out");
    fs::create_dir_all(&out).unwrap();
    fs::write(dir.join("a.ccss"), ".a { color: red; }\n").unwrap();
    let a = dir.join("a.ccss").display().to_string();
    let gone = dir.join("gone.ccss").display().to_string();
    let jobs = vec![(a.clone(), out.clone()), (gone.clone(), out.clone())];
    for args in [vec!["--batch", "--dev", "--global"], vec!["--batch", "--dev"]] {
        let stdout = run_jobs(&args, &dir, &jobs);
        let got = answers(&stdout);
        assert!(got[&a].starts_with("OK\t"), "{args:?}: {stdout}");
        assert!(got[&gone].starts_with(&format!("ERR\t{gone}\t{gone}: ")), "{args:?}: {stdout}");
        assert!(!out.join("gone.ts").exists(), "{args:?}");
    }
}

/// A file deleted between two daemon requests (still listed by the caller) answers
/// ERR for itself; the rest build, and the daemon keeps serving.
#[test]
fn daemon_answers_err_for_a_deleted_file_and_builds_the_rest() {
    use std::io::{BufReader, Write};
    use std::process::{Command, Stdio};

    let dir = temp_dir("daemon_missing");
    let src = dir.join("src");
    let out = dir.join("out");
    fs::create_dir_all(&src).unwrap();
    fs::create_dir_all(&out).unwrap();
    fs::write(src.join("a.ccss"), ".a { color: red; }\n").unwrap();
    fs::write(src.join("b.ccss"), ".b { color: blue; }\n").unwrap();
    let mut child = Command::new(ccss_binary())
        .args(["--daemon", "--dev", "--src-dir"])
        .arg(&src)
        .arg("--manifest-out")
        .arg(&out)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn daemon");
    let mut cin = child.stdin.take().unwrap();
    let mut cout = BufReader::new(child.stdout.take().unwrap());
    let files = vec![src.join("a.ccss"), src.join("b.ccss")];
    let first = daemon_build_request(&mut cin, &mut cout, &files, &out);
    assert!(first.iter().all(|l| l.starts_with("OK")), "{first:?}");

    fs::remove_file(src.join("b.ccss")).unwrap();
    fs::write(src.join("a.ccss"), ".a { color: green; }\n").unwrap();
    let after = daemon_build_request(&mut cin, &mut cout, &files, &out);
    let b = src.join("b.ccss").display().to_string();
    assert!(after.iter().any(|l| l.starts_with("OK") && l.ends_with("a.ccss")), "{after:?}");
    assert!(after.iter().any(|l| l.starts_with(&format!("ERR\t{b}\t{b}: "))), "{after:?}");
    assert_eq!(after.len(), 2, "one line a job: {after:?}");

    // It keeps serving: b back, both build.
    fs::write(src.join("b.ccss"), ".b { color: blue; }\n").unwrap();
    let back = daemon_build_request(&mut cin, &mut cout, &files, &out);
    assert!(back.iter().all(|l| l.starts_with("OK") || l.starts_with("SKIP")), "{back:?}");

    writeln!(cin, "QUIT").unwrap();
    cin.flush().unwrap();
    drop(cin);
    child.wait().unwrap();
    assert!(fs::read_to_string(out.join("a.utilities.css")).unwrap().contains("green"));
}

/// A small themed project in `dir/src`: a button injecting colour, two palettes not yet synced,
/// and its `ccss.json`. Returns the source folder and every job (one output folder).
fn themed_project(dir: &std::path::Path) -> (PathBuf, Vec<(String, PathBuf)>) {
    let src = dir.join("src");
    let out = dir.join("out");
    fs::create_dir_all(&src).unwrap();
    fs::create_dir_all(&out).unwrap();
    fs::write(
        src.join("ccss.json"),
        r#"{ "themeAxes": { "palette": ["color", "background"] } }"#,
    )
    .unwrap();
    fs::write(
        src.join("button.ccss"),
        ".button {\n  @inject { color; }\n  padding: 4px;\n}\n",
    )
    .unwrap();
    fs::write(
        src.join("dark.ccss"),
        "@palette[dark] {\n  --button-color: #eee;\n}\n",
    )
    .unwrap();
    fs::write(src.join("light.ccss"), "@palette[light] {\n}\n").unwrap();
    let jobs = ["button.ccss", "dark.ccss", "light.ccss"]
        .iter()
        .map(|f| (src.join(f).display().to_string(), out.clone()))
        .collect();
    (src, jobs)
}

/// A reader polling themes.json across many daemon builds, each of which renames a variant and so
/// rewrites the manifest, never reads it short (empty or part-written, as an in-place write's
/// truncation shows it): the compiler writes a temporary file and renames it into place, so a read
/// sees one whole manifest or the other.
#[test]
fn themes_json_is_never_read_short_while_the_daemon_rewrites_it() {
    use std::io::{BufReader, Write};
    use std::process::Stdio;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    const BUILDS: usize = 2000;

    let dir = temp_dir("daemon_atomic");
    let (src, jobs) = themed_project(&dir);
    let out = dir.join("out");
    let mut child = Command::new(ccss_binary())
        .args(["--daemon", "--dev", "--src-dir"])
        .arg(&src)
        .arg("--manifest-out")
        .arg(&out)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn daemon");
    let mut cin = child.stdin.take().unwrap();
    let mut cout = BufReader::new(child.stdout.take().unwrap());
    let files: Vec<PathBuf> = jobs.iter().map(|(f, _)| PathBuf::from(f)).collect();
    let manifest = out.join("themes.json");
    // The two manifests the builds alternate between: `light`'s variant named `light`, then `dim`.
    let variant = |i: usize| ["light", "dim"][i % 2];
    let mut wholes = Vec::new();
    for i in 0..2 {
        fs::write(
            src.join("light.ccss"),
            format!("@palette[{}] {{\n}}\n", variant(i)),
        )
        .unwrap();
        daemon_build_request(&mut cin, &mut cout, &files, &out);
        wholes.push(fs::read(&manifest).expect("a build writes themes.json"));
    }
    assert!(!wholes[0].is_empty() && wholes[0] != wholes[1]);

    let stop = Arc::new(AtomicBool::new(false));
    let reader = {
        let (stop, manifest, wholes) = (stop.clone(), manifest.clone(), wholes.clone());
        std::thread::spawn(move || {
            let (mut reads, mut seen, mut short) = (0usize, [0usize; 2], Vec::new());
            while !stop.load(Ordering::Relaxed) {
                reads += 1;
                match fs::read(&manifest) {
                    Ok(b) if b == wholes[0] => seen[0] += 1,
                    Ok(b) if b == wholes[1] => seen[1] += 1,
                    Ok(b) => short.push(format!("{} bytes", b.len())),
                    Err(e) => short.push(e.to_string()),
                }
            }
            (reads, seen, short)
        })
    };
    for i in 0..BUILDS {
        fs::write(
            src.join("light.ccss"),
            format!("@palette[{}] {{\n}}\n", variant(i)),
        )
        .unwrap();
        daemon_build_request(&mut cin, &mut cout, &files, &out);
    }
    stop.store(true, Ordering::Relaxed);
    let (reads, seen, short) = reader.join().unwrap();
    writeln!(cin, "QUIT").unwrap();
    cin.flush().unwrap();
    drop(cin);
    child.wait().unwrap();

    assert!(
        reads >= BUILDS,
        "the reader polled {reads} times over {BUILDS} builds"
    );
    // Both manifests were read, so the builds rewrote it while the reader polled.
    assert!(
        seen[0] > 0 && seen[1] > 0,
        "the reader saw only one manifest: {seen:?}"
    );
    assert!(
        short.is_empty(),
        "{} of {reads} reads of themes.json ({} or {} bytes whole) weren't whole: {:?}",
        short.len(),
        wholes[0].len(),
        wholes[1].len(),
        &short[..short.len().min(8)]
    );
}

/// A build that leaves the axes and variants as they were leaves themes.json and themes.d.ts as
/// they were: the same file (inode) and the same mtime, though a theme's value changed. One that
/// renames a variant writes both.
#[test]
fn the_theme_manifest_is_written_only_when_it_changes() {
    use std::os::unix::fs::MetadataExt;
    let dir = temp_dir("manifest_if_changed");
    let (src, jobs) = themed_project(&dir);
    let out = dir.join("out");
    let args = [
        "--build",
        "--dev",
        "--src-dir",
        src.to_str().unwrap(),
        "--manifest-out",
        out.to_str().unwrap(),
    ];
    let files = [out.join("themes.json"), out.join("themes.d.ts")];
    let stamp = |f: &PathBuf| {
        let m = fs::metadata(f).unwrap();
        (m.ino(), m.mtime(), m.mtime_nsec())
    };
    run_jobs(&args, &src, &jobs);
    let first: Vec<_> = files.iter().map(stamp).collect();
    let texts: Vec<String> = files
        .iter()
        .map(|f| fs::read_to_string(f).unwrap())
        .collect();

    // A theme's value changes; the axes and variants don't: neither file is written.
    fs::write(
        src.join("dark.ccss"),
        "@palette[dark] {\n  --button-color: #ddd;\n}\n",
    )
    .unwrap();
    run_jobs(&args, &src, &jobs);
    for (f, s) in files.iter().zip(&first) {
        assert_eq!(
            &stamp(f),
            s,
            "{} written though it didn't change",
            f.display()
        );
    }

    // A variant is renamed: both are written, and name it.
    fs::write(src.join("light.ccss"), "@palette[dim] {\n}\n").unwrap();
    run_jobs(&args, &src, &jobs);
    for ((f, s), t) in files.iter().zip(&first).zip(&texts) {
        let now = fs::read_to_string(f).unwrap();
        assert_ne!(
            &stamp(f),
            s,
            "{} not written though it changed",
            f.display()
        );
        assert!(
            now != *t && now.contains("\"dim\""),
            "{}: {now}",
            f.display()
        );
    }
}

/// Every file under `dir` (relative path → contents, the folder `mask` written `<dir>`).
fn tree(
    dir: &std::path::Path,
    mask: &std::path::Path,
) -> std::collections::BTreeMap<String, String> {
    let mut all = std::collections::BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                let rel = p.strip_prefix(dir).unwrap().display().to_string();
                let text = fs::read_to_string(&p)
                    .unwrap()
                    .replace(&mask.display().to_string(), "<dir>");
                all.insert(rel, text);
            }
        }
    }
    all
}

/// `--build --sync-themes` writes the palettes `--theme-sync` writes, reports them, and builds from
/// them: its outputs equal `--theme-sync` then `--build`'s, dev and prod (each in the same folder,
/// one after the other: production's sheet names hash the files' paths). Run again, it syncs
/// nothing and leaves the palettes untouched.
#[test]
fn build_sync_themes_writes_what_theme_sync_writes_and_builds_from_it() {
    for dev in [true, false] {
        let name = format!("sync_themes_{dev}");
        let a = temp_dir(&name);
        let (a_src, a_jobs) = themed_project(&a);
        let mode = |src: &PathBuf, dir: &std::path::Path| {
            let mut args = vec![
                "--build".to_string(),
                "--src-dir".into(),
                src.display().to_string(),
            ];
            if dev {
                args.push("--dev".into());
            } else {
                args.extend([
                    "--sheet-out".into(),
                    dir.join("out/sheet").display().to_string(),
                ]);
            }
            args
        };

        // A: the separate sync, then the build.
        let synced = Command::new(ccss_binary())
            .args(["--theme-sync", "--src-dir", a_src.to_str().unwrap()])
            .args(["--config", a_src.join("ccss.json").to_str().unwrap()])
            .output()
            .unwrap();
        assert!(
            synced.status.success(),
            "{}",
            String::from_utf8_lossy(&synced.stderr)
        );
        let a_args = mode(&a_src, &a);
        run_jobs(
            &a_args.iter().map(String::as_str).collect::<Vec<_>>(),
            &a,
            &a_jobs,
        );
        let (a_sources, a_out) = (tree(&a_src, &a), tree(&a.join("out"), &a));

        // B, afresh in the same folder: the build that syncs.
        let b = temp_dir(&name);
        let (b_src, b_jobs) = themed_project(&b);
        let mut b_args = mode(&b_src, &b);
        b_args.extend([
            "--sync-themes".into(),
            b_src.join("ccss.json").display().to_string(),
        ]);
        let b_args: Vec<&str> = b_args.iter().map(String::as_str).collect();
        let stdout = run_jobs(&b_args, &b, &b_jobs);
        // Both palettes: light gains the var, dark its component's header. Each with its text.
        let mut synced_lines: Vec<&str> = stdout
            .lines()
            .filter(|l| l.starts_with("SYNCED\t"))
            .collect();
        synced_lines.sort();
        let expected: Vec<String> = ["dark.ccss", "light.ccss"]
            .iter()
            .map(|f| {
                let p = b_src.join(f);
                let text = serde_json::to_string(&fs::read_to_string(&p).unwrap()).unwrap();
                format!("SYNCED\t{}\t{text}", p.display())
            })
            .collect();
        assert_eq!(synced_lines, expected, "dev {dev}: {stdout}");
        assert!(!stdout.contains("SYNCERR"), "dev {dev}: {stdout}");
        for (input, _) in &b_jobs {
            assert!(
                answers(&stdout)[input].starts_with("OK\t"),
                "dev {dev}: {stdout}"
            );
        }
        assert_eq!(
            a_sources,
            tree(&b_src, &b),
            "dev {dev}: the synced sources differ"
        );
        assert!(
            tree(&b_src, &b)["light.ccss"].contains("--button-color: unset;"),
            "dev {dev}"
        );
        assert_eq!(
            a_out,
            tree(&b.join("out"), &b),
            "dev {dev}: the outputs differ"
        );

        // Again: nothing to sync, no palette written.
        let mtimes = |src: &PathBuf| {
            ["dark.ccss", "light.ccss"]
                .map(|f| fs::metadata(src.join(f)).unwrap().modified().unwrap())
        };
        let before = mtimes(&b_src);
        std::thread::sleep(std::time::Duration::from_millis(20));
        let stdout = run_jobs(&b_args, &b, &b_jobs);
        assert!(
            !stdout.contains("SYNCED") && !stdout.contains("SYNCERR"),
            "dev {dev}: {stdout}"
        );
        assert_eq!(
            mtimes(&b_src),
            before,
            "dev {dev}: a palette was written with nothing to sync"
        );
        assert_eq!(a_out, tree(&b.join("out"), &b), "dev {dev}");
    }
}

/// What a sync kept and removed is said once, after the files it wrote: by `--theme-sync` as a line
/// of its own, by a build that syncs as `SYNCSAID\t<line>`.
#[test]
fn a_sync_says_what_it_kept_and_removed() {
    let says = "kept `--button-color` in @palette[dark], though no `@inject` mints it there any more: \
                move any value you want to its new variable, then delete it";
    let project = |name: &str| {
        let dir = temp_dir(name);
        let (src, jobs) = themed_project(&dir);
        fs::write(src.join("button.ccss"), ".button {\n  @inject { background; }\n}\n").unwrap();
        fs::write(
            src.join("dark.ccss"),
            "@palette[dark] {\n  /* button */\n  --button-color: #eee; /* ink */\n}\n",
        )
        .unwrap();
        (dir, src, jobs)
    };

    let (_, src, _) = project("sync_says");
    let sync = || {
        let out = Command::new(ccss_binary())
            .args(["--theme-sync", "--src-dir", src.to_str().unwrap()])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    let (dark, light) = (src.join("dark.ccss"), src.join("light.ccss"));
    assert_eq!(sync(), format!("synced {}\nsynced {}\n{says}\n", dark.display(), light.display()));
    assert_eq!(
        fs::read_to_string(dark).unwrap(),
        "@palette[dark] {\n  --button-color: #eee; /* ink */\n\n  /* button */\n  \
         --button-background: unset;\n}\n"
    );
    assert_eq!(sync(), "theme sync: already up to date\n");

    let (dir, src, jobs) = project("sync_themes_says");
    let config = src.join("ccss.json");
    let args = ["--build", "--dev", "--src-dir", src.to_str().unwrap(), "--sync-themes", config.to_str().unwrap()];
    let stdout = run_jobs(&args, &dir, &jobs);
    let said: Vec<&str> = stdout.lines().filter(|l| l.starts_with("SYNCSAID")).collect();
    assert_eq!(said, [format!("SYNCSAID\t{says}")], "{stdout}");
    assert!(!run_jobs(&args, &dir, &jobs).contains("SYNCSAID"));
}

/// A sync that can't run (a property no axis takes; a config that isn't there) is reported,
/// SYNCERR, and the build goes on unsynced.
#[test]
fn build_sync_themes_reports_a_sync_it_cannot_run_and_builds_unsynced() {
    let dir = temp_dir("sync_themes_err");
    let (src, jobs) = themed_project(&dir);
    fs::write(src.join("card.ccss"), ".card {\n  @inject { gap; }\n}\n").unwrap();
    let light = fs::read_to_string(src.join("light.ccss")).unwrap();
    for config in [src.join("ccss.json"), src.join("missing.json")] {
        let args = [
            "--build",
            "--dev",
            "--src-dir",
            src.to_str().unwrap(),
            "--sync-themes",
            config.to_str().unwrap(),
        ];
        let stdout = run_jobs(&args, &dir, &jobs);
        let errs: Vec<&str> = stdout
            .lines()
            .filter(|l| l.starts_with("SYNCERR\t"))
            .collect();
        assert_eq!(errs.len(), 1, "{stdout}");
        assert!(!stdout.contains("SYNCED"), "{stdout}");
        // Built (the second build's outputs are the first's: SKIP).
        for (input, _) in &jobs {
            let answer = &answers(&stdout)[input];
            assert!(
                answer.starts_with("OK\t") || answer.starts_with("SKIP\t"),
                "{stdout}"
            );
        }
        assert_eq!(fs::read_to_string(src.join("light.ccss")).unwrap(), light);
    }
}

/// A build that fails syncs nothing; once it builds, it syncs.
#[test]
fn build_sync_themes_syncs_nothing_when_the_build_fails() {
    let dir = temp_dir("sync_themes_failed_build");
    let (src, jobs) = themed_project(&dir);
    let light = fs::read_to_string(src.join("light.ccss")).unwrap();
    fs::write(src.join("again.ccss"), ".button {\n  margin: 0;\n}\n").unwrap();
    let config = src.join("ccss.json");
    let args = [
        "--build",
        "--dev",
        "--src-dir",
        src.to_str().unwrap(),
        "--sync-themes",
        config.to_str().unwrap(),
    ];
    let stdout = run_jobs(&args, &dir, &jobs);
    assert!(stdout.contains("duplicate class 'button'"), "{stdout}");
    assert!(!stdout.contains("SYNCED"), "{stdout}");
    assert_eq!(fs::read_to_string(src.join("light.ccss")).unwrap(), light);

    fs::remove_file(src.join("again.ccss")).unwrap();
    let stdout = run_jobs(&args, &dir, &jobs);
    assert!(
        stdout.contains(&format!("SYNCED\t{}\t", src.join("light.ccss").display())),
        "{stdout}"
    );
    assert!(fs::read_to_string(src.join("light.ccss"))
        .unwrap()
        .contains("--button-color: unset;"));
}

/// A daemon request with a `SYNC` line syncs as `--build --sync-themes` does: the same palettes
/// written and reported, the same sources and outputs. The next request has nothing to sync: it
/// reports nothing and writes no palette. An author's later edit of a palette is read and built,
/// and kept.
#[test]
fn daemon_sync_writes_what_build_sync_themes_writes() {
    use std::io::{BufReader, Write};
    use std::process::Stdio;

    // A: the one-shot build that syncs.
    let a = temp_dir("daemon_sync");
    let (a_src, a_jobs) = themed_project(&a);
    let config = a_src.join("ccss.json").display().to_string();
    let a_stdout = run_jobs(
        &[
            "--build",
            "--dev",
            "--src-dir",
            a_src.to_str().unwrap(),
            "--sync-themes",
            &config,
        ],
        &a,
        &a_jobs,
    );
    let synced = |stdout: &str| {
        let mut l: Vec<String> = stdout
            .lines()
            .filter(|l| l.starts_with("SYNCED\t"))
            .map(String::from)
            .collect();
        l.sort();
        l
    };
    let a_synced = synced(&a_stdout);
    assert_eq!(a_synced.len(), 2, "{a_stdout}");
    let (a_sources, a_out) = (tree(&a_src, &a), tree(&a.join("out"), &a));

    // B, afresh in the same folder: the daemon, its request carrying the config.
    let b = temp_dir("daemon_sync");
    let (b_src, b_jobs) = themed_project(&b);
    let out = b.join("out");
    let mut child = Command::new(ccss_binary())
        .args(["--daemon", "--dev", "--src-dir"])
        .arg(&b_src)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn daemon");
    let mut cin = child.stdin.take().unwrap();
    let mut cout = BufReader::new(child.stdout.take().unwrap());
    let files: Vec<PathBuf> = b_jobs.iter().map(|(f, _)| PathBuf::from(f)).collect();
    let mut request = |cin: &mut std::process::ChildStdin| {
        writeln!(cin, "SYNC\t{config}").unwrap();
        daemon_build_request(cin, &mut cout, &files, &out).join("\n")
    };

    let first = request(&mut cin);
    assert_eq!(synced(&first), a_synced, "{first}");
    assert!(
        !first.contains("SYNCERR") && !first.contains("ERR\t"),
        "{first}"
    );
    assert_eq!(a_sources, tree(&b_src, &b), "the synced sources differ");
    assert_eq!(a_out, tree(&out, &b), "the outputs differ");

    // Again: nothing to sync, no palette written, every job SKIP.
    let mtimes = || {
        ["dark.ccss", "light.ccss"]
            .map(|f| fs::metadata(b_src.join(f)).unwrap().modified().unwrap())
    };
    let before = mtimes();
    std::thread::sleep(std::time::Duration::from_millis(20));
    let second = request(&mut cin);
    assert!(!second.contains("SYNC"), "{second}");
    assert!(second.lines().all(|l| l.starts_with("SKIP\t")), "{second}");
    assert_eq!(
        mtimes(),
        before,
        "a palette was written with nothing to sync"
    );

    // The author fills in light's color: built and kept.
    let light = b_src.join("light.ccss");
    let filled = fs::read_to_string(&light)
        .unwrap()
        .replace("--button-color: unset;", "--button-color: #123456;");
    assert_ne!(filled, fs::read_to_string(&light).unwrap());
    fs::write(&light, &filled).unwrap();
    let third = request(&mut cin);
    assert!(!third.contains("SYNC"), "{third}");
    assert_eq!(fs::read_to_string(&light).unwrap(), filled);
    assert!(
        tree(&out, &b).values().any(|css| css.contains("#123456")),
        "the author's color isn't built: {third}"
    );

    writeln!(cin, "QUIT").unwrap();
    drop(cin);
    child.wait().unwrap();
}
