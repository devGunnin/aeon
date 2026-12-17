"""Unrelated, disposable offline fixtures. Real Git and regular-file transfer."""

import io
import json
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
        self.git("init", "-qb", "main")
        self.git("config", "user.email", "fixture@example.org")
        self.git("config", "user.name", "fixture")
        (self.app / "obsolete").write_text("old")
        (self.app / ".gitignore").write_text("extra\n")
        self.base = self.commit(self.app)
        self.items = []
        self.initial = submission.committed(self.base, self.roots)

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
        self.items.append(
            {
                "id": number,
                "repo": "task",
                "branch": branch,
                "start_sha": start or self.base,
                "commit_sha": None,
            }
        )
        return work

    def collect(self):
        report = submission.select(self.items, self.base, self.initial, self.roots, self.logs)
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
        self.assertTrue(self.collect()["diagnostic_errors"])
        self.assertEqual(self.files["answer"], b"root")

    def test_git_diagnostic_failure_preserves_worker_output(self):
        work = self.worker()
        (work / "answer").write_text("worker")
        self.items[0]["commit_sha"] = self.commit(work)
        with patch.object(submission, "diff", side_effect=subprocess.TimeoutExpired("git", 30)):
            self.assertTrue(self.collect()["diagnostic_errors"])
            observed = submission.delivery(self.items, {"item-1"}, self.roots, self.logs)
        self.assertEqual(observed, "unknown")
        self.assertEqual(self.files["answer"], b"worker")

    def test_a_deletion_alone_can_own_the_submission(self):
        (self.worker() / "obsolete").unlink()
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

    def test_broad_directory_needs_review_and_excludes_asset_shelf(self):
        self.roots = [Path(".")]
        self.initial = submission.committed(self.base, self.roots)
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
        self.assertEqual(report["selected"], "source")
        self.assertEqual(self.files["answer"], b"real\n")
        self.assertNotIn("notes", self.files)
        self.assertIn("+scratch", (self.logs / "worker-1.diff").read_text())
        self.assertEqual(
            submission.delivery(self.items, {"item-1"}, self.roots, self.logs), "unknown"
        )

    def test_ordinary_smoke_requires_preserved_user_edits_and_worker_branch(self):
        self.home.mkdir()
        (self.home / "bus.jsonl").write_text('{"type":"register","job":{"id":"item-1"}}\n')
        (self.case / "intent").write_text("deliver")
        for folder in ("expected", "preserve"):
            (self.case / folder).mkdir()
        (self.case / "expected/answer").write_text("new")
        (self.case / "preserve/user").write_text("mine")
        (self.app / "user").write_text("mine")
        work = self.worker()
        (work / "answer").write_text("new")
        tip = self.commit(work)
        db = sqlite3.connect(self.home / "aeon.db")
        db.execute("CREATE TABLE items(id, repo, branch, commit_sha, start_sha)")
        db.execute("INSERT INTO items VALUES(1, 'task', 'job-1', ?, ?)", (tip, self.base))
        db.commit()
        db.close()
        self.assertEqual(delivery.smoke(self.case)["delivery"], "yes")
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
