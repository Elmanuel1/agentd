"""Finds what the check cannot take for a pass: a heading or a table it does not know, the word fail, and an icon that is not a tick."""
import re
import unicodedata

from pr_body import CHECK_COLUMNS, ENTRY_COLUMNS, ISSUE_COLUMNS, ROUND_COLUMNS, SKILL_COLUMNS, WHY_COLUMNS, columns, grids, prose, sections, split
from results import REPORTS

# The only tables these sections can hold. In the others, a table of cases needs a result (results.py).
TABLES = {"Skills": [SKILL_COLUMNS], "Reviews": [ROUND_COLUMNS, WHY_COLUMNS, ENTRY_COLUMNS, ISSUE_COLUMNS, CHECK_COLUMNS]}
READ = ("Skills", *REPORTS, "Reviews")
FAIL = re.compile(r"(?<![a-z])fail(?:s|ed|ing|ures?)?(?![a-z])|REQUEST_CHANGES", re.I)
CODE = re.compile(r"`[^`\n]*`")
HARMLESS = "✅✔✓🟢°©®™"
SHOWN = 160  # how much of a line a message repeats


def trouble(text, words=True):
    """The icon or the form of "fail" that keeps a text from being a pass, or an empty string. A mark, a hidden character or a wide letter does not hide it."""
    icon = next((mark for mark in text if unicodedata.category(mark) == "So" and mark not in HARMLESS), "")
    seen = "".join(mark for mark in unicodedata.normalize("NFKC", text) if unicodedata.category(mark) != "Cf")
    said = words and (FAIL.search(seen) or FAIL.search(re.sub(r"[*_~]", "", seen)))
    return icon or (said[0] if said else "")


def cells(name, text):
    """Each line of a section with the pieces to read in it, and whether their words count. What stands in code marks is a quote."""
    header = []
    for line in prose(text).splitlines():
        plain = CODE.sub("``", line)
        header = (header or columns(split(line))) if line.startswith("|") else []
        if not header:
            yield line, plain, True
        # The last round decides, and reviews.py reads every cell of that table. A finding describes a failure, and a reviewer can say what fails without the fix.
        elif not (name == "Reviews" and header == ROUND_COLUMNS):
            for column, cell in zip(header, split(plain)):
                if not (name == "Reviews" and column == "Finding"):
                    yield line, cell, not (name == "Reviews" and column == "Why")


def judge_wording(body):
    """What is wrong with each section the check reads."""
    found = []
    for name in READ:
        for heading, text in sections(body, name):
            if heading != name:
                found.append(f'the heading "{heading}" must be "{name}" and nothing more')
            found += [f'## {name} has a table with the columns {", ".join(header)}. Its tables have the columns {" or ".join(", ".join(known) for known in TABLES[name])}'
                      for header, _ in grids(text) if name in TABLES and header not in TABLES[name]]
            found += [f'## {name} says "{said}" in the line "{line.strip()[:SHOWN]}": reword it, or put a quoted state in `code marks`'
                      for line, said in dict.fromkeys((line, trouble(cell, words)) for line, cell, words in cells(name, text)) if said]
    return found
