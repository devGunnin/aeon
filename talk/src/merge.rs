//! Only the card's actual effect can select the grant path. A model can
//! propose a label, but cannot supply any confirmation or a resolve body.
use crate::access;
use crate::aeon::{Aeon, Change, Outcome, Review};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

pub struct Decision {
    id: u64,
    snapshot: Value,
    body: Value,
    pub grant: Option<Grant>,
}

pub struct Grant {
    subject: &'static str,
    number: u64,
    challenge: String,
}

impl Grant {
    fn new(card: &Value, item: u64) -> Result<Self> {
        let (subject, number) = if card["pr_url"].is_null() {
            ("item", item)
        } else {
            let url = card["pr_url"].as_str().context("Missing PR")?.trim_end_matches('/');
            let (_, number) = url.rsplit_once("/pull/").context("Check the PR link")?;
            ("PR", number.parse::<u64>()?)
        };
        ensure!(number > 0, "Missing number");
        // Use two independently selected, pronounceable words. Don't synthesize
        // the expected response as a sentence that could come back over the mic.
        let words = [
            "apple", "river", "garden", "yellow", "forest", "window", "tiger", "coffee", "summer",
            "pencil", "purple", "lemon", "ocean", "winter", "silver", "willow",
        ];
        let nonce = access::nonce()?;
        let pick = |i| words[nonce.chars().nth(i).unwrap().to_digit(16).unwrap() as usize];
        let challenge = format!("{} {}", pick(0), pick(1));
        Ok(Self { subject, number, challenge })
    }

    pub fn target(&self) -> String {
        format!("{} {}", self.subject, self.number)
    }

    pub fn accepts(&self, text: &str) -> bool {
        // Parakeet usually renders "PR twelve" as "PR12". No substring,
        // optional words, questions, inferred numbers or model correction.
        let text = text.trim().trim_end_matches(['.', '!']).to_ascii_lowercase();
        let text = text.replace(',', " ").split_whitespace().collect::<Vec<_>>().join(" ");
        let subject = self.subject.to_ascii_lowercase();
        let rest = text.strip_prefix("confirm merge ").and_then(|s| s.strip_prefix(&subject));
        rest.is_some_and(|rest| {
            let rest = rest.trim_start();
            let Some((number, challenge)) = rest.split_once(' ') else { return false };
            challenge == self.challenge && number == self.number.to_string()
        })
    }
}

impl Decision {
    pub fn summary(&self) -> Value {
        let card = &self.snapshot["card"];
        let Some(grant) = &self.grant else { return Value::Null };
        json!({"id":self.id, "repo":card["repo"], "title":card["title"], "item":card["item_id"],
            "into":card["lands"]["into"], "commits":card["lands"]["commits"], "change":card["change"],
            "target":grant.target(), "challenge":grant.challenge, "choice":self.body["choice"]["label"]})
    }

    pub async fn prepare(
        aeon: &Aeon,
        data: Value,
        id: u64,
        label: Option<String>,
        words: Option<String>,
    ) -> Result<Outcome> {
        let card = &data["card"];
        ensure!(
            card["id"] == id && card["state"] == "open" && card["grants"].is_null(),
            "Card unavailable"
        );
        let revision = card["revision"].as_u64().context("Missing revision")?;
        let repo = card["repo"].as_str().filter(|s| !s.is_empty()).context("Missing repository")?;
        let item = card["item_id"].as_u64().context("Missing item")?;
        let (choice, body, grant) = match (label, words) {
            (Some(label), None) => {
                let mut matches = card["options"]
                    .as_array()
                    .context("No choices")?
                    .iter()
                    .filter(|o| o["label"] == label);
                let option = matches.next().context("Choose a current option")?;
                ensure!(matches.next().is_none(), "Ambiguous option");
                let detail = option["detail"].as_str().context("Missing consequence")?;
                let grant = match option["effect"].as_str() {
                    Some("merge") => Some(Grant::new(card, item)?),
                    Some("answer") => None,
                    _ => anyhow::bail!("Unknown effect"),
                };
                (
                    format!("{label}. {detail}"),
                    json!({"choice":{"revision":revision,"label":label}}),
                    grant,
                )
            }
            (None, Some(words)) => {
                (words.clone(), json!({"said":{"revision":revision,"text":words}}), None)
            }
            _ => anyhow::bail!("Choose one option"),
        };
        let title = card["title"]
            .as_str()
            .or_else(|| card["question"].as_str())
            .context("Missing title")?;
        let title = title.trim_end_matches(['?', '!', '.']);
        let mut text = format!("Card {id}, {repo}, item {item}. Card title. {title}. ");
        if let Some(g) = &grant {
            let lands = &card["lands"];
            let into =
                lands["into"].as_str().filter(|s| !s.is_empty()).context("Missing target")?;
            let commits = lands["commits"].as_u64().context("Missing size")?;
            let earlier = lands["earlier"].as_u64().context("Missing stack")?;
            let with = lands["with"].as_array().context("Missing stack")?;
            ensure!(commits > 0 && earlier <= commits, "Invalid scope");
            let size = card["change"].as_str().unwrap_or("Size unknown");
            let noun = |count| if count == 1 { "commit" } else { "commits" };
            text += &format!("{} into {into}. {size}. {commits} {}. ", g.target(), noun(commits));
            if earlier > 0 || !with.is_empty() {
                text += &format!(
                    "Includes {earlier} earlier {}. Stacked items {}. ",
                    noun(earlier),
                    json!(with)
                );
            }
            if !card["unpictured"].is_null() {
                text += "Missing visual comparison. ";
            }
            if !card["revised"].is_null() {
                text += "Revised card. ";
            }
            if let Some(facets) = card["facets"].as_array() {
                for facet in facets {
                    if facet["level"].as_u64().is_some_and(|n| n >= 2) {
                        text += &format!(
                            "Risk. {}. {}. ",
                            facet["label"].as_str().unwrap_or("Unknown"),
                            facet["value"].as_str().unwrap_or("Unchecked")
                        );
                    }
                }
            }
            text += &format!(
                "Choice. {choice}. Independent review and checks unverified. To authorize now, wait until I finish. Say confirm merge, then {}, then {}.",
                g.target(),
                g.challenge
            );
        } else {
            text += &format!(
                "Choice. {choice}. Close without authorizing a merge and revoke unused permission for this work. Say approve to confirm."
            );
        }
        let decision = Self { id, snapshot: data, body, grant };
        decision.check_evidence(aeon).await?;
        Ok(Outcome::Review(Review { text, change: Change::MergeCard(Box::new(decision)) }))
    }

    async fn check_evidence(&self, aeon: &Aeon) -> Result<()> {
        if self.grant.is_none() {
            return Ok(());
        }
        let card = &self.snapshot["card"];
        for field in ["withheld", "stale", "work", "problem"] {
            ensure!(card.get(field).is_some_and(Value::is_null), "Check {field} first");
        }
        let head = card["commit_sha"].as_str().context("Missing head")?;
        ensure!(
            matches!(head.len(), 40 | 64) && head.bytes().all(|c| c.is_ascii_hexdigit()),
            "Invalid head"
        );
        let evidence = aeon.get(&format!("cards/{}/evidence", self.id)).await?;
        ensure!(evidence["to"] == head, "Evidence is for another revision");
        Ok(())
    }

    pub async fn apply(self, aeon: &Aeon) -> Result<String> {
        let path = format!("cards/{}", self.id);
        self.check_evidence(aeon)
            .await
            .context("Cannot verify this revision. Shall I read the card again?")?;
        ensure!(
            aeon.get(&path).await? == self.snapshot,
            "Card or discussion changed. Shall I read it again?"
        );
        if aeon.post(&format!("{path}/resolve"), self.body).await.is_err() {
            let latest = aeon.get(&path).await?;
            ensure!(latest["card"]["state"] != "open", "Card still open. Shall I read it again?");
            anyhow::bail!(
                "Card no longer open. I couldn’t verify who answered. Shall I check its status?"
            );
        }
        Ok(match self.grant {
            Some(g) => {
                format!("Authorized {}. The orchestrator still has to merge it.", g.target())
            }
            None => format!("Closed card {} without granting a merge.", self.id),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn require_the_whole_challenge_including_the_right_kind_and_number() {
        let grant = Grant { subject: "PR", number: 12, challenge: "yellow silver".into() };
        for words in ["Confirm merge PR12 yellow silver.", "Confirm merge PR 12, yellow silver!"] {
            assert!(grant.accepts(words));
        }
        for words in [
            "",
            "approve",
            "yes",
            "merge PR12",
            "Confirm merge PR12",
            "Confirm merge PR12 yellow silver?",
            "Do not approve merge 12 yellow silver",
            "Don't confirm merge PR12 yellow silver",
            "Confirm merge PR12 yellow silver. But wait, do not merge.",
            "Confirm merge PR12 yellow silver if it passes",
            "Confirm merge PR12 yellow silver later",
            "Confirm merge PR12 yellow river",
            "Confirm merge PR112 yellow silver",
            "Confirm merge item 12 yellow silver",
            "Confirm merge PR1 2 yellow silver",
        ] {
            assert!(!grant.accepts(words), "{words}");
        }
        let local = Grant::new(&json!({"pr_url":null}), 42).unwrap();
        assert_eq!(local.target(), "item 42");
        assert!(local.accepts(&format!("Confirm merge item 42 {}", local.challenge)));
    }
}
