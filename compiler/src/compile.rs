use lightningcss::stylesheet::{ParserOptions, PrinterOptions, StyleSheet};
use lightningcss::targets::{Browsers, Targets};

pub struct CompileOptions {
    pub minify: bool,
    pub targets: Option<Browsers>,
}

pub struct CompileResult {
    pub css: String,
    pub warnings: Vec<String>,
}

pub fn compile_css(raw_css: &str, opts: CompileOptions) -> Result<CompileResult, String> {
    let stylesheet = StyleSheet::parse(raw_css, ParserOptions::default()).map_err(in_css)?;

    let result = stylesheet
        .to_css(PrinterOptions {
            minify: opts.minify,
            targets: Targets { browsers: opts.targets, ..Default::default() },
            ..Default::default()
        })
        .map_err(in_css)?;

    Ok(CompileResult { css: result.code, warnings: vec![] })
}

/// A lightningcss error, said with its place in the CSS ccss wrote, so it isn't read as a place
/// in the source: lightningcss names no file there, and counts lines from 0 (columns from 1).
fn in_css<T: std::fmt::Display>(e: lightningcss::error::Error<T>) -> String {
    match e.loc {
        Some(loc) => format!(
            "{}, in the CSS ccss wrote, line {} column {}",
            e.kind,
            loc.line + 1,
            loc.column
        ),
        None => format!("{}, in the CSS ccss wrote", e.kind),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_is_said_at_its_place_in_the_css_ccss_wrote() {
        let err = compile_css(
            ".a { color: red }\n.b:: c { color: red }",
            CompileOptions {
                minify: true,
                targets: None,
            },
        )
        .err()
        .expect("an error");
        assert_eq!(
            err,
            "Invalid token in pseudo element: WhiteSpace(\" \"), in the CSS ccss wrote, line 2 column 6"
        );
    }

    #[test]
    fn test_compile_valid_css() {
        let result = compile_css(
            ".foo { color: red; }",
            CompileOptions { minify: false, targets: None },
        )
        .expect("should compile without error");

        assert!(!result.css.is_empty(), "css output should be non-empty");
    }

    // Lightning CSS (alpha.71, targets=None) accepts @media nested inside a selector
    // and PRESERVES the nested form — it does NOT hoist it.  Pre-hoisted @media is
    // also accepted and preserved.  They are therefore hoisted explicitly before emitting,
    // so dev mode (no Lightning pass) and prod mode produce consistent output.

    #[test]
    fn lightningcss_accepts_prehoisted_media() {
        // Pre-hoisted form: the standard @media { .sel { } } the compiler emits.
        // Lightning normalises the condition but keeps the structure.
        let css = "@media (min-width: 769px) {\n  .nav {\n    max-width: 100px;\n  }\n}\n";
        let result = compile_css(css, CompileOptions { minify: true, targets: None })
            .expect("pre-hoisted @media must compile");
        // Condition is normalised; selector and value are preserved.
        assert!(result.css.contains("769px"), "condition must survive");
        assert!(result.css.contains(".nav"), "selector must survive");
        assert!(result.css.contains("max-width"), "property must survive");
    }
}
