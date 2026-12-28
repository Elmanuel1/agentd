"""One kind of change per pull request, the requirements it meets, the documents of a plan, the commit the reviewer saw last, and their result for each check."""
import re
from dataclasses import dataclass
from pathlib import Path

from pr_body import CHECK_COLUMNS, ENTRY_COLUMNS, ID, ROUND_COLUMNS, USER_OK, WHY_COLUMNS, is_empty, requirement, section, table
from results import NOT_APPLICABLE, cases, excuse
from reviews import judge_count, judge_outcomes, open_issues, open_rounds
from rules import paths
from wording import judge_wording

ROOT = Path(__file__).parent.parent.parent
NO_NAME = "a row with no name"
REQUIREMENT = re.compile(rf"^[|*-][^\w\n]*{ID}\b(?:.|\n[ \t]+(?=\S))*?\b(?i:shall)\b", re.M)  # a row of a table, or an item of a list
ONE_KIND = "One kind of change"
LATEST = "Latest commit"
FILES = "Files read"
REQUIREMENTS = "Requirements met"
OUTCOMES = "Entries passed"
WORDING = "Prescribed format"


@dataclass(frozen=True)
class Check:
    name: str
    verdict: str             # OK, MISSING, or SKIPPED when it does not apply to the change
    detail: str


def not_needed(result, detail):
    """Why a check does not apply, or an empty string. The reason can follow in the same cell: "not applicable, no code"."""
    return excuse(result, detail, NOT_APPLICABLE)


def worst(answers):
    """Of two rows for one check, the one that counts: one that is no pass, then one that does not apply, then a pass."""
    return max(answers, key=lambda answer: 0 if answer[0] == "PASS" else 1 if not_needed(*answer) else 2)


def judge_kinds(found, answers):
    result, detail = worst(answers) if answers else ("PASS", "")
    why = not_needed(result, detail)
    if result != "PASS" and not why:
        return Check(ONE_KIND, "MISSING", f"the result is {result or 'empty'}, and it must be PASS")
    if len(found) > 1 and USER_OK.search(why) and not is_empty(USER_OK.sub("", why)):
        return Check(ONE_KIND, "SKIPPED", why)
    if len(found) > 1:
        return Check(ONE_KIND, "MISSING", f"this pull request holds {' and '.join(found)}: open one for each")
    return Check(ONE_KIND, "OK", f"only {found[0]}" if found else "no spec and no feature")


def judge_plans(config, names, root):
    """Each plan the change touches holds its requirements, in sentences that say "shall", and the decision behind it."""
    plans = sorted({found[0] for name in names if (found := re.match(config["plans"], name)) and (root / found[0]).is_dir()})
    if not plans:
        return []
    gaps = [f"{plan}requirements.md needs at least one numbered requirement that says what the system shall do" for plan in plans
            if not (root / plan / "requirements.md").is_file() or not REQUIREMENT.search((root / plan / "requirements.md").read_text())]
    gaps += [f"{plan}adr/ needs the decision record" for plan in plans if not any((root / plan / "adr").glob("*.md"))]
    return [Check("Requirements and ADR", "MISSING" if gaps else "OK", "; ".join(gaps) or "the plan has both")]


def judge_check(name, answers, must_pass):
    if not answers:
        return Check(name, "MISSING", f"no result: add its row to the table {', '.join(CHECK_COLUMNS)} under ## Reviews")
    result, detail = worst(answers)
    if result == "PASS":
        return Check(name, "OK", detail)
    why = not_needed(result, detail)
    if why and not must_pass:
        return Check(name, "SKIPPED", why)
    return Check(name, "MISSING", f"says {result}, but this kind of change needs it to pass" if why else f"the result is {result or 'empty'}, and it must be PASS, or not applicable with the reason")


def judge_latest(body, head):
    """A push after the last round has not been reviewed. With no rounds to read, the review skill already says so."""
    rounds = table(section(body, "Reviews"), ROUND_COLUMNS)
    if not rounds:
        return []
    number, commit = rounds[-1][:2]
    # Git shortens a commit to 7 characters or more.
    if re.fullmatch(r"[0-9a-f]{7,40}", commit) and head.startswith(commit):
        return [Check(LATEST, "OK", f"round {number} reviewed the latest commit, {commit}")]
    return [Check(LATEST, "MISSING", f"the last round must review the latest commit, {head[:7]}, but round {number} says {commit or 'nothing'}: run one more")]


def kinds(config, files):
    """The kinds of change, and the files that decide them. Tests belong to any kind."""
    names = [path for file in files for path in paths(file) if not re.search(config["tests"], path)]
    return [kind for kind, path in config["kinds"].items() if any(re.search(path, name) for name in names)], names


def judge_files(files, changed):
    """GitHub lists 3,000 files at most, and says nothing about the rest."""
    return [Check(FILES, "MISSING", f"GitHub lists {len(files)} of {changed} changed files, so the rest are not checked: split the pull request")] if len(files) < changed else []


def judge_requirements(config, files, body):
    """What the change must do. Skipping a skill does not skip this."""
    if not set(config["requirements"]) & set(kinds(config, files)[0]):
        return []
    passed = [case for case in cases(body, "Requirements") if case.outcome == "passed"]
    unread = [f'"{case.name}"' for case in passed if not requirement(case.record)]
    if unread:
        return [Check(REQUIREMENTS, "MISSING", f"give each row the ID of one requirement and nothing else, or put the words after a colon, such as \"AB-1: a deleted note stays deleted\". Now: {', '.join(unread)}")]
    met = [case.name for case in passed]
    if not met:
        return [Check(REQUIREMENTS, "MISSING", "## Requirements needs a table with the ID of each requirement this change meets, one to a row, and its Result, PASS. "
                                               'If no plan has one, write it there: "AB-1", "The API shall ..."')]
    return [Check(REQUIREMENTS, "OK", f"meets {', '.join(met)}")]


def judge_rounds_left(body):
    """What a reviewer left open where no review skill reads it. A skipped review does not undo it."""
    reviews = section(body, "Reviews")
    refused = [row[0] or NO_NAME for columns in (WHY_COLUMNS, ENTRY_COLUMNS) for row in table(reviews, columns) if row[1] != "PASS"]
    refused += [name or NO_NAME for name, result, detail in table(reviews, CHECK_COLUMNS) if result != "PASS" and not not_needed(result, detail)]
    left = list(filter(None, [open_rounds(table(reviews, ROUND_COLUMNS)), *open_issues(reviews), *refused]))
    return f"the reviewer left open {', '.join(left)}" if left else judge_count(reviews)


def judge_checks(config, files, body, reviewed, root=ROOT):
    """Every check a reviewed change answers. A change nobody reviews only has to be of one kind, with no entry that failed."""
    found, names = kinds(config, files)
    # One row can answer several checks: "code-design, sql-transactions".
    rows = [(name.strip("`"), (result, detail)) for checks, result, detail in table(section(body, "Reviews"), CHECK_COLUMNS) for name in checks.split(", ")]
    results = [judge_kinds(found, [answer for name, answer in rows if name.lower() == ONE_KIND.lower()]), *judge_plans(config, names, root)]
    results += [Check(WORDING, "MISSING", gap) for gap in judge_wording(body)]
    # Where a change is reviewed, the review skill reads the entries, the rounds and the findings.
    results += [Check(OUTCOMES, "MISSING", gap) for gap in (judge_outcomes(body), judge_rounds_left(body)) if gap and not reviewed]
    if not reviewed:
        return results
    listed = {name.lower(): name for name in [name for name, _ in rows if name.lower() != ONE_KIND.lower()] + config["checks"]["all"]}
    needed = {name for kind in found for name in config["checks"].get(kind, [])}
    return [*results, *(judge_check(name, [answer for row, answer in rows if row.lower() == key], name in needed)
                       for key, name in listed.items())]
