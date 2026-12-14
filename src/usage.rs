//! Convert Pneuma snapshots into usage since launch and the agent's own session counters.

use anyhow::{Context, Result, ensure};

use crate::pneuma::{Done, Tokens};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Usage {
    pub tokens: i64,
    pub cost_usd: Option<f64>,
}

/// What Agora counted for one agent session. Claude's own counter persists only invocations
/// that ended with a result, so it can omit `unreported` tokens counted from stopped runs.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SessionUsage {
    pub counted: Usage,
    pub unreported: i64,
}

pub(crate) struct Reading {
    pub run: Usage,
    pub session: SessionUsage,
}

impl Usage {
    pub fn plus(self, other: Self) -> Result<Self> {
        let tokens = self.tokens.checked_add(other.tokens).context("token count overflow")?;
        let cost_usd = match (self.cost_usd, other.cost_usd) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
        ensure!(tokens >= 0, "negative token count");
        ensure!(cost_usd.is_none_or(|v| v.is_finite() && v >= 0.0), "invalid cost");
        Ok(Self { tokens, cost_usd })
    }
}

impl SessionUsage {
    pub fn new(counted: Usage, unreported: i64) -> Result<Self> {
        ensure!(counted.tokens >= 0, "negative session token count");
        ensure!(
            (0..=counted.tokens).contains(&unreported),
            "unreported session tokens {unreported} outside 0..={}",
            counted.tokens
        );
        Ok(Self { counted, unreported })
    }

    pub fn live(
        self,
        engine: &str,
        tokens: Tokens,
        cost_usd: Option<f64>,
        streamed: i64,
    ) -> Result<Reading> {
        let own = Usage { tokens: tokens.total(), cost_usd };
        // Claude streams the current invocation's assistant messages until a priced result.
        self.reconcile(own, own, engine, engine == "claude-code" && cost_usd.is_some(), streamed)
    }

    pub fn finish(self, engine: &str, done: &Done, streamed: i64) -> Result<Reading> {
        let own = Usage { tokens: done.tokens.total(), cost_usd: done.cost_usd };
        let tree = Usage { tokens: done.usage(), cost_usd: done.cost() };
        let cumulative = match engine {
            "claude-code" => done.status == "ok" || done.cost_usd.is_some(),
            "codex" => done.includes_prior_turns(),
            _ => false,
        };
        self.reconcile(own, tree, engine, cumulative, streamed)
    }

    fn reconcile(
        self,
        own: Usage,
        tree: Usage,
        engine: &str,
        cumulative: bool,
        streamed: i64,
    ) -> Result<Reading> {
        ensure!(
            own.tokens >= 0 && tree.tokens >= own.tokens,
            "invalid agent or helper token count"
        );
        ensure!(
            own.cost_usd.is_none_or(|v| v >= 0.0) && tree.cost_usd >= own.cost_usd,
            "invalid agent or helper cost"
        );
        let prior = self.counted;
        ensure!(
            (0..=prior.tokens).contains(&self.unreported)
                && prior.cost_usd.is_none_or(|v| v >= 0.0),
            "invalid session usage"
        );

        // Without modelUsage, R7 can give turn tokens alongside a session price.
        // A session total must cover both the checkpoint and this turn's messages.
        let messages = if own.cost_usd.is_some() { streamed } else { 0 };
        ensure!(messages >= 0, "negative streamed usage");
        let repeated = match engine {
            "codex" if cumulative => prior.tokens.min(own.tokens),
            "claude-code" if cumulative => self.claude_base(own.tokens, messages),
            _ => 0,
        };
        let paid = if engine == "claude-code" {
            prior.cost_usd.unwrap_or_default().min(own.cost_usd.unwrap_or_default())
        } else {
            0.0
        };
        let run =
            Usage { tokens: tree.tokens - repeated, cost_usd: tree.cost_usd.map(|usd| usd - paid) };
        let counted = prior.plus(Usage {
            tokens: own.tokens - repeated,
            cost_usd: own.cost_usd.map(|usd| usd - paid),
        })?;
        let unreported = match (engine, cumulative) {
            // Claude's report is its counter, the reference for the next resume.
            ("claude-code", true) => counted.tokens - own.tokens,
            // A stopped run's streamed messages are not in the counter until a later result.
            ("claude-code", false) => self.unreported + own.tokens,
            _ => 0,
        };
        Ok(Reading { run, session: Self::new(counted, unreported)? })
    }

    /// The tokens a cumulative Claude report repeats from earlier invocations. Its counter
    /// covers either everything counted or only the runs that ended with a result. Either
    /// must leave at least this invocation's streamed messages, else the report is new.
    fn claude_base(self, report: i64, messages: i64) -> i64 {
        let everything = self.counted.tokens;
        let with_results = everything - self.unreported;
        [everything, with_results].into_iter().find(|&base| report - base >= messages).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn done(status: &str, tokens: i64, cost_usd: Option<f64>) -> Done {
        let tokens = Tokens { input: tokens, ..Tokens::default() };
        Done { status: status.into(), tokens, cost_usd, ..Done::default() }
    }

    fn run(session: SessionUsage, done: &Done, streamed: i64) -> (i64, SessionUsage) {
        let reading = session.finish("claude-code", done, streamed).unwrap();
        (reading.run.tokens, reading.session)
    }

    #[test]
    fn a_counter_without_the_stopped_run_still_subtracts_the_finished_ones() {
        let (stopped, session) = run(SessionUsage::default(), &done("timed_out", 900, None), 0);
        assert_eq!((stopped, session.unreported), (900, 900));
        let (retry, session) = run(session, &done("ok", 60, Some(0.25)), 60);
        assert_eq!((retry, session.counted.tokens, session.unreported), (60, 960, 900));
        let (follow_up, session) = run(session, &done("ok", 100, Some(0.75)), 40);
        assert_eq!((follow_up, session.counted.tokens), (40, 1000));
        assert_eq!(session.counted.cost_usd, Some(0.75));
    }

    #[test]
    fn a_counter_that_saved_the_stopped_run_is_not_counted_again() {
        let (_, session) = run(SessionUsage::default(), &done("ok", 100, Some(0.1)), 100);
        let (stopped, session) = run(session, &done("cancelled", 50, None), 0);
        assert_eq!((stopped, session.unreported), (50, 50));
        let (resumed, session) = run(session, &done("ok", 180, Some(0.25)), 30);
        assert_eq!((resumed, session.counted.tokens, session.unreported), (30, 180, 0));
    }

    #[test]
    fn a_restarted_counter_is_counted_whole_and_becomes_the_reference() {
        let (_, session) = run(SessionUsage::default(), &done("ok", 500, Some(0.5)), 500);
        let (fresh, session) = run(session, &done("ok", 80, Some(0.6)), 80);
        assert_eq!((fresh, session.counted.tokens, session.unreported), (80, 580, 500));
        let (next, session) = run(session, &done("ok", 120, Some(0.7)), 40);
        assert_eq!((next, session.counted.tokens), (40, 620));
    }

    #[test]
    fn an_old_database_session_follows_the_counter_after_one_report() {
        // Before unreported tokens were saved, a stopped run's 900 tokens look reported.
        let old = SessionUsage::new(Usage { tokens: 960, cost_usd: Some(0.25) }, 0).unwrap();
        let (follow_up, session) = run(old, &done("ok", 100, Some(0.75)), 40);
        assert_eq!((follow_up, session.counted.tokens), (100, 1060));
        let (next, session) = run(session, &done("ok", 130, Some(0.8)), 30);
        assert_eq!((next, session.counted.tokens), (30, 1090));
    }

    #[test]
    fn live_messages_are_unreported_until_the_priced_result() {
        let tokens = |input| Tokens { input, ..Tokens::default() };
        let session = SessionUsage::new(Usage { tokens: 300, cost_usd: Some(0.1) }, 200).unwrap();
        let live = session.live("claude-code", tokens(40), None, 0).unwrap();
        assert_eq!((live.run.tokens, live.session.unreported), (40, 240));
        let priced = session.live("claude-code", tokens(150), Some(0.2), 40).unwrap();
        assert_eq!((priced.run.tokens, priced.session.counted.tokens), (50, 350));
        assert_eq!(priced.session.unreported, 200);
    }

    #[test]
    fn codex_sessions_never_carry_unreported_tokens() {
        let session = SessionUsage::new(Usage { tokens: 70, cost_usd: None }, 0).unwrap();
        let reading = session.finish("codex", &done("cancelled", 30, None), 0).unwrap();
        assert_eq!((reading.run.tokens, reading.session.unreported), (30, 0));
        assert!(SessionUsage::new(Usage { tokens: 10, cost_usd: None }, 11).is_err());
    }
}
