//! Incremental, in-memory build core for the compile daemon.
//!
//! [`IncrementalProject`] caches each file's lowered IR so a rebuild re-parses and
//! re-lowers only the files that changed, then runs the whole-program resolve
//! over the cached set. This is the dev-mode counterpart to the one-shot
//! [`crate::module_loader::build_global`]; both share
//! [`crate::module_loader::resolve_merged`] for the merge/atomize/origins step, so
//! their output agrees.
//!
//! **Lifetime:** lowered IR borrows its source (`&'a str`). Each file's text is an `Arc<str>`,
//! held by the project's entry for the file and by every [`IncrementalBuild`] made while the file
//! was staged; the IR cached in the entry, and its clones in builds, borrow it as `'static`
//! ([`as_static`]). A text is freed when its entry has been replaced and every build that holds
//! it has been dropped, so no reference into one leaves this module as `'static`:
//! [`IncrementalProject::source`], [`IncrementalProject::passthrough`] and
//! [`IncrementalBuild::combined`] lend theirs for as long as the project or the build is
//! borrowed.
//!
//! **Cache validity:** a file's lowering depends only on (its own source, the
//! project-wide top-level identity set). Source changes mark a file stale; if the
//! global identity set changes (a top-level class added/removed/renamed — rare),
//! every file is conservatively re-lowered, since that can flip bare-nested
//! identity resolution. Ordinary value edits change one file's source and the name
//! set is unchanged, so only that file re-lowers.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::index::{self, Def, DefKind, FileIndex, VarDecl};
use crate::lower::{self, ResolvedComponent};
use crate::module_loader::{self, PassThrough, ResolvedImports, ThemeManifest};
use crate::references::References;
use crate::symbols::{self, FileSymbols, ProjectSymbols};
use crate::uses::Uses;
use crate::CCSSDocument;

/// `text` as `'static`, for IR that borrows it to be cached.
///
/// # Safety
///
/// The reference, and whatever holds it, must be dropped before the last clone of `text`: it's
/// kept only in the [`CachedFile`] that holds `text`, or in an [`IncrementalBuild`] that holds a
/// clone of it (its `texts`). An `Arc`'s text doesn't move while any clone of it is alive.
unsafe fn as_static(text: &Arc<str>) -> &'static str {
    // SAFETY: as the function's contract says.
    unsafe { &*Arc::as_ptr(text) }
}

fn hash_str(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

struct Lowered {
    components: Vec<ResolvedComponent<'static>>,
    passthrough: PassThrough<'static>,
    /// The file's `@inject` tokens: what theme sync routes ([`IncrementalProject::sync_themes`]).
    tokens: Vec<lower::InjectedToken>,
}

struct CachedFile {
    hash: u64,
    /// Top-level identity names declared in this file; refreshed on parse.
    top_level: HashSet<String>,
    /// Completion symbols declared in this file (custom props + theme axes).
    /// Refreshed on parse alongside `top_level`; consumed by [`IncrementalProject::symbols`].
    symbols: FileSymbols,
    /// Position- and value-aware index for this file (defs, refs, var values).
    /// Refreshed on parse; powers the language server's navigation/hover/diagnostics.
    index: FileIndex,
    /// Lowered IR (contextual `@compose` left unresolved). `None` ⇒ stale,
    /// re-lowered on the next `build`.
    lowered: Option<Lowered>,
    /// Its warnings ([`crate::checks`]), each a diagnostic ([`crate::diag`]); refreshed on parse.
    warnings: Vec<String>,
    /// The file's text, which `lowered` borrows ([`as_static`]). Declared last, so it's dropped
    /// after what borrows it.
    src: Arc<str>,
}

/// The result of an incremental [`IncrementalProject::build`]. Mirrors
/// [`crate::module_loader::GlobalBuild`] minus pass-through (held in the project;
/// read via [`IncrementalProject::passthrough`]). Its components are freshly cloned and
/// resolved, owned by the caller ([`Self::combined`]).
pub struct IncrementalBuild {
    /// The merged components, which borrow the texts of `texts` ([`as_static`]). Declared before
    /// `texts`, so they're dropped first.
    combined: Vec<ResolvedComponent<'static>>,
    /// Where the outside classes the project composes start in `combined`, after its own components
    /// ([`crate::outside`]).
    outside_from: usize,
    /// The text of every file staged when it was built: the components' text, kept while the
    /// build is, whatever the project stages after it. Held, never read.
    #[allow(dead_code)]
    texts: Vec<Arc<str>>,
    pub comp_file: Vec<PathBuf>,
    pub imports: ResolvedImports,
    pub file_origins: HashMap<PathBuf, Vec<PathBuf>>,
    pub theme_manifest: ThemeManifest,
    pub known_top_level: HashSet<String>,
}

impl IncrementalBuild {
    /// The merged, resolved components, lent for as long as the build is borrowed.
    pub fn combined(&self) -> &[ResolvedComponent<'_>] {
        &self.combined
    }

    /// The outside classes the project composes, the last of [`Self::combined`].
    pub fn outside(&self) -> &[ResolvedComponent<'_>] {
        &self.combined[self.outside_from..]
    }
}

/// In-memory project that re-lowers only changed files between builds.
#[derive(Default)]
pub struct IncrementalProject {
    files: HashMap<PathBuf, CachedFile>,
    last_known: HashSet<String>,
    /// Total per-file lowerings performed across all builds (for tests/metrics).
    lower_count: usize,
}

impl IncrementalProject {
    pub fn new() -> Self {
        Self::default()
    }

    /// Files lowered so far across every `build` — a single edit should bump this
    /// by one (the changed file), a top-level rename by the whole project.
    pub fn lower_count(&self) -> usize {
        self.lower_count
    }

    /// Source hash currently cached for `path`, if any (lets a caller skip
    /// `set_file` when a file's content is unchanged).
    pub fn hash_of(&self, path: &Path) -> Option<u64> {
        self.files.get(path).map(|c| c.hash)
    }

    /// Hash of an arbitrary source string, using the same function `set_file` uses.
    pub fn hash_source(s: &str) -> u64 {
        hash_str(s)
    }

    /// Stage a file's current source, refresh the file's top-level identity set, and mark its
    /// lowered IR stale. The text it replaces is freed once no build holds it. No-op when the
    /// content hash is unchanged. Returns a parse error without mutating the cache.
    pub fn set_file(&mut self, path: PathBuf, source: String) -> Result<(), Vec<String>> {
        let h = hash_str(&source);
        if self.files.get(&path).is_some_and(|c| c.hash == h) {
            return Ok(());
        }
        let src: Arc<str> = Arc::from(source);
        let doc = CCSSDocument::parse(&src)
            .map_err(|e| vec![crate::diag::parse_error(&path.display().to_string(), &e)])?;
        let top_level = lower::top_level_identities(&doc);
        let file_symbols = symbols::file_symbols(&src, &doc);
        let file_index = index::build(&src, &doc);
        let name = path.display().to_string();
        let warnings = doc
            .warnings
            .iter()
            .map(|(span, m)| crate::diag::at_offset(&name, &src, span.start, m))
            .collect();
        drop(doc);
        self.files.insert(
            path,
            CachedFile {
                hash: h,
                top_level,
                symbols: file_symbols,
                index: file_index,
                lowered: None,
                warnings,
                src,
            },
        );
        Ok(())
    }

    /// Drop a file from the project (e.g. it was deleted).
    pub fn remove_file(&mut self, path: &Path) {
        self.files.remove(path);
    }

    /// The project-wide completion symbol inventory — component names, declared
    /// custom properties, and theme axes/variants — unioned across all cached
    /// files, from the lists computed at parse time: no build or lowering is
    /// needed. For the language server.
    pub fn symbols(&self) -> ProjectSymbols {
        let components = self.files.values().flat_map(|c| c.top_level.iter());
        let files = self.files.values().map(|c| &c.symbols);
        symbols::merge(components, files)
    }

    /// The position-aware index for a single file (the open buffer), for
    /// `symbol_at` queries (hover, definition). `None` if the file isn't staged.
    pub fn file_index(&self, path: &Path) -> Option<&FileIndex> {
        self.files.get(path).map(|c| &c.index)
    }

    /// Every custom property declared anywhere in the project (names only). The
    /// undeclared-`var()` diagnostic checks usages against this set.
    pub fn declared_vars(&self) -> HashSet<String> {
        let mut out = HashSet::new();
        for c in self.files.values() {
            out.extend(c.index.declared.iter().cloned());
        }
        out
    }

    /// Every declaration of a custom property across the project, with the file each lives in —
    /// for hover and completion (per-variant values) and go-to-definition.
    pub fn var_declarations(&self) -> impl Iterator<Item = (&Path, &VarDecl)> {
        let files = self.files.iter();
        files.flat_map(|(path, c)| c.index.var_decls.iter().map(move |v| (path.as_path(), v)))
    }

    /// All component definitions with the given name, across the project — for
    /// go-to-definition / source-preview hover on a `@compose` token.
    pub fn component_definitions(&self, name: &str) -> Vec<(PathBuf, &Def)> {
        let mut out = Vec::new();
        for (path, c) in &self.files {
            for d in &c.index.defs {
                if d.kind == DefKind::Component && d.name == name {
                    out.push((path.clone(), d));
                }
            }
        }
        out
    }

    /// The source text of a file currently staged (for source-preview hovers).
    pub fn file_source(&self, path: &Path) -> Option<&str> {
        self.files.get(path).map(|c| &*c.src)
    }

    /// Every file currently in the project (for detecting deletions on a re-scan).
    pub fn cached_paths(&self) -> Vec<PathBuf> {
        self.files.keys().cloned().collect()
    }

    /// The warnings of `path` as staged, each a diagnostic ([`crate::diag`]).
    pub fn warnings(&self, path: &Path) -> &[String] {
        self.files.get(path).map_or(&[], |c| &c.warnings)
    }

    /// The theme tokens the file at `path` mints as staged, each with its `@inject` block, as
    /// [`Self::build`] lowers it: with the project's class names. Empty for a file not staged.
    pub fn injected(&self, path: &Path) -> Vec<lower::InjectedToken> {
        let Some(file) = self.files.get(path) else { return Vec::new() };
        let Ok(doc) = CCSSDocument::parse(&file.src) else { return Vec::new() };
        let known: HashSet<String> =
            self.files.values().flat_map(|c| c.top_level.iter().cloned()).collect();
        lower::injected(doc, &known)
    }

    /// The source of `path` as staged: what the spans of its components index.
    pub fn source(&self, path: &Path) -> Option<&str> {
        self.files.get(path).map(|c| &*c.src)
    }

    /// Pass-through blocks for `path` from the last build (`None` if absent / not
    /// yet built). Used by the emit step alongside the build's component slice.
    pub fn passthrough(&self, path: &Path) -> Option<&PassThrough<'_>> {
        self.files.get(path).and_then(|c| c.lowered.as_ref()).map(|l| &l.passthrough)
    }

    /// Theme sync from the project as `build` left it ([`crate::theme_sync::sync_lowered`]): the
    /// files whose theme or constants blocks change, with their new text. Nothing is written or
    /// staged; a caller that writes them stages them ([`Self::set_file`]) and builds again, which
    /// re-lowers only those files.
    pub fn sync_themes(
        &self,
        build: &IncrementalBuild,
        config: &crate::config::ThemeConfig,
    ) -> Result<crate::theme_sync::Synced, Vec<String>> {
        let mut paths: Vec<&PathBuf> = self.files.keys().collect();
        paths.sort();
        let files: Vec<(PathBuf, &str)> = paths
            .iter()
            .map(|p| ((*p).clone(), &*self.files[*p].src))
            .collect();
        let lowered: Vec<Option<&Lowered>> = paths
            .iter()
            .map(|p| self.files[*p].lowered.as_ref())
            .collect();
        let passthrough: Vec<Option<&PassThrough<'_>>> =
            lowered.iter().map(|l| l.map(|l| &l.passthrough)).collect();
        let tokens: Vec<lower::InjectedToken> = lowered
            .iter()
            .flatten()
            .flat_map(|l| l.tokens.iter().cloned())
            .collect();
        let components = build
            .combined()
            .iter()
            .map(|c| c.scoped_name.clone())
            .collect();
        crate::theme_sync::sync_lowered(&files, &passthrough, &tokens, &components, config)
    }

    /// Re-lower stale files and run the whole-program resolve over the cached set,
    /// producing the merged, atomized result. Re-lowers a file iff its source
    /// changed since the last build, or the project-wide identity set changed. `references_of` gives
    /// the reference sheets that govern a file, whose classes it can compose.
    pub fn build<'r>(
        &mut self,
        references_of: &dyn Fn(&Path) -> Option<&'r References>,
    ) -> Result<IncrementalBuild, Vec<String>> {
        self.build_used(references_of, &Uses::default())
    }

    /// [`Self::build`], for an app that puts its classes together as `uses` says.
    pub fn build_used<'r>(
        &mut self,
        references_of: &dyn Fn(&Path) -> Option<&'r References>,
        uses: &Uses,
    ) -> Result<IncrementalBuild, Vec<String>> {
        // 1. Project-wide top-level identity set, from the cached per-file sets.
        let mut known: HashSet<String> = HashSet::new();
        for cf in self.files.values() {
            known.extend(cf.top_level.iter().cloned());
        }
        let known_changed = known != self.last_known;

        // Deterministic order (sorted paths) so the merge matches build_global,
        // whose `walk_ccss` input is sorted.
        let mut paths: Vec<PathBuf> = self.files.keys().cloned().collect();
        paths.sort();

        // 2. Re-lower stale files (changed source) — or every file when the global
        //    name set changed, since that can flip bare-nested identity resolution.
        let mut errors: Vec<String> = Vec::new();
        for path in &paths {
            let need = self.files[path].lowered.is_none() || known_changed;
            if !need {
                continue;
            }
            // SAFETY: what borrows it is kept in this file's entry, beside `src`, and cloned only
            // into the build this returns, which holds a clone of every staged file's text.
            let src = unsafe { as_static(&self.files[path].src) };
            let mut doc = match CCSSDocument::parse(src) {
                Ok(d) => d,
                Err(e) => {
                    errors.push(crate::diag::parse_error(&path.display().to_string(), &e));
                    continue;
                }
            };
            // Pass-through blocks are emitted verbatim; take them before lower()
            // consumes the document.
            let passthrough = PassThrough {
                keyframes: std::mem::take(&mut doc.keyframes),
                media: std::mem::take(&mut doc.media),
                tokens: std::mem::take(&mut doc.tokens),
                constants: std::mem::take(&mut doc.constants),
                themes: std::mem::take(&mut doc.themes),
                css_rules: std::mem::take(&mut doc.css_rules),
                app_layer: std::mem::take(&mut doc.app_layer),
            };
            match lower::lower_deferred(doc, &known) {
                Ok((resolved, tokens)) => {
                    self.files.get_mut(path).unwrap().lowered = Some(Lowered {
                        components: resolved.components,
                        passthrough,
                        tokens,
                    });
                    self.lower_count += 1;
                }
                Err(errs) => errors.extend(crate::diag::lowering(
                    &path.display().to_string(),
                    src,
                    &errs,
                )),
            }
        }
        if !errors.is_empty() {
            errors.sort();
            errors.dedup();
            return Err(errors);
        }
        self.last_known = known.clone();

        // 3. Theme manifest (axis/variant → file; always-on @constants files).
        let mut theme_manifest = ThemeManifest::default();
        for path in &paths {
            let pt = &self.files[path].lowered.as_ref().unwrap().passthrough;
            for theme in &pt.themes {
                let variants = theme_manifest.axes.entry(theme.axis.to_string()).or_default();
                if let Some(prev) = variants.get(theme.variant) {
                    let message = module_loader::duplicate_theme_error(theme, prev, path);
                    let src = &self.files[path].src;
                    errors.push(crate::diag::at_offset(
                        &path.display().to_string(),
                        src,
                        theme.span.start,
                        &message,
                    ));
                    continue;
                }
                variants.insert(theme.variant.to_string(), path.clone());
            }
            if !pt.tokens.is_empty() || !pt.constants.is_empty() {
                theme_manifest.always_on.push(path.clone());
            }
        }
        if !errors.is_empty() {
            errors.sort();
            errors.dedup();
            return Err(errors);
        }

        // 4. Assemble the merged set, cloning cached IR (resolve_merged mutates it),
        //    with cross-file duplicate-class detection.
        let mut combined: Vec<ResolvedComponent<'static>> = Vec::new();
        let mut comp_file: Vec<PathBuf> = Vec::new();
        let mut name_to_idx: HashMap<String, usize> = HashMap::new();
        for path in &paths {
            let lowered = self.files[path].lowered.as_ref().unwrap();
            for comp in &lowered.components {
                if let Some(&prev) = name_to_idx.get(&comp.scoped_name) {
                    let declares =
                        |p: &PathBuf| self.files[p].top_level.contains(&comp.scoped_name);
                    let message = module_loader::duplicate_class_error(
                        &comp.scoped_name,
                        &comp_file[prev],
                        declares(&comp_file[prev]),
                        path,
                        declares(path),
                    );
                    let src = &self.files[path].src;
                    errors.push(crate::diag::at_offset(
                        &path.display().to_string(),
                        src,
                        comp.span.start,
                        &message,
                    ));
                    continue;
                }
                name_to_idx.insert(comp.scoped_name.clone(), combined.len());
                comp_file.push(path.clone());
                combined.push(comp.clone());
            }
        }
        if !errors.is_empty() {
            errors.sort();
            errors.dedup();
            return Err(errors);
        }

        // 5. Whole-program resolve — shared with build_global.
        let outside_from = combined.len();
        let source_of = |p: &Path| self.files.get(p).map(|f| &*f.src);
        let rest: Vec<(&Path, &PassThrough)> =
            paths.iter().map(|p| (p.as_path(), &self.files[p].lowered.as_ref().unwrap().passthrough)).collect();
        let (imports, file_origins) = module_loader::resolve_merged(
            &mut combined,
            &mut comp_file,
            &name_to_idx,
            &source_of,
            references_of,
            uses,
            &rest,
        )?;

        Ok(IncrementalBuild {
            combined,
            outside_from,
            texts: paths.iter().map(|p| Arc::clone(&self.files[p].src)).collect(),
            comp_file,
            imports,
            file_origins,
            theme_manifest,
            known_top_level: known,
        })
    }
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn p(name: &str) -> PathBuf {
        PathBuf::from(name)
    }

    /// Project with `files` staged + built. Returns the project for further edits.
    fn project(files: &[(&str, &str)]) -> IncrementalProject {
        let mut proj = IncrementalProject::new();
        for (n, s) in files {
            proj.set_file(p(n), s.to_string()).expect("set_file");
        }
        proj.build(&|_| None).expect("build");
        proj
    }

    // ── order-independent comparison helpers ────────────────────────────────────

    fn registry_sorted(imports: &ResolvedImports) -> BTreeMap<String, Vec<String>> {
        imports.registry.components.iter().map(|(k, v)| (k.to_string(), v.to_vec())).collect()
    }
    fn origins_sorted(o: &HashMap<PathBuf, Vec<PathBuf>>) -> BTreeMap<PathBuf, Vec<PathBuf>> {
        o.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }
    /// Resolved components keyed by scoped_name, each rendered via Debug (captures
    /// base props, variants, pseudo blocks, and contextual-compose-inlined rules).
    fn components_debug(combined: &[ResolvedComponent<'_>]) -> BTreeMap<String, String> {
        combined.iter().map(|c| (c.scoped_name.clone(), format!("{c:?}"))).collect()
    }

    // ── selective re-lower ──────────────────────────────────────────────────────

    #[test]
    fn build_lowers_every_file_initially() {
        let proj = project(&[(".a", ".a { color: red; }"), ("b", ".b { color: blue; }")]);
        assert_eq!(proj.lower_count(), 2);
    }

    #[test]
    fn value_edit_relowers_only_the_changed_file() {
        let mut proj = project(&[("a", ".a { color: red; }"), ("b", ".b { color: blue; }")]);
        let base = proj.lower_count();
        proj.set_file(p("a"), ".a { color: green; }".to_string()).unwrap();
        proj.build(&|_| None).unwrap();
        assert_eq!(proj.lower_count() - base, 1, "only the edited file should re-lower");
    }

    #[test]
    fn no_op_build_relowers_nothing() {
        let mut proj = project(&[("a", ".a { color: red; }"), ("b", ".b { color: blue; }")]);
        let base = proj.lower_count();
        proj.build(&|_| None).unwrap();
        assert_eq!(proj.lower_count() - base, 0, "an unchanged rebuild lowers nothing");
    }

    #[test]
    fn a_class_nested_in_two_files_and_declared_nowhere_asks_for_one() {
        let mut proj = IncrementalProject::new();
        proj.set_file(p("a"), ".a { .label { color: red; } }".to_string())
            .unwrap();
        proj.set_file(p("b"), ".b { .label { color: blue; } }".to_string())
            .unwrap();
        let errs = proj.build(&|_| None).err().expect("must error");
        assert!(
            errs.len() == 1 && errs[0].contains("class 'label' is styled nested in a and b"),
            "{errs:?}"
        );
        proj.set_file(p("c"), ".label { color: gray; }".to_string())
            .unwrap();
        proj.build(&|_| None).expect("declared once, nested twice");
    }

    #[test]
    fn top_level_name_change_relowers_all() {
        let mut proj = project(&[("a", ".a { color: red; }"), ("b", ".b { color: blue; }")]);
        let base = proj.lower_count();
        // Rename .a → .a2: changes the project-wide identity set, which can flip
        // bare-nested resolution in any file, so all files re-lower.
        proj.set_file(p("a"), ".a2 { color: red; }".to_string()).unwrap();
        proj.build(&|_| None).unwrap();
        assert_eq!(proj.lower_count() - base, 2, "a name-set change re-lowers all files");
    }

    #[test]
    fn removing_a_file_drops_it() {
        let mut proj = project(&[("a", ".a { color: red; }"), ("b", ".b { color: blue; }")]);
        proj.remove_file(&p("b"));
        let build = proj.build(&|_| None).unwrap();
        let names: Vec<&str> = build.combined().iter().map(|c| c.scoped_name.as_str()).collect();
        assert_eq!(names, vec!["a"]);
    }

    // ── a file's text: kept while something borrows it, and only then ───────────

    #[test]
    fn a_replaced_text_is_freed_once_no_build_holds_it() {
        let mut proj = project(&[("a", ".a { color: red; }")]);
        let first = Arc::downgrade(&proj.files[&p("a")].src);
        let build = proj.build(&|_| None).unwrap();
        proj.set_file(p("a"), ".a { color: green; }".to_string()).unwrap();
        assert!(first.upgrade().is_some(), "the build holds the text it was built from");
        drop(build);
        assert!(first.upgrade().is_none(), "freed with the last build that held it");
    }

    #[test]
    fn a_build_reads_its_own_text_after_the_file_is_replaced() {
        let mut proj = project(&[("a", ".a { color: red; }")]);
        let old = proj.build(&|_| None).unwrap();
        proj.set_file(p("a"), ".a { color: green; }".to_string()).unwrap();
        let new = proj.build(&|_| None).unwrap();
        let value = |b: &IncrementalBuild| format!("{:?}", b.combined()[0].base_properties);
        assert!(value(&old).contains("\"red\""), "{}", value(&old));
        assert!(value(&new).contains("\"green\""), "{}", value(&new));
    }

    // ── equivalence to the one-shot build_global ────────────────────────────────

    fn assert_matches_cold(files: &[(&str, &str)]) {
        let sources: Vec<(PathBuf, String)> =
            files.iter().map(|(n, s)| (p(n), s.to_string())).collect();
        let cold = module_loader::build_global(&sources, &References::default()).expect("cold build_global");
        let mut proj = project(files);
        let inc = proj.build(&|_| None).expect("incremental build");

        assert_eq!(
            registry_sorted(&cold.imports),
            registry_sorted(&inc.imports),
            "prod atom registry must match"
        );
        assert_eq!(
            origins_sorted(&cold.file_origins),
            origins_sorted(&inc.file_origins),
            "file origins must match"
        );
        assert_eq!(
            components_debug(&cold.combined),
            components_debug(inc.combined()),
            "resolved components must match"
        );
    }

    #[test]
    fn incremental_matches_cold_simple() {
        assert_matches_cold(&[
            ("a", ".a { color: red; padding: 4px; }"),
            ("b", ".b { display: flex; }"),
        ]);
    }

    #[test]
    fn incremental_matches_cold_cross_file_compose() {
        // identity compose + cross-file contextual compose — the cases the merged
        // resolve exists for.
        assert_matches_cold(&[
            ("ring", ".focus-ring { outline: 2px solid red; }"),
            ("button", ".button { @compose { focus-ring; } &[data-on] { @compose { focus-ring; } } }"),
        ]);
    }

    #[test]
    fn incremental_matches_cold_after_edits() {
        // Build, edit a couple files, rebuild — the cached/incremental result must
        // still equal a cold build of the final sources.
        let mut proj = IncrementalProject::new();
        proj.set_file(p("a"), ".a { color: red; }".to_string()).unwrap();
        proj.set_file(p("b"), ".b { color: blue; }".to_string()).unwrap();
        proj.build(&|_| None).unwrap();
        proj.set_file(p("a"), ".a { color: green; padding: 2px; }".to_string()).unwrap();
        proj.set_file(p("c"), ".c { gap: 8px; }".to_string()).unwrap();
        let inc = proj.build(&|_| None).unwrap();

        let final_files = [
            ("a", ".a { color: green; padding: 2px; }"),
            ("b", ".b { color: blue; }"),
            ("c", ".c { gap: 8px; }"),
        ];
        let sources: Vec<(PathBuf, String)> =
            final_files.iter().map(|(n, s)| (p(n), s.to_string())).collect();
        let cold = module_loader::build_global(&sources, &References::default()).expect("cold");

        assert_eq!(registry_sorted(&cold.imports), registry_sorted(&inc.imports));
        assert_eq!(origins_sorted(&cold.file_origins), origins_sorted(&inc.file_origins));
        assert_eq!(components_debug(&cold.combined), components_debug(inc.combined()));
    }
}
