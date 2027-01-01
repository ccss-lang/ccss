//! Canonical paths, each resolved once per build, and the package a folder is in ([`package`]), read
//! once per build too.
//!
//! A build keys its files by canonical path ([`std::fs::canonicalize`]), and asks for the same
//! paths again and again: a job's file, then the loader's key for it, then each folder an import
//! specifier is computed from. Each `fs::canonicalize` is glibc's `realpath`, which calls
//! `readlink` on every prefix of the path, each walking from `/`: on an application of 213 files a
//! production `--build` made 619 calls and 5,281 `readlink`s, and the deeper the checkout, the
//! more (8,361 for the same files under a worktree, 7 ms of the build).
//!
//! Within a build ([`build`], [`within_build`]), [`canonicalize`] keeps what it resolved, and resolves a path from its
//! parent's: the parent's canonical path, joined with the last part, after one `lstat` of the
//! path says that part isn't a symlink. That is `realpath`'s answer, since `realpath` changes a
//! path only at a symlink, a `.` or a `..`: a symlink is resolved by `fs::canonicalize` itself, and
//! a relative path or one with a `.` or `..` part goes to `fs::canonicalize` whole. A missing path
//! fails at its `lstat` with the error `realpath` gives. Outside a build (the language server, a
//! test) it is `fs::canonicalize`, unchanged.
//!
//! What is kept lasts for one build, so a daemon resolves each request's paths afresh: a folder
//! renamed or linked between two saves is seen at the next.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

thread_local! {
    /// The build running on this thread; `None` outside one.
    static BUILD: RefCell<Option<Kept>> = const { RefCell::new(None) };
}

/// What a build keeps, and how many [`within_build`] calls are open on it.
#[derive(Default)]
struct Kept {
    open: usize,
    canonical: HashMap<PathBuf, PathBuf>,
    packages: HashMap<PathBuf, Option<Arc<Package>>>,
}

/// A folder whose `package.json` has a `name`.
#[derive(Debug, PartialEq, Eq)]
pub struct Package {
    pub folder: PathBuf,
    pub name: String,
}

/// An open build ([`build`]): what [`canonicalize`] resolves on this thread is kept until the last
/// open one is dropped.
pub struct Build(());

impl Drop for Build {
    fn drop(&mut self) {
        BUILD.with(|b| {
            let mut b = b.borrow_mut();
            if let Some(kept) = b.as_mut() {
                kept.open -= 1;
                if kept.open == 0 {
                    *b = None;
                }
            }
        });
    }
}

/// Open a build on this thread, until the value returned is dropped. A build opened within one
/// shares its paths.
pub fn build() -> Build {
    BUILD.with(|b| b.borrow_mut().get_or_insert_default().open += 1);
    Build(())
}

/// Run `f` as one build ([`build`]), closed when `f` returns or unwinds.
pub fn within_build<T>(f: impl FnOnce() -> T) -> T {
    let _build = build();
    f()
}

/// `path` with every symlink, `.` and `..` resolved, as [`std::fs::canonicalize`] gives it; within
/// a build ([`within_build`]), each path resolved once.
pub fn canonicalize(path: &Path) -> io::Result<PathBuf> {
    BUILD.with(|b| match b.borrow_mut().as_mut() {
        Some(kept) => resolve(path, &mut kept.canonical),
        None => std::fs::canonicalize(path),
    })
}

/// The package `folder`, a canonical path, is in: that of the nearest `package.json` with a `name`, at
/// or above it. Within a build, each folder is looked in once.
pub fn package(folder: &Path) -> Option<Arc<Package>> {
    BUILD.with(|b| match b.borrow_mut().as_mut() {
        Some(kept) => package_in(folder, &mut kept.packages),
        None => package_in(folder, &mut HashMap::new()),
    })
}

fn package_in(folder: &Path, kept: &mut HashMap<PathBuf, Option<Arc<Package>>>) -> Option<Arc<Package>> {
    if let Some(package) = kept.get(folder) {
        return package.clone();
    }
    let own = || {
        let text = std::fs::read_to_string(folder.join("package.json")).ok()?;
        let name = serde_json::from_str::<serde_json::Value>(&text).ok()?["name"].as_str()?.to_string();
        Some(Arc::new(Package { folder: folder.to_path_buf(), name }))
    };
    let package = own().or_else(|| package_in(folder.parent()?, kept));
    kept.insert(folder.to_path_buf(), package.clone());
    package
}

fn resolve(path: &Path, kept: &mut HashMap<PathBuf, PathBuf>) -> io::Result<PathBuf> {
    if let Some(canonical) = kept.get(path) {
        return Ok(canonical.clone());
    }
    let canonical = match (plain(path), path.parent(), path.file_name()) {
        (true, Some(parent), Some(name)) => {
            if std::fs::symlink_metadata(path)?.file_type().is_symlink() {
                std::fs::canonicalize(path)?
            } else {
                resolve(parent, kept)?.join(name)
            }
        }
        // `/`, a relative path, or one with a `.` or `..` part.
        _ => std::fs::canonicalize(path)?,
    };
    kept.insert(path.to_path_buf(), canonical.clone());
    Ok(canonical)
}

/// Whether `path` is absolute, UTF-8 and has no `.` or `..` part: one whose parent, as
/// [`Path::parent`] cuts it, is the folder `realpath` would walk through.
fn plain(path: &Path) -> bool {
    path.is_absolute() && path.to_str().is_some_and(|s| s.split('/').all(|part| part != "." && part != ".."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ccss_paths_{name}_{}", std::process::id()));
        fs::remove_dir_all(&dir).ok();
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Within a build, every path resolves as `fs::canonicalize` resolves it: through a linked
    /// folder, a linked file, a link to a link, a `.` or `..`, a doubled or trailing `/`, a
    /// relative path; and a missing path, or one through a file, fails as it does.
    #[cfg(unix)]
    #[test]
    fn within_a_build_a_path_resolves_as_realpath_resolves_it() {
        use std::os::unix::fs::symlink;
        let dir = temp_dir("realpath");
        fs::create_dir_all(dir.join("real/sub")).unwrap();
        fs::write(dir.join("real/sub/a.ccss"), "").unwrap();
        fs::write(dir.join("real/b.ccss"), "").unwrap();
        symlink(dir.join("real"), dir.join("linked")).unwrap();
        symlink(dir.join("real/b.ccss"), dir.join("real/sub/to-b.ccss")).unwrap();
        symlink(dir.join("linked"), dir.join("link-to-link")).unwrap();
        symlink("../b.ccss", dir.join("real/sub/relative-to-b.ccss")).unwrap();
        let d = dir.display();
        let paths: Vec<PathBuf> = [
            format!("{d}/real/sub/a.ccss"),
            format!("{d}/linked/sub/a.ccss"),
            format!("{d}/link-to-link/sub/a.ccss"),
            format!("{d}/real/sub/to-b.ccss"),
            format!("{d}/linked/sub/relative-to-b.ccss"),
            format!("{d}/real/sub/../b.ccss"),
            format!("{d}/real/./sub/a.ccss"),
            format!("{d}//real//sub/a.ccss"),
            format!("{d}/real/sub/"),
            format!("{d}/real/missing.ccss"),
            format!("{d}/real/b.ccss/inside"),
            format!("{d}/missing/a.ccss"),
            "/".to_string(),
            // Relative to the package's folder, where cargo runs tests.
            "Cargo.toml".to_string(),
            "src/../Cargo.toml".to_string(),
        ]
        .into_iter()
        .map(PathBuf::from)
        .collect();
        within_build(|| {
            for _ in 0..2 {
                for path in &paths {
                    let ours = canonicalize(path).map_err(|e| e.kind());
                    let realpath = fs::canonicalize(path).map_err(|e| e.kind());
                    assert_eq!(ours, realpath, "{}", path.display());
                }
            }
        });
    }

    /// What a build kept is gone when it ends: a folder linked elsewhere between two builds
    /// resolves to its new target in the second.
    #[cfg(unix)]
    #[test]
    fn a_build_keeps_nothing_for_the_next() {
        use std::os::unix::fs::symlink;
        let dir = temp_dir("next");
        for target in ["one", "two"] {
            fs::create_dir_all(dir.join(target)).unwrap();
            fs::write(dir.join(target).join("a.ccss"), "").unwrap();
        }
        let path = dir.join("current/a.ccss");
        symlink(dir.join("one"), dir.join("current")).unwrap();
        let first = within_build(|| within_build(|| canonicalize(&path)).and_then(|_| canonicalize(&path)));
        assert_eq!(first.unwrap(), fs::canonicalize(dir.join("one/a.ccss")).unwrap());
        fs::remove_file(dir.join("current")).unwrap();
        symlink(dir.join("two"), dir.join("current")).unwrap();
        let second = within_build(|| canonicalize(&path)).unwrap();
        assert_eq!(second, fs::canonicalize(dir.join("two/a.ccss")).unwrap());
        assert!(BUILD.with(|b| b.borrow().is_none()));
    }
}
