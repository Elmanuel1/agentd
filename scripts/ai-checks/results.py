"""How each requirement, journey, test and stage case in a pull request description ended, as its author says."""
import re
from dataclasses import dataclass

from pr_body import ID, is_empty, prose, sections, tables

REPORTS = ("Requirements", "Journeys", "Tests", "Staging verification")
RESULTS = ("Verdict", "Result", "Status")
TITLES = ("Requirement", "Journey", "Test case", "Case", "Scenario", "Flow", "What it proves")
# The whole cell is one of these forms, or it is no pass and no excuse. What came back has a column of its own.
PASSED = re.compile(r"PASS(?: \(spec follows: ([^()]+)\))?")
REASON = "Proved by"  # the one column where the pr-body skill puts a requirement's reason
NOT_APPLICABLE = ("not applicable",)
OUT_OF_SCOPE = (*NOT_APPLICABLE, "not in scope")  # only these excuse a requirement or a journey
NOT_RUN = (*OUT_OF_SCOPE, "not tested")
# What follows the name in a proof's heading: "### AB-2: Sent", "### AB-2", "### AB-2 (sent)".
NAME_END = re.compile(r":|$|[ \t]+[-–(\[]|[(\[]")


@dataclass(frozen=True)
class Case:
    """One requirement, journey, test or stage case, and how the author says it ended."""
    name: str
    said: str
    outcome: str             # passed, idle (not run, not in scope), failed, or unclear for any form the check does not know
    record: dict


def excuse(said, beside="", forms=NOT_RUN):
    """The reason a result gives for not being a pass, in its own cell or beside it, or an empty string."""
    found = re.fullmatch(rf"(?:{'|'.join(forms)})(?:[:,] (.+))?", said, re.I)
    why = (found[1] or beside) if found else ""
    return "" if is_empty(why) else why.strip()


def outcome(said, beside="", forms=NOT_RUN):
    passed = PASSED.fullmatch(said)
    if passed and not (passed[1] and is_empty(passed[1])):
        return "passed"
    return "idle" if excuse(said, beside, forms) else "failed" if said == "FAIL" else "unclear"


def as_case(record, report):
    forms = OUT_OF_SCOPE if report in ("Requirements", "Journeys") else NOT_RUN
    found = [(said, outcome(said, record.get(REASON, ""), forms)) for name, said in record.items() if name.capitalize() in RESULTS]
    # Each result of a row counts, so the worst one decides. A row without any is unclear.
    said, ended = min(found, key=lambda one: ["failed", "unclear", "idle", "passed"].index(one[1]), default=("", "unclear"))
    return Case(record.get("ID") or next(iter(record.values())), said, ended, record)


def cases(body, report):
    """The cases in one of the REPORTS: each row of each table. In a proof of the stage report, a table with no result is what came back."""
    staged = report == "Staging verification"
    found, known = [], known_names(body) if staged else []
    for _, text in sections(body, report):
        for part in re.split(r"^(?=### )", prose(text), flags=re.M):
            proof = staged and read_heading(part.partition("\n")[0].removeprefix("### "), known)[0]
            found += [rows for rows in tables(part) if rows and (not proof or set(RESULTS) & {name.capitalize() for name in rows[0]})]
    return [as_case(record, report) for rows in found for record in rows]


def names(body):
    return [case.name for report in ("Requirements", "Journeys") for case in cases(body, report)]


def plain(name):
    """A name as a heading writes it, with no marks and no link. Code keeps what looks like a mark: `_draft`."""
    return re.sub(r"`([^`]*)`|[*`\[]|~~|(?<!\w)_|_(?!\w)|\](?:\([^)]*\))?", lambda mark: mark[1] or "", name)


def known_names(body):
    """What the tables of requirements and journeys call each case, as a proof's heading can write it."""
    return {text for name in names(body) for text in (name, plain(name))} - {""}


def names_at(line, place, known):
    """Each name that can start at one place of a heading: a known one, or an ID."""
    one = re.compile(ID).match(line, place)
    return [name for name in known if line.startswith(name, place)] + ([one[0]] if one else [])


def read_heading(line, known):
    """The names that open a proof's heading, "AB-2, AB-3", and the words after them. No names when it names no requirement and no journey.
    A name can hold a comma, so a list can be read in many ways. Each place is read once, and the reading that goes furthest counts."""
    line = line.replace("`", "")
    before, last, furthest = {0: None}, None, 0
    for place in range(len(line)):
        for name in names_at(line, place, known) if place in before else []:
            end = place + len(name)
            if end > furthest and NAME_END.match(line, end):
                last, furthest = (place, name), end
            if line.startswith(", ", end):
                before.setdefault(end + len(", "), (place, name))
    found = []
    while last:
        found.insert(0, last[1])
        last = before[last[0]]
    return found, line[furthest:]
