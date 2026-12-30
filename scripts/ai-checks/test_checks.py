import tempfile
import unittest
from pathlib import Path

from checks import judge_checks, judge_latest, judge_requirements

CONFIG = {"tests": "^tests/", "plans": "^specs/[^/]+/", "requirements": ["a feature"], "kinds": {"a spec": "^specs/", "a feature": "^src/"},
          "checks": {"all": ["Bugs", "/code-review", "sql"], "a spec": [], "a feature": ["Bugs"]}}


def judged(names, table="", reviewed=True):
    body = f"## Reviews\n| Check | Result | Detail |\n|---|---|---|\n{table}\n"
    return {check.name: check for check in judge_checks(CONFIG, [{"filename": name} for name in names], body, reviewed)}


class Checks(unittest.TestCase):

    def test_a_spec_and_a_feature_need_a_pull_request_each(self):
        for names, verdict in [(["specs/a", "src/a"], "MISSING"), (["specs/a", "tests/a"], "OK"), (["src/a", "README"], "OK"), (["README"], "OK")]:
            with self.subTest(names=names):
                self.assertEqual(verdict, judged(names, reviewed=False)["One kind of change"].verdict)
        self.assertIn("a spec and a feature: open one for each", judged(["specs/a", "src/a"])["One kind of change"].detail)

    def test_a_spec_moved_into_code_is_both_kinds(self):
        found = judge_checks(CONFIG, [{"filename": "src/a", "previous_filename": "specs/a"}], "", False)
        self.assertEqual("MISSING", found[0].verdict)

    def test_the_user_can_agree_to_a_mix(self):
        agreed = "the build needs both (user OK 2030-01-02)"
        for row, verdict in [(f"not applicable | {agreed}", "SKIPPED"), (f"not applicable: {agreed} |", "SKIPPED"), ("not applicable (user OK 2030-01-02) |", "MISSING"), ("not applicable | the build needs both", "MISSING"), ("not applicable | (user OK 2030-01-02)", "MISSING"), (f"FAIL | {agreed}", "MISSING"), (f"PASS | {agreed}", "MISSING")]:
            with self.subTest(row=row):
                self.assertEqual(verdict, judged(["specs/a", "src/a"], f"| One kind of change | {row} |")["One kind of change"].verdict)
        self.assertEqual("MISSING", judged(["src/a"], "| One kind of change | FAIL | two features |")["One kind of change"].verdict)

    def test_a_plan_holds_its_requirements_and_its_decision_record(self):
        rule = "| ID | Requirement |\n|---|---|\n| AB-1 | The API shall keep a deleted note deleted. |"
        for written, gap in [({"requirements.md": rule, "adr/0001-x.md": "x"}, ""), ({"requirements.md": "- **AB-1** The API shall keep a deleted note deleted.", "adr/0001-x.md": "x"}, ""), ({"adr/0001-x.md": "x"}, "requirements.md needs"), ({"requirements.md": rule}, "adr/ needs"),
                             ({"requirements.md": "To write.", "adr/0001-x.md": "x"}, "requirements.md needs"),
                             ({"requirements.md": "| ID | Requirement |\n|---|---|\n\nAB-1 shall be decided later.", "adr/0001-x.md": "x"}, "requirements.md needs"),
                             ({"requirements.md": "| AB-1 | The API SHALL keep it. |", "adr/0001-x.md": "x"}, ""), ({"requirements.md": "- **AB-1**: The API\n  shall keep it.", "adr/0001-x.md": "x"}, ""), ({"requirements.md": "- **AB-1**: When a note is deleted,\n  the API shall keep it deleted.", "adr/0001-x.md": "x"}, "")]:
            with self.subTest(written=written), tempfile.TemporaryDirectory() as root:
                for name, text in written.items():
                    path = Path(root) / "specs/notes" / name
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_text(text)
                found = judge_checks(CONFIG, [{"filename": "specs/notes/decisions.md"}], "", False, Path(root))[1]
                self.assertEqual("MISSING" if gap else "OK", found.verdict)
                self.assertIn(gap, found.detail)

    def requirement(self, text, name="src/a"):
        return [check.verdict for check in judge_requirements(CONFIG, [{"filename": name}], text)]

    def test_a_feature_meets_a_numbered_requirement(self):
        header = "## Requirements\n| ID | Requirement | Result |\n|---|---|---|\n"
        for text, verdict in [(f"{header}| AB-2 | The API shall keep a note. | PASS |", "OK"), (f"{header}| AB-2 | x | PASS |\n| AB-3 | x | NOT IN SCOPE |", "OK"), (f"{header}| AB-2, AB-3 | x | PASS |", "MISSING"), (f"{header}| **AB-2** | x | PASS |", "OK"), (f"{header}| [AB-2](https://a.b) | x | PASS |", "OK"), (f"{header}| note-rules AB-2 | x | PASS |", "OK"),
                              ("## Requirements\nNone apply: a typo in a log line.", "MISSING"), ("## Notes\n- Requirements: none apply, a typo in a log line.", "MISSING"), ("", "MISSING"),
                              (f"## Requirements\nNone apply: a typo.\n\n{header}", "MISSING"), (header, "MISSING"), (f"{header}| AB-2 | x | NOT IN SCOPE |", "MISSING"), (f"{header}| AB-2 | x | FAIL |", "MISSING"),
                              (f"{header}| AB-2 | x | |", "MISSING"), (f"{header}| the note is kept | x | PASS |", "MISSING"), (f"{header}| none | x | PASS |", "MISSING"),
                              ("## Requirements\n| Requirement | Result |\n|---|---|\n| The export shall be in UTF-8. | PASS |", "MISSING"), *[(f"## Requirements\n| {columns} | Result |\n|---|---|---|\n| {row} | PASS |", status) for columns, row, status in [
                                  ("Requirement | Met at", "AB-2: the note is kept | x", "OK"), ("Requirement | Met at", "**AB-2**: The note is kept | x", "OK"), ("Requirement | Met at", "[AB-2](https://a.b): The note is kept | x", "OK"),
                                  ("ID | Met at", "AB-1 | x | PASS |\n| AB-2 to AB-4 | x", "MISSING"),
                                  ("Requirement ID | Met at", "**AB-2** | x", "OK"), ("Requirement | ID", "The note is kept | AB-2", "OK"), ("Requirement | ID", "AB-2 | ", "MISSING"), ("Requirement | Met at", "Exports in UTF-8 | x", "MISSING")]]]:
            with self.subTest(text=text):
                self.assertEqual([verdict], self.requirement(text))

    def test_a_plan_a_document_and_a_test_meet_no_requirement(self):
        for name in ("specs/a", "README", "tests/a"):
            with self.subTest(name=name):
                self.assertEqual([], self.requirement("", name))

    def test_only_a_change_to_a_plan_that_is_still_there_is_asked_for_them(self):
        for name in ("src/a", "specs/removed/decisions.md"):
            with self.subTest(name=name):
                self.assertEqual(["One kind of change"], list(judged([name], reviewed=False)))

    def test_each_check_needs_a_pass_or_a_reason_it_does_not_apply(self):
        for row, verdict in [("| Bugs | PASS | tried two writes |", "OK"), ("| Bugs | FAIL | two notes |", "MISSING"), ("| Bugs | pending | |", "MISSING"), ("| Bugs | | |", "MISSING"),
                             ("| Bugs | not applicable | documents only |", "SKIPPED"), ("| Bugs | not applicable | |", "MISSING"), ("| Bugs | n/a: FAIL | x |", "MISSING"), ("| Bugs | not applicable, nothing here can fail | |", "SKIPPED"), ("| Other | PASS | x |", "MISSING"),
                             ("| Bugs | not run | no time |", "MISSING"), ("| Bugs | NOT TESTED | no time |", "MISSING"), ("| Bugs | FAIL | a leak |\n| Bugs | PASS | ok |", "MISSING"),
                             ("| Bugs | not applicable | no code |\n| Bugs | FAIL | a leak |", "MISSING"), ("| Bugs | not applicable, no code | |", "SKIPPED"), ("| Bugs | not applicable (no code) | |", "MISSING"),
                             ("| Bugs | n/a | no code |", "MISSING"), ("| Bugs | ⏳ not applicable | no code |", "MISSING"), ("| Bugs | not applicable ⏳ | no code |", "MISSING"), ("| Bugs | PASS | ok |\n| Bugs | FAIL |", "MISSING")]:
            with self.subTest(row=row):
                self.assertEqual(verdict, judged(["specs/a"], row)["Bugs"].verdict)

    def test_a_row_nobody_asked_for_must_pass_too(self):
        self.assertEqual("MISSING", judged(["specs/a"], "| Requirements | FAIL | AB-2 has no test |")["Requirements"].verdict)

    def test_a_kind_of_change_has_checks_it_cannot_leave_out(self):
        self.assertEqual("MISSING", judged(["src/a"], "| Bugs | not applicable | too small |")["Bugs"].verdict)
        self.assertEqual("SKIPPED", judged(["src/a"], "| sql | not applicable | no database |")["sql"].verdict)

    def test_one_row_can_answer_several_checks_however_they_are_written(self):
        found = judged(["specs/a"], "| `/Code-Review`, sql, Bugs | not applicable | documents only |")
        self.assertEqual({"SKIPPED"}, {found[name].verdict for name in CONFIG["checks"]["all"]})

    def test_a_change_nobody_reviews_only_has_its_kind_checked(self):
        self.assertEqual(["One kind of change"], list(judged(["README"], reviewed=False)))

    def test_an_entry_that_failed_is_open_with_no_review(self):
        for report in ("Requirements", "Journeys", "Tests", "Staging verification"):
            with self.subTest(report=report):
                found = judge_checks(CONFIG, [{"filename": "README"}], f"## {report}\n| ID | Result |\n|---|---|\n| AB-3 | FAIL |", False)
                self.assertEqual(("Entries passed", "MISSING"), (found[-1].name, found[-1].verdict))
                self.assertIn("AB-3 did not pass", found[-1].detail)

    def test_what_the_reviewer_left_open_stays_open_when_the_review_is_skipped(self):
        def rounds(*rows):
            return "| Round | Commit | Verdict | New findings | Still open |\n|---|---|---|---|---|\n" + "".join(f"| {row} |\n" for row in rows) + "\n"
        failed, passed = "1 | a1b2c3d | FAIL | 1 | 0", "2 | b2c3d4e | PASS | 0 | 0"
        issue = "| ID | Round | Finding | Status | Fixed in | Verified |\n|---|---|---|---|---|---|\n| R1-1 | 1 | a leak | {} |"
        for written, left in [("| Entry | Verdict | Why |\n|---|---|---|\n| AB-2 | Met | x |", "AB-2"), ("| Skill | Verdict | Why |\n|---|---|---|\n| test | not run | x |", "test"), ("| Check | Result | Detail |\n|---|---|---|\n| Bugs | pending | x |\n| sql | not applicable | none here |", "Bugs"),
                              (rounds(failed), "round 1"), ("| Entry | Verdict | Why |\n|---|---|---|\n| | refused | x |", "a row with no name"), ("| Check | Result | Detail |\n|---|---|---|\n| | refused | x |", "a row with no name"), (rounds("1 | a1b2c3d | PASS | 0 | 3"), "round 1"), (rounds(failed.replace("| 1 | 0", "| 0 | 0"), passed), ""), (rounds("2 | a1b2c3d | PASS | 0 | 0"), "round 2"), (rounds("1 | a1b2c3d | broken | 1 | 0", passed), "round 1"),
                              (rounds(failed, passed) + issue.format("OPEN | | "), "R1-1"), (rounds(failed, passed) + issue.format("FIXED | b2c3d4e | R2"), ""), (rounds(failed, passed) + issue.format("FIXED | b2c3d4e | ").replace("R1-1", ""), "a leak"),
                              (issue.format("OPEN | | ").replace("R1-1", "").replace("a leak", ""), "a finding with no name")]:
            with self.subTest(written=written):
                found = {check.name: check.detail for check in judge_checks(CONFIG, [{"filename": "README"}], f"## Reviews\n{written}", False)}
                self.assertEqual(f"the reviewer left open {left}" if left else None, found.get("Entries passed"))
        for issues, gap in [("", "lists every new finding of round 1"), (issue.format("FIXED | b2c3d4e | R2") + "\n| R1-2 | 1 | a gap | FIXED | b2c3d4e | R2 |", "lists every new finding of round 1"), (issue.format("FIXED | b2c3d4e | R3"), "what round 2 says is still open")]:
            with self.subTest(gap=gap):
                written = rounds(failed, passed, "3 | c3d4e5f | PASS | 0 | 0") + issues
                self.assertIn(gap, {check.name: check.detail for check in judge_checks(CONFIG, [{"filename": "README"}], f"## Reviews\n{written}", False)}["Entries passed"])

    def test_the_last_round_reviewed_the_latest_commit(self):
        def judged_rounds(*commits):
            rows = "".join(f"| {number} | {commit} | PASS | 0 | 0 |\n" for number, commit in enumerate(commits, 1))
            return judge_latest(f"## Reviews\n| Round | Commit | Verdict | New findings | Still open |\n|---|---|---|---|---|\n{rows}", "ab12cd34ef56")
        for commits, verdict in [(["ab12cd3"], "OK"), (["`ab12cd34`"], "OK"), (["fe98dc7", "ab12cd3"], "OK"), (["ab12cd3", "fe98dc7"], "MISSING"),
                                 (["ab12c"], "MISSING"), ([""], "MISSING"), (["the latest"], "MISSING"), (["ab12cd34ef56ff"], "MISSING")]:
            with self.subTest(commits=commits):
                self.assertEqual([verdict], [check.verdict for check in judged_rounds(*commits)])
        self.assertIn("ab12cd3, but round 2 says fe98dc7", judged_rounds("ab12cd3", "fe98dc7")[0].detail)
        self.assertEqual([], judged_rounds())


if __name__ == "__main__":
    unittest.main()
