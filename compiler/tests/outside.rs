//! Classes of a project's reference sheets in `@compose` (`crate::outside`): taken by value, so the
//! sheet itself is never written and its classes aren't exported; settled as any composed class is;
//! in scoped files with no `@import`; and, where one can't be taken, an error at its name.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

/// Utilities as Tailwind writes them, and a library's component.
const LIB: &str = r#"@layer components, utilities;
@layer utilities {
  .p-2 { padding: 8px; }
  .p-4 { padding: 16px; }
  .w-1\/2 { width: 50%; }
  .hover\:underline { &:hover { @media (hover: hover) { text-decoration-line: underline; } } }
  .space-y-2 { :where(& > :not(:last-child)) { margin-block-end: 8px; } }
  .unused { color: teal; }
}
@layer components {
  .btn { color: red; padding: 1px; }
  .btn:hover { color: blue; }
  .dark .btn, a.btn { color: white; }
  .btn > svg { width: 1em; }
  @media (min-width: 40rem) { .btn { gap: 2px; } }
}
.applied { @apply p-2; }
.empty {}
"#;

/// A project whose `ccss.json` is `{ "references": ["./lib.css"], <more> }`, with `files` in `src`.
fn project(name: &str, more: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ccss_outside_{name}_{}", std::process::id()));
    fs::remove_dir_all(&dir).ok();
    fs::create_dir_all(dir.join("src")).unwrap();
    let dir = fs::canonicalize(&dir).unwrap();
    fs::write(dir.join("ccss.json"), format!(r#"{{ "references": ["./lib.css"]{more} }}"#)).unwrap();
    fs::write(dir.join("lib.css"), LIB).unwrap();
    for (file, text) in files {
        fs::write(dir.join("src").join(file), text).unwrap();
    }
    dir
}

/// `mode` (`--build`, or `--batch`, which resolves scoped) over every file of the project, into
/// `dir/out`: its lines, the project's folder left out of them.
fn run(dir: &Path, mode: &str, dev: bool) -> Vec<String> {
    let (src, out) = (dir.join("src"), dir.join("out"));
    fs::remove_dir_all(&out).ok();
    let mut files: Vec<PathBuf> = fs::read_dir(&src).unwrap().map(|e| e.unwrap().path()).collect();
    files.sort();
    let jobs: String = files.iter().map(|f| format!("{}\t{}\n", f.display(), out.display())).collect();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ccss"));
    cmd.arg(mode);
    if mode == "--build" {
        cmd.arg("--src-dir").arg(&src);
    }
    match dev {
        true => cmd.arg("--dev"),
        false => cmd.args(["--prefix", "p", "--sheet-out"]).arg(&out),
    };
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(jobs.as_bytes()).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let within = format!("{}/", dir.display());
    String::from_utf8(output.stdout).unwrap().replace(&within, "").lines().map(String::from).collect()
}

/// [`run`], with no error.
fn built(dir: &Path, mode: &str, dev: bool) {
    let lines = run(dir, mode, dev);
    assert!(lines.iter().all(|l| l.starts_with("OK") || l.starts_with("LEFT")), "{lines:?}");
}

/// The errors [`run`] says of `file`: its own, or the whole project's.
fn errors(dir: &Path, mode: &str, file: &str) -> Vec<String> {
    let start = format!("ERR\tsrc/{file}\t");
    let lines = run(dir, mode, true);
    let line = lines
        .iter()
        .find_map(|l| l.strip_prefix("FAILED\t").or(l.strip_prefix(&start)))
        .unwrap_or_else(|| panic!("{lines:?}"));
    line.split('\t').map(String::from).collect()
}

fn read(dir: &Path, file: &str) -> String {
    fs::read_to_string(dir.join("out").join(file)).unwrap_or_else(|e| panic!("{file}: {e}"))
}

/// `text` with every run of white space one space.
fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The class string a file's module exports as `name`.
fn string(dir: &Path, file: &str, name: &str) -> String {
    let ts = read(dir, file);
    let start = format!("export const {name} = \"");
    ts.split(&start).nth(1).and_then(|s| s.split('"').next()).unwrap_or_else(|| panic!("{ts}")).to_string()
}

#[test]
fn a_composed_class_brings_its_rules_and_no_others() {
    let card = ".card { @compose { btn; w-1/2; hover:underline; space-y-2; } top: 0; }\n";
    let dir = project("value", "", &[("card.ccss", card)]);

    built(&dir, "--build", true);
    let classes = string(&dir, "card.ts", "cardStyles");
    let classes: Vec<&str> = classes.split(' ').collect();
    assert_eq!(classes.len(), 5, "{classes:?}");
    assert_eq!((classes[0], classes[3], classes[4]), ("ref--btn", "ref--space-y-2", "card"));
    let (half, underline) = (classes[1], classes[2]);
    assert!(half.starts_with("ref--w-1_2-") && underline.starts_with("ref--hover_underline-"), "{classes:?}");
    let css = flat(&read(&dir, "card.utilities.css"));
    for rule in [
        ".ref--btn { color: red; padding: 1px; }".to_string(),
        ".ref--btn:hover { color: blue; }".to_string(),
        ".dark .ref--btn { color: white; }".to_string(),
        "a.ref--btn { color: white; }".to_string(),
        ".ref--btn > svg { width: 1em; }".to_string(),
        "@media (min-width: 40rem) { .ref--btn { gap: 2px; } }".to_string(),
        format!(".{half} {{ width: 50%; }}"),
        format!("@media (hover: hover) {{ .{underline}:hover {{ text-decoration-line: underline; }} }}"),
        ":where(.ref--space-y-2 > :not(:last-child)) { margin-block-end: 8px; }".to_string(),
    ] {
        assert!(css.contains(&rule), "no `{rule}` in {css}");
    }
    // not exported, and nothing of the sheet but the classes composed
    for file in ["card.ts", "card.d.ts"] {
        assert_eq!(read(&dir, file).matches("export ").count(), 1, "{}", read(&dir, file));
    }
    assert!(!css.contains("unused") && !css.contains("teal") && !css.contains("p-2"), "{css}");

    built(&dir, "--build", false);
    assert_eq!(read(&dir, "card.ts").matches("export ").count(), 1);
    let css = read(&dir, "ccss.css");
    assert!(!css.contains("ref--") && !css.contains("teal"), "{css}");
    for part in ["width:50%", "text-decoration-line:underline", "margin-block-end:8px", "gap:2px", "color:#00f"] {
        assert!(css.contains(part), "no `{part}` in {css}");
    }
}

/// Two files that compose one class each write its rules, so each works on a page without the
/// other; in production it's one class.
#[test]
fn each_file_writes_the_classes_it_composes() {
    let files = [("a.ccss", ".a { @compose { p-2; } }\n"), ("b.ccss", ".b { @compose { p-2; a; } }\n")];
    let dir = project("files", "", &files);
    built(&dir, "--build", true);
    for file in ["a.utilities.css", "b.utilities.css"] {
        assert!(flat(&read(&dir, file)).contains(".ref--p-2 { padding: 8px; }"), "{file}");
    }
    built(&dir, "--build", false);
    assert_eq!(read(&dir, "ccss.css").matches("padding:8px").count(), 1);
    assert_eq!(string(&dir, "a.ts", "aStyles"), string(&dir, "b.ts", "bStyles"));
}

/// The class listed later wins, whatever the sheet's order, through a composer in another file too.
#[test]
fn the_class_listed_later_wins() {
    let files = [
        ("a.ccss", ".up { @compose { p-2; p-4; } }\n.down { @compose { p-4; p-2; } }\n"),
        ("b.ccss", ".back { @compose { up; p-2; } }\n"),
    ];
    let dir = project("later", "", &files);
    built(&dir, "--build", true);
    let css = flat(&read(&dir, "a.utilities.css"));
    assert!(css.contains(".up { padding: 16px; }"), "{css}");
    assert!(css.contains(".down { padding: 8px; }"), "{css}");
    // over `.up`'s, which `.back`'s element matches too, whichever sheet loads first
    let css = flat(&read(&dir, "b.utilities.css"));
    assert!(css.contains(".back { padding: 8px; }"), "{css}");

    built(&dir, "--build", false);
    let css = read(&dir, "ccss.css");
    for (file, name, value) in [("a.ts", "upStyles", 16), ("a.ts", "downStyles", 8), ("b.ts", "backStyles", 8)] {
        let class = string(&dir, file, name);
        assert!(css.contains(&format!(".{class}{{padding:{value}px}}")), "{name} is `{class}`: {css}");
    }
}

/// A state block's `@compose` copies declarations, so it takes a class that is only those.
#[test]
fn a_state_block_takes_a_class_of_declarations_alone() {
    let card = ".card {\n  &:hover { @compose { p-2; } }\n  &:focus { @compose { btn; } }\n}\n";
    let dir = project("state", "", &[("card.ccss", card)]);
    assert_eq!(
        errors(&dir, "--build", "card.ccss"),
        ["src/card.ccss:3:24: 'btn', from the reference sheet './lib.css', can't be composed here: in \
          a state block, a nested rule or an at-rule block, @compose copies a class's declarations, \
          and this one has states, at-rules or nested rules too; compose it in the class's own \
          @compose"]
    );
    fs::write(dir.join("src/card.ccss"), ".card { &:hover { @compose { p-2; } } }\n").unwrap();
    built(&dir, "--build", true);
    assert!(flat(&read(&dir, "card.utilities.css")).contains(".card:hover { padding: 8px; }"));
    assert_eq!(string(&dir, "card.ts", "cardStyles"), "card");
}

#[test]
fn a_class_that_cant_be_taken_is_an_error_at_its_name() {
    let dir = project("cant", "", &[("card.ccss", ".card {\n  @compose { applied; empty; p-3; }\n}\n")]);
    let cant = "from the reference sheet './lib.css', can't be composed";
    assert_eq!(
        errors(&dir, "--build", "card.ccss"),
        [
            format!("src/card.ccss:2:14: 'applied', {cant}: it has `@apply p-2`, which a ccss class can't hold"),
            format!("src/card.ccss:2:23: 'empty', {cant}: it has no declarations"),
        ]
    );
    // a name in no sheet is unknown, and the name ccss gives a class is no class's
    fs::write(dir.join("src/card.ccss"), ".card { @compose { p-2; p-3; ref--p-4; } }\n").unwrap();
    let unknown = errors(&dir, "--build", "card.ccss");
    assert_eq!(unknown.len(), 2, "{unknown:?}");
    for (error, name) in unknown.iter().zip(["p-3", "ref--p-4"]) {
        assert!(error.contains(&format!("unknown composed class '{name}' in '.card'. It is not")), "{error}");
        assert!(error.ends_with("or a reference sheet."), "{error}");
    }
}

/// A project's class can share an outside class's name until the project composes it: then it's an
/// error naming both, said where it's composed.
#[test]
fn a_name_the_project_has_too_is_an_error_once_composed() {
    let files = [("card.ccss", ".card { color: red; }\n"), ("p.ccss", ".p-2 { color: red; }\n")];
    let dir = project("clash", "", &files);
    built(&dir, "--build", true);
    fs::write(dir.join("src/card.ccss"), ".card { @compose { p-2; } }\n").unwrap();
    let said = |place: &str| {
        format!(
            "src/card.ccss:1:20: 'p-2' names two classes: the project's, in {place}, and one in \
             the reference sheet './lib.css', which composing it uses; give the project's another name"
        )
    };
    assert_eq!(errors(&dir, "--build", "card.ccss"), [said("src/p.ccss")]);

    // Scoped, the project's is one the file has or imports.
    built(&dir, "--batch", true);
    fs::write(dir.join("src/card.ccss"), "@import \"./p.ccss\"; .card { @compose { p-2; } }\n").unwrap();
    let scoped = errors(&dir, "--batch", "card.ccss");
    assert_eq!(scoped, [said("a file this one imports").replace(":1:20:", ":1:40:")]);
    fs::write(dir.join("src/card.ccss"), ".card { @compose { p-2; } } .p-2 { top: 0; }\n").unwrap();
    assert_eq!(errors(&dir, "--batch", "card.ccss"), [said("this file")]);
}

/// A scoped file composes an outside class with no `@import`, and a file it imports can too.
#[test]
fn a_scoped_file_needs_no_import() {
    let files = [
        ("a.ccss", "@import \"./b.ccss\";\n.a { @compose { p-2; b; } }\n"),
        ("b.ccss", ".b { @compose { p-4; } }\n"),
    ];
    let dir = project("scoped", r#", "resolution": "scoped""#, &files);
    built(&dir, "--batch", true);
    // a file's own classes end with its tag; an outside one's name is the same in every file
    let list = string(&dir, "a.ts", "aStyles");
    let [p_2, p_4, b, a] = list.split(' ').collect::<Vec<_>>()[..] else { panic!("{list}") };
    assert_eq!([p_2, p_4, &b[..2], &a[..2]], ["ref--p-2", "ref--p-4", "b_", "a_"]);
    let css = flat(&read(&dir, "a.utilities.css"));
    assert!(css.contains(".ref--p-2 { padding: 8px; }"), "{css}");
    assert!(css.contains(&format!(".{a} {{ padding: 16px; }}")), "{css}");
    built(&dir, "--batch", false);
    assert_eq!(string(&dir, "a.ts", "aStyles"), string(&dir, "b.ts", "bStyles"));
}

/// The dev server's daemon composes a sheet's classes, and follows a change to the sheet at its
/// next request.
#[test]
fn the_daemon_follows_a_change_to_a_sheet() {
    let dir = project("daemon", "", &[("card.ccss", ".card { @compose { p-2; } }\n")]);
    let mut daemon = Command::new(env!("CARGO_BIN_EXE_ccss"))
        .args(["--daemon", "--dev", "--src-dir"])
        .arg(dir.join("src"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = daemon.stdin.take().unwrap();
    let mut stdout = BufReader::new(daemon.stdout.take().unwrap()).lines();
    let mut request = || {
        writeln!(stdin, "{}\t{}\nEND", dir.join("src/card.ccss").display(), dir.join("out").display()).unwrap();
        let lines: Vec<String> = stdout.by_ref().map(Result::unwrap).take_while(|l| l != "DONE").collect();
        assert!(lines.iter().all(|l| !l.starts_with("ERR")), "{lines:?}");
        flat(&read(&dir, "card.utilities.css"))
    };
    assert!(request().contains(".ref--p-2 { padding: 8px; }"));
    let sheet = dir.join("lib.css");
    fs::write(&sheet, LIB.replace("padding: 8px", "padding: 9px")).unwrap();
    let later = SystemTime::now() + Duration::from_secs(5);
    fs::File::options().write(true).open(&sheet).unwrap().set_modified(later).unwrap();
    assert!(request().contains(".ref--p-2 { padding: 9px; }"));
    drop(stdin);
    daemon.wait().unwrap();
}
