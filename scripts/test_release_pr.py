"""Regression tests for release PR checks and asset publication."""

import json
import os
import subprocess
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory


class ReleasePrChecksTests(unittest.TestCase):
    def verify(self, rollup, runs, *, head="new-head", token="app"):
        with TemporaryDirectory() as directory:
            tools = Path(directory)
            for name, body in {
                "gh": """case "$1 $2" in
    'pr view') printf '%s\n' "$PR_JSON" ;;
    'run list') printf '%s\n' "$RUNS_JSON" ;;
    *) exit 2 ;;
esac""",
                "sleep": "exit 0",
            }.items():
                tool = tools / name
                tool.write_text(f"#!/bin/sh\n{body}\n")
                tool.chmod(0o755)
            return subprocess.run(
                [
                    Path(__file__).with_name("release-pr.sh"),
                    "verify",
                    "55",
                    "release-branch",
                    "new-head",
                ],
                env={
                    **os.environ,
                    "PATH": f"{tools}:{os.environ['PATH']}",
                    "PR_JSON": json.dumps(
                        {"headRefOid": head, "statusCheckRollup": rollup}
                    ),
                    "RUNS_JSON": json.dumps(runs),
                    "RELEASE_PR_TOKEN": token,
                },
                capture_output=True,
                text=True,
                check=False,
            )

    def test_reports_rerun_when_pr_head_moves(self):
        result = self.verify([], [], head="old-head")
        self.assertEqual(result.returncode, 1)
        self.assertIn("moved past new-head", result.stdout)

    def test_approval_required_run_cannot_be_replaced_by_branch_checks(self):
        rollup = [
            {"name": "check", "workflowName": "CI"},
            {"name": "title", "workflowName": "Commit style"},
        ]
        waiting_ci = {
            "workflowName": "CI",
            "createdAt": "2026-11-26T00:00:00Z",
            "status": "completed",
            "conclusion": "action_required",
        }
        result = self.verify(rollup, [waiting_ci])
        self.assertEqual(result.returncode, 1)
        self.assertIn("GitHub requires approval", result.stdout)

        latest_ci = {
            **waiting_ci,
            "createdAt": "2026-11-26T00:00:01Z",
            "status": "in_progress",
            "conclusion": "",
        }
        result = self.verify(rollup, [latest_ci, waiting_ci])
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_builtin_token_reports_failed_to_attach_checks(self):
        result = self.verify(
            [{"name": "title", "workflowName": "Commit style"}],
            [],
            token="github",
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("Approve workflows to run", result.stdout)


class ReleasePublicationTests(unittest.TestCase):
    tag = "v0.0.34"
    tag_object = "a" * 40
    annotated_commit = "c" * 40
    version = tag.removeprefix("v")
    release_id = "77"
    packages = (
        f"daedalus-{tag}-x86_64-unknown-linux-gnu.tar.gz",
        f"daedalus-{tag}-aarch64-unknown-linux-gnu.tar.gz",
        f"daedalus-{tag}-aarch64-apple-darwin.tar.gz",
        f"daedalus-{tag}-x86_64-pc-windows-msvc.zip",
        f"daedalus-{version}-amd64.deb",
        f"daedalus-{version}-arm64.deb",
        f"daedalus-{version}-1-x86_64.pkg.tar.zst",
        f"daedalus-{version}-arm64.pkg",
        f"daedalus-{version}-x86_64.pkg",
        f"daedalus-{version}-x64.msi",
        f"daedalus-ui-{version}-linux-x86_64",
        f"daedalus-ui-{version}-linux-x86_64.api",
        f"daedalus-ui-{version}-linux-arm64",
        f"daedalus-ui-{version}-linux-arm64.api",
        f"daedalus-ui-{version}-macos-arm64",
        f"daedalus-ui-{version}-macos-arm64.api",
        f"daedalus-ui-{version}-macos-x86_64",
        f"daedalus-ui-{version}-macos-x86_64.api",
        f"daedalus-ui-{version}-windows-x86_64.exe",
        f"daedalus-ui-{version}-windows-x86_64.exe.api",
    )

    def run_release(
        self,
        *args,
        draft=True,
        omitted=None,
        unusable=None,
        moved=False,
        ci=None,
        annotated=False,
        wrong_tag_object=False,
        changed_draft=None,
    ):
        assets = [
            {"name": file, "size": 1, "state": "uploaded"}
            for package in self.packages
            for file in (package, package + ".sha256")
            if file != omitted
        ]
        if unusable:
            file, properties = unusable
            next(asset for asset in assets if asset["name"] == file).update(properties)
        with TemporaryDirectory() as directory:
            tools = Path(directory)
            sleep = tools / "sleep"
            sleep.write_text("#!/bin/sh\nexit 1\n")
            sleep.chmod(0o755)
            gh = tools / "gh"
            gh.write_text(
                """#!/bin/sh
printf '%s\n' "$*" >> "$CALLS"
case "$*" in
    'release view v0.0.34 --json databaseId,isDraft,isPrerelease,tagName')
        printf '%s\n' "$DRAFT" ;;
    'api repos/{owner}/{repo}/git/ref/tags/v0.0.34')
        printf '%s\n' "$REF" ;;
    'api repos/{owner}/{repo}/git/tags/'*)
        [ "$2" = "repos/{owner}/{repo}/git/tags/$TAG_OBJECT" ] || exit 3
        printf '%s\n' "$ANNOTATED_TAG" ;;
    'api --method GET repos/{owner}/{repo}/actions/workflows/ci.yml/runs '*)
        [ "$5 $6 $7 $8" = '-f branch=master -f event=push' ] || exit 3
        [ "$9 ${10} ${11} ${12}" = "-f head_sha=$COMMIT_SHA -F per_page=1" ] || exit 3
        : > "$CI_CHECKED"
        printf '%s\n' "$CI" ;;
    'api repos/{owner}/{repo}/releases/77')
        if [ -f "$CI_CHECKED" ]; then
            printf '%s\n' "$RELEASE_AFTER_CI"
        else
            printf '%s\n' "$RELEASE"
        fi ;;
    'api --method PATCH repos/{owner}/{repo}/releases/77 '*)
        [ "$5 $6 $7 $8" = '-F draft=false -f make_latest=legacy' ] || exit 3
        printf '%s\n' "$PUBLISHED" ;;
    *) exit 2 ;;
esac
"""
            )
            gh.chmod(0o755)
            calls = tools / "calls"
            output = tools / "output"
            calls.touch()
            output.touch()
            release = {
                "id": int(self.release_id),
                "draft": draft,
                "prerelease": False,
                "tag_name": self.tag,
                "assets": assets,
                "html_url": f"https://example.test/releases/{self.tag}",
            }
            result = subprocess.run(
                [Path(__file__).with_name("release-pr.sh"), *args],
                env={
                    **os.environ,
                    "PATH": f"{tools}:{os.environ['PATH']}",
                    "CALLS": str(calls),
                    "GITHUB_OUTPUT": str(output),
                    "DRAFT": json.dumps(
                        {
                            "databaseId": int(self.release_id),
                            "isDraft": draft,
                            "isPrerelease": False,
                            "tagName": self.tag,
                        }
                    ),
                    "REF": json.dumps(
                        {
                            "ref": f"refs/tags/{self.tag}",
                            "object": {
                                "type": "tag" if annotated else "commit",
                                "sha": "b" * 40 if moved else self.tag_object,
                            },
                        }
                    ),
                    "RELEASE": json.dumps(release),
                    "CI_CHECKED": str(tools / "ci-checked"),
                    "RELEASE_AFTER_CI": json.dumps(
                        {**release, **(changed_draft or {})}
                    ),
                    "PUBLISHED": json.dumps({**release, "draft": False}),
                    "TAG_OBJECT": self.tag_object,
                    "ANNOTATED_TAG": json.dumps(
                        {
                            "sha": "e" * 40 if wrong_tag_object else self.tag_object,
                            "object": {"sha": self.annotated_commit, "type": "commit"},
                        }
                    ),
                    "COMMIT_SHA": self.annotated_commit
                    if annotated
                    else self.tag_object,
                    "CI": json.dumps(
                        {
                            "workflow_runs": [self.ci_run(annotated=annotated)]
                            if ci is None
                            else ci
                        }
                    ),
                },
                capture_output=True,
                text=True,
                check=False,
            )
            return result, calls.read_text(), output.read_text()

    def test_prepares_only_an_existing_draft_tag(self):
        result, calls, output = self.run_release("prepare-release", self.tag)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("/git/ref/tags/", calls)
        self.assertEqual(
            output,
            f"tag={self.tag}\nid={self.release_id}\ntag_object={self.tag_object}\n",
        )
        result, calls, output = self.run_release(
            "prepare-release", self.tag, draft=False
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Expected a stable draft release", result.stderr)
        self.assertNotIn("/git/ref/tags/", calls)
        self.assertFalse(output)
        result, calls, output = self.run_release("prepare-release", "master")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Expected a release tag", result.stderr)
        self.assertFalse(calls)
        self.assertFalse(output)

    def test_publishes_only_after_all_uploaded_packages_and_checksums(self):
        args = ("publish-release", self.tag, self.release_id, self.tag_object)
        result, calls, _ = self.run_release(*args)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("PATCH", calls)
        for missing in (
            {"omitted": self.packages[0]},
            {"unusable": (self.packages[-1] + ".sha256", {"size": 0})},
            {"unusable": (self.packages[-2], {"state": "starter"})},
        ):
            with self.subTest(missing=missing):
                result, calls, _ = self.run_release(*args, **missing)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("Missing or unusable release assets", result.stderr)
                self.assertNotIn("PATCH", calls)

    def test_rejects_a_moved_tag_and_accepts_a_successful_publish_retry(self):
        args = ("publish-release", self.tag, self.release_id, self.tag_object)
        result, calls, _ = self.run_release(*args, moved=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Release tag moved", result.stderr)
        self.assertNotIn("PATCH", calls)
        result, calls, _ = self.run_release(*args, draft=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("PATCH", calls)

    def ci_run(self, *, annotated=False, **overrides):
        return {
            "head_sha": self.annotated_commit if annotated else self.tag_object,
            "head_branch": "master",
            "event": "push",
            "status": "completed",
            "conclusion": "success",
            "html_url": "https://example.test/ci/42",
            **overrides,
        }

    def test_refuses_to_publish_without_successful_push_ci_for_the_tag_commit(self):
        args = ("publish-release", self.tag, self.release_id, self.tag_object)
        for runs in (
            [],
            [self.ci_run(status="in_progress", conclusion=None)],
            [self.ci_run(conclusion="failure")],
            [self.ci_run(conclusion="cancelled")],
            [self.ci_run(head_sha="d" * 40)],
            [self.ci_run(event="pull_request")],
            [self.ci_run(head_branch="other")],
        ):
            with self.subTest(runs=runs):
                result, calls, _ = self.run_release(*args, ci=runs)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("/actions/workflows/ci.yml/runs", calls)
                self.assertNotIn("PATCH", calls)

    def test_selects_ci_using_the_immutable_annotated_tag_object(self):
        args = ("publish-release", self.tag, self.release_id, self.tag_object)
        result, calls, _ = self.run_release(*args, annotated=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"/git/tags/{self.tag_object}", calls)
        self.assertIn(f"head_sha={self.annotated_commit}", calls)
        self.assertIn("PATCH", calls)

        result, calls, _ = self.run_release(
            *args, annotated=True, wrong_tag_object=True
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertNotIn("/actions/workflows/ci.yml/runs", calls)
        self.assertNotIn("PATCH", calls)

    def test_revalidates_the_draft_after_ci_completes(self):
        args = ("publish-release", self.tag, self.release_id, self.tag_object)
        for change in ({"tag_name": "v0.0.35"}, {"assets": []}):
            with self.subTest(change=change):
                result, calls, _ = self.run_release(*args, changed_draft=change)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(calls.count("/releases/77"), 2)
                self.assertNotIn("PATCH", calls)
