import unittest

import ai_checks
from rules import Rule

CONFIG = {"requirements": [], "tests": r"^tests/", "required": ["security"], "risky_paths": "^keys/"}
RULES = [
    Rule("security", "a new endpoint", r"\.rs$", line=r"\.route\("),
    Rule("test", "production code", r"\.rs$"),
    Rule("lab", "behaviour in the lab", r"\.tf$", section="Tests"),
    Rule("review", "a change to code", r"\.py$", tests=True, section="Reviews", rounds=True),
    Rule("compat", "a lost field", r"\.yaml$", line="name:", sign="-"),
]


def changed(name, patch="+x", status="modified", changes=1):
    return {"filename": name, "status": status, "patch": patch, "changes": changes}


def verdicts(files, *rows, body=""):
    text = f"## Skills\n{ai_checks.TEMPLATE}\n" + "\n".join(f"| {row} |" for row in rows) + f"\n\n{body}"
    _, findings = ai_checks.check(CONFIG, RULES, text, files)
    return {finding.skill: finding for finding in findings}


class Triggers(unittest.TestCase):

    def skills(self, file):
        return set(ai_checks.triggered(CONFIG, RULES, [file]))

    def test_an_added_line_triggers_and_a_removed_one_does_not(self):
        self.assertEqual({"security", "test"}, self.skills(changed("a.rs", "+.route(")))
        self.assertEqual({"test"}, self.skills(changed("a.rs", "-.route(")))

    def test_a_removed_line_triggers_a_removed_rule(self):
        self.assertEqual({"compat"}, self.skills(changed("api.yaml", "-  name:")))
        self.assertEqual(set(), self.skills(changed("api.yaml", "+  name:")))

    def test_a_test_file_triggers_only_rules_that_look_at_tests(self):
        self.assertEqual(set(), self.skills(changed("tests/a.rs", "+.route(")))
        self.assertEqual({"review"}, self.skills(changed("tests/a.py")))

    def test_a_moved_file_keeps_the_rules_of_where_it_was(self):
        for old, new in [("a.rs", "a.txt"), ("a.rs", "tests/a.rs")]:
            with self.subTest(new=new):
                self.assertIn("test", self.skills({**changed(new, status="renamed"), "previous_filename": old}))
        found = verdicts([{**changed("a.rs", status="renamed"), "previous_filename": "keys/a.rs"}, changed("a.py")], "test | w | Not used: a rename")
        self.assertEqual("ASK", found["test"].verdict)

    def test_a_large_file_without_a_patch_triggers_and_a_pure_rename_does_not(self):
        self.assertIn("security", self.skills(changed("a.rs", None, changes=9000)))
        self.assertNotIn("security", self.skills(changed("a.rs", None, status="renamed", changes=0)))


class Verdicts(unittest.TestCase):
    ENDPOINT = [changed("a.rs", "+.route(")]

    def test_no_table_names_each_skill_and_offers_the_rows(self):
        needed, findings = ai_checks.check(CONFIG, RULES, "", self.ENDPOINT)
        self.assertEqual(["MISSING", "MISSING"], [f.verdict for f in findings])
        self.assertIn("| security | a new endpoint | Used: |", ai_checks.report(needed, findings, [], ""))

    def test_the_report_lists_a_used_skill_the_change_does_not_call_for(self):
        found = verdicts([changed("a.md")], "writing | w | Used: a-guide.md", "test | w | Not used: no code")
        self.assertEqual({"writing": "OK"}, {skill: finding.verdict for skill, finding in found.items()})

    def test_a_used_skill_the_change_does_not_call_for_still_needs_its_backing(self):
        self.assertEqual("MISSING", verdicts([changed("a.md")], "review | w | Used: 3 rounds, FAIL")["review"].verdict)
        found = verdicts([changed("a.md")], "lab | w | Used: S-5", body="## Tests\nNot run.")
        self.assertEqual("MISSING", found["lab"].verdict)

    def test_a_proof_can_start_with_no_row(self):
        body = "## Skills\n| Skill | Why it applies | Result |\n|---|---|---|\n| test | w | Used: no rows lost in ASpec |\n| launch | w | Used: no rows lost |"
        needed, findings = ai_checks.check(CONFIG, RULES, body, [changed("a.rs")])
        self.assertEqual({"OK"}, {finding.verdict for finding in findings})
        self.assertNotIn("```markdown", ai_checks.report(needed, findings, [], body))

    def test_pasting_the_offered_rows_adds_them_to_the_table(self):
        table = f"## Skills\n{ai_checks.TEMPLATE}\n| test | w | Used: ASpec |"
        for raw in ["", "Text.\n", table, "## Skills", "## Skills\nNone yet.\n"]:
            body = raw
            text = ai_checks.report(*ai_checks.check(CONFIG, RULES, body, self.ENDPOINT), [], body)
            pasted = body + "\n" + text.split("```markdown\n")[1].split("```")[0].replace("Used: |", "Used: AB-2 |")
            _, findings = ai_checks.check(CONFIG, RULES, pasted, self.ENDPOINT)
            self.assertEqual({"OK"}, {finding.verdict for finding in findings})

    def test_a_skill_with_two_rows_is_a_gap(self):
        for first in ("Pending: not run", "Not used: small", "Used: AB-2"):
            found = verdicts(self.ENDPOINT, f"security | w | {first}", "security | w | Used: AB-2")["security"]
            self.assertEqual(("MISSING", "has 2 rows in ## Skills: keep one"), (found.verdict, found.detail))

    def test_used_needs_a_proof(self):
        self.assertEqual("OK", verdicts(self.ENDPOINT, "security | w | Used: AB-2")["security"].verdict)
        for proof in ["", " yes", " n/a", " <proof>", " TODO"]:
            self.assertEqual("MISSING", verdicts(self.ENDPOINT, f"security | w | Used:{proof}")["security"].verdict)

    def test_a_result_must_say_used_or_not_used(self):
        self.assertIn("must open with", verdicts(self.ENDPOINT, "security | w | done")["security"].detail)

    def test_a_pending_step_is_a_gap_until_it_is_done(self):
        for result in ["Pending: run the tests", "pending", "Pending (user OK 2030-01-02)"]:
            found = verdicts(self.ENDPOINT, f"security | w | {result}")["security"]
            self.assertEqual("MISSING", found.verdict)
        self.assertEqual("MISSING", verdicts([changed("a.md")], "lab | w | Pending: deploy")["lab"].verdict)

    def test_the_plugin_prefix_and_backticks_are_ignored(self):
        self.assertEqual("OK", verdicts(self.ENDPOINT, "`a-plugin:security` | w | Used: AB-2")["security"].verdict)

    def test_an_empty_reason_is_missing(self):
        for reason in ["", " n/a", " not applicable.", " <reason>", " (user OK 2030-01-02)", " n/a (user OK 2030-01-02)"]:
            self.assertEqual("MISSING", verdicts(self.ENDPOINT, f"test | w | Not used:{reason}")["test"].verdict)

    def test_skipping_a_required_skill_or_a_risky_path_asks_the_user(self):
        self.assertEqual("ASK", verdicts(self.ENDPOINT, "security | w | Not used: a rename")["security"].verdict)
        self.assertEqual("ASK", verdicts([changed("keys/a.rs")], "test | w | Not used: a rename")["test"].verdict)
        agreed = "security | w | Not used: a rename (user OK 2030-01-02)"
        self.assertEqual("REVIEW", verdicts(self.ENDPOINT, agreed)["security"].verdict)

    def test_an_ordinary_reason_goes_to_the_reviewer(self):
        reviewed = [*self.ENDPOINT, changed("a.py")]
        # The reviewer has not explained it yet, which is what is missing. The user is not asked.
        self.assertEqual("MISSING", verdicts(reviewed, "test | w | Not used: a comment")["test"].verdict)

    def test_a_skip_nobody_reviews_asks_the_user(self):
        self.assertEqual("ASK", verdicts(self.ENDPOINT, "test | w | Not used: a comment")["test"].verdict)

    def test_the_description_opens_with_its_design_pull_request(self):
        rules = [Rule("design", "the approach", ".", design=True)]
        rows = f"\n\n## Skills\n{ai_checks.TEMPLATE}\n| design | w | Used: agreed |"
        for opening, verdict in [("Design: #12\n\nText.", "OK"), ("## Summary\n**Design:** some-owner/some-repo#12", "OK"),
                                 ("Design: https://github.com/a/b/pull/3", "OK"), ("Design: [the design](https://github.com/a/b/pull/3)", "OK"),
                                 ("Design: <https://github.com/a/b/pull/3>", "OK"), ("Text.\nDesign: #12", "MISSING"), ("Design: agreed in chat", "MISSING")]:
            with self.subTest(opening=opening):
                _, findings = ai_checks.check(CONFIG, rules, opening + rows, [changed("a.py")])
                self.assertEqual(verdict, findings[0].verdict)

    def test_a_used_skill_is_checked_against_its_section(self):
        header = "| Test | What it proves | Result |\n|---|---|---|\n"
        for body, verdict in [(f"{header}| a | b | PASS |", "OK"), (f"{header}| a | Failed writes are retried | PASS |", "OK"), (f"{header}| a | b | PASS |\n| c | d | NOT TESTED: no server |", "OK"),
                              (f"{header}| a | b | FAIL |", "MISSING"), (f"{header}| a | b | NOT TESTED: no time |", "MISSING"), (f"{header}| a | b | 57 passed, 2 FAILED |", "MISSING"), (f"{header}| a | b | it ran |", "MISSING"),
                              ("Tests ran.", "MISSING"), ("| Test | Outcome |\n|---|---|\n| a | PASS |", "MISSING"), ("", "MISSING")]:
            with self.subTest(body=body):
                found = verdicts([changed("a.tf")], "lab | w | Used: S-5", body=f"## Tests\n{body}")
                self.assertEqual(verdict, found["lab"].verdict)

    def test_the_review_row_says_how_many_rounds_and_the_table_agrees(self):
        head = "- Script checks: clean.\n\n| Round | Commit | Verdict | New findings | Still open |\n|---|---|---|---|---|\n"
        first, second = "| 1 | `a1b2c3d` | FAIL | 2 | 0 |\n", "| 2 | `b2c3d4e` | PASS | 0 | 0 |\n"
        findings = "\n| ID | Round | Finding | Status | Fixed in | Verified |\n|---|---|---|---|---|---|\n| R1-1 | 1 | a leak | FIXED | b2 | R2 |\n| R1-2 | 1 | a typo | FIXED | b2 | R2 |\n"
        many = "".join(f"| {n} | `abcdef{n}` | FAIL | {2 if n == 1 else 1} | 0 |\n" for n in range(1, 12)) + "| 12 | `abcdef0` | PASS | 0 | 0 |\n"
        each = findings + "".join(f"| R{n}-1 | {n} | a leak | FIXED | c | R{n + 1} |\n" for n in range(2, 12))
        cases = [
            ("2 rounds, PASS", head + first + second + findings, ""),
            ("1 round, PASS", head + second.replace("2", "1", 1), ""),
            ("12 rounds, PASS", head + many + each, ""),
            ("2 rounds, PASS", head + first + second, "every new finding of round 1"),
            ("2 rounds, PASS", head + first.replace("| 2 |", "| 3 |") + second + findings, "every new finding of round 1"),
            ("1 round, PASS", head + second.replace("2", "1", 1) + "| 2 | `c3d4e5f` | FAIL |\n", "does not have rounds 1 to 1"),
            ("2 rounds, PASS", head + first + second + findings.replace("FIXED", "STILL OPEN", 1), "R1-1 must be FIXED"),
            ("rounds under Reviews", head + first + second, "the proof is the number"),
            ("2 rounds, FAIL", head + first + second, "the proof is the number"),
            ("2 rounds, PASS", "Round 1: FAIL. Round 2: PASS.", "needs a table with the columns"),
            ("1 round, PASS", head + first + second, "does not have rounds 1 to 1"),
            ("2 rounds, PASS", head + second, "does not have rounds 1 to 2"),
            ("1 round, PASS", head + first, "round 1 is open"),
            ("2 rounds, PASS", head + first + second.replace("PASS | 0", "PASS | 1"), "round 2 is open"),
            ("2 rounds, PASS", head + first + "| 2 | `b2c3d4e` | PASS | 0 | 1 |\n", "round 2 is open"),
        ]
        for proof, reviews, gap in cases:
            with self.subTest(proof=proof, reviews=reviews):
                found = verdicts([changed("a.py")], f"review | w | Used: {proof}", body=f"## Reviews\n{reviews}")["review"]
                self.assertEqual("MISSING" if gap else "OK", found.verdict)
                self.assertIn(gap, found.detail)

    def test_a_bar_in_a_proof_stays_in_its_cell(self):
        body = f"## Skills\n{ai_checks.TEMPLATE}\n| test | w | Used: `a\\|b` ran |"
        self.assertIn("`a\\|b` ran |", ai_checks.report(*ai_checks.check(CONFIG, RULES, body, [changed("a.rs")]), [], body))

    def test_a_warning_stays_on_one_line(self):
        self.assertEqual("::warning title=ai-checks::a: 1%25%0A2", ai_checks.message("warning", "a", "1%\n2"))


if __name__ == "__main__":
    unittest.main()
