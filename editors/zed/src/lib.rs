//! Finds the project's ccss compiler, which Zed runs as the language server.

use zed_extension_api::{
    self as zed, Command, EnvVars, LanguageServerId, Result, Worktree, process,
};

/// Prints the path of the compiler installed in the project at the folder it's given.
const INSTALLED: &str = include_str!("installed.mjs");

struct Ccss;

impl zed::Extension for Ccss {
    fn new() -> Self {
        Self
    }

    /// The compiler the Vite plugin runs: the one `CCSS_BINARY` names, the one installed, then
    /// `ccss` on `PATH`. Before asking, Zed takes the one in its setting `lsp.ccss.binary`.
    fn language_server_command(
        &mut self,
        _: &LanguageServerId,
        worktree: &Worktree,
    ) -> Result<Command> {
        let env = worktree.shell_env();
        let named = env
            .iter()
            .find(|(name, path)| name == "CCSS_BINARY" && !path.is_empty());
        let command = named
            .map(|(_, path)| path.clone())
            .or_else(|| installed(&worktree.root_path(), &env))
            .or_else(|| worktree.which("ccss"))
            .ok_or("no ccss compiler: install @ccss-lang/vite-plugin in the project, or put ccss on PATH")?;
        Ok(Command {
            command,
            args: vec!["--lsp".into()],
            env,
        })
    }
}

/// None too if there's no Node to look with: a project with the package installed has one.
fn installed(root: &str, env: &EnvVars) -> Option<String> {
    let output = process::Command::new("node")
        .args(["--input-type=module", "--eval", INSTALLED, root])
        .envs(env.clone())
        .output()
        .ok()?;
    let path = String::from_utf8(output.stdout).ok()?;
    (output.status == Some(0) && !path.is_empty()).then_some(path)
}

zed::register_extension!(Ccss);
