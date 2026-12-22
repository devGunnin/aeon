//! Standing in for the orchestrator's engine. When a turn fails before using a tool and
//! the engine check (the one behind `GET /api/engines`) confirms that its engine is signed
//! out or missing, the turn runs on another engine that is signed in. The operator is told
//! once per change, and once more when the selected engine is ready and takes over again.
//! Nothing is carried in an engine's session: each side starts from saved state.

use tokio::sync::watch;

use super::{Choice, tell_operator};
use crate::daemon::Ctx;
use crate::engines::{self, Availability, Detection, Engine};
use crate::tau::Done;

/// The choice that runs the orchestrator's turns while `for_engine` cannot.
#[derive(Debug, Clone)]
pub(super) struct Standby {
    pub for_engine: String,
    pub choice: Choice,
}

/// What a turn runs with. While another engine stands in, the engines are checked first:
/// the selected one takes over again as soon as it is ready, and a stand-in that is out
/// itself hands over to any other engine that is ready.
pub(super) async fn before_turn(ctx: &Ctx, selected: &Choice) -> Choice {
    let standby = ctx.session.lock().expect("session lock").standby.clone();
    let Some(standby) = standby else { return selected.clone() };
    if standby.for_engine != selected.engine {
        // The operator selected another engine: that choice is theirs, with nothing to say.
        ctx.session.lock().expect("session lock").standby = None;
        return selected.clone();
    }
    let Some(found) = check(ctx).await else { return standby.choice };
    match next(&found, selected, &standby.choice, &[]) {
        Next::Run(choice) => apply(ctx, selected, &standby.choice, choice),
        Next::Stay | Next::Nobody(_) => standby.choice,
    }
}

/// After a turn on `failed` ended before using a tool: the choice to run it with instead,
/// when the engine check confirms that its engine is out and another one is ready that
/// this turn has not `tried`. Never one it tried, so a turn runs on each engine at most
/// once, however often a login comes and goes. When nothing can take over, `done` says so.
pub(super) async fn after_failure(
    ctx: &Ctx,
    selected: &Choice,
    failed: &Choice,
    tried: &[String],
    done: &mut Done,
) -> Option<Choice> {
    let found = check(ctx).await?;
    match next(&found, selected, failed, tried) {
        Next::Run(choice) => Some(apply(ctx, selected, failed, choice)),
        Next::Stay => None,
        Next::Nobody(_) => {
            let failure = done.error.take().unwrap_or_else(|| done.status.clone());
            let why = if found.engines.iter().any(|entry| entry.state == Availability::Ready) {
                "found no engine signed in that this turn had not already tried"
            } else {
                "found no other engine signed in"
            };
            done.error =
                Some(format!("{failure}. The engine check {why}, so none could take over"));
            None
        }
    }
}

/// Records who runs the turns from now on and tells the operator, once per change.
fn apply(ctx: &Ctx, selected: &Choice, from: &Choice, to: Run) -> Choice {
    let Run { choice, because } = to;
    let Choice { engine, model, effort } = &choice;
    let first = &selected.engine;
    let (standby, text) = if choice.engine == selected.engine {
        let text = format!(
            "{engine} is ready again, so the orchestrator is back on it ({model}, {effort} \
             effort). It starts from the same saved state and memory."
        );
        (None, text)
    } else {
        let whose = if from.engine == *first { "engine" } else { "stand-in engine" };
        let text = format!(
            "The orchestrator's {whose} {} is not available: {because} Until {first} is ready \
             again, the orchestrator runs on {engine} ({model}, {effort} effort), from the \
             same saved state and memory. Aeon checks before each turn and switches back by \
             itself.",
            from.engine
        );
        (Some(Standby { for_engine: first.clone(), choice: choice.clone() }), text)
    };
    tell_operator(ctx, &text);
    ctx.session.lock().expect("session lock").standby = standby;
    choice
}

/// Check sign-ins afresh, using the latest available effort suggestions. `None` when the daemon is
/// stopping or the check cannot be made: then nothing changes.
async fn check(ctx: &Ctx) -> Option<Detection> {
    let path = match super::agent_path(ctx) {
        Ok(path) => path,
        Err(err) => {
            eprintln!("aeon: could not check the engines for the orchestrator: {err:#}");
            return None;
        }
    };
    let models = async { Ok(ctx.session.lock().expect("session lock").latest_catalog().clone()) };
    let mut stopped: watch::Receiver<bool> = ctx.stopped.clone();
    tokio::select! {
        found = engines::detect(models, &path) => Some(found),
        _ = stopped.wait_for(|stop| *stop) => None,
    }
}

/// The choice to move to, with why the current engine is out (empty when moving back).
#[derive(Debug, PartialEq)]
struct Run {
    choice: Choice,
    because: String,
}

#[derive(Debug, PartialEq)]
enum Next {
    /// Nothing is confirmed that would change who runs the turns.
    Stay,
    Run(Run),
    /// The current engine is out, for this reason, and no engine is ready.
    Nobody(String),
}

/// Who runs the turns, given the check: the selected engine whenever it is ready, else
/// the current one unless it is confirmed out, else the first other engine that is ready.
/// An engine the turn already `tried` is passed over, even when it looks ready again.
fn next(found: &Detection, selected: &Choice, current: &Choice, tried: &[String]) -> Next {
    let entry = |engine: &str| found.engines.iter().find(|entry| entry.id == engine);
    let untried = |engine: &str| !tried.iter().any(|done| done == engine);
    let ready = |engine: &str| {
        untried(engine) && entry(engine).is_some_and(|e| e.state == Availability::Ready)
    };
    if current.engine != selected.engine && ready(&selected.engine) {
        return Next::Run(Run { choice: selected.clone(), because: String::new() });
    }
    // An inconclusive check is no outage: it decides nothing.
    let out = entry(&current.engine).filter(|entry| {
        matches!(entry.state, Availability::NotSignedIn | Availability::NotInstalled)
    });
    let Some(out) = out else { return Next::Stay };
    let because = out.reason.clone().unwrap_or_else(|| "It cannot run.".into());
    let other = found
        .engines
        .iter()
        .find(|entry| ready(entry.id) && entry.id != current.engine && entry.id != selected.engine);
    match other {
        Some(entry) => Next::Run(Run { choice: stand_in(entry, &selected.effort), because }),
        None => Next::Nobody(because),
    }
}

/// The general-purpose model of each engine, for an orchestrator that has to move there
/// without anyone choosing: Claude Code's alias for its largest model, and for the others
/// the model named first in Tau's own list and examples.
const GENERAL: [(&str, &str); 3] =
    [("claude-code", "opus"), ("codex", "gpt-6.3-astra"), ("agy", "gemini-4-neon")];

/// Efforts from least to most, as the engines name them.
const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// What `engine` runs the orchestrator with: its general-purpose model, at the wanted
/// effort or the closest one the engine lists.
fn stand_in(engine: &Engine, wanted: &str) -> Choice {
    let model = GENERAL.iter().find(|(id, _)| *id == engine.id).expect("every engine has one").1;
    Choice { engine: engine.id.into(), model: model.into(), effort: closest(engine, wanted) }
}

/// `wanted` when the engine lists it or lists nothing. Else the listed effort nearest to
/// it, the lower of two equally near; a name outside the scale counts as `high`.
fn closest(engine: &Engine, wanted: &str) -> String {
    if engine.efforts.is_empty() || engine.efforts.iter().any(|effort| effort == wanted) {
        return wanted.to_owned();
    }
    let rank = |effort: &str| EFFORTS.iter().position(|known| *known == effort);
    let target = rank(wanted).unwrap_or(2) as i64;
    let ranked = engine.efforts.iter().filter_map(|effort| Some((rank(effort)? as i64, effort)));
    let nearest = ranked.min_by_key(|(at, _)| ((at - target).abs(), *at));
    nearest.map_or_else(|| engine.efforts[engine.efforts.len() - 1].clone(), |(_, e)| e.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &'static str, state: Availability, efforts: &[&str]) -> Engine {
        let reason = (state != Availability::Ready).then(|| format!("{id} is out."));
        let efforts = efforts.iter().map(|text| text.to_string()).collect();
        Engine { id, state, reason, models: vec![], efforts }
    }

    fn choice(engine: &str, model: &str, effort: &str) -> Choice {
        Choice { engine: engine.into(), model: model.into(), effort: effort.into() }
    }

    fn found(states: [Availability; 3]) -> Detection {
        let [claude, codex, agy] = states;
        let levels = ["low", "medium", "high", "xhigh"];
        Detection {
            engines: vec![
                entry("claude-code", claude, &["low", "medium", "high", "xhigh", "max"]),
                entry("codex", codex, &levels),
                entry("agy", agy, &levels),
            ],
            // The stand-in's model does not depend on `tau models` having answered.
            catalog_error: Some("`tau models` exited with 2".into()),
        }
    }

    fn run(engine: &str, model: &str, effort: &str, because: &str) -> Next {
        Next::Run(Run { choice: choice(engine, model, effort), because: because.into() })
    }

    use Availability::{NotInstalled, NotSignedIn, Ready, Unknown};

    #[test]
    fn the_first_ready_engine_stands_in_with_its_general_model() {
        let selected = choice("claude-code", "opus", "high");
        let check = found([NotSignedIn, Ready, Ready]);
        assert_eq!(
            next(&check, &selected, &selected, &[]),
            run("codex", "gpt-6.3-astra", "high", "claude-code is out.")
        );
        // An effort the other engine does not list becomes the closest one it has.
        let most = choice("claude-code", "opus", "max");
        assert_eq!(
            next(&check, &most, &most, &[]),
            run("codex", "gpt-6.3-astra", "xhigh", "claude-code is out.")
        );
        let selected = choice("codex", "gpt-6.2-sol", "medium");
        assert_eq!(
            next(&found([Ready, NotInstalled, Ready]), &selected, &selected, &[]),
            run("claude-code", "opus", "medium", "codex is out.")
        );
    }

    #[test]
    fn a_stand_in_that_is_out_hands_over_to_any_other_ready_engine() {
        let selected = choice("claude-code", "opus", "high");
        let codex = choice("codex", "gpt-6.3-astra", "high");
        assert_eq!(
            next(&found([NotSignedIn, NotSignedIn, Ready]), &selected, &codex, &[]),
            run("agy", "gemini-4-neon", "high", "codex is out.")
        );
        // The selected engine comes first whenever it is ready, whatever the stand-in is.
        for stand_in in [Ready, NotSignedIn, Unknown] {
            let back = next(&found([Ready, stand_in, Ready]), &selected, &codex, &[]);
            assert_eq!(back, run("claude-code", "opus", "high", ""));
        }
        assert_eq!(
            next(&found([NotSignedIn, NotSignedIn, NotInstalled]), &selected, &codex, &[]),
            Next::Nobody("codex is out.".into())
        );
    }

    /// Review #683: a login that comes and goes within a turn must not use up the turn
    /// while an engine it has not tried is ready.
    #[test]
    fn an_engine_the_turn_tried_is_passed_over_for_one_it_has_not() {
        let selected = choice("claude-code", "opus", "high");
        let codex = choice("codex", "gpt-6.3-astra", "high");
        let tried = ["claude-code".to_string(), "codex".to_string()];
        // Claude looks ready again after failing this turn: agy, untried, goes first.
        assert_eq!(
            next(&found([Ready, NotSignedIn, Ready]), &selected, &codex, &tried),
            run("agy", "gemini-4-neon", "high", "codex is out.")
        );
        // With nothing untried ready, the turn ends rather than going round again.
        assert_eq!(
            next(&found([Ready, NotSignedIn, NotSignedIn]), &selected, &codex, &tried),
            Next::Nobody("codex is out.".into())
        );
        // A turn that started on the stand-in may still go back to the selected engine.
        assert_eq!(
            next(&found([Ready, NotSignedIn, Ready]), &selected, &codex, &tried[1..]),
            run("claude-code", "opus", "high", "")
        );
    }

    #[test]
    fn an_inconclusive_check_decides_nothing() {
        let selected = choice("claude-code", "opus", "high");
        let codex = choice("codex", "gpt-6.3-astra", "high");
        // Unknown is not a confirmed outage, and an engine that is not confirmed ready
        // takes nothing over.
        assert_eq!(next(&found([Unknown, Ready, Ready]), &selected, &selected, &[]), Next::Stay);
        assert_eq!(next(&found([Unknown, Ready, Ready]), &selected, &codex, &[]), Next::Stay);
        assert_eq!(next(&found([NotSignedIn, Unknown, Ready]), &selected, &codex, &[]), Next::Stay);
        assert_eq!(
            next(&found([NotSignedIn, Unknown, Unknown]), &selected, &selected, &[]),
            Next::Nobody("claude-code is out.".into())
        );
    }

    #[test]
    fn an_unlisted_effort_becomes_the_closest_listed_one() {
        let engine = |efforts: &[&str]| entry("codex", Ready, efforts);
        let levels = engine(&["low", "medium", "high", "xhigh"]);
        assert_eq!(closest(&levels, "max"), "xhigh");
        assert_eq!(closest(&levels, "medium"), "medium");
        assert_eq!(closest(&engine(&["low", "high"]), "medium"), "low", "the lower of two");
        assert_eq!(closest(&engine(&["low", "max"]), "xhigh"), "max");
        assert_eq!(closest(&engine(&["low", "medium", "xhigh"]), "ultra"), "medium");
        assert_eq!(closest(&engine(&[]), "ultra"), "ultra", "nothing listed: as given");
        assert_eq!(closest(&engine(&["deep", "deeper"]), "high"), "deeper");
    }
}
