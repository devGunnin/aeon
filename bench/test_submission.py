"""Unrelated, disposable offline fixtures. Real Git and regular-file transfer."""

import io
import json
import signal
import sqlite3
import subprocess
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import agent
import delivery
import gate
import submission
import trial


class SubmissionTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.case = Path(tmp.name)
        self.app = self.case / "repo"
        self.home = self.case / "home"
        self.logs = self.case / "logs"
        self.app.mkdir()
        self.logs.mkdir()
        self.enterContext(patch.multiple(agent, APP=self.app, AEON=self.case / "aeon"))
        self.enterContext(patch.multiple(submission, APP=self.app, TRIAL=self.case))
        self.roots = agent.task_root(
            [self.app / p for p in ("answer", "obsolete", "extra")], "Aeon"
        )
        self.db = sqlite3.connect(self.case / "aeon/aeon.db", isolation_level=None)
        self.addCleanup(self.db.close)
        self.db.execute("CREATE TABLE items (id INTEGER, attempt INTEGER)")
        self.git("init", "-qb", "main")
        self.git("config", "user.email", "fixture@example.org")
        self.git("config", "user.name", "fixture")
        (self.app / "obsolete").write_text("old")
        (self.app / ".gitignore").write_text("extra\n")
        self.base = self.commit(self.app)
        self.items = []
        self.baseline()

    def baseline(self):
        submission.capture(self.app, self.case / "input", self.roots)
        self.initial = submission.files(self.case / "input", self.roots)

    def git(self, *args, cwd=None):
        return subprocess.check_output(["git", *args], cwd=cwd or self.app, text=True).strip()

    def commit(self, path):
        self.git("add", ".", cwd=path)
        self.git("commit", "-qm", "fixture", cwd=path)
        return self.git("rev-parse", "HEAD", cwd=path)

    def worker(self, start=None):
        number = len(self.items) + 1
        work = self.case / "aeon/worktrees/task" / str(number)
        branch = f"job-{number}"
        self.git("worktree", "add", "-qb", branch, work, start or self.base)
        self.db.execute("INSERT INTO items VALUES (?, 1)", (number,))
        submission.worker_start(work, self.roots)
        self.items.append(
            {
                "id": number,
                "attempt": 1,
                "repo": "task",
                "branch": branch,
                "start_sha": start or self.base,
                "commit_sha": None,
            }
        )
        return work

    def collect(self):
        report = submission.select(self.items, self.initial, self.roots, self.logs)
        stream = io.BytesIO()

        def docker_cp(args, stdout, **kwargs):
            self.assertEqual(args[2], "fixture:/trial/delivered/.")
            with tarfile.open(fileobj=stdout, mode="w") as archive:
                archive.add(self.case / "delivered", arcname=".")

        with patch.object(trial.subprocess, "run", docker_cp):
            trial.transfer("fixture", "/trial/delivered", [f"/app/{p}" for p in self.roots], stream)
        with tarfile.open(fileobj=stream) as archive:
            self.files = {p.name: archive.extractfile(p).read() for p in archive}
        return report

    def test_parent_and_absolute_writes_reach_one_root(self):
        parent = self.case / "aeon/orchestrator"
        (parent / "answer").write_text("new")
        (self.app / "obsolete").unlink()
        (self.app / "secret").write_text("private")
        self.assertEqual(self.collect()["selected"], "source")
        self.assertEqual(self.files, {"answer": b"new"})

    def test_missing_git_with_read_only_worker_preserves_root(self):
        self.worker()
        (self.app / "answer").write_text("root")
        (self.app / ".git").rename(self.app / ".saved")
        self.assertEqual(self.collect()["selected"], "source")
        self.assertIn("+root", (self.logs / "final.diff").read_text())
        self.assertEqual(self.files["answer"], b"root")

    def test_git_diagnostic_failure_preserves_worker_output(self):
        work = self.worker()
        (work / "answer").write_text("worker")
        self.items[0]["commit_sha"] = self.commit(work)
        with patch.object(submission, "diff", side_effect=subprocess.TimeoutExpired("git", 30)):
            self.assertTrue(self.collect()["diagnostic_errors"])
        with patch.object(submission, "git", side_effect=subprocess.TimeoutExpired("git", 30)):
            observed = submission.delivery(self.items, {"item-1"}, self.roots, self.logs)
        self.assertEqual(observed, "unknown")
        self.assertEqual(self.files["answer"], b"worker")

    def test_a_deletion_alone_can_own_the_submission(self):
        (self.worker() / "obsolete").unlink()
        (self.app / "obsolete").write_text("root edit")
        self.assertEqual(self.collect()["selected"], 1)
        self.assertEqual(self.files, {})

    def test_source_survives_review_and_scratch_commit(self):
        (self.app / "answer").write_text("absolute")
        self.worker()
        work = self.worker()
        (work / "notes").write_text("scratch")
        self.items[-1]["commit_sha"] = self.commit(work)
        self.assertEqual(self.collect()["writers"], {})
        self.assertEqual(self.files["answer"], b"absolute")
        self.assertEqual(submission.delivery(self.items, {"item-2"}, self.roots, self.logs), "no")

    def test_staged_untracked_ignored_and_deleted_outputs_survive_cleanup(self):
        work = self.worker()
        (work / "answer").write_text("staged")
        self.git("add", "answer", cwd=work)
        (work / "answer").write_text("final")
        (work / "extra").write_text("ignored")
        (work / "obsolete").unlink()
        submission.capture(work, self.case / "output-1", self.roots)
        self.git("worktree", "remove", "--force", work)
        self.assertEqual(self.collect()["selected"], 1)
        self.assertEqual(self.files, {"answer": b"final", "extra": b"ignored"})
        self.assertEqual(submission.delivery(self.items, {"item-1"}, self.roots, self.logs), "no")

    def test_dirty_tip_wins_whole_and_source_conflict_is_visible(self):
        work = self.worker()
        (work / "answer").write_text("new")
        self.items[0]["commit_sha"] = self.commit(work)
        (work / "answer").write_text("final")
        (self.app / "answer").write_text("source")
        (self.app / "extra").write_text("source only")
        self.assertEqual(self.collect()["source_conflicts"], ["answer", "extra"])
        self.assertEqual(self.files, {"answer": b"final", "obsolete": b"old"})
        self.assertIn("+source only", (self.logs / "source.diff").read_text())
        self.assertEqual(submission.delivery(self.items, {"item-1"}, self.roots, self.logs), "yes")
        self.assertIn("+new", (self.logs / "branch-1.diff").read_text())
        self.assertIn("+final", (self.logs / "final.diff").read_text())

    def test_stack_and_read_only_descendant(self):
        work = self.worker()
        (work / "answer").write_text("part")
        tip = self.items[0]["commit_sha"] = self.commit(work)
        self.git("worktree", "remove", work)
        self.worker(tip)
        (self.worker(tip) / "obsolete").unlink()
        self.assertEqual(self.collect()["selected"], 3)
        self.assertEqual(self.files, {"answer": b"part"})

    def test_python_caches_do_not_make_stacked_workers_compete(self):
        self.roots = [Path(".")]
        self.baseline()
        first = self.worker()
        (first / "answer.py").write_text("draft")
        tip = self.items[0]["commit_sha"] = self.commit(first)
        cache = first / "__pycache__"
        cache.mkdir()
        (cache / "answer.cpython-314.pyc").write_bytes(b"cache")
        review = self.worker(tip)
        (review / "answer.pyc").write_bytes(b"legacy cache")
        tip = self.items[1]["commit_sha"] = self.commit(review)
        final = self.worker(tip)
        (final / "answer.py").write_text("complete")
        self.items[2]["commit_sha"] = self.commit(final)
        (self.app / "answer.pyo").write_bytes(b"optimized cache")
        self.assertEqual(submission.committed(tip, self.roots), submission.blobs(review, self.roots))
        report = self.collect()
        self.assertEqual(report["selected"], 3)
        self.assertEqual(report["source_changes"], [])
        self.assertEqual(report["writers"], {1: ["answer.py"], 3: ["answer.py"]})
        self.assertEqual(self.files["answer.py"], b"complete")
        self.assertNotIn("answer.pyc", self.files)

    def test_only_bytecode_files_count_as_python_cache(self):
        self.roots = [Path(".")]
        self.baseline()
        work = self.worker()
        kept = ["data.pyc.json", "module.pyc/answer", "my__pycache__/answer"]
        for name in [*kept, "module.pyc/answer.pyc", "module.pyc/__pycache__/answer"]:
            (work / name).parent.mkdir(parents=True, exist_ok=True)
            (work / name).write_text("result")
        tip = self.items[0]["commit_sha"] = self.commit(work)
        self.assertEqual(submission.committed(tip, self.roots), submission.blobs(work, self.roots))
        report = self.collect()
        self.assertEqual(report["selected"], 1)
        self.assertEqual(report["writers"], {1: kept})

    def test_a_revert_does_not_make_the_parent_a_descendant(self):
        work = self.worker()
        (work / "answer").write_text("draft")
        tip = self.items[0]["commit_sha"] = self.commit(work)
        (self.worker(tip) / "answer").unlink()
        self.assertEqual(self.collect()["selected"], 2)
        self.assertNotIn("answer", self.files)

    def test_independent_workers_and_uninherited_dirty_edits_are_ambiguous(self):
        work = self.worker()
        (work / "answer").write_text("part")
        tip = self.items[0]["commit_sha"] = self.commit(work)
        (work / "extra").write_text("dirty")
        (self.worker(tip) / "obsolete").unlink()
        (self.worker() / "answer").write_text("independent")
        self.items.reverse()
        self.assertEqual(self.collect()["ambiguous_workers"], [1, 2, 3])
        self.assertEqual(self.files, {"obsolete": b"old"})
        self.assertIn("+dirty", (self.logs / "worker-1.diff").read_text())
        self.assertIn("+independent", (self.logs / "worker-3.diff").read_text())

    def test_stack_inherits_through_notes_only_commit(self):
        first = self.worker()
        (first / "answer").write_text("one")
        tip = self.items[-1]["commit_sha"] = self.commit(first)
        review = self.worker(tip)
        (review / "notes").write_text("review")
        tip = self.items[-1]["commit_sha"] = self.commit(review)
        final = self.worker(tip)
        (final / "answer").write_text("three")
        self.items[-1]["commit_sha"] = self.commit(final)
        self.items.reverse()
        self.assertEqual(self.collect()["selected"], 3)
        self.assertEqual(self.files["answer"], b"three")

    def cherry_picked(self, *, fix=None, squash=False, path="answer"):
        """The #380 and #360 shape: a review from the same start copies the first commit."""
        first = self.worker()
        (first / path).write_text("solved")
        tip = self.items[0]["commit_sha"] = self.commit(first)
        review = self.worker()
        self.git("cherry-pick", *(["--no-commit"] if squash else []), tip, cwd=review)
        if squash:
            self.git("commit", "-qm", "copy", cwd=review)
        if fix:
            (review / path).write_text(fix)
            message = ["--amend", "--no-edit"] if squash else ["-m", "fix"]
            self.git("commit", "-qa", *message, cwd=review)
        self.items[1]["commit_sha"] = self.git("rev-parse", "HEAD", cwd=review)

    def test_identical_outputs_from_separate_workers_are_one_result(self):
        self.cherry_picked()
        report = self.collect()
        self.assertEqual((report["selected"], report["identical_workers"]), (1, [1, 2]))
        self.assertNotIn("ambiguous_workers", report)
        self.assertEqual(self.files, {"answer": b"solved", "obsolete": b"old"})

    def test_a_fix_on_top_of_a_cherry_pick_carries_the_copied_output(self):
        self.cherry_picked(fix="fixed")
        report = self.collect()
        self.assertEqual(report["selected"], 2)
        self.assertNotIn("ambiguous_workers", report)
        self.assertEqual(self.files, {"answer": b"fixed", "obsolete": b"old"})

    def test_a_copy_never_committed_as_is_stays_an_independent_draft(self):
        self.cherry_picked(fix="fixed", squash=True)
        report = self.collect()
        self.assertEqual((report["selected"], report["ambiguous_workers"]), ("source", [1, 2]))
        self.assertIn("+fixed", (self.logs / "worker-2.diff").read_text())

    def test_a_copied_commit_without_declared_changes_leaves_the_input(self):
        self.cherry_picked(path="notes")
        report = self.collect()
        self.assertEqual((report["selected"], report["writers"]), ("source", {}))
        self.assertEqual(self.files, {"obsolete": b"old"})

    def test_a_merge_carries_an_executable_output(self):
        first = self.worker()
        (first / "answer").write_text("#!/bin/sh\n")
        (first / "answer").chmod(0o755)
        self.items[0]["commit_sha"] = self.commit(first)
        review = self.worker()
        self.git("merge", "-q", "--no-ff", "-m", "merge", "job-1", cwd=review)
        (review / "obsolete").unlink()
        self.items[1]["commit_sha"] = self.commit(review)
        self.assertEqual(self.collect()["selected"], 2)
        self.assertEqual(self.files, {"answer": b"#!/bin/sh\n"})

    def test_a_cherry_pick_does_not_carry_uncommitted_output(self):
        self.cherry_picked(fix="fixed")
        (self.case / "aeon/worktrees/task/1/extra").write_text("dirty")
        self.assertEqual(self.collect()["ambiguous_workers"], [1, 2])

    def test_a_merge_that_discards_the_other_output_stays_ambiguous(self):
        first = self.worker()
        (first / "answer").write_text("first")
        self.items[0]["commit_sha"] = self.commit(first)
        other = self.worker()
        (other / "answer").write_text("other")
        self.commit(other)
        self.git("merge", "-q", "-s", "ours", "--no-ff", "-m", "merge", "job-1", cwd=other)
        self.items[1]["commit_sha"] = self.git("rev-parse", "HEAD", cwd=other)
        report = self.collect()
        self.assertEqual((report["selected"], report["ambiguous_workers"]), ("source", [1, 2]))

    def test_drafts_that_carry_each_other_cannot_hand_over_to_a_third(self):
        for steps in (["two", "one"], ["one", "two"], ["three"]):
            work = self.worker()
            for text in steps:
                (work / "answer").write_text(text)
                self.items[-1]["commit_sha"] = self.commit(work)
        report = self.collect()
        self.assertEqual(report["ambiguous_workers"], [1, 2, 3])
        self.assertEqual(self.files, {"obsolete": b"old"})

    def test_reviews_reset_into_a_cycle_cannot_hang_selection(self):
        notes = self.worker()
        (notes / "notes").write_text("review")
        tip = self.items[-1]["commit_sha"] = self.commit(notes)
        self.worker(tip)
        self.items[-1]["commit_sha"] = self.base  # `git reset --hard` back to the base
        (self.worker() / "answer").write_text("answer")

        def hang(*_):
            raise TimeoutError("selection did not finish")

        signal.signal(signal.SIGALRM, hang)
        signal.alarm(5)
        try:
            report = self.collect()
        finally:
            signal.alarm(0)
        self.assertEqual((report["selected"], report["writers"]), (3, {3: ["answer"]}))

    def test_a_stack_and_an_identical_independent_draft_stay_ambiguous(self):
        first = self.worker()
        (first / "answer").write_text("draft")
        tip = self.items[0]["commit_sha"] = self.commit(first)
        fix = self.worker(tip)
        (fix / "answer").write_text("fixed")
        self.items[1]["commit_sha"] = self.commit(fix)
        twin = self.worker()
        (twin / "answer").write_text("draft")
        (twin / "notes").write_text("a separate commit")
        self.items[2]["commit_sha"] = self.commit(twin)
        report = self.collect()
        self.assertEqual((report["selected"], report.get("ambiguous_workers")), ("source", [1, 2, 3]))
        self.assertEqual(self.files, {"obsolete": b"old"})

    def test_a_stack_can_restore_an_earlier_draft(self):
        tip = self.base
        for answer in ("draft", "fixed", "draft"):
            work = self.worker(tip)
            (work / "answer").write_text(answer)
            tip = self.items[-1]["commit_sha"] = self.commit(work)
        report = self.collect()
        self.assertEqual(report["selected"], 3)
        self.assertNotIn("ambiguous_workers", report)
        self.assertNotIn("identical_workers", report)
        self.assertEqual(self.files["answer"], b"draft")

    def test_identical_drafts_beside_a_different_one_stay_ambiguous(self):
        self.cherry_picked()
        (self.worker() / "answer").write_text("other")
        report = self.collect()
        self.assertEqual(report["ambiguous_workers"], [1, 2, 3])
        self.assertNotIn("identical_workers", report)

    def retry_at_new_base(self):
        work = self.worker()
        self.git("worktree", "remove", work)
        (self.app / "answer").write_text("interim")
        start = self.items[0]["start_sha"] = self.commit(self.app)
        self.git("worktree", "add", "-qB", "job-1", work, start)
        return work

    def test_fresh_retry_at_new_base_does_not_claim_inherited_files(self):
        work = self.retry_at_new_base()
        submission.worker_start(work, self.roots)
        (self.app / "answer").write_text("final")
        report = self.collect()
        self.assertEqual(report["writers"], {})
        self.assertEqual(report["selected"], "source")
        self.assertEqual(self.files["answer"], b"final")

    def retry_at_same_base(self):
        self.git("config", "core.autocrlf", "false")
        self.git("config", "core.eol", "lf")
        (self.app / ".gitattributes").write_text("obsolete text\n")
        (self.app / "obsolete").write_bytes(b"old\n")
        self.base = self.commit(self.app)
        self.baseline()
        work = self.worker()
        self.assertEqual((work / "obsolete").read_bytes(), b"old\n")
        self.git("worktree", "remove", work)
        self.git("config", "core.eol", "crlf")
        self.git("worktree", "add", "-q", work, "job-1")
        self.assertEqual(self.git("rev-parse", "HEAD", cwd=work), self.base)
        self.assertEqual((work / "obsolete").read_bytes(), b"old\r\n")
        return work

    def test_recreated_checkout_at_same_commit_uses_its_own_bytes(self):
        work = self.retry_at_same_base()
        submission.worker_start(work, self.roots)
        self.assertEqual(self.git("status", "--porcelain", cwd=work), "")
        (self.app / "obsolete").write_text("final")
        self.assertEqual(self.collect()["writers"], {})
        self.assertEqual(self.files, {"obsolete": b"final"})

    def check_cancelled_retry(self, name):
        self.items[0].update(attempt=2, state="cancelled")
        (self.app / name).write_text("final")
        report = self.collect()
        self.assertEqual(report["writers"], {})
        self.assertEqual(report["selected"], "source")
        self.assertIn("No launch recorded", report["unlaunched"][1])
        self.assertNotIn("ambiguous_workers", report)
        self.assertEqual(self.files[name], b"final")
        self.assertTrue((self.logs / "worker-1.diff").exists())

    def test_cancelled_before_launch_at_new_base(self):
        self.retry_at_new_base()
        self.check_cancelled_retry("answer")

    def test_cancelled_before_launch_at_same_base(self):
        self.retry_at_same_base()
        self.check_cancelled_retry("obsolete")

    def test_old_exit_snapshot_cannot_supply_a_cancelled_retry(self):
        work = self.worker()
        (work / "answer").write_text("previous attempt")
        submission.capture(work, self.case / "output-1", self.roots)
        self.git("worktree", "remove", "--force", work)
        self.check_cancelled_retry("answer")

    def test_recreated_sibling_without_launch_cannot_veto_a_writer(self):
        (self.worker() / "answer").write_text("verified")
        retry = self.worker()
        self.git("worktree", "remove", retry)
        self.git("worktree", "add", "-q", retry, "job-2")
        self.items[1].update(attempt=2, state="cancelled")
        report = self.collect()
        self.assertEqual(report["selected"], 1)
        self.assertEqual(self.files["answer"], b"verified")
        self.assertIn("checkout", report["unlaunched"][2])
        self.assertTrue((self.logs / "worker-2.diff").exists())

    def failing_recorder(self):
        writer = self.worker()
        (writer / "answer").write_text("verified")
        self.items[0]["commit_sha"] = self.commit(writer)
        retry = self.worker()
        self.git("worktree", "remove", retry)
        self.git("worktree", "add", "-q", retry, "job-2")
        (self.app / "answer").write_text("root")

        # Fail before the recorder can clear attempt 1, even when running as root.
        (self.case / "roots.json").rename(self.case / "saved")
        recorder = self.case / "submission.py"
        recorder.write_text(
            Path(submission.__file__).read_text().replace('"/trial"', repr(str(self.case)))
        )
        wrapper = self.case / "codex"
        wrapper.write_text(
            Path(__file__)
            .with_name("record.sh")
            .read_text()
            .replace("/trial", str(self.case))
            .replace("/tools/submission.py", str(recorder))
        )
        wrapper.chmod(0o755)
        stub = self.case / "codex.bin"
        stub.touch(mode=0o755)

        def launch(body, *, resume=False, code=0):
            self.items[1]["attempt"] += 1
            self.db.execute("UPDATE items SET attempt = attempt + 1 WHERE id = 2")
            stub.write_text("#!/bin/sh\nset -e\n" + body + "\n")
            args = ["exec", *(["resume"] if resume else []), "-m", "fixture", "--effort=low"]
            result = subprocess.run(
                [wrapper, *args],
                cwd=retry,
                env={
                    "HOME": str(self.case),
                    "TAU_RUN": "item-2",
                    "TRIAL_ENGINE": "codex",
                    "TRIAL_MODEL": "fixture",
                    "TRIAL_EFFORT": "low",
                },
                capture_output=True,
                check=False,
                timeout=10,
            )
            self.assertEqual(result.returncode, code, result.stderr)

        return retry, launch

    def retained_after_failure(self):
        retry, launch = self.failing_recorder()
        launch('mv "$HOME/saved" "$HOME/roots.json"\necho competing >answer\nexit 7', code=7)
        self.assertEqual((self.case / "attempt-2").read_text(), "1")
        self.assertEqual((self.case / "output-2/answer").read_text(), "competing\n")
        return retry, launch

    def check_uncertain_worker(self):
        report = self.collect()
        self.assertEqual(self.files["answer"], b"root")
        self.assertNotIn("unlaunched", report)
        self.assertIn(2, report["unavailable"])
        self.assertTrue(report["diagnostic_errors"])
        self.assertIn("+competing", (self.logs / "worker-2.diff").read_text())

    def test_failed_launch_record_does_not_make_a_competing_worker_unlaunched(self):
        self.retained_after_failure()
        self.check_uncertain_worker()

    def test_new_session_cannot_adopt_an_earlier_edit_as_input(self):
        retry, launch = self.retained_after_failure()
        launch("echo ran >notes")
        self.assertEqual((retry / "notes").read_text(), "ran\n")
        self.check_uncertain_worker()

    def test_resume_after_cleanup_keeps_missing_baseline_uncertain(self):
        retry, launch = self.retained_after_failure()
        self.items[1]["commit_sha"] = self.commit(retry)
        self.git("worktree", "remove", retry)
        self.git("worktree", "add", "-q", retry, "job-2")
        launch("echo resumed >extra", resume=True)
        launch("exit 0")
        self.check_uncertain_worker()
        self.assertIn("+resumed", (self.logs / "worker-2.diff").read_text())

    def test_fresh_replacement_recovers_after_missing_baseline(self):
        retry, launch = self.retained_after_failure()
        self.git("worktree", "remove", "--force", retry)
        self.git("worktree", "add", "-q", retry, "job-2")
        launch("exit 0")
        report = self.collect()
        self.assertNotIn("unavailable", report)
        self.assertEqual(self.files["answer"], b"verified")

    def test_uncertain_commit_keeps_diff_after_both_snapshots_failed(self):
        retry, launch = self.failing_recorder()
        launch("echo competing >answer\ngit add answer\ngit commit -qm competing")
        self.items[1]["commit_sha"] = self.git("rev-parse", "HEAD", cwd=retry)
        self.git("worktree", "remove", retry)
        self.assertFalse((self.case / "output-2").exists())
        self.check_uncertain_worker()

    def test_uncertain_worker_keeps_both_committed_and_dirty_evidence(self):
        retry, _ = self.retained_after_failure()
        self.items[1]["commit_sha"] = self.commit(retry)
        (retry / "answer").write_text("dirty")
        self.assertEqual(self.collect()["selected"], "source")
        self.assertIn("+dirty", (self.logs / "worker-2.diff").read_text())
        self.assertIn("+competing", (self.logs / "worker-2-commit.diff").read_text())

    def test_stale_exit_cannot_veto_a_saved_writer(self):
        for number, answer in enumerate(("verified", "stale"), 1):
            work = self.worker()
            (work / "answer").write_text(answer)
            submission.capture(work, self.case / f"output-{number}", self.roots)
            self.git("worktree", "remove", "--force", work)
        self.items[1].update(attempt=2, state="cancelled")
        report = self.collect()
        self.assertEqual(report["selected"], 1)
        self.assertEqual(self.files["answer"], b"verified")
        self.assertIn("attempt", report["unlaunched"][2])
        self.assertIn("+stale", (self.logs / "worker-2.diff").read_text())

    def test_conflicting_checkout_and_launch_evidence_keeps_root(self):
        (self.worker() / "answer").write_text("verified")
        retry = self.worker()
        self.git("worktree", "remove", retry)
        self.git("worktree", "add", "-q", retry, "job-2")
        (retry / "answer").write_text("uncertain")
        (self.app / "answer").write_text("root")
        report = self.collect()
        self.assertEqual(report["selected"], "source")
        self.assertIn(2, report["unavailable"])
        self.assertEqual(report["ambiguous_workers"], [1])
        self.assertIn("+uncertain", (self.logs / "worker-2.diff").read_text())

    def test_old_attempt_with_unidentified_live_tree_remains_uncertain(self):
        (self.worker() / "answer").write_text("verified")
        other = self.worker()
        (other / "answer").write_text("possibly retained")
        (other / ".git").unlink()
        self.items[1].update(attempt=2, state="cancelled")
        report = self.collect()
        self.assertEqual(report["selected"], "source")
        self.assertIn(2, report["unavailable"])
        self.assertIn("+possibly retained", (self.logs / "worker-2.diff").read_text())

    def test_resume_rebinds_the_original_baseline_and_discards_previous_exit(self):
        work = self.worker()
        (work / "answer").write_text("committed")
        self.items[0]["commit_sha"] = self.commit(work)
        submission.capture(work, self.case / "output-1", self.roots)
        self.git("worktree", "remove", work)
        self.git("worktree", "add", "-q", work, "job-1")
        self.items[0]["attempt"] = 2
        self.db.execute("UPDATE items SET attempt = 2")
        submission.worker_start(work, self.roots, resume=True)
        self.assertFalse((self.case / "output-1").exists())
        (work / "extra").write_text("dirty")
        self.assertEqual(self.collect()["writers"], {1: ["answer", "extra"]})
        self.assertEqual(self.files["extra"], b"dirty")

    def test_cancelled_retry_preserves_retained_edits(self):
        (self.worker() / "answer").write_text("earlier edit")
        self.items[0].update(attempt=2, state="cancelled")
        self.assertEqual(self.collect()["selected"], 1)
        self.assertEqual(self.files["answer"], b"earlier edit")

    def test_new_session_in_retained_checkout_keeps_earlier_edits(self):
        work = self.worker()
        (work / "answer").write_text("committed")
        self.items[0]["commit_sha"] = self.commit(work)
        (work / "answer").write_text("dirty")
        submission.worker_start(work, self.roots)
        self.assertEqual(self.collect()["selected"], 1)
        self.assertEqual(self.files["answer"], b"dirty")

    def test_resumed_worker_and_stack_survive_missing_git(self):
        first = self.worker()
        (first / "answer").write_text("one")
        tip = self.items[-1]["commit_sha"] = self.commit(first)
        final = self.worker(tip)
        (final / "answer").write_text("two")
        submission.worker_start(final, self.roots)
        (final / ".git").unlink()
        (self.app / ".git").rename(self.case / "saved-git")
        self.assertEqual(self.collect()["selected"], 2)
        self.assertEqual(self.files["answer"], b"two")
        self.assertIn("+two", (self.logs / "final.diff").read_text())

    def test_review_cannot_hide_uninherited_dirty_changes(self):
        first = self.worker()
        (first / "answer").write_text("one")
        tip = self.items[-1]["commit_sha"] = self.commit(first)
        (first / "extra").write_text("uncommitted")
        review = self.worker(tip)
        (review / "notes").write_text("review")
        tip = self.items[-1]["commit_sha"] = self.commit(review)
        (self.worker(tip) / "answer").write_text("three")
        self.assertEqual(self.collect()["ambiguous_workers"], [1, 3])
        self.assertIn("+uncommitted", (self.logs / "worker-1.diff").read_text())

    def test_normalized_input_does_not_count_as_an_edit(self):
        self.roots = [Path(".")]
        (self.app / ".gitattributes").write_text("obsolete text eol=lf\n")
        (self.app / "obsolete").write_bytes(b"unchanged\r\n")
        self.base = self.commit(self.app)
        self.baseline()
        self.assertEqual((self.worker() / "obsolete").read_bytes(), b"unchanged\n")
        (self.worker() / "answer").write_text("completed")
        report = self.collect()
        self.assertEqual(report["source_changes"], [])
        self.assertEqual(report["writers"], {2: ["answer"]})
        self.assertEqual(self.files["answer"], b"completed")

    def test_root_scratch_cannot_displace_worker_in_broad_directory(self):
        self.roots = [Path(".")]
        self.baseline()
        (self.app / "notes").write_text("scratch")
        (self.worker() / "answer").write_text("completed")
        report = self.collect()
        self.assertEqual(report["ambiguous_source"], 1)
        self.assertEqual(self.files["answer"], b"completed")
        self.assertIn("+scratch", (self.logs / "source.diff").read_text())

    def test_exact_root_file_wins_over_broad_worker_scratch(self):
        self.roots = [Path("answer"), Path("docs")]
        self.baseline()
        work = self.worker()
        (work / "docs").mkdir()
        (work / "docs/notes").write_text("scratch")
        (self.app / "answer").write_text("absolute")
        self.assertEqual(self.collect()["selected"], "source")
        self.assertEqual(self.files, {"answer": b"absolute"})
        self.assertIn("+scratch", (self.logs / "worker-1.diff").read_text())

    def test_reverted_exact_file_does_not_displace_root_answer(self):
        self.roots = [Path("answer"), Path("docs")]
        self.baseline()
        first = self.worker()
        (first / "answer").write_text("temporary")
        tip = self.items[0]["commit_sha"] = self.commit(first)
        final = self.worker(tip)
        (final / "answer").unlink()
        (final / "docs").mkdir()
        (final / "docs/notes").write_text("scratch")
        self.items[1]["commit_sha"] = self.commit(final)
        (self.app / "answer").write_text("final")
        report = self.collect()
        self.assertEqual(self.files, {"answer": b"final"})
        self.assertEqual(report["selected"], "source")
        self.assertNotIn("ambiguous_source", report)
        self.assertIn("+scratch", (self.logs / "worker-2.diff").read_text())

    def test_inherited_exact_edit_retains_priority_through_review(self):
        self.roots = [Path("answer"), Path("docs")]
        self.baseline()
        first = self.worker()
        (first / "answer").write_text("inherited")
        tip = self.items[0]["commit_sha"] = self.commit(first)
        review = self.worker(tip)
        (review / "notes").write_text("review")
        tip = self.items[1]["commit_sha"] = self.commit(review)
        final = self.worker(tip)
        (final / "docs").mkdir()
        (final / "docs/notes").write_text("last")
        (self.app / "answer").write_text("root")
        self.items.reverse()
        self.assertEqual(self.collect()["selected"], 3)
        self.assertEqual(self.files, {"answer": b"inherited", "docs/notes": b"last"})

    def test_worker_priority_uses_original_checkout_bytes_across_resumes(self):
        self.roots = [Path("obsolete"), Path("docs")]
        (self.app / ".gitattributes").write_text("obsolete text eol=lf\n")
        (self.app / "obsolete").write_bytes(b"old\r\n")
        self.base = self.commit(self.app)
        self.baseline()
        work = self.worker()
        self.assertEqual((work / "obsolete").read_bytes(), b"old\n")
        (work / "obsolete").write_text("temporary")
        submission.worker_start(work, self.roots)
        (work / "obsolete").write_bytes(b"old\n")
        (work / "docs").mkdir()
        (work / "docs/notes").write_text("scratch")
        (self.app / "obsolete").write_text("root")
        self.assertEqual(self.collect()["selected"], "source")
        self.assertEqual(self.files, {"obsolete": b"root"})

    def test_exact_worker_file_wins_over_broad_root_scratch(self):
        self.roots = [Path("answer"), Path("docs")]
        self.baseline()
        (self.app / "docs").mkdir()
        (self.app / "docs/notes").write_text("scratch")
        (self.worker() / "answer").write_text("completed")
        report = self.collect()
        self.assertNotIn("ambiguous_source", report)
        self.assertEqual(self.files, {"answer": b"completed"})
        self.assertIn("+scratch", (self.logs / "source.diff").read_text())

    def test_missing_start_evidence_keeps_root_and_worker_diff(self):
        (self.worker() / "answer").write_text("worker")
        (self.case / "start-1.json").unlink()
        (self.logs / "snapshot-warnings.txt").write_text("item-1 start snapshot failed")
        report = self.collect()
        self.assertEqual(report["selected"], "source")
        self.assertIn(1, report["unavailable"])
        self.assertTrue(report["diagnostic_errors"])
        self.assertIn("+worker", (self.logs / "worker-1.diff").read_text())

    def test_broad_directory_needs_review_and_excludes_asset_shelf(self):
        self.roots = [Path(".")]
        self.baseline()
        shelf = self.app / ".aeon"
        shelf.mkdir()
        (shelf / "assets").symlink_to(self.case)
        (shelf / ".gitignore").write_text("# Aeon asset shelf\n/assets\n/.gitignore\n")
        work = self.worker()
        subprocess.run(
            ["sh", "-c", 'echo real > "$1"; echo scratch > notes', "write", self.app / "answer"],
            cwd=work,
            check=True,
        )
        self.items[0]["commit_sha"] = self.commit(work)
        report = self.collect()
        self.assertEqual(report["source_changes"], ["answer"])
        self.assertIn("answer", report["source_conflicts"])
        self.assertEqual(report["ambiguous_source"], 1)
        self.assertEqual(report["selected"], 1)
        self.assertNotIn("answer", self.files)
        self.assertEqual(self.files["notes"], b"scratch\n")
        self.assertIn("+real", (self.logs / "source.diff").read_text())
        self.assertEqual(
            submission.delivery(self.items, {"item-1"}, self.roots, self.logs), "unknown"
        )

    def test_delivery_checks_the_current_branch(self):
        work = self.worker()
        (work / "answer").write_text("new")
        tip = self.items[0]["commit_sha"] = self.commit(work)
        (work / "notes").write_text("notes")
        self.commit(work)
        self.assertEqual(submission.delivery(self.items, {"item-1"}, self.roots, self.logs), "yes")
        self.git("revert", "--no-edit", tip, cwd=work)
        self.assertEqual(submission.delivery(self.items, {"item-1"}, self.roots, self.logs), "no")
        evidence = (self.logs / "branch-1.diff").read_text()
        self.assertIn(f"Recorded {tip}", evidence)
        self.assertIn(self.git("rev-parse", "job-1"), evidence)
        self.assertNotIn("+new", evidence)

    def test_ordinary_smoke_requires_preserved_user_edits_and_worker_branch(self):
        self.home.mkdir()
        (self.home / "bus.jsonl").write_text('{"type":"register","job":{"id":"item-1"}}\n')
        (self.case / "intent").write_text("deliver")
        for folder in ("expected", "preserve"):
            (self.case / folder).mkdir()
        (self.case / "expected/answer").write_text("new")
        (self.case / "preserve/user").write_text("mine")
        (self.app / "user").write_text("staged")
        self.git("add", "user")
        (self.app / "user").write_text("mine")
        subprocess.check_call([sys.executable, delivery.__file__, "prepare", self.case])
        work = self.worker()
        (work / "answer").write_text("new")
        tip = self.commit(work)
        db = sqlite3.connect(self.home / "aeon.db")
        db.execute("CREATE TABLE items(id, repo, branch, commit_sha, start_sha)")
        db.execute("INSERT INTO items VALUES(1, 'task', 'job-1', ?, ?)", (tip, self.base))
        db.commit()
        db.close()
        self.assertEqual(delivery.smoke(self.case)["delivery"], "yes")
        staged = self.case / "staged"
        staged.rename(self.case / "saved")
        self.assertEqual(delivery.smoke(self.case)["delivery"], "unknown")
        (self.case / "saved").rename(staged)
        self.git("reset", "-q", "HEAD", "--", "user")
        self.assertEqual((self.app / "user").read_text(), "mine")
        self.assertEqual(delivery.smoke(self.case)["delivery"], "no")
        self.assertFalse(delivery.smoke(self.case)["staged_preserved"])
        (self.app / "user").write_text("staged")
        self.git("add", "user")
        (self.app / "user").unlink()
        self.assertEqual(delivery.smoke(self.case)["delivery"], "no")
        cases = [self.case]
        for intent in ("draft", "report"):
            case = self.case / intent
            case.mkdir()
            (case / "home").symlink_to(self.home)
            (case / "intent").write_text(intent)
            cases.append(case)
        result = subprocess.check_output(
            [sys.executable, delivery.__file__, "smoke", *cases], text=True
        )
        self.assertIn("delegated 1/1 (100.0%), branch delivery 0/1 (0.0%)", result)


class RateTests(unittest.TestCase):
    def test_review_changes_only_delivery_and_keeps_the_recorded_grade(self):
        row = {
            "arm": "Aeon",
            "panel": "scored",
            "id": "copy",
            "task": "copy",
            "rep": 1,
            "status": "pass",
            "reward": 1,
            "checks_passed": 2,
            "checks_total": 2,
            "seconds": 2,
            "cost": None,
            "tokens": None,
            "agent_status": "finished",
            "delivery": "unknown",
            "delegated": True,
        }
        run = {"trials": [row], "seconds": 3, "baseline": []}
        summary, code = gate.summarize(run)
        self.assertEqual(code, 0)
        self.assertIn("pass 1/1 (100.0%)", summary)
        self.assertIn("checks 2/2 (100.0%)", summary)
        self.assertIn("branch delivery 0/1 (0.0%), unknown 1", summary)
        with tempfile.TemporaryDirectory() as tmp:
            results, review = Path(tmp) / "results.json", Path(tmp) / "review.json"
            results.write_text(json.dumps(run))
            review.write_text('{"copy":"yes"}')
            result = subprocess.check_output(
                [sys.executable, delivery.__file__, "review", results, review], text=True
            )
            self.assertIn("branch delivery 1/1 (100.0%), unknown 0", result)
            self.assertEqual(json.loads(results.read_text()), run)

    def test_delivery_includes_verifier_infra_and_unknown_but_excludes_stops(self):
        row = {
            "arm": "Aeon",
            "panel": "scored",
            "agent_status": "finished",
            "id": "x",
            "delivery": "yes",
            "delegated": True,
            "status": "infra",
        }
        rows = [
            row,
            dict(row, id="y", delivery="unknown"),
            dict(row, agent_status="spend"),
            dict(row, agent_status=None),
            dict(row, panel="exploratory", delivery="no", delegated=False),
        ]
        scored, exploratory = delivery.panels(rows)
        self.assertIn("delegated 2/2 (100.0%), branch delivery 1/2 (50.0%), unknown 1 (y)", scored)
        self.assertIn(
            "exploratory completed 1 | delegated 0/1 (0.0%), branch delivery 0/1", exploratory
        )
