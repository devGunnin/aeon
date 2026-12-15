# What the demo's worker commits for "Audit log export": a change with something in most facets.
set -eu
mkdir -p src/audit migrations docs
cat > Cargo.toml <<'EOF'
[package]
name = "api"
version = "2.4.0"

[dependencies]
axum = "0.8"
csv = "1.3"
EOF
cat > migrations/0007_audit_created_at.sql <<'EOF'
-- The export reads the log by day.
CREATE INDEX audit_log_created_at ON audit_log (created_at);
EOF
cat > src/routes.rs <<'EOF'
use axum::{Router, routing::get};

use crate::audit::{export, list};

pub fn admin() -> Router<App> {
    Router::new()
        .route("/audit", get(list::page))
        .route("/audit/export.csv", get(export::download))
        .route_layer(require_role(Role::Admin))
}
EOF
cat > src/audit/export.rs <<'EOF'
//! The audit log as CSV, streamed day by day so that a long one never sits in memory.

use axum::body::Body;
use axum::extract::{Query, State};
use futures::TryStreamExt;

use super::Row;

#[derive(Deserialize)]
pub struct Range {
    from: Date,
    to: Date,
}

pub async fn download(State(app): State<App>, Query(range): Query<Range>) -> Result<Body> {
    let days = range.from.iter_to(range.to);
    let chunks = stream::iter(days).then(move |day| export_day(app.clone(), day));
    Ok(Body::from_stream(chunks))
}

async fn export_day(app: App, day: Date) -> Result<Vec<u8>> {
    let mut rows = app.db.audit_rows(day).await?;
    let mut csv = csv::Writer::from_writer(Vec::new());
    while let Some(row) = rows.try_next().await? {
        csv.write_record(record(&row))?;
    }
    Ok(csv.into_inner()?)
}

fn record(row: &Row) -> [String; 6] {
    [
        row.at.to_rfc3339(),
        row.actor_email.clone(),
        row.ip_address.to_string(),
        row.action.clone(),
        row.target.clone(),
        row.note.clone().unwrap_or_default(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_comma_in_a_note_stays_in_its_column() {
        let row = Row { note: Some("moved, then closed".into()), ..Row::sample() };
        let mut csv = csv::Writer::from_writer(Vec::new());
        csv.write_record(record(&row)).unwrap();
        let line = String::from_utf8(csv.into_inner().unwrap()).unwrap();
        assert!(line.ends_with("\"moved, then closed\"\n"));
    }
}
EOF
# The demo's card agent does not cite this file, so the card says that there is more to look at.
cat > openapi.yaml <<'EOF'
paths:
  /audit/export.csv:
    get:
      summary: The audit log of some days, as CSV
      responses: { "200": { content: { text/csv: {} } } }
EOF
cat > docs/audit.md <<'EOF'
# Audit log

`GET /audit/export.csv?from=2026-11-01&to=2026-11-30` downloads the log of those days.
It has the time, the account, its IP address, the action, what it was done to, and a note.
EOF
git add .
git commit -q -m "feat: export the audit log as csv"
