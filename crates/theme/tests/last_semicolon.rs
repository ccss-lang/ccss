//! A block's last declaration may leave out its `;`, as in CSS. The cases are the compiler's
//! (compiler/tests/fixtures/last-semicolon), which lang-ccss's tests read too: each reads here, and
//! the theme blocks' declarations hold their values.

use ccss_theme::Sheet;

const CASES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../compiler/tests/fixtures/last-semicolon"
);

#[test]
fn each_case_reads_and_the_theme_blocks_hold_their_values() {
    let mut paths: Vec<_> = std::fs::read_dir(CASES)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "ccss"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty());
    for path in &paths {
        let text = std::fs::read_to_string(path).unwrap();
        Sheet::parse(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    }

    let text = std::fs::read_to_string(format!("{CASES}/theme.ccss")).unwrap();
    let sheet = Sheet::parse(&text).unwrap();
    assert_eq!(sheet.get("palette", "dark", "--fg"), Some("white"));
    assert_eq!(sheet.get("palette", "light", "--fg"), Some("black"));
    let constants: Vec<(&str, &str)> = sheet
        .block("palette", None)
        .unwrap()
        .decls
        .iter()
        .map(|d| (d.name.as_str(), d.value.as_str()))
        .collect();
    assert_eq!(constants, [("--radius", "4px")]);
}
