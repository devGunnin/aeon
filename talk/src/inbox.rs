//! Views and direct option selection for the paired UI. A selection can only
//! prepare the same review as speech. No model observations or resolve bodies.
use crate::{
    Reply, Shared,
    aeon::{self, Outcome},
};
use anyhow::{Context, Result, ensure};
use axum::{Json, extract::State};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn view(c: &Value) -> Value {
    json!({
        "id":c["id"], "revision":c["revision"], "repo":c["repo"], "item":c["item_id"],
        "kind":c["kind"], "title":c["title"], "question":c["question"],
        "evidence":crate::show::evidence(c,&c["canvas"]),
        "revised":c["revised"].is_object(),"unpictured":c["unpictured"],"backed":c["backed"],
        "options":c["options"], "suggest":c["suggest"], "standing":!c["grants"].is_null(),
        "change":c["change"], "into":c["lands"]["into"], "pr":c["pr_url"],
        "notice": (["withheld","stale","problem","work"].iter().find_map(|k| c[*k].as_str()))
    })
}

pub async fn list(State(app): Shared) -> Reply {
    let data = app.aeon.get("cards").await?;
    let cards =
        data["cards"].as_array().context("Expected an Inbox")?.iter().map(view).collect::<Vec<_>>();
    Ok(Json(json!({"cards":cards})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    dialogue: i64,
    lease: String,
    id: u64,
    revision: u64,
    label: String,
}

impl Selection {
    fn review(&self, card: &Value) -> Result<aeon::Review> {
        ensure!(
            card["id"] == self.id
                && card["revision"] == self.revision
                && matches!(card["kind"].as_str(), Some("direction" | "question"))
                && card["grants"].is_null()
                && card["options"].as_array().is_some_and(|options| options
                    .iter()
                    .filter(|o| o["label"] == self.label)
                    .count()
                    == 1),
            "Check the current choices in Inbox."
        );
        let Outcome::Review(review) =
            aeon::answer(card, self.id, Some(self.label.clone()), None, None)?
        else {
            anyhow::bail!("Read this card again.")
        };
        Ok(review)
    }
}

pub async fn select(State(app): Shared, Json(selection): Json<Selection>) -> Reply {
    let data = app.aeon.get(&format!("cards/{}", selection.id)).await?;
    let dialogue = selection.dialogue;
    let review = selection.review(&data["card"])?;
    app.memory.append(dialogue, "talk", &review.text)?;
    Ok(Json(app.gate.lock().unwrap().prepare(dialogue, &selection.lease, review)?))
}
