//! `ccss.json`'s `"inline": "injected"`: a production build writes the value of an `@inject`
//! variable that every theme sets alike where the variable would be read.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const CARD: &str = ".card { @inject { background; color; } } .tag { background: var(--accent); }";
const THEMES: &str = "@palette[light] { --accent: red; --card-background: var(--accent); --card-color: black; }
@palette[dark] { --accent: blue; --card-background: var(--accent); --card-color: white; }";

/// A project of `card.ccss`, `theme.ccss` and a `ccss.json`, built by `mode` with `flags`. Returns
/// what the build said, and its whole sheet, or in dev the files' own.
fn built(name: &str, config: &str, mode: &str, flags: &[&str]) -> (String, String) {
    let dir: PathBuf = std::env::temp_dir().join(format!("ccss-inline-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let (src, out) = (dir.join("src"), dir.join("out"));
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("ccss.json"), config).unwrap();
    fs::write(src.join("card.ccss"), CARD).unwrap();
    fs::write(src.join("theme.ccss"), THEMES).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_ccss"))
        .args([mode, "--src-dir", src.to_str().unwrap(), "--prefix", "x"])
        .args(flags)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let job = |f: &str| format!("{}\t{}\n", src.join(f).display(), out.display());
    child.stdin.take().unwrap().write_all((job("card.ccss") + &job("theme.ccss")).as_bytes()).unwrap();
    let said = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
    let read = |f: &str| fs::read_to_string(Path::new(&out).join(f)).unwrap_or_default();
    let css = match flags.contains(&"--dev") {
        true => read("card.utilities.css") + &read("theme.utilities.css"),
        false => read("ccss.css"),
    };
    let _ = fs::remove_dir_all(&dir);
    (said, css)
}

/// `.card` and `.tag` share a class, and the themes keep what they set apart.
fn inlined(css: &str) {
    assert_eq!(css.matches("background:var(--accent)").count(), 1, "one class for both: {css}");
    assert!(!css.contains("--card-background"), "{css}");
    assert!(css.contains("color:var(--card-color)") && css.contains("--card-color:black") && css.contains("--card-color:white"), "{css}");
}

#[test]
fn a_production_build_writes_the_value_and_leaves_the_variable_out() {
    let (said, css) = built("on", r#"{ "inline": "injected" }"#, "--build", &[]);
    assert!(!said.contains("ERR"), "{said}");
    inlined(&css);
}

#[test]
fn so_does_a_batch_scoped_or_global() {
    for (name, config, flags) in [
        ("scoped", r#"{ "inline": "injected", "resolution": "scoped" }"#, &[][..]),
        ("global", r#"{ "inline": "injected" }"#, &["--global"]),
    ] {
        let (said, css) = built(name, config, "--batch", flags);
        assert!(!said.contains("ERR"), "{said}");
        inlined(&css);
    }
}

#[test]
fn dev_and_a_build_without_the_setting_keep_the_variable() {
    for (name, config, flags) in [("dev", r#"{ "inline": "injected" }"#, &["--dev"][..]), ("off", "{}", &[])] {
        let (said, css) = built(name, config, "--build", flags);
        assert!(!said.contains("ERR"), "{said}");
        assert_eq!(css.matches("--card-background").count(), 3, "{name}: {css}");
    }
}

#[test]
fn a_value_it_doesnt_take_fails_the_build() {
    for mode in ["--build", "--batch"] {
        let (said, _) = built(&format!("bad{mode}"), r#"{ "inline": true }"#, mode, &[]);
        assert!(said.contains(r#"'inline' must be "none" or "injected""#), "{mode}: {said}");
    }
}
