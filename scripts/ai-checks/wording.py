"""Finds what the check cannot take for a pass: a heading, a table or a character it does not know, and the word fail."""
import re

from pr_body import CHECK_COLUMNS, ENTRY_COLUMNS, ISSUE_COLUMNS, PICTURE, ROUND_COLUMNS, SKILL_COLUMNS, WHY_COLUMNS, columns, grids, masked, prose, sections, split, whole
from rendered import UNKNOWN, shown
from results import REPORTS

# The only tables these sections can hold. In the others, a table of cases needs a result (results.py).
TABLES = {"Skills": [SKILL_COLUMNS], "Reviews": [ROUND_COLUMNS, WHY_COLUMNS, ENTRY_COLUMNS, ISSUE_COLUMNS, CHECK_COLUMNS]}
READ = ("Skills", *REPORTS, "Reviews")
FAIL = re.compile(r"(?<![a-z])fail(?:s|ed|ing|ures?)?(?![a-z])|REQUEST_CHANGES", re.I)
CODE = re.compile(rf"([A-Za-z]?)`([^`\n{UNKNOWN}]*)`(?=([A-Za-z]?))")
SIGNS = "\u2018\u2019\u201c\u201d\u2013\u2014\u2026\u00b7\u2022\u2192\u2264\u2265\u2260\u20ac\u00a0\u00b0\u00a9\u00ae\u2122\u00a7\u2705\u2714\u2713\U0001f7e2"  # quotes, dashes, signs, a tick and a green circle
LINK = re.compile(r"\[([^\[\]\n]*)\]\([^()\n]*\)")
EMOJI_FORM = re.compile("(?<=[\u2705\u2714\u2713\U0001f7e2\u00a9\u00ae\u2122])\ufe0f")  # the character after a sign that asks for its colored form
SHOWN = 160  # how much of a line a message repeats


def is_known(mark):
    """A character a sentence is made of: ASCII but the mark of code, a letter of Latin-1, or one of the signs above."""
    return mark != "`" and (mark.isascii() and mark.isprintable() or mark.isalpha() and mark < "\u0100" or mark in SIGNS)


def trouble(text, words=True):
    """The character the check does not know, or the form of "fail", that keeps a text from being a pass, or an empty string. A mark or a link inside a word does not hide it, and nobody reads the address of a link."""
    text, unlinked = (EMOJI_FORM.sub("", shown(form)) for form in (text, LINK.sub(r"\1", text)))
    said = words and (FAIL.search(unlinked) or FAIL.search(re.sub(r"[*_~]", "", unlinked)))
    return next((mark for mark in text if not is_known(mark)), "") or (said[0] if said else "")


def unquoted(line):
    """The line without what it quotes in code marks. Marks that touch a letter stand around a part of a word, and quote nothing."""
    return CODE.sub(lambda code: code[1] + (code[2] if code[1] or code[3] else ""), line)


def explain(said):
    return "holds something the check does not know, such as a picture, a checkbox, a footnote or a merged cell," if said == UNKNOWN else f'says "{said}"'


def cells(name, text):
    """Each line of a section with the pieces to read in it, and whether their words count. What stands in code marks is a quote."""
    header, proof = [], False
    for line in prose(text).splitlines():
        proof = proof or name == "Staging verification" and line.startswith("### ")
        # A picture belongs to the proof of a requirement, where the reviewer opens it. Its description is read in any place.
        plain = PICTURE.sub(r"\1" if proof else rf"{UNKNOWN}\1", unquoted(line))
        header = (header or columns(split(line))) if line.startswith("|") else []
        if not header:
            yield line, plain, True
            continue
        # The last round decides, and reviews.py reads every cell of that table. A finding describes a failure, and a reviewer can say what fails without the fix.
        if name == "Reviews" and header == ROUND_COLUMNS:
            continue
        yield from ((line, cell, not (name == "Reviews" and column == "Why")) for column, cell in zip(header, split(plain)) if not (name == "Reviews" and column == "Finding"))


def judge_wording(body):
    """What is wrong with each section the check reads."""
    found = []
    headings = re.findall(r"^(##?) (.*)", masked(body), re.M)
    for name in READ:
        # A larger heading ends at its first "##", and a character inside a name, which GitHub may not even show, would hide the section.
        found += [f'the heading "{shown(heading)}" must be "## {name}" and nothing more' for level, heading in headings
                  if (level == "#" or not re.search(whole(name), heading, re.I)) and re.search(whole(name), re.sub(r"[^\x20-\x7e]", "", heading), re.I)]
        for heading, text in sections(body, name):
            if heading != name:
                found.append(f'the heading "{heading}" must be "## {name}" and nothing more')
            found += [f'## {name} has a table with the columns {", ".join(header)}. Its tables have the columns {" or ".join(", ".join(known) for known in TABLES[name])}'
                      for header, _ in grids(text) if name in TABLES and header not in TABLES[name]]
            found += [f'## {name} has a table with a column that has no name: name it' for header, _ in grids(text) if name not in TABLES and any(re.fullmatch(r"Column \d+", column) for column in header)]
            found += [f'## {name} {explain(said)} in the line "{line.strip()[:SHOWN]}": reword it, or put a quoted state in `code marks`'
                      for line, said in dict.fromkeys((line, trouble(cell, words)) for line, cell, words in cells(name, text)) if said]
    return found
