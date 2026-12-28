import unittest

import evidence
from rendered import markdown, shown
from results import cases

CALL = """```http
PATCH /v1/notes/42
X-Request-Id: 7

{"status":"kept","sizes":[3.5,null]}
```

```http
HTTP/1.1 409 Conflict
```"""


class Evidence(unittest.TestCase):

    def test_an_api_call_is_laid_out_and_colored(self):
        html = evidence.show(f"**After** the change:\n\n{CALL}")
        for part in ['<strong>After</strong>', '<span class="verb">PATCH</span> /v1/notes/', '<span class="key">X-Request-Id</span>',
                     '  <span class="key">&quot;status&quot;</span>: <span class="string">&quot;kept&quot;</span>',
                     '<span class="number">3.5</span>', '<span class="word">null</span>', '<span class="bad">HTTP/1.1 409 Conflict</span>']:
            self.assertIn(part, html)
        self.assertNotIn("<script>", evidence.show("<script>\n```js\n<script>\n```"))

    def proof(self, cell, proof, header="ID"):
        text = f"## Requirements\n| {header} | Result |\n|---|---|\n| {cell} | PASS |\n\n## Staging verification\n{proof}"
        return evidence.proof_of(cases(text, "Requirements")[0], evidence.blocks(text))

    def test_a_proof_is_found_however_the_cell_writes_the_id(self):
        for cell, heading, found in [("AB-2", "AB-2", True), ("**AB-2**", "AB-2", True), ("__AB-2__", "AB-2", True), ("AB-2", "AB-1, AB-2", True), ("AB-2a", "AB-2a", True), ("[AB-2](https://a.b/XY-12)", "AB-2", True),
                                     ("note-rules AB-2", "AB-2", True), ("note-rules AB-2", "note-rules AB-2", True), ("AB-2: the export is in UTF-8", "AB-2", True), ("Item L3", "Item L3", True), ("AB-2", "`AB-2`", True), ("`_draft` is kept", "`_draft` is kept", True),
                                     ("AB-2, AB-3", "AB-2", False), ("**AB-2**", "AB-3", False), ("Item L3", "Item L4", False)]:
            with self.subTest(cell=cell, heading=heading):
                self.assertEqual(found, "It shows." in self.proof(cell, f"### {heading}: The new title\nIt shows."))

    def test_a_name_with_a_comma_keeps_its_proof(self):
        body = "## Journeys\n| Journey | Result |\n|---|---|\n| Log in, then send | PASS |\n\n## Staging verification\n### Log in, then send: works\nThe note is sent."
        self.assertIn("The note is sent.", evidence.blocks(body)["Log in, then send"])

    def test_a_list_of_names_is_read_in_the_way_that_reaches_its_end(self):
        for cells, heading, expected in [(["AB-1", "AB-2: the note stays deleted"], "AB-1, AB-2: the note stays deleted, and nobody sees it", ["AB-1", "AB-2"]), (["x", "a", "a, b", "b, c"], "x, a, b, c: It works", ["x", "a", "b, c"]),
                                         (["a", "b", "a, b", "c"], "a, b, c: It works", ["a, b", "c"]), (["a", "b", "a, b"], "a, b: It works", ["a, b"]),
                                         (["AB-1", "AB-2"], "AB-1, AB-21: It works", ["AB-1", "AB-21"]), (["AB-1"], "AB-1, and more: It works", [])]:
            with self.subTest(heading=heading):
                rows = "".join(f"| {cell} | PASS |\n" for cell in cells)
                self.assertEqual(expected, list(evidence.blocks(f"## Requirements\n| ID | Result |\n|---|---|\n{rows}\n## Staging verification\n### {heading}\nIt is sent.")))

    def test_a_proof_is_not_shown_under_a_shorter_id(self):
        body = "## Requirements\n| ID | Result |\n|---|---|\n| AB-1 | PASS |\n\n## Staging verification\n### AB-10: Tenth\nIt is sent."
        self.assertEqual(["AB-10"], list(evidence.blocks(body)))

    def test_an_answer_that_repeats_a_key_is_shown_as_written(self):
        self.assertEqual(2, evidence.highlight('{"a":1,"a":2}').count("&quot;a&quot;"))

    def test_a_comment_in_a_script_does_not_end_the_proof(self):
        self.assertIn("The last line.", self.proof("AB-2", "### AB-2: It runs\n```sh\n## one\n### AB-3: two\n```\nThe last line.\n\n### AB-3: Next\nNot this."))
        self.assertNotIn("Not this.", self.proof("AB-2", "### AB-2: It runs\nx\n\n### AB-3: Next\nNot this."))

    def test_numbers_are_shown_as_they_were_written(self):
        shown = evidence.highlight('HTTP/1.1 200 OK\n\n{"size":12.50,"rate":0.12345678901234567890,"n":[1]}')
        for number in ("12.50", "0.12345678901234567890"):
            self.assertIn(f'<span class="number">{number}</span>', shown)

    def test_a_call_nested_too_deep_to_lay_out_is_shown_as_written(self):
        self.assertIn("[" * 100_000, evidence.highlight("HTTP/1.1 200 OK\n\n" + "[" * 100_000))

    def test_a_picture_is_named_by_its_words(self):
        self.assertEqual("<div>Picture: The empty list</div>", evidence.show("![The empty list]"))

    def test_text_that_looks_like_a_marked_number_is_shown_as_written(self):
        for text in ('{"a":"\\ue000123\\ue000"}', '{"a":"\\uE000123\\uE000"}', '{"a":"\ue000123\ue000"}'):
            with self.subTest(text=text):
                self.assertIn(evidence.escape(text.split(":")[1].rstrip("}")), evidence.highlight(text))

    def test_stars_in_code_stay_and_bold_text_can_hold_code(self):
        self.assertEqual("<div><code>**value**</code> and <strong>the <code>a</code> case</strong></div>", shown(evidence.show(markdown("<p><code>**value**</code> and <strong>the <code>a</code> case</strong></p>"))))

    def test_bold_text_can_wrap(self):
        self.assertEqual("<div>Now <strong>it is\nnot there</strong>.</div>", evidence.show("Now **it is\nnot there**."))


if __name__ == "__main__":
    unittest.main()
