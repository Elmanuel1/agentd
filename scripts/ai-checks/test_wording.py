"""The rule of the whole check: a form it does not know never passes."""
import unittest

import test_whole_run
from test_rules import CODE
from wording import judge_wording

BODY = test_whole_run.WholeRun.CODE_BODY
ROUNDS = "| 1 | a1b2c3d | PASS | 0 | 0 |\n"
TWO_ROUNDS = "| 1 | e5f6a7b | FAIL | 1 | 0 |\n| 2 | a1b2c3d | PASS | 0 | 0 |\n"
HEADER = "| ID | Round | Finding | Status | Fixed in | Verified |\n|---|---|---|---|---|---|\n"


def with_finding(row, rounds=TWO_ROUNDS):
    return BODY.replace("Used: 1 round, PASS", f"Used: {rounds.count('PASS') + rounds.count('FAIL')} rounds, PASS").replace(ROUNDS, rounds) + f"\n\n{HEADER}| {row} |"


def changed(old, new):
    assert old in BODY, old
    return BODY.replace(old, new)


def judged(text):
    """A report whose case "b" the reviewer passed."""
    return after("Tests", text).replace("| AB-2 | PASS | Every", "| b | PASS | I ran the test and saw how it ended. |\n| AB-2 | PASS | Every")


def after(section, text):
    return changed(f"## {section}\n", f"## {section}\n{text}\n\n")


TEST, REQUIREMENT, BUGS = "It cannot be read | PASS |", "A deleted note stays deleted | PASS |", "| Bugs | PASS | nothing found |"
PICTURE = '<a target="_blank" rel="noopener noreferrer" href="https://a.b/c.png"><img src="https://a.b/c.png" alt="{}" style="max-width: 100%;"></a>'
CHECKBOX = '<ul class="contains-task-list">\n<li class="task-list-item"><input type="checkbox" id="" disabled="" class="task-list-item-checkbox" aria-label="Incomplete task"> The load test</li>\n</ul>'
FOOTNOTE = '<sup><a href="#user-content-fn-1-e1" id="user-content-fnref-1-e1" data-footnote-ref="" aria-describedby="footnote-label">1</a></sup>'
NOTE = '<div class="markdown-alert markdown-alert-{}" dir="auto"><p class="markdown-alert-title" dir="auto"><svg data-component="Octicon" class="octicon octicon-{} mr-2" viewBox="0 0 16 16" width="16" height="16" aria-hidden="true"><path d="M0"></path></svg>{}</p><p dir="auto">One run is enough.</p>\n</div>'
EMOJI = '<g-emoji class="g-emoji" alias="x">{}</g-emoji>'
SPANNED = '<table role="table"><tbody><tr><th>Test</th><th colspan="2">Result</th></tr><tr><td>b</td><td>PASS</td><td>broken</td></tr></tbody></table>'
# What GitHub makes of each, under ## Tests or beside a pass in its table.
UNKNOWN_HTML = {
    "a picture": PICTURE.format("the list"),
    "a picture that says it failed": PICTURE.format("FAIL"),
    "an emoji GitHub draws": '<img class="emoji" title=":shipit:" alt=":shipit:" src="https://a.b/shipit.png" height="20" width="20" align="absmiddle">',
    "an open checkbox": CHECKBOX,
    "a footnote": FOOTNOTE,
    "a merged header": SPANNED,
    "a merged cell": SPANNED.replace(' colspan="2"', "").replace("<td>b", '<td rowspan="2">b'),
    "a line break in code": '<code class="notranslate">a<br>b</code> FAIL <code class="notranslate">c</code>',
    "empty code that looks like a fence": "<p><code></code><code></code></p><p>FAIL</p><p><code></code><code></code></p>",
    "a link over a part of the word": 'FA<a href="https://a.b" rel="nofollow">IL</a>',
    "code marks over a part of the word": "FA<code>I</code>L",
    "code marks over the end of the word": "FA<code>IL</code>",
    "code marks over the start of the word": "<code>FA</code>IL",
    "a failure between two pieces of code": "<code>a</code> it FAILED <code>b</code>",
    "a failure that touches a piece of code": "<code>a</code>-FAIL-<code>b</code>",
    "a failure between two links with a backtick": '<a href="https://a.b/`">a</a> it FAILED <a href="https://a.b/`">b</a>',
    "a character inside the word that does not show": "FA\ufe0fIL",
    "a stand-in the author typed": "PASS \ue010",
    "a character after a letter that does not show": "done\ufe0f",
    "a warning": NOTE.format("warning", "alert", "Warning"),
    "a caution": NOTE.format("caution", "stop", "Caution"),
    "a picture in code": '<code><img src="https://a.b/c.png" alt="FAIL"></code>',
    "a picture in a block of code": '<pre><img src="https://a.b/c.png" alt="FAIL"></pre>',
    "a checkbox in a block of code": f"<pre>{CHECKBOX}</pre>",
    "a line of its own in code": "<div><code>a\n2</code> FAIL <code>3</code></div>",
    "a diagram": '<section class="js-render-needs-enrichment" data-type="mermaid"><div class="js-render-enrichment-target" data-plain="graph TD"><pre lang="mermaid" class="notranslate">graph TD</pre></div></section>',
    "words in another label": '<span aria-label="FAIL">x</span>',
    "a failure as a bare address": '<a href="https://a.b/fail" rel="nofollow">https://a.b/fail</a>',
    "words that only show on hover": '<span title="FAIL">PASS</span>',
    "an element nobody has seen yet": "<newer>x</newer>",
    **{f"the emoji {mark}": EMOJI.format(mark) for mark in ("\u203c\ufe0f", "\u2049\ufe0f", "\u3030\ufe0f", "\u2194\ufe0f")},
    **{f"the mark {mark}": mark for mark in ("\u00d7", "0\ufe0f\u20e3", "\u21bb", "\u2370")},
}
KNOWN = {
    "every part is there": BODY,
    "a pass whose spec follows": changed(REQUIREMENT, "A deleted note stays deleted | PASS (spec follows: a deleted note is gone) |"),
    "a test not run, with a reason": changed("PASS |\n\n## Skills", "PASS |\n| `b` | It is slow | NOT TESTED: no server here |\n\n## Skills"),
    "a check that does not apply": changed("| Removals | not applicable | nothing found |", "| Removals | not applicable, nothing goes away | |"),
    "a finding that a later round read": with_finding("R1-1 | 1 | the upload failed ⏳ | FIXED | a1b2c3d | R2"),
    "a finding with its round as a number": with_finding("R1-1 | 1 | the upload failed | FIXED | a1b2c3d | 2"),
    "a finding with another ID, open for a round": with_finding("F-1 | 1 | a leak | FIXED | a1b2c3d | R3", "| 1 | e5f6a7b | FAIL | 1 | 0 |\n| 2 | e5f6a7c | FAIL | 0 | 1 |\n| 3 | a1b2c3d | PASS | 0 | 0 |\n"),
    "a finding the user dropped": with_finding("R1-1 | 1 | the upload failed | DROPPED (user OK 2030-01-02) | | "),
    "a skill the change does not need": changed("| pr-body | w |", "| writing | w | Not used: no guide changes |\n| pr-body | w |"),
    "a colored tick": after("Tests", "The load test \u2714\ufe0f"),
    "a quoted state in code marks": changed("## Tests\n", "## Staging verification\n### AB-2: It shows `FAILED`\nThe page says `FAILED ❌`.\n\n## Tests\n"),
    "a failure in a block of code": changed("## Tests\n", "## Staging verification\n### AB-2: It says so\n\n```\nFAILED ❌\n```\n\n## Tests\n"),
    "a reason that says what fails without the fix": changed("Every case was run and the result was right.", "The test fails when the rule is taken out."),
}
UNKNOWN = {
    # A failure in words, wherever it stands
    "FAIL in italics": after("Tests", "The load test: *FAIL*"),
    "FAIL in the middle of a line": after("Tests", "The load test ended in FAIL today"),
    "FAIL at the end of a line": after("Tests", "Bugs - FAIL"),
    "a count of failures": after("Tests", "2 tests failed"),
    "failed under another column": after("Tests", "| Suite | Outcome |\n|---|---|\n| api | Failed |"),
    "a failure beside a pass": changed(TEST, "It failed twice | PASS |"),
    "a waiting icon beside a pass": changed(TEST, "⏳ one more to run | PASS |"),
    "a failure in the reason of a test not run": changed(TEST, "It cannot be read | PASS |\n| `b` | x | NOT TESTED: it failed twice |"),
    "words after a dropped finding": with_finding("R1-1 | 1 | a leak | DROPPED (user OK 2030-01-02), open again | | "),
    "a round given as a word": with_finding("R1-1 | last | a leak | FIXED | a1b2c3d | R2"),
    "a review the reviewer says was not run": changed("| Skill | Verdict | Why |\n|---|---|---|\n", "| Skill | Verdict | Why |\n|---|---|---|\n| review | NOT RUN | There was no time to read the change. |\n"),
    "a count of open findings with another ID that does not add up": with_finding("F-1 | 1 | a leak | FIXED | a1b2c3d | R3", "| 1 | e5f6a7b | FAIL | 1 | 0 |\n| 2 | e5f6a7c | FAIL | 0 | 0 |\n| 3 | a1b2c3d | PASS | 0 | 0 |\n"),
    "a second column of results in capitals": judged("| Test | Result | RESULT |\n|---|---|---|\n| b | PASS | broken |"),
    "a column with no name": judged("| Test | Result | |\n|---|---|---|\n| b | PASS | broken |"),
    "a test not run whose reason is another column": changed(TEST, "It cannot be read | PASS |\n| `b` | It is slow | NOT TESTED |"),
    "a requirement whose reason is where it is met": changed("| ID | Requirement | Status |\n|---|---|---|\n", "| ID | Requirement | Status | Met at |\n|---|---|---|---|\n| AB-3 | x | NOT IN SCOPE | notes |\n"),
    **{f"a pass whose spec follows {note!r}": changed(REQUIREMENT, f"A deleted note stays deleted | PASS (spec follows: {note}) |") for note in ("TBD", "pending", "-", "none", "TODO: write it")},
    "a skill in bold": changed("| pr-body | w |", "| writing | w | **Used:** 1 round, FAIL |\n| pr-body | w |"),
    "a count of open findings that does not add up": with_finding("R1-1 | 1 | a leak | FIXED | a1b2c3d | R3", "| 1 | e5f6a7b | FAIL | 1 | 0 |\n| 2 | e5f6a7c | FAIL | 0 | 0 |\n| 3 | a1b2c3d | PASS | 0 | 0 |\n"),
    # A result in any other form
    **{f"the result {said!r}": changed(TEST, f"It cannot be read | {said} |") for said in ("Passed", "PASS.", "pass", "APPROVE", "OK", "57 passed", "PASS, it crashed", "*PASS*", "✅", "✅ PASS", "~~PASS~~", "", "PASS (spec follows: x) but not met", "NOT TESTED", "N/A", "SKIPPED", "it crashed")},
    **{f"the status {said!r} of a requirement": changed(REQUIREMENT, f"A deleted note stays deleted | {said} |") for said in ("Met", "NOT TESTED: later", "NOT IN SCOPE")},
    **{f"the check {said!r}": changed(BUGS, f"| Bugs | {said} | nothing found |") for said in ("Passed", "none", "PASS (spec follows: x)", "not run")},
    **{f"the skill row {said!r}": changed("| pr-body | w | Used: the agreed plan |", f"| pr-body | w | {said} |") for said in ("Used the plan", "used: the plan", "Used:the plan", "Pending", "*Used:* the plan", "Used: ", "Used: the plan ⏳", "Used: it failed")},
    "any other row for a skill the change does not need": changed("| pr-body | w |", "| writing | w | n/a |\n| pr-body | w |"),
    **{f"the finding {said!r}": with_finding(f"R1-1 | 1 | a leak | {said}") for said in ("OPEN | | ", "FIXED | a1b2c3d | ", "FIXED | a1b2c3d | R1", "FIXED | a1b2c3d | R7", "FIXED | a1b2c3d | later", "fixed | a1b2c3d | R2", "FIXED (unverified) | a1b2c3d | R2", "DROPPED | | ")},
    **{f"the last round {said!r}": changed(ROUNDS, f"| 1 | a1b2c3d | {said} |\n") for said in ("PASS | 0 | none", "Passed | 0 | 0", "PASS | 0 | 1", "PASS ⏳ | 0 | 0")},
    "an earlier round in another form": with_finding("R1-1 | 1 | a leak | FIXED | a1b2c3d | R2", TWO_ROUNDS.replace("FAIL", "broken")),
    "a file's name in the reviewer's reason": changed("Every case was run and the result was right.", "I ran a_name and the result was right."),
    "the reviewer's entry in another form": changed("| AB-2 | PASS |", "| AB-2 | Met |"),
    # Words that look like a link and are none, because an address has no space
    **{f"the typed link {new!r}": changed(old, new) for old, new in {
        TEST: "It cannot be read | [PASS](it crashed) |", REQUIREMENT: "A deleted note stays deleted | [PASS](not yet) |", BUGS: "| Bugs | [PASS](not run yet) | nothing found |",
        "| AB-2 | PASS |": "| AB-2 | [PASS](it crashed) |", "| pr-body | PASS |": "| pr-body | [PASS](not checked) |", "| pr-body | w | Used: the agreed plan |": "| pr-body | w | [Used: the agreed plan](not yet) |",
        "Used: 1 round, PASS": "[Used: 1 round, PASS](not done)"}.items()},
    **{f"the last round with {said!r}": changed(ROUNDS, f"| 1 | a1b2c3d | {said} |\n") for said in ("[PASS](2 checks were not run) | 0 | 0", "PASS | 0 | [0](3 still open)")},
    **{f"the finding with {said!r}": with_finding(f"R1-1 | 1 | a leak | {said}") for said in ("[FIXED](not yet) | a1b2c3d | R2", "FIXED | a1b2c3d | [R2](not read yet)")},
    "stars that show": changed(TEST, "It cannot be read | \\*\\*PASS\\*\\* |"),
    **{f"a larger heading {name!r}": changed(f"## {name}\n", f"# {name}\n") for name in ("Requirements", "Tests", "Skills", "Reviews")},
    "a part under a larger heading": changed("## Tests\n", "# Tests\n").replace("\n\n## Skills", "\n\n## Integration\n| Test | Result |\n|---|---|\n| b | FAIL |\n\n## Skills"),
    # A heading, a table or an icon the check does not know
    **{f"the second heading {heading!r}": f"{BODY}\n\n## {heading}\n| Case | Result |\n|---|---|\n| b | {said} |" for said in ("PASS", "FAIL") for heading in ("2. Staging verification", "Pending Staging verification", "The Tests", "Tests2", "2. Reviews", "Te\u200bsts")},
    **{f"the heading {heading!r}": changed("## Tests\n", f"## {heading}\n") for heading in ("Tests: FAIL", "Tests: it crashed", "❌ Tests", "🧪 Tests", "FAIL Tests", "Tests: PASS")},
    "a table with other columns under Reviews": f"{BODY}\n\n| Area | State |\n|---|---|\n| Bugs | broken |",
    "a table with other columns under Skills": changed("## Reviews\n", "| Tool | State |\n|---|---|\n| lint | broken |\n\n## Reviews\n"),
    **{f"a failure under {column} of a report": after("Tests", f"| Test | {column} | Result |\n|---|---|---|\n| c | it failed | PASS |").replace("| AB-2 | PASS | Every", "| c | PASS | I ran the test and saw how it ended. |\n| AB-2 | PASS | Every") for column in ("Why", "Finding")},
    "a table with no result under Tests": after("Tests", "| Test | Outcome |\n|---|---|\n| c | broken |"),
    **{f"the icon {icon}": after("Tests", f"The load test {icon}") for icon in "❌🔴⛔⏳⚠👀🙋🟡🚫🛑❗✖⌛🟠"},
    **{f"the words {words!r}": after("Tests", words) for words in ("It fails", "It is failing", "A failure", "F**AIL**ED", "<b>FAIL</b>", "REQUEST_CHANGES", "ＦＡＩＬ", "fa\u00adiled", "`a ` FAIL `b`")},
    "a failure under Reviews": f"{BODY}\n\nVERDICT: FAIL",
    "a failure in the detail of a check": changed(BUGS, "| Bugs | PASS | one input failed |"),
}


class Wording(unittest.TestCase):

    def test_only_the_prescribed_forms_pass(self):
        run = test_whole_run.WholeRun().run_check
        for expected, bodies in ((0, KNOWN), (1, UNKNOWN)):
            for name, body in bodies.items():
                with self.subTest(name=name):
                    failed, messages, _ = run(body, CODE, changed_files=1)
                    self.assertEqual(expected, failed, messages)

    def test_what_the_reader_does_not_know_is_a_gap_as_github_shows_it(self):
        run, beside = test_whole_run.WholeRun().run_check, changed(TEST, "It cannot be read HERE | PASS |")
        for name, html in UNKNOWN_HTML.items():
            for place, body in (("under the heading", after("Tests", "HERE")), ("beside a pass", beside)):
                with self.subTest(name=name, place=place):
                    failed, messages, _ = run(body, CODE, html=html)
                    self.assertEqual(1, failed)
                    self.assertRegex("".join(messages), '(holds something the check does not know|says ")')
        for body in (after("Tests", "HERE"), beside):
            self.assertEqual(0, run(body, CODE, html="<strong>twice</strong>")[0])
        for name, html in (("a link", '<a href="https://a.b/fail-over" rel="nofollow">the run</a>'), ("a keyword", '<span class="issue-keyword tooltipped tooltipped-se" aria-label="This pull request closes issue #12.">Fixes</span> <a class="issue-link js-issue-link" href="https://github.com/a/b/issues/12">#12</a>')):
            for body in (after("Tests", "HERE"), beside):
                with self.subTest(name=name):
                    self.assertEqual((0, []), run(body, CODE, html=html)[:2])
        for name, icon in (("note", "info"), ("tip", "light-bulb"), ("important", "report")):
            with self.subTest(name=name):
                self.assertEqual((0, []), run(after("Tests", "HERE"), CODE, html=NOTE.format(name, icon, name.title()))[:2])

    def test_a_placeholder_says_nothing_whatever_marks_it_carries(self):
        for proof, code in [("**TBD**", 1), ("_none_", 1), ("~~todo~~", 1), ("`n/a`", 1), ("[none](https://a.b)", 1), ("\\*\\*TBD\\*\\*", 1), ("**the agreed plan**", 0), ("[the plan](https://a.b)", 0), ("`make plan`", 0)]:
            with self.subTest(proof=proof):
                self.assertEqual(code, test_whole_run.WholeRun().run_check(changed("Used: the agreed plan", f"Used: {proof}"), CODE)[0])
                self.assertEqual(code, test_whole_run.WholeRun().run_check(changed("| Removals | not applicable | nothing found |", f"| Removals | not applicable | {proof} |"), CODE)[0])

    def test_a_picture_belongs_under_the_heading_of_a_proof(self):
        for before, alt, code in [("### AB-2: The list\n", "The empty list", 0), ("### AB-2: The list\n", "The upload failed", 1), ("", "The empty list", 1), ("### AB-2: The list HERE\n", "The empty list", 1), ("### AB-2: The list\n| Step | Page |\n|---|---|\n| 1 | HERE |\n\n", "The empty list", 1)]:
            with self.subTest(before=before, alt=alt):
                body = changed("## Tests\n", f"## Staging verification\n{before}HERE\n\n## Tests\n")
                self.assertEqual(code, test_whole_run.WholeRun().run_check(body, CODE, html=PICTURE.format(alt))[0])
                self.assertEqual(code, test_whole_run.WholeRun().run_check(body, CODE, html=PICTURE.format(alt).replace("<img ", '<img data-animated-image="" '))[0])

    def test_the_message_names_the_line_and_what_to_do(self):
        self.assertEqual(['## Tests says "failed" in the line "- the export failed twice": reword it, or put a quoted state in `code marks`'], judge_wording("## Tests\n- the export failed twice"))

    def test_a_section_the_check_does_not_read_can_say_anything(self):
        self.assertEqual([], judge_wording("## Summary\nA failed upload is tried again ⏳\n\n## Docs to reconcile\nWhat happens on a failure"))


if __name__ == "__main__":
    unittest.main()
