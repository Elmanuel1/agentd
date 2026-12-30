"""Reads what the reviewer rounds wrote under ## Reviews."""
import re
from collections import Counter

from pr_body import ENTRY_COLUMNS, ISSUE_COLUMNS, ROUND_COLUMNS, WHY_COLUMNS, is_empty, requirement, section, table
from rendered import shown
from results import REPORTS, cases

# What each cell of a round says. A round that did not pass says FAIL.
ROUND = [r"[1-9][0-9]*", r"[0-9a-f]{7,40}", r"PASS|FAIL", r"[0-9]{1,4}", r"[0-9]{1,4}"]
DROPPED = re.compile(r"DROPPED \(user OK [0-9]{4}-[0-9]{2}-[0-9]{2}\)")
LONGEST_SENTENCE = 25   # words
CODE = re.compile(r"`|\w\.(?:rs|py|toml|ya?ml|md|sql|json|sh|lock|html|ts|tsx|txt)\b|\w+_\w+|\w::\w", re.I)


def round_passed(row):
    return row[2:5] == ["PASS", "0", "0"]


def open_rounds(rounds):
    """What keeps the rounds open, or an empty string. They count from 1, and an earlier one can have failed."""
    unread = [row[0] or "with no number" for number, row in enumerate(rounds, 1) if row[0] != str(number) or not all(map(re.fullmatch, ROUND, row))]
    open_ones = unread or [row[0] for row in rounds[-1:] if not round_passed(row)]
    return f"round {', '.join(open_ones)}" if open_ones else ""


def open_issues(reviews):
    return [issue["ID"] or issue["Finding"] or "a finding with no name" for issue in issues(reviews) if not issue["closed"]]


def issues(reviews):
    """The findings, by column name, and whether each is closed."""
    rounds = [row[0] for row in table(reviews, ROUND_COLUMNS)]
    found = [dict(zip(ISSUE_COLUMNS, row)) for row in table(reviews, ISSUE_COLUMNS)]
    return [{**issue, "ID": "" if is_empty(issue["ID"]) else issue["ID"], "closed": is_closed(issue, rounds)} for issue in found]


def is_closed(issue, rounds):
    """The user dropped it, or a later round has read the fix. Both rounds are numbers of the table of rounds: 1 and R2."""
    if issue["Round"] not in rounds:
        return False
    verified = issue["Verified"].removeprefix("R")
    return bool(DROPPED.fullmatch(issue["Status"])) or issue["Status"] == "FIXED" and verified in rounds[rounds.index(issue["Round"]) + 1:]


def miscounted(rounds, found):
    """The rounds whose count of findings still open is not what the closed findings say. A dropped finding can count or not, because its row does not say when the user dropped it."""
    wrong = []
    for place, row in enumerate(rounds):
        numbers = [other[0] for other in rounds]
        before = [issue for issue in found if issue["Round"] in numbers[:place]]
        left = sum(issue["Status"] == "FIXED" and issue["Verified"].removeprefix("R") in numbers[place + 1:] for issue in before)
        dropped = sum(issue["Status"] != "FIXED" for issue in before)
        wrong += [] if left <= int(row[4]) <= left + dropped else [row[0]]
    return wrong


def judge_count(reviews):
    """What is wrong with the counts of the rounds, or an empty string. Each cell of the rounds is a form open_rounds knows."""
    rounds, found = table(reviews, ROUND_COLUMNS), issues(reviews)
    listed = Counter(number for number, _ in {(issue["Round"], issue["ID"] or issue["Finding"]) for issue in found})
    differ = [row[0] for row in rounds if listed[row[0]] != int(row[3])]
    if differ:
        return f"## Reviews needs a table with the columns {', '.join(ISSUE_COLUMNS)} that lists every new finding of round {', '.join(differ)}, as many as the row of the round counts"
    wrong = miscounted(rounds, found)
    return f"the findings listed do not add up to what round {', '.join(wrong)} says is still open" if wrong else ""


def judge_rounds(proof, reviews):
    """What is wrong with the review rounds, or an empty string."""
    said = re.fullmatch(r"([0-9]+) rounds?, PASS", proof)
    if not said:
        return 'the proof is the number of rounds and nothing more: "Used: 2 rounds, PASS"'
    rounds = table(reviews, ROUND_COLUMNS)
    if not rounds:
        return f"## Reviews needs a table with the columns {', '.join(ROUND_COLUMNS)}"
    if said[1] != str(len(rounds)) or [row[0] for row in rounds] != [str(number) for number in range(1, len(rounds) + 1)]:
        return f"says {said[1]} rounds, but the table in ## Reviews does not have rounds 1 to {said[1]}"
    left = open_rounds(rounds)
    if left:
        return f"{left} is open: each round gives its commit, PASS or FAIL, and two numbers, and the last one is PASS with 0 new findings and 0 still open"
    open_ones = open_issues(reviews)
    if open_ones:
        return f"{', '.join(open_ones)} must be FIXED, with its round and a later one under Verified, or DROPPED (user OK YYYY-MM-DD), and nothing more"
    return judge_count(reviews)


def skill_name(cell):
    """The skill without the name of its plugin: "a-plugin:security" is security."""
    return re.sub(r"^[\w-]+:(?=[\w-]+$)", "", cell)


def entry_name(cell):
    """The ID a cell is about, however it is written, or the cell itself, such as the name of a test."""
    return requirement({"ID": cell}) or skill_name(cell)


def in_full(cell):
    """A cell that says more than an ID, or something that equals no other cell."""
    return cell if cell != entry_name(cell) else object()


def pair(found, rows):
    """The reviewer's row on each case, or None, and the rows that are left. A row that writes a name in full belongs to that case. One that gives only an ID goes to a case that passed before one that did not."""
    given, left = [None] * len(found), list(rows)
    passed = [place for place, case in enumerate(found) if case.outcome == "passed"]
    others = [place for place in range(len(found)) if place not in passed]
    for places, same in ((passed, str), (others, in_full), (passed, entry_name), (others, entry_name)):
        for place in places:
            row = next((row for row in left if same(row[0]) == same(found[place].name)), None) if given[place] is None else None
            if row:
                given[place] = row
                left.remove(row)
    return keep_failed(found, given, left)


def keep_failed(found, given, left):
    """The same, with a row that is not a pass in place of a pass on the same name, so a second verdict on one entry is not lost."""
    for row in [row for row in left if row[1] != "PASS"]:
        place = next((place for place, passed in enumerate(given) if passed and passed[1] == "PASS" and entry_name(found[place].name) == entry_name(row[0])), None)
        if place is not None:
            left[left.index(row)], given[place] = given[place], row
    return given, left


def judge_why(name, reviews):
    """The reviewer's verdict on one skill, and the reason in plain words."""
    judged = [judge_reason(*row[1:3]) for row in table(reviews, WHY_COLUMNS) if skill_name(row[0]) == name]
    return next((answer for answer in judged if answer[0] != "PASS"), judged[0] if judged else unexplained(WHY_COLUMNS))


def refused_skills(reviews):
    """The skills the reviewer does not pass, whether or not the description lists them."""
    return list(dict.fromkeys(skill_name(row[0]) for row in table(reviews, WHY_COLUMNS) if row[1] != "PASS"))


def unexplained(columns):
    return "MISSING", f"the reviewer has not said why this passes: add its row to a table with the columns {', '.join(columns)} under ## Reviews. Two entries with one name need two rows"


def judge_reason(verdict, why):
    if verdict != "PASS":
        return "MISSING", f"the reviewer says {verdict or 'nothing'}: {why}"
    sentences = [sentence.split() for sentence in re.split(r"[.!?](?:\s+|$)", why) if sentence]
    if sum(map(len, sentences)) < 5:
        return "MISSING", "the reviewer's reason must be a full sentence that says why it passes"
    if CODE.search(shown(why)) or max(map(len, sentences)) > LONGEST_SENTENCE:
        return "MISSING", f"the reviewer's reason must be in plain words: no code or file names, and at most {LONGEST_SENTENCE} words in a sentence"
    return "PASS", why


def judge_outcomes(body):
    """The entries whose result is no pass and no excuse, or an empty string."""
    failed = [case.name for report in REPORTS for case in cases(body, report) if case.outcome in ("failed", "unclear")]
    return f"{', '.join(failed)} did not pass: a Result, a Verdict or a Status is PASS and nothing more, or NOT IN SCOPE, NOT APPLICABLE or NOT TESTED with a reason. A requirement or a journey can only be out of scope. What came back, such as 409, has a column of its own" if failed else ""


def judge_entries(body):
    """The entries that have not passed, and whatever the author calls passed and the reviewer has not, or an empty string."""
    failed = judge_outcomes(body)
    if failed:
        return failed
    found = [case for report in REPORTS for case in cases(body, report)]
    given, left = pair(found, table(section(body, "Reviews"), ENTRY_COLUMNS))
    judged = [(case.name, judge_reason(*row[1:3]) if row else unexplained(ENTRY_COLUMNS)) for case, row in zip(found, given) if case.outcome == "passed"]
    # What the author leaves out and the reviewer does not pass is open too.
    others = [row for case, row in zip(found, given) if row and case.outcome != "passed"] + left
    judged += [(entry_name(row[0]), judge_reason(*row[1:3])) for row in others if row[1] != "PASS"]
    open_ones = [(name, detail) for name, (verdict, detail) in judged if verdict != "PASS"]
    return f"{', '.join(name for name, _ in open_ones)}: {open_ones[0][1]}" if open_ones else ""
