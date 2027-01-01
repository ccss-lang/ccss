//! Reference sheets: the CSS files a project's `ccss.json` names under `references`
//! ([`Reference`]), which declare custom properties set outside its `.ccss` files, by a library's
//! script or the app's own. ccss reads them for the names they declare, as it reads a `.ccss` file
//! ([`crate::index::declarations`]: `--x:`, and `@property --x`), and for the classes a `@compose`
//! names ([`References::class`]), and never writes the sheets out. The language server also shows
//! what each custom property is set to ([`Sheet::declarations`]).
//!
//! A generator's sheet (`ccss.json`'s `generators`) is read as any other. The generator itself, such
//! as the Vite plugin's for Tailwind, runs elsewhere and leaves the sheet at [`generated_path`].
//!
//! Reading one runs nothing: a reference is a `.css` file, found by its path or by a package path
//! in `node_modules`, and read as text; a pinned one's package is known by its `package.json`'s
//! `version`, read as JSON.
//!
//! The project's names ([`Declared`]) are every name its `.ccss` files declare and every name its
//! reference sheets declare. A `var()` naming none of them is an error, in the build and in the
//! language server alike ([`crate::index::unknown_var`]).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::SystemTime;

use crate::config::Reference;
use crate::index::VarDecl;
use crate::outside::{Class, Classes, Shown};

/// A reference sheet as read.
#[derive(Debug)]
pub struct Sheet {
    /// What the `ccss.json` calls it (`tailwindcss/theme.css`), or `tailwind (generated)` for the
    /// generator `tailwind`'s.
    pub name: String,
    /// The file itself, its links followed, for the editor to open.
    pub path: PathBuf,
    pub text: String,
    declarations: OnceLock<Vec<VarDecl>>,
}

impl Sheet {
    /// Each custom property it declares, with its value ([`crate::index::sheet_declarations`]).
    /// Read when first asked for: a build asks only for the names ([`References::names`]).
    pub fn declarations(&self) -> &[VarDecl] {
        self.declarations
            .get_or_init(|| crate::index::sheet_declarations(&self.text, &self.name))
    }

    /// The package it's a file of, with the version installed (`some-ui 2.1.0`); `None` for a file of
    /// the project's own and for a generator's.
    pub fn package(&self) -> Option<String> {
        if in_project(&self.name) || self.name.ends_with(GENERATED) {
            return None;
        }
        let parts = if self.name.starts_with('@') { 2 } else { 1 };
        let package = self.name.split('/').take(parts).collect::<Vec<_>>().join("/");
        // As deep in the package as the reference says it is.
        let depth = self.name.split('/').count() - parts;
        let folder = self.path.ancestors().nth(depth)?;
        let manifest = std::fs::read_to_string(folder.join("package.json")).ok()?;
        let version = crate::config::package_version(&manifest)?;
        Some(format!("{package} {version}"))
    }
}

/// What a project's reference sheets declare, and what was said reading them.
#[derive(Debug, Default)]
pub struct References {
    /// Every custom property the sheets declare.
    pub names: HashSet<String>,
    /// Each sheet that could be read, once, in the order named.
    pub sheets: Vec<Sheet>,
    /// The classes of [`Self::sheets`], read when one is first asked for ([`Self::classes`]).
    classes: OnceLock<Classes>,
    /// Each generator the `ccss.json` names, with where the list of its names is
    /// ([`crate::names`]), if it has been written.
    pub generators: Vec<(String, PathBuf)>,
    /// Each file read, with its time of last change then: the `ccss.json`, each sheet, and each
    /// pinned package's `package.json` (`None` where there was none), so the sheets are read
    /// again only when one of these has changed ([`Self::stale`]).
    pub read: Vec<(PathBuf, Option<SystemTime>)>,
    /// What stops the sheets being read: the `ccss.json`'s errors, or a sheet that isn't a `.css`
    /// file, can't be found, can't be read or hasn't been generated. Each a diagnostic said of the `ccss.json`
    /// ([`crate::diag::whole`]).
    pub errors: Vec<String>,
    /// Each pinned sheet whose package's installed version is none of the versions it was
    /// written for, or isn't installed: a diagnostic said of the `ccss.json`.
    pub warnings: Vec<String>,
}

impl References {
    /// The reference sheets of the `ccss.json` at `config`: every name they declare, and what was
    /// said reading them. Read alone, as [`crate::config::Resolution::from_json`] reads the mode:
    /// an error in another of its keys doesn't hide them.
    pub fn read(config: &Path) -> References {
        let mut out = References::default();
        out.read.push((config.to_path_buf(), changed(config)));
        let name = config.display().to_string();
        let text = match std::fs::read_to_string(config) {
            Ok(text) => text,
            Err(e) => {
                out.errors.push(crate::diag::whole(&name, &e.to_string()));
                return out;
            }
        };
        match Reference::list_from_json(&text) {
            Ok(references) => out.read_sheets(config, &references),
            Err(e) => out.errors.push(crate::diag::whole(&name, &e.message)),
        }
        out
    }

    fn read_sheets(&mut self, config: &Path, references: &[Reference]) {
        let name = config.display().to_string();
        let folder = config.parent().unwrap_or(Path::new("."));
        for reference in references {
            let generated = reference.generated.then(|| generated_path(folder, &reference.sheet));
            if let Some(Ok(sheet) | Err(sheet)) = &generated {
                let list = sheet.with_extension("names.json");
                self.generators.push((reference.sheet.clone(), list));
            }
            let found = match generated {
                Some(path) => path.map_err(|path| {
                    // Its coming is a change ([`Self::stale`]).
                    self.read.push((path, None));
                    format!(
                        "the generator '{0}' has written no sheet yet: a Vite build, the dev server \
                         or `ccss-types` writes it",
                        reference.sheet
                    )
                }),
                None => sheet_path(folder, &reference.sheet),
            };
            match found {
                Ok(path) => {
                    self.read.push((path.clone(), changed(&path)));
                    match std::fs::read_to_string(&path) {
                        Ok(text) => {
                            self.names.extend(crate::index::declarations(&text));
                            let path = std::fs::canonicalize(&path).unwrap_or(path);
                            if !self.sheets.iter().any(|sheet| sheet.path == path) {
                                let name = match reference.generated {
                                    true => format!("{}{GENERATED}", reference.sheet),
                                    false => reference.sheet.clone(),
                                };
                                let declarations = OnceLock::new();
                                self.sheets.push(Sheet { name, path, text, declarations });
                            }
                        }
                        Err(e) => self.errors.push(crate::diag::whole(
                            &name,
                            &format!("the reference '{}' can't be read: {e}", reference.sheet),
                        )),
                    }
                }
                Err(message) => self.errors.push(crate::diag::whole(&name, &message)),
            }
            let Some(pin) = &reference.pin else { continue };
            let manifest = package_manifest(folder, &pin.package);
            self.read.push((manifest.clone(), changed(&manifest)));
            let versions = pin.versions.join(" or ");
            let written = format!("'{}' was written for {} {versions}", reference.sheet, pin.package);
            let installed = std::fs::read_to_string(&manifest).ok();
            let message = match installed.as_deref().map(crate::config::package_version) {
                None => Some(format!("{written}, which isn't installed")),
                Some(None) => Some(format!(
                    "{written}; {} names no version",
                    manifest.display()
                )),
                Some(Some(version)) if !pin.holds(&version) => {
                    Some(format!("{written}; {version} is installed"))
                }
                Some(Some(_)) => None,
            };
            if let Some(message) = message {
                self.warnings.push(crate::diag::whole(&name, &message));
            }
        }
    }

    /// The class `name` of the sheets, for a `@compose` that names it; `None` where no sheet has one.
    pub fn class(&self, name: &str) -> Option<Class<'_>> {
        self.classes().class(name, &self.sheets)
    }

    /// What the editor shows of the class `name` of the sheets.
    pub fn shown(&self, name: &str) -> Option<Shown<'_>> {
        self.classes().shown(name, &self.sheets)
    }

    /// The name of each class of the sheets, in no order.
    pub fn class_names(&self) -> impl Iterator<Item = &str> {
        self.classes().names()
    }

    fn classes(&self) -> &Classes {
        let texts = || self.sheets.iter().map(|sheet| sheet.text.as_str());
        self.classes.get_or_init(|| Classes::of(texts()))
    }

    /// Whether a file [`Self::read`] read has changed since, or come or gone: then the sheets
    /// need reading again.
    pub fn stale(&self) -> bool {
        self.read.iter().any(|(path, when)| changed(path) != *when)
    }
}

/// What follows a generator's name in its [`Sheet::name`].
const GENERATED: &str = " (generated)";

/// Whether the reference `sheet` is a path from the `ccss.json`'s folder, and not a package's file.
fn in_project(sheet: &str) -> bool {
    sheet.starts_with("./") || sheet.starts_with("../") || sheet.starts_with('/')
}

/// A file's time of last change, `None` where it has none (it doesn't exist).
pub fn changed(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Where the reference `sheet` of the `ccss.json` in `folder` is: from `folder` when it starts
/// `./`, `../` or `/`; else a package path, in the nearest `node_modules` above `folder` that has
/// it. It must be a `.css` file. The error says why it isn't found.
fn sheet_path(folder: &Path, sheet: &str) -> Result<PathBuf, String> {
    if !sheet.ends_with(".css") {
        return Err(format!(
            "the reference '{sheet}' isn't a .css file: a reference sheet is CSS, read for the \
             custom properties it declares"
        ));
    }
    if in_project(sheet) {
        let path = folder.join(sheet);
        return match path.is_file() {
            true => Ok(path),
            false => Err(format!("the reference '{sheet}' isn't a file ({})", path.display())),
        };
    }
    folder
        .ancestors()
        .map(|dir| dir.join("node_modules").join(sheet))
        .find(|path| path.is_file())
        .ok_or_else(|| {
            format!(
                "the reference '{sheet}' is in no node_modules folder above {}: a path from \
                 ccss.json's folder starts './'",
                folder.display()
            )
        })
}

/// Where the generator `name` of the `ccss.json` in `folder` writes its sheet: in the plugin's cache
/// under the nearest `node_modules` above `folder` (`folder`'s own, where there is none). The Vite
/// plugin works out the same path (`generatedFolder` in its `tailwind.ts`). `Err` holds the path when no
/// file is there.
pub fn generated_path(folder: &Path, name: &str) -> Result<PathBuf, PathBuf> {
    let modules = folder
        .ancestors()
        .map(|dir| dir.join("node_modules"))
        .find(|dir| dir.is_dir())
        .unwrap_or_else(|| folder.join("node_modules"));
    let path = modules.join(".cache/vite-plugin-ccss/generated").join(format!("{name}.css"));
    match path.is_file() {
        true => Ok(path),
        false => Err(path),
    }
}

/// The `package.json` of `package` as Node would find it from `folder`: in the nearest
/// `node_modules` above it that has the package; where none has it, the nearest's, which doesn't
/// exist (so its coming is seen as a change, [`References::stale`]).
fn package_manifest(folder: &Path, package: &str) -> PathBuf {
    let at = |dir: &Path| dir.join("node_modules").join(package).join("package.json");
    folder
        .ancestors()
        .map(at)
        .find(|path| path.is_file())
        .unwrap_or_else(|| at(folder))
}

/// The `ccss.json` that governs `path` (a file, or a folder of sources): in its folder, or else
/// the nearest folder above it that has one, as the language server finds it for each file.
pub fn nearest_config(path: &Path) -> Option<PathBuf> {
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let start = if path.is_dir() { path.as_path() } else { path.parent()? };
    start.ancestors().map(|dir| dir.join("ccss.json")).find(|config| config.is_file())
}

/// Every `.ccss` file under `root`, sorted, leaving out `node_modules` and hidden folders: a
/// project's sheets, when a compile has no list of them ([`Declared::of_project`]), and the
/// language server's workspace.
pub fn project_sheets(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            // The folder's listing says what an entry is, but for a link, without asking for each file.
            if entry.file_type().is_ok_and(|t| t.is_dir() || t.is_symlink() && path.is_dir()) {
                if name != "node_modules" && !name.starts_with('.') {
                    stack.push(path);
                }
            } else if name.ends_with(".ccss") {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// The custom properties a project declares, for the `var()` check: its `.ccss` files' and its
/// reference sheets'.
#[derive(Debug, Default)]
pub struct Declared {
    set: HashSet<String>,
}

impl Declared {
    pub fn new(set: HashSet<String>) -> Declared {
        Declared { set }
    }

    /// The names the `.ccss` files `sources` declare ([`crate::index::declarations`]), and
    /// `references`'.
    pub fn of_sources<'s>(
        sources: impl IntoIterator<Item = &'s str>,
        references: &References,
    ) -> Declared {
        let mut set = references.names.clone();
        for src in sources {
            set.extend(crate::index::declarations(src));
        }
        Declared { set }
    }

    /// The names the project at `root` declares, read from disk: every `.ccss` file under it
    /// ([`project_sheets`]) and `references`'. A file that can't be read declares nothing; its
    /// compile says why.
    pub fn of_project(root: &Path, references: &References) -> Declared {
        let texts: Vec<String> = project_sheets(root)
            .iter()
            .filter_map(|path| std::fs::read_to_string(path).ok())
            .collect();
        Declared::of_sources(texts.iter().map(String::as_str), references)
    }

    /// Each `var()` of `src` naming a custom property not declared, at its name, with what to say
    /// of it ([`crate::index::unknown_var`]).
    pub fn check(&self, src: &str) -> Vec<(crate::ast::Span, String)> {
        let found = crate::index::undeclared_vars(src, &self.set, &[]);
        if found.is_empty() {
            return found;
        }
        // Only now, with a name to suggest a replacement for: the names in order.
        let mut names: Vec<&str> = self.set.iter().map(String::as_str).collect();
        names.sort_unstable();
        crate::index::undeclared_vars(src, &self.set, &names)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(label: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ccss-references-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// A package's sheet says the package and the version installed; the project's own says neither.
    #[test]
    fn a_sheet_says_the_package_its_from() {
        let d = dir("package");
        let config = r#"{ "references": ["./own.css", "ui/dist/a.css", "@org/ui/b.css", "bare/c.css"] }"#;
        write(&d.join("ccss.json"), config);
        write(&d.join("own.css"), "");
        write(&d.join("package.json"), r#"{ "name": "app", "version": "9.9.9" }"#);
        write(&d.join("node_modules/ui/dist/a.css"), "");
        // One with no version, as a folder of modules can have, isn't the package's.
        write(&d.join("node_modules/ui/dist/package.json"), r#"{ "type": "module" }"#);
        write(&d.join("node_modules/ui/package.json"), r#"{ "version": "1.2.3" }"#);
        write(&d.join("node_modules/@org/ui/b.css"), "");
        write(&d.join("node_modules/@org/ui/package.json"), r#"{ "version": "4.5.6" }"#);
        write(&d.join("node_modules/bare/c.css"), "");
        let refs = References::read(&d.join("ccss.json"));
        let said: Vec<_> = refs.sheets.iter().map(|sheet| sheet.package()).collect();
        assert_eq!(said, [None, Some("ui 1.2.3".into()), Some("@org/ui 4.5.6".into()), None]);
    }

    /// A sheet by path and one by package path are read for their names; a pinned sheet whose
    /// package is at one of its versions says nothing.
    #[test]
    fn reads_the_names_of_every_sheet() {
        let d = dir("read");
        write(&d.join("app/outside.css"), "@property --set-by-script {}\n");
        write(&d.join("node_modules/lib/vars.css"), ":root { --lib-a: 1px; }\n");
        write(&d.join("app/kb.css"), "@property --kb-x, --kb-y {}\n");
        write(&d.join("node_modules/kb/package.json"), r#"{ "name": "kb", "version": "0.13.11" }"#);
        write(
            &d.join("app/ccss.json"),
            r#"{ "references": ["./outside.css", "lib/vars.css",
                { "sheet": "./kb.css", "package": "kb", "versions": ["0.13"] }] }"#,
        );
        let refs = References::read(&d.join("app/ccss.json"));
        assert_eq!((refs.errors.len(), refs.warnings.len()), (0, 0), "{refs:?}");
        let mut names: Vec<&str> = refs.names.iter().map(String::as_str).collect();
        names.sort();
        assert_eq!(names, ["--kb-x", "--kb-y", "--lib-a", "--set-by-script"]);
        assert!(!refs.stale());
        write(&d.join("node_modules/lib/vars.css"), ":root { --lib-b: 1px; }\n");
        // A change within the file system's time resolution may not show; set it apart.
        let later = SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(d.join("node_modules/lib/vars.css"))
            .unwrap()
            .set_modified(later)
            .unwrap();
        assert!(refs.stale());
    }

    /// A pinned sheet's package at another version, or not installed, is one warning naming the
    /// package and both versions; the sheet's names are still read.
    #[test]
    fn a_pin_outside_the_installed_version_is_one_warning() {
        let d = dir("pin");
        write(&d.join("kb.css"), "@property --kb-x {}\n");
        write(&d.join("node_modules/kb/package.json"), r#"{ "version": "0.14.2" }"#);
        write(
            &d.join("ccss.json"),
            r#"{ "references": [{ "sheet": "./kb.css", "package": "kb", "versions": ["0.13", "0.15"] },
                { "sheet": "./kb.css", "package": "gone", "versions": ["1"] }] }"#,
        );
        let refs = References::read(&d.join("ccss.json"));
        let config = d.join("ccss.json").display().to_string();
        assert_eq!(
            refs.warnings,
            [
                format!("{config}: './kb.css' was written for kb 0.13 or 0.15; 0.14.2 is installed"),
                format!("{config}: './kb.css' was written for gone 1, which isn't installed"),
            ]
        );
        assert!(refs.errors.is_empty() && refs.names.contains("--kb-x"));
    }

    /// A generator's sheet is read from the nearest `node_modules`'s cache. Until it's written
    /// that's an error, and its coming makes what was read stale.
    #[test]
    fn a_generators_sheet_is_read_once_it_is_written() {
        let d = dir("generated");
        write(&d.join("app/src/ccss.json"), r#"{ "generators": { "tailwind": { "entry": "./app.css" } } }"#);
        std::fs::create_dir_all(d.join("app/node_modules")).unwrap();
        let config = d.join("app/src/ccss.json");
        let refs = References::read(&config);
        assert_eq!(
            refs.errors,
            [format!(
                "{}: the generator 'tailwind' has written no sheet yet: a Vite build, the dev server or \
                 `ccss-types` writes it",
                config.display()
            )]
        );
        assert!(refs.sheets.is_empty() && !refs.stale());
        let sheet = d.join("app/node_modules/.cache/vite-plugin-ccss/generated/tailwind.css");
        write(&sheet, ":root { --color-brand: red; }\n.p-2 { padding: 2px; }\n");
        assert!(refs.stale());
        let refs = References::read(&config);
        assert!(refs.errors.is_empty(), "{:?}", refs.errors);
        assert!(refs.names.contains("--color-brand"));
        assert_eq!(refs.sheets[0].name, "tailwind (generated)");
        assert_eq!(refs.sheets[0].path, std::fs::canonicalize(&sheet).unwrap());
        // With no `node_modules` above, it's in one beside the `ccss.json`.
        assert_eq!(generated_path(Path::new("/none/src"), "x"), Err(PathBuf::from("/none/src/node_modules/.cache/vite-plugin-ccss/generated/x.css")));
    }

    /// A reference that isn't CSS, or isn't found, is an error that says why; nothing is run.
    #[test]
    fn a_reference_not_found_or_not_css_is_an_error() {
        let d = dir("errors");
        write(&d.join("plugin.js"), "throw new Error('run')\n");
        write(
            &d.join("ccss.json"),
            r#"{ "references": ["./plugin.js", "./missing.css", "nolib/vars.css"] }"#,
        );
        let refs = References::read(&d.join("ccss.json"));
        let said: Vec<&str> =
            refs.errors.iter().map(|e| e.split_once(": ").unwrap().1).collect();
        assert_eq!(said.len(), 3, "{said:?}");
        assert!(said[0].starts_with("the reference './plugin.js' isn't a .css file"), "{}", said[0]);
        assert!(said[1].starts_with("the reference './missing.css' isn't a file"), "{}", said[1]);
        assert!(said[2].starts_with("the reference 'nolib/vars.css' is in no node_modules"), "{}", said[2]);
        write(&d.join("ccss.json"), r#"{ "references": "./x.css" }"#);
        let refs = References::read(&d.join("ccss.json"));
        assert!(refs.errors[0].contains("'references' must be a list"), "{:?}", refs.errors);
    }

    /// The `ccss.json` of a file or a folder is its folder's or the nearest above's.
    #[test]
    fn the_nearest_config_governs() {
        let d = dir("nearest");
        write(&d.join("ccss.json"), "{}");
        write(&d.join("src/a/b.ccss"), ".b {}");
        write(&d.join("src/node_modules/x/y.ccss"), ".y {}");
        write(&d.join("src/.cache/z.ccss"), ".z {}");
        let root = std::fs::canonicalize(&d).unwrap();
        assert_eq!(nearest_config(&d.join("src/a/b.ccss")), Some(root.join("ccss.json")));
        assert_eq!(nearest_config(&d.join("src")), Some(root.join("ccss.json")));
        assert_eq!(project_sheets(&d), [d.join("src/a/b.ccss")]);
    }

    /// The check reports each `var()` declared in no sheet and no reference, with the nearest name.
    #[test]
    fn the_check_reads_sheets_and_references() {
        let refs = References { names: ["--kb-x".to_string()].into(), ..Default::default() };
        let declared = Declared::of_sources([":root { --accent: red; }", "@property --opt {}"], &refs);
        let src = ".a { color: var(--accent); width: var(--opt, 1px); top: var(--kb-x); left: var(--kb-y); }";
        let found = declared.check(src);
        assert_eq!(found.len(), 1);
        assert_eq!(&src[found[0].0.start..found[0].0.end], "--kb-y");
        assert!(found[0].1.contains("did you mean `--kb-x`?"), "{}", found[0].1);
    }
}
