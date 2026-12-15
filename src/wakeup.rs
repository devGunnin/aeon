//! Wakeups the orchestrator schedules for itself. When one is due and no turn runs, the
//! daemon posts its note as an event, which starts a turn like any other event.

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use serde_json::json;

use crate::store::{Store, append_event, now};

const NOTE_MAX_CHARS: usize = 4000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wakeup {
    pub id: i64,
    pub note: String,
    pub due_at: i64,
    pub every_secs: Option<i64>,
}

impl Wakeup {
    /// One line for `aeon wakeup list`.
    pub fn line(&self, now: i64) -> String {
        let due = match self.due_at - now {
            ..=0 => "due now".to_string(),
            left => format!("in {}", span(left)),
        };
        let every =
            self.every_secs.map(|secs| format!(" every {}", span(secs))).unwrap_or_default();
        format!("w{} {due}{every}: {}", self.id, self.note)
    }

    /// The event the orchestrator receives when this wakeup fires.
    fn event_text(&self) -> String {
        match self.every_secs {
            Some(secs) => format!("Wakeup w{} (every {}): {}", self.id, span(secs), self.note),
            None => format!("Wakeup w{}: {}", self.id, self.note),
        }
    }
}

impl Store {
    pub fn add_wakeup(&self, note: &str, due_at: i64, every_secs: Option<i64>) -> Result<Wakeup> {
        let note = self.redactor.redact(note.trim());
        ensure!(!note.is_empty(), "a wakeup needs a note");
        ensure!(
            note.chars().count() <= NOTE_MAX_CHARS,
            "a wakeup note holds at most 4000 characters"
        );
        ensure!(every_secs.is_none_or(|secs| secs > 0), "a wakeup interval must be positive");
        self.write(|tx| {
            let sql = "INSERT INTO wakeups (note, due_at, every_secs, created_at)
                       VALUES (?1, ?2, ?3, ?4)";
            tx.execute(sql, params![note, due_at, every_secs, now()])?;
            let id = tx.last_insert_rowid();
            append_event(tx, "wakeup", None, json!({ "what": "scheduled", "id": id }))?;
            Ok(Wakeup { id, note, due_at, every_secs })
        })
    }

    pub fn cancel_wakeup(&self, id: i64) -> Result<()> {
        self.write(|tx| {
            let removed = tx.execute("DELETE FROM wakeups WHERE id = ?1", [id])?;
            ensure!(removed == 1, "no wakeup w{id}");
            append_event(tx, "wakeup", None, json!({ "what": "cancelled", "id": id }))
        })
    }

    /// All scheduled wakeups, soonest first.
    pub fn wakeups(&self) -> Result<Vec<Wakeup>> {
        self.read(|conn| wakeups_due_by(conn, i64::MAX))
    }

    /// Posts every wakeup due at `now` as an event. A one-off is then removed; a recurring
    /// one moves to its next time after `now`, so intervals missed while busy fire once.
    pub(crate) fn fire_due_wakeups(&self, now: i64) -> Result<usize> {
        self.write(|tx| {
            let due = wakeups_due_by(tx, now)?;
            for wakeup in &due {
                assert!(wakeup.due_at <= now, "only due wakeups fire");
                let changed = match wakeup.every_secs {
                    Some(every) => {
                        let next = next_due(wakeup.due_at, every, now);
                        tx.execute(
                            "UPDATE wakeups SET due_at = ?2 WHERE id = ?1",
                            [wakeup.id, next],
                        )?
                    }
                    None => tx.execute("DELETE FROM wakeups WHERE id = ?1", [wakeup.id])?,
                };
                assert_eq!(changed, 1, "wakeup w{} changed inside its transaction", wakeup.id);
                self.insert_chat(tx, "event", &wakeup.event_text(), false)?;
            }
            Ok(due.len())
        })
    }
}

fn wakeups_due_by(conn: &Connection, by: i64) -> Result<Vec<Wakeup>> {
    let sql = "SELECT id, note, due_at, every_secs FROM wakeups WHERE due_at <= ?1
               ORDER BY due_at, id";
    let mut query = conn.prepare_cached(sql)?;
    let rows = query.query_map([by], |row| {
        Ok(Wakeup {
            id: row.get(0)?,
            note: row.get(1)?,
            due_at: row.get(2)?,
            every_secs: row.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// The first time after `now` on the schedule `due + k * every`.
fn next_due(due: i64, every: i64, now: i64) -> i64 {
    assert!(every > 0, "a recurring wakeup has a positive interval");
    assert!(due <= now, "only a due wakeup moves on");
    let next = due + ((now - due) / every + 1) * every;
    assert!(next > now && next - every <= now, "the next time is the first one after now");
    next
}

/// A length of time such as `90s`, `30m`, `2h` or `1d`, in seconds.
pub fn parse_span(text: &str) -> Result<i64> {
    let bad = || format!("`{text}` is not a time span like 90s, 30m, 2h or 1d");
    let text = text.trim();
    let unit = text.chars().last().with_context(bad)?;
    let scale = match unit {
        's' => 1,
        'm' => 60,
        'h' => 3600,
        'd' => 86_400,
        _ => anyhow::bail!(bad()),
    };
    let count: i64 = text[..text.len() - 1].parse().ok().with_context(bad)?;
    ensure!(count > 0, "{}", bad());
    count.checked_mul(scale).with_context(bad)
}

/// Seconds as the largest units that add up to them, e.g. `1h30m`.
pub fn span(secs: i64) -> String {
    assert!(secs > 0, "a span is positive");
    let mut left = secs;
    let mut out = String::new();
    for (unit, size) in [("d", 86_400), ("h", 3600), ("m", 60), ("s", 1)] {
        if left >= size {
            out.push_str(&format!("{}{unit}", left / size));
            left %= size;
        }
    }
    assert!(left == 0 && !out.is_empty());
    out
}

/// The next `HH:MM` in local time after `now`, as a Unix time.
pub fn next_local_time(text: &str, now: i64) -> Result<i64> {
    let bad = || format!("`{text}` is not a time of day like 09:30 or 17:00");
    let (hour, minute) = text.trim().split_once(':').with_context(bad)?;
    let hour: i32 = hour.parse().ok().filter(|h| (0..24).contains(h)).with_context(bad)?;
    let minute: i32 = minute.parse().ok().filter(|m| (0..60).contains(m)).with_context(bad)?;
    let today = local_time_on(now, 0, hour, minute)?;
    let at = if today > now { today } else { local_time_on(now, 1, hour, minute)? };
    assert!(at > now, "the chosen time is in the future");
    ensure!(at - now <= 25 * 3600, "{text} is more than a day away; use `wakeup in`");
    Ok(at)
}

/// `hour:minute` local time, `days` after the local date of `now`.
fn local_time_on(now: i64, days: i32, hour: i32, minute: i32) -> Result<i64> {
    let clock: libc::time_t = now;
    // SAFETY: an all-zero `tm` is valid; localtime_r writes only to it.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let filled = unsafe { libc::localtime_r(&clock, &mut tm) };
    ensure!(!filled.is_null(), "could not read the local time");
    tm.tm_mday += days;
    tm.tm_hour = hour;
    tm.tm_min = minute;
    tm.tm_sec = 0;
    tm.tm_isdst = -1;
    // SAFETY: mktime only normalizes the `tm` we own.
    let at = unsafe { libc::mktime(&mut tm) };
    ensure!(at != -1, "could not convert {hour:02}:{minute:02} to a time");
    Ok(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        Store::open(std::path::Path::new(":memory:")).unwrap()
    }

    #[test]
    fn spans_parse_and_print() {
        assert_eq!(parse_span("90s").unwrap(), 90);
        assert_eq!(parse_span("30m").unwrap(), 1800);
        assert_eq!(parse_span("2h").unwrap(), 7200);
        assert_eq!(parse_span("1d").unwrap(), 86_400);
        for bad in ["", "m", "0m", "-5m", "5", "1.5h", "5w"] {
            assert!(parse_span(bad).is_err(), "{bad}");
        }
        assert_eq!(span(5400), "1h30m");
        assert_eq!(span(3600), "1h");
        assert_eq!(span(2537), "42m17s");
    }

    #[test]
    fn a_recurring_wakeup_skips_missed_intervals() {
        assert_eq!(next_due(100, 60, 100), 160);
        assert_eq!(next_due(100, 60, 159), 160);
        assert_eq!(next_due(100, 60, 160), 220);
        assert_eq!(next_due(100, 60, 1000), 1060);
    }

    #[test]
    fn a_time_of_day_is_the_next_one() {
        let now = 1_765_800_000;
        let at = next_local_time("12:00", now).unwrap();
        assert!(at > now && at - now <= 24 * 3600);
        assert_eq!(
            next_local_time(&clock_of(at), at).unwrap(),
            next_local_time("12:00", at).unwrap()
        );
        assert!(next_local_time("24:00", now).is_err());
        assert!(next_local_time("noon", now).is_err());
    }

    fn clock_of(at: i64) -> String {
        let clock: libc::time_t = at;
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        assert!(!unsafe { libc::localtime_r(&clock, &mut tm) }.is_null());
        format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
    }

    #[test]
    fn due_wakeups_become_events_once() {
        let store = store();
        let once = store.add_wakeup("post the table", 100, None).unwrap();
        let every = store.add_wakeup("check CI", 100, Some(60)).unwrap();
        store.add_wakeup("later", 500, None).unwrap();
        assert_eq!(store.fire_due_wakeups(99).unwrap(), 0);
        assert_eq!(store.fire_due_wakeups(130).unwrap(), 2);
        assert_eq!(store.fire_due_wakeups(130).unwrap(), 0);
        let texts: Vec<_> = store.undelivered_chat().unwrap().into_iter().map(|m| m.text).collect();
        assert_eq!(
            texts,
            [
                format!("Wakeup w{}: post the table", once.id),
                format!("Wakeup w{} (every 1m): check CI", every.id)
            ]
        );
        let left = store.wakeups().unwrap();
        assert_eq!(
            left.iter().map(|w| (w.id, w.due_at)).collect::<Vec<_>>(),
            [(every.id, 160), (3, 500)]
        );
        store.cancel_wakeup(every.id).unwrap();
        assert!(store.cancel_wakeup(every.id).is_err());
        assert_eq!(store.fire_due_wakeups(1000).unwrap(), 1);
        assert!(store.wakeups().unwrap().is_empty());
    }
}
