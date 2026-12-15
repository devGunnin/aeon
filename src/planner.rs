//! The queue's planner: a pure function from the queue's state to decisions. It reads no
//! clock, file or database, so every rule is tested by handing it a state.

use std::collections::{HashMap, HashSet};

use crate::model::{Item, ItemState};

#[derive(Debug, Clone, PartialEq)]
pub struct PlanItem {
    pub id: i64,
    pub state: ItemState,
    pub priority: i64,
    pub depends_on: Vec<i64>,
    pub heavy: bool,
    /// Items with the same lock never run together: they write the same branch.
    pub lock: Option<String>,
    /// The open card whose answer it needs before it starts.
    pub held_by: Option<i64>,
}

impl PlanItem {
    pub fn of(item: &Item) -> PlanItem {
        let branch = item.onto.as_deref().or(item.branch.as_deref());
        PlanItem {
            id: item.id,
            state: item.state,
            priority: item.priority,
            depends_on: item.depends_on.clone(),
            heavy: item.heavy,
            lock: Some(branch_lock(item.id, &item.repo, &item.title, branch)),
            held_by: None,
        }
    }
}

pub(crate) fn branch_lock(id: i64, repo: &str, title: &str, branch: Option<&str>) -> String {
    match branch {
        Some(branch) => format!("{repo}:{branch}"),
        None => format!("{repo}:{}", crate::worker::default_branch(id, title)),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlanInput {
    /// Every item a queued or blocked item depends on must be here, settled or not.
    pub items: Vec<PlanItem>,
    pub max_agents: usize,
    /// The host's 1-minute load average, and the load above which nothing more starts.
    pub load: f64,
    pub max_load: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    Start {
        id: i64,
    },
    /// Stays queued; `reason` is what the operator sees.
    Wait {
        id: i64,
        reason: String,
    },
    /// A dependency failed: the item cannot run until that is retried.
    Block {
        id: i64,
        reason: String,
    },
    /// A blocked item whose dependencies are no longer failed goes back to the queue.
    Unblock {
        id: i64,
    },
}

/// Slots taken by active items and by the starts decided so far in this pass.
struct Capacity {
    active: usize,
    heavy: Option<i64>,
    locks: HashMap<String, i64>,
}

/// Decides, for every queued and blocked item, what happens now. Highest priority
/// first, then oldest; an item that must wait never holds back the ones behind it.
pub fn plan(input: &PlanInput) -> Vec<Decision> {
    let by_id: HashMap<i64, &PlanItem> = input.items.iter().map(|item| (item.id, item)).collect();
    assert_eq!(by_id.len(), input.items.len(), "item ids must be unique");
    let mut capacity = Capacity::of(&input.items);
    let mut order: Vec<&PlanItem> = input.items.iter().collect();
    order.sort_by_key(|item| (std::cmp::Reverse(item.priority), item.id));

    let mut decisions = Vec::new();
    for item in order {
        let failed = failed_dependency(item, &by_id);
        match (item.state, failed) {
            (ItemState::Blocked, None) => decisions.push(Decision::Unblock { id: item.id }),
            (ItemState::Queued, Some(reason)) => {
                decisions.push(Decision::Block { id: item.id, reason })
            }
            (ItemState::Queued, None) => decisions.push(queued(item, &by_id, &mut capacity, input)),
            _ => {}
        }
    }
    let starts = decisions.iter().filter(|d| matches!(d, Decision::Start { .. })).count();
    assert!(capacity.active <= input.max_agents.max(capacity.active - starts), "cap exceeded");
    decisions
}

impl Capacity {
    fn of(items: &[PlanItem]) -> Capacity {
        let active: Vec<&PlanItem> = items.iter().filter(|item| item.state.is_active()).collect();
        Capacity {
            active: active.len(),
            heavy: active.iter().find(|item| item.heavy).map(|item| item.id),
            locks: active.iter().filter_map(|item| Some((item.lock.clone()?, item.id))).collect(),
        }
    }

    fn take(&mut self, item: &PlanItem) {
        self.active += 1;
        if item.heavy {
            self.heavy = Some(item.id);
        }
        if let Some(lock) = &item.lock {
            self.locks.insert(lock.clone(), item.id);
        }
    }
}

/// Why a dependency makes the item impossible to run, if one does.
fn failed_dependency(item: &PlanItem, by_id: &HashMap<i64, &PlanItem>) -> Option<String> {
    item.depends_on.iter().find_map(|id| match by_id.get(id).map(|dep| dep.state) {
        None => Some(format!("dependency #{id} does not exist")),
        Some(ItemState::Failed) => Some(format!("dependency #{id} failed")),
        Some(ItemState::Cancelled) => Some(format!("dependency #{id} was cancelled")),
        Some(ItemState::Blocked) => Some(format!("dependency #{id} is blocked")),
        Some(_) => None,
    })
}

fn queued(
    item: &PlanItem,
    by_id: &HashMap<i64, &PlanItem>,
    capacity: &mut Capacity,
    input: &PlanInput,
) -> Decision {
    let wait = |reason: String| Decision::Wait { id: item.id, reason };
    let unfinished: Vec<String> = item
        .depends_on
        .iter()
        .filter(|id| by_id[*id].state != ItemState::Succeeded)
        .map(|id| format!("#{id}"))
        .collect();
    if !unfinished.is_empty() {
        return wait(format!("waiting for {}", unfinished.join(", ")));
    }
    if let Some(card) = item.held_by {
        return wait(format!("waiting for the operator: card c{card}"));
    }
    if capacity.active >= input.max_agents {
        return wait(format!("agent cap reached ({} of {})", capacity.active, input.max_agents));
    }
    if let Some(holder) = capacity.heavy.filter(|_| item.heavy) {
        return wait(format!("heavy job #{holder} is running; one at a time"));
    }
    if let Some(holder) = item.lock.as_ref().and_then(|lock| capacity.locks.get(lock)) {
        return wait(format!("#{holder} is working on the same branch"));
    }
    // With nothing running the load is not ours to wait for: start, or nothing ever would.
    if capacity.active > 0 && input.load > input.max_load {
        // Without the load itself: a reason that changed with every reading would be
        // announced with every reading.
        return wait(format!("host load is above {:.1}", input.max_load));
    }
    capacity.take(item);
    Decision::Start { id: item.id }
}

/// Ids of the items `decisions` starts, in start order.
pub fn starts(decisions: &[Decision]) -> Vec<i64> {
    let mut seen = HashSet::new();
    let ids = decisions.iter().filter_map(|decision| match decision {
        Decision::Start { id } => Some(*id),
        _ => None,
    });
    ids.filter(|id| seen.insert(*id)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ItemState::*;

    fn item(id: i64, state: ItemState) -> PlanItem {
        let (heavy, lock, held_by) = (false, None, None);
        PlanItem { id, state, priority: 0, depends_on: vec![], heavy, lock, held_by }
    }

    fn input(items: Vec<PlanItem>) -> PlanInput {
        PlanInput { items, max_agents: 2, load: 0.5, max_load: 8.0 }
    }

    fn wait_reason(decisions: &[Decision], id: i64) -> String {
        let found = decisions.iter().find_map(|decision| match decision {
            Decision::Wait { id: waiting, reason } if *waiting == id => Some(reason.clone()),
            _ => None,
        });
        found.unwrap_or_else(|| panic!("#{id} does not wait in {decisions:?}"))
    }

    #[test]
    fn starts_queued_items_up_to_the_agent_cap() {
        let decisions = plan(&input(vec![item(1, Queued), item(2, Queued), item(3, Queued)]));
        assert_eq!(starts(&decisions), [1, 2]);
        assert_eq!(wait_reason(&decisions, 3), "agent cap reached (2 of 2)");
    }

    #[test]
    fn active_items_count_against_the_cap() {
        let decisions = plan(&input(vec![item(1, Running), item(2, Shipping), item(3, Queued)]));
        assert_eq!(starts(&decisions), [] as [i64; 0]);
        assert_eq!(wait_reason(&decisions, 3), "agent cap reached (2 of 2)");
    }

    #[test]
    fn the_lowest_priority_there_is_still_comes_last() {
        let mut last = item(1, ItemState::Queued);
        last.priority = i64::MIN;
        let mut plan_input = input(vec![last, item(2, ItemState::Queued)]);
        plan_input.max_agents = 1;
        let decisions = plan(&plan_input);
        assert!(decisions.contains(&Decision::Start { id: 2 }), "{decisions:?}");
        assert!(!decisions.contains(&Decision::Start { id: 1 }), "{decisions:?}");
    }

    #[test]
    fn higher_priority_starts_first_then_the_oldest() {
        let mut urgent = item(3, Queued);
        urgent.priority = 5;
        let mut state = input(vec![item(1, Queued), item(2, Queued), urgent]);
        state.max_agents = 1;
        assert_eq!(starts(&plan(&state)), [3]);
        state.items.remove(2);
        assert_eq!(starts(&plan(&state)), [1]);
    }

    #[test]
    fn an_item_waits_for_its_dependencies_and_names_them() {
        let mut second = item(2, Queued);
        second.depends_on = vec![1, 3];
        let decisions = plan(&input(vec![item(1, Running), second, item(3, Succeeded)]));
        assert_eq!(wait_reason(&decisions, 2), "waiting for #1");
        assert!(starts(&decisions).is_empty());
    }

    #[test]
    fn an_open_card_holds_its_item_and_nothing_else() {
        let mut held = item(1, Queued);
        held.held_by = Some(4);
        let decisions = plan(&input(vec![held.clone(), item(2, Queued), item(3, Queued)]));
        assert_eq!(wait_reason(&decisions, 1), "waiting for the operator: card c4");
        assert_eq!(starts(&decisions), [2, 3], "it takes no slot from the others");
        held.depends_on = vec![2];
        let decisions = plan(&input(vec![held, item(2, Running)]));
        assert_eq!(wait_reason(&decisions, 1), "waiting for #2");
    }

    #[test]
    fn an_item_starts_once_every_dependency_succeeded() {
        let mut second = item(2, Queued);
        second.depends_on = vec![1];
        assert_eq!(starts(&plan(&input(vec![item(1, Succeeded), second]))), [2]);
    }

    #[test]
    fn a_failed_cancelled_or_missing_dependency_blocks() {
        for (state, reason) in [
            (Failed, "dependency #1 failed"),
            (Cancelled, "dependency #1 was cancelled"),
            (Blocked, "dependency #1 is blocked"),
        ] {
            let mut second = item(2, Queued);
            second.depends_on = vec![1];
            let mut first = item(1, state);
            first.depends_on = vec![9];
            let decisions = plan(&input(vec![first, second, item(9, Failed)]));
            let block = Decision::Block { id: 2, reason: reason.into() };
            assert!(decisions.contains(&block), "{state:?}: {decisions:?}");
        }
        let mut orphan = item(2, Queued);
        orphan.depends_on = vec![7];
        let block = Decision::Block { id: 2, reason: "dependency #7 does not exist".into() };
        assert_eq!(plan(&input(vec![orphan])), [block]);
    }

    #[test]
    fn a_blocked_item_returns_to_the_queue_when_its_dependency_is_retried() {
        let mut second = item(2, Blocked);
        second.depends_on = vec![1];
        let decisions = plan(&input(vec![item(1, Queued), second.clone()]));
        assert!(decisions.contains(&Decision::Unblock { id: 2 }));
        let still = plan(&input(vec![item(1, Failed), second]));
        assert!(!still.contains(&Decision::Unblock { id: 2 }));
    }

    #[test]
    fn a_blocked_chain_unblocks_one_step_per_pass() {
        let mut second = item(2, Blocked);
        second.depends_on = vec![1];
        let mut third = item(3, Blocked);
        third.depends_on = vec![2];
        let decisions = plan(&input(vec![item(1, Succeeded), second, third]));
        assert_eq!(decisions, [Decision::Unblock { id: 2 }]);
    }

    #[test]
    fn only_one_heavy_job_runs_at_a_time() {
        let mut running = item(1, Running);
        running.heavy = true;
        let mut heavy = item(2, Queued);
        heavy.heavy = true;
        let mut state = input(vec![running, heavy, item(3, Queued)]);
        state.max_agents = 4;
        let decisions = plan(&state);
        assert_eq!(wait_reason(&decisions, 2), "heavy job #1 is running; one at a time");
        assert_eq!(starts(&decisions), [3]);
    }

    #[test]
    fn two_queued_heavy_jobs_do_not_start_in_the_same_pass() {
        let mut first = item(1, Queued);
        first.heavy = true;
        let mut second = item(2, Queued);
        second.heavy = true;
        let decisions = plan(&input(vec![first, second]));
        assert_eq!(starts(&decisions), [1]);
        assert_eq!(wait_reason(&decisions, 2), "heavy job #1 is running; one at a time");
    }

    #[test]
    fn items_on_the_same_branch_run_one_after_the_other() {
        let mut first = item(1, Queued);
        first.lock = Some("web:feature".into());
        let mut second = item(2, Queued);
        second.lock = Some("web:feature".into());
        let mut other = item(3, Queued);
        other.lock = Some("api:feature".into());
        let mut state = input(vec![first, second, other]);
        state.max_agents = 3;
        let decisions = plan(&state);
        assert_eq!(starts(&decisions), [1, 3]);
        assert_eq!(wait_reason(&decisions, 2), "#1 is working on the same branch");
    }

    #[test]
    fn a_loaded_host_starts_nothing_more_while_an_agent_runs() {
        let mut state = input(vec![item(1, Running), item(2, Queued)]);
        state.load = 9.5;
        assert_eq!(wait_reason(&plan(&state), 2), "host load is above 8.0");
    }

    #[test]
    fn a_loaded_host_still_starts_one_agent_when_none_runs() {
        let mut state = input(vec![item(1, Queued), item(2, Queued)]);
        state.load = 9.5;
        let decisions = plan(&state);
        assert_eq!(starts(&decisions), [1]);
        assert_eq!(wait_reason(&decisions, 2), "host load is above 8.0");
    }

    #[test]
    fn a_waiting_item_does_not_hold_back_the_ones_behind_it() {
        let mut first = item(1, Queued);
        first.priority = 9;
        first.depends_on = vec![4];
        let decisions = plan(&input(vec![first, item(2, Queued), item(4, Running)]));
        assert_eq!(starts(&decisions), [2]);
    }

    #[test]
    fn settled_and_active_items_get_no_decision() {
        let items = vec![item(1, Running), item(2, Succeeded), item(3, Failed), item(4, Cancelled)];
        assert_eq!(plan(&input(items)), []);
    }

    #[test]
    fn a_zero_cap_starts_nothing() {
        let mut state = input(vec![item(1, Queued)]);
        state.max_agents = 0;
        assert_eq!(wait_reason(&plan(&state), 1), "agent cap reached (0 of 0)");
    }

    #[test]
    fn planning_is_deterministic() {
        let mut second = item(2, Queued);
        second.depends_on = vec![1];
        let state = input(vec![item(3, Queued), second, item(1, Running)]);
        assert_eq!(plan(&state), plan(&state));
    }
}
