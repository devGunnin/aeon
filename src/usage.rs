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

    pub fn live(self, engine: &str, tokens: Tokens, cost_usd: Option<f64>) -> Result<Reading> {
        let own = Self { tokens: tokens.total(), cost_usd };
        // Claude streams the current invocation's assistant messages until a priced result.
        self.reconcile(own, own, engine == "claude-code" && cost_usd.is_some())
    }

    pub fn finish(self, engine: &str, done: &Done) -> Result<Reading> {
        let own = Self { tokens: done.tokens.total(), cost_usd: done.cost_usd };
        let tree = Self { tokens: done.usage(), cost_usd: done.cost() };
        let lifetime = match engine {
            // Success requires a result. A stopped run may have only assistant messages.
            "claude-code" => done.status == "ok" || done.cost_usd.is_some(),
            "codex" => done.includes_prior_turns(),
            _ => false,
        };
        self.reconcile(own, tree, lifetime)
    }

    fn reconcile(self, own: Self, tree: Self, lifetime: bool) -> Result<Reading> {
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

        if !lifetime {
            return Ok(Reading { run: tree, session: self.plus(own)? });
        }
        // A partial lifetime report cannot lower the checkpoint. Only own usage overlaps.
        let repeated = self.tokens.min(own.tokens);
        let paid = self.cost_usd.unwrap_or_default().min(own.cost_usd.unwrap_or_default());
        let run =
            Self { tokens: tree.tokens - repeated, cost_usd: tree.cost_usd.map(|usd| usd - paid) };
        let session = Self {
            tokens: self.tokens.max(own.tokens),
            cost_usd: match (self.cost_usd, own.cost_usd) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            },
        };
        Ok(Reading { run, session })
    }
}
