//! How often guards miss a pair because its two blocks set one longhand under two names: over every
//! .ccss file under a directory, the pairs `guards::name_overlaps` finds, and those where the
//! component's state order goes against the cascade.
//!
//! usage: cargo run --release --example guard-overlaps -- <dir>
use ccss_compiler::{guards, lower, CCSSDocument};
use std::path::Path;

fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir).expect("read dir").flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|e| e == "ccss") {
            out.push(p);
        }
    }
}

fn main() {
    let dir = std::env::args().nth(1).expect("usage: guard-overlaps <dir>");
    let mut files = Vec::new();
    walk(Path::new(&dir), &mut files);
    let (mut comps, mut pairs, mut against, mut failed, mut blocks, mut short) = (0, 0, 0, 0, 0, 0);
    for f in &files {
        let src = std::fs::read_to_string(f).expect("read");
        let Ok(doc) = CCSSDocument::parse(&src) else {
            failed += 1;
            continue;
        };
        let Ok(resolved) = lower::lower(doc) else {
            failed += 1;
            continue;
        };
        for c in &resolved.components {
            let (b, s) = guards::state_blocks_with_shorthands(c);
            blocks += b;
            short += s;
            let found = guards::name_overlaps(c);
            if !found.is_empty() {
                comps += 1;
            }
            for (what, against_cascade) in found {
                pairs += 1;
                if against_cascade {
                    against += 1;
                }
                println!("  {}{}: {what}", if against_cascade { "AGAINST " } else { "" }, f.display());
            }
        }
    }
    println!(
        "{dir}: {} files ({failed} not lowered), {blocks} state blocks, {short} setting a shorthand; {pairs} pairs in {comps} components set one longhand under two names; {against} where the order goes against the cascade",
        files.len()
    );
}
