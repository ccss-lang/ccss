//! What a file's `@compose` can name in other files: the classes of the files it
//! `@import`s ([`load`], scoped resolution), or of every file of the project
//! ([`load_global`] and [`build_global`], global resolution).
//!
//! Given a root `.ccss` path, [`load`] walks every `@import 'path';` statement
//! transitively, parses + lowers + atomizes each dependency, and produces an
//! [`ImportRegistry`] mapping every imported component's `scoped_name` (the class
//! token consumers spell inside `@compose { ... }`) to the fully-atomized class list
//! it should expand to in production mode. An import cycle is an error
//! ([`LoadError::Cycle`]).

use crate::order::{compose_copies, Build, Composed, Fact};
use crate::references::References;
use crate::uses::Uses;
use crate::{atomize, lower, outside, scoped, tsgen, CCSSDocument};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

/// Maps a composed token name (e.g. `"material-base"`) to the fully resolved
/// list of class names that it should expand to in atomic / prod mode.
///
/// A token that's neither here nor a class of the file is an error
/// ([`crate::atomize::validate_compose`]).
///
/// Its names and values are shared: a file's go in the registry of each file that reaches it.
#[derive(Debug, Default, Clone)]
pub struct ImportRegistry {
    pub components: indexmap::IndexMap<Arc<str>, Arc<[String]>>,
    /// The components with nothing in them ([`crate::lower::ResolvedComponent::is_empty`]), as one
    /// made for a class that's only nested is: importing one gives way to any other of its name.
    empty: HashSet<Arc<str>>,
    /// Compose depth of each component (see [`crate::atomize::compose_ranks`]):
    /// part of its rules' layer key, so a file composing it can sit above it.
    pub ranks: HashMap<Arc<str>, u32>,
    /// Every atom the components' class lists name, so a file composing them
    /// can tell which of their atoms a later one overrides.
    pub atoms: HashMap<Arc<str>, Arc<atomize::UtilityClass>>,
    /// What each component's classes are written with ([`crate::scoped`]), where that isn't their name.
    written: HashMap<Arc<str>, scoped::Written>,
    /// What each composed component puts on its element, its state blocks and nested rules too, so a
    /// file composing it can write again what would lose there ([`crate::order::compose_copies`]),
    /// in production and in dev: both of a whole project, and for a file's imports the build's.
    prod_facts: Facts,
    dev_facts: Facts,
    /// Whether it's a whole project's: `ranks` then has every component's, final.
    pub project: bool,
    /// The components the app puts over others ([`crate::uses`]), of a whole project.
    pub over: HashSet<Arc<str>>,
}

type Facts = HashMap<Arc<str>, Arc<[Fact<String>]>>;

impl ImportRegistry {
    pub fn lookup(&self, token: &str) -> Option<&[String]> {
        self.components.get(token).map(|v| &**v)
    }

    pub fn rank(&self, token: &str) -> Option<u32> {
        self.ranks.get(token).copied()
    }

    /// What each composed component puts on its element in `build`.
    pub(crate) fn facts(&self, build: Build) -> &Facts {
        match build {
            Build::Dev => &self.dev_facts,
            Build::Prod => &self.prod_facts,
        }
    }

    /// The classes of the imported components, each with the name it's written with.
    pub(crate) fn written(&self) -> impl Iterator<Item = &(Arc<str>, Arc<str>)> {
        self.written.values().flat_map(|classes| classes.iter())
    }

    /// Add what each composed component puts on its element in `build`. `source` gives a component's
    /// name in the source.
    fn lend_facts(&mut self, build: Build, composed: &Composed<'_>, source: &dyn Fn(&str) -> Arc<str>) {
        let facts = match build {
            Build::Dev => &mut self.dev_facts,
            Build::Prod => &mut self.prod_facts,
        };
        facts.extend(composed.facts.iter().map(|(name, l)| (source(name), l.iter().map(Fact::owned).collect())));
    }

    /// Whether a component named `name` is imported, with something in it.
    pub fn declares(&self, name: &str) -> bool {
        self.components.contains_key(name) && !self.empty.contains(name)
    }

    /// Give component `name` what it is in `from`.
    fn take(&mut self, name: &Arc<str>, from: &ImportRegistry) {
        fn copy<V: Clone>(name: &Arc<str>, from: &HashMap<Arc<str>, V>, to: &mut HashMap<Arc<str>, V>) {
            match from.get(name) {
                Some(v) => to.insert(name.clone(), v.clone()),
                None => to.remove(name),
            };
        }
        self.components.insert(name.clone(), from.components[name].clone());
        copy(name, &from.ranks, &mut self.ranks);
        copy(name, &from.written, &mut self.written);
        copy(name, &from.prod_facts, &mut self.prod_facts);
        copy(name, &from.dev_facts, &mut self.dev_facts);
        match from.empty.contains(name) {
            true => self.empty.insert(name.clone()),
            false => self.empty.remove(name),
        };
    }

    /// Where a class of a file's imports is, for a message; `None` where they have none so named.
    pub fn place_of(&self, name: &str) -> Option<String> {
        self.lookup(name).map(|_| "a file this one imports".to_string())
    }
}

/// The full result of resolving a file's `@import` graph.
#[derive(Debug, Default, Clone)]
pub struct ResolvedImports {
    /// Token-resolution table built from every imported component, transitively.
    /// Prod (atomic) mode: maps a token to its atom-hash list.
    pub registry: ImportRegistry,
    /// Dev-mode token-resolution table: maps a token to its monoclass-name chain.
    /// Built in parallel with `registry` so cross-file `@compose` resolves in the
    /// dev server too (the source class names survive as monoclasses in dev).
    pub dev_registry: crate::tsgen::DevRegistry,
    /// Of a whole project, the pairs of its classes the app puts together ([`crate::uses`]).
    pub uses: UsesKept,
}

/// The pairs of classes the app puts together, as (the winner, the other), by scoped name: those the
/// layers keep, and those they can't.
#[derive(Debug, Default, Clone)]
pub struct UsesKept {
    pub over: Vec<(String, String)>,
    pub unmet: Vec<(String, String)>,
    /// Those met in the page that nothing orders.
    pub unordered: Vec<crate::uses::Unordered>,
    /// Each file's warnings of declarations outside the order of the classes that meet
    /// ([`crate::uses::unkept`]), each a diagnostic ([`crate::diag`]).
    pub warnings: HashMap<PathBuf, Vec<String>>,
}

/// An imported file, resolved: its own components, in production and in dev, and those of the files
/// it imports.
struct Imported {
    own: ImportRegistry,
    own_dev: crate::tsgen::DevRegistry,
    below: ImportRegistry,
    below_dev: crate::tsgen::DevRegistry,
}

impl Imported {
    /// Add what importing the file brings. Its own components replace others of their names; those
    /// of the files it imports are carried forward, so deep composition (`.foo` composes a token
    /// defined by an indirect import) works, where the name isn't taken. One with nothing in it
    /// replaces none, and any other replaces it.
    fn add_to(&self, registry: &mut ImportRegistry, dev_registry: &mut crate::tsgen::DevRegistry) {
        for (from, from_dev, own) in
            [(&self.own, &self.own_dev, true), (&self.below, &self.below_dev, false)]
        {
            for name in from.components.keys() {
                let taken = registry.components.contains_key(name);
                if taken && (from.empty.contains(name) || !own && !registry.empty.contains(name)) {
                    continue;
                }
                registry.take(name, from);
                if let Some(chain) = from_dev.get(name) {
                    dev_registry.insert(name.clone(), chain.clone());
                }
            }
            for (k, v) in &from.atoms {
                registry.atoms.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
    }
}

#[derive(Debug)]
pub enum LoadError {
    /// The entry file can't be read.
    Io(PathBuf, std::io::Error),
    /// An `@import` whose file can't be read: a diagnostic at the import ([`crate::diag`]).
    Import(String),
    /// An `@import` that closes a cycle: the files around it, and a diagnostic at the import.
    Cycle(Vec<PathBuf>, String),
    /// A file's parse error or lowering errors, each a diagnostic.
    At(Vec<String>),
}

impl LoadError {
    /// Its errors, each a diagnostic ([`crate::diag`]).
    pub fn diagnostics(&self) -> Vec<String> {
        match self {
            LoadError::Io(p, e) => {
                vec![crate::diag::whole(&p.display().to_string(), &e.to_string())]
            }
            LoadError::Import(d) | LoadError::Cycle(_, d) => vec![d.clone()],
            LoadError::At(ds) => ds.clone(),
        }
    }
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.diagnostics().join("\n"))
    }
}

/// Resolve `path` (as written in source) against the directory of `from`.
///
/// Absolute paths are returned untouched; relative paths are joined to the
/// importing file's parent directory and canonicalized when possible (so that
/// `./a/../b.ccss` and `b.ccss` resolve to the same key for cycle detection).
pub(crate) fn resolve_path(from: &Path, path: &str) -> PathBuf {
    let raw = if Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else {
        from.parent().unwrap_or_else(|| Path::new(".")).join(path)
    };
    crate::paths::canonicalize(&raw).unwrap_or(raw)
}

/// Resolve every `@import` reachable from `entry`, returning a token registry
/// and the list of *direct* imports (absolute paths).
///
/// Cycles return [`LoadError::Cycle`]. Missing files / unparseable imports are
/// reported with the offending path attached so error messages remain
/// actionable. `references` are the project's, whose classes an imported file can compose. The
/// result is for a dev build, or a production one, and its class lists hold the names the files are
/// written with: `scoped` ones ([`crate::scoped`]), or the source's.
pub fn load(entry: &Path, references: &References, dev: bool, scoped: bool) -> Result<ResolvedImports, LoadError> {
    load_reading(entry, &|path| fs::read_to_string(path), references, dev, scoped)
}

/// [`load`] for the language server, whose `read` gives an open file's text in place of the one on
/// disk. It writes no names, so they're the source's.
pub fn load_with(
    entry: &Path,
    read: &dyn Fn(&Path) -> std::io::Result<String>,
    references: &References,
    dev: bool,
) -> Result<ResolvedImports, LoadError> {
    load_reading(entry, read, references, dev, false)
}

fn load_reading(
    entry: &Path,
    read: &dyn Fn(&Path) -> std::io::Result<String>,
    references: &References,
    dev: bool,
    scoped: bool,
) -> Result<ResolvedImports, LoadError> {
    let build = if dev { Build::Dev } else { Build::Prod };
    let mut stack: Vec<PathBuf> = Vec::new();
    let mut visited: HashMap<PathBuf, Imported> = HashMap::new();
    load_inner(entry, read, references, build, scoped, &mut stack, &mut visited)
}

fn load_inner(
    entry: &Path,
    read: &dyn Fn(&Path) -> std::io::Result<String>,
    references: &References,
    build: Build,
    scoped: bool,
    stack: &mut Vec<PathBuf>,
    visited: &mut HashMap<PathBuf, Imported>,
) -> Result<ResolvedImports, LoadError> {
    let source = read(entry).map_err(|e| LoadError::Io(entry.to_path_buf(), e))?;
    let entry_name = entry.display().to_string();
    let doc = CCSSDocument::parse(&source)
        .map_err(|e| LoadError::At(vec![crate::diag::parse_error(&entry_name, &e)]))?;

    let mut registry = ImportRegistry::default();
    let mut dev_registry = crate::tsgen::DevRegistry::default();

    for import in &doc.imports {
        let abs = resolve_path(entry, import.path);

        if stack.iter().any(|p| p == &abs) {
            let mut chain = stack.clone();
            chain.push(abs);
            let files = chain
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(" → ");
            let at = crate::diag::at_offset(
                &entry_name,
                &source,
                import.span.start,
                &format!("this @import closes a cycle: {files}"),
            );
            return Err(LoadError::Cycle(chain, at));
        }

        // A file already resolved on another branch isn't resolved again: importing it brings the
        // same here.
        if !visited.contains_key(&abs) {
            stack.push(abs.clone());
            // The imported file can't be read: said at the import.
            let nested = load_inner(&abs, read, references, build, scoped, stack, visited).map_err(|e| match e {
                LoadError::Io(p, err) if p == abs => LoadError::Import(crate::diag::at_offset(
                    &entry_name,
                    &source,
                    import.span.start,
                    &format!("`{}` can't be read: {err}", import.path),
                )),
                other => other,
            })?;
            stack.pop();

            // Parse + lower + atomize the imported file using its own nested
            // registry, so transitively imported tokens are already expanded
            // by the time the atomized class lists are read.
            let nested_source = read(&abs).map_err(|e| LoadError::Io(abs.clone(), e))?;
            let nested_doc = CCSSDocument::parse(&nested_source).map_err(|e| {
                LoadError::At(vec![crate::diag::parse_error(
                    &abs.display().to_string(),
                    &e,
                )])
            })?;
            let (nested_resolved, outside) = lower::lower_composing(
                nested_doc,
                &|name| nested.registry.declares(name),
                references,
                &|name| nested.registry.place_of(name),
            )
            .map_err(|errs| {
                LoadError::At(crate::diag::lowering(
                    &abs.display().to_string(),
                    &nested_source,
                    &errs,
                ))
            })?;
            // From here its classes have the names it's written with; the registries have them by
            // the source's.
            let names = scoped.then(|| scoped::Names::new(&abs, &nested_resolved.components, &nested.registry));
            let source_components = [nested_resolved.components, outside].concat();
            let nested_components = match &names {
                Some(names) => source_components.iter().map(|c| names.component(c)).collect(),
                None => source_components.clone(),
            };
            let source_names: Vec<Arc<str>> = source_components.iter().map(|c| c.scoped_name.as_str().into()).collect();
            let ranks = atomize::compose_ranks(&nested_components, Some(&nested.registry));
            let composed = compose_copies(&nested_components, &ranks, Some(&nested.registry), &HashSet::new(), true, build);
            let nested_atomized =
                atomize::atomize_composed(&nested_components, &ranks, &composed.copies, Some(&nested.registry));

            // Index every component in the imported file by its scoped_name —
            // that is the literal token an importer would write inside
            // `@compose { ... }`.
            let mut own = ImportRegistry::default();
            for ((source, name), component) in source_components.iter().zip(&source_names).zip(nested_atomized.components) {
                if source.is_empty() {
                    own.empty.insert(name.clone());
                }
                if let Some(names) = &names {
                    own.written.insert(name.clone(), names.of(source));
                }
                own.ranks.insert(name.clone(), component.rank);
                own.components.insert(name.clone(), component.base_classes.into());
            }
            own.atoms.extend(nested_atomized.utilities.into_iter().map(|(name, atom)| (name.into(), Arc::new(atom))));
            let by_written: HashMap<&str, &Arc<str>> =
                nested_components.iter().map(|c| c.scoped_name.as_str()).zip(&source_names).collect();
            own.lend_facts(build, &composed, &|name| by_written[name].clone());
            // Same, for the dev monoclass-chain registry: dev-resolve the imported
            // file against its own nested dev registry.
            let own_dev = crate::tsgen::dev_resolve_all(&nested_components, &nested.dev_registry)
                .into_iter()
                .zip(source_names)
                .map(|((_, chain), name)| (name, chain.into()))
                .collect();
            let imported = Imported { own, own_dev, below: nested.registry, below_dev: nested.dev_registry };
            visited.insert(abs.clone(), imported);
        }
        visited[&abs].add_to(&mut registry, &mut dev_registry);
    }

    Ok(ResolvedImports { registry, dev_registry, uses: UsesKept::default() })
}

// ── Global (no-imports) resolution ─────────────────────────────────────────────
//
// The default: *every* `.ccss` file under a source root is one flat namespace. A
// class composed anywhere can name a class defined anywhere, no `@import`
// required — and two files defining the same class name is an error, so a name
// always says which class it is.

/// A project-wide registry of theme variants, derived from the `@<axis>[<variant>]`
/// and `@constants` blocks found across every source file — no barrel file required.
///
/// This is the data a runtime "theme importer" consumes: it knows every axis
/// (`palette`, `typography`, …), every variant within an axis, and which source
/// file provides it (so the variant's CSS chunk can be lazy-loaded before the
/// matching `data-theme-<axis>="<variant>"` attribute is set on `:root`).
#[derive(Debug, Default, Clone)]
pub struct ThemeManifest {
    /// axis → variant → canonical source path that defines it. Each `(axis,
    /// variant)` pair is defined in exactly one place (a collision is an error),
    /// so the value is a single path rather than a list.
    pub axes: indexmap::IndexMap<String, indexmap::IndexMap<String, PathBuf>>,
    /// Canonical source paths of files carrying always-on `@constants` blocks (the
    /// non-switchable base layer — z-index scales, etc.). Multiple blocks across
    /// files simply combine; the consumer always loads all of them.
    pub always_on: Vec<PathBuf>,
}

impl ThemeManifest {
    /// Render the `themes.json` manifest consumed by the runtime theme importer.
    ///
    /// `artifact` maps a source `.ccss` path to the string recorded for it: the
    /// driver's `manifest_source_ref` gives the path relative to the source root.
    pub fn to_json(&self, artifact: impl Fn(&Path) -> String) -> String {
        fn esc(s: &str) -> String {
            let mut out = String::with_capacity(s.len());
            for c in s.chars() {
                match c {
                    '\\' => out.push_str("\\\\"),
                    '"' => out.push_str("\\\""),
                    _ => out.push(c),
                }
            }
            out
        }

        let mut out = String::from("{\n  \"alwaysOn\": [");
        for (i, p) in self.always_on.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            out.push('"');
            out.push_str(&esc(&artifact(p)));
            out.push('"');
        }
        out.push_str("],\n  \"axes\": {");
        for (ai, (axis, variants)) in self.axes.iter().enumerate() {
            if ai > 0 {
                out.push(',');
            }
            out.push_str(&format!("\n    \"{}\": {{", esc(axis)));
            for (vi, (variant, path)) in variants.iter().enumerate() {
                if vi > 0 {
                    out.push(',');
                }
                out.push_str(&format!("\n      \"{}\": \"{}\"", esc(variant), esc(&artifact(path))));
            }
            out.push_str("\n    }");
        }
        out.push_str("\n  }\n}\n");
        out
    }

    /// Render the type-only `themes.d.ts`: a `ThemeAxes` map of axis → a union of
    /// its variant string literals, for autocomplete and compile-time checking of
    /// `(axis, variant)` pairs. Axis/variant names are grammar idents, so they need no
    /// escaping; keys are quoted to tolerate hyphens.
    pub fn to_dts(&self) -> String {
        let mut out =
            String::from("// --- generated by ccss - do not edit ---\n\nexport type ThemeAxes = ");
        if self.axes.is_empty() {
            // `{}` would mean "any non-null"; `Record<string, never>` correctly
            // models a project with no theme axes.
            out.push_str("Record<string, never>;\n");
            return out;
        }
        out.push_str("{\n");
        for (axis, variants) in &self.axes {
            let union = variants
                .keys()
                .map(|v| format!("\"{v}\""))
                .collect::<Vec<_>>()
                .join(" | ");
            out.push_str(&format!("  \"{axis}\": {union};\n"));
        }
        out.push_str("};\n");
        out
    }
}

/// The outcome of resolving a project as a single global namespace.
#[derive(Debug, Default, Clone)]
pub struct GlobalResolution {
    /// The registries the import graph produces, but populated from every file
    /// in the source root rather than one file's `@import`s: atomize and dev
    /// resolution read either alike.
    pub imports: ResolvedImports,
    /// For each source file (canonical path), the *other* files whose components
    /// it composes, transitively. In global mode these stand in for `@import`s:
    /// they are emitted as side-effect TS imports, so the composed classes' CSS
    /// loads.
    pub file_origins: HashMap<PathBuf, Vec<PathBuf>>,
    /// Project-wide theme registry (axis → variant → file, plus always-on token
    /// files). Written as `themes.json` and `themes.d.ts`.
    pub theme_manifest: ThemeManifest,
    /// Every top-level identity (class) name declared anywhere in the project. A
    /// bare nested class whose name is in this set resolves to that identity
    /// contextually (a descendant rule) instead of declaring a colliding one. The
    /// per-file emit path (`compile_one`) re-lowers each file and needs this to
    /// agree with the project-wide resolution done here.
    pub known_top_level: std::collections::HashSet<String>,
}

/// Pass-through blocks for one source file — emitted verbatim to CSS, no TS.
/// Retained per file by [`build_global`] so the whole-program emit path can
/// reproduce each file's output without re-parsing it.
#[derive(Debug, Default)]
pub struct PassThrough<'a> {
    pub keyframes: Vec<crate::ast::KeyframesBlock<'a>>,
    pub media: Vec<crate::ast::MediaBlock<'a>>,
    pub tokens: Vec<crate::ast::TokensBlock<'a>>,
    pub constants: Vec<crate::ast::ConstantsBlock<'a>>,
    pub themes: Vec<crate::ast::ThemeBlock<'a>>,
    pub css_rules: Vec<crate::ast::CssRule<'a>>,
    /// The file's `@layer <app> { … }` bodies ([`crate::CCSSDocument::app_layer`]).
    pub app_layer: Vec<std::borrow::Cow<'a, str>>,
}

/// The full result of a whole-program resolve: everything [`GlobalResolution`]
/// carries (owned), plus the merged component set, its per-component origin file,
/// and each file's pass-through blocks — the borrowed data the emit path needs to
/// produce artifacts directly from the resolved graph instead of re-lowering.
/// Borrows the source arena (`'a`); [`load_global`] extracts the owned subset.
pub struct GlobalBuild<'a> {
    /// The project's components, file by file, then the outside classes they compose
    /// ([`crate::outside`]), from [`Self::outside_from`].
    pub combined: Vec<lower::ResolvedComponent<'a>>,
    pub outside_from: usize,
    /// Origin file of each `combined` component, indexed in parallel.
    pub comp_file: Vec<PathBuf>,
    /// Per-file pass-through blocks, keyed by canonical path.
    pub passthrough: HashMap<PathBuf, PassThrough<'a>>,
    pub imports: ResolvedImports,
    pub file_origins: HashMap<PathBuf, Vec<PathBuf>>,
    pub theme_manifest: ThemeManifest,
    pub known_top_level: std::collections::HashSet<String>,
    /// Every `@inject` token, file by file in `sources` order: what theme sync routes
    /// ([`crate::theme_sync::sync_from_build`]).
    pub inject_tokens: Vec<lower::InjectedToken>,
    /// Each file's warnings ([`crate::checks`]), each a diagnostic ([`crate::diag`]), keyed by
    /// canonical path; a file with none isn't in it.
    pub warnings: HashMap<PathBuf, Vec<String>>,
}

/// Canonicalize `p`, falling back to the path as-given when it cannot be
/// resolved (mirrors [`resolve_path`] so origin keys compare equal to the paths
/// the rest of the pipeline produces).
fn canonical(p: &Path) -> PathBuf {
    crate::paths::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// Build a project-wide token registry from every file in `files`, treating them
/// as one flat namespace with no `@import`s.
///
/// All sources are merged into a single document so cross-file `@compose`
/// resolves as ordinary local composition. Two components sharing a `scoped_name`
/// — within one file or across files — is reported as an error (one message per
/// collision); this is the redundant-class-name guard that the flat namespace
/// relies on. Returns the prod + dev registries and the per-file composition
/// origins needed to deliver CSS and drive HMR.
/// `references` are the project's reference sheets, whose classes it can compose.
pub fn load_global(files: &[PathBuf], references: &References) -> Result<GlobalResolution, Vec<String>> {
    let sources = read_sources(files)?;
    let build = build_global(&sources, references)?;
    // Keep only the owned subset; the borrowed merged-doc data is not needed by
    // callers that just want the registries (single-file --global, --batch).
    Ok(GlobalResolution {
        imports: build.imports,
        file_origins: build.file_origins,
        theme_manifest: build.theme_manifest,
        known_top_level: build.known_top_level,
    })
}

/// Read every source into one arena so all lowered components share a single
/// lifetime and can be merged into one combined document.
///
/// A file that doesn't exist is left out of the project rather than failing it: in
/// dev a file can be deleted between the walk that listed it and this read, and the
/// other files still build. A job naming it answers `ERR` on its own.
pub fn read_sources(files: &[PathBuf]) -> Result<Vec<(PathBuf, String)>, Vec<String>> {
    let mut sources: Vec<(PathBuf, String)> = Vec::with_capacity(files.len());
    for f in files {
        match fs::read_to_string(f) {
            Ok(s) => sources.push((canonical(f), s)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(vec![format!("{}: {}", f.display(), e)]),
        }
    }
    Ok(sources)
}

/// Whole-program resolve over `sources`: parse + lower + merge + atomize once,
/// retaining the merged component set, per-component origin, and per-file
/// pass-through blocks so artifacts can be emitted directly from the resolved
/// graph. [`load_global`] wraps this and discards the borrowed parts.
pub fn build_global<'a>(
    sources: &'a [(PathBuf, String)],
    references: &References,
) -> Result<GlobalBuild<'a>, Vec<String>> {
    build_used(sources, references, &Uses::default())
}

/// [`build_global`], for an app that puts its classes together as `uses` says.
pub fn build_used<'a>(
    sources: &'a [(PathBuf, String)],
    references: &References,
    uses: &Uses,
) -> Result<GlobalBuild<'a>, Vec<String>> {
    let mut combined: Vec<lower::ResolvedComponent> = Vec::new();
    let mut comp_file: Vec<PathBuf> = Vec::new(); // origin file, indexed like `combined`
    let mut name_to_idx: HashMap<String, usize> = HashMap::new();
    let mut theme_manifest = ThemeManifest::default();
    let mut passthrough: HashMap<PathBuf, PassThrough<'a>> = HashMap::new();
    let mut inject_tokens: Vec<lower::InjectedToken> = Vec::new();
    let mut errors: Vec<String> = Vec::new();

    // Parse every file up front so the full set of top-level identities is known
    // before any file is lowered. A bare nested class whose name matches a top-level
    // identity declared in *another* file resolves to it contextually (a descendant
    // rule) rather than colliding — so lowering needs the project-wide name set.
    let mut docs: Vec<(&PathBuf, &str, CCSSDocument)> = Vec::with_capacity(sources.len());
    for (path, src) in sources {
        match CCSSDocument::parse(src) {
            Ok(d) => docs.push((path, src, d)),
            Err(e) => errors.push(crate::diag::parse_error(&path.display().to_string(), &e)),
        }
    }

    let mut known_top_level: std::collections::HashSet<String> = std::collections::HashSet::new();
    // Each file's own top-level names, to word a duplicate class's error.
    let mut declared: HashMap<PathBuf, std::collections::HashSet<String>> = HashMap::new();
    for (path, _, doc) in &docs {
        let own = lower::top_level_identities(doc);
        known_top_level.extend(own.iter().cloned());
        declared.insert((*path).clone(), own);
    }

    let mut warnings: HashMap<PathBuf, Vec<String>> = HashMap::new();
    for (path, src, mut doc) in docs {
        let name = path.display().to_string();
        if !doc.warnings.is_empty() {
            let said = doc
                .warnings
                .iter()
                .map(|(span, m)| crate::diag::at_offset(&name, src, span.start, m));
            warnings.insert(path.clone(), said.collect());
        }
        // Harvest the theme registry before `doc` is consumed by lower(). Each
        // `@<axis>[<variant>]` block contributes one (axis, variant) → file entry;
        // a `(axis, variant)` defined in two files is a hard error (the same
        // uniqueness guard global mode applies to class names). Files with a
        // `@constants` block join the always-on base layer.
        for theme in &doc.themes {
            let variants = theme_manifest.axes.entry(theme.axis.to_string()).or_default();
            if let Some(prev) = variants.get(theme.variant) {
                errors.push(crate::diag::at_offset(
                    &name,
                    src,
                    theme.span.start,
                    &duplicate_theme_error(theme, prev, path),
                ));
                continue;
            }
            variants.insert(theme.variant.to_string(), path.clone());
        }
        // `@constants` and `@constants[axis]` both emit always-on
        // `:root` vars, so either kind makes the file part of the base layer.
        if !doc.tokens.is_empty() || !doc.constants.is_empty() {
            theme_manifest.always_on.push(path.clone());
        }

        // Retain pass-through blocks (emitted verbatim, no TS) before lower()
        // consumes the document — mirrors what `compile_one` extracts per file.
        passthrough.insert(
            path.clone(),
            PassThrough {
                keyframes: std::mem::take(&mut doc.keyframes),
                media: std::mem::take(&mut doc.media),
                tokens: std::mem::take(&mut doc.tokens),
                constants: std::mem::take(&mut doc.constants),
                themes: std::mem::take(&mut doc.themes),
                css_rules: std::mem::take(&mut doc.css_rules),
                app_layer: std::mem::take(&mut doc.app_layer),
            },
        );

        // Lower with contextual `@compose` LEFT UNRESOLVED — resolved once below
        // over the merged set so a contextual compose can reference another file.
        let resolved = match lower::lower_deferred(doc, &known_top_level) {
            Ok((r, tokens)) => {
                inject_tokens.extend(tokens);
                r
            }
            Err(errs) => {
                errors.extend(crate::diag::lowering(&name, src, &errs));
                continue;
            }
        };
        for comp in resolved.components {
            if let Some(&prev) = name_to_idx.get(&comp.scoped_name) {
                let declares = |p: &PathBuf| declared[p].contains(&comp.scoped_name);
                let message = duplicate_class_error(
                    &comp.scoped_name,
                    &comp_file[prev],
                    declares(&comp_file[prev]),
                    path,
                    declares(path),
                );
                errors.push(crate::diag::at_offset(
                    &name,
                    src,
                    comp.span.start,
                    &message,
                ));
                continue;
            }
            name_to_idx.insert(comp.scoped_name.clone(), combined.len());
            comp_file.push(path.clone());
            combined.push(comp);
        }
    }

    if !errors.is_empty() {
        errors.sort();
        errors.dedup();
        return Err(errors);
    }

    let source_of = |p: &Path| {
        sources
            .iter()
            .find(|(q, _)| q == p)
            .map(|(_, s)| s.as_str())
    };
    let outside_from = combined.len();
    let rest: Vec<(&Path, &PassThrough)> = passthrough.iter().map(|(path, pt)| (path.as_path(), pt)).collect();
    let (imports, file_origins) =
        resolve_merged(&mut combined, &mut comp_file, &name_to_idx, &source_of, &|_| Some(references), uses, &rest)?;

    Ok(GlobalBuild {
        combined,
        outside_from,
        comp_file,
        passthrough,
        imports,
        file_origins,
        theme_manifest,
        known_top_level,
        inject_tokens,
        warnings,
    })
}

/// The error for a theme variant (`@<axis>[<variant>]`) a second file defines too, said at the
/// second's block.
pub(crate) fn duplicate_theme_error(
    theme: &crate::ast::ThemeBlock<'_>,
    prev: &Path,
    path: &Path,
) -> String {
    format!(
        "duplicate theme variant '@{}[{}]' defined in {} and {} — each axis/variant pair must be \
         unique across the project",
        theme.axis,
        theme.variant,
        prev.display(),
        path.display()
    )
}

/// The error for two components of one name in global mode, where a class's name is
/// unique across the project. A class styled only nested in a file gets its identity
/// there (`lower::synthesize_missing_identities`); when two files nest a class that is
/// declared at the top level nowhere, both mint it, and the fix is to declare it once,
/// where its resolver should be imported from. `prev_declares` and `declares`: whether
/// each file declares the class at the top level.
pub(crate) fn duplicate_class_error(
    name: &str,
    prev: &Path,
    prev_declares: bool,
    path: &Path,
    declares: bool,
) -> String {
    if !prev_declares && !declares {
        format!(
            "class '{name}' is styled nested in {} and {} but declared at the top level \
             nowhere — declare `.{name} {{ … }}` once, in the file whose module should \
             export it",
            prev.display(),
            path.display()
        )
    } else {
        format!(
            "duplicate class '{name}' defined in {} and {} — class names must be unique \
             across the project in global mode",
            prev.display(),
            path.display()
        )
    }
}

/// Whole-program resolution over an already-merged component set: resolve
/// contextual `@compose` across all files, atomize into the prod + dev registries,
/// and compute per-file composition origins. Shared by the one-shot
/// [`build_global`] and the incremental daemon core ([`crate::incremental`]).
///
/// `combined` is MUTATED in place — `inline_contextual_composes` rewrites contextual
/// rules and clears their compose tokens — so a caller that must preserve its inputs
/// (the incremental cache holds pre-inline IR) passes a clone, not the cached copy.
/// `name_to_idx` maps each component's `scoped_name` to its index in `combined`.
///
/// The outside classes the components compose are added at the end of `combined`, with their sheet
/// in `comp_file` ([`crate::outside`]): from the reference sheets `references_of` gives for each
/// component's file. `rest` is what each file holds beside its components.
pub(crate) fn resolve_merged<'s, 'r>(
    combined: &mut Vec<lower::ResolvedComponent<'_>>,
    comp_file: &mut Vec<PathBuf>,
    name_to_idx: &HashMap<String, usize>,
    source_of: &dyn Fn(&Path) -> Option<&'s str>,
    references_of: &dyn Fn(&Path) -> Option<&'r References>,
    uses: &Uses,
    rest: &[(&Path, &PassThrough<'_>)],
) -> Result<(ResolvedImports, FileOrigins), Vec<String>> {
    // Each error is said in its component's file.
    let said = |found: Vec<(usize, lower::LowerError)>, comp_file: &[PathBuf]| {
        let mut errors: Vec<String> = found
            .iter()
            .map(|(i, e)| {
                let path = comp_file[*i].display().to_string();
                match source_of(&comp_file[*i]) {
                    Some(src) => crate::diag::at_offset(&path, src, e.span.start, &e.message),
                    None => crate::diag::whole(&path, &e.message),
                }
            })
            .collect();
        errors.sort();
        errors.dedup();
        errors
    };

    let project = combined.len();
    // A file's components are side by side: its references are asked for once.
    let mut references: Vec<Option<&References>> = Vec::with_capacity(project);
    for (i, file) in comp_file.iter().enumerate() {
        references.push(match i.checked_sub(1).filter(|&before| comp_file[before] == *file) {
            Some(before) => references[before],
            None => references_of(file),
        });
    }
    let place_of = |name: &str| name_to_idx.get(name).map(|&i| comp_file[i].display().to_string());
    let mut found: Vec<(usize, lower::LowerError)> = Vec::new();
    let outside = outside::resolve(combined, &references, &place_of, &mut found);
    if !found.is_empty() {
        return Err(said(found, comp_file));
    }
    for class in outside {
        combined.push(class.component);
        comp_file.push(class.sheet);
    }

    // Resolve contextual `@compose` across the WHOLE merged set, so a contextual
    // compose (`&[state] { @compose { x } }`) can reference a component `x` defined
    // in another file — impossible per-file.
    let mut found: Vec<lower::LowerError> = Vec::new();
    let owners = lower::inline_contextual_composes(combined, &mut found);
    if !found.is_empty() {
        return Err(said(owners.into_iter().zip(found).collect(), comp_file));
    }

    let mut warnings: HashMap<PathBuf, Vec<String>> = HashMap::new();
    let mut unkept = crate::uses::unkept(combined, project, uses, rest);
    unkept.sort_by_key(|(_, span, _)| span.start);
    for (said, span, message) in unkept {
        let file = match said {
            crate::uses::Said::Component(i) => comp_file[i].as_path(),
            crate::uses::Said::File(path) => path,
        };
        let Some(src) = source_of(file) else { continue };
        let text = crate::diag::at_offset(&file.display().to_string(), src, span.start, &message);
        warnings.entry(file.to_path_buf()).or_default().push(text);
    }

    // Prod (atomic) registry: every component's scoped_name → its atom list.
    let crate::uses::Ranked { ranks, over, unmet, unordered } = crate::uses::rank(combined, uses);
    let name = |i: usize| combined[i].scoped_name.as_str();
    let uses = UsesKept {
        over: over.iter().map(|&(a, b)| (name(a).to_string(), name(b).to_string())).collect(),
        unmet: unmet.iter().map(|&(a, b)| (name(a).to_string(), name(b).to_string())).collect(),
        unordered,
        warnings,
    };
    let winners: HashSet<Arc<str>> = over.iter().map(|&(a, _)| name(a).into()).collect();
    let composed = compose_copies(combined, &ranks, None, &winners, false, Build::Prod);
    let atomized = atomize::atomize_composed(combined, &ranks, &composed.copies, None);
    let mut registry = ImportRegistry { project: true, ..Default::default() };
    registry.lend_facts(Build::Prod, &composed, &|name| name.into());
    registry.lend_facts(Build::Dev, &compose_copies(combined, &ranks, None, &winners, false, Build::Dev), &|name| name.into());
    registry.over = winners;
    for c in &atomized.components {
        let name: Arc<str> = c.scoped_name.as_str().into();
        registry.components.insert(name.clone(), c.base_classes.as_slice().into());
        registry.ranks.insert(name, c.rank);
    }
    for (name, atom) in atomized.utilities {
        registry.atoms.insert(name.into(), Arc::new(atom));
    }

    // Dev (monoclass-chain) registry, the dev-mode analogue of `registry`.
    let mut dev_registry = tsgen::DevRegistry::default();
    for (name, chain) in tsgen::dev_resolve_all(combined, &tsgen::DevRegistry::default()) {
        dev_registry.insert(name.into(), chain.into());
    }

    // An outside class's rules are written by each file that composes it: its sheet is no origin.
    let file_origins = compute_file_origins(&combined[..project], comp_file, name_to_idx);

    Ok((ResolvedImports { registry, dev_registry, uses }, file_origins))
}

/// Every `@compose` token a component references (base + variant options).
pub(crate) fn compose_tokens<'a>(c: &'a lower::ResolvedComponent<'_>) -> Vec<&'a str> {
    let mut out: Vec<&str> = c.base_composed.iter().map(String::as_str).collect();
    for (_, opts) in &c.variants {
        for (_, opt) in opts {
            out.extend(opt.composed.iter().map(String::as_str));
        }
    }
    out
}

/// For each source file (canonical path), the *other* files whose components it composes,
/// transitively ([`GlobalResolution::file_origins`]).
pub(crate) type FileOrigins = HashMap<PathBuf, Vec<PathBuf>>;

/// For each file, the set of *other* files reached through its components'
/// compose graph (transitively). A file must side-effect-import every such file
/// so the composed classes' CSS is present, and recompile when any of them
/// changes. Tokens that name no known component (leaf utilities / external
/// classes) contribute no origin.
fn compute_file_origins(
    components: &[lower::ResolvedComponent<'_>],
    comp_file: &[PathBuf],
    name_to_idx: &HashMap<String, usize>,
) -> HashMap<PathBuf, Vec<PathBuf>> {
    let mut per_file: HashMap<PathBuf, BTreeSet<PathBuf>> = HashMap::new();

    for start in 0..components.len() {
        let own_file = &comp_file[start];
        let mut reached: BTreeSet<PathBuf> = BTreeSet::new();
        let mut seen: HashSet<usize> = HashSet::new();
        let mut stack = vec![start];
        while let Some(j) = stack.pop() {
            if !seen.insert(j) {
                continue;
            }
            if &comp_file[j] != own_file {
                reached.insert(comp_file[j].clone());
            }
            for tok in compose_tokens(&components[j]) {
                if let Some(&k) = name_to_idx.get(tok) {
                    stack.push(k);
                }
            }
        }
        if !reached.is_empty() {
            per_file.entry(own_file.clone()).or_default().extend(reached);
        }
    }

    per_file.into_iter().map(|(k, v)| (k, v.into_iter().collect())).collect()
}

// ── Tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn workspace(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ccss_modload_{label}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(dir: &Path, name: &str, content: &str) -> PathBuf {
        let path = dir.join(name);
        if let Some(parent) = path.parent() { fs::create_dir_all(parent).unwrap(); }
        let mut f = fs::File::create(&path).unwrap();
        f.write_all(content.as_bytes()).unwrap();
        path
    }

    #[test]
    fn load_resolves_single_import_and_extracts_component_tokens() {
        let dir = workspace("single");
        write(&dir, "material.ccss", ".material-base { display: flex; }");
        let tile = write(&dir, "tile.ccss", "@import './material.ccss';\n.tile { color: red; }");

        let resolved = load(&tile, &References::default(), true, false).expect("load");
        assert_eq!(resolved.registry.components.len(), 1);
        assert!(resolved.registry.components.contains_key("material-base"));
    }

    #[test]
    fn load_detects_direct_cycle() {
        let dir = workspace("cycle_direct");
        let a = dir.join("a.ccss");
        let b = dir.join("b.ccss");
        write(&dir, "a.ccss", "@import './b.ccss';\n.a { color: red; }");
        write(&dir, "b.ccss", "@import './a.ccss';\n.b { color: blue; }");
        let _ = (a, b);

        let err = load(&dir.join("a.ccss"), &References::default(), true, false).expect_err("expected cycle");
        match err {
            LoadError::Cycle(..) => {}
            other => panic!("expected Cycle, got {other:?}"),
        }
    }

    #[test]
    fn load_dedupes_diamond_imports() {
        let dir = workspace("diamond");
        write(&dir, "base.ccss", ".base { padding: 0; }");
        write(&dir, "left.ccss", "@import './base.ccss';\n.left { color: red; }");
        write(&dir, "right.ccss", "@import './base.ccss';\n.right { color: blue; }");
        let entry = write(
            &dir,
            "entry.ccss",
            "@import './left.ccss';\n@import './right.ccss';\n.entry { color: green; }",
        );

        let resolved = load(&entry, &References::default(), true, false).expect("load");
        // base must appear once in the registry even though both branches
        // reach it; both `left`/`right` must also be present.
        assert!(resolved.registry.components.contains_key("base"));
        assert!(resolved.registry.components.contains_key("left"));
        assert!(resolved.registry.components.contains_key("right"));
    }

    #[test]
    fn load_returns_io_error_for_missing_import() {
        let dir = workspace("missing");
        let tile = write(&dir, "tile.ccss", "@import './does-not-exist.ccss';\n.tile { color: red; }");

        let err = load(&tile, &References::default(), true, false).expect_err("expected io error");
        let LoadError::Import(d) = err else {
            panic!("expected Import, got {err:?}")
        };
        let (path, place, message) = crate::diag::read(&d).unwrap();
        assert_eq!(
            (path.ends_with("tile.ccss"), place),
            (true, Some((1, 1))),
            "{d}"
        );
        assert!(
            message.starts_with("`./does-not-exist.ccss` can't be read: "),
            "{d}"
        );
    }

    // ── global resolution ───────────────────────────────────────────────────────

    #[test]
    fn global_resolves_cross_file_compose_without_import() {
        let dir = workspace("global_resolve");
        let base = write(&dir, "base.ccss", ".material-base { display: flex; }");
        // `.tile` composes a class from another file with NO `@import`.
        let tile = write(&dir, "ui/tile.ccss", ".tile { @compose { material-base; } color: red; }");

        let resolved = load_global(&[base.clone(), tile.clone()], &References::default()).expect("global load");
        // The composed token is known project-wide…
        assert!(resolved.imports.registry.components.contains_key("material-base"));
        // …and tile must record base as a composition origin so its CSS loads.
        let origins = resolved.file_origins.get(&canonical(&tile)).expect("tile origins");
        assert!(origins.contains(&canonical(&base)), "got {origins:?}");
    }

    #[test]
    fn global_errors_on_duplicate_class_across_files() {
        let dir = workspace("global_dup");
        let a = write(&dir, "a.ccss", ".tile { color: red; }");
        let b = write(&dir, "b.ccss", ".tile { color: blue; }");

        let errs = load_global(&[a, b], &References::default()).expect_err("duplicate must error");
        assert!(
            errs.iter().any(|e| e.contains("duplicate class 'tile'")),
            "got {errs:?}"
        );
    }

    #[test]
    fn global_asks_for_a_top_level_class_nested_in_two_files() {
        // `.label` styled nested in two files and declared at the top level nowhere:
        // neither file defines it, so the error says where it's nested and what to do.
        let dir = workspace("global_nested_only");
        let a = write(&dir, "a.ccss", ".a { .label { color: red; } }");
        let b = write(&dir, "b.ccss", ".b { .label { color: blue; } }");
        let errs = load_global(&[a.clone(), b.clone()], &References::default()).expect_err("must error");
        assert_eq!(errs.len(), 1, "{errs:?}");
        let e = &errs[0];
        assert!(e.contains("class 'label' is styled nested in"), "{e}");
        assert!(e.contains("declared at the top level nowhere"), "{e}");
        assert!(!e.contains("defined in"), "{e}");
        // Declared once at the top level, each nested block adds to it where it sits.
        let c = write(&dir, "c.ccss", ".label { color: gray; }");
        load_global(&[a, b, c], &References::default()).expect("declared once, nested twice");
    }

    // ── theme manifest ───────────────────────────────────────────────────────────

    #[test]
    fn global_builds_theme_manifest_from_blocks() {
        let dir = workspace("theme_manifest");
        let pal = write(&dir, "palette/dark.ccss", "@palette[cobalt-dark] { --c: #000; }");
        let typo = write(&dir, "typo.ccss", "@typography[regular] { --f: sans; }");
        let consts = write(&dir, "const.ccss", "@constants { --z: 1; }");

        let resolved = load_global(&[pal.clone(), typo.clone(), consts.clone()], &References::default()).expect("load");
        let m = &resolved.theme_manifest;

        // Switchable axes are keyed axis → variant → defining file.
        assert_eq!(m.axes["palette"]["cobalt-dark"], canonical(&pal));
        assert_eq!(m.axes["typography"]["regular"], canonical(&typo));
        // `@constants` files join the always-on base layer; they are not an axis.
        assert!(!m.axes.contains_key("constants"));
        assert!(m.always_on.contains(&canonical(&consts)));
    }

    #[test]
    fn global_errors_on_duplicate_theme_variant() {
        let dir = workspace("theme_dup");
        let a = write(&dir, "a.ccss", "@typography[regular] { --a: 1; }");
        let b = write(&dir, "b.ccss", "@typography[regular] { --b: 2; }");

        let errs = load_global(&[a, b], &References::default()).expect_err("duplicate variant must error");
        assert!(
            errs.iter().any(|e| e.contains("duplicate theme variant '@typography[regular]'")),
            "got {errs:?}"
        );
    }

    #[test]
    fn theme_manifest_renders_json() {
        let mut m = ThemeManifest::default();
        let mut typo = indexmap::IndexMap::new();
        typo.insert("regular".to_string(), PathBuf::from("/x/typo.ccss"));
        m.axes.insert("typography".to_string(), typo);
        m.always_on.push(PathBuf::from("/x/const.ccss"));

        // Stub artifact mapper: bare filename with the CCSS extension swapped.
        let json = m.to_json(|p| {
            p.file_name().unwrap().to_string_lossy().replace(".ccss", ".utilities.css")
        });

        assert!(json.contains("\"alwaysOn\": [\"const.utilities.css\"]"), "got {json}");
        assert!(json.contains("\"typography\": {"), "got {json}");
        assert!(json.contains("\"regular\": \"typo.utilities.css\""), "got {json}");
    }

    #[test]
    fn theme_manifest_renders_dts_union_per_axis() {
        let mut m = ThemeManifest::default();
        let mut pal = indexmap::IndexMap::new();
        pal.insert("cobalt-dark".to_string(), PathBuf::from("/x/dark.ccss"));
        pal.insert("cobalt-light".to_string(), PathBuf::from("/x/light.ccss"));
        m.axes.insert("palette".to_string(), pal);

        let dts = m.to_dts();
        assert!(dts.contains("export type ThemeAxes = {"), "got {dts}");
        assert!(dts.contains("\"palette\": \"cobalt-dark\" | \"cobalt-light\";"), "got {dts}");
    }

    #[test]
    fn theme_manifest_dts_handles_empty_project() {
        let dts = ThemeManifest::default().to_dts();
        assert!(dts.contains("export type ThemeAxes = Record<string, never>;"), "got {dts}");
    }

    #[test]
    fn global_file_with_no_cross_file_compose_has_no_origins() {
        let dir = workspace("global_no_origin");
        let a = write(&dir, "a.ccss", ".solo { color: red; }");

        let resolved = load_global(std::slice::from_ref(&a), &References::default()).expect("global load");
        assert!(!resolved.file_origins.contains_key(&canonical(&a)));
    }

    #[test]
    fn read_sources_leaves_out_a_file_that_doesnt_exist() {
        // Deleted between the walk that listed it and the read: the rest still build.
        let dir = std::env::temp_dir().join(format!("ccss-read-gone-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.ccss");
        fs::write(&a, ".a { color: red; }").unwrap();
        let sources = read_sources(&[a.clone(), dir.join("gone.ccss")]).expect("read");
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].0, canonical(&a));
        fs::remove_dir_all(&dir).ok();
    }
}

