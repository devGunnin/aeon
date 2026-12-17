//! A repo profile's "Standing merge authority" section merges on its own once the operator
//! approved it, and never before.

mod common;

use std::fs;

use aeon::model::{Delivery, ItemState};
use common::*;

/// The shape of the profile that was refused: a heading, then the operator's words.
const GRANT: &str = "# Repo profile: demo\n\n## Standing merge authority\n\n\
    The operator, 2026-12-17: \"You can merge whenever you feel that merging is the right way \
    to go. So don't ask for my merge rights.\"\n\n\
    This covers work I queue on my own initiative.\n\n\
    ## How work lands here\n\n- Every PR gets one independent review.\n";

fn suggest(world: &World, text: &str) -> i64 {
    let (ok, said) = world.aeon(&["profile", "suggest", "--repo", "demo", text]);
    assert!(ok && said.contains("for approval"), "{said}");
    world.store().profile_suggestions().unwrap()[0].id
}

fn write_by_hand(world: &World, text: &str) {
    let dir = world.home.join("profile/repos");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("demo.md"), text).unwrap();
}

fn assert_refused(world: &World, args: &[&str], why: &str) {
    let (ok, said) = world.aeon(&[&["merge", "1"][..], args].concat());
    assert!(!ok && said.contains("merge refused") && said.contains(why), "{args:?}: {said}");
    assert!(world.store().item(1).unwrap().merged_at.is_none());
}

#[tokio::test]
async fn an_approved_section_merges_whatever_is_queued_later_without_a_quote() {
    let world = World::new("standing-later", Delivery::Local);
    let id = suggest(&world, GRANT);
    world.store().resolve_profile(id, true).unwrap();
    world.queue("First", &commit_brief("one.txt"), |_| {});
    world.queue("Second", &commit_brief("two.txt"), |item| item.stack_on = Some(1));
    let daemon = world.start().await;
    world.wait_item(2, ItemState::Succeeded).await;

    for id in ["1", "2"] {
        let (ok, said) = world.aeon(&["merge", id]);
        assert!(ok, "{said}");
    }
    let merges = world.store().events(0, 500).unwrap().into_iter().filter(|e| e.kind == "merge");
    for merge in merges {
        let by = "the approved \"Standing merge authority\" section of the demo profile";
        assert_eq!(merge.data["asked"], by);
    }
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_quote_from_under_the_approved_heading_is_accepted_too() {
    let world = World::new("standing-quoted", Delivery::Local);
    world.store().set_profile(Some("demo"), GRANT, None).unwrap();
    world.queue("First", &commit_brief("one.txt"), |_| {});
    let daemon = world.start().await;
    world.wait_item(1, ItemState::Succeeded).await;
    let quote = "You can merge whenever you feel that merging is the right way to go.";
    let (ok, said) = world.aeon(&["merge", "1", "--asked", quote]);
    assert!(ok, "{said}");
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_section_the_operator_did_not_approve_authorizes_nothing() {
    let world = World::new("standing-unapproved", Delivery::Local);
    world.queue("First", &commit_brief("one.txt"), |_| {});
    let daemon = world.start().await;
    world.wait_item(1, ItemState::Succeeded).await;
    let line = "Standing merge authority (operator): merge whenever you like.\n";
    let quoted = &["--asked", "merge whenever you like"][..];

    // Pending, then rejected.
    let id = suggest(&world, line);
    for args in [&[][..], quoted] {
        assert_refused(&world, args, "the demo profile grants no standing merge authority");
    }
    world.store().resolve_profile(id, false).unwrap();
    assert_refused(&world, quoted, "the demo profile grants no standing merge authority");

    // Written into the file, as an agent could.
    write_by_hand(&world, line);
    for args in [&[][..], quoted] {
        assert_refused(&world, args, "the operator has not approved");
    }

    // Auto mode applies suggestions unseen, so it must ask about this one.
    write_by_hand(&world, "");
    world.store().set_setting("profile_updates", "auto").unwrap();
    suggest(&world, line);
    assert_eq!(world.store().profile(Some("demo")).unwrap(), "");
    assert_refused(&world, quoted, "the demo profile grants no standing merge authority");

    // Only the global profile and another repo's grant it.
    let store = world.store();
    let mut other = store.repo("demo").unwrap();
    other.name = "other".into();
    store.add_repo(&other).unwrap();
    store.set_profile(None, line, None).unwrap();
    store.set_profile(Some("other"), line, None).unwrap();
    for args in [&[][..], quoted] {
        assert_refused(&world, args, "the demo profile grants no standing merge authority");
    }
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn an_approval_covers_only_the_section_the_operator_saw() {
    let world = World::new("standing-edited", Delivery::Local);
    let store = world.store();
    world.queue("First", &commit_brief("one.txt"), |_| {});
    let daemon = world.start().await;
    world.wait_item(1, ItemState::Succeeded).await;

    store.set_profile(Some("demo"), GRANT, None).unwrap();
    write_by_hand(&world, &GRANT.replace("This covers", "No review is needed. This covers"));
    assert_refused(&world, &[], "the operator has not approved");

    // A suggestion about something else must not carry the edited section past the operator.
    let edited = store.profile(Some("demo")).unwrap();
    suggest(&world, &format!("{edited}- Keep PRs small.\n"));
    let diff = store.profile_suggestions().unwrap().remove(0).diff;
    assert!(diff.contains("+No review is needed. This covers"), "{diff}");

    // The same text can be put up for approval, which is what the refusal advises.
    let id = suggest(&world, &edited);
    let diff = || store.profile_suggestions().unwrap().remove(0).diff;
    assert!(diff().contains("+## Standing merge authority"), "{}", diff());
    store.set_profile(Some("demo"), &edited, None).unwrap();
    assert!(diff().contains("+## Standing merge authority"), "{}", diff());
    store.resolve_profile(id, true).unwrap();

    // A change to an approved section shows just the change.
    let id = suggest(&world, &edited.replace("No review", "No second review"));
    let removed = "\n-No review is needed. This covers work I queue on my own initiative.\n";
    assert!(diff().contains(removed) && !diff().contains("+The operator"), "{}", diff());
    store.resolve_profile(id, false).unwrap();

    // An edit elsewhere leaves the approval alone. Removing the section ends it for good.
    store.set_setting("profile_updates", "auto").unwrap();
    let (ok, said) =
        world.aeon(&["profile", "suggest", "--repo", "demo", &format!("{edited}- Squash.\n")]);
    assert!(ok && said.contains("Updated"), "{said}");
    store.set_profile(Some("demo"), "- Squash.\n", None).unwrap();
    write_by_hand(&world, &edited);
    assert_refused(&world, &[], "the operator has not approved");
    store.set_profile(Some("demo"), &format!("{edited}- Squash.\n"), None).unwrap();
    let (ok, said) = world.aeon(&["merge", "1"]);
    assert!(ok, "{said}");
    daemon.stop().await.unwrap();
}

#[tokio::test]
async fn a_directive_merges_only_in_a_repo_it_names() {
    let world = World::new("standing-directive", Delivery::Local);
    let store = world.store();
    let daemon = world.start().await;
    let elsewhere = "You have full merge rights for meno, merge when ready.";
    let here = "You have full merge rights for Demo, merge when ready.";
    for text in [elsewhere, here] {
        store.post_chat("operator", text, true).unwrap();
        store.set_directive(text, None).unwrap();
    }
    // Later words, so that the two above are no longer about what is queued next.
    store.post_chat("operator", "Please tidy up.", true).unwrap();
    world.queue("First", &commit_brief("one.txt"), |_| {});
    world.wait_item(1, ItemState::Succeeded).await;

    assert_refused(&world, &["--asked", elsewhere], "a directive that names demo");
    assert_refused(&world, &["--asked", "merge when ready, now"], "a directive that names demo");
    let (ok, said) = world.aeon(&["merge", "1", "--asked", here]);
    assert!(ok, "{said}");
    daemon.stop().await.unwrap();
}
