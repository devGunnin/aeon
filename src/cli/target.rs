use std::path::Path;

use anyhow::{Context, Result, ensure};

use crate::model::NewItem;
use crate::shell::Shell;
use crate::ship;
use crate::store::Store;

pub(super) async fn resolve(store: &Store, item: &mut NewItem) -> Result<()> {
    let Some(target) = item.onto.as_deref() else { return Ok(()) };
    ensure!(item.stack_on.is_none(), "use --stack or --onto, not both");
    let repo = store.repo(&item.repo)?;
    let dir = Path::new(&repo.path);
    let shell = Shell::default();
    if let Some(number) = target.strip_prefix('#') {
        let number = number
            .parse::<i64>()
            .ok()
            .filter(|n| *n > 0 && number.bytes().all(|c| c.is_ascii_digit()))
            .with_context(|| format!("--onto `{target}` is no pull request number"))?;
        let (branch, pr) = ship::select_pull_request(&shell, dir, number).await?;
        ensure!(branch != repo.base, "--onto {target} would work on the base branch `{branch}`");
        item.onto = Some(branch);
        item.onto_pr = Some(pr);
        return Ok(());
    }

    ensure!(target != repo.base, "--onto cannot work on the base branch `{target}`");
    let name =
        shell.git(dir, &["check-ref-format", "--branch", target]).await.with_context(|| {
            format!("invalid --onto target `{target}`: use a branch, #PR or commit SHA")
        })?;
    ensure!(name == target, "--onto needs a literal branch name, got `{target}`");

    let head = format!("refs/heads/{target}");
    let tracking = format!("refs/remotes/origin/{target}");
    let refs = shell.git(dir, &["for-each-ref", "--format=%(refname)", &head, &tracking]).await?;
    if refs.lines().any(|name| name == head || name == tracking)
        || store.reserves_generated_branch(&repo.name, target)?
    {
        return Ok(());
    }
    if let Some(sha) = local_commit(&shell, dir, target).await? {
        item.onto_commit = Some(sha);
        item.onto = None;
        return Ok(());
    }
    if shell.git(dir, &["remote"]).await?.lines().any(|name| name == "origin") {
        let remote = shell
            .git(dir, &["ls-remote", "--heads", "origin", &head])
            .await
            .with_context(|| {
                format!(
                    "no local branch or commit matches --onto `{target}`; could not check origin"
                )
            })?;
        if remote.lines().any(|line| line.split_once('\t').is_some_and(|(_, name)| name == head)) {
            return Ok(());
        }
    }
    anyhow::bail!(
        "unknown --onto target `{target}`: use an existing branch, #PR or an unambiguous commit SHA available in {}",
        repo.name
    )
}

async fn local_commit(shell: &Shell, dir: &Path, target: &str) -> Result<Option<String>> {
    if !(4..=64).contains(&target.len()) || !target.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Ok(None);
    }
    // Resolve only object IDs. A tag with the same spelling is a different target.
    let objects = shell.git(dir, &["rev-parse", &format!("--disambiguate={target}")]).await?;
    let mut matches = objects.lines();
    let Some(sha) = matches.next() else { return Ok(None) };
    if matches.next().is_some() {
        return Ok(None);
    }
    ensure!(
        matches!(sha.len(), 40 | 64) && sha.starts_with(&target.to_ascii_lowercase()),
        "Git returned an invalid object ID `{sha}` for `{target}`"
    );
    let kind = shell.git(dir, &["cat-file", "-t", sha]).await?;
    Ok((kind == "commit").then(|| sha.to_owned()))
}
