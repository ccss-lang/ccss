//! Where the compiler says an error is, and in what words: `<path>:<line>:<column>: <message>`
//! (`ccss_compiler::diag`), each error its own field of a job's `ERR` line.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// An error read back: its path, its place and its message.
type Read = (String, Option<ccss_compiler::diag::Place>, String);

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ccss_diag_{name}_{}", std::process::id()));
    fs::remove_dir_all(&dir).ok();
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A job's errors in an `ERR\t<job>\t<e1>\t<e2>…` line, each read: its path, place and message.
fn err_fields(line: &str, job: &str) -> Vec<Read> {
    let mut fields = line.split('\t');
    assert_eq!(
        (fields.next(), fields.next()),
        (Some("ERR"), Some(job)),
        "{line}"
    );
    fields
        .map(|f| {
            let (path, place, message) =
                ccss_compiler::diag::read(f).unwrap_or_else(|| panic!("not a diagnostic: {f}"));
            (path.to_string(), place, message.to_string())
        })
        .collect()
}

const TWO_UNKNOWN: &str = ".a { @compose { nope1; } }\n.b { @compose { nope2; } }\n";

/// Both errors are said, each at its token, in a field of its own.
fn assert_two_unknown(line: &str, job: &str) {
    let errs = err_fields(line, job);
    assert_eq!(errs.len(), 2, "{line}");
    for ((path, place, message), (want_place, token)) in
        errs.iter().zip([((1, 17), "nope1"), ((2, 17), "nope2")])
    {
        assert_eq!((path.as_str(), *place), (job, Some(want_place)), "{line}");
        assert!(
            message.starts_with(&format!("unknown composed class '{token}'")),
            "{line}"
        );
    }
}

#[test]
fn a_build_job_line_holds_each_error_at_its_place() {
    let dir = temp_dir("build_fields");
    let src = dir.join("a.ccss");
    fs::write(&src, TWO_UNKNOWN).unwrap();
    let job = src.display().to_string();
    for dev in [true, false] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ccss"));
        cmd.args(["--build", "--src-dir", dir.to_str().unwrap()]);
        if dev {
            cmd.arg("--dev");
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(
            child.stdin.as_mut().unwrap(),
            "{job}\t{}",
            dir.join("out").display()
        )
        .unwrap();
        let out = child.wait_with_output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert_eq!(stdout.lines().count(), 1, "dev {dev}: {stdout}");
        assert_two_unknown(stdout.lines().next().unwrap(), &job);
    }
}

/// The daemon's line for a job that fails names the job, as `--build`'s does: the plugin reads the
/// job from the field after `ERR`.
#[test]
fn a_daemon_job_line_names_its_job() {
    let dir = temp_dir("daemon_fields");
    let src = dir.join("a.ccss");
    fs::write(&src, TWO_UNKNOWN).unwrap();
    let job = src.display().to_string();
    let mut child = Command::new(env!("CARGO_BIN_EXE_ccss"))
        .args(["--daemon", "--dev", "--src-dir", dir.to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut cin = child.stdin.take().unwrap();
    let mut cout = BufReader::new(child.stdout.take().unwrap());
    writeln!(cin, "{job}\t{}\nEND", dir.join("out").display()).unwrap();
    cin.flush().unwrap();
    let mut lines = Vec::new();
    loop {
        let mut l = String::new();
        assert_ne!(
            cout.read_line(&mut l).unwrap(),
            0,
            "daemon closed stdout before DONE"
        );
        if l.trim_end() == "DONE" {
            break;
        }
        lines.push(l.trim_end().to_string());
    }
    writeln!(cin, "QUIT").unwrap();
    drop(cin);
    child.wait().unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_two_unknown(&lines[0], &job);
}

/// The single-file CLI's first `error: <path>:<line>:<column>: <message>`, read.
fn first_error(file: &std::path::Path, args: &[&str]) -> Read {
    let out = Command::new(env!("CARGO_BIN_EXE_ccss"))
        .arg(file)
        .args(args)
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    let line = stderr
        .lines()
        .find_map(|l| l.strip_prefix("error: "))
        .unwrap_or_else(|| panic!("{stderr}"));
    let (path, place, message) = ccss_compiler::diag::read(line).unwrap_or_else(|| panic!("{line}"));
    (path.to_string(), place, message.to_string())
}

/// `--build`'s errors for its one job, read: its own, or the whole project's.
fn build_errors(dir: &std::path::Path, job: &std::path::Path) -> Vec<Read> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ccss"))
        .args(["--build", "--dev", "--src-dir", dir.to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        child.stdin.as_mut().unwrap(),
        "{}\t{}",
        job.display(),
        dir.join("out").display()
    )
    .unwrap();
    let out = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let job = job.display().to_string();
    match stdout.lines().next().and_then(|l| l.strip_prefix("FAILED\t")) {
        Some(errors) => err_fields(&format!("ERR\t{job}\t{errors}"), &job),
        None => err_fields(stdout.lines().next().unwrap_or_default(), &job),
    }
}

/// A failure of the whole project is said once, however many files it has: each error on the one
/// `FAILED` line, then every job's `ERR` line with none of its own. Each of 40 files declares the
/// same class, so 39 are errors; on every job's line they'd be 1,560.
#[test]
fn a_whole_projects_errors_are_said_once() {
    let dir = temp_dir("said_once");
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();
    let files: Vec<String> =
        (0..40).map(|i| src.join(format!("f{i:02}.ccss")).display().to_string()).collect();
    for file in &files {
        fs::write(file, ".tile { color: red; }\n").unwrap();
    }
    let jobs: String =
        files.iter().map(|f| format!("{f}\t{}\n", dir.join("out").display())).collect();
    for (mode, end) in [
        (&["--build", "--dev"][..], ""),
        (&["--build"], ""),
        (&["--batch", "--dev", "--global"], ""),
        (&["--daemon", "--dev"], "END\n"),
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ccss"))
            .args(mode)
            .args(["--src-dir", src.to_str().unwrap()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        write!(child.stdin.take().unwrap(), "{jobs}{end}").unwrap();
        let out = child.wait_with_output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        let mut lines = stdout.lines();
        let errors: Vec<&str> =
            lines.next().unwrap().strip_prefix("FAILED\t").unwrap().split('\t').collect();
        assert_eq!(errors.len(), 39, "{mode:?}: {errors:?}");
        assert!(errors.iter().all(|e| e.contains("duplicate class 'tile'")), "{mode:?}: {errors:?}");
        let said: Vec<&str> = lines.filter(|l| *l != "DONE").collect();
        let failed: Vec<String> = files.iter().map(|f| format!("ERR\t{f}")).collect();
        assert_eq!(said, failed, "{mode:?}");
    }
}

#[test]
fn a_lowering_error_is_said_at_its_rule() {
    let dir = temp_dir("lowering");
    let src = dir.join("a.ccss");
    fs::write(
        &src,
        ".a {\n  color: red;\n  @layer base { color: blue; }\n}\n",
    )
    .unwrap();
    for dev in [&["--dev"][..], &[]] {
        let (path, place, message) = first_error(&src, dev);
        assert_eq!(
            (path, place),
            (src.display().to_string(), Some((3, 3))),
            "{message}"
        );
        assert!(
            message.starts_with("`@layer` inside a rule isn't part of ccss: "),
            "{message}"
        );
    }
}

#[test]
fn an_import_cycle_is_said_at_the_import_that_closes_it() {
    let dir = temp_dir("cycle");
    fs::write(
        dir.join("a.ccss"),
        "@import './b.ccss';\n.a { color: red; }\n",
    )
    .unwrap();
    fs::write(
        dir.join("b.ccss"),
        "@import './a.ccss';\n.b { color: blue; }\n",
    )
    .unwrap();
    let (path, place, message) = first_error(&dir.join("a.ccss"), &[]);
    let (a, b) = (
        fs::canonicalize(dir.join("a.ccss")).unwrap(),
        fs::canonicalize(dir.join("b.ccss")).unwrap(),
    );
    assert_eq!(
        (path, place),
        (a.display().to_string(), Some((1, 1))),
        "{message}"
    );
    assert_eq!(
        message,
        format!(
            "this @import closes a cycle: {} → {} → {}",
            b.display(),
            a.display(),
            b.display()
        )
    );
}

#[test]
fn a_duplicate_class_is_said_at_the_second_files_rule() {
    let dir = temp_dir("duplicate");
    fs::write(dir.join("x.ccss"), ".tile { color: red; }\n").unwrap();
    fs::write(dir.join("y.ccss"), "\n.tile { color: blue; }\n").unwrap();
    let job = dir.join("x.ccss");
    let errs = build_errors(&dir, &job);
    assert_eq!(errs.len(), 1, "{errs:?}");
    let (path, place, message) = &errs[0];
    let (x, y) = (
        fs::canonicalize(dir.join("x.ccss")).unwrap(),
        fs::canonicalize(dir.join("y.ccss")).unwrap(),
    );
    assert_eq!(
        (path.as_str(), *place),
        (y.display().to_string().as_str(), Some((2, 1))),
        "{message}"
    );
    assert_eq!(
        message,
        &format!(
            "duplicate class 'tile' defined in {} and {} — class names must be unique across the project in \
             global mode",
            x.display(),
            y.display()
        )
    );
}

#[test]
fn a_cross_file_contextual_compose_error_is_said_in_the_composing_file() {
    let dir = temp_dir("contextual");
    fs::write(
        dir.join("a.ccss"),
        ".button {\n  &:hover {\n    .icon { @compose { fancy; } }\n  }\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("b.ccss"),
        ".fancy {\n  color: blue;\n  &:hover { color: green; }\n}\n",
    )
    .unwrap();
    let job = dir.join("a.ccss");
    let errs = build_errors(&dir, &job);
    assert_eq!(errs.len(), 1, "{errs:?}");
    let (path, place, message) = &errs[0];
    let a = fs::canonicalize(&job).unwrap();
    assert_eq!(
        (path.as_str(), *place),
        (a.display().to_string().as_str(), Some((3, 24))),
        "{message}"
    );
    assert_eq!(message, &not_only_declarations("'fancy'", "state blocks"));
}

/// The error for composing, in a block, `class`, which has `what` beside its declarations.
fn not_only_declarations(class: &str, what: &str) -> String {
    format!(
        "{class} can't be composed here: in a state block, a nested rule or an at-rule block, @compose \
         copies a class's declarations, and this one has {what} too; compose it in the class's own \
         @compose, or put the declarations to copy in a class of their own"
    )
}

/// A block copies a composed class's declarations; what else the class has can't be copied, and is
/// said, not left out: in the class written there, and in one that class composes.
#[test]
fn composing_more_than_declarations_in_a_block_is_an_error() {
    for (i, (has, what)) in [
        ("&:hover { top: 0; }", "state blocks"),
        ("@media (min-width: 1px) { top: 0; }", "at-rule blocks"),
        ("> i { top: 0; }", "nested rules"),
        (".in { top: 0; }", "nested rules"),
        ("@variants { size { s { top: 0; } } }", "variants"),
        ("> i { top: 0; } @media (min-width: 1px) { top: 0; }", "at-rule blocks and nested rules"),
    ]
    .iter()
    .enumerate()
    {
        for (j, block) in ["&:hover", ".icon", "@media (min-width: 2px)"].iter().enumerate() {
            let dir = temp_dir(&format!("block_copies_{i}_{j}"));
            let job = dir.join("a.ccss");
            let src = format!(
                ".more {{ color: red; {has} }}\n.outer {{ @compose {{ more; }} }}\n\
                 .x {{\n{block} {{ @compose {{\nmore;\nouter; }} }} }}\n"
            );
            fs::write(&job, src).unwrap();
            let said: Vec<_> = build_errors(&dir, &job).into_iter().map(|(_, at, m)| (at, m)).collect();
            assert_eq!(
                said,
                [
                    (Some((5, 1)), not_only_declarations("'more'", what)),
                    (Some((6, 1)), not_only_declarations("'more', which 'outer' composes,", what)),
                ],
                "{has} in {block}"
            );
        }
    }
}

/// The grammar's error for `src`, from the single-file CLI and from `--format`, which must agree;
/// its place and its message.
fn grammar_error(name: &str, src: &str) -> (Option<(usize, usize)>, String) {
    let dir = temp_dir(name);
    let file = dir.join("a.ccss");
    fs::write(&file, src).unwrap();
    let (path, place, message) = first_error(&file, &[]);
    assert_eq!(path, file.display().to_string());
    assert_eq!(
        first_error(&file, &["--format"]),
        (path, place, message.clone())
    );
    (place, message)
}

#[test]
fn a_declaration_with_no_value_is_said_at_its_name() {
    let text = "`color` has no value: a declaration is written `<property>: <value>;`";
    assert_eq!(
        grammar_error("no_value_colon", ".a { color: ; }\n"),
        (Some((1, 6)), text.to_string())
    );
    assert_eq!(
        grammar_error("no_value_bare", ".a {\n  color;\n}\n"),
        (Some((2, 3)), text.to_string())
    );
}

#[test]
fn a_block_never_closed_is_said_at_its_brace() {
    let text = "this `{` is never closed: the file ends before its `}`";
    let src = ".a { color: red; }\n.b {\n  content: \"}\";\n  /* } */\n\n.c { color: green; }\n";
    assert_eq!(
        grammar_error("unclosed_rule", src),
        (Some((2, 4)), text.to_string())
    );
    let src = "@media (width > 1px) {\n  .a { color: red; }\n";
    assert_eq!(
        grammar_error("unclosed_media", src),
        (Some((1, 22)), text.to_string())
    );
}

#[test]
fn a_grammar_error_says_what_was_wanted_and_found() {
    assert_eq!(
        grammar_error("wanted", ".a { 12px; }\n"),
        (
            Some((1, 6)),
            "expected `@compose`, `@inject`, a declaration, a state block (`&:hover { … }`), `@variants`, \
             a rule (`<selector> { … }`) or `@media`/`@supports`/`@container`, found `12px`"
                .to_string()
        )
    );
    assert_eq!(
        grammar_error("semicolon", ".a { color: red !importnt; }\n"),
        (
            Some((1, 17)),
            "expected `;` or `!important`, found `!importnt`".to_string()
        )
    );
}

/// A `;` ends a declaration's value inside brackets too, so `color: var(--ink;)` leaves its `(` open:
/// the error is there, whatever follows, and not at the `)`: a nested rule after it doesn't take the
/// `)` and the declarations between them for its selector.
#[test]
fn a_bracket_left_open_is_said_at_it() {
    let text = "this `(` isn't closed by the end of its declaration";
    let url = format!("{text}: a URL that holds a `;` goes in quotes");
    for (src, place, text) in [
        (
            ".a {\n  color: var(--ink;)\n  top: 0;\n  &:hover { top: 1px; }\n}\n",
            (2, 13),
            text,
        ),
        (
            ".a {\n  color: var(--ink;)\n  .b { top: 1px; }\n}\n",
            (2, 13),
            text,
        ),
        (".a {\n  color: var(--ink;)\n  top: 0;\n}\n", (2, 13), text),
        (".a {\n  --x: calc(1px + (2px;) * 3)\n}\n", (2, 19), text),
        (
            ".a { @variants { size { big { color: var(--ink;) ul { top: 0; } } } } }\n",
            (1, 41),
            text,
        ),
        (
            ".a { @media print { color: var(--ink;) ul { top: 0; } } }\n",
            (1, 31),
            text,
        ),
        ("@constants { --ink: rgb(0 0 0;) }\n", (1, 24), text),
        (".a {\n  color: rgb(0 0 0;\n  top: 0;\n}\n", (2, 13), text),
        (".a { color: rgb(0 0 0 }\n", (1, 16), text),
        (
            ".a { background: url(data:image/png;base64,AA); ul { top: 0; } }\n",
            (1, 21),
            &url,
        ),
        (
            ".a { grid-template-columns: [a; b] 1fr; ul { top: 0; } }\n",
            (1, 29),
            "this `[` isn't closed by the end of its declaration",
        ),
    ] {
        assert_eq!(
            grammar_error("open_bracket", src),
            (Some(place), text.to_string()),
            "{src}"
        );
    }
}

/// A `;` ends a selector, so what isn't a declaration is an error where it is, and not the start of
/// the selector of the next rule: the same error with a rule after it as without.
#[test]
fn a_semicolon_ends_a_selector() {
    for (before, place) in [
        ("color: red;;", (2, 14)),
        ("ul { top: 0; };", (2, 17)),
        ("color red;", (2, 3)),
        ("color;", (2, 3)),
        ("border: 1px; solid red;", (2, 16)),
        ("> b; > c", (2, 3)),
    ] {
        let alone = grammar_error("semicolon_alone", &format!(".a {{\n  {before}\n}}\n"));
        let src = format!(".a {{\n  {before}\n  top: 0;\n  &:hover {{ top: 1px; }}\n}}\n");
        let followed = grammar_error("semicolon_followed", &src);
        assert_eq!((followed.0, &followed), (Some(place), &alone), "{before}");
    }
    let (place, message) = grammar_error("semicolon_top", ".a { top: 0; };\n.b { top: 0; }\n");
    assert_eq!(place, Some((1, 15)));
    assert_eq!(message, ccss_compiler::diag::EXTRA_SEMICOLON);
    assert_eq!(
        grammar_error("semicolon_first", ".a > b; .c > d { top: 0; }\n"),
        (
            Some((1, 1)),
            "expected a rule (`<selector> { … }`), found `.a`".to_string()
        )
    );
}

/// A `;` with nothing before it to end is said to be extra, wherever it is; one where a name or a
/// block is wanted isn't.
#[test]
fn an_extra_semicolon_is_said_to_be_removed() {
    for (src, place) in [
        (".a { color: red;; }\n", (1, 17)),
        (".a { color: red; ; ; }\n", (1, 18)),
        (".a { ; color: red; }\n", (1, 6)),
        (".a { color: red; /* c */ ; }\n", (1, 26)),
        (".a {\n  color: red; // it's c\n  ;\n}\n", (3, 3)),
        (".a { &:hover { color: red; }; }\n", (1, 29)),
        (".a { @variants { t { x { color: red; }; } } }\n", (1, 39)),
        (".a { @compose { b;; } }\n", (1, 19)),
        (".a { @inject { color;; } }\n", (1, 22)),
        ("@constants { --x: red;; }\n", (1, 23)),
        ("@t[dark] { --x: red;; }\n", (1, 21)),
        (";\n.a { color: red; }\n", (1, 1)),
    ] {
        let extra = ccss_compiler::diag::EXTRA_SEMICOLON.to_string();
        assert_eq!(grammar_error("semicolon_extra", src), (Some(place), extra), "{src}");
    }
    // Without its `;`, the block after `--b:` would be a rule.
    for src in ["@keyframes x;\n", "@import ;\n", ".a { color: ; }\n", ".a { --b: { c: d /* } */ }; }\n"] {
        let (_, message) = grammar_error("semicolon_wanted", src);
        assert_ne!(message, ccss_compiler::diag::EXTRA_SEMICOLON, "{src}");
    }
}

/// A Sass or a Less variable is said with the custom property to write for it.
#[test]
fn a_preprocessors_variable_is_said_as_a_custom_property() {
    for gap in ["$gap", "@gap"] {
        let text = format!(
            "`{gap}` isn't part of ccss: declare a custom property, `--gap: <value>;`, and read it \
             with `var(--gap)`"
        );
        for (src, column) in [
            (format!("{gap}: 4px;\n.a {{ top: 0; }}\n"), 1),
            (format!("{gap} : 4px;\n"), 1),
            (format!(".a {{ top: 0; {gap}: 4px; }}\n"), 14),
            (format!(".a {{ &:hover {{ {gap}: 4px; }} }}\n"), 16),
        ] {
            assert_eq!(grammar_error("variable", &src), (Some((1, column)), text.clone()), "{src}");
        }
    }
    // an at-rule's name isn't a variable's
    let (_, message) = grammar_error("variable_not", "@media: 4px;\n");
    assert_eq!(message, "a `@media:` statement isn't part of ccss");
}

/// `@compose` in a compound, in a nested rule there too, is said with what to write: a class nested in
/// a compound takes none either.
#[test]
fn compose_in_a_compound_is_said_with_what_to_write() {
    for (body, column) in [
        ("@compose { b; }", 1),
        ("top: 2px; @compose { b; }", 11),
        ("> i { @compose { b; } }", 7),
        (".c { @compose { b; } }", 6),
    ] {
        let before = ".a { @variants { size { l { top: 1px; } } @compound { size[l] { ";
        let said = grammar_error("compound", &format!("{before}{body} }} }} }} }}\n"));
        let text = "`@compose` isn't taken in `@compound`: write the composed class's declarations there \
                    instead";
        assert_eq!(said, (Some((1, before.len() + column)), text.to_string()), "{body}");
    }
}

/// Composing written another way, another tool's or a call's, is said with what to write.
#[test]
fn composing_another_way_is_said_with_ccsss() {
    let whole = ccss_compiler::diag::whole_class("b");
    let isnt = |rule: &str, block: &str| format!("`{rule}` isn't part of ccss: write `{block}`");
    let include = "`@include` isn't part of ccss: put the mixin's declarations in a class, and write \
                   `@compose { m; }`";
    let block = |classes: &str| format!("`@compose` takes a block: write `@compose {{ {classes} }}`");
    let in_rule = |classes: &str| {
        format!(
            "`@compose` isn't taken in the rule of a selector that isn't one class: give the element a \
             class, and nest that, `.<class> {{ @compose {{ {classes} }} }}`"
        )
    };
    for (src, column, message) in [
        (".a { @extend .b; }", 6, isnt("@extend", "@compose { b; }")),
        (".a { @extend %b !optional; }", 6, isnt("@extend", "@compose { b; }")),
        (".a { @extend .b, .c; }", 6, isnt("@extend", "@compose { b; c; }")),
        (".a { @extend .b.c; }", 6, isnt("@extend", "@compose { <class>; }")),
        (".a { @extend .b:hover; }", 6, isnt("@extend", "@compose { <class>; }")),
        (".a { &:hover { @extend .b; } }", 16, isnt("@extend", "@compose { b; }")),
        (".a { @apply p-0.5 hover:flex; }", 6, isnt("@apply", "@compose { p-0.5; hover:flex; }")),
        (".a { @include m; }", 6, include.to_string()),
        (".a { color: red; @include m(1px, 2px); }", 18, include.to_string()),
        (".a { @compose b; }", 6, block("b;")),
        (".a { @compose b c }", 6, block("b; c;")),
        (
            ".a { @compose { b, c; } }",
            17,
            "a class in `@compose` ends with a `;`: write `@compose { b; c; }`".to_string(),
        ),
        (
            ".a { @compose { /* two */ b\n c\n } }",
            27,
            "a class in `@compose` ends with a `;`: write `@compose { b; c; }`".to_string(),
        ),
        (".a { > i { @compose { b; c; } } }", 12, in_rule("b; c;")),
        (".a { > i { top: 0; @compose { b } } }", 20, in_rule("b;")),
        (".a { a:hover { @compose { p-4; hover:p-2; } } }", 16, in_rule("p-4; hover:p-2;")),
        (".a { @compose { c; b(tone: x); } }", 20, whole.clone()),
        (".a { @compose { b({ tone: 'x' }); } }", 17, whole.clone()),
    ] {
        let said = grammar_error("composing", &format!("{src}\n"));
        assert_eq!(said, (Some((1, column)), message), "{src}");
    }
    // Another at-rule there is only not wanted; and a `@compose` in a comment, or closed before the
    // error, isn't what's wrong.
    for (src, place) in [
        (".a { @foo b; }", (1, 6)),
        ("// use @compose { b c } here\n.a { 12px }", (2, 6)),
        ("/* as @compose { b(tone) } */\n.a { 12px }", (2, 6)),
        (".a { @compose { b } 12px }", (1, 21)),
    ] {
        let (at, message) = grammar_error("composing_not", &format!("{src}\n"));
        assert_eq!(at, Some(place), "{src}");
        assert!(message.starts_with("expected `@compose`"), "{message}");
    }
}

/// A variant's option, a class with its `.` and a default are each said with what ccss has.
#[test]
fn what_compose_and_variants_dont_take_is_said() {
    let dir = temp_dir("not_taken");
    let file = dir.join("a.ccss");
    let said = |src: &str| {
        fs::write(&file, format!("{src}\n.b {{ @variants {{ tone {{ x {{ top: 0; }} }} }} }}\n")).unwrap();
        let (_, place, message) = first_error(&file, &["--global"]);
        (place.unwrap().1, message)
    };
    for option in ["b[tone=x]", "b--tone-x", "b--x", "b.x", ".b[x]"] {
        let whole = ccss_compiler::diag::whole_class("b");
        let message = format!("unknown composed class '{option}' in '.a': {whole}");
        assert_eq!(said(&format!(".a {{ @compose {{ {option}; }} }}")), (17, message));
    }
    // A name nearer another class is that one, misspelt.
    let near = said(".a { @compose { b--lagre; } } .b--large { top: 0; }").1;
    assert!(near.contains("did you mean `b--large`?"), "{near}");
    let dot = "unknown composed class '.b' in '.a': a class has no `.` here; did you mean `b`?";
    assert_eq!(said(".a { @compose { .b; } }"), (17, dot.to_string()));
    let no_defaults = |rule: &str| {
        format!(
            "`{rule}` isn't part of ccss: a variant left out of a call applies none of its options, so \
             the look without it goes in the class itself"
        )
    };
    let variants = "tone { x { top: 0; } }";
    assert_eq!(
        said(&format!(".a {{ @defaults {{ tone: x; }} @variants {{ {variants} }} }}")),
        (6, no_defaults("@defaults"))
    );
    assert_eq!(
        said(&format!(".a {{ @variants {{ {variants} @default-variants {{ tone: x; }} }} }}")),
        (41, no_defaults("@default-variants"))
    );
}

/// The advice for a class nothing read defines is right for what was read: a file compiled alone
/// in a project whose files share their classes isn't told to `@import`.
#[test]
fn an_unknown_classes_advice_fits_the_resolution() {
    let dir = temp_dir("advice");
    let file = dir.join("a.ccss");
    fs::write(&file, ".a { @compose { nope; } }\n").unwrap();
    let advice = |args: &[&str]| first_error(&file, args).2;
    let alone = "Only this file and those it `@import`s were read: `--global` reads the project's others too.";
    assert!(advice(&[]).ends_with(alone), "{}", advice(&[]));
    assert!(advice(&["--global"]).contains("It is not defined in this file, any other .ccss file"));
    fs::write(dir.join("ccss.json"), "{ \"resolution\": \"scoped\" }").unwrap();
    assert!(advice(&[]).ends_with("add an `@import` for that file."), "{}", advice(&[]));
}

/// In a string, a comment or an escape, a `;` or a brace is the selector's: it's written as it is.
#[test]
fn a_semicolon_or_a_brace_in_a_selectors_string_comment_or_escape_is_its_own() {
    let dir = temp_dir("selector_text");
    let src = dir.join("a.ccss");
    for selector in [
        "b[title=\"a;b\"]",
        "b[title='{;}']",
        "b[title=\"a\\\";\"]",
        ".x\\;y",
        ".x\\{y\\}",
        "b /* one; { two */ > i",
    ] {
        // a comment isn't written
        let written = selector.replace("/* one; { two */ ", "");
        fs::write(
            &src,
            format!(".a {{\n  top: 0;\n  > {selector} {{ left: 0; }}\n}}\n"),
        )
        .unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_ccss"))
            .args([
                src.to_str().unwrap(),
                "--dev",
                "--out-dir",
                dir.join("out").to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{selector}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let css = fs::read_to_string(dir.join("out").join("a.utilities.css")).unwrap();
        assert!(
            css.replace("  ", " ").contains(&format!(".a > {written} {{")),
            "{selector}: {css}"
        );
    }
}

const UNKNOWN: &str = ".a {\n  colr: red;\n  @inject { widht; }\n}\n";

/// `UNKNOWN`'s two warnings, at `path`.
fn unknown_warnings(path: &str) -> Vec<String> {
    vec![
        format!("{path}:2:3: unknown property `colr`; did you mean `color`?"),
        format!("{path}:3:13: unknown property `widht`; did you mean `width`?"),
    ]
}

#[test]
fn an_unknown_property_is_a_warning_at_its_name() {
    let dir = temp_dir("unknown_cli");
    let file = dir.join("a.ccss");
    fs::write(&file, UNKNOWN).unwrap();
    for dev in [&["--dev"][..], &[]] {
        let out = Command::new(env!("CARGO_BIN_EXE_ccss"))
            .arg(&file)
            .args(dev)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        let said: Vec<String> = stderr
            .lines()
            .map(|l| l.strip_prefix("warning: ").unwrap_or(l).to_string())
            .collect();
        assert_eq!(said, unknown_warnings(&file.display().to_string()));
    }
}

#[test]
fn custom_prefixed_and_opaque_declarations_are_not_checked() {
    let dir = temp_dir("unknown_exempt");
    let file = dir.join("a.ccss");
    let src = ".a {\n  --brand-colr: red;\n  -webkit-box-orient: vertical;\n  COLOR: red;\n}\n\
               @media (width > 1px) {\n  .a { colr: red; }\n}\n@keyframes k {\n  from { colr: red; }\n}\n";
    fs::write(&file, src).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ccss"))
        .arg(&file)
        .arg("--dev")
        .output()
        .unwrap();
    assert!(
        out.status.success() && out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// What the compiler says of `src` in dev and production, which say the same: whether it compiled,
/// and each line's place and message.
fn said(name: &str, src: &str) -> (bool, Vec<(Option<ccss_compiler::diag::Place>, String)>) {
    let dir = temp_dir(name);
    let file = dir.join("a.ccss");
    fs::write(&file, src).unwrap();
    let [dev, prod] = [&["--dev"][..], &[]].map(|args| {
        let out =
            Command::new(env!("CARGO_BIN_EXE_ccss")).arg(&file).args(args).output().unwrap();
        let lines = String::from_utf8_lossy(&out.stderr)
            .lines()
            .map(|l| {
                let l = l.strip_prefix("warning: ").or(l.strip_prefix("error: ")).unwrap_or(l);
                let (_, place, message) = ccss_compiler::diag::read(l).unwrap();
                (place, message.to_string())
            })
            .collect::<Vec<_>>();
        (out.status.success(), lines)
    });
    assert_eq!(dev, prod, "{src}");
    dev
}

/// What a browser drops, or no element matches, is a warning at what was written, with what to
/// write instead: another tool's variable in a value, text added to the parent's class, and an
/// at-rule CSS doesn't have.
#[test]
fn what_would_do_nothing_is_a_warning() {
    let variable = |v: &str| {
        let name = &v[1..];
        format!(
            "`{v}` isn't part of ccss: declare a custom property, `--{name}: <value>;`, and read it \
             with `var(--{name})`"
        )
    };
    let joined = |text: &str, instead: &str| {
        format!(
            "`{text}` adds text to the class's name, which makes another class, one ccss exports \
             nothing for: {instead}"
        )
    };
    let dropped = |rule: &str, instead: &str| {
        format!("`{rule}` isn't an at-rule CSS or ccss has, so a browser drops the block{instead}")
    };
    let unread = |rule: &str| {
        format!(
            "`{rule}` isn't read here: a top-level at-rule's block is written out as it stands, and a \
             browser drops this part of it: write it in a class outside the block"
        )
    };
    let class = |rule: &str| {
        format!(
            "`{rule}` isn't part of ccss, and a browser drops the block: write a class, \
             `.pad {{ … }}`, and `@compose {{ pad; }}` where it's used"
        )
    };
    for (i, (src, place, message)) in [
        (".a { padding: $gap; }", (1, 15), variable("$gap")),
        (".a { margin: 0 calc(-$gap-x * 2); }", (1, 22), variable("$gap-x")),
        (".a { --pad: @gap; }", (1, 13), variable("@gap")),
        ("@tone[dark] { --pad: $gap; }", (1, 22), variable("$gap")),
        (
            ".a { color: red; &--big { color: blue; } }",
            (1, 18),
            joined("&--big", "a variation of the class is an option in its `@variants { … }`"),
        ),
        (
            ".a { color: red; &:hover &__icon { color: blue; } }",
            (1, 26),
            joined("&__icon", "a part of it is a nested class, `.icon { … }`"),
        ),
        (
            ".a { @variants { size { lg { &-icon { color: blue; } } } } }",
            (1, 30),
            joined("&-icon", "a part of it is a nested class, `.icon { … }`"),
        ),
        (
            ".a { color: red; &div { color: blue; } }",
            (1, 18),
            joined("&div", "for a `div` that has the class, write `div&`"),
        ),
        ("@fontface { font-family: x; }", (1, 1), dropped("@fontface", "; did you mean `@font-face`?")),
        ("@constant { --x: 1px; }", (1, 1), dropped("@constant", "; did you mean `@constants`?")),
        (
            "\n@tone dark { --x: red; }",
            (2, 1),
            dropped("@tone", ": a theme's custom properties go in `@tone[dark] { … }`"),
        ),
        (
            "@theme { --x: red; }",
            (1, 1),
            dropped(
                "@theme",
                ": custom properties every theme shares go in `@constants { … }`, and one \
                 theme's in `@theme[<name>] { … }`",
            ),
        ),
        ("@tone dark { color: red; }", (1, 1), dropped("@tone", "")),
        ("@layer base { a { @compose { b; } } }", (1, 19), unread("@compose")),
        ("@media print { .a { top: 0; @inject { color; } } }", (1, 29), unread("@inject")),
        ("@mixin pad($x) { padding: 1px; }", (1, 1), class("@mixin")),
        ("@utility pad { padding: 1px; }", (1, 1), class("@utility")),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            said(&format!("nothing_{i}"), &format!("{src}\n")),
            (true, vec![(Some(place), message)]),
            "{src}"
        );
    }
}

/// None of them is said of what CSS reads: a `$`, an `@` or an `&` in a string, a URL or a comment,
/// an `&` with nothing joined to it, and the at-rules CSS has.
#[test]
fn what_css_reads_is_not_warned_about() {
    let src = r#".a {
  content: "$gap @gap";
  font-family: Foo\@Bar, é\$x;
  background: url(a@2x.png) /* $gap */;
  & /* &--x */ i { color: red; }
  &.b { color: red; }
  & .b, div& { color: red; }
  a[href$="&--x"] & { color: red; }
}
@font-face { font-family: x; src: url(x.woff2); }
@counter-style x { system: cyclic; symbols: "x"; }
@font-palette-values --x { font-family: x; }
@page { margin: 1cm; }
@view-transition { navigation: auto; }
@position-try --x { left: 0; }
@property --x { syntax: "*"; inherits: true; }
@-ms-viewport { width: device-width; }
@layer base { a { content: "@compose { b; }"; /* @inject { color; } */ } @composer { top: 0; } }
"#;
    assert_eq!(said("nothing_said", src), (true, vec![]));
}

/// A bracket that closes none, and a `{ … }` after a `<name>:`, are errors where they're written,
/// in dev as in production, whose CSS can't hold them.
#[test]
fn an_extra_bracket_and_a_block_after_a_colon_are_errors() {
    let extra = |b: char| format!("this `{b}` closes nothing: remove it, or open it before");
    let block = "a `:` can't come before a `{`: a selector doesn't end in one, and a declaration's \
                 value isn't a `{ … }` block";
    for (i, (src, place, message)) in [
        (".a { padding: 1px); }", (1, 18), extra(')')),
        (".a { --x: calc(1px + 2px)) ; }", (1, 26), extra(')')),
        (".a { grid-template-columns: [x] 1fr]; }", (1, 36), extra(']')),
        (".a { --a: { b: c } }", (1, 6), block.to_string()),
        (".a { font: { color: red; } }", (1, 6), block.to_string()),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            said(&format!("extra_{i}"), &format!("{src}\n")),
            (false, vec![(Some(place), message)]),
            "{src}"
        );
    }
}

/// The result lines of `mode` (`--build` or `--batch`) over the one job `file`.
fn job_lines(mode: &[&str], dir: &std::path::Path, file: &std::path::Path) -> Vec<String> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ccss"))
        .args(mode)
        .args(["--src-dir", dir.to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        child.stdin.as_mut().unwrap(),
        "{}\t{}",
        file.display(),
        dir.join("out").display()
    )
    .unwrap();
    let out = child.wait_with_output().unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(String::from)
        .collect()
}

#[test]
fn a_jobs_warnings_are_warn_lines_before_its_result() {
    let dir = temp_dir("unknown_jobs");
    let file = dir.join("a.ccss");
    fs::write(&file, UNKNOWN).unwrap();
    let job = file.display().to_string();
    let canonical = fs::canonicalize(&file).unwrap().display().to_string();
    let warn = |path: &str| {
        unknown_warnings(path)
            .into_iter()
            .map(|w| format!("WARN\t{job}\t{w}"))
            .collect::<Vec<_>>()
    };
    for (mode, path, result) in [
        (&["--build", "--dev"][..], &canonical, "OK"),
        (&["--build", "--dev"][..], &canonical, "SKIP"),
        (&["--build"][..], &canonical, "OK"),
        (&["--batch", "--dev"][..], &job, "OK"),
    ] {
        let mut want = warn(path);
        want.push(format!("{result}\t{job}"));
        assert_eq!(job_lines(mode, &dir, &file), want, "{mode:?}");
    }
}

#[test]
fn the_daemon_writes_a_jobs_warnings_at_every_request() {
    let dir = temp_dir("unknown_daemon");
    let file = dir.join("a.ccss");
    fs::write(&file, UNKNOWN).unwrap();
    let job = file.display().to_string();
    let mut child = Command::new(env!("CARGO_BIN_EXE_ccss"))
        .args(["--daemon", "--dev", "--src-dir", dir.to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut cin = child.stdin.take().unwrap();
    let mut cout = BufReader::new(child.stdout.take().unwrap());
    for result in ["OK", "SKIP"] {
        writeln!(cin, "{job}\t{}\nEND", dir.join("out").display()).unwrap();
        cin.flush().unwrap();
        let mut lines = Vec::new();
        loop {
            let mut l = String::new();
            assert_ne!(
                cout.read_line(&mut l).unwrap(),
                0,
                "daemon closed stdout before DONE"
            );
            if l.trim_end() == "DONE" {
                break;
            }
            lines.push(l.trim_end().to_string());
        }
        let mut want: Vec<String> = unknown_warnings(&job)
            .into_iter()
            .map(|w| format!("WARN\t{job}\t{w}"))
            .collect();
        want.push(format!("{result}\t{job}"));
        assert_eq!(lines, want);
    }
    writeln!(cin, "QUIT").unwrap();
    drop(cin);
    child.wait().unwrap();
}

#[test]
fn a_missing_semicolon_is_said_at_the_next_declarations_name() {
    let text = "a `;` is missing before `background`: declarations are separated by `;`";
    assert_eq!(
        grammar_error(
            "semicolon_line",
            ".a {\n  color: red\n  background: blue;\n}\n"
        ),
        (Some((3, 3)), text.to_string())
    );
    assert_eq!(
        grammar_error("semicolon_same", ".a { color: red background: blue; }\n").0,
        Some((1, 17))
    );
}

#[test]
fn a_colon_that_may_be_the_values_own_is_a_warning_naming_the_value() {
    let dir = temp_dir("semicolon_warning");
    let file = dir.join("a.ccss");
    let src = ".a {\n  filter: progid:DXImage.gradient(c=#fff);\n  --x: a:b;\n  \
               background: url(http://h/a.png);\n}\n";
    fs::write(&file, src).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ccss"))
        .arg(&file)
        .arg("--dev")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        format!(
            "warning: {}:2:11: the value of `filter`, `progid:DXImage.gradient(c=#fff)`, \
             holds a `:` outside parentheses: if a `;` is missing before `progid`, add one\n",
            file.display()
        )
    );
}

/// A custom property whose `;` is missing before the next declaration is an error at that
/// declaration's name, from the build and from `--format` alike: in a theme block (read by
/// ccss-theme), in `@constants[<axis>]`, in `:root` and in `@constants`.
#[test]
fn a_custom_propertys_missing_semicolon_is_an_error_at_the_next_name() {
    let text =
        |name: &str| format!("a `;` is missing before `{name}`: declarations are separated by `;`");
    for (name, src, next) in [
        ("custom_semicolon_theme", "@palette[dark] {\n  --fg: #f0f0f0\n  --red: #ff5555;\n}\n", "--red"),
        ("custom_semicolon_constants_axis", "@constants[size] {\n  --w: 1px\n  --h: 2px;\n}\n", "--h"),
        ("custom_semicolon_root", ":root {\n  --gap: 4px\n  --pad: 8px;\n}\n", "--pad"),
        ("custom_semicolon_constants", "@constants {\n  --z: 1\n  color: red;\n}\n", "color"),
    ] {
        assert_eq!(grammar_error(name, src), (Some((3, 3)), text(next)), "{name}");
    }
}

#[test]
fn a_missing_semicolon_before_a_nested_rule_is_said_at_the_declaration() {
    let text = "a `;` is missing at the end of this `color` declaration: without it, the declaration is \
                read as part of the selector of the rule after it";
    let src = ".a {\n  color: red\n  &:hover { color: blue; }\n}\n";
    assert_eq!(
        grammar_error("semicolon_rule", src),
        (Some((2, 3)), text.to_string())
    );
    let file = std::env::temp_dir()
        .join(format!("ccss_diag_semicolon_rule_{}", std::process::id()))
        .join("a.ccss");
    let (_, place, message) = first_error(&file, &["--dev"]);
    assert_eq!((place, message.as_str()), (Some((2, 3)), text));
    // Before one of ccss's own blocks, whose items no rule could hold; and the first of two.
    for (src, column) in [
        (".a { color: red @compose { b; } }\n", 6),
        (".a { top: 0; /* red */ color: red\n  @compose { b; c; } }\n", 24),
        (".a { &:hover { color: red @compose { b; } } }\n", 16),
        (".a { > i { color: red @compose { b; } } }\n", 12),
        (".a { color: red @inject { color; } }\n", 6),
        (".a { color: red &:hover { top: 0 @compose { b; } } }\n", 6),
    ] {
        assert_eq!(grammar_error("semicolon_block", src), (Some((1, column)), text.to_string()), "{src}");
    }
    // With no block, it's read into the value.
    for name in ["@compose", "@apply", "@include"] {
        assert_eq!(
            grammar_error("semicolon_at", &format!(".a {{ color: red\n  {name} b; }}\n")),
            (Some((2, 3)), format!("a `;` is missing before `{name}`: declarations are separated by `;`"))
        );
    }
    // A state's `:` isn't a declaration's.
    let state = grammar_error("semicolon_state", ".a { a:hover { 12px } }\n").1;
    assert!(state.starts_with("expected"), "{state}");
}

#[test]
fn an_at_rules_descriptors_are_not_unknown_properties() {
    let dir = temp_dir("descriptors");
    let file = dir.join("a.ccss");
    let src = "@font-face { font-family: \"Inter\"; src: url(inter.woff2) format(\"woff2\"); \
               font-display: swap; unicode-range: U+0000-00FF; }\n\
               @property --angle { syntax: \"<angle>\"; inherits: false; initial-value: 0deg; }\n";
    fs::write(&file, src).unwrap();
    for mode in [&[][..], &["--dev"][..]] {
        let out = Command::new(env!("CARGO_BIN_EXE_ccss"))
            .arg(&file)
            .args(mode)
            .output()
            .unwrap();
        assert!(
            out.status.success() && out.stderr.is_empty(),
            "{mode:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    // A `;` missing in one is still an error.
    assert_eq!(
        grammar_error(
            "descriptor_semicolon",
            "@font-face {\n  src: url(a.woff2)\n  font-display: swap;\n}\n"
        ),
        (
            Some((3, 3)),
            "a `;` is missing before `font-display`: declarations are separated by `;`".to_string()
        )
    );
}

#[test]
fn a_colon_in_a_comment_in_a_value_is_the_comments() {
    let dir = temp_dir("comment_colon");
    let file = dir.join("a.ccss");
    let src = ".a {\n  margin: 0 /* top: 1px */ auto;\n  transition: opacity 0.2s, /* note: slow */\n    \
               transform 0.2s;\n}\n";
    fs::write(&file, src).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ccss"))
        .arg(&file)
        .arg("--dev")
        .output()
        .unwrap();
    assert!(
        out.status.success() && out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A rule named for an id is an error at the id that says what to write instead, from the
/// single-file CLI and from `--format`, at each place a rule can be: top-level, nested in a rule,
/// in a state block, in a variant option. What it says to write compiles where it says to write
/// it: the class, in the id's place, and the CSS rule for the id's element, taken from the message
/// and written at the place the message names.
#[test]
fn a_rule_named_for_an_id_is_said_at_the_id() {
    let message = |id: &str, css: &str| {
        format!(
            "`#{id}` is an id, and a ccss rule is named for a class: write `.{id}`, or, to style \
             the element whose id is `{id}`, write {css}"
        )
    };
    // Each case: its source, the id's place, the id, what the message says to write for the id's
    // element, and the source with that written where the message says, at `CSS`.
    let cases = [
        (
            "id_top",
            ".a { color: red; }\n#main { color: blue; }\n",
            (2, 1),
            "main",
            "`#main { … }` inside `@layer base { … }`",
            ".a { color: red; }\n@layer base {\n  CSS { color: blue; }\n}\n",
        ),
        (
            "id_spaced",
            "# main { color: blue; }\n",
            (1, 1),
            "main",
            "`#main { … }` inside `@layer base { … }`",
            "@layer base {\n  CSS { color: blue; }\n}\n",
        ),
        (
            "id_nested",
            ".card {\n  #title { color: blue; }\n}\n",
            (2, 3),
            "title",
            "`& #title { … }`",
            ".card {\n  CSS { color: blue; }\n}\n",
        ),
        (
            "id_in_state",
            ".card {\n  :hover {\n    #title { color: blue; }\n  }\n}\n",
            (3, 5),
            "title",
            "`&:hover #title { … }` in the rule that holds `:hover { … }`",
            ".card {\n  :hover {\n    color: red;\n  }\n  CSS { color: blue; }\n}\n",
        ),
        (
            "id_in_state_with_amp",
            ".card {\n  &[data-open]:hover {\n    #title { color: blue; }\n  }\n}\n",
            (3, 5),
            "title",
            "`&[data-open]:hover #title { … }` in the rule that holds `&[data-open]:hover { … }`",
            ".card {\n  CSS { color: blue; }\n}\n",
        ),
        (
            "id_in_option",
            ".card {\n  @variants {\n    size {\n      big {\n        #title { color: blue; }\n      }\n    }\n  }\n}\n",
            (5, 9),
            "title",
            "`& #title { … }`",
            ".card {\n  @variants {\n    size {\n      big {\n        CSS { color: blue; }\n      }\n    }\n  }\n}\n",
        ),
    ];
    let compiles = |name: &str, src: &str| {
        let dir = temp_dir(name);
        let file = dir.join("a.ccss");
        fs::write(&file, src).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_ccss"))
            .arg(&file)
            .args(["--out-dir", dir.join("out").to_str().unwrap()])
            .output()
            .unwrap();
        assert!(
            out.status.success() && out.stderr.is_empty(),
            "{name}:\n{src}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    for (name, src, place, id, css, fixed) in cases {
        assert_eq!(
            grammar_error(name, src),
            (Some(place), message(id, css)),
            "{name}"
        );
        // The class, in the id's place.
        let class = src
            .replacen("# ", "#", 1)
            .replacen(&format!("#{id}"), &format!(".{id}"), 1);
        compiles(&format!("{name}_class"), &class);
        // The CSS rule the message names, written where it says.
        let rule = css
            .split('`')
            .nth(1)
            .unwrap()
            .strip_suffix(" { … }")
            .unwrap();
        compiles(&format!("{name}_css"), &fixed.replace("CSS", rule));
    }

    let dir = temp_dir("id_no_app_layer");
    let file = dir.join("a.ccss");
    fs::write(&file, "#main { color: blue; }\n").unwrap();
    assert_eq!(
        first_error(&file, &["--no-app-layer"]).2,
        "`#main` is an id, and a ccss rule is named for a class: write `.main`"
    );
}

/// What looks like a `//` comment in a value but isn't one is the value's: a URL in brackets or
/// in quotes, a `//` in a `/* */` comment. A `//` comment after a `;` is left out of the CSS.
#[test]
fn a_url_in_brackets_or_quotes_is_the_values() {
    let dir = temp_dir("value_url");
    let src = dir.join("a.ccss");
    fs::write(
        &src,
        ".a {\n  background: url(//h/a.png) no-repeat; // the brand's\n  \
         --docs: \"https://example.com/x\";\n  margin: 0 /* a // b */;\n}\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ccss"))
        .arg(&src)
        .arg("--dev")
        .args(["--out-dir", dir.join("out").to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        out.status.success() && out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let css = fs::read_to_string(dir.join("out").join("a.utilities.css")).unwrap();
    for decl in [
        "background: url(//h/a.png) no-repeat;",
        "--docs: \"https://example.com/x\";",
        "margin: 0",
    ] {
        assert!(css.contains(decl), "{decl}: {css}");
    }
    assert!(!css.contains("brand"), "{css}");
}

/// An unquoted data URL, whose base64 may hold a `//` after its `;`, is the value's, as CSS reads
/// it: in a theme block and in a top-level `@layer base` body, both written as they are.
#[test]
fn an_unquoted_data_url_is_the_values() {
    let url = "url(data:image/png;base64,AA//BB)";
    let dir = temp_dir("data_url");
    let src = dir.join("a.ccss");
    fs::write(
        &src,
        format!(
            "@palette[dark] {{\n  --bg: {url};\n}}\n\
             @layer base {{\n  .x {{ background: {url}; }}\n}}\n\
             .a {{ color: var(--bg); }}\n"
        ),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ccss"))
        .arg(&src)
        .arg("--dev")
        .args(["--out-dir", dir.join("out").to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        out.status.success() && out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut css = String::new();
    for entry in fs::read_dir(dir.join("out")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|x| x == "css") {
            css += &fs::read_to_string(path).unwrap();
        }
    }
    for decl in [format!("--bg: {url};"), format!("background: {url};")] {
        assert!(css.contains(&decl), "{decl}: {css}");
    }
}

/// A `//` comment where one can't start, anywhere but after a `;`, `{` or `}`, is an error at its
/// `//`, from the single-file CLI and from `--format` alike: in a value, between a property's name
/// and its `:`, in a selector, in an at-rule's condition, in a theme block, in a top-level
/// `@keyframes` body. One straight after a `:` is a URL's, or a comment before the value: the
/// message says where each goes.
#[test]
fn a_line_comment_where_one_cant_start_is_said_at_it() {
    let misplaced = "a `//` comment can start only after a `;`, `{` or `}`, on that line or a \
                     later one: a declaration's goes after its `;`";
    let after_colon = "a `//` after a `:` starts a comment, and a `//` comment can start only \
                       after a `;`, `{` or `}`: write a URL in `url(…)` or in quotes, and a \
                       declaration's comment after its `;`";
    for (name, src, place, message) in [
        (
            "value",
            ".a {\n  margin: 0 // top\n    auto;\n}\n",
            (2, 13),
            misplaced,
        ),
        (
            "name",
            ".a {\n  color // c\n  : red;\n}\n",
            (2, 9),
            misplaced,
        ),
        (
            "selector",
            ".a, // c\n.b { color: red; }\n",
            (1, 5),
            misplaced,
        ),
        (
            "condition",
            "@media (min-width: 1px) // c\n{ .a { color: red; } }\n",
            (1, 25),
            misplaced,
        ),
        (
            "theme",
            "@palette[dark] {\n  --fg: white // c\n;\n}\n",
            (2, 15),
            misplaced,
        ),
        (
            "after_open_quote",
            ".a { content: \"x; }\n.b {\n  color: red // c\n}\n",
            (3, 14),
            misplaced,
        ),
        (
            "keyframes",
            "@keyframes k {\n  0% { opacity: 0 // c\n  }\n}\n",
            (2, 19),
            misplaced,
        ),
        (
            "url",
            ".a {\n  --docs: https://example.com/x;\n}\n",
            (2, 17),
            after_colon,
        ),
        (
            "after_colon",
            ".a {\n  color: // c\n    red;\n}\n",
            (2, 10),
            after_colon,
        ),
        (
            "theme_url",
            "@palette[dark] {\n  --docs: https://example.com/x;\n}\n",
            (2, 17),
            after_colon,
        ),
    ] {
        assert_eq!(
            grammar_error(name, src),
            (Some(place), message.to_string()),
            "{name}"
        );
    }
}
