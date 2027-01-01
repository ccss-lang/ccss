//! What the language server (`ccss --lsp`) tells an editor about a file: the errors and warnings
//! `ccss --build` reports for it, at the same places in the same words, kept current when a change
//! to another file adds or removes them.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use serde_json::{Value, json};

/// The real path: on macOS the temporary folder is reached through a link, `/var`.
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ccss_lsp_{name}_{}", std::process::id()));
    fs::remove_dir_all(&dir).ok();
    fs::create_dir_all(&dir).unwrap();
    fs::canonicalize(&dir).unwrap()
}

fn uri(path: &Path) -> String {
    format!("file://{}", path.display())
}

/// A diagnostic as the build and the editor both can say it: severity (1 error, 2 warning),
/// line and column from 1, and the message.
type Said = (u64, u64, u64, String);

/// A running `ccss --lsp`, its messages read on a thread of their own so a reply never waits on
/// the test to read it.
struct Server {
    child: Child,
    stdin: ChildStdin,
    messages: Receiver<Value>,
}

impl Server {
    /// Start the server and initialize it with `root` as the workspace, whose `.ccss` files it
    /// reads.
    fn start(root: &Path) -> Server {
        Server::start_with(root, &[])
    }

    /// [`Server::start`], with `args` after `--lsp`.
    fn start_with(root: &Path, args: &[&str]) -> Server {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ccss"))
            .arg("--lsp")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let (tx, messages) = mpsc::channel();
        std::thread::spawn(move || {
            loop {
                let mut length = 0;
                loop {
                    let mut header = String::new();
                    if stdout.read_line(&mut header).unwrap_or(0) == 0 {
                        return;
                    }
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
                if tx.send(serde_json::from_slice(&body).unwrap()).is_err() {
                    return;
                }
            }
        });
        let mut server = Server { child, stdin, messages };
        server.send(json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": { "rootUri": uri(root), "capabilities": {} },
        }));
        server.next(|m| m["id"] == 1);
        server.send(json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }));
        server
    }

    fn send(&mut self, message: Value) {
        let body = message.to_string();
        write!(self.stdin, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        self.stdin.flush().unwrap();
    }

    /// The next message that `wanted` accepts; the ones before it are passed over.
    fn next(&self, wanted: impl Fn(&Value) -> bool) -> Value {
        loop {
            let message = self
                .messages
                .recv_timeout(Duration::from_secs(10))
                .expect("the server answers within 10 s");
            if wanted(&message) {
                return message;
            }
        }
    }

    fn open(&mut self, path: &Path) {
        let text = fs::read_to_string(path).unwrap();
        self.send(json!({
            "jsonrpc": "2.0", "method": "textDocument/didOpen",
            "params": { "textDocument": {
                "uri": uri(path), "languageId": "ccss", "version": 1, "text": text,
            } },
        }));
    }

    fn save(&mut self, path: &Path) {
        self.send(json!({
            "jsonrpc": "2.0", "method": "textDocument/didSave",
            "params": { "textDocument": { "uri": uri(path) } },
        }));
    }

    fn change(&mut self, path: &Path, text: &str) {
        self.send(json!({
            "jsonrpc": "2.0", "method": "textDocument/didChange",
            "params": {
                "textDocument": { "uri": uri(path), "version": 2 },
                "contentChanges": [{ "text": text }],
            },
        }));
    }

    /// The next diagnostics published for `path`, each as [`Said`].
    fn diagnostics(&self, path: &Path) -> Vec<Said> {
        let uri = uri(path);
        let message = self.next(|m| {
            m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == uri.as_str()
        });
        let mut said: Vec<Said> = message["params"]["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| {
                let start = &d["range"]["start"];
                (
                    d["severity"].as_u64().unwrap(),
                    start["line"].as_u64().unwrap() + 1,
                    start["character"].as_u64().unwrap() + 1,
                    d["message"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        said.sort();
        said
    }
}

impl Server {
    /// The next diagnostics published for `path`, as the server sends them.
    fn published(&self, path: &Path) -> Vec<Value> {
        let uri = uri(path);
        let message = self.next(|m| {
            m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == uri.as_str()
        });
        message["params"]["diagnostics"].as_array().unwrap().clone()
    }

    /// The code actions for the file at `path` with the cursor at `at`, as Neovim asks for them.
    fn code_actions(&mut self, path: &Path, at: &Value) -> Vec<Value> {
        self.send(json!({
            "jsonrpc": "2.0", "id": 7, "method": "textDocument/codeAction",
            "params": {
                "textDocument": { "uri": uri(path) },
                "range": { "start": at, "end": at },
                "context": { "diagnostics": [] },
            },
        }));
        self.next(|m| m["id"] == 7)["result"].as_array().unwrap().clone()
    }
}

/// `text` with the edits of a quick fix to the file at `path` made.
fn apply(text: &str, path: &Path, action: &Value) -> String {
    apply_edits(text, action["edit"]["changes"][uri(path)].as_array().unwrap())
}

/// `text` with `edits` made, each given in the order of the text.
fn apply_edits(text: &str, edits: &[Value]) -> String {
    let offset = |p: &Value| {
        let line = p["line"].as_u64().unwrap() as usize;
        let start: usize = text.split_inclusive('\n').take(line).map(str::len).sum();
        let mut units = p["character"].as_u64().unwrap();
        let before = text[start..].chars().take_while(|c| {
            let taken = units > 0;
            units = units.saturating_sub(c.len_utf16() as u64);
            taken
        });
        start + before.map(char::len_utf8).sum::<usize>()
    };
    let mut out = text.to_string();
    for edit in edits.iter().rev() {
        let range = (offset(&edit["range"]["start"]), offset(&edit["range"]["end"]));
        out.replace_range(range.0..range.1, edit["newText"].as_str().unwrap());
    }
    out
}

impl Drop for Server {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

/// What `ccss --build --dev` says about the file at `path` in the tree at `dir`, each as
/// [`Said`]: its `WARN` lines' warnings, and its `ERR` line's errors or the whole project's.
fn build_says(dir: &Path, path: &Path) -> Vec<Said> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ccss"))
        .args(["--build", "--dev", "--src-dir", dir.to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.as_mut().unwrap(), "{}\t{}", path.display(), dir.join("out").display())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let mut said = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut fields = line.split('\t');
        let status = fields.next();
        let severity = match status {
            Some("FAILED" | "ERR") => 1,
            Some("WARN") => 2,
            _ => continue,
        };
        if status != Some("FAILED") {
            assert_eq!(fields.next(), Some(path.to_str().unwrap()), "{line}");
        }
        for field in fields {
            let (_, place, message) = ccss_compiler::diag::read(field).unwrap();
            let (line, column) = place.expect("the build says where");
            said.push((severity, line as u64, column as u64, message.to_string()));
        }
    }
    said.sort();
    said
}

/// For each tree, the editor's diagnostics for `button.ccss` are the build's: a warning from the
/// parser and an error from the `@compose` check, which runs only before the build writes a
/// file's output; and an error from lowering.
#[test]
fn the_editor_says_what_the_build_says() {
    let trees = [
        (
            "compose",
            ".button {\n  colr: blue;\n  padding: 1rem;\n  @compose { crad; }\n}\n",
            2,
        ),
        ("lowering", ".button {\n  padding: 1rem;\n  &:hover { @layer x { color: red; } }\n}\n", 1),
    ];
    for (name, button, count) in trees {
        let dir = temp_dir(name);
        fs::write(dir.join("card.ccss"), ".card { padding: 2rem; }\n").unwrap();
        let path = dir.join("button.ccss");
        fs::write(&path, button).unwrap();
        let build = build_says(&dir, &path);
        assert_eq!(build.len(), count, "{name}: the build says {build:?}");
        let mut server = Server::start(&dir);
        server.open(&path);
        assert_eq!(server.diagnostics(&path), build, "{name}");
    }
}

/// An error in one file that another file causes goes when that file is fixed: renaming `.cart`
/// to `.card` clears the unknown `@compose` in `button.ccss`, which isn't the file that changed.
#[test]
fn fixing_one_file_clears_the_error_it_caused_in_another() {
    let dir = temp_dir("across");
    let card = dir.join("card.ccss");
    fs::write(&card, ".cart { padding: 2rem; }\n").unwrap();
    let button = dir.join("button.ccss");
    fs::write(&button, ".button {\n  @compose { card; }\n}\n").unwrap();
    let mut server = Server::start(&dir);
    server.open(&button);
    let before = server.diagnostics(&button);
    assert_eq!(before.len(), 1, "{before:?}");
    assert!(before[0].3.starts_with("unknown composed class 'card'"), "{before:?}");
    server.open(&card);
    server.change(&card, ".card { padding: 2rem; }\n");
    assert_eq!(server.diagnostics(&button), Vec::<Said>::new());
}

/// Each "did you mean" the editor shows is a quick fix that makes the change it names, and with
/// every fix made the file has no diagnostics left. First an unknown property, an unknown
/// `@compose` class and an unknown `var()`; then, since a lowering error stops the build before
/// the `@compose` check runs, a compound's unknown variant and unknown option.
#[test]
fn a_named_replacement_is_a_quick_fix() {
    let dir = temp_dir("quick-fixes");
    let card = ".card { padding: 2rem; }\n:root { --accent: blue; }\n";
    fs::write(dir.join("card.ccss"), card).unwrap();
    let stages = [
        (
            ".button {\n  colr: blue;\n  @compose { crad; }\n  background: var(--accnt);\n}\n",
            vec![
                "Change `colr` to `color`",
                "Change `crad` to `card`",
                "Change `--accnt` to `--accent`",
            ],
            ".button {\n  color: blue;\n  @compose { card; }\n  background: var(--accent);\n}\n",
        ),
        (
            ".tag {\n  @variants {\n    size { sm { gap: 1px; } lg { gap: 2px; } }\n    \
             @compound { sise[lg] { color: red; } size[lgg] { color: blue; } }\n  }\n}\n",
            vec!["Change `sise` to `size`", "Change `lgg` to `lg`"],
            ".tag {\n  @variants {\n    size { sm { gap: 1px; } lg { gap: 2px; } }\n    \
             @compound { size[lg] { color: red; } size[lg] { color: blue; } }\n  }\n}\n",
        ),
    ];
    for (i, (text, titles, fixed)) in stages.into_iter().enumerate() {
        let path = dir.join(format!("stage{i}.ccss"));
        fs::write(&path, text).unwrap();
        let mut server = Server::start(&dir);
        server.open(&path);
        let diagnostics = server.published(&path);
        let mut text = text.to_string();
        let mut said = Vec::new();
        // From the last fix to the first, so each one's range still holds when it's made.
        for diagnostic in diagnostics.iter().rev() {
            let actions = server.code_actions(&path, &diagnostic["range"]["start"]);
            assert_eq!(actions.len(), 1, "{diagnostic}: {actions:?}");
            let action = &actions[0];
            assert_eq!(action["kind"], "quickfix", "{action}");
            assert_eq!(action["isPreferred"], true, "{action}");
            said.push(action["title"].as_str().unwrap().to_string());
            text = apply(&text, &path, action);
        }
        said.reverse();
        assert_eq!(said, titles, "stage {i}");
        assert_eq!(text, fixed, "stage {i}");
        server.change(&path, &text);
        assert_eq!(server.published(&path), Vec::<Value>::new(), "stage {i}");
    }
}

/// A missing `;` is a quick fix that adds it after the text before the name it's said at: before
/// a property in a rule, and before a custom property in a theme block. An extra one is a quick fix
/// that removes it. With it made the file has no diagnostics.
#[test]
fn a_missing_or_an_extra_semicolon_is_a_quick_fix() {
    let dir = temp_dir("semicolon-fixes");
    let stages = [
        (
            ".card {\n  color: red\n  padding: 1rem;\n}\n",
            "Add the `;` before `padding`",
            ".card {\n  color: red;\n  padding: 1rem;\n}\n",
        ),
        (
            "@palette[dark] {\n  --fg: #f0f0f0 /* text */\n  --red: #ff5555;\n}\n",
            "Add the `;` before `--red`",
            "@palette[dark] {\n  --fg: #f0f0f0 /* text */;\n  --red: #ff5555;\n}\n",
        ),
        (
            ".card {\n  color: red;;\n  padding: 1rem;\n}\n",
            "Remove the `;`",
            ".card {\n  color: red;\n  padding: 1rem;\n}\n",
        ),
        (
            "@palette[dark] {\n  --fg: #f0f0f0;;\n}\n",
            "Remove the `;`",
            "@palette[dark] {\n  --fg: #f0f0f0;\n}\n",
        ),
    ];
    for (i, (text, title, fixed)) in stages.into_iter().enumerate() {
        let path = dir.join(format!("stage{i}.ccss"));
        fs::write(&path, text).unwrap();
        let mut server = Server::start(&dir);
        server.open(&path);
        let diagnostics = server.published(&path);
        assert_eq!(diagnostics.len(), 1, "stage {i}: {diagnostics:?}");
        let actions = server.code_actions(&path, &diagnostics[0]["range"]["start"]);
        assert_eq!(actions.len(), 1, "stage {i}: {actions:?}");
        assert_eq!(actions[0]["title"], title, "stage {i}");
        let text = apply(text, &path, &actions[0]);
        assert_eq!(text, fixed, "stage {i}");
        server.change(&path, &text);
        assert_eq!(server.published(&path), Vec::<Value>::new(), "stage {i}");
        fs::remove_file(&path).unwrap();
    }
}

/// A comment's `--` names, like a table of a theme's tones, are prose: no diagnostic. A custom
/// property in quotes or without its `var()` is a warning whose quick fix writes the `var()`.
#[test]
fn a_custom_property_misread_is_a_quick_fix_and_a_comment_is_prose() {
    let dir = temp_dir("misread-names");
    fs::write(dir.join("theme.ccss"), ":root { --brand: blue; --label: \"Hi\"; }\n").unwrap();
    let prose = dir.join("prose.ccss");
    let table = "/* Tones:\n  --T-solid   dots and icons\n  --T-text    text in the tone\n*/\n\
                 .a {\n  color: var(--brand);\n}\n";
    fs::write(&prose, table).unwrap();
    let mut server = Server::start(&dir);
    server.open(&prose);
    server.send(json!({
        "jsonrpc": "2.0", "id": 3, "method": "textDocument/hover",
        "params": {
            "textDocument": { "uri": uri(&prose) },
            "position": { "line": 0, "character": 0 },
        },
    }));
    // The hover's answer comes after the file's diagnostics, so none were published for it.
    server.next(|m| {
        assert_ne!(m["method"], "textDocument/publishDiagnostics", "{m}");
        m["id"] == 3
    });

    let path = dir.join("misread.ccss");
    let text = ".b {\n  color: \"--brand\";\n  content: \"var(--label)\";\n  \
                padding: calc(--brand * 2);\n}\n";
    fs::write(&path, text).unwrap();
    server.open(&path);
    let diagnostics = server.published(&path);
    let mut text = text.to_string();
    let mut said = Vec::new();
    for diagnostic in diagnostics.iter().rev() {
        assert_eq!(diagnostic["severity"], 2, "{diagnostic}");
        let actions = server.code_actions(&path, &diagnostic["range"]["start"]);
        assert_eq!(actions.len(), 1, "{diagnostic}: {actions:?}");
        said.push(actions[0]["title"].as_str().unwrap().to_string());
        text = apply(&text, &path, &actions[0]);
    }
    said.reverse();
    assert_eq!(
        said,
        [
            "Change `\"--brand\"` to `var(--brand)`",
            "Change `\"var(--label)\"` to `var(--label)`",
            "Change `--brand` to `var(--brand)`",
        ]
    );
    let fixed = ".b {\n  color: var(--brand);\n  content: var(--label);\n  \
                 padding: calc(var(--brand) * 2);\n}\n";
    assert_eq!(text, fixed);
    server.change(&path, &text);
    assert_eq!(server.published(&path), Vec::<Value>::new());
}

/// What `ccss <file>`, which resolves scoped, says of the file at `path`, each as [`Said`].
fn scoped_build_says(dir: &Path, path: &Path) -> Vec<Said> {
    let out = Command::new(env!("CARGO_BIN_EXE_ccss"))
        .arg(path)
        .args(["--out-dir", dir.join("out").to_str().unwrap()])
        .output()
        .unwrap();
    let mut said = Vec::new();
    for line in String::from_utf8_lossy(&out.stderr).lines() {
        let (severity, line) = if let Some(line) = line.strip_prefix("error: ") {
            (1, line)
        } else if let Some(line) = line.strip_prefix("warning: ") {
            (2, line)
        } else {
            continue;
        };
        let (file, place, message) = ccss_compiler::diag::read(line).unwrap();
        assert_eq!(file, path.to_str().unwrap(), "{line}");
        let (line, column) = place.expect("the build says where");
        said.push((severity, line as u64, column as u64, message.to_string()));
    }
    said.sort();
    said
}

/// The labels of the completions for the file at `path` at 0-based `line` and `character`.
fn completions(server: &mut Server, path: &Path, line: u64, character: u64) -> Vec<String> {
    server.send(json!({
        "jsonrpc": "2.0", "id": 5, "method": "textDocument/completion",
        "params": {
            "textDocument": { "uri": uri(path) },
            "position": { "line": line, "character": character },
        },
    }));
    let answer = server.next(|m| m["id"] == 5);
    let items = answer["result"]["items"].as_array().unwrap();
    items.iter().map(|item| item["label"].as_str().unwrap().to_string()).collect()
}

/// Helix filters what it's sent by what comes after the last `-` typed, so `color` would be first for
/// `background-co`: it isn't sent.
#[test]
fn a_completion_holds_only_what_the_name_typed_could_become() {
    let dir = temp_dir("typed");
    let path = dir.join("card.ccss");
    let src = "@palette[dark] { --ink-soft: red; --soft: red; }\n.focus-ring { top: 0; }\n.ring { top: 0; }\n\
               .card {\n  background-co: var(--ink-s);\n  @compose { focus-r; }\n}\n";
    fs::write(&path, src).unwrap();
    let mut server = Server::start(&dir);
    server.open(&path);
    let properties = completions(&mut server, &path, 4, 15);
    assert!(properties.contains(&"background-color".to_string()), "{properties:?}");
    assert!(!properties.contains(&"color".to_string()), "{properties:?}");
    // A client that keeps a complete list wouldn't have `color` once `background-` is deleted.
    for (line, character, narrowed) in [(4, 15, true), (4, 2, false), (5, 20, true), (5, 13, false)] {
        let answer = asked(&mut server, "textDocument/completion", &path, Some((line, character)));
        assert_eq!(answer["isIncomplete"], narrowed, "{line}:{character}");
    }
    assert_eq!(completions(&mut server, &path, 4, 28), ["--ink-soft"]);
    assert_eq!(completions(&mut server, &path, 5, 20), ["focus-ring"]);
}

/// The files the definitions of the symbol at 0-based `line` and `character` are in.
fn defined_in(server: &mut Server, path: &Path, line: u64, character: u64) -> Vec<String> {
    server.send(json!({
        "jsonrpc": "2.0", "id": 6, "method": "textDocument/definition",
        "params": {
            "textDocument": { "uri": uri(path) },
            "position": { "line": line, "character": character },
        },
    }));
    let answer = server.next(|m| m["id"] == 6);
    let locations = answer["result"].as_array().cloned().unwrap_or_default();
    let file = |l: &Value| l["uri"].as_str().unwrap().rsplit('/').next().unwrap().to_string();
    locations.iter().map(file).collect()
}

/// In a project whose `ccss.json` says `"resolution": "scoped"`, each file is checked as
/// `ccss <file>` checks it, with only the files it imports: two files' `.button`s aren't a
/// duplicate, and composing a class from a file not imported is the build's error until the
/// `@import` is written. Completion and definition reach only those files' classes. A change to
/// the `resolution` is followed at the next change to a file.
#[test]
fn a_scoped_file_is_checked_with_only_the_files_it_imports() {
    let dir = temp_dir("scoped");
    let config = dir.join("ccss.json");
    fs::write(&config, r#"{ "resolution": "scoped" }"#).unwrap();
    let a = dir.join("a.ccss");
    fs::write(&a, ".button {\n  color: red;\n}\n").unwrap();
    fs::write(dir.join("ring.ccss"), ".focus-ring {\n  outline: 2px solid;\n}\n").unwrap();
    let b = dir.join("b.ccss");
    let unimported = ".button {\n  color: blue;\n}\n.card {\n  @compose { focus-ring; }\n}\n";
    fs::write(&b, unimported).unwrap();
    let build = scoped_build_says(&dir, &b);
    assert_eq!(build.len(), 1, "the build says {build:?}");
    assert!(build[0].3.starts_with("unknown composed class 'focus-ring'"), "{build:?}");
    assert_eq!(scoped_build_says(&dir, &a), Vec::<Said>::new());

    let mut server = Server::start(&dir);
    server.open(&a);
    server.open(&b);
    assert_eq!(server.diagnostics(&b), build);
    // The hover's answer comes after the diagnostics of opening both files: none for `a.ccss`.
    server.send(json!({
        "jsonrpc": "2.0", "id": 3, "method": "textDocument/hover",
        "params": {
            "textDocument": { "uri": uri(&a) },
            "position": { "line": 0, "character": 0 },
        },
    }));
    server.next(|m| {
        assert_ne!(m["params"]["uri"], uri(&a).as_str(), "{m}");
        m["id"] == 3
    });
    let offered = completions(&mut server, &b, 4, 13);
    assert!(offered.contains(&"card".to_string()) && offered.contains(&"button".to_string()));
    assert!(!offered.contains(&"focus-ring".to_string()), "{offered:?}");
    assert_eq!(defined_in(&mut server, &b, 0, 2), ["b.ccss"]);

    let imported = format!("@import \"./ring.ccss\";\n{unimported}");
    server.change(&b, &imported);
    assert_eq!(server.diagnostics(&b), Vec::<Said>::new());
    assert!(completions(&mut server, &b, 5, 13).contains(&"focus-ring".to_string()));
    assert_eq!(defined_in(&mut server, &b, 5, 15), ["ring.ccss"]);

    fs::write(&config, "{}").unwrap();
    server.change(&b, &imported);
    let global = server.diagnostics(&b);
    assert!(global.iter().any(|d| d.3.starts_with("duplicate class 'button'")), "{global:?}");
}

/// What hover says at 0-based `line` and `character`, as markdown; empty for no hover.
fn hover(server: &mut Server, path: &Path, line: u64, character: u64) -> String {
    server.send(json!({
        "jsonrpc": "2.0", "id": 7, "method": "textDocument/hover",
        "params": {
            "textDocument": { "uri": uri(path) },
            "position": { "line": line, "character": character },
        },
    }));
    let answer = server.next(|m| m["id"] == 7);
    answer["result"]["contents"]["value"].as_str().unwrap_or_default().to_string()
}

/// The CSS the build wrote into `dir`'s `out`.
fn built_css(dir: &Path) -> String {
    let mut css = String::new();
    for entry in fs::read_dir(dir.join("out")).unwrap() {
        let file = entry.unwrap().path();
        if file.extension().is_some_and(|e| e == "css") {
            css.push_str(&fs::read_to_string(file).unwrap());
        }
    }
    css
}

/// The variable hover names for the first property of each `@inject` block in `text`, the text
/// of the open file at `path`.
fn hovered_injects(server: &mut Server, path: &Path, text: &str) -> Vec<String> {
    let mut minted = Vec::new();
    for (line, said) in text.lines().enumerate() {
        let Some(at) = said.find("@inject { ") else { continue };
        let markdown = hover(server, path, line as u64, (at + "@inject { ".len()) as u64);
        let name = markdown
            .split_once("mints **`")
            .and_then(|(_, rest)| rest.split_once("`**"))
            .map(|(name, _)| name.to_string());
        minted.push(name.unwrap_or_else(|| panic!("line {line}: no variable in {markdown:?}")));
    }
    minted
}

/// Hover on a property in `@inject` names the variable the build sets that property to, in each
/// place an `@inject` can be: a class's top level, a state block, a variant's option, a state
/// block in an option, a nested class and a descendant rule.
#[test]
fn hover_on_an_inject_property_names_the_variable_the_build_mints() {
    let dir = temp_dir("inject-hover");
    let path = dir.join("button.ccss");
    let text = "\
.button {
  @inject { color; }
  &:hover { @inject { color; } }
  @variants {
    intent {
      danger {
        @inject { color; }
        &:hover { @inject { color; } }
      }
    }
  }
  .title { @inject { color; } }
  svg { @inject { width; } }
}
";
    fs::write(&path, text).unwrap();
    assert_eq!(build_says(&dir, &path), Vec::<Said>::new());
    let css = built_css(&dir);

    let mut server = Server::start(&dir);
    server.open(&path);
    let minted = hovered_injects(&mut server, &path, text);
    for name in &minted {
        assert!(css.contains(&format!("var({name})")), "{name} isn't in {css}");
    }
    assert_eq!(
        minted,
        [
            "--button-color",
            "--button-color-hover",
            "--button-intent-danger-color",
            "--button-intent-danger-color-hover",
            "--button-title-color",
            "--button-svg-width",
        ]
    );
}

/// In a scoped project as in a global one, hover on `@inject` names the variable the file's build
/// uses, here in a nested class named as another file's class (the server lowers a scoped file
/// apart from the global files, with none of their class names).
#[test]
fn hover_on_an_inject_names_the_variable_in_either_resolution() {
    for scoped in [false, true] {
        let dir = temp_dir(if scoped { "inject-hover-scoped" } else { "inject-hover-global" });
        if scoped {
            fs::write(dir.join("ccss.json"), r#"{ "resolution": "scoped" }"#).unwrap();
        }
        fs::write(dir.join("title.ccss"), ".title {\n  color: red;\n}\n").unwrap();
        let path = dir.join("card.ccss");
        let text = ".card {\n  .title { @inject { color; } }\n}\n";
        fs::write(&path, text).unwrap();
        let build = if scoped { scoped_build_says(&dir, &path) } else { build_says(&dir, &path) };
        assert_eq!(build, Vec::<Said>::new());
        let css = built_css(&dir);

        let mut server = Server::start(&dir);
        server.open(&path);
        let minted = hovered_injects(&mut server, &path, text);
        assert_eq!(minted.len(), 1);
        assert!(css.contains(&format!("var({})", minted[0])), "{minted:?} isn't in {css}");
    }
}

/// In a scoped project, a change to a file another imports changes what the importer's check
/// finds: renaming the class it composes is its error, and renaming it back clears it.
#[test]
fn a_scoped_files_diagnostics_follow_a_change_to_a_file_it_imports() {
    let dir = temp_dir("scoped-imported");
    fs::write(dir.join("ccss.json"), r#"{ "resolution": "scoped" }"#).unwrap();
    let ring = dir.join("ring.ccss");
    let defined = ".focus-ring {\n  outline: 2px solid;\n}\n";
    fs::write(&ring, defined).unwrap();
    let card = dir.join("card.ccss");
    fs::write(&card, "@import \"./ring.ccss\";\n.card {\n  @compose { focus-ring; }\n}\n").unwrap();
    let mut server = Server::start(&dir);
    server.open(&card);
    server.open(&ring);

    let renamed = ".focus-halo {\n  outline: 2px solid;\n}\n";
    fs::write(&ring, renamed).unwrap();
    let build = scoped_build_says(&dir, &card);
    assert!(build[0].3.starts_with("unknown composed class 'focus-ring'"), "{build:?}");
    server.change(&ring, renamed);
    assert_eq!(server.diagnostics(&card), build);

    server.change(&ring, defined);
    assert_eq!(server.diagnostics(&card), Vec::<Said>::new());
}

/// What the server answers to `method` for the file at `path`, at `position` where it's given.
fn asked(server: &mut Server, method: &str, path: &Path, position: Option<(u64, u64)>) -> Value {
    let mut params = json!({ "textDocument": { "uri": uri(path) } });
    if let Some((line, character)) = position {
        params["position"] = json!({ "line": line, "character": character });
    }
    server.send(json!({ "jsonrpc": "2.0", "id": 8, "method": method, "params": params }));
    server.next(|m| m["id"] == 8)["result"].clone()
}

/// Each swatch in the file at `path`: its line and column from 0, and its color in bytes.
fn swatches(server: &mut Server, path: &Path) -> Vec<(u64, u64, [u8; 4])> {
    let colors = asked(server, "textDocument/documentColor", path, None);
    let swatch = |c: &Value| {
        let byte = |part: &str| (c["color"][part].as_f64().unwrap() * 255.0).round() as u8;
        (
            c["range"]["start"]["line"].as_u64().unwrap(),
            c["range"]["start"]["character"].as_u64().unwrap(),
            [byte("red"), byte("green"), byte("blue"), byte("alpha")],
        )
    };
    colors.as_array().unwrap().iter().map(swatch).collect()
}

/// A project that references a library's tokens, in the form Tailwind writes its theme.
fn token_project(name: &str) -> PathBuf {
    let dir = temp_dir(name);
    fs::write(dir.join("ccss.json"), r#"{ "references": ["lib/theme.css", "./script.css"] }"#).unwrap();
    fs::create_dir_all(dir.join("node_modules/lib")).unwrap();
    fs::write(
        dir.join("node_modules/lib/theme.css"),
        "@theme default {\n  --color-red-500: oklch(63.7% 0.237 25.331);\n  /* One step. */\n  --spacing: 0.25rem;\n}\n",
    )
    .unwrap();
    fs::write(dir.join("script.css"), "@property --set-by-script {}\n").unwrap();
    dir
}

/// A custom property a reference sheet declares is shown as the project's own are: hover gives its
/// value and its sheet, completion offers it, and go-to-definition opens the sheet at it. Hover
/// says "undeclared" of what the `var()` check reports, and of nothing else.
#[test]
fn a_reference_sheets_tokens_are_shown_completed_and_opened() {
    let dir = token_project("tokens");
    let path = dir.join("card.ccss");
    let text = "\
@property --optional {}
.card {
  color: var(--color-red-500);
  padding: var(--spacing);
  width: var(--set-by-script);
  height: var(--optional);
  margin: var(--color-redd-500);
}
";
    fs::write(&path, text).unwrap();
    let mut server = Server::start(&dir);
    server.open(&path);
    let said = server.diagnostics(&path);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].3.starts_with("unknown custom property `--color-redd-500`"), "{said:?}");

    assert_eq!(
        hover(&mut server, &path, 2, 15),
        "#fb2c36\n\n**`--color-red-500`**\n\n\
         - `lib/theme.css @theme default`: `oklch(63.7% 0.237 25.331)`\n"
    );
    assert_eq!(
        hover(&mut server, &path, 3, 17),
        "**`--spacing`**\n\n- `lib/theme.css @theme default`: `0.25rem`\n\nOne step.\n"
    );
    assert_eq!(
        hover(&mut server, &path, 4, 15),
        "**`--set-by-script`**\n\n- `./script.css @property`: no value\n"
    );
    assert_eq!(
        hover(&mut server, &path, 5, 16),
        "**`--optional`**\n\n_declared, with no value to show_"
    );
    assert!(hover(&mut server, &path, 6, 16).contains("**undeclared**"));

    let answer = asked(&mut server, "textDocument/completion", &path, Some((2, 15)));
    let items = answer["items"].as_array().unwrap();
    let item = |label: &str| items.iter().find(|i| i["label"] == label).unwrap_or_else(|| panic!("{label}"));
    let red = item("--color-red-500");
    // 16 is LSP's Color, 6 its Variable.
    assert_eq!((&red["kind"], &red["detail"]), (&json!(16), &json!("oklch(63.7% 0.237 25.331)")));
    assert!(red["documentation"]["value"].as_str().unwrap().starts_with("#fb2c36\n"), "{red}");
    let spacing = item("--spacing");
    assert_eq!((&spacing["kind"], &spacing["detail"]), (&json!(6), &json!("0.25rem")));
    let script = item("--set-by-script");
    assert_eq!((&script["kind"], &script["detail"]), (&json!(6), &Value::Null));

    let at = asked(&mut server, "textDocument/definition", &path, Some((2, 15)));
    assert_eq!(at.as_array().unwrap().len(), 1, "{at}");
    let sheet = fs::canonicalize(dir.join("node_modules/lib/theme.css")).unwrap();
    assert_eq!(at[0]["uri"], uri(&sheet));
    assert_eq!(at[0]["range"]["start"], json!({ "line": 1, "character": 2 }));

    assert_eq!(swatches(&mut server, &path), [(2, 13, [0xfb, 0x2c, 0x36, 255])]);
}

/// A swatch is one color, so a `var()` has one only where all its values are that color: an alias
/// of a token has the token's, one the theme's variants set apart has none, and nor has one
/// declared as itself. The swatches are the open text's, also while it doesn't parse.
#[test]
fn a_swatch_is_shown_only_for_a_var_that_is_one_color() {
    let dir = token_project("swatches");
    fs::write(
        dir.join("theme.ccss"),
        "\
@palette[light] { --danger: var(--color-red-500); --page: white; --ink: #000; --todo: unset; }
@palette[dark] { --danger: var(--color-red-500); --page: black; --ink: unset; --todo: unset; }
:root { --a: var(--b); --b: var(--a); --veil: rgb(0 0 0 / 50%); --text: currentColor; }
",
    )
    .unwrap();
    let path = dir.join("card.ccss");
    let text = "\
.card {
  color: var(--danger);
  background: var(--page);
  fill: var(--ink);
  stroke: var(--todo);
  outline-color: var(--a);
  border: 1px solid var(--veil);
  caret-color: var(--text);
  /* var(--danger) */
}
";
    fs::write(&path, text).unwrap();
    let mut server = Server::start(&dir);
    server.open(&path);
    let red = [0xfb, 0x2c, 0x36, 255];
    assert_eq!(
        swatches(&mut server, &path),
        [(1, 13, red), (3, 12, [0, 0, 0, 255]), (6, 24, [0, 0, 0, 128])]
    );

    // A line added above, and a declaration half written: the swatch is where the name is now.
    server.change(&path, ".card {\n  \n  color: var(--danger);\n  width: \n");
    assert_eq!(swatches(&mut server, &path), [(2, 13, red)]);
}

/// The editor says of an outside class in `@compose` what the build says, in both resolutions: one
/// from a reference sheet is known, one that can't be composed or that a class of the project
/// shares its name with is the build's error, and a change to the sheet is followed at the next
/// change to a file.
#[test]
fn a_class_of_a_reference_sheet_is_checked_as_the_build_checks_it() {
    for resolution in ["global", "scoped"] {
        let dir = temp_dir(&format!("outside_{resolution}"));
        let config = format!(r#"{{ "references": ["./lib.css"], "resolution": "{resolution}" }}"#);
        fs::write(dir.join("ccss.json"), config).unwrap();
        let sheet = dir.join("lib.css");
        fs::write(&sheet, ".p-2 { padding: 8px; }\n.m-2 { margin: 8px; }\n.x { @apply p-2; }\n").unwrap();
        let path = dir.join("card.ccss");
        let says = |text: &str| {
            fs::write(&path, text).unwrap();
            match resolution {
                "global" => build_says(&dir, &path),
                _ => scoped_build_says(&dir, &path),
            }
        };
        let mut server = Server::start(&dir);
        let good = ".card {\n  @compose { p-2; }\n}\n";
        assert_eq!(says(good), Vec::<Said>::new());
        let mut last = Vec::new();
        for (i, text) in [
            ".card {\n  @compose { p-2; x; p-3; }\n}\n",
            ".card {\n  @compose { p-2; p-3; }\n}\n",
            ".m-2 { top: 0; }\n.card {\n  @compose { m-2; }\n}\n",
        ]
        .iter()
        .enumerate()
        {
            last = says(text);
            assert!(!last.is_empty(), "{resolution}: the build says nothing of {text}");
            if i == 0 {
                server.open(&path);
            } else {
                server.change(&path, text);
            }
            assert_eq!(server.diagnostics(&path), last, "{resolution}: {text}");
        }
        assert!(last[0].3.starts_with("'m-2' names two classes"), "{last:?}");
        server.change(&path, good);
        assert_eq!(server.diagnostics(&path), Vec::<Said>::new(), "{resolution}");

        fs::write(&sheet, ".p-4 { padding: 16px; }\n").unwrap();
        let later = std::time::SystemTime::now() + Duration::from_secs(5);
        fs::File::options().write(true).open(&sheet).unwrap().set_modified(later).unwrap();
        server.change(&path, good);
        let said = server.diagnostics(&path);
        assert_eq!(said, says(good), "{resolution}");
        assert!(said[0].3.starts_with("unknown composed class 'p-2'"), "{resolution}: {said:?}");
    }
}

/// A class of a reference sheet is shown as the project's own are, in either resolution: completion
/// offers it with its rules, after the project's; hover gives its rules, its sheet, the package with
/// the version installed and the comment above it; go-to-definition opens the sheet at it.
#[test]
fn a_reference_sheets_classes_are_shown_completed_and_opened() {
    for resolution in ["global", "scoped"] {
        let dir = temp_dir(&format!("classes_{resolution}"));
        let config = format!(r#"{{ "references": ["lib/ui.css"], "resolution": "{resolution}" }}"#);
        fs::write(dir.join("ccss.json"), config).unwrap();
        fs::create_dir_all(dir.join("node_modules/lib")).unwrap();
        fs::write(dir.join("node_modules/lib/package.json"), r#"{ "name": "lib", "version": "2.1.0" }"#)
            .unwrap();
        let sheet = "\
/* The library. */

@layer lib {
  /** A button.
   *  Use one per form. */
  .btn { color: red; &:hover { @media (hover: hover) { color: blue; } } }
  .btn-lg, .w-1\\/2 { width: 50%; }
  .badge { top: 1px; }
}
";
        fs::write(dir.join("node_modules/lib/ui.css"), sheet).unwrap();
        let path = dir.join("card.ccss");
        fs::write(&path, ".badge { top: 0; }\n.card {\n  @compose { btn; w-1/2; }\n}\n").unwrap();
        let mut server = Server::start(&dir);
        server.open(&path);

        assert_eq!(
            hover(&mut server, &path, 2, 14),
            "class **`btn`** of the reference sheet `lib/ui.css` (lib 2.1.0)\n\n\
             A button.\nUse one per form.\n\n\
             ```css\n.btn {\n  color: red;\n}\n\
             @media (hover: hover) {\n  .btn:hover {\n    color: blue;\n  }\n}\n```"
        );
        let halved = hover(&mut server, &path, 2, 21);
        assert!(halved.starts_with("class **`w-1/2`** of the reference sheet `lib/ui.css`"), "{halved}");
        assert!(!halved.contains("A button"), "{halved}");

        let at = asked(&mut server, "textDocument/definition", &path, Some((2, 14)));
        assert_eq!(at.as_array().unwrap().len(), 1, "{at}");
        let opened = fs::canonicalize(dir.join("node_modules/lib/ui.css")).unwrap();
        assert_eq!(at[0]["uri"], uri(&opened));
        assert_eq!(at[0]["range"]["start"], json!({ "line": 5, "character": 2 }));
        assert_eq!(at[0]["range"]["end"], json!({ "line": 5, "character": 6 }));

        // The project's own class is that, whatever the sheet has.
        assert_eq!(defined_in(&mut server, &path, 0, 2), ["card.ccss"], "{resolution}");
        assert!(hover(&mut server, &path, 0, 2).starts_with("component **`.badge`**"), "{resolution}");

        // At the start of `btn`, then in `w-1/2` past its `/`.
        let answer = asked(&mut server, "textDocument/completion", &path, Some((2, 13)));
        let items = answer["items"].as_array().unwrap();
        let labels: Vec<&str> = items.iter().map(|i| i["label"].as_str().unwrap()).collect();
        assert_eq!(labels, ["badge", "card", "btn", "btn-lg", "w-1/2"], "{resolution}");
        let btn = &items[2];
        assert_eq!((&btn["kind"], &btn["detail"]), (&json!(7), &json!("lib/ui.css")));
        assert!(btn["documentation"]["value"].as_str().unwrap().contains("color: red;"), "{btn}");
        assert_eq!(answer["isIncomplete"], false);
        let answer = asked(&mut server, "textDocument/completion", &path, Some((2, 22)));
        let half = answer["items"].as_array().unwrap().last().unwrap().clone();
        assert_eq!(half["textEdit"]["newText"], "w-1/2");
        assert_eq!(half["textEdit"]["range"]["start"], json!({ "line": 2, "character": 18 }));
    }
}

/// A project whose `ccss.json` names the Tailwind generator, with what the Vite plugin has written:
/// the sheet `made`, and the list of names.
fn tailwind_project(name: &str, resolution: &str, made: &str) -> (PathBuf, PathBuf) {
    let dir = temp_dir(name);
    let config = format!(
        r#"{{ "generators": {{ "tailwind": {{ "entry": "./app.css" }} }}, "resolution": "{resolution}" }}"#
    );
    fs::write(dir.join("ccss.json"), config).unwrap();
    let generated = dir.join("node_modules/.cache/vite-plugin-ccss/generated");
    fs::create_dir_all(&generated).unwrap();
    fs::write(generated.join("tailwind.css"), made).unwrap();
    let list = json!({
        "from": "x",
        "variants": ["hover", "dark", "data-["],
        "utilities": [
            { "modifiers": [], "names": ["p-2", "p-4", "p-10", "flex"] },
            { "modifiers": ["20", "50"], "names": ["bg-brand"] },
        ],
    });
    fs::write(generated.join("tailwind.names.json"), list.to_string()).unwrap();
    (dir, generated)
}

/// Tailwind's names are completed from the list the plugin wrote: its variants and utilities after
/// the variants typed, and a utility's modifiers, each saying what it is; one the project composes
/// already, with its rules. The characters that go on with a class ask for nothing elsewhere.
#[test]
fn a_generators_names_are_completed_from_its_list() {
    let (dir, _) = tailwind_project("names", "global", ".p-4 {\n  padding: 1rem;\n}\n.w-\\[13px\\] { width: 13px; }\n");
    let path = dir.join("card.ccss");
    let text = ".flex { top: 0; }\n.card {\n  @compose { p-4; dark:p; bg-brand/; w; }\n  transition: 0.5s;\n}\n";
    fs::write(&path, text).unwrap();
    let mut server = Server::start(&dir);
    server.open(&path);
    let line = text.lines().nth(2).unwrap();
    let mut at = |typed: &str| {
        let character = line.find(typed).unwrap() + typed.len();
        let answer = asked(&mut server, "textDocument/completion", &path, Some((2, character as u64)));
        // A longer name can be nearer than those sent.
        assert_eq!(answer["isIncomplete"], true);
        answer["items"].as_array().unwrap().clone()
    };
    let said = |items: &[Value], key: &str| -> Vec<String> {
        items.iter().map(|i| i[key].as_str().unwrap_or("").to_string()).collect()
    };

    let all = at("{ ");
    // Its own class is the project's, once.
    assert_eq!(
        said(&all, "label"),
        ["card", "flex", "w-[13px]", "hover:", "dark:", "data-[", "p-2", "p-4", "p-10", "bg-brand"]
    );
    assert_eq!(said(&all, "detail")[2..5], ["tailwind (generated)", "tailwind variant", "tailwind variant"]);
    assert_eq!(said(&all, "detail")[9], "tailwind utility");
    assert!(all[7]["documentation"]["value"].as_str().unwrap().contains("padding: 1rem;"), "{}", all[7]);
    assert_eq!(all[6]["documentation"], Value::Null);
    // The project's first, then these as listed, where the client finds them as near.
    let mut sorted = said(&all[2..], "sortText");
    sorted.sort();
    assert_eq!(sorted, said(&all[2..], "sortText"));
    assert!(sorted[0].as_str() > "z");

    let dark = at("dark:p");
    assert_eq!(said(&dark, "label"), ["p-2", "p-4", "p-10"]);
    assert_eq!(dark[0]["textEdit"]["newText"], "dark:p-2");
    assert_eq!(dark[0]["filterText"], "dark:p-2");
    let start = line.find("dark").unwrap();
    assert_eq!(dark[0]["textEdit"]["range"]["start"], json!({ "line": 2, "character": start }));
    assert_eq!(said(&at("bg-brand/"), "label"), ["bg-brand/20", "bg-brand/50"]);

    for (line, character, trigger, some) in [(3, 16, ".", false), (3, 16, " ", true), (2, 35, "/", true)] {
        server.send(json!({
            "jsonrpc": "2.0", "id": 9, "method": "textDocument/completion",
            "params": {
                "textDocument": { "uri": uri(&path) },
                "position": { "line": line, "character": character },
                "context": { "triggerKind": 2, "triggerCharacter": trigger },
            },
        }));
        let answer = server.next(|m| m["id"] == 9);
        assert_eq!(!answer["result"]["items"].as_array().unwrap().is_empty(), some, "{trigger}");
    }
}

/// A utility Tailwind lists and hasn't made is no error: the editor says what makes it, and stops
/// once the sheet has it, with no change to a `.ccss` file; so does an unknown class once it's made. One
/// Tailwind doesn't list is the build's error.
#[test]
fn a_utility_waits_for_its_sheet_without_an_error() {
    for resolution in ["global", "scoped"] {
        let (dir, generated) = tailwind_project(&format!("awaited_{resolution}"), resolution, "\n");
        let path = dir.join("card.ccss");
        fs::write(&path, ".card {\n  @compose { dark:p-4; w-[13px]; }\n}\n").unwrap();
        let mut server = Server::start(&dir);
        server.open(&path);
        let said = server.diagnostics(&path);
        assert_eq!(said.len(), 2, "{said:?}");
        let awaited = "'dark:p-4' is tailwind's, and isn't in its sheet yet: the dev server adds it when \
                       the file is saved, and so does a Vite build or `ccss-types`";
        assert!(said[0].3.starts_with("unknown composed class 'w-[13px]'"), "{said:?}");
        // 3 is LSP's Information.
        assert_eq!((said[0].0, &said[1]), (1, &(3, 2, 14, awaited.to_string())), "{resolution}");
        assert_eq!(hover(&mut server, &path, 1, 14), awaited);

        let sheet = generated.join("tailwind.css");
        fs::write(&sheet, ".dark\\:p-4:is(.dark *) { padding: 1rem; }\n.w-\\[13px\\] { width: 13px; }\n").unwrap();
        let later = std::time::SystemTime::now() + Duration::from_secs(5);
        fs::File::options().write(true).open(&sheet).unwrap().set_modified(later).unwrap();
        assert_eq!(server.diagnostics(&path), Vec::<Said>::new(), "{resolution}");
    }
}

/// A completion holds 200 classes from outside the project at most, a sheet's and a generator's together,
/// and says there are more.
#[test]
fn a_completion_holds_the_nearest_classes_and_says_there_are_more() {
    let sheet: String = (0..150).map(|i| format!(".lib-{i} {{ top: {i}px; }}\n")).collect();
    let (dir, generated) = tailwind_project("many", "global", &sheet);
    let names: Vec<String> = (0..150).map(|i| format!("tw-{i}")).collect();
    let list = json!({ "variants": [], "utilities": [{ "modifiers": [], "names": names }] }).to_string();
    fs::write(generated.join("tailwind.names.json"), list).unwrap();
    let path = dir.join("card.ccss");
    fs::write(&path, ".card {\n  @compose { tw-149; }\n}\n").unwrap();
    let mut server = Server::start(&dir);
    server.open(&path);
    assert_eq!(completions(&mut server, &path, 1, 13).len(), 1 + 200);
    assert_eq!(completions(&mut server, &path, 1, 19), ["tw-149"]);

    // A library's alone.
    let (dir, sheet) = (temp_dir("many_library"), sheet.repeat(2).replace(".lib-", ".l-"));
    let sheet = sheet + &(0..150).map(|i| format!(".m-{i} {{ top: 0; }}\n")).collect::<String>();
    fs::write(dir.join("ccss.json"), r#"{ "references": ["./lib.css"] }"#).unwrap();
    fs::write(dir.join("lib.css"), sheet).unwrap();
    let path = dir.join("card.ccss");
    fs::write(&path, ".card {\n  @compose { m-1; }\n}\n").unwrap();
    let mut server = Server::start(&dir);
    server.open(&path);
    let answer = asked(&mut server, "textDocument/completion", &path, Some((1, 13)));
    assert_eq!((answer["items"].as_array().unwrap().len(), &answer["isIncomplete"]), (201, &json!(true)));
    let answer = asked(&mut server, "textDocument/completion", &path, Some((1, 15)));
    assert_eq!((answer["items"].as_array().unwrap().len(), &answer["isIncomplete"]), (150, &json!(true)));
}

/// A generator's list written again is read while the editor sends nothing.
#[test]
fn a_changed_list_of_names_is_read_while_nothing_arrives() {
    let (dir, generated) = tailwind_project("list_alone", "global", "\n");
    let path = dir.join("card.ccss");
    fs::write(&path, ".card {\n  @compose { tab; }\n}\n").unwrap();
    let mut server = Server::start(&dir);
    server.open(&path);
    assert_eq!(server.diagnostics(&path)[0].0, 1);
    let list = generated.join("tailwind.names.json");
    fs::write(&list, r#"{ "variants": [], "utilities": [{ "modifiers": [], "names": ["tab"] }] }"#).unwrap();
    let later = std::time::SystemTime::now() + Duration::from_secs(5);
    fs::File::options().write(true).open(&list).unwrap().set_modified(later).unwrap();
    let said = server.diagnostics(&path);
    assert!(said[0].0 == 3 && said[0].3.starts_with("'tab' is tailwind's"), "{said:?}");
}

/// Formatting a document changes it to what `--format-stdin` writes, whatever the editor's tabs, and
/// changes nothing in a formatted one or in one that doesn't parse.
#[test]
fn a_document_is_formatted_as_the_command_formats_it() {
    let dir = temp_dir("format");
    let path = dir.join("card.ccss");
    let text = "/* é😀 */.card{color:red;/* 😀 */  fill:red}\n\n\n.b {\n\tmargin: 0;\n}\n\
                .c {\n  transition: color 1s, fill 1s;\n}\n";
    fs::write(&path, text).unwrap();
    let command = |text: &str, args: &[&str]| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ccss"))
            .arg("--format-stdin")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
    };
    let formatting = |server: &mut Server| {
        server.send(json!({
            "jsonrpc": "2.0", "id": 9, "method": "textDocument/formatting",
            "params": {
                "textDocument": { "uri": uri(&path) },
                "options": { "tabSize": 8, "insertSpaces": false },
            },
        }));
        server.next(|m| m["id"] == 9)["result"].clone()
    };
    for args in [&[][..], &["--print-width", "20"]] {
        let mut server = Server::start_with(&dir, args);
        server.open(&path);
        let edits = formatting(&mut server);
        let formatted = apply_edits(text, edits.as_array().unwrap());
        assert_eq!(formatted, command(text, args));
        assert_eq!(formatted.contains("color 1s,\n"), !args.is_empty(), "{formatted}");
        server.change(&path, &formatted);
        assert_eq!(formatting(&mut server), json!([]));
        server.change(&path, ".card { color: ");
        assert_eq!(formatting(&mut server), Value::Null);
    }
}

/// A change to a `ccss.json` is followed while the editor sends nothing.
#[test]
fn a_changed_config_is_read_while_nothing_arrives() {
    let dir = token_project("config_alone");
    let config = dir.join("ccss.json");
    fs::write(&config, "{}").unwrap();
    let path = dir.join("card.ccss");
    fs::write(&path, ".card { color: var(--color-red-500); }\n").unwrap();
    let mut server = Server::start(&dir);
    server.open(&path);
    assert_eq!(server.diagnostics(&path).len(), 1);
    fs::write(&config, r#"{ "references": ["lib/theme.css"] }"#).unwrap();
    let later = std::time::SystemTime::now() + Duration::from_secs(5);
    fs::File::options().write(true).open(&config).unwrap().set_modified(later).unwrap();
    assert_eq!(server.diagnostics(&path), Vec::<Said>::new());
}

/// The answer to `method` with `params`, or its error's message.
fn answered(server: &mut Server, method: &str, params: Value) -> Result<Value, String> {
    server.send(json!({ "jsonrpc": "2.0", "id": 9, "method": method, "params": params }));
    let answer = server.next(|m| m["id"] == 9);
    match answer["error"]["message"].as_str() {
        Some(message) => Err(message.to_string()),
        None => Ok(answer["result"].clone()),
    }
}

/// Where `needle`'s `nth` occurrence starts in `text`, as LSP counts.
fn position(text: &str, needle: &str, nth: usize) -> Value {
    let at = text.match_indices(needle).nth(nth).unwrap().0;
    let line = text[..at].matches('\n').count();
    let start = text[..at].rfind('\n').map_or(0, |n| n + 1);
    json!({ "line": line, "character": text[start..at].encode_utf16().count() })
}

/// The places named by what's at `position` of the file at `path`, each `<file>:<line>:<column>`
/// from 1, in the order answered.
fn references(server: &mut Server, path: &Path, position: &Value, declarations: bool) -> Vec<String> {
    let params = json!({
        "textDocument": { "uri": uri(path) }, "position": position,
        "context": { "includeDeclaration": declarations },
    });
    let found = answered(server, "textDocument/references", params).unwrap();
    let place = |l: &Value| {
        let start = &l["range"]["start"];
        let file = l["uri"].as_str().unwrap().rsplit('/').next().unwrap();
        let from_1 = |part: &str| start[part].as_u64().unwrap() + 1;
        format!("{file}:{}:{}", from_1("line"), from_1("character"))
    };
    found.as_array().unwrap().iter().map(place).collect()
}

/// Rename what's at `position` of the file at `path` and write what it changes, each file's edits
/// made to its text on disk.
fn rename(server: &mut Server, path: &Path, position: &Value, new: &str) -> Result<(), String> {
    let params = json!({ "textDocument": { "uri": uri(path) }, "position": position, "newName": new });
    let changes = answered(server, "textDocument/rename", params)?;
    for (uri, edits) in changes["changes"].as_object().unwrap() {
        let path = uri.strip_prefix("file://").unwrap();
        let text = fs::read_to_string(path).unwrap();
        fs::write(path, apply_edits(&text, edits.as_array().unwrap())).unwrap();
    }
    Ok(())
}

const CARD: &str = "\
.card {
  @inject { color; }
  padding: var(--gap);
  transition: --gap 1s;
  .title { color: red; }
  &:hover { @compose { ring; } }
}
";
const TITLE: &str = ".title {\n  @compose { ring; card; }\n}\n.card > .title { margin: var(--gap); }\n";
const THEME: &str = "\
@constants { --gap: 4px; }
@palette[dark] { --card-color: red; }
@palette[light] { --card-color: blue; }
[data-theme-palette=\"dark\"] .ring { outline: 1px solid var(--card-color); }
.ring { outline: 1px solid; }
";

fn naming_project(name: &str) -> (PathBuf, [PathBuf; 3]) {
    let dir = temp_dir(name);
    fs::write(dir.join("ccss.json"), r#"{ "themeAxes": { "palette": ["color"] } }"#).unwrap();
    let files = [("card.ccss", CARD), ("title.ccss", TITLE), ("theme.ccss", THEME)];
    let files = files.map(|(name, text)| {
        fs::write(dir.join(name), text).unwrap();
        dir.join(name)
    });
    (dir, files)
}

/// References are every place the project's files write a name: a class in a `@compose` or any
/// selector, a custom property wherever CSS reads one and at the `@inject` that mints it, a theme's
/// variant at its blocks and its attribute. From any of these places, the same ones.
#[test]
fn references_are_every_place_a_name_is_written() {
    let (dir, [card, title, theme]) = naming_project("references");
    let mut server = Server::start(&dir);
    [&card, &title, &theme].iter().for_each(|path| server.open(path));

    let gap = ["card.ccss:3:16", "card.ccss:4:15", "theme.ccss:1:14", "title.ccss:4:30"];
    for at in [position(CARD, "--gap", 0), position(CARD, "--gap", 1)] {
        assert_eq!(references(&mut server, &card, &at, true), gap);
    }
    assert_eq!(references(&mut server, &theme, &position(THEME, "--gap", 0), true), gap);
    // Past the name's end, where the cursor is once it's typed.
    assert_eq!(references(&mut server, &title, &position(TITLE, "); }", 0), true), gap);
    let uses = [gap[0], gap[1], gap[3]];
    assert_eq!(references(&mut server, &card, &position(CARD, "--gap", 0), false), uses);

    let titles = ["card.ccss:5:4", "title.ccss:1:2", "title.ccss:4:10"];
    assert_eq!(references(&mut server, &card, &position(CARD, "title", 0), true), titles);
    assert_eq!(references(&mut server, &title, &position(TITLE, "title", 0), true), titles);
    let rings = ["card.ccss:6:24", "theme.ccss:4:30", "theme.ccss:5:2", "title.ccss:2:14"];
    assert_eq!(references(&mut server, &title, &position(TITLE, "ring", 0), true), rings);

    let color = ["card.ccss:2:13", "theme.ccss:2:18", "theme.ccss:3:19", "theme.ccss:4:60"];
    assert_eq!(references(&mut server, &card, &position(CARD, "color", 0), true), color);
    assert_eq!(references(&mut server, &theme, &position(THEME, "--card-color", 0), true), color);

    let dark = ["theme.ccss:2:10", "theme.ccss:4:22"];
    assert_eq!(references(&mut server, &theme, &position(THEME, "dark", 0), true), dark);
    let at = position(CARD, "padding", 0);
    let nothing = json!({ "textDocument": { "uri": uri(&card) }, "position": at });
    assert_eq!(answered(&mut server, "textDocument/references", nothing).unwrap(), Value::Null);
}

/// In scoped resolution two files' classes of one name are two classes: a class's references are in
/// the files that reach it.
#[test]
fn a_scoped_classs_references_are_in_the_files_that_reach_it() {
    let dir = temp_dir("scoped_references");
    fs::write(dir.join("ccss.json"), r#"{ "resolution": "scoped" }"#).unwrap();
    let a = ".ring { color: red; }\n";
    fs::write(dir.join("a.ccss"), a).unwrap();
    fs::write(dir.join("b.ccss"), "@import './a.ccss';\n.card { @compose { ring; } }\n").unwrap();
    fs::write(dir.join("c.ccss"), ".ring { color: blue; }\n.row { @compose { ring; } }\n").unwrap();
    let mut server = Server::start(&dir);
    let path = dir.join("a.ccss");
    server.open(&path);
    let found = references(&mut server, &path, &position(a, "ring", 0), true);
    assert_eq!(found, ["a.ccss:1:2", "b.ccss:2:20"]);
}

/// A library's class and token have the project's uses, and the place their sheet declares them.
#[test]
fn a_reference_sheets_names_have_references() {
    let dir = token_project("sheet_references");
    let text = ".a { color: var(--color-red-500); }\n.b { fill: var(--color-red-500); }\n";
    let path = dir.join("a.ccss");
    fs::write(&path, text).unwrap();
    let mut server = Server::start(&dir);
    server.open(&path);
    let at = position(text, "--color", 0);
    let uses = ["a.ccss:1:17", "a.ccss:2:16"];
    assert_eq!(references(&mut server, &path, &at, false), uses);
    assert_eq!(references(&mut server, &path, &at, true), [uses[0], uses[1], "theme.css:2:3"]);
}

/// A rename changes every place, in files no editor has open too, as they are on disk; the build then
/// writes the same CSS under the new name.
#[test]
fn a_rename_changes_the_name_everywhere_and_nothing_else() {
    let (dir, [card, _, theme]) = naming_project("rename");
    let mut server = Server::start(&dir);
    server.open(&card);
    server.open(&theme);
    // Changed by another program since the server read it.
    let title = format!("/* A title. */\n{TITLE}");
    fs::write(dir.join("title.ccss"), &title).unwrap();
    assert_eq!(build_says(&dir, &card), Vec::<Said>::new());
    let before = built_css(&dir);
    assert!(before.contains("--gap"), "{before}");

    rename(&mut server, &card, &position(CARD, "--gap", 0), "--space").unwrap();
    assert_eq!(build_says(&dir, &card), Vec::<Said>::new());
    assert_eq!(built_css(&dir), before.replace("--gap", "--space"));
    assert_eq!(fs::read_to_string(dir.join("title.ccss")).unwrap(), title.replace("--gap", "--space"));
    assert_eq!(fs::read_to_string(&card).unwrap(), CARD.replace("--gap", "--space"));

    let renamed = fs::read_to_string(&theme).unwrap();
    server.change(&theme, &renamed);
    rename(&mut server, &theme, &position(&renamed, "dark", 0), "night").unwrap();
    assert_eq!(fs::read_to_string(&theme).unwrap(), renamed.replace("dark", "night"));
}

/// What can't be renamed in the project's `.ccss` files alone isn't, and the answer says why.
#[test]
fn a_rename_that_would_break_something_is_refused() {
    let (dir, [card, title, theme]) = naming_project("refused");
    let mut server = Server::start(&dir);
    [&card, &title, &theme].iter().for_each(|path| server.open(path));
    let mut says = |path: &Path, at: &Value, new: &str| {
        rename(&mut server, path, at, new).expect_err("the rename is refused")
    };
    let class = says(&title, &position(TITLE, "title", 0), "heading");
    assert!(class.starts_with("a class can't be renamed here: TypeScript imports it"), "{class}");
    let minted = says(&theme, &position(THEME, "--card-color", 0), "--ink");
    assert_eq!(
        minted,
        "`--card-color` can't be renamed: an `@inject` names it, for its class and property"
    );
    assert_eq!(says(&card, &position(CARD, "color", 0), "--ink"), minted);
    let gap = position(THEME, "--gap", 0);
    assert_eq!(says(&theme, &gap, "--card-color"), "`--card-color` is already there");
    assert_eq!(says(&theme, &position(THEME, "dark", 0), "light"), "`light` is already there");
    for name in ["gap", "--", "--a b", "--2", ""] {
        assert!(says(&theme, &gap, name).contains("isn't a custom property's name"), "{name}");
    }
    assert!(says(&theme, &position(THEME, "dark", 0), "a b").contains("isn't a variant's name"));
    let nothing = says(&card, &position(CARD, "padding", 0), "--x");
    assert_eq!(nothing, "there's no custom property or theme variant here to rename");

    // A file that doesn't parse has places that can't be read, if it has the name.
    let broken = dir.join("broken.ccss");
    fs::write(&broken, ".broken { margin: var(--gap) ").unwrap();
    assert_eq!(says(&theme, &gap, "--space"), "`broken.ccss` has a syntax error: fix it first");
    fs::write(&broken, ".broken { margin: var(--other) ").unwrap();
    rename(&mut server, &theme, &gap, "--space").unwrap();

    let sheets = token_project("refused_sheet");
    let text = ".a { color: var(--color-red-500); }\n";
    let path = sheets.join("a.ccss");
    fs::write(&path, text).unwrap();
    let mut server = Server::start(&sheets);
    server.open(&path);
    assert_eq!(
        rename(&mut server, &path, &position(text, "--color", 0), "--red").unwrap_err(),
        "`--color-red-500` can't be renamed: lib/theme.css has it too, a reference sheet, which ccss \
         doesn't write"
    );
}

/// Before a rename the editor is given the name and where it is, or why it can't be renamed.
#[test]
fn an_editor_can_ask_what_would_be_renamed() {
    let (dir, [card, _, theme]) = naming_project("prepare");
    let mut server = Server::start(&dir);
    server.open(&card);
    server.open(&theme);
    let mut asked = |path: &Path, at: Value| {
        let params = json!({ "textDocument": { "uri": uri(path) }, "position": at });
        answered(&mut server, "textDocument/prepareRename", params)
    };
    let gap = asked(&card, position(CARD, "gap)", 0)).unwrap();
    let range = json!({ "start": position(CARD, "--gap", 0), "end": position(CARD, ");\n", 0) });
    assert_eq!(gap, json!({ "range": range, "placeholder": "--gap" }));
    assert_eq!(asked(&theme, position(THEME, "dark", 0)).unwrap()["placeholder"], "dark");
    assert!(asked(&card, position(CARD, "card", 0)).is_err());
}

/// Closing a file with changes not saved leaves the project with what's on disk.
#[test]
fn a_closed_file_is_as_it_is_on_disk() {
    let (dir, [card, title, _]) = naming_project("closed");
    let mut server = Server::start(&dir);
    server.open(&card);
    server.open(&title);
    server.change(&title, ".title {");
    assert!(!server.diagnostics(&title).is_empty());
    server.send(json!({
        "jsonrpc": "2.0", "method": "textDocument/didClose",
        "params": { "textDocument": { "uri": uri(&title) } },
    }));
    assert_eq!(server.diagnostics(&title), Vec::<Said>::new());
    let titles = ["card.ccss:5:4", "title.ccss:1:2", "title.ccss:4:10"];
    assert_eq!(references(&mut server, &card, &position(CARD, "title", 0), true), titles);
    fs::remove_file(&title).unwrap();
    assert_eq!(references(&mut server, &card, &position(CARD, "title", 0), true), titles[..1]);
}

/// References and rename asked for with the cursor just after a character of more than one byte, in a
/// comment or a string: nothing is named there, and the server goes on.
#[test]
fn nothing_is_named_after_a_character_of_several_bytes() {
    let dir = temp_dir("several_bytes");
    let text = ".card {\n  color: red; /* — note, 🎨 */\n}\n.note::after { content: \"é\"; }\n";
    let path = dir.join("card.ccss");
    fs::write(&path, text).unwrap();
    let mut server = Server::start(&dir);
    server.open(&path);
    for after in [" note,", " */", "\"; }"] {
        let at = position(text, after, 0);
        let params = json!({ "textDocument": { "uri": uri(&path) }, "position": at });
        let found = answered(&mut server, "textDocument/references", params.clone());
        assert_eq!(found, Ok(Value::Null), "{after}");
        assert!(answered(&mut server, "textDocument/prepareRename", params).is_err(), "{after}");
        assert!(rename(&mut server, &path, &at, "--x").is_err(), "{after}");
    }
}

/// While a file doesn't parse, the project holds its last text that did. A name is still the one the
/// cursor is on, and the places found are where the editor has them.
#[test]
fn a_name_in_a_file_that_doesnt_parse_is_the_one_at_the_cursor() {
    let dir = temp_dir("doesnt_parse");
    let parsed = ".alpha { color: red; }\n.beta { color: blue; }\n.gamma { @compose { alpha; } }\n";
    let path = dir.join("a.ccss");
    fs::write(&path, parsed).unwrap();
    let mut server = Server::start(&dir);
    server.open(&path);
    // An edit above the names, one below them, and between the two a class that's renamed.
    let now = "/* — a comment */\n.alpha { color: red; }\n.beta2 { color: blue; }\n\
               .gamma { @compose { alpha; } }\n.new {";
    server.change(&path, now);
    let alpha = ["a.ccss:2:2", "a.ccss:4:21"];
    for nth in [0, 1] {
        let at = position(now, "alpha", nth);
        assert_eq!(references(&mut server, &path, &at, true), alpha);
        let (line, character) = (at["line"].as_u64().unwrap(), at["character"].as_u64().unwrap());
        assert_eq!(defined_in(&mut server, &path, line, character).len(), 1);
        assert!(hover(&mut server, &path, line, character).contains("`.alpha`"));
    }
    // `.beta2` isn't the `.beta` the project holds, and the comment is in no text it holds.
    for at in [position(now, "beta2", 0), position(now, " a comment", 0)] {
        let params = json!({ "textDocument": { "uri": uri(&path) }, "position": at });
        for method in ["textDocument/hover", "textDocument/definition"] {
            assert_eq!(answered(&mut server, method, params.clone()), Ok(Value::Null), "{method} {at}");
        }
        let mut params = params;
        params["context"] = json!({ "includeDeclaration": true });
        assert_eq!(answered(&mut server, "textDocument/references", params), Ok(Value::Null), "{at}");
    }
}

/// The error in a file no editor has open is where the file on disk has it: the text the project
/// holds for it is its last that parsed.
#[test]
fn an_error_in_a_closed_file_is_where_the_disk_has_it() {
    let dir = temp_dir("closed_error");
    let path = dir.join("a.ccss");
    fs::write(&path, ".a { colr: red; }\n").unwrap();
    let mut server = Server::start(&dir);
    server.open(&path);
    assert_eq!(server.diagnostics(&path).len(), 1);
    fs::write(&path, "/* one\n   two */\n.a {\n  color: red;;\n}\n").unwrap();
    server.send(json!({
        "jsonrpc": "2.0", "method": "textDocument/didClose",
        "params": { "textDocument": { "uri": uri(&path) } },
    }));
    let extra = ccss_compiler::diag::EXTRA_SEMICOLON.to_string();
    assert_eq!(server.diagnostics(&path), [(1, 4, 14, extra)]);
}

/// A file that doesn't parse says so though no editor ever had it open; and once another program has
/// mended it, or it's gone, the next save of any file clears that.
#[test]
fn a_file_never_opened_shows_its_syntax_error() {
    let dir = temp_dir("never_opened");
    let (open, closed, gone) = (dir.join("a.ccss"), dir.join("b.ccss"), dir.join("c.ccss"));
    fs::write(&open, ".a { color: red; }\n").unwrap();
    fs::write(&closed, ".b {\n  color: red;;\n}\n").unwrap();
    fs::write(&gone, ";\n").unwrap();
    let mut server = Server::start(&dir);
    let save = |server: &mut Server| server.save(&open);
    let extra = |line, column| {
        [(1, line, column, ccss_compiler::diag::EXTRA_SEMICOLON.to_string())]
    };
    server.open(&open);
    assert_eq!(server.diagnostics(&closed), extra(2, 14));
    assert_eq!(server.diagnostics(&gone), extra(1, 1));
    fs::write(&closed, ".b {\n  color: red;\n}\n").unwrap();
    save(&mut server);
    assert_eq!(server.diagnostics(&closed), []);
    fs::write(&closed, "\n.b { color: red;; }\n").unwrap();
    save(&mut server);
    assert_eq!(server.diagnostics(&closed), extra(2, 17));
    // Back to the text that parsed before.
    fs::write(&closed, ".b {\n  color: red;\n}\n").unwrap();
    save(&mut server);
    assert_eq!(server.diagnostics(&closed), []);
    // One that never parsed, and is gone.
    fs::remove_file(&gone).unwrap();
    save(&mut server);
    assert_eq!(server.diagnostics(&gone), []);
}

/// A file another program renames is found under its new name at the next save, so what composes its
/// class has no error.
#[test]
fn a_file_renamed_by_another_program_is_found_at_a_save() {
    let dir = temp_dir("renamed_outside");
    let (open, named) = (dir.join("a.ccss"), dir.join("b.ccss"));
    fs::write(&open, ".a { @compose { b; first; } }\n").unwrap();
    fs::write(&named, ".b { color: red; }\n").unwrap();
    let mut server = Server::start(&dir);
    // One error alone, for the class no file has.
    let only = |said: Vec<Said>, class: &str| {
        assert!(matches!(&said[..], [(1, 1, 20, m)] if m.contains(class)), "{said:?}");
    };
    server.open(&open);
    only(server.diagnostics(&open), "'first'");
    fs::rename(&named, dir.join("c.ccss")).unwrap();
    server.save(&open);
    server.change(&open, ".a { @compose { b; second; } }\n");
    only(server.diagnostics(&open), "'second'");
}

/// A rename leaves alone a file that doesn't parse and no longer has the name, though the text the
/// project holds for it does.
#[test]
fn a_rename_doesnt_edit_a_place_that_is_gone() {
    let dir = temp_dir("place_gone");
    let (theme, card) = (dir.join("theme.ccss"), dir.join("card.ccss"));
    let declared = "@palette[light] {\n  --gap: 1px;\n}\n";
    fs::write(&theme, declared).unwrap();
    fs::write(&card, ".card {\n  gap: var(--gap);\n  color: red;\n}\n").unwrap();
    let mut server = Server::start(&dir);
    server.open(&theme);
    server.open(&card);
    server.change(&card, ".card {\n  gap: 2px;\n  color: red;\n");
    let params = json!({
        "textDocument": { "uri": uri(&theme) },
        "position": position(declared, "--gap", 0),
        "newName": "--space",
    });
    let edits = answered(&mut server, "textDocument/rename", params).unwrap();
    let files: Vec<&String> = edits["changes"].as_object().unwrap().keys().collect();
    assert_eq!(files, [&uri(&theme)]);
}

/// Whatever is typed and wherever the cursor is, every request is answered: 1,500 edits of two files,
/// with characters of one to four bytes, most leaving a text that doesn't parse, and after each a
/// request at a place near it. The edits are the same at every run.
#[test]
fn every_request_is_answered_whatever_is_typed() {
    const TYPED: [&str; 24] = [
        "{", "}", ";", ":", "—", "é", "🎨", "─", "/*", "*/", "//", "\"", "(", ")", "@compose { ",
        "@inject { ", "@variants {", "@palette[", "var(--", "--gap", ".", "&", "\n", "\r\n",
    ];
    const ASKED: [&str; 8] = [
        "references", "rename", "prepareRename", "hover", "definition", "completion",
        "documentSymbol", "documentColor",
    ];
    let (dir, [card, _, theme]) = naming_project("typed");
    let first = [format!("/* — é 🎨 */\n{CARD}"), format!("{THEME}/* ─── ring ─── */\n")];
    let paths = [card, theme];
    for (path, text) in paths.iter().zip(&first) {
        fs::write(path, text).unwrap();
    }
    let mut server = Server::start(&dir);
    paths.iter().for_each(|path| server.open(path));
    let mut texts = first.clone();
    // xorshift64: the same numbers at every run.
    let mut state = 0x2026_1228_u64;
    let mut below = move |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    for round in 0..1500 {
        let file = below(2);
        let text = &mut texts[file];
        let boundaries: Vec<usize> =
            text.char_indices().map(|(i, _)| i).chain([text.len()]).collect();
        let nth = below(boundaries.len());
        let at = boundaries[nth];
        match below(4) {
            0 => *text = first[file].clone(),
            1 => text.replace_range(at..boundaries[(nth + 1 + below(4)).min(boundaries.len() - 1)], ""),
            _ => text.insert_str(at, TYPED[below(TYPED.len())]),
        }
        let text = text.clone();
        server.change(&paths[file], &text);
        let mut cursor = (at + below(6)).min(text.len());
        while !text.is_char_boundary(cursor) {
            cursor -= 1;
        }
        let line = text[..cursor].matches('\n').count();
        let start = text[..cursor].rfind('\n').map_or(0, |n| n + 1);
        let method = format!("textDocument/{}", ASKED[below(ASKED.len())]);
        // An answer, or an error that says why not; `answered` fails when neither comes.
        let _ = answered(&mut server, &method, json!({
            "textDocument": { "uri": uri(&paths[file]) },
            "position": { "line": line, "character": text[start..cursor].encode_utf16().count() },
            "context": { "includeDeclaration": round % 2 == 0 },
            "newName": "--other",
        }));
    }
}

/// A file's outline, and the project's classes and theme variants by name.
#[test]
fn symbols_are_a_files_outline_and_the_projects_classes_by_name() {
    let (dir, [card, _, theme]) = naming_project("symbols");
    let mut server = Server::start(&dir);
    server.open(&card);
    server.open(&theme);
    fn names(symbols: &Value) -> Vec<&str> {
        symbols.as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect()
    }
    let outline = asked(&mut server, "textDocument/documentSymbol", &card, None);
    assert_eq!(names(&outline), [".card"]);
    assert_eq!(names(&outline[0]["children"]), [".title", "&:hover"]);
    assert_eq!(outline[0]["selectionRange"]["start"], position(CARD, "card", 0));
    assert_eq!(outline[0]["range"]["end"], json!({ "line": 6, "character": 1 }));
    // While it doesn't parse, as it last was.
    server.change(&card, &format!("{CARD}.new {{"));
    assert_eq!(asked(&mut server, "textDocument/documentSymbol", &card, None), outline);

    let mut found = |query: &str| {
        answered(&mut server, "workspace/symbol", json!({ "query": query })).unwrap()
    };
    assert_eq!(names(&found("")), [".card", ".ring", ".title", "@palette[dark]", "@palette[light]"]);
    assert_eq!(names(&found("ti")), [".title", "@palette[light]"]);
    let ring = found("ring");
    assert_eq!(ring[0]["location"]["uri"], uri(&theme));
    assert_eq!(ring[0]["location"]["range"]["start"], position(THEME, "ring {", 1));
}
