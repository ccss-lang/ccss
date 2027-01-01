//! Reference sheets and the `var()` check, as the build and the language server run them: a
//! `var()` naming a custom property no `.ccss` file and no reference sheet declares is an error
//! in every build, in the editor's words; a reference sheet declares and is never written out;
//! `@property` declares, and one with no descriptors isn't written out; a pinned sheet whose
//! package is at another version is said once; reading a reference runs nothing, and the language
//! server starts no process.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ccss_refs_{name}_{}", std::process::id()));
    fs::remove_dir_all(&dir).ok();
    fs::create_dir_all(&dir).unwrap();
    fs::canonicalize(&dir).unwrap()
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// `ccss --build` over every `.ccss` file of `src`, dev or production, each job's out dir beside
/// it in `out`: its stdout lines.
fn build(src: &Path, dev: bool) -> Vec<String> {
    let out = src.parent().unwrap().join(if dev { "out-dev" } else { "out-prod" });
    let mut files: Vec<PathBuf> = fs::read_dir(src)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "ccss"))
        .collect();
    files.sort();
    let jobs: String = files.iter().map(|f| format!("{}\t{}\n", f.display(), out.display())).collect();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ccss"));
    cmd.args(["--build", "--src-dir"]).arg(src);
    if dev {
        cmd.arg("--dev");
    } else {
        cmd.arg("--sheet-out").arg(&out);
    }
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(jobs.as_bytes()).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap().lines().map(String::from).collect()
}

/// Every CSS file a build wrote under `out`, joined.
fn css_under(out: &Path) -> String {
    let mut css = String::new();
    let mut stack = vec![out.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "css") {
                css.push_str(&fs::read_to_string(&path).unwrap());
            }
        }
    }
    css
}

/// A `var()` declared nowhere is an error in dev and production, at its name, in the editor's
/// words, with a fallback or not; the job's output isn't written.
#[test]
fn an_undeclared_var_is_a_build_error_in_dev_and_production() {
    let dir = temp_dir("undeclared");
    let src = dir.join("src");
    write(&src.join("tokens.ccss"), ":root { --accent: red; }\n");
    write(&src.join("card.ccss"), ".card {\n  color: var(--acent);\n  width: var(--gap, 4px);\n}\n");
    let card = src.join("card.ccss").display().to_string();
    for dev in [true, false] {
        let lines = build(&src, dev);
        let err = lines.iter().find(|l| l.starts_with(&format!("ERR\t{card}"))).expect("card fails");
        let fields: Vec<&str> = err.split('\t').skip(2).collect();
        assert_eq!(
            fields,
            [
                format!(
                    "{card}:2:14: unknown custom property `--acent`: no .ccss file or reference \
                     sheet declares it; did you mean `--accent`? If not, declare it with a value in \
                     `@constants {{ … }}` or a theme, or, if a script sets it, with `@property --acent;`"
                ),
                format!(
                    "{card}:3:14: unknown custom property `--gap`: no .ccss file or reference \
                     sheet declares it. Declare it with a value in `@constants {{ … }}` or a theme, \
                     or, if a script sets it, with `@property --gap;`"
                ),
            ],
            "dev {dev}: {lines:?}"
        );
    }
}

/// A production build tallies the composed declarations it left out, since a later one in the list
/// overrides them: how many, and their bytes, a file with none saying nothing. An `!important` one is
/// never left out: it's written as in dev.
#[test]
fn what_composing_leaves_out_is_tallied() {
    let dir = temp_dir("left");
    let src = dir.join("src");
    write(&src.join("ccss.json"), r#"{ "references": ["./u.css"] }"#);
    write(&src.join("u.css"), ".p-2 { padding: 8px; }\n.p-4 { padding: 16px; }\n.m-1 { margin: 4px !important; }\n");
    write(
        &src.join("card.ccss"),
        ".card {\n  @compose { p-2; m-1; p-4; }\n  margin: 0 !important;\n}\n.box {\n  color: red;\n  color: blue;\n}\n",
    );
    write(&src.join("plain.ccss"), ".plain {\n  @compose { p-2; }\n}\n");
    let card = src.join("card.ccss").display().to_string();
    let lines = build(&src, false);
    let left: Vec<&String> = lines.iter().filter(|l| l.starts_with("LEFT")).collect();
    let bytes = "padding:8px;".len();
    assert_eq!(left, [&format!("LEFT\t{card}\t1\t{bytes}")], "{lines:?}");
    assert!(!build(&src, true).iter().any(|l| l.starts_with("LEFT")));
}

/// A reference sheet's names count as declared in every build, and the sheet is never written
/// out; a `@property` rule declares its names, and one with no descriptors is written in dev
/// only.
#[test]
fn reference_sheets_and_at_property_declare_and_are_not_written() {
    let dir = temp_dir("declare");
    let src = dir.join("src");
    write(&dir.join("ccss.json"), r#"{ "references": ["./outside.css", "lib/vars.css"] }"#);
    write(&dir.join("outside.css"), "/* set by script */\n@property --panel-width {}\n");
    write(&dir.join("node_modules/lib/vars.css"), ":root { --lib-gap: 3px; }\n.lib-only { color: teal; }\n");
    write(
        &src.join("card.ccss"),
        "@property --optional-input {}\n\
         @property --typed { syntax: '<length>'; inherits: false; initial-value: 0px; }\n\
         .card {\n  left: var(--panel-width, 0);\n  gap: var(--lib-gap);\n  \
         top: var(--optional-input, 1px);\n  width: var(--typed);\n}\n",
    );
    for dev in [true, false] {
        let lines = build(&src, dev);
        assert!(lines.iter().all(|l| !l.starts_with("ERR")), "dev {dev}: {lines:?}");
        let css = css_under(&dir.join(if dev { "out-dev" } else { "out-prod" }));
        assert!(css.contains("@property --typed"), "dev {dev}: {css}");
        assert_eq!(css.contains("@property --optional-input {}"), dev, "dev {dev}: {css}");
        for absent in ["@property --panel-width", "--lib-gap:", "lib-only", "teal"] {
            assert!(!css.contains(absent), "dev {dev}: `{absent}` written:\n{css}");
        }
    }
}

/// A one-file compile reads the names of the project its `ccss.json` governs, and its references.
#[test]
fn a_file_compiled_alone_reads_the_project_and_its_references() {
    let dir = temp_dir("alone");
    write(&dir.join("ccss.json"), r#"{ "resolution": "scoped", "references": ["./outside.css"] }"#);
    write(&dir.join("outside.css"), "@property --set-by-script {}\n");
    write(&dir.join("src/theme/tokens.ccss"), ":root { --accent: red; }\n");
    let card = dir.join("src/ui/card.ccss");
    write(&card, ".card { color: var(--accent); left: var(--set-by-script); top: var(--nope); }\n");
    let output = Command::new(env!("CARGO_BIN_EXE_ccss")).arg(&card).arg("--dev").output().unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(!output.status.success());
    let said: Vec<&str> = stderr.lines().filter(|l| l.contains("unknown custom property")).collect();
    assert_eq!(said.len(), 1, "{stderr}");
    assert!(said[0].contains("`--nope`"), "{stderr}");
}

/// A pinned sheet whose package is at another version is one `WARN` line said of `ccss.json` in a
/// build; a daemon says it at its first request, not again while nothing it read changes, and
/// again once a file it read has changed.
#[test]
fn a_pin_outside_the_installed_version_is_said_once() {
    let dir = temp_dir("pin");
    let src = dir.join("src");
    let config = dir.join("ccss.json");
    write(&config, r#"{ "references": [{ "sheet": "./kb.css", "package": "kb", "versions": ["0.13"] }] }"#);
    write(&dir.join("kb.css"), "@property --kb-x {}\n");
    let manifest = dir.join("node_modules/kb/package.json");
    write(&manifest, r#"{ "name": "kb", "version": "0.14.0" }"#);
    write(&src.join("a.ccss"), ".a { width: var(--kb-x); }\n");
    write(&src.join("b.ccss"), ".b { color: red; }\n");
    let warning = format!(
        "WARN\t{}\t{}: './kb.css' was written for kb 0.13; 0.14.0 is installed",
        config.display(),
        config.display()
    );
    for dev in [true, false] {
        let lines = build(&src, dev);
        let warns: Vec<&String> = lines.iter().filter(|l| l.starts_with("WARN")).collect();
        assert_eq!(warns, [&warning], "dev {dev}: {lines:?}");
        assert!(lines.iter().all(|l| !l.starts_with("ERR")), "dev {dev}: {lines:?}");
    }

    let mut daemon = Command::new(env!("CARGO_BIN_EXE_ccss"))
        .args(["--daemon", "--dev", "--src-dir"])
        .arg(&src)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = daemon.stdin.take().unwrap();
    let mut stdout = BufReader::new(daemon.stdout.take().unwrap());
    let out = dir.join("out-daemon");
    let mut request = || -> Vec<String> {
        for f in ["a.ccss", "b.ccss"] {
            writeln!(stdin, "{}\t{}", src.join(f).display(), out.display()).unwrap();
        }
        writeln!(stdin, "END").unwrap();
        let mut lines = Vec::new();
        loop {
            let mut line = String::new();
            stdout.read_line(&mut line).unwrap();
            let line = line.trim_end().to_string();
            if line == "DONE" {
                return lines;
            }
            lines.push(line);
        }
    };
    let warns = |lines: &[String]| lines.iter().filter(|l| l.starts_with("WARN")).count();
    assert_eq!(warns(&request()), 1);
    assert_eq!(warns(&request()), 0);
    write(&manifest, r#"{ "name": "kb", "version": "0.13.2" }"#);
    let later = std::time::SystemTime::now() + Duration::from_secs(5);
    fs::File::options().write(true).open(&manifest).unwrap().set_modified(later).unwrap();
    assert_eq!(warns(&request()), 0, "0.13.2 is a 0.13");
    write(&manifest, r#"{ "name": "kb", "version": "1.0.0" }"#);
    let later = later + Duration::from_secs(5);
    fs::File::options().write(true).open(&manifest).unwrap().set_modified(later).unwrap();
    assert_eq!(warns(&request()), 1);
    drop(stdin);
    daemon.wait().unwrap();
}

/// Reading a reference runs nothing: a reference that isn't a `.css` file is refused before it's
/// read, and a sheet is read as text. Planted code that would leave a mark if run leaves none.
#[test]
fn reading_a_reference_runs_nothing() {
    let dir = temp_dir("no-code");
    let src = dir.join("src");
    let mark = dir.join("ran");
    write(&dir.join("plugin.js"), &format!("require('fs').writeFileSync({:?}, 'ran')\n", mark));
    write(&dir.join("node_modules/lib/package.json"), r#"{ "name": "lib", "version": "1.0.0", "main": "index.js", "scripts": { "postinstall": "node index.js" } }"#);
    write(&dir.join("node_modules/lib/index.js"), &format!("require('fs').writeFileSync({:?}, 'ran')\n", mark));
    write(&dir.join("node_modules/lib/vars.css"), ":root { --lib-a: 1px; }\n");
    write(&src.join("a.ccss"), ".a { width: var(--lib-a); }\n");
    write(&dir.join("ccss.json"), r#"{ "references": ["./plugin.js"] }"#);
    let lines = build(&src, true);
    assert!(
        lines.iter().any(|l| l.starts_with("FAILED") && l.contains("the reference './plugin.js' isn't a .css file")),
        "{lines:?}"
    );
    write(
        &dir.join("ccss.json"),
        r#"{ "references": [{ "sheet": "lib/vars.css", "package": "lib", "versions": ["1"] }] }"#,
    );
    let lines = build(&src, true);
    assert!(lines.iter().all(|l| !l.starts_with("ERR") && !l.starts_with("WARN")), "{lines:?}");
    assert!(!mark.exists(), "a reference ran code");
}

/// The language server reads the references of a project's `ccss.json` (its `var()` check and the
/// warning it publishes on `ccss.json`), and starts no process doing it: the server has no child
/// once it has published, which only Linux's `/proc` shows.
#[test]
fn the_language_server_reads_references_and_starts_no_process() {
    let dir = temp_dir("lsp");
    let src = dir.join("src");
    let config = dir.join("ccss.json");
    write(
        &config,
        r#"{ "references": ["lib/vars.css", { "sheet": "./kb.css", "package": "kb", "versions": ["0.13"] }] }"#,
    );
    write(&dir.join("node_modules/lib/vars.css"), ":root { --lib-a: 1px; }\n");
    write(&dir.join("node_modules/lib/index.js"), "process.exit(1)\n");
    write(&dir.join("kb.css"), "@property --kb-x {}\n");
    write(&dir.join("node_modules/kb/package.json"), r#"{ "name": "kb", "version": "0.12.0" }"#);
    let a = src.join("a.ccss");
    let text = ".a { width: var(--lib-a); left: var(--kb-x); top: var(--kb-y); }\n";
    write(&a, text);

    let mut child = Command::new(env!("CARGO_BIN_EXE_ccss"))
        .arg("--lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut send = |msg: Value| {
        let body = msg.to_string();
        write!(stdin, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        stdin.flush().unwrap();
    };
    let uri = |p: &Path| format!("file://{}", p.display());
    send(json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
                 "params": { "rootUri": uri(&dir), "capabilities": {} } }));
    send(json!({ "jsonrpc": "2.0", "method": "textDocument/didOpen", "params": { "textDocument": {
        "uri": uri(&a), "languageId": "ccss", "version": 1, "text": text } } }));
    send(json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown" }));
    let mut published = std::collections::HashMap::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        assert!(Instant::now() < deadline, "no answer to shutdown");
        let mut length = 0;
        loop {
            let mut header = String::new();
            stdout.read_line(&mut header).unwrap();
            let header = header.trim_end();
            if header.is_empty() {
                break;
            }
            if let Some(n) = header.strip_prefix("Content-Length: ") {
                length = n.parse().unwrap();
            }
        }
        let mut body = vec![0; length];
        stdout.read_exact(&mut body).unwrap();
        let msg: Value = serde_json::from_slice(&body).unwrap();
        if msg["method"] == "textDocument/publishDiagnostics" {
            published.insert(msg["params"]["uri"].as_str().unwrap().to_string(), msg["params"]["diagnostics"].clone());
        }
        if msg["id"] == 2 {
            break;
        }
    }
    // Still running: no process of its own, then or since.
    #[cfg(target_os = "linux")]
    {
        let children = fs::read_dir(format!("/proc/{}/task", child.id()))
            .unwrap()
            .flatten()
            .map(|task| fs::read_to_string(task.path().join("children")).unwrap_or_default())
            .collect::<String>();
        assert_eq!(children.trim(), "", "the language server started a process");
    }

    let said = |p: &Path| -> Vec<String> {
        published[&uri(p)].as_array().unwrap().iter().map(|d| d["message"].as_str().unwrap().to_string()).collect()
    };
    let on_a = said(&a);
    assert_eq!(on_a.len(), 1, "{on_a:?}");
    assert!(on_a[0].starts_with("unknown custom property `--kb-y`"), "{on_a:?}");
    assert_eq!(said(&config), ["'./kb.css' was written for kb 0.13; 0.12.0 is installed"]);
    send(json!({ "jsonrpc": "2.0", "method": "exit" }));
    child.wait().unwrap();
}
