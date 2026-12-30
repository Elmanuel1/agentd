"""The whole check, from the pull request as GitHub gives it to its exit code."""
import io
import json
import re
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest import mock

import ai_checks
from test_rendered import as_github
from test_rules import BASE, BUILT, CODE, PLAN, changed, description


class WholeRun(unittest.TestCase):
    CODE_BODY = ("Design: #12\n\n## Requirements\n| ID | Requirement | Status |\n|---|---|---|\n| AB-2 | A deleted note stays deleted | PASS |\n\n"
                 "## Tests\n| Test | What it proves | Result |\n|---|---|---|\n| `a_deleted_note_is_gone` | It cannot be read | PASS |\n\n") + description("a feature", BUILT, ("AB-2", "`a_deleted_note_is_gone`"))
    PLAN_BODY = description("a spec", BASE)

    def run_check(self, body, name, draft=False, changed_files=1, html=""):
        """The HTML stands where the body says HERE."""
        with tempfile.TemporaryDirectory() as folder:
            paths = [Path(folder) / name for name in ("pull-request", "files", "artifact")]
            paths[0].write_text(json.dumps({"title": "x", "body_html": as_github(body or "HERE").replace("HERE", html), "head": {"sha": "a1b2c3d4"}, "draft": draft, "changed_files": changed_files}))
            paths[1].write_text(json.dumps([changed(name)]))
            with mock.patch.dict("os.environ", GITHUB_STEP_SUMMARY=str(Path(folder) / "summary")), redirect_stdout(io.StringIO()) as out:
                code = ai_checks.main(*map(str, paths))
            self.assertNotRegex(out.getvalue(), "[\ue010-\ue014]")
            return code, re.findall("::(?:error|warning).*", out.getvalue()), json.loads(paths[2].read_text())["body"] if paths[2].exists() else ""

    def test_the_request_names_the_commit_and_carries_the_verdict_and_the_proof(self):
        body = ("Design: #12\n\n## Requirements\n| ID | Requirement | Status |\n|---|---|---|\n| AB-2 | locked | PASS |\n\n## Staging verification\n"
                "### AB-2: A deleted note stays deleted\nThe answer is 404.\n\n"
                "## Reviews\n| Entry | Verdict | Why |\n|---|---|---|\n| AB-2 | PASS | I read the note and it was gone. |\n\n"
                "| Round | Commit | Verdict | New findings | Still open |\n|---|---|---|---|---|\n| 1 | c4f3 | FAIL | 1 | 0 |\n\n"
                "| ID | Round | Finding | Status | Fixed in | Verified |\n|---|---|---|---|---|---|\n| R1-1 | 1 | a token could leak | FIXED | | |")
        with tempfile.TemporaryDirectory() as folder:
            pull_request, files, artifact = (Path(folder) / name for name in ("pull-request", "files", "artifact"))
            pull_request.write_text(json.dumps({"title": "t", "body_html": as_github(body), "head": {"sha": "abc"}, "changed_files": 1}))
            files.write_text(json.dumps([{"filename": "docs/a.md", "status": "modified", "patch": "+x"}]))
            with mock.patch.dict("os.environ", GITHUB_STEP_SUMMARY=str(Path(folder) / "summary")), redirect_stdout(io.StringIO()):
                ai_checks.main(pull_request, files, artifact)
            request = json.loads(artifact.read_text())
        self.assertEqual(("embedded_html", "abc"), (request["type"], request["commit_oid"]))
        for part in ("I read the note and it was gone.", "A deleted note stays deleted", "The answer is 404.",
                     "Design: #12", "c4f3", "a token could leak"):
            with self.subTest(part=part):
                self.assertIn(part, request["body"])

    def test_a_reviewed_change_passes(self):
        for body, name in [(self.PLAN_BODY, PLAN), (self.CODE_BODY, CODE), (f"## Skills\n{ai_checks.TEMPLATE}\n| pr-body | w | Used: the template |", "docs/a.md")]:
            with self.subTest(name=name):
                self.assertEqual((0, []), self.run_check(body, name)[:2])

    def test_a_description_written_as_the_skills_prescribe_passes(self):
        # What GitHub answers for a description with every part of the pr-body and review skills, a picture and a video.
        prescribed = (Path(__file__).parent / "test_prescribed.html").read_text()
        self.assertEqual((0, []), self.run_check(None, CODE, html=prescribed)[:2])
        for old, new in [("<td>404</td>\n<td>PASS</td>", "<td>404</td>\n<td>200</td>"), (">404</td>\n<td>PASS", ">it failed</td>\n<td>PASS"), ("NJ-01.mp4</span>", "NJ-01 failed.mp4</span>"), ("<td>R2</td>", "<td></td>")]:
            with self.subTest(new=new):
                self.assertIn(old, prescribed)
                self.assertEqual(1, self.run_check(None, CODE, html=prescribed.replace(old, new, 1))[0])

    def test_a_review_row_no_form_fits_is_one_gap_where_nobody_has_to_review(self):
        body = f"## Skills\n{ai_checks.TEMPLATE}\n| pr-body | w | Used: the template |\n| review | w | {{}} |\n\n## Tests\n| Test | Result |\n|---|---|\n| a | PASS |"
        for said, code in [("n/a", 1), ("Not applicable: documents only", 1), ("Not used: documents only", 0)]:
            with self.subTest(said=said):
                failed, messages, page = self.run_check(body.format(said), "docs/a.md")
                self.assertEqual((code, code), (failed, len(messages)), messages)
                self.assertIn("Tests: 1 of 1, complete", page)

    def test_each_part_of_the_description_is_checked(self):
        for name, body, old, new, gap in [
            (PLAN, self.PLAN_BODY, "| Security | PASS", "| Security | FAIL", "Security: the result is FAIL"),
            (PLAN, self.PLAN_BODY, "a1b2c3d", "e5f6a7b", "Latest commit: the last round must review the latest commit, a1b2c3d, but round 1 says e5f6a7b"),
            (CODE, self.CODE_BODY, "Design: #12", "", "design: the description must open with its design"),
            (CODE, self.CODE_BODY, "## Tests", "## Trials", "test: says used, but there is nothing under ## Tests"),
            (CODE, self.CODE_BODY, "It cannot be read | PASS", "It cannot be read | FAIL", "test: says used, but under ## Tests"),
            (CODE, self.CODE_BODY, "stays deleted | PASS", "stays deleted | NOT IN SCOPE", "Requirements met: ## Requirements needs a table"),
            (CODE, self.CODE_BODY, "| AB-2 | PASS |", "| AB-2 | FAIL |", "review: AB-2: the reviewer says FAIL"),
            (CODE, self.CODE_BODY, "| Bugs | PASS", "| Bugs | not applicable", "Bugs: says not applicable, but this kind of change needs it to pass"),
        ]:
            with self.subTest(gap=gap):
                self.assertIn(old, body)
                failed, messages, _ = self.run_check(body.replace(old, new), name)
                self.assertEqual(1, failed)
                self.assertIn(gap, "\n".join(messages))

    def test_a_skill_the_reviewer_refuses_is_a_gap_though_nothing_calls_for_it(self):
        body = self.CODE_BODY.replace("| Skill | Verdict | Why |\n|---|---|---|\n", "| Skill | Verdict | Why |\n|---|---|---|\n| rollout | FAIL | Nobody would see the job stop. |\n")
        self.assertNotEqual(self.CODE_BODY, body)
        failed, messages, _ = self.run_check(body, CODE)
        self.assertEqual(1, failed)
        self.assertIn("rollout: the reviewer says FAIL", messages[0])

    def test_a_pass_reads_the_same_however_it_is_written(self):
        for old, new in [("| AB-2 | PASS |", "| AB-2 | **PASS** |"), ("Design: #12", "Design: a/b_c#12"), ("| AB-2 | PASS |", "| \\[AB-2\\] | PASS |"), ("Design: #12", "**Design**: #12"), ("| Bugs | PASS", "| Bugs | **PASS**")]:
            with self.subTest(new=new):
                self.assertEqual((0, []), self.run_check(self.CODE_BODY.replace(old, new), CODE)[:2])
        self.assertEqual((0, []), self.run_check(f"{self.CODE_BODY}\n\n| Check | Result | Detail |\n|---|---|---|\n| Sketches | Not applicable | there are none |", CODE)[:2])

    def test_a_summary_can_have_an_icon(self):
        for heading in ("## Summary ⏳", "## 📝 Summary", "# Summary"):
            with self.subTest(heading=heading):
                self.assertEqual((0, []), self.run_check(self.CODE_BODY.replace("Design: #12", f"{heading}\nDesign: #12"), CODE)[:2])

    def test_a_proof_not_written_yet_is_none(self):
        body = f"## Skills\n{ai_checks.TEMPLATE}\n| pr-body | w | Used: the template |"
        for proof, code in [(text, 1) for text in ("TODO rewrite this", "TBD once CI is green", "Pending review", "pending: a run")] + [("pending rows are described too", 0)]:
            with self.subTest(proof=proof):
                self.assertEqual(code, self.run_check(body.replace("the template", proof), "docs/a.md")[0])

    def test_what_an_author_typed_is_shown_as_typed(self):
        body = f"Design: a/b_c#12\n\n## Skills\n{ai_checks.TEMPLATE}\n| pr-body | w | Used: a_name \\*here\\* |\n\n## Tests\n| Test | Result |\n|---|---|\n| [b] | broken_run |"
        _, messages, page = self.run_check(body, "docs/a.md")
        self.assertIn("a_name *here*", page)
        self.assertIn("a/b_c#12", page)
        self.assertIn("[b] did not pass", messages[0])
        self.assertNotRegex(page, "[\ue010-\ue014]")

    def test_a_list_of_files_cut_short_is_a_gap(self):
        for draft, code, level in [(False, 1, "error"), (True, 0, "warning")]:
            with self.subTest(draft=draft):
                failed, messages, published = self.run_check(self.CODE_BODY, CODE, draft, changed_files=3001)
                self.assertEqual((code, 1, True), (failed, len(messages), bool(published)))
                self.assertIn(f"::{level} title=ai-checks::Files read: GitHub lists 1 of 3001 changed files", messages[0])

    def test_a_gap_fails_the_check_and_only_warns_on_a_draft(self):
        for draft, code, level in [(False, 1, "error"), (True, 0, "warning")]:
            with self.subTest(draft=draft):
                failed, messages, published = self.run_check(None, CODE, draft)
                self.assertEqual((code, True), (failed, bool(published)))
                self.assertIn(f"::{level} title=ai-checks::pr-body: no row", "\n".join(messages))


if __name__ == "__main__":
    unittest.main()
