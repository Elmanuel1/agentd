import re
import unittest

import page
import pr_body
import ai_checks
from checks import Check
from rules import Rule

REVIEW = Rule("review", "a second look", ".")


def rows(columns, found):
    found = [[*cells, *[""] * (len(columns) - len(cells))] for cells in found]
    return "".join(f"| {' | '.join(cells)} |\n" for cells in [columns, ["---"] * len(columns), *found]) + "\n" if found else ""


def shown(title, design, needed, findings, rounds, issues, reports=(), entries=(), checks=(), reviewed=None):
    body = "".join(f"## {name}\n{text}\n\n" for name, text in reports) + "## Reviews\n" + rows(pr_body.ROUND_COLUMNS, rounds) \
        + rows(pr_body.ISSUE_COLUMNS, issues) + rows(pr_body.ENTRY_COLUMNS, entries)
    return page.render(title, design, needed, findings, checks, body, bool(rounds or entries) if reviewed is None else reviewed)


class Page(unittest.TestCase):

    def test_text_from_the_pull_request_is_escaped(self):
        finding = ai_checks.Finding("<b>x", "OK", "`a.py` <script>alert(1)</script>", "<del>")
        html = shown("<img src=x>", "", {"<b>x": [Rule("<b>x", "<u>", ".")]}, [finding],
                           [["1", "<i>", "PASS", "0", "0"]], [["R1-1", "1", "<s>", "<em>"]])
        self.assertIn("<code>a.py</code> &lt;script&gt;", html)
        for raw in ("<script>", "<img", "<b>x", "<i>", "<u>", "<del>", "<s>", "<em>"):
            self.assertNotIn(raw, html)

    def test_open_items_come_first_and_skills_used_have_their_own_list(self):
        html = shown("t", "", {}, [ai_checks.Finding("done", "OK", "x"), ai_checks.Finding("open", "MISSING", "x")], [], [])
        self.assertLess(html.index("<strong>open"), html.index("<strong>done"))
        self.assertLess(html.index("<strong>open"), html.index("Skills used (1)"))
        self.assertLess(html.index("Skills used (1)"), html.index("<strong>done"))
        self.assertNotIn("Not used, with a reason", html)
        self.assertIn('aria-label="Skills: 1 of 2,', html)
        self.assertIn("No table of rounds", shown("t", "", {}, [ai_checks.Finding("review", "MISSING", "x")], [], [], reviewed=True))

    def test_a_pull_request_with_no_files_still_has_a_page(self):
        self.assertIn('aria-label="Skills: 0 of 0,', shown("t", "", {}, [], [], []))

    def test_a_card_gives_the_reason_and_a_round_its_own_findings_without_file_names(self):
        html = shown("t", "", {"review": [REVIEW, REVIEW]}, [ai_checks.Finding("review", "OK", "x", "It was read twice.")],
                           [["1", "c1", "FAIL", "1", "0"], ["2", "c2", "PASS", "0", "0"]], [["R1-1", "1", "a bug", "FIXED"]])
        self.assertIn("<ul><li>a second look</li></ul>", html)
        self.assertNotIn("a.py", html)
        self.assertIn("Complete</span><span>It was read twice.</span>", html)
        first, second = html.split("Round 1")[1].split("Round 2")
        self.assertIn("a bug", first)
        self.assertIn("No findings listed", second)

    def test_a_round_is_shown_as_passed_only_when_nothing_is_open(self):
        for row, icon in [("PASS 0 0", "✅"), ("PASS 0 3", "❌"), ("FAIL 1 0", "❌"), ("pending", "⏳")]:
            cells = (row.split() + ["", ""])[:3]
            with self.subTest(row=row):
                html = shown("t", "", {}, [], [["1", "c", *cells]], [])
                self.assertIn(f'<span class="icon">{icon}</span>', html)
                self.assertEqual(row != "pending", "still open" in html)

    def test_a_report_shows_each_case_failures_first_without_where_it_was_met(self):
        requirements = "\n| ID | Requirement | Status | Met at | Proved by |\n|---|---|---|---|---|\n" \
                       "| Q-1 | An empty note is refused | PASS | `store.rs:4` | sent one |\n| Q-2 | Only the owner sees it | FAIL | x | <i> |\n" \
                       "| Q-3 | | NOT IN SCOPE | | the next one |\n"
        html = shown("t", "", {}, [], [], [], [("Requirements", requirements), ("Tests", ""), ("Staging verification", "Not deployed yet.\n\n---\nfooter")],
                           [["Q-1", "PASS", "I sent an empty note and it was refused."]])
        self.assertIn("Requirements (1 failed, 1 not run or not in scope, 1 complete)", html)
        self.assertIn("1 failed under Requirements</p>", html)
        self.assertLess(html.index("Only the owner"), html.index("An empty note"))
        self.assertIn("<strong>Proved by</strong> sent one", html)
        self.assertIn("&lt;i&gt;", html)
        self.assertNotIn("store.rs", html)
        self.assertIn("No report yet.", html)
        self.assertIn("Not deployed yet.</p>", html)

    def test_cards_of_one_section_share_a_name_so_one_is_open_at_a_time(self):
        table = "| ID | Requirement | Status |\n|---|---|---|\n| Q-1 | a | PASS |\n| Q-2 | b | PASS |\n"
        html = shown("t", "", {}, [ai_checks.Finding("x", "OK", "x")], [["1", "c", "PASS", "0", "0"]], [], [("Requirements", table)])
        self.assertEqual(2, html.count('<details name="Requirements">'))
        self.assertEqual((1, 1), (html.count('<details name="skills">'), html.count('<details name="rounds">')))

    def test_a_stage_table_opens_to_what_happened(self):
        html = shown("t", "", {}, [], [], [], [("Staging verification", "| Case | Actual | Verdict |\n|---|---|---|\n| Accept | it closed | PASS |\n")], [["Accept", "PASS", "I accepted it and it closed."]])
        self.assertIn("(1 complete)", html)
        self.assertIn("<strong>Actual</strong> it closed", html)

    def test_the_page_opens_with_a_tab_and_its_numbers_for_each_report(self):
        def table(*results):
            return "| ID | Result |\n|---|---|\n" + "".join(f"| C-{place} | {result} |\n" for place, result in enumerate(results))
        findings = [ai_checks.Finding("a", "OK", "x"), ai_checks.Finding("b", "MISSING", "x")]
        reports = [("Requirements", table("PASS", "FAIL", "PASS", "NOT IN SCOPE: later")), ("Tests", table("PASS")), ("Staging verification", "Not deployed yet.")]
        rounds, issues = [["1", "c", "FAIL", "2", "0"], ["2", "d", "PASS", "0", "0"]], [["R1-1", "1", "x", "FIXED", "d", "R2"], ["R1-2", "1", "x", "FIXED (unverified)"]]
        html = shown("t", "", {}, findings, rounds, issues, reports, [["C-0", "PASS", "I tried it."]] * 2)
        for style, label in [("todo", "Skills: 1 of 2, accounted for"), ("todo", "Requirements: 1 of 3, 1 failed, 1 waiting, 1 not run or not in scope"),
                             ("ok", "Tests: 1 of 1, complete"), ("review", "Staging verification: 0 of 0, no report yet"), ("todo", "Findings fixed: 1 of 2, 2 rounds, the last one PASS")]:
            with self.subTest(label=label):
                self.assertRegex(html, f'<label class="{style}"><input (checked )?type="radio" name="tab" aria-label="{label}">')
        for finding, report, name in [(findings[1], reports[1], "Skills"), (findings[0], reports[1], "Skills"), (findings[0], reports[0], "Requirements")]:
            with self.subTest(opens=name, finding=finding.skill):
                html = shown("t", "", {}, [finding], [["1", "c", "PASS", "0", "0"]], [], [report], [["C-0", "PASS", "I tried it."]])
                self.assertEqual([name], re.findall(r'<input checked [^>]*aria-label="([\w ]+):', html))

    def test_the_page_opens_on_a_report_that_waits_for_the_reviewer(self):
        found = [ai_checks.Finding("a", "OK", "x")]
        html = shown("t", "", {}, found, [["1", "c", "PASS", "0", "0"]], [], [("Tests", "| Test | Result |\n|---|---|\n| a | PASS |")])
        self.assertEqual(["Tests"], re.findall(r'<input checked [^>]*aria-label="([\w ]+):', html))

    def test_a_change_whose_review_is_missing_waits_for_the_reviewer(self):
        html = page.render("t", "", {}, [], [], "## Tests\n| Test | Result |\n|---|---|\n| a | PASS |", True)
        self.assertIn("Tests: 0 of 1, 1 waiting", html)

    def test_a_change_that_needs_no_review_opens_on_its_skills(self):
        for skipped in ([], [ai_checks.Finding("review", "REVIEW", "a typo (user OK 2030-01-02)")]):
            with self.subTest(skipped=skipped):
                html = shown("t", "", {}, [ai_checks.Finding("pr-body", "OK", "x"), *skipped], [], [], [("Tests", "| Test | Result |\n|---|---|\n| a | PASS |")])
                self.assertIn("Tests: 1 of 1, complete", html)
                self.assertIn('<label class="review"><input type="radio" name="tab" aria-label="Findings fixed: 0 of 0, no review needed">', html)
                self.assertEqual(["Skills"], re.findall(r'<input checked [^>]*aria-label="([\w ]+):', html))

    def test_a_review_nobody_needs_leaves_the_other_cases_complete(self):
        report = [("Tests", "| Test | Result |\n|---|---|\n| a | PASS |\n| b | PASS |")]
        for verdict, said in [("PASS", "2 of 2, complete"), ("FAIL", "1 of 2, 1 failed")]:
            with self.subTest(verdict=verdict):
                self.assertIn(f"Tests: {said}", shown("t", "", {}, [], [], [], report, [["a", verdict, "I ran it."]], reviewed=False))

    def test_a_card_says_whether_something_is_missing(self):
        for verdict, title in [("OK", "What the author wrote"), ("REVIEW", "What the author wrote"), ("MISSING", "What is missing"), ("ASK", "What is missing")]:
            with self.subTest(verdict=verdict):
                self.assertIn(f"<h3>{title}</h3>", shown("t", "", {}, [ai_checks.Finding("pr-body", verdict, "x")], [], []))

    def test_every_finding_counted_is_shown(self):
        html = shown("t", "", {}, [], [["1", "c", "PASS", "0", "0"]], [["C-1", "/code-review", "a leak", "FIXED"]])
        self.assertIn("Findings fixed: 0 of 1", html)
        self.assertIn("a leak", html.split("Found outside the rounds")[1])
        self.assertNotIn("Found outside the rounds", shown("t", "", {}, [], [["1", "c", "FAIL", "1", "0"]], [["R1-1", "1", "a leak", "FIXED"]]))

    def test_two_cases_with_one_name_each_wait_for_their_pass(self):
        report = [("Tests", "| Test | What it proves | Result |\n|---|---|---|\n| a | b | PASS |\n| a | c | PASS |")]
        for count, said in [(1, "1 waiting for the reviewer, 1 complete"), (2, "2 complete")]:
            with self.subTest(count=count):
                self.assertIn(f"Tests ({said})", shown("t", "", {}, [], [], [], report, [["a", "PASS", "I ran it."]] * count))

    def test_two_cases_with_one_name_each_show_their_own_reason(self):
        report = [("Tests", "| Test | Result |\n|---|---|\n| a | PASS |\n| a | PASS |")]
        html = shown("t", "", {}, [], [], [], report, [["a", "PASS", "The first one."], ["a", "FAIL", "The second one."]])
        self.assertIn("Tests (1 failed, 1 complete)", html)
        self.assertEqual((1, 1), (html.count("The first one."), html.count("The second one.")))

    def test_a_second_verdict_that_is_a_failure_is_shown(self):
        for verdicts in (("PASS", "FAIL"), ("FAIL", "PASS")):
            with self.subTest(verdicts=verdicts):
                html = shown("t", "", {}, [], [], [], [("Tests", "| Test | Result |\n|---|---|\n| a | PASS |")], [["a", verdict, "I ran it."] for verdict in verdicts])
                self.assertIn("Tests (1 failed)", html)

    def test_a_result_that_says_neither_is_shown_as_unclear(self):
        html = shown("t", "", {}, [], [], [], [("Tests", "| Test | Result |\n|---|---|\n| a | it answered |\n| b | |")])
        self.assertIn("Tests: 0 of 2, 2 unclear", html)
        self.assertIn("it answered</span>", html)
        self.assertIn("No result</span>", html)

    def test_a_requirement_or_journey_not_tested_counts_as_one_to_fix(self):
        for report in ("Requirements", "Journeys"):
            with self.subTest(report=report):
                html = shown("t", "", {}, [], [], [], [(report, "| ID | Requirement | Status |\n|---|---|---|\n| Q-1 | x | NOT TESTED: later |\n| Q-2 | x | NOT IN SCOPE: later |")])
                self.assertIn(f"{report}: 0 of 1, 1 unclear", html)

    def test_the_checks_tab_lists_each_check_open_ones_first(self):
        html = shown("t", "", {}, [], [], [], checks=[Check("Bugs", "OK", "tried <b>"), Check("Removals", "SKIPPED", "nothing removed"), Check("Security", "MISSING", "no result")])
        self.assertIn("Checks: 1 of 2, 1 to fix, 1 do not apply", html)
        self.assertIn("tried &lt;b&gt;", html)
        self.assertEqual(["Security", "Bugs", "Removals"], re.findall(r'class="check">.*?<strong>(\w+)', html))

    def test_the_reviewer_decides_what_passed(self):
        report = [("Requirements", "| ID | Requirement | Status |\n|---|---|---|\n| Q-1 | locked | PASS |\n")]
        for entry, said in [(["Q-1", "PASS", "I tried it."], "1 complete"), (["Q-1", "FAIL", "It opened."], "1 failed"), (["Q-1", "Met", "It opened."], "1 failed"), (["Q-2", "PASS", "Another one."], "1 waiting for the reviewer")]:
            with self.subTest(entry=entry):
                html = shown("t", "", {}, [], [], [], report, [entry])
                self.assertIn(f"Requirements ({said})", html)
                self.assertEqual(entry[0] == "Q-1", entry[2] in html)
                self.assertEqual(said == "1 failed", "1 failed under Requirements" in html)

    def test_a_card_opens_to_its_proof_however_the_cell_writes_the_id(self):
        for cell, heading in [("AB-2", "AB-2"), ("**AB-2**", "AB-2"), ("[AB-2](https://a.b)", "AB-2, AB-3")]:
            with self.subTest(cell=cell):
                html = shown("t", "", {}, [], [], [], [("Requirements", rows(["ID", "Result"], [[cell, "PASS"]])), ("Staging verification", f"### {heading}: Sent\nThe reader sees the title.")])
                self.assertEqual(1, html.split('<div class="proof">')[1].split("</details>")[0].count("The reader sees the title."))

    def test_a_fix_no_later_round_has_read_is_not_done(self):
        for verified, count in (("R2", "1 of 1"), ("", "0 of 1")):
            with self.subTest(verified=verified):
                html = shown("t", "", {}, [], [["1", "a1", "FAIL", "1", "0"], ["2", "b2", "PASS", "0", "0"]], [["R1-1", "1", "a leak", "FIXED", "b2", verified]])
                self.assertIn(f"Findings fixed: {count}", html)

    def test_a_page_with_nothing_open_says_the_description_is_complete_and_not_that_tests_pass(self):
        done, tests = [ai_checks.Finding("a", "OK", "x")], [("Tests", "| Test | Result |\n|---|---|\n| a | PASS |")]
        for findings, entries, complete in [(done, [["a", "PASS", "I ran it."]], True), (done, [], False), ([ai_checks.Finding("a", "MISSING", "x")], [["a", "PASS", "I ran it."]], False)]:
            with self.subTest(findings=findings, entries=entries):
                html = shown("t", "", {}, findings, [["1", "c", "PASS", "0", "0"]], [], tests, entries)
                self.assertEqual(complete, "Description complete. CI says whether the tests pass." in html)
                self.assertNotRegex(html, r"(?i)\bpassed\b")


if __name__ == "__main__":
    unittest.main()
