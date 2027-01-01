//! A block's last declaration, and the last item of a `@compose` or `@inject` list, may leave out
//! its `;`, as a CSS block's last declaration may. The cases are in tests/fixtures/last-semicolon,
//! which lang-ccss's and ccss-theme's tests read too; tree-sitter-ccss is checked against them by
//! hand (it has no tests that run here).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const CASES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/last-semicolon");

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ccss_last_semicolon_{name}_{}", std::process::id()));
    fs::remove_dir_all(&dir).ok();
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// The cases, sorted by name: each path and its text.
fn cases() -> Vec<(PathBuf, String)> {
    let mut paths: Vec<PathBuf> = fs::read_dir(CASES)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "ccss"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty());
    paths
        .into_iter()
        .map(|p| {
            let text = fs::read_to_string(&p).unwrap();
            (p, text)
        })
        .collect()
}

/// What compiling `file` writes to `out`, every file by name, after a clean `out`; `None` and the
/// stderr when it fails.
fn compile(file: &Path, out: &Path, dev: bool) -> Result<Vec<(String, String)>, String> {
    fs::remove_dir_all(out).ok();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ccss"));
    cmd.arg(file).args(["--out-dir", out.to_str().unwrap()]);
    if dev {
        cmd.arg("--dev");
    }
    let result = cmd.output().unwrap();
    let stderr = String::from_utf8_lossy(&result.stderr).to_string();
    if !result.status.success() || !stderr.is_empty() {
        return Err(stderr);
    }
    let mut files: Vec<(String, String)> = fs::read_dir(out)
        .unwrap()
        .map(|e| {
            let path = e.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            (name, fs::read_to_string(&path).unwrap())
        })
        .collect();
    files.sort();
    Ok(files)
}

/// Each case compiles, in dev and in production, with no warning, to what its formatted copy
/// compiles to, the copy having every `;` written; and formatting the copy changes nothing.
#[test]
fn each_case_compiles_as_its_copy_with_every_semicolon() {
    let dir = temp_dir("cases");
    for (path, text) in cases() {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let formatted = ccss_compiler::format::format_ccss(&text)
            .unwrap_or_else(|e| panic!("{name}: the formatter refused it: {e}"));
        assert_ne!(formatted, text, "{name}: the formatter wrote it as it was");
        assert_eq!(
            ccss_compiler::format::format_ccss(&formatted).unwrap(),
            formatted,
            "{name}: formatting the copy changed it"
        );
        // Both are compiled from the same path, so that nothing written can differ by it.
        let file = dir.join(&name);
        let out = dir.join("out");
        for dev in [true, false] {
            fs::write(&file, &text).unwrap();
            let written = compile(&file, &out, dev).unwrap_or_else(|e| panic!("{name}: {e}"));
            fs::write(&file, &formatted).unwrap();
            let copy = compile(&file, &out, dev).unwrap_or_else(|e| panic!("{name} copy: {e}"));
            assert_eq!(written, copy, "{name}, dev {dev}");
        }
    }
}

/// The compiler's error for `src`: its place and its message.
fn error(name: &str, src: &str) -> (Option<(usize, usize)>, String) {
    let dir = temp_dir(name);
    let file = dir.join("a.ccss");
    fs::write(&file, src).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ccss"))
        .arg(&file)
        .output()
        .unwrap();
    assert!(!out.status.success(), "{name}: it compiled");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let line = stderr
        .lines()
        .find_map(|l| l.strip_prefix("error: "))
        .unwrap_or_else(|| panic!("{stderr}"));
    let (_, place, message) = ccss_compiler::diag::read(line).unwrap_or_else(|| panic!("{line}"));
    (place, message.to_string())
}

/// Only the last may leave out its `;`: one missing between two declarations, the second the
/// last, or between two items of a list, is an error. A list's is said at the item whose `;` is
/// missing.
#[test]
fn a_semicolon_between_two_is_still_needed() {
    assert_eq!(
        error("between", ".a {\n  color: red\n  background: blue\n}\n"),
        (
            Some((3, 3)),
            "a `;` is missing before `background`: declarations are separated by `;`".to_string()
        )
    );
    let (place, _) = error(
        "compose",
        ".b { color: red; }\n.c { color: blue; }\n.a { @compose { b c } }\n",
    );
    assert_eq!(place, Some((3, 17)));
    let (place, _) = error("inject", ".a { @inject { color background } }\n");
    assert_eq!(place, Some((1, 16)));
}

/// A top-level CSS rule's last declaration too. tree-sitter-ccss reads no top-level rule but a
/// class's, so this one isn't among the shared cases.
#[test]
fn a_top_level_css_rules_last_declaration() {
    let dir = temp_dir("css_rule");
    let file = dir.join("a.ccss");
    fs::write(&file, "body > .x { color: red }\n").unwrap();
    let files = compile(&file, &dir.join("out"), true).unwrap();
    let (_, css) = files
        .iter()
        .find(|(name, _)| name.ends_with(".utilities.css"))
        .unwrap();
    assert!(css.contains("body > .x {\n  color: red;\n}"), "{css}");
}

/// A `//` comment can start only after a `;`, `{` or `}`, so one after a value whose `;` isn't
/// written is an error at its `//`: on the value's line or a later one, a block's last value too,
/// a theme block's, a list's last item. A `/* */` comment after the last value is a comment
/// (comments.ccss).
#[test]
fn a_line_comment_after_a_value_with_no_semicolon_is_an_error() {
    let message = "a `//` comment can start only after a `;`, `{` or `}`, on that line or a \
                   later one: a declaration's goes after its `;`";
    for (name, src, place) in [
        ("last", ".a {\n  color: red // the brand\n}\n", (2, 14)),
        (
            "last_own_line",
            ".a {\n  color: red\n  // the brand\n}\n",
            (3, 3),
        ),
        (
            "between",
            ".a {\n  color: red // note\n  background: blue;\n}\n",
            (2, 14),
        ),
        (
            "theme",
            "@palette[dark] {\n  --fg: white // the brand\n}\n",
            (2, 15),
        ),
        (
            "compose",
            ".b { color: red; }\n.a {\n  @compose { b // c\n  }\n}\n",
            (3, 16),
        ),
    ] {
        assert_eq!(
            error(name, src),
            (Some(place), message.to_string()),
            "{name}"
        );
    }
}
