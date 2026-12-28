import unittest

from pr_body import requirement, section, split, table


class Description(unittest.TestCase):

    def test_a_row_is_about_the_one_requirement_it_opens_with(self):
        one = ["AB-2", "__AB-2__", "**AB-2**", "`AB-2`", "(AB-2)", "[AB-2](https://a.b/XY-1)", "AB-2: exports in UTF-8", "**AB-2:** exports", "AB-2: as AB-1 does"]
        several = ["AB-2, AB-3", "AB-2, and AB-3", "AB-2; AB-3", "AB-2 and AB-3", "AB-2 or AB-3", "AB-2 & AB-3", "AB-2/AB-3", "AB-2 + AB-3", "AB-2<br>AB-3", "AB-2 · AB-3", "AB-2 AB-3", "AB-2 (and AB-3)",
                   "AB-2 (AB-3)", "(AB-2) and (AB-3)", "AB-2 (client), SEC-3 (server)", "AB-2 AND AB-3", "AB-2 plus AB-3", "AB-2 to AB-4", "AB-2 through AB-4", "AB-2..AB-4", "AB-2-AB-4", "AB-2 to 4", "AB-2 through 4", "AB-2, 003", "AB-2-4", "AB-2 up to 4", "AB-2 to **4**", "AB-2 and ab-3", "AB-2a, b", "AB-2a-c", "AB-2 (first part)", "AB-2 the note is kept", "AB-2–AB-4", "AB-2 - 4", "**AB-2**, `AB-3`", "[AB-2](https://a.b), [AB-3](https://a.b)"]
        for column, cells, expected in [("ID", [*one, "note-rules AB-2", "note-rules: AB-2"], "AB-2"), ("Requirement", one, "AB-2"),
                                        ("ID", [*several, "note-rules AB-2, AB-3", "none", "", "ab-2"], ""), ("Requirement", [*several, "Exports in UTF-8", "exports UTF-8", ""], "")]:
            for cell in cells:
                with self.subTest(column=column, cell=cell):
                    self.assertEqual(expected, requirement({column: cell, "Result": "PASS"}))
        self.assertEqual("", requirement({}))
        for name in ["ABC-011", "SEC-NET-01", "X2X-ABC-3", "ABCD-2XY-3", "JR-02c", "CVE-2030-0001"]:
            self.assertEqual(name, requirement({"ID": name}))

    def test_a_heading_inside_code_does_not_end_a_section(self):
        text = "\n````\n```\n## again\n```\n````\nafter\n"
        self.assertEqual(text, section(f"## Tests{text}## Next\nx", "Tests"))

    def test_a_table_inside_code_is_a_sample(self):
        sample = "```markdown\n| Skill | Result |\n|---|---|\n| a | sample |\n```\n"
        self.assertEqual([["a", "real"]], table(sample + "| Skill | Result |\n|---|---|\n| a | real |", ["Skill", "Result"]))

    def test_every_table_with_the_columns_is_read(self):
        one = "| Skill | Verdict |\n|---|---|\n| a | {} |\n"
        self.assertEqual([["a", "PASS"], ["a", "FAIL"]], table(one.format("PASS") + "\n" + one.format("FAIL"), ["Skill", "Verdict"]))

    def test_a_short_row_is_filled_up_and_not_dropped(self):
        self.assertEqual([["2", "FAIL", ""]], table("| Round | Verdict | Why |\n|---|---|---|\n| 2 | FAIL |", ["Round", "Verdict", "Why"]))

    def test_a_larger_heading_ends_a_section_too(self):
        self.assertEqual("\nx\n", section("## Tests\nx\n# Rollout\ny", "Tests"))

    def test_a_cell_all_in_bold_or_code_reads_as_its_words(self):
        self.assertEqual(["PASS", "a", "b", "_c_", "**a** and **b**", "~~PASS~~", "a_note_is_kept", "a_b"], split("| **PASS** | `a` | **`b`** | _c_ | **a** and **b** | ~~PASS~~ | `a_note_is_kept` | **`a_b`** |"))

    def test_a_cell_that_is_one_link_reads_as_its_words(self):
        self.assertEqual(["PASS", "PASS", "a1b2c3d", "[a](https://a.b), [b](https://a.b)"],
                         split("| [PASS](https://a.b) | **[PASS](https://a.b)** | [`a1b2c3d`](https://a.b) | [a](https://a.b), [b](https://a.b) |"))

    def test_a_cell_keeps_code_and_an_escaped_bar(self):
        self.assertEqual(["review", "Used: 12 cases in `ASpec`", "x `a|b`"], split(r"| `review` | Used: 12 cases in `ASpec` | x `a\|b` |"))


if __name__ == "__main__":
    unittest.main()
