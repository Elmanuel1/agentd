import unittest

from test_ai_checks import changed, verdicts


class Reviews(unittest.TestCase):

    def test_the_reviewer_says_in_plain_words_why_a_skill_passes(self):
        cases = [
            ("PASS | Every new rule has a test that fails without it.", "OK", "Every new rule has a test"),
            ("PASS | It covers each kind of note, e.g. deleted and shared ones.", "OK", "It covers"),
            ("PASS | Done.", "MISSING", "a full sentence"),
            ("PASS | The class `store.rs` has a test for each branch.", "MISSING", "no code"),
            ("PASS | Nothing here calls Node.js, and no files changed outside the plan.", "OK", "Nothing here"),
            ("PASS | Nobody can read a note after the file was changed.", "OK", "Nobody can"),
            ("PASS | I read store.rs and it was right.", "MISSING", "no code or file names"),
            ("PASS | " + "word " * 26 + ".", "MISSING", "at most 25 words"),
            ("FAIL | The new rule has no test.", "MISSING", "the reviewer says FAIL: The new rule has no test."),
        ]
        rounds = "## Reviews\n| Round | Commit | Verdict | New findings | Still open |\n|---|---|---|---|---|\n| 1 | a1b2c3d | PASS | 0 | 0 |\n"
        rows = ("test | w | Used: AC.py", "review | w | Used: 1 round, PASS")
        for row, verdict, text in cases:
            with self.subTest(row=row):
                found = verdicts([changed("a.py")], *rows, body=f"{rounds}\n| Skill | Verdict | Why |\n|---|---|---|\n| a-plugin:test | {row} |")
                self.assertEqual(verdict, found["test"].verdict)
                self.assertIn(text, found["test"].why or found["test"].detail)
                self.assertIn("The last of 1 round found nothing to fix", found["review"].why)
        self.assertIn("has not said why", verdicts([changed("a.py")], *rows, body=rounds)["test"].detail)

    def test_the_reviewer_passes_each_entry_the_author_calls_passed(self):
        rounds = "## Reviews\n| Round | Commit | Verdict | New findings | Still open |\n|---|---|---|---|---|\n| 1 | a1b2c3d | PASS | 0 | 0 |\n"
        reports = "".join(f"\n\n## {name}\n| ID | Test case | Result |\n|---|---|---|\n| {entry} | x | PASS |\n| Z-9 | x | NOT IN SCOPE: later |"
                          for name, entry in [("Requirements", "AB-2"), ("Journeys", "JR-1"), ("Tests", "`ASpec`"), ("Staging verification", "S-1")])
        names = ("AB-2", "JR-1", "ASpec", "S-1")
        good = "".join(f"| {name} | PASS | I opened the proof and it shows what it says. |\n" for name in names)

        def review(entries):
            return verdicts([changed("a.py")], "review | w | Used: 1 round, PASS", body=f"{rounds}\n| Entry | Verdict | Why |\n|---|---|---|\n{entries}{reports}")["review"]
        self.assertEqual("OK", review(good).verdict)
        self.assertIn("AB-2, JR-1, ASpec, S-1: the reviewer has not said why", review("").detail)
        for name in names:
            with self.subTest(name=name):
                failed = review(good.replace(f"| {name} | PASS", f"| {name} | FAIL"))
                self.assertEqual("MISSING", failed.verdict)
                self.assertIn(f"{name}: the reviewer says FAIL", failed.detail)
                self.assertIn(f"{name}: the reviewer says not run", review(f"{good}| {name} | not run | One more case to read. |\n").detail)

    def test_a_failure_counts_wherever_it_is_written(self):
        entries = "| Entry | Verdict | Why |\n|---|---|---|\n"
        self.assertIn("S-1 did not pass", self.judged("## Staging verification\n| ID | Result |\n|---|---|\n| S-1 | FAIL |").detail)
        for row in ("| AB-3 | FAIL | It does change the read. |", "| **AB-3** | FAIL |", "| AB-3 | not met | It still opens. |"):
            with self.subTest(row=row):
                self.assertIn("AB-3: the reviewer says ", self.judged("## Requirements\n| ID | Result |\n|---|---|\n| AB-3 | NOT IN SCOPE: later |", entries + row).detail)

    def test_the_reviewer_can_write_an_id_another_way(self):
        for cell in ("**AB-2**", "[AB-2](https://a.b)", "AB-2: the note is kept"):
            with self.subTest(cell=cell):
                self.assertEqual("OK", self.judged(f"## Requirements\n| ID | Result |\n|---|---|\n| {cell} | PASS |", "| Entry | Verdict | Why |\n|---|---|---|\n| AB-2 | PASS | I read the note and it was there. |").verdict)

    def judged(self, reports, reviews="", count=1, found=0):
        rounds = "| Round | Commit | Verdict | New findings | Still open |\n|---|---|---|---|---|\n" + "".join(f"| {number} | a1b2c3d | {"FAIL" if found and number < count else "PASS"} | {found if number < count else 0} | 0 |\n" for number in range(1, count + 1))
        return verdicts([changed("a.py")], f"review | w | Used: {count} round{'s' * (count > 1)}, PASS", body=f"{reports}\n\n## Reviews\n{rounds}\n{reviews}")["review"]

    def test_a_case_out_of_scope_does_not_take_the_row_of_one_that_passed(self):
        body = "## Requirements\n| ID | Result |\n|---|---|\n| AB-2: the note stays deleted | PASS |\n\n## Journeys\n| ID | Result |\n|---|---|\n| AB-2 | NOT IN SCOPE: later |"
        body += "\n| AB-2: undo a delete | NOT IN SCOPE: later |"
        for entry, verdict in [("AB-2", "OK"), ("AB-2: the note stays deleted", "OK"), ("AB-2: undo a delete", "MISSING")]:
            with self.subTest(entry=entry):
                self.assertEqual(verdict, self.judged(body, f"| Entry | Verdict | Why |\n|---|---|---|\n| {entry} | PASS | I read the note and it was there. |").verdict)

    def test_a_number_too_long_to_read_is_a_gap(self):
        rounds = "## Reviews\n| Round | Commit | Verdict | New findings | Still open |\n|---|---|---|---|---|\n| 1 | a1b2c3d | FAIL | {} | {} |\n| 2 | b2c3d4e | PASS | 0 | 0 |\n"
        long = "9" * 5000
        for said, new, left, text in [(2, long, 0, "round 1 is open"), (2, 0, long, "round 1 is open"), (long, 0, 0, "does not have rounds 1 to"), (10 ** 12, 0, 0, "does not have rounds 1 to")]:
            with self.subTest(said=str(said)[:9], new=str(new)[:9]):
                self.assertIn(text, verdicts([changed("a.py")], f"review | w | Used: {said} rounds, PASS", body=rounds.format(new, left))["review"].detail)

    def test_entries_that_share_a_name_each_need_their_pass(self):
        tests = "## Tests\n| Test | What it proves | Result |\n|---|---|---|\n| ASpec | a | PASS |\n| ASpec | b | PASS |"
        for results, verdict, text in [(["PASS", "PASS"], "OK", ""), (["PASS", "FAIL"], "MISSING", "the reviewer says FAIL"), (["PASS"], "MISSING", "has not said why")]:
            with self.subTest(results=results):
                rows = "".join(f"| ASpec | {result} | I ran the test and saw how it ended. |\n" for result in results)
                found = self.judged(tests, f"| Entry | Verdict | Why |\n|---|---|---|\n{rows}")
                self.assertEqual(verdict, found.verdict)
                self.assertIn(text, found.detail)

    def test_a_requirement_shown_twice_needs_the_reviewer_twice(self):
        body = "## Requirements\n| ID | Result |\n|---|---|\n| AB-2 | PASS |\n\n## Staging verification\n| ID | Result |\n|---|---|\n| AB-2 | PASS |"
        row = "| AB-2 | PASS | I read the note and it was there. |\n"
        table = "| Entry | Verdict | Why |\n|---|---|---|\n"
        self.assertIn("Two entries with one name need two rows", self.judged(body, table + row).detail)
        self.assertEqual("OK", self.judged(body, table + row + row).verdict)
        self.assertIn("a full sentence", self.judged(body, table + row + "| AB-2 | PASS | |").detail)

    def test_a_failure_in_a_later_table_counts(self):
        body = "## Requirements\n| ID | Result |\n|---|---|\n| AB-2 | PASS |"
        entries = "| Entry | Verdict | Why |\n|---|---|---|\n| AB-2 | {} | I read the note and it was there. |\n"
        self.assertIn("AB-2: the reviewer says FAIL", self.judged(body, entries.format("PASS") + "\n" + entries.format("FAIL")).detail)

    def test_a_requirement_or_journey_that_has_not_passed_is_open_however_it_is_written(self):
        for report in ("Requirements", "Journeys"):
            for result in ("FAIL", "Passed", "Not met", "", "NOT TESTED: later", "NOT IN SCOPE", "N/A"):
                with self.subTest(report=report, result=result):
                    found = self.judged(f"## {report}\n| ID | What | Result |\n|---|---|---|\n| AB-2 | x | {result} |")
                    self.assertEqual(("MISSING", "AB-2 did not pass"), (found.verdict, found.detail.split(":")[0]))
        self.assertIn("AB-3 did not pass", self.judged("## Requirements\n| ID | What | Result |\n|---|---|---|\n| AB-2 | x | NOT IN SCOPE: later |\n| AB-3 | x |").detail)
        self.assertIn("AB-2: the reviewer has not said why", self.judged("## Requirements\n| ID | What | Result |\n|---|---|---|\n| AB-2 | x | PASS |").detail)

    def test_a_requirement_or_journey_out_of_scope_need_not_pass(self):
        for report in ("Requirements", "Journeys"):
            for result in ("NOT IN SCOPE: later", "Not applicable, no page here"):
                with self.subTest(report=report, result=result):
                    self.assertEqual("OK", self.judged(f"## {report}\n| ID | What | Result |\n|---|---|---|\n| AB-2 | x | {result} |").verdict)

    def test_a_finding_that_is_not_closed_keeps_the_review_open(self):
        header = "| ID | Round | Finding | Status | Fixed in | Verified |\n|---|---|---|---|---|---|\n"
        for row, verdict in [("1 | a leak | FIXED | b2 | R2", "OK"), ("1 | a leak | FIXED | b2 | 2", "OK"), ("1 | a leak | **FIXED** | b2 | R2", "OK"), ("1 | a leak | DROPPED (user OK 2030-01-02) | |", "OK"),
                             *[(f"1 | a leak | {status} | b2 | R2", "MISSING") for status in ("DROPPED", "DROPPED (user OK 2030-01-02), open again", "FIXED (unverified)", "NOT FIXED", "OPEN", "STILL OPEN", "")],
                             *[(f"1 | a leak | FIXED | b2 | {verified}", "MISSING") for verified in ("", "R1", "R3", "yes", "the bot")],
                             *[(f"{place} | a leak | {status}", "MISSING") for place in ("Round 1", "R1", "last", "the bot", "", "7") for status in ("FIXED | b2 | R2", "DROPPED (user OK 2030-01-02) | |")]]:
            with self.subTest(row=row):
                self.assertEqual(verdict, self.judged("", f"{header}| R1-1 | {row} |", 2, found=int(row.startswith("1 |"))).verdict)
        self.assertIn("R1-1 must be FIXED", self.judged("", f"{header}| R1-1 | 1 | a leak | OPEN | | |", 2).detail)
        self.assertIn("every new finding of round 1", self.judged("", header + "| R1-1 | 1 | a leak | FIXED | b2 | R2 |\n" * 2, 2, found=2).detail)
        self.assertEqual("OK", self.judged("", f"{header}| - | 1 | a leak | FIXED | b2 | R2 |\n| - | 1 | a typo | FIXED | b2 | R2 |", 2, found=2).verdict)

    def test_the_findings_add_up_to_what_each_round_says_is_open(self):
        def judged(second, *issues):
            rounds = f"| 1 | a1b2c3d | FAIL | 1 | 0 |\n| 2 | b2c3d4e | FAIL | 0 | {second} |\n| 3 | c3d4e5f | PASS | 0 | 0 |\n"
            body = f"## Reviews\n| Round | Commit | Verdict | New findings | Still open |\n|---|---|---|---|---|\n{rounds}\n| ID | Round | Finding | Status | Fixed in | Verified |\n|---|---|---|---|---|---|\n" + "\n".join(f"| {issue} |" for issue in issues)
            return verdicts([changed("a.py")], "review | w | Used: 3 rounds, PASS", body=body)["review"]
        early, late, dropped = "R1-1 | 1 | a leak | FIXED | b2 | R2", "R1-1 | 1 | a leak | FIXED | c3 | R3", "R1-1 | 1 | a leak | DROPPED (user OK 2030-01-02) | | "
        for second, issue, verdict in [(0, early, "OK"), (1, late, "OK"), (0, late, "MISSING"), (1, early, "MISSING"), (0, dropped, "OK"), (1, dropped, "OK"), (2, dropped, "MISSING"), *((second, late.replace("R1-1", name), verdict) for name in ("bot-1", "-") for second, verdict in ((0, "MISSING"), (1, "OK")))]:
            with self.subTest(second=second, issue=issue):
                found = judged(second, issue)
                self.assertEqual(verdict, found.verdict)
                self.assertIn("do not add up to what round 2 says" if verdict == "MISSING" else "3 rounds", found.detail)

    def test_a_skipped_review_shows_its_reason(self):
        found = verdicts([changed("a.py")], "review | w | Not used: a typo (user OK 2030-01-02)")["review"]
        self.assertEqual(("REVIEW", "a typo (user OK 2030-01-02)"), (found.verdict, found.why))

    def test_a_review_nobody_asked_for_counts_too(self):
        rounds = "## Reviews\n| Round | Commit | Verdict | New findings | Still open |\n|---|---|---|---|---|\n| 1 | a1b2c3d | PASS | 0 | 0 |\n\n| Skill | Verdict | Why |\n|---|---|---|\n| test | FAIL | The new rule has no test. |"
        found = verdicts([changed("a.rs")], "test | w | Used: ASpec", "review | w | Used: 1 round, PASS", body=rounds)
        self.assertIn("the reviewer says FAIL", found["test"].detail)

    def test_a_review_row_in_another_form_is_a_gap_and_no_review(self):
        for result in ("n/a", "not applicable, documents only", "No", "", "**Used:** 1 round, FAIL"):
            with self.subTest(result=result):
                self.assertEqual("OK", verdicts([changed("a.rs")], "test | w | Used: ASpec", f"review | w | {result}")["test"].verdict)
                self.assertEqual("MISSING", verdicts([changed("a.md")], f"review | w | {result}")["review"].verdict)
        self.assertNotIn("review", verdicts([changed("a.md")], "review | w | Not used: documents only"))

    def test_with_no_review_the_user_judges_each_skip_and_nobody_explains_a_pass(self):
        skipped = "review | w | Not used: a typo (user OK 2030-01-02)"
        for row, verdict in [("test | w | Used: ASpec", "OK"), ("test | w | Not used: a comment", "ASK"), ("test | w | Not used: a comment (user OK 2030-01-02)", "REVIEW")]:
            with self.subTest(row=row):
                self.assertEqual(verdict, verdicts([changed("a.py"), changed("a.rs")], skipped, row)["test"].verdict)


if __name__ == "__main__":
    unittest.main()
