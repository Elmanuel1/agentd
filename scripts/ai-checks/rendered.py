"""Reads the description as GitHub shows it, so what counts as a table, a heading, code or a comment is GitHub's decision."""
import re
from html.parser import HTMLParser
from urllib.parse import quote

UNKNOWN = "\u2370"  # stands where GitHub shows something this reader does not know, so no exact form matches there
# A character that would read as a mark goes on as a stand-in, so only the reader can write a mark, and a backtick as a quote mark.
# What an author types in place of a stand-in is a character nobody knows.
STANDS_FOR = dict(zip("\ue010\ue011\ue012\ue013\ue014", "*_~[]"))
TYPED = str.maketrans({**{mark: stand_in for stand_in, mark in STANDS_FOR.items()}, **dict.fromkeys(STANDS_FOR, UNKNOWN), "`": "'"})
MARKS = {"strong": "**", "b": "**", "em": "_", "i": "_", "del": "~~", "s": "~~", "strike": "~~", "code": "`"}
ANY = {"class", "dir", "id", "role"}
LINK = {"href", "rel", "target", "data-hovercard-type", "data-hovercard-url", "data-error-text", "data-id", "data-permission-text", "data-url", "data-octo-click", "data-octo-dimensions"}
# The elements a description is made of, with the attributes GitHub gives each. Every other one leaves the sign above.
INLINE = {**{tag: set() for tag in (*MARKS, "br", "ins", "kbd", "samp", "span", "sub", "sup", "tt")}, "a": LINK, "g-emoji": {"alias"},
          "img": {"src", "alt", "style", "width", "height", "data-canonical-src", "data-animated-image"}}
BLOCKS = {**{tag: set() for tag in ("p", "ul", "li", "blockquote", "hr", "table", "thead", "tbody", "tr", "summary", "markdown-accessiblity-table", "markdown-accessibility-table", *(f"h{level}" for level in range(1, 7)))},
          "details": {"open"}, "ol": {"start"}, "td": {"align"}, "th": {"align"}, "pre": {"lang"}, "div": {"data-snippet-clipboard-copy-content"},
          "video": {"src", "data-canonical-src", "controls", "muted", "style"}}
KNOWN = {**INLINE, **BLOCKS}
KEYWORD = {"aria-label"}  # GitHub explains the word in "Fixes #12" there
DRAWINGS = {"octicon-device-camera-video", "octicon-info", "octicon-light-bulb", "octicon-report"}  # beside the name of a video, and on a note, a tip and an important note
ADDRESS = "%:/?#@!$&'*+,;=~"  # what an address keeps. A bracket, a space or a backtick would end the link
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
        self.quoted = False      # inside code marks
        self.broken = False      # right after a line break
        self.drawing = False     # inside a drawing, whose lines are no text
        self.alerts = []         # for each "div" that is open, whether it is one of GitHub's notes
        self.nested = 0          # the quotes, notes and list items that are open: a heading in one ends no section
        self.links = []
        self.tables = []         # the rows of each table that is open
        self.outside = []        # the text around each cell that is open
        self.starts = {"pre": self.start_code, "table": self.start_table, "tr": self.start_row, "td": self.start_cell, "th": self.start_cell,
                       "li": self.start_item, "blockquote": self.start_quote, "div": self.start_div, "a": self.start_link, "br": self.start_line, "img": self.start_picture, "video": self.start_picture,
                       **{f"h{level}": self.start_heading for level in range(1, 7)}}
        self.ends = {"pre": self.end_code, "table": self.end_table, "td": self.end_cell, "th": self.end_cell,
                     "li": self.end_nested, "blockquote": self.end_nested, "div": self.end_div, "a": self.end_link}

    def handle_starttag(self, tag, attributes):
        if self.drawing:
            return
        if tag in BLOCKS:
            self.end_block()
        attributes = dict(attributes)
        self.starts.get(tag, self.mark)(tag, attributes)
        self.drawing = tag == "svg"
        names = set((attributes.get("class") or "").split())
        drawn = self.drawing and DRAWINGS & names
        if not drawn and (tag not in KNOWN or set(attributes) - KNOWN[tag] - ANY - (KEYWORD if "issue-keyword" in names else set())):
            self.refuse()

    def handle_endtag(self, tag):
        self.drawing = self.drawing and tag != "svg"
        if not self.drawing:
            self.ends.get(tag, self.end_block if tag in BLOCKS else self.mark)(tag)

    def handle_data(self, data):
        # GitHub writes a line break and then a new line: one break, not the end of a paragraph.
        data = data.removeprefix("\n") if self.broken else data
        self.broken = False
        # A cell has no block of code.
        self.text.append(data if self.code and not self.outside else data.translate(TYPED))

    def refuse(self):
        # A block of code is left out of what is read, so the sign stands before it.
        (self.blocks if self.code and not self.outside else self.text).append(UNKNOWN)

    def mark(self, tag, _=None):
        # A heading is read by its words: "### **AB-2**: Sent" is about AB-2. Code keeps its marks, because it is a quote.
        if tag in MARKS and not self.code and (tag == "code" or not self.heading):
            self.text.append(MARKS[tag])
            self.quoted = self.quoted != (tag == "code")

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
        # A quote stays on one line, so its two marks stay a pair.
        self.text.append(" " if self.quoted else "\n")
        self.broken = True

    def start_picture(self, tag, attributes):
        # A paragraph can hold a picture, by the words that describe it. A heading, a cell and code cannot.
        if self.heading or self.outside or self.quoted or self.code:
            self.refuse()
            return
        words = re.sub(r"[^\w ,.:;-]", " ", attributes.get("alt") or tag)
        self.text.append(f"![{words}]")

    def start_heading(self, tag, _):
        self.heading = "" if self.outside else NESTED if self.nested else "#" * int(tag[1]) + " "

    def start_link(self, _, attributes):
        made = MADE_BY_GITHUB & set((attributes.get("class") or "").split())
        self.links.append((len(self.text), "" if made or self.heading else attributes.get("href") or ""))

    def end_link(self, _):
        start, address = self.links.pop()
        words = re.sub(r"\s*\n\s*", " ", "".join(self.text[start:]))  # a link stays on one line
        if address and words.strip() and shown(words) != address and not words.startswith("!["):
            self.text[start:] = [f"[{words}]({quote(address, safe=ADDRESS)})"]

    def end_nested(self, _):
        self.end_block()
        self.nested -= 1

    def end_block(self, _=None):
        if self.outside:
            self.text.append(" ")
            return
        words = "".join(self.text).strip()
        # Words that only look like a heading, a table or code are set in by one space.
        lines = [re.sub(r"^(?=[#|]|```)", " ", line.strip()) for line in words.splitlines()]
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


def shown(text):
    """The text as GitHub shows it, with the characters its author typed."""
    return text.translate(str.maketrans(STANDS_FOR))


def markdown(html):
    reader = Reader()
    reader.feed(html or "")
    reader.close()
    reader.end_block()
    return "\n\n".join(reader.blocks)
