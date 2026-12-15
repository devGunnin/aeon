use super::*;
use crate::cards::tests::Desk;
use crate::cards::{Answer, Card};
use crate::items::Outcome;

const CHOICES: &str = "{\"title\": \"JSON or CSV?\", \"options\": [
    {\"label\": \"JSON\", \"detail\": \"keeps the types\"}, {\"label\": \"CSV\"}]}";

/// A written card about `item`, or about nothing, that also blocks `others`.
fn card(desk: &Desk, item: Option<i64>, others: &[i64]) -> Card {
    let asked = desk.ask("Which format?", |asked| {
        (asked.item, asked.blocks) = (item, others.to_vec());
    });
    desk.write(&asked.unwrap(), CHOICES).unwrap().0
}

fn told(desk: &Desk, card: &Card) -> Vec<(i64, bool)> {
    let card = desk.store.card(card.id).unwrap();
    card.told.iter().map(|told| (told.item, told.read)).collect()
}

fn held(desk: &Desk) -> Vec<i64> {
    let mut held: Vec<i64> = desk.store.read(holds).unwrap().into_keys().collect();
    held.sort_unstable();
    held
}

/// What the journal says after a message went out, and after the worker read its inbox.
fn journal(desk: &Desk, step: fn(&Store, &Transaction, i64) -> Result<()>, item: i64) {
    desk.store.write(|tx| step(&desk.store, tx, item)).unwrap();
}

#[test]
fn an_open_card_holds_what_waits_for_it_until_it_is_settled() {
    let desk = Desk::new();
    let (about, named, free) = (desk.queue(&[]), desk.queue(&[]), desk.queue(&[]));
    let direction = card(&desk, Some(about), &[named]);
    assert_eq!(held(&desk), [about, named]);
    desk.choose(&direction, "CSV").unwrap();
    assert!(held(&desk).is_empty());

    let moot = card(&desk, Some(about), &[]);
    desk.store.withdraw_card(moot.id, None).unwrap();
    assert!(held(&desk).is_empty(), "a card that stops mattering keeps nothing waiting");
    assert!(desk.store.take_answers(free, true).unwrap().is_none());
}

#[test]
fn only_the_kinds_that_say_so_hold_their_item_or_tell_it() {
    let desk = Desk::new();
    let running = desk.queue(&[]);
    assert!(desk.store.start_item(running).unwrap());
    let question = card(&desk, Some(running), &[]);
    assert_eq!(question.kind, Kind::Question);
    assert!(held(&desk).is_empty(), "its worker is at work already");
    desk.choose(&question, "JSON").unwrap();
    assert_eq!(told(&desk, &question), [(running, false)]);

    let shipped = desk.queue(&[]);
    desk.succeed(shipped, "abc1234def");
    let next = desk.queue(&[]);
    let merge = desk
        .ask("Merge it?", |r| (r.item, r.merge, r.blocks) = (Some(shipped), true, vec![next]))
        .unwrap();
    let merge = desk.pin(&merge, "main", "+one\n", |_| {});
    assert_eq!(held(&desk), [next]);
    desk.choose(&merge, "Merge").unwrap();
    assert_eq!(told(&desk, &merge), [(next, false)], "a merge is nothing its own worker does");
    let text = desk.store.take_answers(next, true).unwrap().unwrap().text;
    assert!(
        text.ends_with(
            "Their choice: Merge (authorizes this commit, no other)\n\
        The merge itself is the orchestrator's, never yours."
        ),
        "{text}"
    );
}

#[test]
fn the_next_run_starts_from_the_answers_nobody_read() {
    let desk = Desk::new();
    let item = desk.queue(&[]);
    let (first, second) = (card(&desk, Some(item), &[]), card(&desk, None, &[item]));
    desk.choose(&first, "JSON").unwrap();
    let words = Answer::Words("Both, JSON first".into());
    desk.store.resolve_card(second.id, &words).unwrap();

    let Handed { cards, text } = desk.store.take_answers(item, true).unwrap().unwrap();
    assert_eq!(cards, [first.id, second.id]);
    assert_eq!(
        text,
        "The operator answered card c1: JSON or CSV?\nTheir choice: JSON (keeps the types)\n\n\
         The operator answered card c2: JSON or CSV?\nIn their own words: Both, JSON first"
    );
    assert_eq!(told(&desk, &first), [(item, false)], "a prompt is read once the worker moves");
    desk.store.answers_read(item, &cards).unwrap();
    assert_eq!(told(&desk, &first), [(item, true)]);

    assert!(desk.store.take_answers(item, false).unwrap().is_none(), "its session knows them");
    let again = desk.store.take_answers(item, true).unwrap().unwrap();
    assert_eq!(again.cards, cards, "a fresh session knows nothing");
}

#[test]
fn an_answer_left_to_the_orchestrator_says_so_to_the_worker() {
    let desk = Desk::new();
    let item = desk.queue(&[]);
    let card = card(&desk, Some(item), &[]);
    desk.choose(&card, "You decide").unwrap();
    let text = desk.store.take_answers(item, true).unwrap().unwrap().text;
    assert!(text.contains("They leave it to the orchestrator."), "{text}");
    let event = desk.events().pop().unwrap();
    assert!(event.contains("Use your own judgement. Aeon hands it to #1."), "{event}");
}

#[test]
fn a_running_worker_has_read_an_answer_only_after_its_inbox_held_it() {
    let desk = Desk::new();
    let item = desk.queue(&[]);
    assert!(desk.store.start_item(item).unwrap());
    let card = card(&desk, Some(item), &[]);
    desk.choose(&card, "CSV").unwrap();
    let unread = |waits| [Unread { item, waits, ended: false }];
    assert_eq!(desk.store.unread_answers().unwrap(), unread(true));

    let handed = desk.store.hand_over(item, &[Step::Waiting], Step::Sending).unwrap();
    assert_eq!(handed.unwrap().cards, [card.id]);
    journal(&desk, Store::inbox_read, item);
    assert_eq!(told(&desk, &card), [(item, false)], "it was emptied before this came in");
    journal(&desk, Store::answers_sent, item);
    assert_eq!(desk.store.unread_answers().unwrap(), unread(false));
    journal(&desk, Store::inbox_read, item);
    assert_eq!(told(&desk, &card), [(item, true)]);
    assert!(desk.store.unread_answers().unwrap().is_empty());
}

#[test]
fn what_a_stopped_daemon_was_sending_is_sent_again() {
    let desk = Desk::new();
    let item = desk.queue(&[]);
    assert!(desk.store.start_item(item).unwrap());
    let card = card(&desk, Some(item), &[]);
    desk.choose(&card, "CSV").unwrap();
    desk.store.hand_over(item, &[Step::Waiting], Step::Sending).unwrap();
    assert!(!desk.store.unread_answers().unwrap()[0].waits);
    desk.store.resend_answers().unwrap();
    assert!(desk.store.unread_answers().unwrap()[0].waits);
}

#[test]
fn an_answer_that_came_too_late_is_told_once_and_goes_with_a_retry() {
    let desk = Desk::new();
    let item = desk.queue(&[]);
    assert!(desk.store.start_item(item).unwrap());
    let late = card(&desk, Some(item), &[]);
    desk.choose(&late, "CSV").unwrap();
    desk.store.answers_missed(item).unwrap();
    assert!(desk.store.unread_answers().unwrap()[0].waits, "its worker still runs");

    desk.store.finish_item(item, ItemState::Failed, &Outcome::default()).unwrap();
    assert!(desk.store.unread_answers().unwrap()[0].ended);
    let before = desk.events().len();
    desk.store.answers_missed(item).unwrap();
    desk.store.answers_missed(item).unwrap();
    let events = desk.events();
    assert_eq!(events.len(), before + 1);
    assert_eq!(
        events.last().unwrap(),
        "#1 ended before it read the operator's answer to card c1. `aeon retry 1` hands it over, \
         if that still matters."
    );

    // An answer that comes after the end is told with the answer itself.
    let after = card(&desk, Some(item), &[]);
    desk.choose(&after, "JSON").unwrap();
    assert!(desk.events().last().unwrap().contains("#1 gets it once you retry it."));
    assert!(desk.store.unread_answers().unwrap().is_empty());

    desk.store.retry_item(item, false).unwrap();
    assert_eq!(desk.store.take_answers(item, false).unwrap().unwrap().cards, [late.id, after.id]);
}

#[test]
fn nobody_is_told_about_work_that_was_cancelled_or_merged() {
    let desk = Desk::new();
    let (gone, kept) = (desk.queue(&[]), desk.queue(&[]));
    let asked = card(&desk, None, &[gone, kept]);
    desk.store.cancel_item(gone).unwrap();
    desk.choose(&asked, "CSV").unwrap();
    assert_eq!(told(&desk, &asked), [(kept, false)]);

    desk.store.cancel_item(kept).unwrap();
    let before = desk.events().len();
    desk.store.answers_missed(kept).unwrap();
    assert_eq!(desk.events().len(), before, "there is no retry that would still matter");
    assert!(desk.store.unread_answers().unwrap().is_empty());
}
