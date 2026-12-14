use std::path::Path;

use anyhow::{Context, Result, ensure};

use crate::shell::Shell;

// Exclude conventional outputs at any depth only when Agora selects new files.
// An explicit index or commit always wins.
const GENERATED: &[&str] = &[
    ".cache/**",
    "__pycache__/**",
    ".pytest_cache/**",
    ".mypy_cache/**",
    ".ruff_cache/**",
    ".venv/**",
    ".tox/**",
    "node_modules/**",
    ".next/**",
    ".nuxt/**",
    ".turbo/**",
    ".parcel-cache/**",
    ".gradle/**",
    ".zig-cache/**",
    "zig-out/**",
    "_build/**",
    "coverage/**",
    ".dart_tool/**",
    ".build/**",
    "CMakeFiles/**",
    "target/**",
    "build/**",
    "dist/**",
    "*.py[co]",
    "*.class",
    "*.jar",
    "*.beam",
    "*.rlib",
    "*.pdb",
    "*.o",
    "*.obj",
    "*.a",
    "*.so",
    "*.dll",
    "*.dylib",
    "*.exe",
    "*.tsbuildinfo",
];

async fn excluding_outputs(shell: &Shell, dir: &Path, command: &[&str]) -> Result<String> {
    let exclusions: Vec<_> =
        GENERATED.iter().map(|pattern| format!(":(exclude,glob)**/{pattern}")).collect();
    let mut args = command.to_vec();
    args.extend(["--", "."]);
    args.extend(exclusions.iter().map(String::as_str));
    shell.git(dir, &args).await
}

pub(super) async fn stage(shell: &Shell, dir: &Path) -> Result<()> {
    excluding_outputs(shell, dir, &["add", "--all"])
        .await
        .context("could not stage the worker's changes")?;
    // The project may already track files under an excluded path.
    shell.git(dir, &["add", "--update"]).await.context("could not stage tracked changes")?;
    Ok(())
}

#[derive(Debug, Default)]
pub(super) struct Changes {
    pub files: usize,
    pub outputs_only: bool,
}

impl Changes {
    pub fn needs_commit(&self) -> bool {
        self.files > 0 && !self.outputs_only
    }
}

pub(super) async fn inspect(shell: &Shell, dir: &Path) -> Result<Changes> {
    let args = ["status", "--porcelain", "--untracked-files=all"];
    let status = shell.git(dir, &args).await?;
    let files = status.lines().count();
    // Staged and tracked changes always count, even under a generated path.
    if files == 0 || !status.lines().all(|line| line.starts_with("?? ")) {
        return Ok(Changes { files, outputs_only: false });
    }
    let others = ["ls-files", "--others", "--exclude-standard", "-z"];
    let remaining = excluding_outputs(shell, dir, &others).await?;
    ensure!(remaining.is_empty() || remaining.ends_with('\0'), "incomplete Git path list");
    Ok(Changes { files, outputs_only: remaining.is_empty() })
}
