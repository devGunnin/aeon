//! Convert Pneuma snapshots into usage since launch and the agent's own session counters.

use anyhow::{Context, Result, ensure};

use crate::pneuma::{Done, Tokens};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Usage {
    pub tokens: i64,
    pub cost_usd: Option<f64>,
}

pub(crate) struct Reading {
    pub run: Usage,
    pub session: Usage,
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

    pub fn live(
        self,
        engine: &str,
        tokens: Tokens,
        cost_usd: Option<f64>,
        streamed: i64,
    ) -> Result<Reading> {
        let own = Self { tokens: tokens.total(), cost_usd };
        // Claude streams the current invocation's assistant messages until a priced result.
        self.reconcile(own, own, engine, engine == "claude-code" && cost_usd.is_some(), streamed)
    }

    pub fn finish(self, engine: &str, done: &Done, streamed: i64) -> Result<Reading> {
        let own = Self { tokens: done.tokens.total(), cost_usd: done.cost_usd };
        let tree = Self { tokens: done.usage(), cost_usd: done.cost() };
        let cumulative = match engine {
            "claude-code" => done.status == "ok" || done.cost_usd.is_some(),
            "codex" => done.includes_prior_turns(),
            _ => false,
        };
        self.reconcile(own, tree, engine, cumulative, streamed)
    }

    fn reconcile(
        self,
        own: Self,
        tree: Self,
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
        ensure!(
            self.tokens >= 0 && self.cost_usd.is_none_or(|v| v >= 0.0),
            "invalid session usage"
        );

        // Without modelUsage, R7 can give turn tokens alongside a session price.
        // A session total must cover both the checkpoint and this turn's messages.
        let messages = if own.cost_usd.is_some() { streamed } else { 0 };
        ensure!(messages >= 0, "negative streamed usage");
        let repeated = match engine {
            "codex" if cumulative => self.tokens.min(own.tokens),
            "claude-code" if cumulative && own.tokens - self.tokens >= messages => self.tokens,
            _ => 0,
        };
        let paid = if engine == "claude-code" {
            self.cost_usd.unwrap_or_default().min(own.cost_usd.unwrap_or_default())
        } else {
            0.0
        };
        let run =
            Self { tokens: tree.tokens - repeated, cost_usd: tree.cost_usd.map(|usd| usd - paid) };
        let session = self.plus(Self {
            tokens: own.tokens - repeated,
            cost_usd: own.cost_usd.map(|usd| usd - paid),
        })?;
        Ok(Reading { run, session })
    }
}
