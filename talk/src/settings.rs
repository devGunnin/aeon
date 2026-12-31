use crate::aeon::Aeon;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{path::Path, time::Duration};

pub const DEFAULT: &str = "Call me Captain, but only now and then. Answer in one or two short sentences, about 25 words, unless I ask for detail or a readout. Sound warm and direct. Challenge weak ideas. Ask one question at a time. Keep drafts private until I ask you to send. Distinguish sent from done.";

#[derive(Clone, Serialize, Deserialize)]
pub struct Settings {
    pub model: String,
    pub effort: String,
    pub prompt: String,
}

impl Settings {
    pub fn load(home: &Path) -> Result<Self> {
        let path = home.join("settings.json");
        if !path.try_exists()? {
            return Ok(Self {
                model: String::new(),
                effort: String::new(),
                prompt: DEFAULT.into(),
            });
        }
        serde_json::from_slice(&std::fs::read(&path)?)
            .with_context(|| format!("Check {}", path.display()))
    }

    pub fn save(&self, home: &Path) -> Result<()> {
        let tmp = home.join("settings.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, home.join("settings.json"))?;
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Catalog {
    pub models: Vec<String>,
    pub efforts: Vec<String>,
}

impl Catalog {
    pub async fn fetch(aeon: &Aeon) -> Result<Self> {
        let values = tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                let values = aeon.get("engines").await?;
                if values["checking"] != true {
                    return Ok::<_, anyhow::Error>(values);
                }
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        })
        .await
        .context("Check Aeon's model list, then retry.")??;
        Self::from_engines(values)
    }

    fn from_engines(data: Value) -> Result<Self> {
        let engine = data["engines"]
            .as_array()
            .and_then(|e| e.iter().find(|e| e["id"] == "claude-code"))
            .context("Check Claude Code in Aeon's Accounts.")?;
        ensure!(
            engine["state"] == "ready",
            "Check Claude Code sign-in on the host. {}",
            engine["reason"]
        );
        let mut catalog: Self = serde_json::from_value(engine.clone())?;
        // Aeon prepends generic aliases even if Tau's model discovery failed.
        catalog.models.retain(|m| {
            m.starts_with("claude-")
                && m.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_'))
        });
        ensure!(
            !catalog.models.is_empty() && !catalog.efforts.is_empty(),
            "Refresh the model list after checking tau models. {}",
            data["catalog_error"]
        );
        Ok(catalog)
    }

    pub fn suggest(&self, deep: bool) -> (&str, &str) {
        let families = if deep { ["opus", "sonnet"] } else { ["haiku", "sonnet"] };
        let model =
            families.iter().find_map(|family| self.models.iter().find(|m| m.contains(family)));
        let effort = if deep { "high" } else { "low" };
        (
            model.unwrap_or(&self.models[0]),
            self.efforts.iter().find(|e| e.as_str() == effort).unwrap_or(&self.efforts[0]),
        )
    }

    pub fn default_choice(&self) -> (&str, &str) {
        let (quick_model, quick_effort) = self.suggest(false);
        let sonnet = self
            .models
            .iter()
            .filter_map(|model| {
                let version = model.strip_prefix("claude-sonnet-")?;
                // Claude's dated snapshots end in YYYYMMDD. Compare that date
                // only between models with the same numeric version.
                let (version, date) = version
                    .rsplit_once(['-', '.', '_'])
                    .filter(|(_, date)| date.len() == 8 && date.bytes().all(|c| c.is_ascii_digit()))
                    .map_or((version, None), |(version, date)| (version, Some(date)));
                let version = version
                    .split(['-', '.', '_'])
                    .map_while(|part| part.parse::<u64>().ok())
                    .collect::<Vec<_>>();
                Some((model.as_str(), (version, date)))
            })
            .max_by(|(_, a), (_, b)| a.cmp(b));
        (sonnet.map_or(quick_model, |(model, _)| model), quick_effort)
    }

    pub fn validate(&self, settings: &Settings) -> Result<()> {
        ensure!(
            self.models.contains(&settings.model) && self.efforts.contains(&settings.effort),
            "Choose an available model and effort in Talk settings."
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn both_recommendations_are_selected_from_the_current_catalog() {
        let catalog=Catalog::from_engines(json!({"engines":[
            {"id":"codex","models":["unrelated"]},
            {"id":"claude-code","state":"ready","models":["sonnet","claude-opus-test","claude-haiku-test"],"efforts":["high","low"]}
        ]})).unwrap();
        assert_eq!(catalog.suggest(false), ("claude-haiku-test", "low"));
        assert_eq!(catalog.suggest(true), ("claude-opus-test", "high"));
        assert_eq!(catalog.default_choice(), ("claude-haiku-test", "low"));
        assert!(
            Catalog::from_engines(json!({"engines":[
                {"id":"claude-code","state":"ready","models":["haiku"],"efforts":[]}
            ]}))
            .is_err()
        );
    }

    #[test]
    fn default_uses_newest_sonnet_even_in_an_unordered_catalog() {
        let catalog = Catalog::from_engines(json!({"engines":[
            {"id":"claude-code","state":"ready","models":["sonnet","claude-sonnet-5-6","claude-haiku-6-1","claude-sonnet-5-10","claude-opus-6-1","claude-sonnet-4-5-20250929"],"efforts":["high","medium","low"]}
        ]})).unwrap();
        assert_eq!(catalog.default_choice(), ("claude-sonnet-5-10", "low"));
        assert_eq!(catalog.suggest(false), ("claude-haiku-6-1", "low"));
        assert_eq!(catalog.suggest(true), ("claude-opus-6-1", "high"));
    }

    #[test]
    fn sonnet_release_dates_only_break_ties_between_equal_versions() {
        let mut catalog = Catalog {
            models: vec![
                "claude-sonnet-4-20250514".into(),
                "claude-sonnet-4-6".into(),
                "claude-sonnet-4-5-20250929".into(),
            ],
            efforts: vec!["low".into()],
        };
        assert_eq!(catalog.default_choice(), ("claude-sonnet-4-6", "low"));
        catalog.models =
            vec!["claude-sonnet-4-5-20251001".into(), "claude-sonnet-4-5-20250929".into()];
        assert_eq!(catalog.default_choice(), ("claude-sonnet-4-5-20251001", "low"));
    }
}
