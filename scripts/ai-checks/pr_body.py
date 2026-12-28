"""Reads the parts of a pull request description, in the plain Markdown that rendered.py makes of it."""
import itertools
import re

from rendered import shown

SKILL_COLUMNS = ["Skill", "Why it applies", "Result"]
ROUND_COLUMNS = ["Round", "Commit", "Verdict", "New findings", "Still open"]
WHY_COLUMNS = ["Skill", "Verdict", "Why"]
ENTRY_COLUMNS = ["Entry", "Verdict", "Why"]
ISSUE_COLUMNS = ["ID", "Round", "Finding", "Status", "Fixed in", "Verified"]
CHECK_COLUMNS = ["Check", "Result", "Detail"]
ID = r"[A-Z][A-Z\d]*(?:-[A-Z\d]+)*-\d+[a-z]?"
MARKS = r"[\s\[\]*_`()]*"
# One ID and nothing else, so no way to write a list or a range is read as one. "AB-2-4" is a range: a middle part has a letter or is a year.
ONE_ID = re.compile(rf"{MARKS}([A-Z][A-Z\d]*(?:-(?:20\d\d|\d*[A-Z][A-Z\d]*))*-\d+[a-z]?){MARKS}")
FENCE = re.compile(r"^(`{3,})[^`\n]*\n(.*?)^\1$", re.M | re.S)
USER_OK = re.compile(r"\(user OK [0-9]{4}-[0-9]{2}-[0-9]{2}\)")
PICTURE = re.compile(r"!\[([^\]\n]*)\]")  # what rendered.py writes for a picture or a video
EMPTY = re.compile(r"(n/?a|not (applicable|needed|relevant|required)|none|no|yes|done|<[^>]*>|-|(?:todo|tbd)\b.*|pending(?: review|\s*[:;,.(–].*|\s+-.*)?)?\W*", re.I)



def is_empty(text):
    """Whether a text says nothing, such as "TBD" or "none". Marks and links around the words do not make it say more."""
    return bool(EMPTY.fullmatch(re.sub(r"(?<=\])\([^()\n]*\)|[*_~`\[\]]", "", shown(text)).strip()))


def masked(text):
    """The text at its length, with no "#" in its code, where one is a comment and not a heading."""
    return FENCE.sub(lambda code: code[0].replace("#", " "), text)


def whole(name):
    """A pattern for a name that is no part of a longer word. A number can touch it: "Tests2"."""
    return rf"(?<![A-Za-z]){re.escape(name)}(?![A-Za-z])"


def sections(body, name):
    """The heading and the text of each section whose heading holds this name, whatever stands around it."""
    found = re.finditer(rf"^##? ([^\n]*?{whole(name)}[^\n]*)(.*?)(?=^##? |\Z)", masked(body), re.M | re.S | re.I)
    return [(body[one.start(1):one.end(1)], body[one.start(2):one.end(2)]) for one in found]


def section(body, name):
    return "\n".join(text for _, text in sections(body, name))


def prose(text):
    """The text without its code, where a table is a sample and not a report."""
    return FENCE.sub("", text)


def columns(cells):
    """The names of a table's columns, each with a capital letter first. One without a name is "Column 2"."""
    return [name[:1].upper() + name[1:] or f"Column {place}" for place, name in enumerate((re.sub("[*_]", "", cell).strip() for cell in cells), 1)]


def grids(text):
    """The header and the rows of each table. A short row is filled up."""
    for is_table, lines in itertools.groupby(prose(text).splitlines(), lambda line: line.startswith("|")):
        if is_table:
            first, *rows = [split(line) for line in lines]
            header = columns(first)
            yield header, [row + [""] * (len(header) - len(row)) for row in rows[1:]]  # below the header comes the line of dashes


def table(text, header):
    """The rows of every table with these columns."""
    return [row for found, rows in grids(text) if found == header for row in rows]


def tables(text):
    """Each table, as a list of its rows by column name."""
    return [[record_of(header, row) for row in rows] for header, rows in grids(text)]


def record_of(header, row):
    """One row by column name. Two columns with one name are one cell, "FAIL; PASS", which no rule reads as a pass."""
    record = {}
    for column, text in zip(header, row):
        record[column] = f"{record[column]}; {text}" if column in record else text
    return record


def requirement(record):
    """The ID of the one requirement a row is about, or "" when the cell says more than that before a colon."""
    column = next((name for name in record if re.search(r"\bID\b", name)), None)
    cell = shown(re.sub(r"\]\([^)]*\)", "]", record[column] if column else next(iter(record.values()), "")))
    if column:  # it can put the plan's name first: "note-rules AB-2"
        cell = re.sub(rf"^{MARKS}[a-z][\w-]*:?\s", "", cell)
    found = ONE_ID.fullmatch(cell.split(":")[0])
    return found[1] if found else ""


def split(line):
    cells = re.split(r"(?<!\\)\|", line.strip().removeprefix("|").removesuffix("|"))
    # A cell that is one link, or all bold or code, reads as its words: `review` is review. Inside a sentence they keep their marks.
    words = [re.sub(r"^(\*\*)?\[([^\]]*)\]\([^)]*\)(\*\*)?$", r"\2", cell.strip()) for cell in cells]
    words = [re.sub(r"^\*\*(`[^`]*`|[^*_`]*)\*\*$", r"\1", cell) for cell in words]
    return [re.sub(r"^`([^`]*)`$", r"\1", cell).replace("\\|", "|") for cell in words]
