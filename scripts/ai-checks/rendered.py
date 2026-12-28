"""Reads the description as GitHub shows it, so what counts as a table, a heading, code or a comment is GitHub's decision."""
import re
from html.parser import HTMLParser

MARKS = {"strong": "**", "b": "**", "em": "_", "i": "_", "del": "~~", "s": "~~", "strike": "~~", "code": "`"}
INLINE = {*MARKS, "a", "abbr", "bdo", "big", "br", "cite", "dfn", "font", "g-emoji", "img", "input", "ins", "kbd", "label", "mark", "math-renderer", "picture", "q", "rp", "rt", "ruby",
          "samp", "small", "source", "span", "sub", "sup", "time", "tt", "u", "var", "wbr"}
NESTED = "####### "  # a heading in a quote, a note or a list: it is read for a failure, and ends no section
# Links GitHub makes of a commit, a pull request or a person. Their text is what the author wrote.
MADE_BY_GITHUB = {"commit-link", "issue-link", "user-mention", "team-mention"}


class Reader(HTMLParser):
    """Collects the description as plain Markdown: one block after another, each table with its outer bars and each piece of code in a fence."""

    def __init__(self):
        super().__init__()
        self.blocks, self.text = [], []
        self.heading = ""
        self.code = False
        self.alerts = []         # for each "div" that is open, whether it is one of GitHub's notes
        self.nested = 0          # the quotes, notes and list items that are open: a heading in one ends no section
        self.links = []
        self.tables = []         # the rows of each table that is open
        self.outside = []        # the text around each cell that is open
        self.starts = {"pre": self.start_code, "table": self.start_table, "tr": self.start_row, "td": self.start_cell, "th": self.start_cell,
                       "li": self.start_item, "blockquote": self.start_quote, "div": self.start_div, "a": self.start_link, "br": self.start_line,
                       **{f"h{level}": self.start_heading for level in range(1, 7)}}
        self.ends = {"pre": self.end_code, "table": self.end_table, "td": self.end_cell, "th": self.end_cell,
                     "li": self.end_nested, "blockquote": self.end_nested, "div": self.end_div, "a": self.end_link}

    def handle_starttag(self, tag, attributes):
        if tag not in INLINE:
            self.end_block()
        self.starts.get(tag, self.mark)(tag, dict(attributes))

    def handle_endtag(self, tag):
        self.ends.get(tag, self.mark if tag in INLINE else self.end_block)(tag)

    def handle_data(self, data):
        # In plain Markdown a backtick only marks code, so one that is a character of the text turns into a quote mark.
        self.text.append(data if self.code else data.replace("`", "'"))

    def mark(self, tag, _=None):
        # A heading is read by its words: "### **AB-2**: Sent" is about AB-2. Code keeps its marks, because it is a quote.
        if tag in MARKS and not self.code and (tag == "code" or not self.heading):
            self.text.append(MARKS[tag])

    def start_code(self, *_):
        self.code = True

    def start_table(self, *_):
        self.tables.append([])

    def start_row(self, *_):
        self.tables[-1].append([])

    def start_cell(self, tag, _):
        # A first row with a cell of data is no header, so the table gets an empty one.
        if tag == "td" and not any(self.tables[-1][:-1]):
            self.tables[-1].insert(0, [""])
        self.outside.append(self.text)
        self.text = []

    def start_quote(self, *_):
        self.nested += 1

    def start_div(self, _, attributes):
        self.alerts.append("markdown-alert" in (attributes.get("class") or "").split())
        self.nested += self.alerts[-1]

    def end_div(self, _):
        self.end_block()
        self.nested -= self.alerts.pop()

    def start_item(self, *_):
        self.nested += 1
        self.text.append("- ")

    def start_line(self, *_):
        self.text.append("\n")

    def start_heading(self, tag, _):
        self.heading = "" if self.outside else NESTED if self.nested else "#" * int(tag[1]) + " "

    def start_link(self, _, attributes):
        made = MADE_BY_GITHUB & set((attributes.get("class") or "").split())
        self.links.append((len(self.text), "" if made or self.heading else attributes.get("href") or ""))

    def end_link(self, _):
        start, address = self.links.pop()
        words = "".join(self.text[start:])
        if address and words.strip() and words != address:
            self.text[start:] = [f"[{words}]({address})"]

    def end_nested(self, _):
        self.end_block()
        self.nested -= 1

    def end_block(self, _=None):
        if self.outside:
            self.text.append(" ")
            return
        words = "".join(self.text).strip()
        # Words that only look like a heading, a table or code are set in by one space.
        lines = [re.sub(r"^(?=[#|])", " ", line.strip()) for line in words.splitlines()]
        block = self.heading + " ".join(words.split()) if self.heading else "\n".join(lines)
        self.blocks += [block] if words not in ("", "-") else []
        self.text, self.heading = [], ""

    def end_code(self, _):
        self.code = False
        if self.outside:
            return
        code = "".join(self.text).strip("\n")
        fence = "`" * max(3, *(len(run) + 1 for run in re.findall("`+", code)), 3)
        self.blocks.append(f"{fence}\n{code}\n{fence}")
        self.text = []

    def end_cell(self, _):
        cell = " ".join("".join(self.text).split()).replace("|", "\\|")
        self.text = self.outside.pop()
        self.tables[-1][-1].append(cell)

    def end_table(self, _):
        rows = [row for row in self.tables.pop() if row]
        rows[:1] = [row + [""] * (max(map(len, rows)) - len(row)) for row in rows[:1]]
        lines = [f"| {' | '.join(row)} |" for row in rows]
        # One inside a cell, where a table only lays out the page, is read as a table of its own.
        self.blocks += ["\n".join([lines[0], "|" + "---|" * len(rows[0]), *lines[1:]])] if rows else []


def markdown(html):
    reader = Reader()
    reader.feed(html or "")
    reader.close()
    reader.end_block()
    return "\n\n".join(reader.blocks)
