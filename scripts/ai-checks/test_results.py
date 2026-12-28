import time
import unittest

from results import cases, outcome

REQUIREMENTS = "## Requirements\n| ID | Status |\n|---|---|\n| AB-2 | PASS |\n"


class Results(unittest.TestCase):

    def test_only_the_agreed_forms_are_a_pass_or_an_excuse(self):
        for expected, results in {
            "passed": ["PASS", "PASS (spec follows: a deleted note is gone)"],
            "idle": ["NOT IN SCOPE: the next change", "Not applicable, no phone here", "NOT TESTED: no server"],
            "failed": ["FAIL"],
            "unclear": ["", "Passed", "PASS.", "PASS, 57 tests", "57 passed", "FAIL, 2 of 9", "PASS (spec follows: x) but not met", "NOT TESTED", "NOT TESTED: TBD", "NOT TESTED because of time", "NOT IN THIS PR: later", "SKIPPED: later", "N/A", "ERROR", "200"],
        }.items():
            for said in results:
                with self.subTest(said=said):
                    self.assertEqual(expected, outcome(said))

    def outcomes(self, text, report="Staging verification", before=""):
        return [(case.name, case.outcome) for case in cases(f"{before}\n## {report}\n{text}", report)]

    def test_the_reason_can_stand_beside_the_result(self):
        header = "| ID | Requirement | Status | Met at | Proved by |\n|---|---|---|---|---|\n"
        for row, expected in [("| AB-2 | x | NOT IN SCOPE | | the next change |", "idle"), ("| AB-2 | x | NOT IN SCOPE | | |", "unclear"), ("| AB-2 | x | NOT TESTED | | no time |", "unclear"), ("| AB-2 | x | broken | | the next change |", "unclear")]:
            with self.subTest(row=row):
                self.assertEqual([("AB-2", expected)], self.outcomes(header + row, "Requirements"))

    def test_each_result_of_a_row_counts(self):
        for result, verdict, expected in [("PASS", "PASS", "passed"), ("PASS", "FAIL", "failed"), ("FAIL", "PASS", "failed"), ("409", "PASS", "unclear"), ("", "PASS", "unclear"), ("PASS", "", "unclear"), ("NOT TESTED: later", "PASS", "idle")]:
            with self.subTest(result=result, verdict=verdict):
                self.assertEqual([("a", expected)], self.outcomes(f"| Case | Result | Verdict |\n|---|---|---|\n| a | {result} | {verdict} |"))
        self.assertEqual([("a", "unclear")], self.outcomes("| Test | Result | Result |\n|---|---|---|\n| a | FAIL | PASS |", "Tests"))

    def test_each_table_of_a_report_lists_cases(self):
        for report in ("Requirements", "Journeys", "Tests", "Staging verification"):
            with self.subTest(report=report):
                self.assertEqual([("a", "passed"), ("b", "unclear")], self.outcomes("| Test | Result |\n|---|---|\n| a | PASS |\n\n| Test | Outcome |\n|---|---|\n| b | broken |", report))
        self.assertEqual([("a", "passed"), ("b", "failed")], self.outcomes("| **test** | *result* |\n|---|---|\n| a | PASS |\n\n## Docs\nx\n\n## Tests\n| Test | Result |\n|---|---|\n| b | FAIL |", "Tests"))

    def test_a_table_inside_a_proof_lists_cases_only_when_it_has_a_result(self):
        listed = "| Case | Result |\n|---|---|\n| a | PASS |\n\n### AB-2: It is gone\n"
        for table, expected in [("| Step | Answer |\n|---|---|\n| read it | 404 |", []), ("| Step | Status |\n|---|---|\n| read it | 404 |", [("read it", "unclear")]), ("| Step | STATUS |\n|---|---|\n| read it | 404 |", [("read it", "unclear")]), ("| Case | Result |\n|---|---|\n| b | PASS |", [("b", "passed")])]:
            with self.subTest(table=table):
                self.assertEqual([("a", "passed"), *expected], self.outcomes(listed + table, before=REQUIREMENTS))

    def test_a_table_under_a_heading_that_names_no_requirement_lists_cases(self):
        for heading in ("Cases", "Regression", "AB2", "The rest of AB-2"):
            with self.subTest(heading=heading):
                self.assertEqual([("delete twice", "unclear")], self.outcomes(f"### {heading}\n| Case | Outcome |\n|---|---|\n| delete twice | crashed |", before=REQUIREMENTS))
        for heading in ("`AB-2`, AB-3: Gone", "AB-1, AB-21: Gone"):
            with self.subTest(heading=heading):
                self.assertEqual([], self.outcomes(f"### {heading}\n| Case | Outcome |\n|---|---|\n| delete twice | 404 |", before=REQUIREMENTS))

    def test_only_the_stage_report_has_proofs(self):
        self.assertEqual([("read it", "unclear")], self.outcomes("### AB-2: Gone\n| Step | Answer |\n|---|---|\n| read it | 404 |", "Tests", REQUIREMENTS))

    def test_a_long_heading_of_names_with_commas_is_read_at_once(self):
        named = "## Requirements\n| ID | Status |\n|---|---|\n| a | PASS |\n| a, a | PASS |\n"
        started = time.monotonic()
        for end, expected in [("X", [("b", "unclear")]), (": It is sent", [])]:
            with self.subTest(end=end):
                self.assertEqual(expected, self.outcomes(f"### {'a, ' * 36}a{end}\n| Step | Answer |\n|---|---|\n| b | 200 |", before=named))
        self.assertLess(time.monotonic() - started, 1)

    def test_a_sample_in_code_is_no_case(self):
        self.assertEqual([], self.outcomes("```\n| Case | Result |\n|---|---|\n| a | PASS |\n```"))


if __name__ == "__main__":
    unittest.main()
