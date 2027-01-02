use ccss_compiler::{ast, atomize::{self, Reach}, compile, config::{self, ProjectConfig, ThemeConfig}, diag, emit, format, incremental, inline, lower, lsp, module_loader, outside, paths, references::{self, Declared, References}, scoped, theme_sync, tsgen, uses::Uses, CCSSDocument};
use std::{borrow::Cow, collections::HashMap, env, fs, io::Read, path::{Component, Path, PathBuf}};

fn main() {
    if let Err(Errors(errors)) = run() {
        for e in errors {
            eprintln!("error: {e}");
        }
        std::process::exit(1);
    }
}

/// A run's or a job's errors, each a diagnostic in [`diag`]'s form: the CLI prints each after
/// `error: `, and a job's `ERR` line holds each in a field of its own ([`job_line`]).
#[derive(Debug)]
struct Errors(Vec<String>);

impl From<String> for Errors {
    fn from(e: String) -> Self {
        Errors(vec![e])
    }
}

impl From<&str> for Errors {
    fn from(e: &str) -> Self {
        Errors(vec![e.to_string()])
    }
}

/// A job's `WARN\t<job>\t<warning>` lines, one a warning, each ending in a line break: written
/// before its result line, whatever the result.
fn warn_lines(job: &str, warnings: &[String]) -> String {
    warnings
        .iter()
        .map(|w| job_line("WARN", job, std::slice::from_ref(w)) + "\n")
        .collect()
}

/// A job's result line, every mode's: `<status>\t<job>`, then each of `fields` (an `ERR` line's
/// errors) after a tab. A line break or a tab in the job or a field is written as a space, so
/// each stays one field.
fn job_line(status: &str, job: &str, fields: &[String]) -> String {
    let mut line = format!("{status}\t{}", diag::one_line(job));
    for f in fields {
        line.push('\t');
        line.push_str(&diag::one_line(f));
    }
    line
}

/// The lines of a failure of the whole project, each ending in a line break: `FAILED\t<error>…`,
/// every error once, then `ERR\t<job>` for each job, with no error of its own. (With them on every
/// job's line, a project of many files with an error in each writes the square of its errors.)
fn failed_lines(jobs: &[(String, String)], errors: &[String]) -> String {
    let failed = errors.split_first().map(|(first, rest)| job_line("FAILED", first, rest));
    let jobs = jobs.iter().map(|(job, _)| job_line("ERR", job, &[]));
    failed.into_iter().chain(jobs).map(|line| line + "\n").collect()
}

const USAGE: &str =
    "usage: ccss <file.ccss> [--out-dir <dir>] [--dev] | ccss --build … | ccss --help";

/// What `ccss --guide` prints, after its front matter: the skill for agents, so the two can't differ.
const SKILL: &str = include_str!("../../skills/ccss/SKILL.md");

/// What `ccss --help` prints: each mode and the flags it reads.
const HELP: &str = "\
ccss: compiles .ccss files to CSS and TypeScript

usage:
  ccss <file.ccss> [--out-dir <dir>] [--dev] [--global [--src-dir <dir>]... [--manifest-out <dir>]]
      Compile one file into --out-dir (default: `out` beside it), for production unless --dev.
      --global resolves its @compose tokens against every .ccss file under the --src-dir roots
      (default: the file's folder), not only its @imports.
  ccss <file.ccss> --format [--print-width <n>]
      Format the file in place.
  ccss --build [--dev] [--src-dir <dir>]... [--manifest-out <dir>] [--sync-themes <ccss.json>]
               [--sheet-out <dir>] [--prefix <p>]
      Compile the jobs on stdin (one `<file>\\t<out dir>` a line) as one tree, and answer a line
      per job on stdout (`OK`, `SKIP` or `ERR`), after one with the errors that fail every job,
      if any (`FAILED`). A line `USE\\t<export>\\t<export>` among the jobs says the app puts these
      two classes on one element, and the first is to win; for a line `MET\\t<class list>`, a list
      an element of the page had, `UNORDERED` lines name the pairs in it that nothing orders. In
      production the shared sheets go to --sheet-out (default: the folder that holds every job's
      out dir), their classes named short after --prefix (default: ccss.json's `prefix`, else
      two characters hashed from the package's name; empty for none).
  ccss --batch [--dev] [--global [--src-dir <dir>]... [--manifest-out <dir>]] [--sheet-out <dir>]
               [--prefix <p>]
      As --build, each file compiled on its own.
  ccss --daemon --src-dir <dir> [--dev] [--manifest-out <dir>]
      Hold the tree and compile each request's jobs as --build does (the Vite plugin's dev
      server); a request ends with an `END` line.
  ccss --lsp [--src-dir <dir>] [--print-width <n>]
      A language server on stdin and stdout; --print-width is for the files it formats.
  ccss --theme-sync [--src-dir <dir>] [--config <ccss.json>] [--check]
      Write the theme blocks from the @inject registry and ccss.json; with --check, write
      nothing and exit 1 if any is out of date.
  ccss --format-stdin [--print-width <n>]
      Format stdin to stdout.
  ccss --guide
      Print how to write ccss, on one page.

Wherever CSS is written:
  --app-layer <name>   the app's layer, first in every @layer statement (default: base)
  --no-app-layer       no app layer

  -h, --help           this
  -V, --version        the version
";

/// Every flag ccss reads, and whether a value follows it.
const FLAGS: &[(&str, bool)] = &[
    ("--app-layer", true),
    ("--batch", false),
    ("--build", false),
    ("--check", false),
    ("--config", true),
    ("--daemon", false),
    ("--dev", false),
    ("--format", false),
    ("--format-stdin", false),
    ("--global", false),
    ("--guide", false),
    ("--help", false),
    ("-h", false),
    ("--lsp", false),
    ("--manifest-out", true),
    ("--no-app-layer", false),
    ("--out-dir", true),
    ("--prefix", true),
    ("--print-width", true),
    ("--sheet-out", true),
    ("--src-dir", true),
    ("--sync-themes", true),
    ("--theme-sync", false),
    ("--version", false),
    ("-V", false),
];

/// An argument that starts with `-` and isn't one of [`FLAGS`], or a flag missing its value, is
/// an error: a mistyped flag isn't passed over.
fn check_args(args: &[String]) -> Result<(), String> {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if !arg.starts_with('-') {
            continue;
        }
        match FLAGS.iter().find(|(flag, _)| flag == arg) {
            Some((_, false)) => {}
            Some((_, true)) => {
                args.next()
                    .ok_or_else(|| format!("{arg} needs a value; `ccss --help` lists the flags"))?;
            }
            None => return Err(format!("{arg} isn't a ccss flag; `ccss --help` lists them")),
        }
    }
    Ok(())
}

/// How a file's `@compose` tokens are resolved.
///
/// * `Scoped` — each file resolves tokens against its own transitive `@import`
///   graph (the default for the bare CLI).
/// * `Global` — tokens resolve against one project-wide registry built from every
///   file under a source root, with no `@import` required. `imports` is that
///   shared registry; `origins` are the *other* files this particular file
///   composes from (emitted as side-effect imports).
enum Resolution<'a> {
    Scoped {
        /// Whether the file is compiled alone in a project whose own resolution is global, where an
        /// unknown class may be one this command doesn't read ([`atomize::Reach::Alone`]).
        alone: bool,
    },
    Global {
        imports: &'a module_loader::ResolvedImports,
        origins: &'a [PathBuf],
        /// Project-wide top-level identity names, so a bare nested reference to a
        /// class declared in another file resolves contextually rather than minting
        /// a colliding component. Must match what `load_global` resolved with.
        known: &'a std::collections::HashSet<String>,
    },
}

fn run() -> Result<(), Errors> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{HELP}");
        return Ok(());
    }
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("ccss {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args.iter().any(|a| a == "--guide") {
        let guide = SKILL.splitn(3, "---\n").last().unwrap_or(SKILL);
        print!("{}", guide.trim_start());
        return Ok(());
    }
    check_args(&args)?;

    // The app's layer, first in every @layer statement this process writes (see
    // `ccss_compiler::layers::app_layer`).
    if args.iter().any(|a| a == "--no-app-layer") {
        ccss_compiler::layers::set_app_layer(None);
    } else if let Some(name) = flag_value(&args, "--app-layer") {
        ccss_compiler::layers::check_app_layer(&name, None)?;
        ccss_compiler::layers::set_app_layer(Some(name));
    }

    // --format-stdin: read CCSS from stdin, write formatted output to stdout, for editor
    // integrations that pipe a buffer (conform.nvim).
    if args.first().map(|a| a == "--format-stdin").unwrap_or(false) {
        let mut src = String::new();
        std::io::stdin().read_to_string(&mut src).map_err(|e| e.to_string())?;
        let out = format::format_ccss_with_width(&src, print_width(&args))
            .map_err(|e| diag::parse_error("<stdin>", &e))?;
        print!("{out}");
        return Ok(());
    }

    // --batch: compile many files in a single process invocation (see `run_batch`): how the Vite
    // plugin builds a scoped project.
    if args.iter().any(|a| a == "--batch") {
        let dev = args.iter().any(|a| a == "--dev");
        let global = args.iter().any(|a| a == "--global");
        let src_dir = flag_value(&args, "--src-dir");
        let manifest_out = flag_value(&args, "--manifest-out");
        let options = WholeOptions::from_args(&args)?;
        return paths::within_build(|| run_batch(dev, global, src_dir.as_deref(), manifest_out.as_deref(), &options));
    }

    // --build: whole-program compile (resolve the tree once, emit each file from the
    // merged graph). Same stdin job protocol as --batch, and the same output as
    // --batch --global, without parsing and lowering each file again.
    if args.iter().any(|a| a == "--build") {
        let dev = args.iter().any(|a| a == "--dev");
        let src_dir = flag_value(&args, "--src-dir");
        let manifest_out = flag_value(&args, "--manifest-out");
        let sync_themes = flag_value(&args, "--sync-themes");
        let options = WholeOptions::from_args(&args)?;
        return paths::within_build(|| {
            run_build(dev, src_dir.as_deref(), manifest_out.as_deref(), sync_themes.as_deref(), &options)
        });
    }

    // --daemon: long-lived incremental compiler for dev. Holds the project in memory
    // and re-lowers only changed files per request (see `run_daemon`).
    if args.iter().any(|a| a == "--daemon") {
        let dev = args.iter().any(|a| a == "--dev");
        let src_dir = flag_value(&args, "--src-dir");
        let manifest_out = flag_value(&args, "--manifest-out");
        return run_daemon(src_dir.as_deref(), manifest_out.as_deref(), dev);
    }

    // --lsp: language server over stdio (JSON-RPC), which the editor spawns. --src-dir seeds its
    // project eagerly, otherwise the workspace root from `initialize` is scanned.
    if args.iter().any(|a| a == "--lsp") {
        let src_dir = flag_value(&args, "--src-dir");
        return Ok(lsp::run_lsp(src_dir.as_deref(), print_width(&args))?);
    }

    // --theme-sync: regenerate every @<axis>[<variant>] block under --src-dir from
    // the project's @inject registry + ccss.json. Writes changed files in place;
    // with --check it writes nothing and exits non-zero if any file is stale (CI).
    if args.iter().any(|a| a == "--theme-sync") {
        let check = args.iter().any(|a| a == "--check");
        let src_dir = flag_value(&args, "--src-dir");
        let config_path = flag_value(&args, "--config");
        return paths::within_build(|| run_theme_sync(src_dir.as_deref(), config_path.as_deref(), check));
    }

    // ── single-file mode ────────────────────────────────────────────────────────
    let mut iter = args.iter();
    let path = iter.next().cloned().ok_or(USAGE)?;

    let mut out_dir_override: Option<String> = None;
    let mut dev_mode = false;
    let mut format_mode = false;
    let mut global_mode = false;
    let mut src_dir_override: Option<String> = None;
    let mut manifest_out_override: Option<String> = None;
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--out-dir" => {
                out_dir_override =
                    Some(iter.next().cloned().ok_or("--out-dir requires a directory argument")?);
            }
            "--dev" => dev_mode = true,
            "--format" => format_mode = true,
            "--global" => global_mode = true,
            "--src-dir" => {
                // The first is the root; more add source roots (see `walk_roots`).
                let dir = iter.next().cloned().ok_or("--src-dir requires a directory argument")?;
                src_dir_override.get_or_insert(dir);
            }
            "--manifest-out" => {
                manifest_out_override = Some(
                    iter.next().cloned().ok_or("--manifest-out requires a directory argument")?,
                );
            }
            _ => {}
        }
    }

    // A file compiled alone is a build of its own ([`paths::build`]).
    let _build = paths::build();
    if format_mode {
        let src = fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let formatted = format::format_ccss_with_width(&src, print_width(&args))
            .map_err(|e| diag::parse_error(&path, &e))?;
        // Write back in place: a whole file or none, through a symlink.
        write_atomic(Path::new(&path), &formatted).map_err(|e| e.to_string())?;
        return Ok(());
    }

    let out_dir = match out_dir_override {
        Some(d) => PathBuf::from(d),
        None => {
            let p = Path::new(&path);
            p.parent().unwrap_or(Path::new(".")).join("out")
        }
    };

    if global_mode {
        // Global mode is project-wide: build one registry from every file under
        // the source root (default: the input file's own directory), then compile
        // this file against it.
        let src_root = match src_dir_override {
            Some(d) => PathBuf::from(d),
            None => Path::new(&path).parent().unwrap_or(Path::new(".")).to_path_buf(),
        };
        let files = walk_roots(&src_root, &args);
        let (_, refs) = references_of(&src_root);
        let global = module_loader::load_global(&files, &refs).map_err(Errors)?;
        let texts: Vec<String> = files.iter().filter_map(|f| fs::read_to_string(f).ok()).collect();
        let declared = Declared::of_sources(texts.iter().map(String::as_str), &refs);
        // The theme manifest is project-wide; emit it to `--manifest-out` when given
        // (the plugin points this at its cache root) else alongside this file's output.
        let manifest_dir = manifest_out_override
            .as_deref()
            .map(PathBuf::from)
            .unwrap_or_else(|| out_dir.clone());
        write_theme_manifest(&manifest_dir, &global.theme_manifest, &src_root)?;
        let key = paths::canonicalize(Path::new(&path)).unwrap_or_else(|_| PathBuf::from(&path));
        let origins = global.file_origins.get(&key).map(Vec::as_slice).unwrap_or(&[]);
        let resolution = Resolution::Global {
            imports: &global.imports,
            origins,
            known: &global.known_top_level,
        };
        compile_and_warn(&path, &out_dir, dev_mode, &resolution, &refs, &declared)
    } else {
        // The project's names: those of every `.ccss` file in the folder of its `ccss.json`, or
        // with none, in the file's own folder (as `--global`'s default root), and its references'.
        let (config, refs) = references_of(Path::new(&path));
        let root = match &config {
            Some(config) => config.parent().unwrap_or(Path::new(".")).to_path_buf(),
            None => Path::new(&path).parent().unwrap_or(Path::new(".")).to_path_buf(),
        };
        let declared = Declared::of_project(&root, &refs);
        let resolution = config
            .and_then(|config| fs::read_to_string(config).ok())
            .map(|text| config::Resolution::from_json(&text));
        let alone = !matches!(resolution, Some(Ok(config::Resolution::Scoped)));
        compile_and_warn(&path, &out_dir, dev_mode, &Resolution::Scoped { alone }, &refs, &declared)
    }
}

/// The reference sheets of the `ccss.json` that governs `start`, a source or a folder of them
/// ([`references::nearest_config`]), read ([`References::read`]), with that `ccss.json`; none
/// where there's no `ccss.json`.
fn references_of(start: &Path) -> (Option<PathBuf>, References) {
    let config = references::nearest_config(start);
    let refs = config.as_deref().map(References::read).unwrap_or_default();
    (config, refs)
}

/// Before a production build of the project `sources`: sets the variables it writes out as their
/// values, where the `ccss.json` at `config` asks for that ([`config::Inline`]), and says whether
/// there are any.
fn inline_variables(config: Option<&Path>, sources: &[(PathBuf, String)], refs: &References) -> Result<bool, String> {
    let Some(config) = config else { return Ok(false) };
    let name = config.display().to_string();
    let text = fs::read_to_string(config).map_err(|e| diag::whole(&name, &e.to_string()))?;
    if config::Inline::from_json(&text).map_err(|e| diag::whole(&name, &e.message))? == config::Inline::Injected {
        inline::set(inline::plan(sources, refs));
    }
    Ok(inline::any())
}

/// [`inline_variables`] for `--batch`, from the project's `files`; nothing in dev.
fn inline_files(dev: bool, config: Option<&Path>, files: &[PathBuf], refs: &References) -> Result<(), Vec<String>> {
    if dev || config.is_none() {
        return Ok(());
    }
    inline_variables(config, &module_loader::read_sources(files)?, refs).map(|_| ()).map_err(|e| vec![e])
}

/// What a build says of its reference sheets ([`References`]), before its jobs' lines: each
/// warning once, as `WARN\t<ccss.json>\t<warning>`, said of no job.
fn reference_warnings(config: Option<&Path>, refs: &References) -> String {
    let Some(config) = config else { return String::new() };
    warn_lines(&config.display().to_string(), &refs.warnings)
}

/// The single-file mode's compile: its warnings printed (`warning: <warning>`), whatever comes of
/// it, then its result.
fn compile_and_warn(
    path: &str,
    out_dir: &Path,
    dev: bool,
    resolution: &Resolution,
    refs: &References,
    declared: &Declared,
) -> Result<(), Errors> {
    if !refs.errors.is_empty() {
        return Err(Errors(refs.errors.clone()));
    }
    let mut warnings = refs.warnings.clone();
    let result = compile_one(path, out_dir, dev, resolution, refs, declared, None, &mut warnings);
    for w in &warnings {
        eprintln!("warning: {w}");
    }
    result
}

/// Every `.ccss` file under `primary` and under each `--src-dir` after the first in `args`
/// (more source roots for the whole-tree build: a monorepo package, a library in
/// `node_modules`), each once.
fn walk_roots(primary: &Path, args: &[String]) -> Vec<PathBuf> {
    let mut files = walk_ccss(primary);
    for extra in flag_values(args, "--src-dir").iter().skip(1) {
        for f in walk_ccss(Path::new(extra)) {
            if !files.contains(&f) {
                files.push(f);
            }
        }
    }
    files
}

/// Every value of a repeatable `--flag <value>` argument, in order.
fn flag_values(args: &[String], flag: &str) -> Vec<String> {
    args.windows(2).filter(|w| w[0] == flag).map(|w| w[1].clone()).collect()
}

/// Value of a `--flag <value>` style argument, if present.
fn flag_value(args: &[String], flag: &str) -> Option<String> {
    args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1).cloned())
}

/// Print width for the formatter, from `--print-width <n>`. Falls back to the
/// formatter's default when the flag is absent or unparseable.
fn print_width(args: &[String]) -> usize {
    flag_value(args, "--print-width")
        .and_then(|v| v.parse().ok())
        .unwrap_or(format::DEFAULT_PRINT_WIDTH)
}

/// Recursively collect every `.ccss` file under `root` (used to build the global
/// registry). Returns an empty list when `root` is unreadable.
fn walk_ccss(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().map(|e| e == "ccss").unwrap_or(false) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// `--theme-sync`: load `ccss.json`, regenerate every `@<axis>[<variant>]` block
/// under `src_dir` from the project's `@inject` registry, and either write the
/// changed files (default) or report them and fail (`--check`, for CI).
///
/// The config is resolved from `--config` if given, else `ccss.json` in
/// `src_dir`, else `ccss.json` in the current directory.
fn run_theme_sync(
    src_dir: Option<&str>,
    config_path: Option<&str>,
    check: bool,
) -> Result<(), Errors> {
    let src_root = PathBuf::from(src_dir.unwrap_or("."));

    let config_file = match config_path {
        Some(p) => PathBuf::from(p),
        None => {
            let in_src = src_root.join("ccss.json");
            if in_src.exists() { in_src } else { PathBuf::from("ccss.json") }
        }
    };
    let config_src = fs::read_to_string(&config_file)
        .map_err(|e| format!("{}: {}", config_file.display(), e))?;
    let config = ProjectConfig::from_json(&config_src).map_err(|e| e.to_string())?.theme_axes;

    let paths = walk_ccss(&src_root);
    let mut files = Vec::with_capacity(paths.len());
    for p in paths {
        match fs::read_to_string(&p) {
            Ok(s) => files.push((p, s)),
            // Deleted since the walk listed it: the rest still sync.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(diag::whole(&p.display().to_string(), &e.to_string()).into()),
        }
    }

    let theme_sync::Synced { changed, said } =
        theme_sync::sync_sources(&files, &config).map_err(Errors)?;

    if check {
        if changed.is_empty() {
            return Ok(());
        }
        let list = changed
            .iter()
            .map(|(p, _)| format!("  {}", p.display()))
            .collect::<Vec<_>>()
            .join("\n");
        return Err(format!(
            "theme sync: {} file(s) out of date (run `ccss --theme-sync`):\n{}",
            changed.len(),
            list
        )
        .into());
    }

    for (path, new_src) in &changed {
        write_atomic(path, new_src).map_err(|e| format!("{}: {}", path.display(), e))?;
        println!("synced {}", path.display());
    }
    for line in said {
        println!("{line}");
    }
    if changed.is_empty() {
        println!("theme sync: already up to date");
    }
    Ok(())
}

/// Compute a relative `./`-prefixed import specifier from `from_file` to
/// `to_file`, both treated as filesystem paths. Used in global mode to emit the
/// side-effect TS import that pulls in a composed file's CSS.
fn relative_specifier(from_file: &Path, to_file: &Path) -> String {
    let from_dir = from_file.parent().unwrap_or(Path::new("."));
    let from_dir = paths::canonicalize(from_dir).unwrap_or_else(|_| from_dir.to_path_buf());
    let target = paths::canonicalize(to_file).unwrap_or_else(|_| to_file.to_path_buf());

    let base: Vec<Component> = from_dir.components().collect();
    let tgt: Vec<Component> = target.components().collect();
    let mut i = 0;
    while i < base.len() && i < tgt.len() && base[i] == tgt[i] {
        i += 1;
    }
    let mut rel = PathBuf::new();
    for _ in i..base.len() {
        rel.push("..");
    }
    for c in &tgt[i..] {
        rel.push(c.as_os_str());
    }
    let s = rel.to_string_lossy().replace('\\', "/");
    if s.starts_with('.') { s } else { format!("./{s}") }
}

/// Compile a single `.ccss` file to its three artifacts in `out_dir`.
///
/// This is the unit of work shared by single-file mode and [`run_batch`]: given
/// an input path, an output directory, and the dev/prod toggle, it runs the full
/// parse → lower → (atomize | monoclass) → emit pipeline and writes:
///   - `<stem>.ts`            generated TypeScript module
///   - `<stem>.d.ts`          ambient declarations (consumed for `.ccss.d.ts`)
///   - `<stem>.utilities.css` atomic+minified (prod) or monoclass (dev) CSS
///
/// In dev mode CSS values are emitted as stable monoclasses (no atomization, no
/// Lightning CSS pass) so value edits never change the `.ts`/`.d.ts`. In prod
/// mode declarations are atomized into hashed utility classes and the CSS is
/// minified through Lightning CSS.
///
/// Returns `Err` with its errors, each a diagnostic ([`diag`]), on any parse, lowering,
/// import-resolution, CSS-compilation, or I/O failure. The output directory is created if it
/// does not exist. Its warnings, each a diagnostic, go on `warnings`, whatever comes of it.
#[allow(clippy::too_many_arguments)]
fn compile_one(
    path: &str,
    out_dir: &Path,
    dev: bool,
    resolution: &Resolution,
    refs: &References,
    declared: &Declared,
    whole: Option<&mut Vec<Collected>>,
    warnings: &mut Vec<String>,
) -> Result<(), Errors> {
    let src = fs::read_to_string(path).map_err(|e| diag::whole(path, &e.to_string()))?;

    let mut doc = CCSSDocument::parse(&src).map_err(|e| diag::parse_error(path, &e))?;
    warnings.extend(
        doc.warnings
            .iter()
            .map(|(span, m)| diag::at_offset(path, &src, span.start, m)),
    );
    // Snapshot the user-written import paths before `doc` is consumed by lower();
    // they're emitted verbatim into the generated TS so Vite's resolveId hook can
    // re-resolve them relative to the .ccss source.
    let source_imports: Vec<String> = doc.imports.iter().map(|i| i.path.to_string()).collect();
    // Extract pass-through blocks before lower() consumes the document. These are
    // emitted verbatim to the CSS output without TS output.
    let keyframes = std::mem::take(&mut doc.keyframes);
    let media = std::mem::take(&mut doc.media);
    let tokens = std::mem::take(&mut doc.tokens);
    let constants = std::mem::take(&mut doc.constants);
    let themes = std::mem::take(&mut doc.themes);
    let css_rules = std::mem::take(&mut doc.css_rules);
    let app_layer = std::mem::take(&mut doc.app_layer);
    // A scoped file's imports, loaded before it's lowered: a class of theirs can't share its name
    // with an outside class the file composes. Its own errors are said before theirs. With no
    // imports, the file system isn't touched, for tests and fixtures that don't need it.
    let imported = match resolution {
        Resolution::Scoped { alone } if !source_imports.is_empty() => module_loader::load(Path::new(path), refs, dev, !alone),
        _ => Ok(module_loader::ResolvedImports::default()),
    };
    let known = |name: &str| match (resolution, &imported) {
        (Resolution::Global { known, .. }, _) => known.contains(name),
        (Resolution::Scoped { .. }, Ok(imports)) => imports.registry.declares(name),
        (Resolution::Scoped { .. }, Err(_)) => false,
    };
    let elsewhere = |name: &str| match (resolution, &imported) {
        (Resolution::Global { .. }, _) => known(name).then(|| "another of its files".to_string()),
        (Resolution::Scoped { .. }, Ok(imports)) => imports.registry.place_of(name),
        (Resolution::Scoped { .. }, Err(_)) => None,
    };
    let (resolved, outside) = lower::lower_composing(doc, &known, refs, &elsewhere)
        .map_err(|errs| Errors(diag::lowering(path, &src, &errs)))?;

    // Resolve `@compose` tokens against either this file's `@import` graph
    // (scoped) or the project-wide global registry. Both yield:
    //   * `imports`         — the registry consulted by atomize / dev resolution;
    //   * `ts_import_paths`  — verbatim side-effect TS import specifiers (so the
    //                          composed classes' CSS loads in the bundle).
    let (imports, ts_import_paths): (Cow<module_loader::ResolvedImports>, Vec<String>) =
        match resolution {
            Resolution::Scoped { .. } => {
                let ri = imported.map_err(|e| Errors(e.diagnostics()))?;
                (Cow::Owned(ri), source_imports)
            }
            Resolution::Global { imports, origins, .. } => {
                let specifiers =
                    origins.iter().map(|o| relative_specifier(Path::new(path), o)).collect();
                (Cow::Borrowed(*imports), specifiers)
            }
        };
    let reach = match resolution {
        Resolution::Global { .. } => Reach::Project,
        Resolution::Scoped { alone: true } => Reach::Alone,
        Resolution::Scoped { alone: false } => Reach::Imports,
    };

    emit_resolved(
        path,
        Some(&src),
        out_dir,
        dev,
        &resolved.components,
        &outside,
        &keyframes,
        &media,
        &tokens,
        &constants,
        &themes,
        &css_rules,
        &app_layer,
        &imports,
        &ts_import_paths,
        reach,
        declared,
        whole,
        warnings,
    )
    .map(|_changed| ())
}

/// Emit a single file's artifacts from its already-lowered components plus its
/// pass-through blocks and resolution context. [`compile_one`] (which lowers per file) and the
/// whole-program `--build` and `--daemon` paths (which slice the merged document) all emit through
/// it, so their output is the same. `outside` are the outside classes the components compose
/// ([`ccss_compiler::outside`]): their rules are written with the file's, and they've no export.
/// `src` is the file's source, which its components' spans index: where an error
/// in one is said (without it, an error names the file alone). Its warnings go on `warnings`.
#[allow(clippy::too_many_arguments)]
fn emit_resolved(
    path: &str,
    src: Option<&str>,
    out_dir: &Path,
    dev: bool,
    components: &[lower::ResolvedComponent<'_>],
    outside: &[lower::ResolvedComponent<'_>],
    keyframes: &[ast::KeyframesBlock<'_>],
    media: &[ast::MediaBlock<'_>],
    tokens: &[ast::TokensBlock<'_>],
    constants: &[ast::ConstantsBlock<'_>],
    themes: &[ast::ThemeBlock<'_>],
    css_rules: &[ast::CssRule<'_>],
    app_layer: &[std::borrow::Cow<'_, str>],
    imports: &module_loader::ResolvedImports,
    ts_import_paths: &[String],
    reach: Reach,
    declared: &Declared,
    whole: Option<&mut Vec<Collected>>,
    warnings: &mut Vec<String>,
) -> Result<bool, Errors> {
    let place = |(span, message): (ast::Span, String)| match src {
        Some(src) => diag::at_offset(path, src, span.start, &message),
        None => diag::whole(path, &message),
    };
    // Gate every `@compose` token: it must name a local component or one in the
    // registry (an `@import`ed file in scoped mode, any project file in global
    // mode), and the local compose graph must be acyclic. Then a component's one
    // state order: two blocks ranking a pair of states both ways, each where it
    // decides a value, is an error (see `guards`). Then each `var()` must name a custom
    // property the project declares, in a `.ccss` file or a reference sheet. All are errors in dev
    // and prod, and the language server runs the same checks (`atomize::validate_file`,
    // `Declared::check`).
    let mut errors = Vec::new();
    match atomize::validate_file(components, outside, Some(&imports.registry), reach) {
        Ok(checked) => warnings.extend(checked.into_iter().map(place)),
        Err(errs) => errors.extend(errs.into_iter().map(place)),
    }
    if let Some(src) = src {
        errors.extend(declared.check(src).into_iter().map(place));
    }
    if !errors.is_empty() {
        return Err(Errors(errors));
    }

    let io = |e: std::io::Error| diag::whole(path, &e.to_string());
    fs::create_dir_all(out_dir).map_err(io)?;

    // The variables a production build writes out as their values have no definition.
    let (kept_tokens, kept_constants, kept_themes): (Vec<_>, Vec<_>, Vec<_>);
    let (tokens, constants, themes) = if inline::any() {
        let kept = |p: &[_]| inline::kept(p);
        kept_tokens = tokens.iter().map(|b| ast::TokensBlock { properties: kept(&b.properties) }).collect();
        kept_constants = constants.iter().map(|b| ast::ConstantsBlock { properties: kept(&b.properties), ..b.clone() }).collect();
        kept_themes = themes.iter().map(|b| ast::ThemeBlock { properties: kept(&b.properties), ..b.clone() }).collect();
        (&kept_tokens[..], &kept_constants[..], &kept_themes[..])
    } else {
        (tokens, constants, themes)
    };

    // Production leaves out an `@property` rule that registers nothing a browser reads, before any
    // rule is given its layer ([`ast::CssRule::registers_nothing`]). Dev writes it.
    let kept: Vec<ast::CssRule<'_>>;
    let css_rules = if dev || !css_rules.iter().any(ast::CssRule::registers_nothing) {
        css_rules
    } else {
        kept = css_rules.iter().filter(|r| !r.registers_nothing()).cloned().collect();
        &kept
    };

    // A scoped project's files are written with class names of their own.
    let names = matches!(reach, Reach::Imports)
        .then(|| scoped::Names::new(Path::new(path), components, &imports.registry));
    let named = names.as_ref().map(|names| {
        (
            components.iter().map(|c| names.component(c)).collect::<Vec<_>>(),
            outside.iter().map(|c| names.component(c)).collect::<Vec<_>>(),
            css_rules.iter().map(|r| names.css_rule(r)).collect::<Vec<_>>(),
            media.iter().map(|m| names.media(m)).collect::<Vec<_>>(),
            app_layer.iter().map(|css| names.css(css)).collect::<Vec<_>>(),
        )
    });
    let (components, outside, css_rules, media, app_layer) = match &named {
        Some((c, o, r, m, a)) => (&c[..], &o[..], &r[..], &m[..], &a[..]),
        None => (components, outside, css_rules, media, app_layer),
    };

    let file_stem = Path::new(path)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();

    // What the file's CSS is written from.
    let written: Cow<[lower::ResolvedComponent]> = match outside.is_empty() {
        true => Cow::Borrowed(components),
        false => Cow::Owned([components, outside].concat()),
    };

    // Selective emit: only (re)write an artifact when its content actually changed,
    // and report whether anything user-visible (ts/css/dts) did. This lets the
    // whole-program build re-resolve everything but leave unchanged files — and the
    // consumer's HMR — untouched.
    let mut changed = false;
    if dev {
        // Dev mode: no atomization, no minification. Class names come from component/variant
        // names, so value edits never change the TS.
        let mut css = emit::emit_dev_css_with_imports(
            &written, css_rules, keyframes, media, tokens, constants, themes, Some(&imports.registry),
        );
        css.push_str(&ccss_compiler::layers::app_layer_css(app_layer));
        changed |= write_if_changed(&out_dir.join(format!("{file_stem}.utilities.css")), &css)
            .map_err(io)?;

        let ts = tsgen::emit_dev_file_ts_with_imports(
            components,
            ts_import_paths,
            &imports.dev_registry,
        );
        changed |= write_if_changed(&out_dir.join(format!("{file_stem}.ts")), &ts)
            .map_err(io)?;

        let dts = tsgen::emit_dev_file_dts(components);
        changed |= write_if_changed(&out_dir.join(format!("{file_stem}.d.ts")), &dts)
            .map_err(io)?;
    } else {
        // Prod mode: atomic (utility-class) CSS, minified, with hashed class names.
        // Pass the import registry so cross-file `@compose` tokens expand to the
        // imported component's atomic class list.
        let mut atomized = atomize::atomize_with_imports(&written, Some(&imports.registry));
        atomized.keep_components(components.len());
        let names = tsgen::list_names(components, &imports.dev_registry);
        if let Some(whole) = whole {
            // A whole-tree build: the plan, the names and the sheet wait for every file (see
            // `finish_whole`). The declarations don't depend on them.
            let file_dts = tsgen::emit_file_dts(&atomized.components);
            changed |= write_if_changed(&out_dir.join(format!("{file_stem}.d.ts")), &file_dts)
                .map_err(io)?;
            let mut css = tsgen::file_css(&atomized, css_rules, keyframes, media, tokens, constants, themes);
            css.head.push_str(&ccss_compiler::layers::app_layer_css(app_layer));
            whole.push(Collected {
                prepared: ccss_compiler::prod::Prepared {
                    path: path.to_string(),
                    registry: ccss_compiler::prod::needed(&atomized, &imports.registry.atoms),
                    kept: tsgen::kept_rules(&atomized, css_rules, media),
                    doc: atomized,
                    names,
                    css,
                },
                out_dir: out_dir.to_path_buf(),
                stem: file_stem,
                ts_imports: ts_import_paths.to_vec(),
                changed,
            });
            return Ok(changed);
        }
        // Its top-level rules, and those in its app's layer.
        let top_level: Vec<String> = css_rules
            .iter()
            .map(|r| r.selector.to_string())
            .chain(media.iter().flat_map(|m| ccss_compiler::layers::split_rules(&m.body).into_iter().map(|(s, _)| s)))
            .chain(app_layer.iter().flat_map(|b| ccss_compiler::layers::split_rules(b).into_iter().map(|(s, _)| s)))
            .collect();
        atomize::anchor_referenced(&mut atomized, &names, &top_level);
        // One chain per property: the resolver chooses, layers order the rest.
        let kept = tsgen::kept_rules(&atomized, css_rules, media);
        let kept = ccss_compiler::kept::Kept::new(&kept, &names, false);
        let plan = ccss_compiler::chains::plan(&atomized, Some(&imports.registry.atoms), &kept, &[])
            .map_err(|e| diag::whole(path, &e))?;
        ccss_compiler::chains::apply(&mut atomized, plan);

        let mut raw_utilities =
            tsgen::emit_utilities_css(&atomized, css_rules, keyframes, media, tokens, constants, themes);
        raw_utilities.push_str(&ccss_compiler::layers::app_layer_css(app_layer));
        let compiled_utilities = compile::compile_css(
            &raw_utilities,
            compile::CompileOptions { minify: true, targets: None },
        )
        .map_err(|e| diag::whole(path, &format!("CSS compile error: {e}")))?;
        changed |= write_if_changed(
            &out_dir.join(format!("{file_stem}.utilities.css")),
            &compiled_utilities.css,
        )
        .map_err(io)?;

        // Combined TS module — all components in one file, keyed by the .ccss file stem.
        let combined_ts = tsgen::emit_file_ts_with_imports(&atomized.components, ts_import_paths);
        changed |= write_if_changed(&out_dir.join(format!("{file_stem}.ts")), &combined_ts)
            .map_err(io)?;

        let file_dts = tsgen::emit_file_dts(&atomized.components);
        changed |= write_if_changed(&out_dir.join(format!("{file_stem}.d.ts")), &file_dts)
            .map_err(io)?;
    }

    Ok(changed)
}

/// One file of a whole-tree production build, waiting for the rest (see [`finish_whole`]).
struct Collected {
    prepared: ccss_compiler::prod::Prepared,
    out_dir: PathBuf,
    stem: String,
    ts_imports: Vec<String>,
    /// Whether its declarations changed.
    changed: bool,
}

/// How a whole-tree production build names and places its output.
struct WholeOptions {
    /// Starts every class name (`--prefix`, which wins over `ccss.json`'s `prefix`; by default
    /// one hashed from the package's name, see `prod::default_prefix`). Empty for none.
    prefix: Option<String>,
    /// The whole command line, for the source roots after the first `--src-dir`.
    args: Vec<String>,
    /// Where the shared sheets go (`--sheet-out`; default, the folder holding every job's).
    sheet_out: Option<PathBuf>,
}

impl WholeOptions {
    fn from_args(args: &[String]) -> Result<Self, String> {
        let prefix = flag_value(args, "--prefix");
        if let Some(p) = &prefix {
            ccss_compiler::prod::check_prefix(p).map_err(|e| format!("--prefix {e}"))?;
        }
        Ok(WholeOptions {
            prefix,
            args: args.to_vec(),
            sheet_out: flag_value(args, "--sheet-out").map(PathBuf::from),
        })
    }
}

/// `UNMET\t<export>\t<export>`, a line for each pair of classes the app puts together, the first to win,
/// that no order of the rules can keep: the second composes it, or is put over it elsewhere.
fn unmet_lines(uses: &module_loader::UsesKept) -> Vec<String> {
    let line = |(a, b): &(String, String)| job_line("UNMET", &tsgen::export_name(a), &[tsgen::export_name(b)]) + "\n";
    uses.unmet.iter().map(line).collect()
}

/// `UNORDERED\t<export>\t<export>\t<property>\t<class list>`, a line for each pair of classes a `MET`
/// list has, the later first, that no `USE` line orders and that set the property alike.
fn unordered_lines(uses: &module_loader::UsesKept) -> String {
    let line = |u: &ccss_compiler::uses::Unordered| {
        let rest = [tsgen::export_name(&u.earlier), u.prop.clone(), u.list.clone()];
        job_line("UNORDERED", &tsgen::export_name(&u.later), &rest) + "\n"
    };
    uses.unordered.iter().map(line).collect()
}

/// The message for a job whose input can't be read: `<path>: <error>`, one line.
fn missing(input_path: &str, e: &std::io::Error) -> String {
    diag::whole(input_path, &e.to_string())
}

/// `out`'s result lines in the order of their jobs (a production build reports a job that
/// failed before the others); a line naming no job (a malformed one) stays first.
fn in_job_order(jobs: &[(String, String)], out: &str) -> String {
    let place: HashMap<&str, usize> = jobs.iter().enumerate().map(|(i, (input, _))| (input.as_str(), i + 1)).collect();
    let mut lines: Vec<&str> = out.lines().collect();
    lines.sort_by_key(|l| l.split('\t').nth(1).and_then(|input| place.get(input)).copied().unwrap_or(0));
    lines.iter().map(|l| format!("{l}\n")).collect()
}

/// The folder holding every one of `dirs`.
fn common_dir(dirs: &[&Path]) -> PathBuf {
    let abs: Vec<PathBuf> = dirs
        .iter()
        .map(|d| std::path::absolute(d).unwrap_or_else(|_| d.to_path_buf()))
        .collect();
    let Some(first) = abs.first() else { return PathBuf::from(".") };
    let mut common: Vec<Component> = first.components().collect();
    for d in &abs[1..] {
        let n = common.iter().zip(d.components()).take_while(|(a, b)| *a == b).count();
        common.truncate(n);
    }
    common.iter().collect()
}

/// Finish a whole-tree production build: one chain plan over every file,
/// short names, and the sheet's parts (see `ccss_compiler::prod`). Per file, its `.ts`, its own
/// rules (`<stem>.utilities.css`) and `<stem>.sheets.json` (the shared sheets it needs first,
/// absolute paths, in order); in the sheet folder, the shared sheets and `ccss.css`, every part
/// once. Returns each job's line, `OK`, `SKIP` or `ERR`, after a `LEFT\t<job>\t<count>\t<bytes>` line
/// where composing left declarations out of its class lists ([`ccss_compiler::atomize::LeftOut`]).
/// `over` are the classes the app puts together ([`ccss_compiler::uses`]).
fn finish_whole(collected: Vec<Collected>, opts: &WholeOptions, over: Vec<(String, String)>) -> Vec<String> {
    if collected.is_empty() {
        return Vec::new();
    }
    let sheet_out = opts
        .sheet_out
        .clone()
        .unwrap_or_else(|| common_dir(&collected.iter().map(|c| c.out_dir.as_path()).collect::<Vec<_>>()));
    let inputs: Vec<String> = collected.iter().map(|c| c.prepared.path.clone()).collect();
    let fail = |e: String| {
        inputs
            .iter()
            .map(|i| job_line("ERR", i, std::slice::from_ref(&e)))
            .collect::<Vec<_>>()
    };
    let mut rest = Vec::new();
    let mut prepared = Vec::new();
    for c in collected {
        rest.push((c.out_dir, c.stem, c.ts_imports, c.changed, c.prepared.doc.left_out));
        prepared.push(c.prepared);
    }
    // The tree's root: the first --src-dir, else the folder holding every input.
    let root = flag_value(&opts.args, "--src-dir").map(PathBuf::from).unwrap_or_else(|| {
        common_dir(&inputs.iter().map(|i| Path::new(i).parent().unwrap_or(Path::new("."))).collect::<Vec<_>>())
    });
    // The prefix: the flag's, else the `ccss.json` that governs the tree's, else the default.
    let default = || ccss_compiler::prod::default_prefix(&ccss_compiler::prod::package_name(&root));
    let prefix = match &opts.prefix {
        Some(p) => p.clone(),
        None => match references::nearest_config(&root).map(|config| {
            fs::read_to_string(&config)
                .map_err(|e| e.to_string())
                .and_then(|text| ccss_compiler::config::prefix_from_json(&text).map_err(|e| e.to_string()))
                .map_err(|e| format!("{}: {e}", config.display()))
        }) {
            Some(Ok(Some(p))) => p,
            Some(Err(e)) => return fail(e),
            Some(Ok(None)) | None => default(),
        },
    };
    let top_layer = if prefix.is_empty() { default() } else { prefix.clone() };
    if let Some(Err(e)) = ccss_compiler::layers::app_layer().map(|app| ccss_compiler::layers::check_app_layer(app, Some(&top_layer))) {
        return fail(e);
    }
    let output = match ccss_compiler::prod::build(prepared, &ccss_compiler::prod::Options { prefix, top_layer, over }) {
        Ok(o) => o,
        Err(e) => return fail(e),
    };
    if let Err(e) = fs::create_dir_all(&sheet_out) {
        return fail(format!("{}: {e}", sheet_out.display()));
    }
    let sheet_abs = fs::canonicalize(&sheet_out).unwrap_or(sheet_out.clone());
    let names = (ccss_compiler::prod::NAMES.to_string(), serde_json::to_string_pretty(&output.names).unwrap_or_default());
    let whole = (ccss_compiler::prod::WHOLE.to_string(), output.whole.clone());
    for (name, css) in output.shared.iter().chain([&whole, &names]) {
        if let Err(e) = write_if_changed(&sheet_out.join(name), css) {
            return fail(format!("{}: {e}", sheet_out.join(name).display()));
        }
    }
    let mut lines = Vec::new();
    for ((file, (out_dir, stem, ts_imports, mut changed, left_out)), input) in output.files.into_iter().zip(rest).zip(&inputs) {
        let write = |name: String, content: &str| write_if_changed(&out_dir.join(name), content);
        let sheets: Vec<String> = file.sheets.iter().map(|s| sheet_abs.join(s).to_string_lossy().into_owned()).collect();
        let sheets_json = serde_json::to_string(&sheets).unwrap_or_default();
        let res = (|| -> std::io::Result<bool> {
            let mut c = false;
            c |= write(format!("{stem}.ts"), &tsgen::emit_file_ts_with_imports(&file.components, &ts_imports))?;
            c |= write(format!("{stem}.utilities.css"), &file.slice)?;
            c |= write(format!("{stem}.sheets.json"), &sheets_json)?;
            Ok(c)
        })();
        match res {
            Ok(c) => {
                if left_out.declarations > 0 {
                    lines.push(job_line("LEFT", input, &[left_out.declarations.to_string(), left_out.bytes.to_string()]));
                }
                changed |= c;
                lines.push(job_line(if changed { "OK" } else { "SKIP" }, input, &[]));
            }
            Err(e) => lines.push(job_line(
                "ERR",
                input,
                &[diag::whole(&out_dir.display().to_string(), &e.to_string())],
            )),
        }
    }
    lines
}

/// Write `content` to `path` only if it differs from what's already there (or the
/// file is absent). Returns `true` when a write happened. Avoids touching unchanged
/// artifacts so file watchers / HMR don't react to a no-op rewrite.
fn write_if_changed(path: &Path, content: &str) -> std::io::Result<bool> {
    if let Ok(existing) = fs::read_to_string(path)
        && existing == content
    {
        return Ok(false);
    }
    write_atomic(path, content)?;
    Ok(true)
}

/// Write `content` to `path` so that a reader (the plugin, Vite's watcher, an editor) sees the
/// file whole or as it was, never empty or part-written as an in-place write's truncation shows
/// it: into a temporary file in the same folder, then renamed over `path`. No fsync: the point
/// is what a reader sees, not a crash. A symlink is written through (its target is replaced, the
/// link kept), and a file that exists keeps its mode. The temporary name is dot-prefixed and ends
/// `.tmp`, so no watcher of `.ccss` or `.css` files takes it for a source; it's removed on failure.
fn write_atomic(path: &Path, content: impl AsRef<[u8]>) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let target = match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => match fs::canonicalize(path) {
            Ok(t) => t,
            // a dangling link: written through, as an in-place write does, creating its target
            Err(_) => return fs::write(path, content),
        },
        _ => path.to_path_buf(),
    };
    let name = target.file_name().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "a path without a file name",
        )
    })?;
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let tmp = target.with_file_name(format!(
        ".{}.{}-{n}.tmp",
        name.to_string_lossy(),
        std::process::id()
    ));
    let mode = fs::metadata(&target).ok().map(|m| m.permissions());
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    let mut written = f.write_all(content.as_ref());
    if let (Ok(()), Some(m)) = (&written, mode) {
        written = f.set_permissions(m);
    }
    drop(f);
    let written = written.and_then(|()| fs::rename(&tmp, &target));
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

/// Compile a batch of files described on stdin, in a single process invocation: one spawn for a
/// whole `src/` tree, where the Vite plugin would otherwise pay one per file. Jobs are processed
/// in sequence.
///
/// Protocol, line-based:
///   - **stdin** — one job per line, `<input_path>\t<out_dir>`. Blank lines are
///     ignored. A line that is not exactly two tab-separated non-empty fields is
///     reported as an `ERR` result rather than aborting the batch.
///   - **stdout** — one result per job, in input order:
///       - `OK\t<input_path>`
///       - `ERR\t<input_path>\t<error>…`: each error a field, a diagnostic in [`diag`]'s
///         form on one line ([`job_line`]); none where the whole project failed, whose errors are
///         on a `FAILED\t<error>…` line before the jobs' ([`failed_lines`])
///       - before a job's result, whatever it is, `WARN\t<input_path>\t<warning>`, one a
///         warning ([`warn_lines`])
///       - in a whole-tree production build, before a job's `OK` or `SKIP`, `LEFT` where composing
///         left declarations out ([`finish_whole`])
///   - **exit code** — `0` even when files fail, so the caller can apply its own
///     per-file policy (warn in dev, fail the build in prod); non-zero only where
///     the batch itself can't run, such as an unreadable stdin.
///
/// `dev` (from a `--dev` flag) applies uniformly to every job, matching the
/// plugin, which always compiles a whole tree in a single mode. `global` selects
/// project-wide resolution; `src_dir` is the root scanned to build the global
/// registry (defaults to the directory of each job's input when absent).
fn run_batch(
    dev: bool,
    global: bool,
    src_dir: Option<&str>,
    manifest_out: Option<&str>,
    whole_opts: &WholeOptions,
) -> Result<(), Errors> {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).map_err(|e| e.to_string())?;

    // Parse jobs first so the global registry can be built from the whole set.
    let mut jobs: Vec<(String, String)> = Vec::new();
    let mut out = String::new();
    for line in input.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let mut parts = line.splitn(2, '\t');
        match (parts.next(), parts.next()) {
            (Some(input_path), Some(out_dir)) if !input_path.is_empty() && !out_dir.is_empty() => {
                jobs.push((input_path.to_string(), out_dir.to_string()));
            }
            _ => {
                let message = "malformed job line (expected `<input>\\t<out_dir>`)".to_string();
                out.push_str(&format!("{}\n", job_line("ERR", line, &[message])));
            }
        }
    }

    // A production batch is one whole-tree build: every file is prepared, then planned, named
    // and written together (see `finish_whole`).
    let mut collected: Vec<Collected> = Vec::new();
    if global {
        // Build one registry from every file under the source root (or the union
        // of job inputs when no `--src-dir` is given). A collision is a project-
        // wide failure: every job fails.
        let files: Vec<PathBuf> = match src_dir {
            Some(d) => walk_roots(Path::new(d), &whole_opts.args),
            None => jobs.iter().map(|(i, _)| PathBuf::from(i)).collect(),
        };
        let (config, refs) = references_of(match src_dir {
            Some(d) => Path::new(d),
            None => Path::new(jobs.first().map_or(".", |(input, _)| input.as_str())),
        });
        if !refs.errors.is_empty() {
            out.push_str(&failed_lines(&jobs, &refs.errors));
            print!("{out}");
            return Ok(());
        }
        out.push_str(&reference_warnings(config.as_deref(), &refs));
        let texts: Vec<String> = files.iter().filter_map(|f| fs::read_to_string(f).ok()).collect();
        let declared = Declared::of_sources(texts.iter().map(String::as_str), &refs);
        if let Err(e) = inline_files(dev, config.as_deref(), &files, &refs) {
            out.push_str(&failed_lines(&jobs, &e));
            print!("{out}");
            return Ok(());
        }
        match module_loader::load_global(&files, &refs) {
            Ok(resolved) => {
                // Emit the project-wide theme manifest once for the whole batch.
                if let Some(mdir) = manifest_out {
                    let src_root = src_dir
                        .map(PathBuf::from)
                        .unwrap_or_else(|| PathBuf::from("."));
                    if let Err(e) =
                        write_theme_manifest(Path::new(mdir), &resolved.theme_manifest, &src_root)
                    {
                        out.push_str(&failed_lines(&jobs, &[e]));
                        print!("{out}");
                        return Ok(());
                    }
                }
                for (input_path, out_dir) in &jobs {
                    let key = match paths::canonicalize(Path::new(input_path)) {
                        Ok(k) => k,
                        Err(e) => {
                            out.push_str(&format!(
                                "{}\n",
                                job_line("ERR", input_path, &[missing(input_path, &e)])
                            ));
                            continue;
                        }
                    };
                    let origins = resolved.file_origins.get(&key).map(Vec::as_slice).unwrap_or(&[]);
                    let res = Resolution::Global { imports: &resolved.imports, origins, known: &resolved.known_top_level };
                    let mut warnings = Vec::new();
                    let result = compile_one(
                        input_path,
                        Path::new(out_dir),
                        dev,
                        &res,
                        &refs,
                        &declared,
                        (!dev).then_some(&mut collected),
                        &mut warnings,
                    );
                    out.push_str(&warn_lines(input_path, &warnings));
                    match result {
                        Ok(()) if !dev => {}
                        Ok(()) => out.push_str(&format!("OK\t{input_path}\n")),
                        Err(Errors(errors)) => {
                            out.push_str(&format!("{}\n", job_line("ERR", input_path, &errors)))
                        }
                    }
                }
            }
            Err(errs) => out.push_str(&failed_lines(&jobs, &errs)),
        }
    } else {
        // Each file compiled alone, with the project's names: every `.ccss` file in the folder of
        // its `ccss.json`, or with none, every job's file (the plugin lists the whole tree), and
        // its references'.
        let first = jobs.first().map_or(".", |(input, _)| input.as_str());
        let (config, refs) = references_of(Path::new(first));
        if !refs.errors.is_empty() {
            out.push_str(&failed_lines(&jobs, &refs.errors));
            print!("{out}");
            return Ok(());
        }
        out.push_str(&reference_warnings(config.as_deref(), &refs));
        let declared = match &config {
            Some(config) => Declared::of_project(config.parent().unwrap_or(Path::new(".")), &refs),
            None => {
                let texts: Vec<String> =
                    jobs.iter().filter_map(|(input, _)| fs::read_to_string(input).ok()).collect();
                Declared::of_sources(texts.iter().map(String::as_str), &refs)
            }
        };
        let root = config.as_deref().and_then(Path::parent);
        let files = root.map(references::project_sheets).unwrap_or_default();
        if let Err(e) = inline_files(dev, config.as_deref(), &files, &refs) {
            out.push_str(&failed_lines(&jobs, &e));
            print!("{out}");
            return Ok(());
        }
        for (input_path, out_dir) in &jobs {
            let mut warnings = Vec::new();
            let result = compile_one(
                input_path,
                Path::new(out_dir),
                dev,
                &Resolution::Scoped { alone: false },
                &refs,
                &declared,
                (!dev).then_some(&mut collected),
                &mut warnings,
            );
            out.push_str(&warn_lines(input_path, &warnings));
            match result {
                Ok(()) if !dev => {}
                Ok(()) => out.push_str(&format!("OK\t{input_path}\n")),
                Err(Errors(errors)) => {
                    out.push_str(&format!("{}\n", job_line("ERR", input_path, &errors)))
                }
            }
        }
    }
    for line in finish_whole(collected, whole_opts, Vec::new()) {
        out.push_str(&line);
        out.push('\n');
    }

    print!("{}", in_job_order(&jobs, &out));
    Ok(())
}

/// `--build`: whole-program compile. Reads jobs from stdin (`<input>\t<out_dir>`,
/// the same input protocol as `--batch`), resolves the entire source tree ONCE via
/// [`module_loader::build_global`] (so cross-file contextual `@compose` and identity
/// resolution work), then emits each job's artifacts directly from the merged graph,
/// with no file parsed or lowered again.
///
/// Emission is content-addressed: a job is only (re)written when its output changed.
/// Per-job stdout lines: `OK\t<input>` (written), `SKIP\t<input>` (output identical,
/// nothing written — caller can ignore it), `ERR\t<input>\t<error>…` (each error a field); before
/// it, `WARN\t<input>\t<warning>`, one a warning. A failure of the whole project writes none.
///
/// `src_dir` is the root scanned to build the project (defaults to the union of job
/// inputs). A project-wide resolution failure (parse, duplicate, lowering) fails every job, its
/// errors said once ([`failed_lines`]).
///
/// `sync_themes` (`--sync-themes <ccss.json>`): theme sync before emitting, from the build's own
/// lowering (as `--theme-sync` would write them, without a second parse of the project). Each file
/// it rewrites is written and reported, `SYNCED\t<path>\t<its text as a JSON string>`, before the
/// job lines, and the project is built again from the synced sources. What the author should know
/// of it (a variable kept though no `@inject` mints it, say) is reported too,
/// `SYNCSAID\t<message>`. A sync that can't run (the config, routing, a write) is reported,
/// `SYNCERR\t<message>`, and the build goes on unsynced. A build that fails syncs nothing.
fn run_build(
    dev: bool,
    src_dir: Option<&str>,
    manifest_out: Option<&str>,
    sync_themes: Option<&str>,
    whole_opts: &WholeOptions,
) -> Result<(), Errors> {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).map_err(|e| e.to_string())?;

    let mut jobs: Vec<(String, String)> = Vec::new();
    let mut out = String::new();
    let mut uses = Uses::default();
    for line in input.lines() {
        if line.trim().is_empty() || uses.read(line) {
            continue;
        }
        let mut parts = line.splitn(2, '\t');
        match (parts.next(), parts.next()) {
            (Some(input_path), Some(out_dir)) if !input_path.is_empty() && !out_dir.is_empty() => {
                jobs.push((input_path.to_string(), out_dir.to_string()));
            }
            _ => {
                let message = "malformed job line (expected `<input>\\t<out_dir>`)".to_string();
                out.push_str(&format!("{}\n", job_line("ERR", line, &[message])));
            }
        }
    }

    // Resolve the whole tree (or the union of job inputs when no --src-dir given).
    let files: Vec<PathBuf> = match src_dir {
        Some(d) => walk_roots(Path::new(d), &whole_opts.args),
        None => jobs.iter().map(|(i, _)| PathBuf::from(i)).collect(),
    };

    // A project-wide read/parse/resolve failure aborts every job, as in --batch.
    let report_all =
        |out: &mut String, errs: Vec<String>| out.push_str(&failed_lines(&jobs, &errs));

    let sources = match module_loader::read_sources(&files) {
        Ok(s) => s,
        Err(errs) => {
            report_all(&mut out, errs);
            print!("{out}");
            return Ok(());
        }
    };
    // The reference sheets of the project's `ccss.json`: a sheet that can't be read fails every
    // job, as a source that can't be read does.
    let (config, refs) = references_of(match src_dir {
        Some(d) => Path::new(d),
        None => Path::new(jobs.first().map_or(".", |(input, _)| input.as_str())),
    });
    if !refs.errors.is_empty() {
        report_all(&mut out, refs.errors);
        print!("{out}");
        return Ok(());
    }
    out.push_str(&reference_warnings(config.as_deref(), &refs));
    // The sources after theme sync, when it rewrote any: the build is redone from them.
    let synced_sources: Vec<(PathBuf, String)>;
    // The sources the build is from, which its components' spans index.
    let mut built_from: &[(PathBuf, String)] = &sources;
    let mut build = match module_loader::build_used(&sources, &refs, &uses) {
        Ok(b) => b,
        Err(errs) => {
            report_all(&mut out, errs);
            print!("{out}");
            return Ok(());
        }
    };

    if let Some(config_path) = sync_themes {
        let written = sync_and_write(Path::new(config_path), &mut out, |config| {
            theme_sync::sync_from_build(&sources, &build, config)
        });
        if !written.is_empty() {
            let mut next = sources.clone();
            for (path, text) in written {
                if let Some(slot) = next.iter_mut().find(|(p, _)| *p == path) {
                    slot.1 = text;
                }
            }
            synced_sources = next;
            built_from = &synced_sources;
            build = match module_loader::build_used(&synced_sources, &refs, &uses) {
                Ok(b) => b,
                Err(errs) => {
                    report_all(&mut out, errs);
                    print!("{out}");
                    return Ok(());
                }
            };
        }
    }

    // The variables written out as their values are known from the themes as synced, and change what
    // the classes are made of: the build is redone with them.
    if !dev {
        let again = inline_variables(config.as_deref(), built_from, &refs)
            .map_err(|e| vec![e])
            .and_then(|any| any.then(|| module_loader::build_used(built_from, &refs, &uses)).transpose());
        match again {
            Ok(Some(b)) => build = b,
            Ok(None) => {}
            Err(errs) => {
                report_all(&mut out, errs);
                print!("{out}");
                return Ok(());
            }
        }
    }

    // Emit the project-wide theme manifest once for the whole build.
    if let Some(mdir) = manifest_out {
        let src_root = src_dir.map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
        if let Err(e) = write_theme_manifest(Path::new(mdir), &build.theme_manifest, &src_root) {
            report_all(&mut out, vec![e]);
            print!("{out}");
            return Ok(());
        }
    }

    out.push_str(&unmet_lines(&build.imports.uses).join(""));
    out.push_str(&unordered_lines(&build.imports.uses));

    // Contiguous component range per origin file — components are pushed to
    // `combined` in file order, so each file's components form one slice.
    let mut ranges: HashMap<PathBuf, (usize, usize)> = HashMap::new();
    for (i, f) in build.comp_file.iter().enumerate() {
        ranges.entry(f.clone()).and_modify(|r| r.1 = i + 1).or_insert((i, i + 1));
    }

    let empty_pt = module_loader::PassThrough::default();
    let source_of: HashMap<&Path, &str> = built_from
        .iter()
        .map(|(p, s)| (p.as_path(), s.as_str()))
        .collect();
    let declared = Declared::of_sources(built_from.iter().map(|(_, s)| s.as_str()), &refs);
    let mut collected: Vec<Collected> = Vec::new();
    for (input_path, out_dir) in &jobs {
        // A job naming a file that doesn't exist (deleted since the caller listed it,
        // or a path relative to another folder) has nothing to build: it answers ERR
        // and writes nothing, rather than empty outputs under OK.
        let key = match paths::canonicalize(Path::new(input_path)) {
            Ok(k) => k,
            Err(e) => {
                out.push_str(&format!(
                    "{}\n",
                    job_line("ERR", input_path, &[missing(input_path, &e)])
                ));
                continue;
            }
        };
        let components: &[lower::ResolvedComponent] = ranges
            .get(&key)
            .map(|&(s, e)| &build.combined[s..e])
            .unwrap_or(&[]);
        let outside = outside::composed_by(components, &build.combined[build.outside_from..]);
        let pt = build.passthrough.get(&key).unwrap_or(&empty_pt);
        let origins = build.file_origins.get(&key).map(Vec::as_slice).unwrap_or(&[]);
        let ts_import_paths: Vec<String> =
            origins.iter().map(|o| relative_specifier(Path::new(input_path), o)).collect();
        let mut warnings = build.warnings.get(&key).cloned().unwrap_or_default();
        warnings.extend(build.imports.uses.warnings.get(&key).into_iter().flatten().cloned());
        let result = emit_resolved(
            input_path,
            source_of.get(key.as_path()).copied(),
            Path::new(out_dir),
            dev,
            components,
            &outside,
            &pt.keyframes,
            &pt.media,
            &pt.tokens,
            &pt.constants,
            &pt.themes,
            &pt.css_rules,
            &pt.app_layer,
            &build.imports,
            &ts_import_paths,
            Reach::Project,
            &declared,
            (!dev).then_some(&mut collected),
            &mut warnings,
        );
        out.push_str(&warn_lines(input_path, &warnings));
        match result {
            // A production job's line comes from `finish_whole`.
            Ok(_) if !dev => {}
            // OK = artifacts (re)written; SKIP = output identical, nothing written,
            // so the plugin can ignore it (no diff / no module invalidation).
            Ok(true) => out.push_str(&format!("OK\t{input_path}\n")),
            Ok(false) => out.push_str(&format!("SKIP\t{input_path}\n")),
            Err(Errors(errors)) => {
                out.push_str(&format!("{}\n", job_line("ERR", input_path, &errors)))
            }
        }
    }
    for line in finish_whole(collected, whole_opts, build.imports.uses.over) {
        out.push_str(&line);
        out.push('\n');
    }

    print!("{}", in_job_order(&jobs, &out));
    Ok(())
}

/// `--daemon`: a long-lived incremental compiler for dev. Holds an
/// [`incremental::IncrementalProject`] in memory and re-parses/re-lowers only the
/// files whose source changed between requests; whole-program *resolution* still
/// runs each request, over the cached lowering. Its jobs and their `OK`/`SKIP`/`ERR` lines
/// are `--build`'s.
///
/// Protocol (line-based on stdin/stdout):
///   - request: one or more job lines `<input_path>\t<out_dir>`, then a lone `END`
///     line. The job set is the whole current file set (the caller walks the tree);
///     files previously seen but absent from the jobs are dropped. `QUIT`/EOF exits.
///     A `SYNC\t<ccss.json>` line among them syncs themes in that request's build.
///   - response: per job, `OK\t<input_path>` (artifacts written), `SKIP\t<input_path>`
///     (output identical, nothing written) or `ERR\t<input_path>\t<error>…` (each error a
///     field; none where the whole project failed, whose errors are on one `FAILED\t<error>…` line
///     before the jobs'), each after the job's `WARN` lines, as `--build` writes them; then a
///     terminating `DONE`. A sync adds `SYNCED`/`SYNCSAID`/`SYNCERR` lines before the jobs', as
///     `--build --sync-themes` does.
fn run_daemon(
    src_dir: Option<&str>,
    manifest_out: Option<&str>,
    dev: bool,
) -> Result<(), Errors> {
    use std::io::{BufRead, Write};

    let src_root = PathBuf::from(src_dir.ok_or("--daemon requires --src-dir")?);
    let mut project = incremental::IncrementalProject::new();
    let mut refs = DaemonReferences::default();

    let stdin = std::io::stdin();
    let mut reader = stdin.lock();
    let mut line = String::new();
    let mut asked = Request::default();
    loop {
        line.clear();
        if reader.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            break; // EOF — caller closed the pipe.
        }
        let req = line.trim_end();
        if req == "QUIT" {
            break;
        }
        if req == "END" {
            let mut out = String::new();
            let request = std::mem::take(&mut asked);
            // Each request is a build of its own: a path is resolved again at the next.
            let lines = paths::within_build(|| {
                daemon_build(&mut project, &mut refs, &request, dev, &src_root, manifest_out)
            });
            for l in lines {
                out.push_str(&l);
                out.push('\n');
            }
            out.push_str("DONE\n");
            let stdout = std::io::stdout();
            let mut lock = stdout.lock();
            lock.write_all(out.as_bytes()).map_err(|e| e.to_string())?;
            lock.flush().map_err(|e| e.to_string())?;
            continue;
        }
        if req.is_empty() {
            continue;
        }
        if let Some(config) = req.strip_prefix("SYNC\t") {
            asked.sync_themes = Some(config.to_string());
            continue;
        }
        if asked.uses.read(req) {
            continue;
        }
        // A job line: `<input_path>\t<out_dir>`.
        if let Some((input, out_dir)) = req.split_once('\t')
            && !input.is_empty()
            && !out_dir.is_empty()
        {
            asked.jobs.push((input.to_string(), out_dir.to_string()));
        }
    }
    Ok(())
}

/// What one request asks the daemon to build.
#[derive(Default)]
struct Request {
    jobs: Vec<(String, String)>,
    /// Its `USE` and `MET` lines: how the app puts its classes together.
    uses: Uses,
    /// Its `SYNC\t<ccss.json>` line: theme sync in its build, as `--build --sync-themes`.
    sync_themes: Option<String>,
}

/// One daemon request: stage the job files (re-reading each, incremental by content
/// hash), drop files no longer in the job set, run an incremental build, and emit
/// each job to its out dir. Returns per-job `OK`/`SKIP`/`ERR` lines ([`job_line`]); for a failure
/// of the whole project, [`failed_lines`].
/// Output is content-addressed via `emit_resolved`, so unchanged files `SKIP`.
/// With `sync_themes` (a `ccss.json`), theme sync runs from the build's lowering, as in
/// `--build --sync-themes`: the files it writes are staged and built again, and reported first.
fn daemon_build(
    project: &mut incremental::IncrementalProject,
    refs: &mut DaemonReferences,
    Request { jobs, uses, sync_themes }: &Request,
    dev: bool,
    src_root: &Path,
    manifest_out: Option<&str>,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let every_job = |errors: &[String]| {
        failed_lines(jobs, errors).lines().map(String::from).collect::<Vec<_>>()
    };
    // The reference sheets, read again only when one of their files has changed; a warning is
    // said once a reading. A sheet that can't be read fails every job at every request.
    refs.refresh(src_root);
    if !refs.refs.errors.is_empty() {
        return every_job(&refs.refs.errors);
    }
    if !refs.said {
        let config = refs.config.as_deref();
        out.extend(reference_warnings(config, &refs.refs).lines().map(String::from));
        refs.said = true;
    }

    // Stage the current sources; the job set is the whole current file set.
    let current: std::collections::HashSet<PathBuf> =
        jobs.iter().map(|(f, _)| PathBuf::from(f)).collect();
    // A job whose file is gone (deleted since the caller listed it) answers ERR for
    // itself and leaves the project; the other jobs still build.
    let mut gone: HashMap<&str, String> = HashMap::new();
    let mut errors: Vec<String> = Vec::new();
    for (f, _) in jobs {
        let path = PathBuf::from(f);
        match fs::read_to_string(&path) {
            Ok(src) => {
                if let Err(errs) = project.set_file(path, src) {
                    errors.extend(errs);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                gone.insert(f.as_str(), missing(f, &e));
            }
            Err(e) => errors.push(diag::whole(f, &e.to_string())),
        }
    }
    let current: std::collections::HashSet<PathBuf> =
        current.into_iter().filter(|p| !gone.contains_key(p.to_string_lossy().as_ref())).collect();
    // Drop files that are no longer in the project.
    for stale in project.cached_paths() {
        if !current.contains(&stale) {
            project.remove_file(&stale);
        }
    }
    if !errors.is_empty() {
        return every_job(&errors);
    }

    let references = |_: &Path| Some(&refs.refs);
    let mut build = match project.build_used(&references, uses) {
        Ok(b) => b,
        Err(errs) => return every_job(&errs),
    };
    if let Some(config_path) = sync_themes {
        let mut lines = String::new();
        let written = sync_and_write(Path::new(config_path), &mut lines, |config| {
            project.sync_themes(&build, config)
        });
        out.extend(lines.lines().map(String::from));
        if !written.is_empty() {
            for (path, text) in written {
                if let Err(errs) = project.set_file(path, text) {
                    errors.extend(errs);
                }
            }
            if !errors.is_empty() {
                out.extend(every_job(&errors));
                return out;
            }
            build = match project.build_used(&references, uses) {
                Ok(b) => b,
                Err(errs) => {
                    out.extend(every_job(&errs));
                    return out;
                }
            };
        }
    }

    out.extend(unmet_lines(&build.imports.uses).iter().map(|l| l.trim_end().to_string()));
    out.extend(unordered_lines(&build.imports.uses).lines().map(String::from));

    // Project-wide theme manifest (themes.json + themes.d.ts), as in --build.
    if let Some(mdir) = manifest_out
        && let Err(e) = write_theme_manifest(Path::new(mdir), &build.theme_manifest, src_root)
    {
        out.extend(every_job(&[e]));
        return out;
    }
    let mut names = project.declared_vars();
    names.extend(refs.refs.names.iter().cloned());
    let declared = Declared::new(names);

    // Contiguous component range per origin file (components are in file order).
    let mut ranges: HashMap<PathBuf, (usize, usize)> = HashMap::new();
    for (i, f) in build.comp_file.iter().enumerate() {
        ranges.entry(f.clone()).and_modify(|r| r.1 = i + 1).or_insert((i, i + 1));
    }

    for (input, out_dir) in jobs {
        if let Some(msg) = gone.get(input.as_str()) {
            out.push(job_line("ERR", input, std::slice::from_ref(msg)));
            continue;
        }
        let f = PathBuf::from(input);
        let components: &[lower::ResolvedComponent] =
            ranges.get(&f).map(|&(s, e)| &build.combined()[s..e]).unwrap_or(&[]);
        let outside = outside::composed_by(components, build.outside());
        let (keyframes, media, tokens, constants, themes, css_rules, app_layer): (&[_], &[_], &[_], &[_], &[_], &[_], &[_]) =
            match project.passthrough(&f) {
                Some(pt) => (&pt.keyframes, &pt.media, &pt.tokens, &pt.constants, &pt.themes, &pt.css_rules, &pt.app_layer),
                None => (&[], &[], &[], &[], &[], &[], &[]),
            };
        let origins = build.file_origins.get(&f).map(Vec::as_slice).unwrap_or(&[]);
        let ts_import_paths: Vec<String> =
            origins.iter().map(|o| relative_specifier(&f, o)).collect();
        let mut warnings = project.warnings(&f).to_vec();
        warnings.extend(build.imports.uses.warnings.get(&f).into_iter().flatten().cloned());
        let result = emit_resolved(
            input,
            project.source(&f),
            Path::new(out_dir),
            dev,
            components,
            &outside,
            keyframes,
            media,
            tokens,
            constants,
            themes,
            css_rules,
            app_layer,
            &build.imports,
            &ts_import_paths,
            Reach::Project,
            &declared,
            // The daemon serves dev; a production request keeps each file's own sheet.
            None,
            &mut warnings,
        );
        out.extend(
            warnings
                .iter()
                .map(|w| job_line("WARN", input, std::slice::from_ref(w))),
        );
        match result {
            Ok(true) => out.push(job_line("OK", input, &[])),
            Ok(false) => out.push(job_line("SKIP", input, &[])),
            Err(Errors(errors)) => out.push(job_line("ERR", input, &errors)),
        }
    }

    out
}

/// The daemon's reference sheets ([`References`]): of the `ccss.json` that governs its source
/// folder, read at its first request, and again when that `ccss.json` changes or another comes
/// nearer, or a file they were read from changes ([`References::stale`]).
#[derive(Default)]
struct DaemonReferences {
    /// Whether they've been read.
    read: bool,
    config: Option<PathBuf>,
    refs: References,
    /// Whether this reading's warnings have been said.
    said: bool,
}

impl DaemonReferences {
    fn refresh(&mut self, src_root: &Path) {
        let config = references::nearest_config(src_root);
        if self.read && config == self.config && !self.refs.stale() {
            return;
        }
        let (config, refs) = references_of(src_root);
        *self = DaemonReferences { read: true, config, refs, said: false };
    }
}

/// Map a theme source `.ccss` file to the reference recorded in the manifest: the
/// source module's path relative to `src_root`.
///
/// The manifest names the *source* each variant / base-layer block is defined in, not a
/// `.utilities.css` path, which would presuppose one bundler's layout: turning the source into a
/// loadable CSS chunk (artifact location, import URL) is the bundler plugin's job.
fn manifest_source_ref(src_root: &Path, source: &Path) -> String {
    let root = paths::canonicalize(src_root).unwrap_or_else(|_| src_root.to_path_buf());
    let abs = paths::canonicalize(source).unwrap_or_else(|_| source.to_path_buf());
    let rel = abs.strip_prefix(&root).unwrap_or(&abs);
    rel.to_string_lossy().replace('\\', "/")
}

/// Theme sync in a build (`--build --sync-themes`, or a daemon request's `SYNC` line): `sync`
/// computes the changes from the build's own lowering, under the config at `config_path`. Writes
/// each file whose text changes, reports it in `out` (`SYNCED\t<path>\t…`), and returns the ones
/// written with their new text. What the author should know of it ([`theme_sync::Synced::said`]) is
/// reported too, `SYNCSAID\t<message>`, one line each. What fails is reported
/// (`SYNCERR\t<message>`, one line each) and not synced: the config or routing, nothing; a write,
/// that file.
fn sync_and_write(
    config_path: &Path,
    out: &mut String,
    sync: impl FnOnce(&ThemeConfig) -> Result<theme_sync::Synced, Vec<String>>,
) -> Vec<(PathBuf, String)> {
    let fail = |out: &mut String, msg: String| {
        out.push_str(&format!("SYNCERR\t{}\n", msg.replace(['\n', '\t'], " ")));
    };
    let config = match fs::read_to_string(config_path)
        .map_err(|e| format!("{}: {e}", config_path.display()))
        .and_then(|src| {
            ProjectConfig::from_json(&src)
                .map(|config| config.theme_axes)
                .map_err(|e| format!("{}: {e}", config_path.display()))
        }) {
        Ok(c) => c,
        Err(e) => {
            fail(out, e);
            return Vec::new();
        }
    };
    let theme_sync::Synced { changed, said } = match sync(&config) {
        Ok(c) => c,
        Err(errs) => {
            for e in errs {
                fail(out, format!("theme sync: {e}"));
            }
            return Vec::new();
        }
    };
    let mut written = Vec::with_capacity(changed.len());
    for (path, text) in changed {
        match write_atomic(&path, &text) {
            Ok(()) => {
                // The text, too (a JSON string: no tab or newline), so the caller can tell the
                // file as built from a later edit of it without reading it again.
                let json = serde_json::to_string(&text).expect("a string serializes");
                out.push_str(&format!("SYNCED\t{}\t{json}\n", path.display()));
                written.push((path, text));
            }
            Err(e) => fail(out, format!("{}: {e}", path.display())),
        }
    }
    for line in said {
        out.push_str(&format!("SYNCSAID\t{line}\n"));
    }
    written
}

/// Emit the project-wide theme artifacts into `out_dir`:
///   - `themes.json`  the manifest (axis → variant → source ref, plus always-on)
///   - `themes.d.ts`  the type-only `ThemeAxes` declaration
///
/// Each is written only when its contents change.
///
/// The compiler stops at data + types: loading a variant is the bundler plugin's job.
fn write_theme_manifest(
    out_dir: &Path,
    manifest: &module_loader::ThemeManifest,
    src_root: &Path,
) -> Result<(), String> {
    fs::create_dir_all(out_dir).map_err(|e| format!("{}: {e}", out_dir.display()))?;
    let json = manifest.to_json(|p| manifest_source_ref(src_root, p));
    write_if_changed(&out_dir.join("themes.json"), &json)
        .map_err(|e| format!("themes.json: {e}"))?;
    write_if_changed(&out_dir.join("themes.d.ts"), &manifest.to_dts())
        .map_err(|e| format!("themes.d.ts: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod write_atomic_tests {
    use super::write_atomic;
    use std::{fs, path::Path, path::PathBuf};

    fn dir(label: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("ccss_write_atomic_{label}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// The folder's names, sorted: a temporary file left behind would show.
    fn names(d: &Path) -> Vec<String> {
        let mut n: Vec<String> = fs::read_dir(d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        n.sort();
        n
    }

    #[test]
    fn writes_a_new_file_and_replaces_one_leaving_no_temporary() {
        let d = dir("new");
        let p = d.join("a.css");
        write_atomic(&p, "one").unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "one");
        write_atomic(&p, "two, longer").unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "two, longer");
        assert_eq!(names(&d), ["a.css"]);
    }

    #[cfg(unix)]
    #[test]
    fn keeps_the_mode_of_the_file_it_replaces() {
        use std::os::unix::fs::PermissionsExt;
        let d = dir("mode");
        let p = d.join("a.ccss");
        fs::write(&p, "x").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o640)).unwrap();
        write_atomic(&p, "y").unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "y");
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }

    /// Theme sync rewrites an author's source: a symlinked one stays a symlink, its target
    /// rewritten, as an in-place write leaves it.
    #[cfg(unix)]
    #[test]
    fn writes_through_a_symlink_and_keeps_it() {
        let d = dir("link");
        fs::create_dir_all(d.join("real")).unwrap();
        let real = d.join("real").join("dark.ccss");
        fs::write(&real, "old").unwrap();
        let link = d.join("dark.ccss");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        write_atomic(&link, "new").unwrap();
        assert!(fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(fs::read_to_string(&real).unwrap(), "new");
        assert_eq!(names(&d), ["dark.ccss", "real"]);
        assert_eq!(names(&d.join("real")), ["dark.ccss"]);
    }

    /// The rename fails (the target is a folder): the error is returned, the target is as it
    /// was, and the temporary file is gone.
    #[test]
    fn a_failed_write_leaves_the_target_and_no_temporary() {
        let d = dir("fail");
        let p = d.join("out.css");
        fs::create_dir_all(p.join("inside")).unwrap();
        assert!(write_atomic(&p, "x").is_err());
        assert!(p.join("inside").is_dir());
        assert_eq!(names(&d), ["out.css"]);
    }
}

#[cfg(test)]
mod flag_tests {
    use super::{FLAGS, HELP, check_args};

    /// Every flag this file reads is one `check_args` takes, and `--help` names each.
    #[test]
    fn every_flag_read_is_listed_and_in_the_help() {
        let source = include_str!("main.rs");
        let tests = source.find("#[cfg(test)]").unwrap();
        // Each string literal `"--<lowercase and dashes>"` before the tests.
        let code = &source[..tests];
        let read: std::collections::BTreeSet<&str> = code
            .match_indices("\"--")
            .filter_map(|(i, _)| {
                let flag = &code[i + 1..];
                let end = 2 + flag[2..].find(|c: char| !(c.is_ascii_lowercase() || c == '-'))?;
                (end > 2 && flag[end..].starts_with('"')).then(|| &flag[..end])
            })
            .collect();
        for flag in &read {
            assert!(
                FLAGS.iter().any(|(f, _)| f == flag),
                "{flag} is read but not in FLAGS"
            );
        }
        for (flag, _) in FLAGS {
            assert!(HELP.contains(flag), "--help doesn't name {flag}");
        }
        assert!(read.len() >= 20, "{read:?}");
    }

    #[test]
    fn an_unknown_flag_or_a_missing_value_is_an_error() {
        let args = |a: &[&str]| check_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(
            args(&["a.ccss", "--out-dri", "x"]),
            Err("--out-dri isn't a ccss flag; `ccss --help` lists them".to_string())
        );
        assert_eq!(
            args(&["--build", "--prefix"]),
            Err("--prefix needs a value; `ccss --help` lists the flags".to_string())
        );
        assert_eq!(
            args(&[
                "a.ccss",
                "--out-dir",
                "x",
                "--dev",
                "--global",
                "--src-dir",
                "s",
                "--src-dir",
                "t"
            ]),
            Ok(())
        );
        // A value that starts with `-` is the flag's value, not a flag.
        assert_eq!(args(&["--build", "--prefix", "-x"]), Ok(()));
    }
}
