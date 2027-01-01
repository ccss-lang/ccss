//! The whole-tree production output (`--build` / `--batch` with `--sheet-out`): short names after
//! a prefix, one sheet with every rule once, and each file's list of the shared sheets it needs.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ccss-prod-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Runs `ccss <mode> <args>` with one job per `(input, out dir)`; returns (success, stdout, stderr).
fn run(mode: &str, args: &[&str], jobs: &[(&Path, &Path)]) -> (bool, String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ccss"))
        .arg(mode)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run ccss");
    let input: String = jobs.iter().map(|(i, o)| format!("{}\t{}\n", i.display(), o.display())).collect();
    // A build that refuses its flags (`--app-layer p`) exits before it reads its jobs, maybe
    // before they're written: their pipe is then closed, and that's not the test's failure.
    match child.stdin.as_mut().unwrap().write_all(input.as_bytes()) {
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {}
        written => written.unwrap(),
    }
    let out = child.wait_with_output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

fn read(p: &Path) -> String {
    fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

#[test]
fn a_whole_build_writes_every_rule_once_with_short_names() {
    let dir = temp_dir("whole");
    fs::write(dir.join("a.ccss"), ".a { color: red; padding: 1px; }").unwrap();
    fs::write(dir.join("b.ccss"), ".b { color: red; margin: 2px; }").unwrap();
    let out = dir.join("out");
    let sheet = dir.join("sheet");
    let (ok, stdout, stderr) = run(
        "--build",
        &["--src-dir", dir.to_str().unwrap(), "--sheet-out", sheet.to_str().unwrap(), "--prefix", "lib_"],
        &[(&dir.join("a.ccss"), &out), (&dir.join("b.ccss"), &out)],
    );
    assert!(ok && !stdout.contains("ERR"), "{stdout}{stderr}");
    let order = read(&sheet.join("ccss.layers.css"));
    assert!(order.starts_with("@layer base,lib_.") && order.ends_with(';'), "the app's layer, then the prefix: {order}");

    for stem in ["a", "b"] {
        let ts = read(&out.join(format!("{stem}.ts")));
        let list = ts.split(&format!("{stem}Styles = \"")).nth(1).and_then(|s| s.split('"').next()).unwrap();
        assert!(list.split(' ').all(|c| c.starts_with("lib_")), "{ts}");
        // The atom sheets it needs, by absolute path; each part starts with the layer order, so
        // it holds whichever sheet a page loads first.
        let sheets: Vec<String> = serde_json::from_str(&read(&out.join(format!("{stem}.sheets.json")))).unwrap();
        assert!(!sheets.is_empty() && sheets.iter().all(|s| Path::new(s).is_absolute()), "{sheets:?}");
        for part in sheets.iter().map(|s| read(Path::new(s))).chain([read(&out.join(format!("{stem}.utilities.css")))]) {
            assert!(part.is_empty() || part.starts_with(&order), "{part}");
        }
    }
    let whole = read(&sheet.join("ccss.css"));
    assert_eq!(whole.matches("color:red").count(), 1, "{whole}");
    assert_eq!(whole.matches(&order).count(), 1, "the whole sheet declares the order once: {whole}");
    // The map back to source names, for tools.
    let names: std::collections::BTreeMap<String, String> = serde_json::from_str(&read(&sheet.join("ccss.names.json"))).unwrap();
    assert!(names.keys().all(|k| k.starts_with("lib_")) && !names.is_empty(), "{names:?}");
}

/// A component composed from a file the build doesn't compile (scoped mode, an `@import` from
/// outside the jobs) keeps its class name: its rules are in that file's own sheet, by that name.
#[test]
fn a_class_defined_outside_the_build_keeps_its_name() {
    let dir = temp_dir("outside");
    fs::create_dir_all(dir.join("lib")).unwrap();
    fs::create_dir_all(dir.join("app")).unwrap();
    fs::write(dir.join("lib/x.ccss"), ".lib-x { color: red; & svg { fill: blue; } }").unwrap();
    fs::write(dir.join("app/a.ccss"), "@import '../lib/x.ccss';\n.a { @compose { lib-x; } margin: 0; }").unwrap();
    let out = dir.join("out");
    let sheet = dir.join("sheet");
    let (ok, stdout, stderr) = run(
        "--batch",
        &["--src-dir", dir.join("app").to_str().unwrap(), "--sheet-out", sheet.to_str().unwrap()],
        &[(&dir.join("app/a.ccss"), &out)],
    );
    assert!(ok && !stdout.contains("ERR"), "{stdout}{stderr}");
    let ts = read(&out.join("a.ts"));
    assert!(ts.contains("lib-x"), "the composed component's class keeps its name: {ts}");
    assert!(!read(&sheet.join("ccss.css")).contains("svg"), "its rules aren't this build's");
}

/// Without --prefix, names start with one hashed from the package's name, so a library and an
/// app built apart don't collide.
#[test]
fn the_default_prefix_comes_from_the_package_name() {
    let dir = temp_dir("package");
    fs::write(dir.join("package.json"), r#"{ "name": "@acme/ui" }"#).unwrap();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("src/a.ccss"), ".a { color: red; }").unwrap();
    let out = dir.join("out");
    let sheet = dir.join("sheet");
    let (ok, stdout, stderr) = run(
        "--build",
        &["--src-dir", dir.join("src").to_str().unwrap(), "--sheet-out", sheet.to_str().unwrap()],
        &[(&dir.join("src/a.ccss"), &out)],
    );
    assert!(ok && !stdout.contains("ERR"), "{stdout}{stderr}");
    let prefix = ccss_compiler::prod::default_prefix("@acme/ui");
    assert!(read(&out.join("a.ts")).contains(&format!("aStyles = \"{prefix}")), "{}", read(&out.join("a.ts")));
    assert!(read(&sheet.join("ccss.layers.css")).starts_with(&format!("@layer base,{prefix}.")));
}

#[test]
fn a_prefix_must_be_an_identifier() {
    let dir = temp_dir("prefix");
    fs::write(dir.join("a.ccss"), ".a { color: red; }").unwrap();
    let out = dir.join("out");
    let (ok, _, stderr) = run("--build", &["--src-dir", dir.to_str().unwrap(), "--prefix", "1x"], &[(&dir.join("a.ccss"), &out)]);
    assert!(!ok && stderr.contains("--prefix"), "{stderr}");
}

/// Atoms every class string holding one also holds become one class: `.a`'s padding
/// and margin, which `.b` doesn't share, are one rule; the color both use stays its own.
#[test]
fn atoms_always_used_together_are_one_class() {
    let dir = temp_dir("groups");
    fs::write(dir.join("a.ccss"), ".a { color: red; padding: 1px; margin: 0; }").unwrap();
    fs::write(dir.join("b.ccss"), ".b { color: red; }").unwrap();
    let out = dir.join("out");
    let sheet = dir.join("sheet");
    let (ok, stdout, stderr) = run(
        "--build",
        &["--src-dir", dir.to_str().unwrap(), "--sheet-out", sheet.to_str().unwrap(), "--prefix", "p"],
        &[(&dir.join("a.ccss"), &out), (&dir.join("b.ccss"), &out)],
    );
    assert!(ok && !stdout.contains("ERR"), "{stdout}{stderr}");
    let ts = read(&out.join("a.ts"));
    let list = ts.split("aStyles = \"").nth(1).and_then(|s| s.split('"').next()).unwrap();
    assert_eq!(list.split(' ').count(), 2, "the shared color and one group: {ts}");
    let whole = read(&sheet.join("ccss.css"));
    let rule = whole.split('}').find(|r| r.contains("padding:1px")).unwrap_or_else(|| panic!("{whole}"));
    assert!(rule.contains("margin:0"), "one rule holds the group's declarations: {whole}");
    assert!(!whole.split('}').find(|r| r.contains("color:red")).unwrap().contains("padding"), "{whole}");
}

/// The app's layer, `base`, opens every statement either build writes, so what an app puts in
/// `@layer base { … }` sits under every ccss rule whichever sheet loads first. Production leaves
/// its name alone; it can be renamed or turned off.
#[test]
fn the_apps_layer_comes_first_in_every_statement() {
    let dir = temp_dir("app-layer");
    fs::write(dir.join("a.ccss"), ".a { color: red; padding: 1px; }").unwrap();
    fs::write(dir.join("b.ccss"), ".b { color: red; &:hover { color: blue; } }").unwrap();
    let jobs_to = |out: &Path| -> Vec<(PathBuf, PathBuf)> { ["a", "b"].iter().map(|s| (dir.join(format!("{s}.ccss")), out.to_path_buf())).collect() };
    // each `@layer a,b;` statement, not the `@layer a { … }` blocks
    let statements = |css: &str| -> Vec<String> {
        css.match_indices("@layer ")
            .filter_map(|(i, _)| {
                let rest = &css[i..];
                let end = rest.find(['{', ';'])?;
                rest[end..].starts_with(';').then(|| rest[..end].to_string())
            })
            .collect()
    };
    let build = |extra: &[&str], tag: &str| -> (bool, String, PathBuf, PathBuf) {
        let out = dir.join(format!("out-{tag}"));
        let sheet = dir.join(format!("sheet-{tag}"));
        let mut args = vec!["--src-dir", dir.to_str().unwrap(), "--sheet-out", sheet.to_str().unwrap(), "--prefix", "p"];
        args.extend(extra);
        let jobs = jobs_to(&out);
        let jobs: Vec<(&Path, &Path)> = jobs.iter().map(|(i, o)| (i.as_path(), o.as_path())).collect();
        let (ok, stdout, stderr) = run("--build", &args, &jobs);
        (ok && !stdout.contains("ERR"), format!("{stdout}{stderr}"), out, sheet)
    };
    let parts = |out: &Path, sheet: &Path| -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(sheet).unwrap().filter_map(|e| {
            let p = e.unwrap().path();
            (p.extension().is_some_and(|x| x == "css")).then(|| read(&p))
        }).collect();
        v.extend(["a", "b"].iter().map(|s| read(&out.join(format!("{s}.utilities.css")))));
        v
    };

    // production, by default
    let (ok, log, out, sheet) = build(&[], "default");
    assert!(ok, "{log}");
    for css in parts(&out, &sheet) {
        for st in statements(&css) {
            assert!(st.starts_with("@layer base,p."), "{st}");
        }
    }
    assert!(!read(&sheet.join(ccss_compiler::prod::NAMES)).contains("base"), "the app's layer isn't renamed");

    // renamed, then none
    let (ok, log, out, sheet) = build(&["--app-layer", "app.reset"], "renamed");
    assert!(ok, "{log}");
    assert!(parts(&out, &sheet).iter().flat_map(|c| statements(c)).all(|st| st.starts_with("@layer app.reset,p.")));
    let (ok, log, out, sheet) = build(&["--no-app-layer"], "none");
    assert!(ok, "{log}");
    assert!(parts(&out, &sheet).iter().flat_map(|c| statements(c)).all(|st| st.starts_with("@layer p.")));

    // ccss's own layer, under any prefix, isn't the app's
    for bad in [["--app-layer", "p"], ["--app-layer", "ccss"]] {
        let (ok, log, _, _) = build(&bad, "bad");
        assert!(!ok && log.contains("--app-layer"), "{bad:?}: {log}");
    }

    // dev, and a file built alone
    let dev = dir.join("dev");
    let jobs = jobs_to(&dev);
    let jobs: Vec<(&Path, &Path)> = jobs.iter().map(|(i, o)| (i.as_path(), o.as_path())).collect();
    let (ok, stdout, stderr) = run("--build", &["--src-dir", dir.to_str().unwrap(), "--dev"], &jobs);
    assert!(ok && !stdout.contains("ERR"), "{stdout}{stderr}");
    for s in ["a", "b"] {
        let css = read(&dev.join(format!("{s}.utilities.css")));
        assert!(css.starts_with("@layer base,ccss."), "{css}");
    }
    let alone = dir.join("alone");
    let res = Command::new(env!("CARGO_BIN_EXE_ccss"))
        .args([dir.join("a.ccss").to_str().unwrap(), "--out-dir", alone.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(res.status.success(), "{}", String::from_utf8_lossy(&res.stderr));
    let css = read(&alone.join("a.utilities.css"));
    assert!(statements(&css).iter().all(|st| st.starts_with("@layer base,")) && !statements(&css).is_empty(), "{css}");
}


/// What's inside each `@layer <name> { … }` block of `css` (not the `@layer a, b;` statements, nor
/// a block of a layer under `name`), in order, one block a line.
fn in_layer(css: &str, name: &str) -> String {
    let open = format!("@layer {name}");
    let mut out = String::new();
    let mut rest = css;
    while let Some(i) = rest.find(&open) {
        let after = &rest[i + open.len()..];
        let Some(body) = after.trim_start().strip_prefix('{') else {
            rest = after;
            continue;
        };
        let mut depth = 1;
        let end = body
            .char_indices()
            .find(|&(_, c)| {
                depth += match c {
                    '{' => 1,
                    '}' => -1,
                    _ => 0,
                };
                depth == 0
            })
            .map_or(body.len(), |(k, _)| k);
        out.push_str(&body[..end]);
        out.push('\n');
        rest = &body[end..];
    }
    out
}

/// A top-level `@layer base { … }` (the app's layer, unless `--app-layer` names another) is
/// written into it as is, in dev and in production (a whole build, and a file built alone), its
/// blocks in source order; ccss's own rules aren't in it. A component a rule there names carries
/// its class, by the name the rule has.
#[test]
fn the_apps_layer_blocks_are_written_into_it_in_source_order() {
    let dir = temp_dir("app-layer-blocks");
    fs::write(
        dir.join("a.ccss"),
        "@layer base {\n  .reset-a { margin: 0; }\n  .card > p { margin: 0; }\n}\n.card { color: red; }\n\
         @layer base {\n  .reset-b { margin: 1px; }\n}\n",
    )
    .unwrap();
    let sheet = dir.join("sheet");
    for (tag, extra) in [
        ("prod", vec!["--sheet-out", sheet.to_str().unwrap()]),
        ("dev", vec!["--dev"]),
        ("alone", vec![]),
    ] {
        let out = dir.join(tag);
        if tag == "alone" {
            // a file built alone, in production
            let res = Command::new(env!("CARGO_BIN_EXE_ccss"))
                .args([
                    dir.join("a.ccss").to_str().unwrap(),
                    "--out-dir",
                    out.to_str().unwrap(),
                ])
                .output()
                .unwrap();
            assert!(
                res.status.success(),
                "{}",
                String::from_utf8_lossy(&res.stderr)
            );
        } else {
            let mut args = vec!["--src-dir", dir.to_str().unwrap()];
            args.extend(extra);
            let (ok, stdout, stderr) = run("--build", &args, &[(&dir.join("a.ccss"), &out)]);
            assert!(ok && !stdout.contains("ERR"), "{tag}: {stdout}{stderr}");
        }
        let css = read(&out.join("a.utilities.css"));
        let base = in_layer(&css, "base");
        let (a, b) = (base.find(".reset-a"), base.find(".reset-b"));
        assert!(a.is_some() && a < b, "{tag}: {css}");
        assert_eq!(
            css.matches(".reset-").count(),
            2,
            "{tag}: only in the app's layer: {css}"
        );
        assert!(!base.contains("red"), "{tag}: {css}");
        let ts = read(&out.join("a.ts"));
        let list = ts
            .split("cardStyles = \"")
            .nth(1)
            .and_then(|s| s.split('"').next())
            .unwrap_or_else(|| panic!("{ts}"));
        assert!(
            list.split(' ')
                .any(|c| base.contains(&format!(".{c}>p")) || base.contains(&format!(".{c} > p"))),
            "{tag}: {list} in {css}"
        );
    }
}

/// The app's layer is whichever `--app-layer` names: `@layer app.reset { … }` goes into it, and
/// `@layer base { … }` is then an error that names it; with `--no-app-layer` there is none.
#[test]
fn the_apps_layer_block_follows_the_configured_name() {
    let dir = temp_dir("app-layer-named");
    for (sub, src) in [
        (
            "a",
            "@layer app.reset { .r { margin: 0; } }\n.card { color: red; }\n",
        ),
        ("b", "@layer base { .r { margin: 0; } }\n"),
    ] {
        fs::create_dir_all(dir.join(sub)).unwrap();
        fs::write(dir.join(sub).join(format!("{sub}.ccss")), src).unwrap();
    }
    let build = |sub: &str, layer: &[&str]| {
        let src = dir.join(sub);
        let mut args = vec!["--src-dir", src.to_str().unwrap(), "--dev"];
        args.extend(layer);
        let out = dir.join(format!("out-{sub}"));
        let (ok, stdout, stderr) = run(
            "--build",
            &args,
            &[(&src.join(format!("{sub}.ccss")), &out)],
        );
        (
            ok && !stdout.contains("ERR"),
            format!("{stdout}{stderr}"),
            out,
        )
    };
    let (ok, log, out) = build("a", &["--app-layer", "app.reset"]);
    assert!(ok, "{log}");
    let css = read(&out.join("a.utilities.css"));
    assert!(
        css.starts_with("@layer app.reset,") && in_layer(&css, "app.reset").contains(".r"),
        "{css}"
    );
    let (ok, log, _) = build("b", &["--app-layer", "app.reset"]);
    assert!(!ok, "{log}");
    // `FAILED\t<path>:<line>:<column>: <message>`
    let err = log
        .lines()
        .find_map(|l| l.strip_prefix("FAILED\t")?.split('\t').next())
        .unwrap_or_else(|| panic!("{log}"));
    let (path, place, message) = ccss_compiler::diag::read(err).unwrap_or_else(|| panic!("{err}"));
    assert_eq!(
        (path.ends_with("b.ccss"), place),
        (true, Some((1, 1))),
        "{log}"
    );
    assert_eq!(
        message,
        "`@layer base` isn't the app's layer: ccss owns the layer order, and a .ccss file writes only \
         into the app's layer, `app.reset`, from a top-level `@layer app.reset { … }`"
    );
    let (ok, log, _) = build("a", &["--no-app-layer"]);
    assert!(
        !ok && log.contains(
            "`@layer app.reset` isn't the app's layer: ccss owns the layer order, and writes no app \
             layer here (`--no-app-layer`)"
        ),
        "{log}"
    );
}

/// A `//` comment (ccss's) in a `@layer base { … }` or `@media` body isn't written out, and a
/// brace in a string or a comment there doesn't end the body, in dev and in production.
#[test]
fn an_at_rule_body_keeps_its_text_and_drops_line_comments() {
    let dir = temp_dir("opaque");
    fs::write(
        dir.join("a.ccss"),
        "@layer base {\n  html { margin: 0; }\n  // note\n  body { color: red; }\n  .q::before { content: \"}\"; }\n  \
         /* a } in a comment */\n}\n.card { color: blue; }\n@media (min-width: 1px) {\n  // n\n  html { margin: 1px; }\n}\n",
    )
    .unwrap();
    let sheet = dir.join("sheet");
    for (tag, extra) in [
        ("prod", vec!["--sheet-out", sheet.to_str().unwrap()]),
        ("dev", vec!["--dev"]),
        ("alone", vec![]),
    ] {
        let out = dir.join(tag);
        if tag == "alone" {
            let res = Command::new(env!("CARGO_BIN_EXE_ccss"))
                .args([
                    dir.join("a.ccss").to_str().unwrap(),
                    "--out-dir",
                    out.to_str().unwrap(),
                ])
                .output()
                .unwrap();
            assert!(
                res.status.success(),
                "{}",
                String::from_utf8_lossy(&res.stderr)
            );
        } else {
            let mut args = vec!["--src-dir", dir.to_str().unwrap()];
            args.extend(extra);
            let (ok, stdout, stderr) = run("--build", &args, &[(&dir.join("a.ccss"), &out)]);
            assert!(ok && !stdout.contains("ERR"), "{tag}: {stdout}{stderr}");
        }
        let css = read(&out.join("a.utilities.css"));
        let base: String = in_layer(&css, "base")
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        assert!(!css.contains("//"), "{tag}: {css}");
        assert!(
            base.contains("body{color:red") && base.contains("content:\"}\""),
            "{tag}: {css}"
        );
        assert!(
            css.contains("margin:1px") || css.contains("margin: 1px"),
            "{tag}: {css}"
        );
    }
}

/// The classes some element is given (every string of `dir`'s `.ts` files) and the text of its
/// `.css` files.
fn given_and_css(dir: &Path) -> (std::collections::HashSet<String>, String) {
    let mut given = std::collections::HashSet::new();
    let mut css = String::new();
    for f in fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()) {
        match f.extension().and_then(|e| e.to_str()) {
            Some("ts") => given.extend(read(&f).split('"').skip(1).step_by(2).flat_map(|s| s.split(' ').map(str::to_string).collect::<Vec<_>>())),
            Some("css") => css += &read(&f),
            _ => {}
        }
    }
    (given, css)
}

/// A rule matches only if its elements carry the classes it names. Dev's class lists hold the names
/// themselves; production's hold atoms, and each class some rule of the build names, whichever file
/// the rule is in.
#[test]
fn an_element_carries_every_class_a_rule_names() {
    // Each project's files; one rule of each sets `color: red`.
    let title = ".title { font-weight: 700; }";
    let projects: [(&str, &[(&str, &str)]); 10] = [
        ("one file", &[("a", ".card { .title { color: red; } } .title { font-weight: 700; }")]),
        ("another file's class", &[("a", ".card { .title { color: red; } }"), ("b", title)]),
        ("another file's class, empty", &[("a", ".card { .title { color: red; } }"), ("b", ".title { }")]),
        (
            "another file's class, with variants alone",
            &[("a", ".card { .title { color: red; } }"), ("b", ".title { @variants { size { s { margin: 1px; } } } }")],
        ),
        ("another file's top-level rule", &[("a", ".card { margin: 1px; } .card:has(.title) { color: red; }"), ("b", title)]),
        ("an option", &[("a", ".card { @variants { size { s { .title { color: red; } } } } } .title { font-weight: 700; }")]),
        (
            "an option's state",
            &[("a", ".card { @variants { size { s { &:hover { .title { color: red; } } } } } } .title { font-weight: 700; }")],
        ),
        (
            "an option's at-rule",
            &[("a", ".card { @variants { size { s { @media (width > 1px) { .title { color: red; } } } } } } .title { font-weight: 700; }")],
        ),
        ("a guarded state in an option", &[("a", ".card { &:hover { color: red; } @variants { size { s { &:active { color: blue; } } } } }")]),
        ("a compound", &[("a", ".card { @variants { size { s { margin: 1px; } } @compound { size[s] { &:lang(ja) b { color: red; } } } } }")]),
    ];
    for (i, (name, files)) in projects.iter().enumerate() {
        let dir = temp_dir(&format!("named-{i}"));
        for (f, text) in *files {
            fs::write(dir.join(format!("{f}.ccss")), text).unwrap();
        }
        let inputs: Vec<PathBuf> = files.iter().map(|(f, _)| dir.join(format!("{f}.ccss"))).collect();
        let (src, dev, prod, sheet) = (dir.to_str().unwrap(), dir.join("dev"), dir.join("prod"), dir.join("sheet"));
        let whole = ["--src-dir", src, "--sheet-out", sheet.to_str().unwrap(), "--prefix", "p"];
        for (args, out) in [(&["--src-dir", src, "--dev"][..], &dev), (&whole[..], &prod)] {
            let jobs: Vec<(&Path, &Path)> = inputs.iter().map(|p| (p.as_path(), out.as_path())).collect();
            let (ok, stdout, stderr) = run("--build", args, &jobs);
            assert!(ok && !stdout.contains("ERR"), "{name}: {stdout}{stderr}");
        }
        for out in [&dev, &prod] {
            let (given, css) = given_and_css(out);
            let css = if out == &prod { read(&sheet.join("ccss.css")) } else { css };
            let red: Vec<&str> = css.split('}').filter(|r| r.replace(": ", ":").contains("color:red")).collect();
            assert!(!red.is_empty(), "{name}: {css}");
            for rule in red {
                let selector = rule.rsplit_once('{').unwrap().0.rsplit('{').next().unwrap();
                for class in ccss_compiler::prod::selector_classes(&format!("{selector}{{}}")) {
                    assert!(given.contains(&class), "{name}: nothing has '{class}' of '{selector}': {given:?}");
                }
            }
        }
    }
}

/// `!important` declarations are written in the rules and the order dev writes them in, so a tie
/// between two goes the same way: in a whole build, and in a file built alone.
#[test]
fn important_declarations_keep_devs_rules_and_order() {
    let sources = [
        ".a { margin: 1px !important; margin-left: 4px !important; } .b { margin-left: 4px !important; }",
        ".a { margin: 1px !important; @variants { t { q { margin-left: 4px !important; } w { gap: 0; } } } }",
        ".a { @variants { t { q { margin: 1px !important; } } } margin-left: 4px !important; }",
        ".a { @variants { t { q { gap: 1px; } } u { e { gap: 2px; } } @compound { t[q], u[e] { margin: 1px !important; } } } margin-left: 4px !important; }",
        ".a { &[data-x] { margin: 1px !important; } &[data-y] { margin-left: 4px !important; } }",
        ".a { &[data-x], &[data-y] { margin: 1px !important; } &[data-x] { margin-left: 4px !important; } }",
        ".a { @media (min-width: 1px) { margin: 1px !important; } margin-left: 4px !important; }",
        ".a { margin: 1px !important; > i { margin: 2px !important; color: red; } }",
        ".z { margin-left: 3px !important; } .a { margin: 1px !important; @compose { z; } }",
        ".a { margin: 1px !important; } .a:hover { margin-left: 4px !important; }",
    ];
    // Each important declaration with its selector, in order; dev's class names, minified alike.
    let important = |css: &str| -> Vec<(String, String)> {
        let options = ccss_compiler::compile::CompileOptions { minify: true, targets: None };
        let css = ccss_compiler::compile::compile_css(css, options).unwrap().css;
        let rules = css.split('}').filter_map(|rule| rule.rsplit_once('{'));
        rules
            .flat_map(|(before, body)| {
                let selector = before.rsplit(['{', ';']).next().unwrap().to_string();
                body.split(';').filter(|d| d.ends_with("!important")).map(move |d| (selector.clone(), d.to_string())).collect::<Vec<_>>()
            })
            .collect()
    };
    for (n, source) in sources.iter().enumerate() {
        let dir = temp_dir(&format!("important-{n}"));
        let file = dir.join("a.ccss");
        fs::write(&file, source).unwrap();
        let alone = |name: &str, flag: Option<&str>| {
            let out = dir.join(name);
            let done = Command::new(env!("CARGO_BIN_EXE_ccss")).arg(&file).args(flag).arg("--out-dir").arg(&out).output().unwrap();
            assert!(done.status.success(), "{source}: {}", String::from_utf8_lossy(&done.stderr));
            (read(&out.join("a.utilities.css")), read(&out.join("a.ts")))
        };
        let dev = important(&alone("dev", Some("--dev")).0);
        assert!(!dev.is_empty(), "{source}");
        let (css, ts) = alone("alone", None);
        assert_eq!(important(&css), dev, "{source}");
        for (selector, _) in &dev {
            for class in ccss_compiler::prod::selector_classes(&format!("{selector}{{}}")) {
                assert!(ts.split(['"', ' ']).any(|c| c == class), "{source}: no list has {class}: {ts}");
            }
        }

        let out = dir.join("whole");
        let (ok, stdout, stderr) = run(
            "--build",
            &["--src-dir", dir.to_str().unwrap(), "--sheet-out", out.to_str().unwrap(), "--prefix", ""],
            &[(&file, &out)],
        );
        assert!(ok && !stdout.contains("ERR"), "{source}: {stdout}{stderr}");
        let names: std::collections::BTreeMap<String, String> = serde_json::from_str(&read(&out.join("ccss.names.json"))).unwrap();
        let long = |selector: &str| {
            let mut parts = selector.split('.');
            let mut s = parts.next().unwrap().to_string();
            for part in parts {
                let end = part.find(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-').unwrap_or(part.len());
                s.push_str(&format!(".{}{}", names[&part[..end]], &part[end..]));
            }
            s
        };
        let whole: Vec<_> = important(&read(&out.join("ccss.css"))).into_iter().map(|(s, d)| (long(&s), d)).collect();
        assert_eq!(whole, dev, "{source}");
    }
}

/// A class's composer is styled by the rules that name the class, in production as in dev.
#[test]
fn a_composer_carries_a_composed_class_a_rule_names() {
    let dir = temp_dir("named-composer");
    fs::write(dir.join("a.ccss"), ".card { .title { color: red; } }").unwrap();
    fs::write(dir.join("b.ccss"), ".title { font-weight: 700; } .big { @compose { title; } margin: 1px; } .bigger { @compose { big; } }").unwrap();
    fs::write(dir.join("c.ccss"), ".other { @variants { size { s { @compose { title; } } } } }").unwrap();
    let (out, sheet) = (dir.join("out"), dir.join("sheet"));
    let (ok, stdout, stderr) = run(
        "--build",
        &["--src-dir", dir.to_str().unwrap(), "--sheet-out", sheet.to_str().unwrap(), "--prefix", ""],
        &[(&dir.join("a.ccss"), &out), (&dir.join("b.ccss"), &out), (&dir.join("c.ccss"), &out)],
    );
    assert!(ok && !stdout.contains("ERR"), "{stdout}{stderr}");
    let names: std::collections::BTreeMap<String, String> = serde_json::from_str(&read(&sheet.join("ccss.names.json"))).unwrap();
    let title = names.iter().find(|(_, long)| *long == "title").expect("the class is in some list").0;
    let holds = |ts: &str, start: &str| {
        let list = ts.split(start).nth(1).and_then(|s| s.split('"').nth(1)).unwrap_or_else(|| panic!("{start}: {ts}"));
        list.split(' ').any(|c| c == title)
    };
    let (b, c) = (read(&out.join("b.ts")), read(&out.join("c.ts")));
    assert!(holds(&b, "titleStyles =") && holds(&b, "bigStyles =") && holds(&b, "biggerStyles ="), "{title}: {b}");
    assert!(holds(&c, "      s:"), "{title}: {c}");
}

/// A class passed in brings the rules on other elements that it composes over the component's, though
/// production writes those once, by the class they're written in.
#[test]
fn a_callers_composed_child_rule_outranks_the_components() {
    let dir = temp_dir("caller-child");
    let source = dir.join("a.ccss");
    fs::write(&source, ".green { > svg { color: green; } } .button { > svg { color: red; } } .mine { @compose { green; } }").unwrap();
    let sheet = dir.join("sheet");
    let passed = (Path::new("USE\tmineStyles"), Path::new("buttonStyles"));
    let args = ["--src-dir", dir.to_str().unwrap(), "--sheet-out", sheet.to_str().unwrap()];
    let (ok, stdout, stderr) = run("--build", &args, &[passed, (&source, &dir.join("out"))]);
    assert!(ok && !stdout.contains("ERR"), "{stdout}{stderr}");
    let css = read(&sheet.join("ccss.css"));
    let layer_of = |declaration: &str| {
        let (before, _) = css.split_once(declaration).unwrap_or_else(|| panic!("{declaration} not in {css}"));
        before.rsplit("@layer ").next().unwrap().split('{').next().unwrap()
    };
    // The statement names the layers from the lowest up.
    let place = |declaration: &str| css.find(layer_of(declaration)).unwrap();
    assert!(place("color:red") < place("color:green"), "{css}");
}

/// A class passed in wins in a state too: its `&:hover` goes over the `&:hover` of the component's
/// options, which are as specific as the component's own. Both still go under a block of two states.
#[test]
fn a_callers_state_block_outranks_an_options_in_both_builds() {
    let dir = temp_dir("caller-state");
    let source = dir.join("a.ccss");
    fs::write(
        &source,
        ".button { &:hover { color: red; } &:hover:focus { color: teal; }
            @variants { tone { quiet { &:hover { color: tan; } } } } }
         .mine { &:hover { color: green; } }",
    )
    .unwrap();
    for dev in [true, false] {
        let out = dir.join(format!("out-{dev}"));
        let sheet = dir.join("sheet");
        let src_dir = dir.to_str().unwrap();
        let args = match dev {
            true => vec!["--dev", "--src-dir", src_dir],
            false => vec!["--src-dir", src_dir, "--sheet-out", sheet.to_str().unwrap()],
        };
        // Its first line, `USE\tmineStyles\tbuttonStyles`, says the app passes the one to the other.
        let passed = (Path::new("USE\tmineStyles"), Path::new("buttonStyles"));
        let (ok, stdout, stderr) = run("--build", &args, &[passed, (&source, &out)]);
        assert!(ok && !stdout.contains("ERR"), "{stdout}{stderr}");
        let css = read(&if dev { out.join("a.utilities.css") } else { sheet.join("ccss.css") }).replace(": ", ":");
        let layers = css.split_once("@layer ").and_then(|(_, rest)| rest.split_once(';')).unwrap().0;
        let layers: Vec<&str> = layers.split(',').map(str::trim).collect();
        let layer_of = |declaration: &str| {
            let at = css.find(declaration).unwrap_or_else(|| panic!("{declaration} not in {css}"));
            let name = css[..at].rsplit("@layer ").next().unwrap().split(['{', ' ']).next().unwrap();
            layers.iter().position(|l| *l == name).unwrap_or_else(|| panic!("{name} not in {layers:?}"))
        };
        let [own, option, callers, two_states] = ["color:red", "color:tan", "color:green", "color:teal"].map(layer_of);
        assert!(own < callers && option < callers && callers < two_states, "dev: {dev}, in {css}");
    }
}

/// A class passed in wins over a rule the component keeps as written (a list of states) where the two
/// are equally specific, in both builds.
#[test]
fn a_caller_wins_over_a_rule_the_component_keeps_as_written() {
    let dir = temp_dir("caller-kept");
    let source = dir.join("a.ccss");
    fs::write(&source, ".button { &:hover, &:focus { padding: 4px; } } .mine { padding: 1px; &:hover { padding: 0; } }").unwrap();
    for (passes, dev) in [(true, true), (true, false), (false, false)] {
        let sheet = dir.join(format!("sheet-{passes}"));
        let out = dir.join(format!("out-{passes}-{dev}"));
        let mut args = vec!["--src-dir", dir.to_str().unwrap()];
        args.extend(if dev { vec!["--dev"] } else { vec!["--sheet-out", sheet.to_str().unwrap()] });
        let passed = (Path::new("USE\tmineStyles"), Path::new("buttonStyles"));
        let job = (source.as_path(), out.as_path());
        let jobs = [passed, job];
        let (ok, stdout, stderr) = run("--build", &args, if passes { &jobs } else { &jobs[1..] });
        assert!(ok && !stdout.contains("ERR"), "{stdout}{stderr}");
        let css = read(&if dev { out.join("a.utilities.css") } else { sheet.join("ccss.css") }).replace(": ", ":");
        let layers: Vec<&str> = css.split_once("@layer ").and_then(|(_, rest)| rest.split_once(';')).unwrap().0.split(',').map(str::trim).collect();
        let place = |declaration: &str| {
            let block = css[..css.find(declaration).unwrap_or_else(|| panic!("{declaration}: {css}"))].rsplit("@layer ").next().unwrap();
            layers.iter().position(|l| *l == block.split(['{', ' ']).next().unwrap()).unwrap()
        };
        assert_eq!(place("padding:0") > place("padding:4px"), passes, "dev: {dev}, passed in: {passes}, {css}");
        assert!(place("padding:1px") < place("padding:4px"), "dev: {dev}, {css}");
    }
}

/// What a component sets with more states wins over a rule kept as written for a class passed in,
/// as over anything else that class sets.
#[test]
fn a_components_more_specific_atom_wins_over_a_rule_kept_for_a_caller() {
    let dir = temp_dir("caller-kept-below");
    let source = dir.join("a.ccss");
    fs::write(&source, ".surface { top: 1px; &[data-x]::after { z-index: 1; } } .leaf { top: 0; } .leaf::after { z-index: 2; }").unwrap();
    let sheet = dir.join("sheet");
    let passed = (Path::new("USE\tleafStyles"), Path::new("surfaceStyles"));
    let args = ["--src-dir", dir.to_str().unwrap(), "--sheet-out", sheet.to_str().unwrap()];
    let (ok, stdout, stderr) = run("--build", &args, &[passed, (&source, &dir.join("out"))]);
    assert!(ok && !stdout.contains("ERR"), "{stdout}{stderr}");
    let css = read(&sheet.join("ccss.css"));
    let layers: Vec<&str> = css.split_once("@layer ").and_then(|(_, rest)| rest.split_once(';')).unwrap().0.split(',').collect();
    let place = |declaration: &str| {
        let block = css[..css.find(declaration).unwrap_or_else(|| panic!("{declaration}: {css}"))].rsplit("@layer ").next().unwrap();
        layers.iter().position(|l| *l == block.split('{').next().unwrap()).unwrap()
    };
    assert!(place("z-index:1") > place("z-index:2"), "{css}");
}

/// A component's atom that wins over a rule it keeps as written is above `ccss.o`; what a class
/// passed in sets with more states still goes over that.
#[test]
fn a_callers_atom_outranks_one_raised_over_a_kept_rule() {
    let dir = temp_dir("caller-raised");
    let source = dir.join("a.ccss");
    fs::write(&source, ".btn { .dark & { color: red; } &[data-x] { color: lime; } } .mine { &[data-p][data-q] { color: blue; } }").unwrap();
    let sheet = dir.join("sheet");
    let passed = (Path::new("USE\tmineStyles"), Path::new("btnStyles"));
    let args = ["--src-dir", dir.to_str().unwrap(), "--sheet-out", sheet.to_str().unwrap()];
    let (ok, stdout, stderr) = run("--build", &args, &[passed, (&source, &dir.join("out"))]);
    assert!(ok && !stdout.contains("ERR"), "{stdout}{stderr}");
    let css = read(&sheet.join("ccss.css"));
    let layers: Vec<&str> = css.split_once("@layer ").and_then(|(_, rest)| rest.split_once(';')).unwrap().0.split(',').collect();
    let place = |declaration: &str| {
        let block = css[..css.find(declaration).unwrap_or_else(|| panic!("{declaration}: {css}"))].rsplit("@layer ").next().unwrap();
        layers.iter().position(|l| *l == block.split('{').next().unwrap()).unwrap()
    };
    let [kept, own, callers] = ["color:red", "color:#0f0", "color:#00f"].map(place);
    assert!(kept < own && own < callers, "{css}");
}


/// A class only a state names is in its element's class list, as in dev, so the state holds in
/// production too: in any file of a whole build, and in the file itself when it's built alone.
#[test]
fn a_class_that_a_state_names_is_in_its_list() {
    let states = [
        "&:has(.icon) { gap: 3px; }",
        "&:not(:has(.icon)) { gap: 3px; }",
        "&:has(.icon) { gap: 3px !important; }",
        "@media (min-width: 1px) { &:has(> .icon) { gap: 3px; } }",
        "@variants { size { l { &:has(.icon) { gap: 3px; } } } }",
        // two states, so a guard between them names the class
        "&:hover { gap: 1px; } &:has(.icon) { gap: 3px; }",
    ];
    let icon = ".icon { color: red; }\n.big { @compose { icon; } }";
    let list = |ts: &str, name: &str| -> Vec<String> {
        let list = ts.split(&format!("{name}Styles = \"")).nth(1).and_then(|s| s.split('"').next()).unwrap_or_else(|| panic!("{name}: {ts}"));
        list.split(' ').map(String::from).collect()
    };
    for (n, state) in states.iter().enumerate() {
        let dir = temp_dir(&format!("state-class-{n}"));
        fs::write(dir.join("a.ccss"), format!(".row {{ {state} }}")).unwrap();
        fs::write(dir.join("b.ccss"), icon).unwrap();
        let out = dir.join("out");
        let (ok, stdout, stderr) = run(
            "--build",
            &["--src-dir", dir.to_str().unwrap(), "--sheet-out", out.to_str().unwrap(), "--prefix", ""],
            &[(&dir.join("a.ccss"), &out), (&dir.join("b.ccss"), &out)],
        );
        assert!(ok && !stdout.contains("ERR"), "{stdout}{stderr}");
        let css = read(&out.join("ccss.css"));
        let at = css.find(":has(").unwrap_or_else(|| panic!("{state}: {css}"));
        let class = css[at..].split('.').nth(1).unwrap().split(')').next().unwrap().to_string();
        let ts = read(&out.join("b.ts"));
        assert!(list(&ts, "icon").contains(&class) && list(&ts, "big").contains(&class), "{state}: {css}\n{ts}");

        let alone = dir.join("alone");
        fs::write(dir.join("c.ccss"), format!(".row {{ {state} }}\n{icon}")).unwrap();
        let done = Command::new(env!("CARGO_BIN_EXE_ccss")).arg(dir.join("c.ccss")).arg("--out-dir").arg(&alone).output().unwrap();
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
        let ts = read(&alone.join("c.ts"));
        assert!(list(&ts, "icon").contains(&"icon".to_string()) && list(&ts, "big").contains(&"icon".to_string()), "{state}: {ts}");
    }
}

/// An atom that wins over a rule kept as written sits above it; in a whole build, the dev layers
/// with no kept rule between them are one, so an atom in two of them is written once.
#[test]
fn an_atom_wins_over_a_kept_rule_of_any_file_and_is_written_once() {
    let dir = temp_dir("kept");
    fs::write(dir.join("a.ccss"), ".a { .dark & { margin: 1px; } &[data-x] { margin: 2px; } }").unwrap();
    fs::write(dir.join("b.ccss"), ".b { .dark & { margin: 3px; } &[data-y] { color: red; } &[data-x] { margin: 2px; } }").unwrap();
    // names no class of theirs: it can match an element of either
    fs::write(dir.join("c.ccss"), ".c > * { margin: 4px; }\n.c { gap: 0; }").unwrap();
    let out = dir.join("out");
    let files = ["a", "b", "c"].map(|f| dir.join(format!("{f}.ccss")));
    let jobs: Vec<(&Path, &Path)> = files.iter().map(|f| (f.as_path(), out.as_path())).collect();
    let (ok, stdout, stderr) = run("--build", &["--src-dir", dir.to_str().unwrap(), "--sheet-out", out.to_str().unwrap(), "--prefix", ""], &jobs);
    assert!(ok && !stdout.contains("ERR"), "{stdout}{stderr}");
    let css = read(&out.join("ccss.css"));
    assert_eq!(css.matches("margin:2px").count(), 1, "{css}");
    let order: Vec<&str> = css.split(';').next().unwrap().trim_start_matches("@layer ").split(',').collect();
    let rank = |decl: &str| {
        let block = css[..css.find(decl).unwrap_or_else(|| panic!("{decl}: {css}"))].rsplit("@layer ").next().unwrap();
        order.iter().position(|l| *l == block.split('{').next().unwrap()).unwrap()
    };
    for kept in ["margin:1px", "margin:3px", "margin:4px"] {
        assert!(rank("margin:2px") > rank(kept), "over {kept}: {css}");
    }
}
