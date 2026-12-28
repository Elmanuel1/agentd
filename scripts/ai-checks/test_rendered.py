import re
import unittest
from html import escape

from pr_body import table
from rendered import markdown, shown
from results import cases
from wording import judge_wording

HEAD = '<markdown-accessiblity-table><table role="table">\n<thead>\n<tr>\n<th>Test</th>\n<th>Result</th>\n</tr>\n</thead>\n<tbody>\n'
END = "</tbody>\n</table></markdown-accessiblity-table>"
READ = "| Test | Result |\n|---|---|\n"


def row(*cells):
    return "<tr>\n" + "".join(f"<td>{cell}</td>\n" for cell in cells) + "</tr>\n"


def inline(text):
    """The marks inside a line as the HTML GitHub makes of them."""
    parts = re.split(r"(`[^`]+`)", escape(text))
    parts = [part if part[:1] == "`" else typed(part) for part in parts]
    for mark, tag in (("\\*\\*", "strong"), ("\\*", "em"), ("~~", "del")):
        parts = [part if part[:1] == "`" else re.sub(rf"{mark}(.+?){mark}", rf"<{tag}>\1</{tag}>", part) for part in parts]
    return "".join(f"<code>{part.strip('`')}</code>" if part[:1] == "`" and len(part) > 1 else part for part in parts)


def typed(text):
    """A mark behind a backslash is a character of the text."""
    return re.sub(r"\\([*_~\[\]])", lambda mark: f"&#{ord(mark[1])};", text)


def as_github(body):
    """The simple descriptions of these tests as the HTML GitHub makes of them."""
    shown = ""
    for block in re.split(r"\n\n+", body.strip()):
        lines = block.split("\n")
        if lines[0] == "```":
            shown += f"<pre><code>{escape(chr(10).join(lines[1:-1]))}</code></pre>"
            continue
        while lines and lines[0].startswith("#"):
            level = len(lines[0]) - len(lines[0].lstrip("#"))
            shown += f"<h{level}>{inline(lines.pop(0).lstrip('# '))}</h{level}>"
        table_found = lines and lines[0].startswith("|")
        if table_found:
            head, _, *found = [[inline(cell.strip()) for cell in line.strip("|").split("|")] for line in lines]
            shown += "<table><thead><tr>" + "".join(f"<th>{cell}</th>" for cell in head) + "</tr></thead><tbody>" + "".join(row(*cells) for cells in found) + "</tbody></table>"
        if lines and not table_found:
            shown += f"<p>{inline(chr(10).join(lines))}</p>"
    return shown


class Rendered(unittest.TestCase):
    """The HTML here is what GitHub answers for the Markdown in each comment."""

    def outcomes(self, html, before="<h2>Tests</h2>", report="Tests"):
        return [(case.name, case.outcome) for case in cases(markdown(before + html), report)]

    def test_each_row_github_shows_is_read(self):
        for source, cells in [
            ("#2 | FAIL", ('<a class="issue-link js-issue-link" href="https://github.com/a/b/pull/2">#2</a>', "FAIL")),
            ("```c``` | FAIL", ('<code class="notranslate">c</code>', "FAIL")),
            ("<b>x</b> | FAIL", ("<b>x</b>", "FAIL")),
            ("b | <p>FAIL</p>", ("b", '<p dir="auto">FAIL</p>')),
        ]:
            with self.subTest(source=source):
                self.assertEqual(["passed", "failed"], [outcome for _, outcome in self.outcomes(HEAD + row("a", "PASS") + row(*cells) + END)])

    def test_text_beside_a_table_is_not_a_row(self):
        # "| a | PASS |\n- a note" and the table inside <details>
        for html in (HEAD + row("a", "PASS") + END + '\n<ul dir="auto">\n<li>a note</li>\n</ul>', "<details><summary>Details</summary>\n" + HEAD + row("a", "PASS") + END + "\n</details>"):
            with self.subTest(html=html):
                self.assertEqual([("a", "passed")], self.outcomes(html))

    def test_code_is_a_sample_whatever_it_holds(self):
        # A sample in a ```markdown block that holds a fence of its own, set in by four spaces
        sample = '<div class="highlight highlight-text-md" dir="auto"><pre class="notranslate"><span class="pl-s">1</span>. x\n    ```\n    ## no\n    ```\n| a | PASS |</pre></div>\n'
        self.assertEqual("````\n1. x\n    ```\n    ## no\n    ```\n| a | PASS |\n````", markdown(sample))
        self.assertEqual([("b", "failed")], self.outcomes(sample + HEAD + row("b", "FAIL") + END))

    def test_what_github_hides_or_shows_as_code_proves_nothing(self):
        # An opening ``` and an opening <!-- that nothing closes
        for html in ('<pre class="notranslate"><code class="notranslate">| Test | Result |\n|---|---|\n| a | PASS |\n</code></pre>', '<p dir="auto">text</p>'):
            with self.subTest(html=html):
                self.assertEqual([], self.outcomes(html))

    def test_words_that_look_like_a_heading_or_a_table_are_words(self):
        # "\# no\n\| a | PASS |"
        self.assertEqual(" # no\n | a | PASS |", markdown('<p dir="auto"># no<br>\n| a | PASS |</p>'))

    def test_a_cell_keeps_its_code_marks_and_links(self):
        html = HEAD + row('<code class="notranslate">a|b</code> <strong>c</strong> <br> d', '<a href="https://a.b" rel="nofollow">AB-2</a> <a href="https://a.b/c" rel="nofollow">https://a.b/c</a> <a class="commit-link" href="https://a.b/d"><tt>3799972</tt></a>') + END
        self.assertEqual([["`a|b` **c** d", "[AB-2](https://a.b) https://a.b/c 3799972"]], table(markdown(html), ["Test", "Result"]))

    def test_a_heading_is_read_by_its_words(self):
        html = '<h3 dir="auto"><strong>AB-2</strong>: <code class="notranslate">FAIL</code> <a href="https://a.b" rel="nofollow">x</a></h3>'
        self.assertEqual("### AB-2: `FAIL` x", markdown(html))

    def test_a_heading_in_a_quote_or_a_list_ends_no_section(self):
        for html in ('<blockquote>\n<h2 dir="auto">Note</h2>\n</blockquote>\n', '<div class="markdown-alert markdown-alert-note" dir="auto"><p class="markdown-alert-title">Note</p><div><h2 dir="auto">Note</h2></div>\n</div>\n', '<ol dir="auto">\n<li>\n<h2 dir="auto">Note</h2>\n</li>\n</ol>\n'):
            with self.subTest(html=html):
                self.assertEqual([("b", "failed")], self.outcomes(html + HEAD + row("b", "FAIL") + END))
        self.assertEqual("x\n\n## Next", markdown("<blockquote><p>x</p></blockquote><h2>Next</h2>"))

    def test_a_heading_that_says_fail_counts_wherever_it_is(self):
        for html in ("<blockquote><h3>Unit tests: FAIL</h3></blockquote>", "<h3>Unit tests: <samp>FAIL</samp></h3>", "<h3>Unit tests: <kbd></kbd>FAIL</h3>", '<div class="markdown-alert"><h3>Unit tests: FAIL</h3></div>'):
            with self.subTest(html=html):
                self.assertIn('says "FAIL"', "".join(judge_wording(markdown("<h2>Tests</h2>" + html))))

    def test_the_first_row_of_a_table_without_a_header_is_read(self):
        for first in ("<tr><th>a</th><td>FAIL</td></tr>", "<tr></tr><tr><td>a</td><td>FAIL</td></tr>"):
            with self.subTest(first=first):
                self.assertEqual([("a", "unclear")], self.outcomes(f"<table><tbody>{first}</tbody></table>"))
        for more in ("", "<td>x</td>"):
            with self.subTest(more=more):
                self.assertEqual([("a", "unclear"), ("b", "unclear")], self.outcomes(f"<table><tbody><tr><td>a</td><td>FAIL</td>{more}</tr>{row('b', 'FAIL')}</tbody></table>"))

    def test_a_table_inside_a_cell_is_read_on_its_own(self):
        inner = "<table><tr><th>Test</th><th>Result</th></tr>" + row("a", "FAIL") + "</table>"
        self.assertEqual([("a", "failed"), ("", "unclear")], self.outcomes(f"<table><tbody><tr><td>{inner}</td><td>beside it</td></tr></tbody></table>"))

    def test_a_backtick_that_is_no_code_hides_nothing(self):
        # "a ``c`d`` \\` FAIL \\`"
        read = markdown("<h2>Tests</h2><p>a <code>c`d</code> ` FAIL `</p>")
        self.assertIn("a `c'd` ' FAIL '", read)
        self.assertEqual(1, len(judge_wording(read)))

    def test_a_block_of_code_in_a_cell_has_no_marks_to_hide_behind(self):
        self.assertIn("| ' FAIL ' |", markdown(HEAD + row("<pre>` FAIL `</pre>") + END))

    def test_code_stays_on_one_line_and_a_picture_is_its_words(self):
        self.assertEqual("`a b`", markdown("<p><code>a<br>b</code></p>"))
        self.assertEqual("![The  list ]", markdown('<p><a href="https://a.b/c.png"><img src="https://a.b/c.png" alt="The [list]"></a></p>'))

    def test_a_wrapped_paragraph_stays_one_paragraph(self):
        self.assertEqual("First line\n**very\nbold** `a b`", markdown("<p>First line<br>\n<strong>very<br>\nbold</strong> <code>a<br>\nb</code></p>"))

    def test_a_link_stays_on_one_line(self):
        self.assertEqual("See [the run of the test](https://a.b/fail-1).", markdown('<p>See <a href="https://a.b/fail-1" rel="nofollow">the run of the<br>\ntest</a>.</p>'))

    def test_what_an_author_types_is_never_a_mark(self):
        read = markdown('<p>*a* _b_ ~~c~~ [d](e) <strong>f</strong> <a href="https://a.b/(g) `">h</a></p>')
        self.assertEqual("*a* _b_ ~~c~~ [d](e) **f** [h](https://a.b/%28g%29%20%60)", shown(read))
        self.assertEqual("https://a.b/c_d", shown(markdown('<p><a href="https://a.b/c_d">https://a.b/c_d</a></p>')))
        self.assertEqual(["**", "**", "[", "]"], re.findall(r"\*\*|[*_~\[\]]", read))

    def test_a_struck_out_pass_is_not_one(self):
        for tag in ("del", "s", "strike"):
            with self.subTest(tag=tag):
                self.assertEqual([("a", "unclear")], self.outcomes(HEAD + row("a", f"<{tag}>PASS</{tag}>") + END))

    def test_no_description_is_empty(self):
        self.assertEqual(["", ""], [markdown(None), markdown("")])


if __name__ == "__main__":
    unittest.main()
