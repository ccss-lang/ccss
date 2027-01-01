//! The class names of a `"resolution": "scoped"` project (`crate::scoped`): two files may each have a
//! class of one name, and each file's rules and class lists have its own.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A scoped project named `demo` with `files` in `src`, in a folder named `name`.
fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ccss_scoped_{name}_{}", std::process::id()));
    fs::remove_dir_all(&dir).ok();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("package.json"), r#"{ "name": "demo" }"#).unwrap();
    fs::write(dir.join("ccss.json"), r#"{ "resolution": "scoped" }"#).unwrap();
    for (file, text) in files {
        fs::write(dir.join("src").join(file), text).unwrap();
    }
    dir
}

/// Every file of the project built by `--batch` into `dir/dev` or `dir/prod`.
fn built(dir: &Path, dev: bool) -> PathBuf {
    let out = dir.join(if dev { "dev" } else { "prod" });
    let mut files: Vec<PathBuf> = fs::read_dir(dir.join("src")).unwrap().map(|e| e.unwrap().path()).collect();
    files.sort();
    let jobs: String = files.iter().map(|f| format!("{}\t{}\n", f.display(), out.display())).collect();
    let mut child = Command::new(env!("CARGO_BIN_EXE_ccss"))
        .args(if dev { &["--batch", "--dev"][..] } else { &["--batch", "--prefix", ""] })
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(jobs.as_bytes()).unwrap();
    let said = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
    assert!(said.lines().all(|line| line.starts_with("OK\t")), "{said}");
    out
}

/// A file's text, each run of white space one space.
fn flat(path: &Path) -> String {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The classes of a static export.
fn classes(ts: &Path, export: &str) -> Vec<String> {
    let text = flat(ts);
    let (_, rest) = text.split_once(&format!("export const {export} = \"")).unwrap_or_else(|| panic!("{export}: {text}"));
    rest[..rest.find('"').unwrap()].split(' ').map(str::to_string).collect()
}

fn class(ts: &Path, export: &str) -> String {
    let all = classes(ts, export);
    assert_eq!(all.len(), 1, "{all:?}");
    all.into_iter().next().unwrap()
}

const CARD: &str = ".title { color: red; .icon { margin: 1px; } &:has(.icon) { gap: 1px; } }\n.icon { width: 1px; }\n";
const DIALOG: &str = ".title { color: lime; .icon { margin: 2px; } &:has(.icon) { gap: 1px; } }\n.icon { width: 2px; }\n";

#[test]
fn two_files_classes_of_one_name_are_two_in_dev() {
    let out = built(&project("dev", &[("card.ccss", CARD), ("dialog.ccss", DIALOG)]), true);
    let mut named = Vec::new();
    for (file, color, px) in [("card", "red", 1), ("dialog", "lime", 2)] {
        let ts = out.join(format!("{file}.ts"));
        let (title, icon) = (class(&ts, "titleStyles"), class(&ts, "iconStyles"));
        assert!(title.starts_with("title_") && icon.starts_with("icon_"), "{title} {icon}");
        assert_eq!(title["title".len()..], icon["icon".len()..], "one tag a file");
        let css = flat(&out.join(format!("{file}.utilities.css")));
        for rule in [
            format!(".{title} {{ color: {color}; }}"),
            format!(".{icon} {{ width: {px}px; }}"),
            format!(".{title} .{icon} {{ margin: {px}px; }}"),
            format!(".{title}:has(.{icon}) {{ gap: 1px; }}"),
        ] {
            assert!(css.contains(&rule), "{rule} in {css}");
        }
        assert!(!css.contains(".title ") && !css.contains(".icon "), "{css}");
        named.push(title);
    }
    assert_ne!(named[0], named[1]);
}

#[test]
fn two_files_classes_of_one_name_are_two_in_production() {
    let out = built(&project("prod", &[("card.ccss", CARD), ("dialog.ccss", DIALOG)]), false);
    let css = flat(&out.join("ccss.css"));
    let mut anchors = Vec::new();
    for (file, px) in [("card", 1), ("dialog", 2)] {
        let ts = out.join(format!("{file}.ts"));
        let (titles, icons) = (classes(&ts, "titleStyles"), classes(&ts, "iconStyles"));
        // the nested rule and the `:has()` one name classes of this file's lists
        let both = |rule: &dyn Fn(&str, &str) -> String| {
            titles.iter().flat_map(|t| icons.iter().map(move |i| (t.clone(), i.clone()))).find(|(t, i)| css.contains(&rule(t, i)))
        };
        let nested = both(&|t, i| format!(".{t} .{i}{{margin:{px}px}}"));
        let has = both(&|t, i| format!(".{t}:has(.{i}){{gap:1px}}"));
        assert!(nested.is_some() && has.is_some(), "{file}: {titles:?} {icons:?} in {css}");
        anchors.push((nested, has));
    }
    let (card, dialog) = (&anchors[0], &anchors[1]);
    assert!(card.0 != dialog.0 && card.1 != dialog.1, "{anchors:?}");
}

/// A class an `@import` brings has the name of the file it's from, in `@compose` and in a selector;
/// of two of one name, the later import's; the file's own before either. One no file of these has
/// stays as it's written.
#[test]
fn a_selector_names_the_files_own_classes_and_its_imports() {
    let page = "@import './card.ccss';\n@import './dialog.ccss';\n\
                .page { @compose { title; } .icon { top: 1px; } .title & { top: 2px; } .dark & { top: 3px; } }\n\
                .own { top: 4px; }\n.own::after, .elsewhere { top: 5px; }\n\
                @media (min-width: 1px) { .own svg { top: 6px; } .icon svg { top: 7px; } }\n";
    let out = built(&project("imports", &[("card.ccss", CARD), ("dialog.ccss", DIALOG), ("page.ccss", page)]), true);
    let (title, icon) = (class(&out.join("dialog.ts"), "titleStyles"), class(&out.join("dialog.ts"), "iconStyles"));
    let list = classes(&out.join("page.ts"), "pageStyles");
    let own = class(&out.join("page.ts"), "ownStyles");
    assert_eq!(list[0], title);
    let page = &list[1];
    let css = flat(&out.join("page.utilities.css"));
    for rule in [
        format!(".{page} .{icon} {{ top: 1px; }}"),
        format!(".{title} .{page} {{ top: 2px; }}"),
        format!(".dark .{page} {{ top: 3px; }}"),
        format!(".{own}::after, .elsewhere {{ top: 5px; }}"),
        format!(".{own} svg {{ top: 6px; }}"),
        format!(".{icon} svg {{ top: 7px; }}"),
    ] {
        assert!(css.contains(&rule), "{rule} in {css}");
    }
}

#[test]
fn a_variants_classes_have_the_files_tag() {
    let button = ".button { @variants { size { l { gap: 1px; &:hover { gap: 2px; } } } tone { q { top: 0; } } \
                  @compound { size[l], tone[q] { top: 1px; } } } }\n";
    let out = built(&project("variants", &[("button.ccss", button)]), true);
    let ts = flat(&out.join("button.ts"));
    let tag = ts.split_once("base: \"button_").expect("a base").1.split('"').next().unwrap().to_string();
    assert!(ts.contains(&format!("l: \"button--size-l_{tag}\"")), "{ts}");
    let css = flat(&out.join("button.utilities.css"));
    assert!(css.contains(&format!(".button--size-l_{tag}:hover {{ gap: 2px; }}")), "{css}");
    let compound = ts.split_once("add: \"").expect("a compound").1.split('"').next().unwrap().to_string();
    assert!(compound.ends_with(&format!("_{tag}")) && css.contains(&format!(".{compound} {{ top: 1px; }}")), "{compound}: {css}");
}

/// A name comes from the package and the file's path in it: the same wherever the project is, and
/// from a compile of one file.
#[test]
fn a_name_is_the_same_on_another_machine_and_from_one_file() {
    let files = [("card.ccss", CARD)];
    let (one, other) = (project("here", &files), project("there", &files));
    let title = class(&built(&one, true).join("card.ts"), "titleStyles");
    assert_eq!(class(&built(&other, true).join("card.ts"), "titleStyles"), title);
    let alone = one.join("alone");
    let status = Command::new(env!("CARGO_BIN_EXE_ccss"))
        .arg(one.join("src/card.ccss"))
        .args(["--dev", "--out-dir"])
        .arg(&alone)
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(class(&alone.join("card.ts"), "titleStyles"), title);
    // another package's file at the same path
    fs::write(other.join("package.json"), r#"{ "name": "other" }"#).unwrap();
    assert_ne!(class(&built(&other, true).join("card.ts"), "titleStyles"), title);
}
