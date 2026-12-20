//! Standing in for the orchestrator's engine. When a turn fails before using a tool and
//! the engine check (the one behind `GET /api/engines`) confirms that the selected engine
//! is signed out or missing, the turn runs on another engine that is signed in. The
//! operator is told once, and once more when the selected engine is ready and takes over
//! again. Nothing is carried in an engine's session: each side starts from saved state.

use tokio::sync::watch;

use super::{Choice, tell_operator};
use crate::daemon::Ctx;
use crate::engines::{self, Availability, Detection};
use crate::tau::Done;

/// The choice that runs the orchestrator's turns while `for_engine` cannot.
#[derive(Debug, Clone)]
pub(super) struct Standby {
    pub for_engine: String,
    pub choice: Choice,
}

/// What a turn runs with. While another engine stands in, the selected one is checked
/// first and takes over again as soon as it is ready.
pub(super) async fn before_turn(ctx: &Ctx, selected: Choice) -> Choice {
    let standby = ctx.session.lock().expect("session lock").standby.clone();
    let Some(standby) = standby else { return selected };
    let back = if standby.for_engine != selected.engine {
        // The operator selected another engine: that choice is theirs, with nothing to say.
        true
    } else {
        let ready = check(ctx).await.is_some_and(|found| state(&found, &selected.engine).0);
        if ready {
            let Choice { engine, model, effort } = &selected;
            tell_operator(
                ctx,
                &format!(
                    "{engine} is ready again, so the orchestrator is back on it ({model}, \
                     {effort} effort). It starts from the same saved state and memory."
                ),
            );
        }
        ready
    };
    if !back {
        return standby.choice;
    }
    ctx.session.lock().expect("session lock").standby = None;
    selected
}

/// After a turn on the selected engine failed before using a tool: the choice to run it
/// with instead, when the engine check confirms that the selected engine is out and
/// another one is ready. When it is out and nothing can take over, `done` says so.
pub(super) async fn after_failure(ctx: &Ctx, selected: &Choice, done: &mut Done) -> Option<Choice> {
    if ctx.session.lock().expect("session lock").standby.is_some() {
        return None;
    }
    let found = check(ctx).await?;
    let (_, out) = state(&found, &selected.engine);
    let why_out = out?;
    let Some(choice) = stand_in(&found, selected) else {
        let failure = done.error.take().unwrap_or_else(|| done.status.clone());
        done.error = Some(format!(
            "{failure}. No other engine is signed in and has a model listed by `tau models`, \
             so none could take over"
        ));
        return None;
    };
    let Choice { engine, model, effort } = &choice;
    tell_operator(
        ctx,
        &format!(
            "The orchestrator's engine {} is not available: {why_out} Until it is ready \
             again, the orchestrator runs on {engine} ({model}, {effort} effort), from the \
             same saved state and memory. Aeon checks before each turn and switches back by \
             itself.",
            selected.engine
        ),
    );
    let standby = Standby { for_engine: selected.engine.clone(), choice: choice.clone() };
    ctx.session.lock().expect("session lock").standby = Some(standby);
    Some(choice)
}

/// A check of its own, so the answer is never an older one. `None` when the daemon is
/// stopping or the check cannot be made: then nothing changes.
async fn check(ctx: &Ctx) -> Option<Detection> {
    let path = match super::agent_path(ctx) {
        Ok(path) => path,
        Err(err) => {
            eprintln!("aeon: could not check the engines for the orchestrator: {err:#}");
            return None;
        }
    };
    let mut stopped: watch::Receiver<bool> = ctx.stopped.clone();
    tokio::select! {
        found = engines::detect(&ctx.tau, &path) => Some(found),
        _ = stopped.wait_for(|stop| *stop) => None,
    }
}

/// Whether `engine` is confirmed ready, and why it is out when the check confirmed that it
/// is signed out or missing. An inconclusive check is neither: it decides nothing.
fn state(found: &Detection, engine: &str) -> (bool, Option<String>) {
    let Some(entry) = found.engines.iter().find(|entry| entry.id == engine) else {
        return (false, None);
    };
    match entry.state {
        Availability::Ready => (true, None),
        Availability::NotSignedIn | Availability::NotInstalled => {
            let why = entry.reason.clone().unwrap_or_else(|| "It cannot run.".into());
            (false, Some(why))
        }
        Availability::Unknown => (false, None),
    }
}

/// The first other engine that is ready, with the first model `tau models` lists for it.
/// The effort stays when that engine lists it; otherwise its highest one is used.
fn stand_in(found: &Detection, selected: &Choice) -> Option<Choice> {
    found.engines.iter().find_map(|entry| {
        if entry.id == selected.engine || entry.state != Availability::Ready {
            return None;
        }
        let model = entry.models.first()?;
        let same = entry.efforts.iter().find(|effort| **effort == selected.effort);
        let effort = same.or(entry.efforts.last())?;
        Some(Choice { engine: entry.id.into(), model: model.clone(), effort: effort.clone() })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engines::Engine;

    fn entry(id: &'static str, state: Availability, models: &[&str], efforts: &[&str]) -> Engine {
        let reason = (state != Availability::Ready).then(|| format!("{id} is out."));
        let owned = |list: &[&str]| list.iter().map(|text| text.to_string()).collect();
        Engine { id, state, reason, models: owned(models), efforts: owned(efforts) }
    }

    fn choice(engine: &str, model: &str, effort: &str) -> Choice {
        Choice { engine: engine.into(), model: model.into(), effort: effort.into() }
    }

    #[test]
    fn the_first_ready_engine_stands_in_with_its_first_model() {
        let levels = ["low", "high", "xhigh"];
        let found = Detection {
            engines: vec![
                entry("claude-code", Availability::NotSignedIn, &["opus"], &["high", "max"]),
                entry("codex", Availability::Ready, &["gpt-a", "gpt-b"], &levels),
                entry("agy", Availability::Ready, &["gemini-a"], &levels),
            ],
            catalog_error: None,
        };
        assert_eq!(state(&found, "claude-code"), (false, Some("claude-code is out.".into())));
        assert_eq!(state(&found, "codex"), (true, None));
        let kept = stand_in(&found, &choice("claude-code", "opus", "high")).unwrap();
        assert_eq!(kept, choice("codex", "gpt-a", "high"));
        // An effort the other engine does not list becomes its highest one.
        let highest = stand_in(&found, &choice("claude-code", "opus", "max")).unwrap();
        assert_eq!(highest, choice("codex", "gpt-a", "xhigh"));
        // The engine that is out never stands in for itself.
        let other = stand_in(&found, &choice("codex", "gpt-a", "low")).unwrap();
        assert_eq!(other.engine, "agy");
    }

    #[test]
    fn an_inconclusive_check_or_a_missing_model_list_decides_nothing() {
        let found = Detection {
            engines: vec![
                entry("claude-code", Availability::Unknown, &["opus"], &["high"]),
                entry("codex", Availability::Ready, &[], &[]),
                entry("agy", Availability::NotInstalled, &["gemini-a"], &["high"]),
            ],
            catalog_error: Some("`tau models` exited with 2".into()),
        };
        // Unknown is not a confirmed outage, so nothing stands in for it.
        assert_eq!(state(&found, "claude-code"), (false, None));
        assert_eq!(state(&found, "nowhere"), (false, None));
        // Ready without a listed model cannot be run, and a missing engine is not ready.
        assert_eq!(stand_in(&found, &choice("claude-code", "opus", "high")), None);
    }
}
