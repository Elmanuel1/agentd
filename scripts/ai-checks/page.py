"""The animated status page the workflow publishes to the pull request's Artifacts tab."""
import re
from collections import Counter
from html import escape
from pathlib import Path
from string import Template

from evidence import blocks, proof_of, show
from pr_body import ENTRY_COLUMNS, ROUND_COLUMNS, section, table
from results import REPORTS, TITLES, cases
from reviews import issues, pair, round_passed

GROUPS = {"Needs attention": ("MISSING", "ASK"), "Skills used": ("OK",), "Not used, with a reason": ("REVIEW",)}
CARDS = {
    "MISSING": ("todo", "⚠️", "Needs a fix"),
    "ASK": ("ask", "🙋", "Needs the user"),
    "REVIEW": ("review", "👀", "Not used, with a reason"),
    "OK": ("ok", "✅", "Complete"),
}
ROUNDS = {"PASS": ("ok", "✅"), "FAIL": ("todo", "❌")}
# How the description says a requirement or a test case ended, first to show first. CI proves the tests; this page only reads what was written.
STATES = {"failed": ROUNDS["FAIL"], "waiting for the reviewer": ("ask", "👀"), "unclear": ("todo", "⚠️"), "not run or not in scope": ("review", "⏳"), "complete": ROUNDS["PASS"]}


def rich(text):
    """Escaped text from the pull request, with its `code` kept as code."""
    return re.sub(r"`([^`]+)`", r"<code>\1</code>", escape(text))


def rows(items):
    return "".join(f"<li>{item}</li>" for item in items)


def card(finding, reasons, place):
    """One skill, with the reviewer's reason. It opens to what the skill covers and what the author wrote."""
    style, icon, label = CARDS[finding.verdict]
    covers = rows(escape(why) for why in dict.fromkeys(rule.why for rule in reasons)) or "<li>Nothing here calls for it; the author used it.</li>"
    author = "What the author wrote" if finding.why else "What is missing"
    return (f'<li class="card {style}" style="--i:{place}"><details name="skills"><summary><span class="icon">{icon}</span>'
            f'<span><strong>{escape(finding.skill)}</strong><span class="label">{label}</span><span>{escape(finding.why)}</span></span></summary>'
            f'<h3>What it covers here</h3><ul>{covers}</ul><h3>{author}</h3><p>{rich(finding.detail)}</p></details></li>')


def end(case, judged):
    """How a case ended. The reviewer decides a pass; the author only claims one."""
    if case.outcome == "failed" or judged not in ("PASS", ""):
        return "failed"
    if case.outcome == "passed":
        return "complete" if judged else "waiting for the reviewer"
    return "unclear" if case.outcome == "unclear" else "not run or not in scope"


def case_card(group, case, row, proof):
    """One requirement or test case: its state, and a card with the reviewer's reason that opens to the proof."""
    title = next((case.record[name] for name in TITLES if case.record.get(name)), "")
    judged, why = row[1:3] if row else ("", "")
    state = end(case, judged)
    style, icon = STATES[state]
    label = case.said or "No result" if state in ("not run or not in scope", "unclear") else state.capitalize()
    # "Met at" points at code; the page says what was proved, not where.
    details = rows(f"<strong>{escape(column)}</strong> {rich(text)}" for column, text in case.record.items()
                   if text and text not in (case.name, title, case.said) and column != "Met at")
    shown = show(proof_of(case, proof))
    return state, (f'<li class="card {style}"><details name="{group}"><summary><span class="icon">{icon}</span>'
                   f'<span><strong>{rich(case.name)}</strong><span>{rich(title if title != case.name else "")}</span>'
                   f'<span class="label">{escape(label)}</span><span>{rich(why)}</span></span></summary><div class="proof">{shown}</div><ul>{details}</ul></details></li>')


def report(name, cases, text):
    """A section of the description: a card for each case, failures first, or its opening words when it has no table."""
    if not cases:
        opening = text.strip().split("\n\n")[0] or "No report yet."
        return f'<h2>{name}</h2><p class="note">⏳ {rich(opening)}</p>'
    counts = Counter(state for state, _ in cases)
    said = ", ".join(f"{count} {state}" for state, count in counts.items())
    return f'<h2>{name} ({said})</h2><ul class="cards">{"".join(card for _, card in cases)}</ul>'


def group(name, findings, needed):
    cards = "".join(card(finding, needed.get(finding.skill, []), place) for place, finding in enumerate(findings))
    return f'<h2>{name} ({len(findings)})</h2><ul class="cards">{cards}</ul>' if cards else ""


def issue_text(issue):
    return f'<strong>{escape(issue["ID"])}</strong> {rich(issue["Finding"])}<br><small>{rich(issue["Status"])}</small>'


def step(row, found_issues, place):
    """One review round. It opens to the findings that round made."""
    number, commit, verdict, new, still_open = (escape(cell) for cell in row[:5])
    style, icon = ROUNDS["PASS"] if round_passed(row) else ROUNDS["FAIL"] if row[2] in ROUNDS else ("review", "⏳")
    counts = f"{new} new, {still_open} still open · " if new and still_open else ""
    found = rows(issue_text(issue) for issue in found_issues if issue["Round"] == row[0]) or "<li>No findings listed for this round.</li>"
    return (f'<li class="card {style}" style="--i:{place}"><details name="rounds"><summary><span class="icon">{icon}</span>'
            f'<span><strong>Round {number}</strong><span class="label">{verdict}</span>'
            f'<small>{counts}<code>{commit}</code></small></span></summary><ul>{found}</ul></details></li>')


def tab(name, done, total, note, style, details):
    """One report: whether it needs someone, and a ring with its numbers, which shows the details below the row when it is picked."""
    share, shown = round(100 * done / total) if total else 0, f"{done}/{total}" if total else "–"
    filled = '<circle class="fill" cx="60" cy="60" r="50" pathLength="100"/>' if share else ""
    return style in ("todo", "ask"), (
        f'<label class="{style}"><input type="radio" name="tab" aria-label="{name}: {done} of {total}, {note}">'
        f'<svg class="ring" viewBox="0 0 120 120" aria-hidden="true" style="--share:{share}"><circle cx="60" cy="60" r="50"/>{filled}'
        f'<text x="60" y="60">{shown}</text></svg><strong>{name}</strong><small>{note}</small></label><section>{details}</section>')


def case_tab(name, cards, text):
    """How many of a section's cases passed. A case that was not run or is not in scope is noted, not counted."""
    counts = Counter(state for state, _ in cards)
    idle = counts.pop("not run or not in scope", 0)
    style = "todo" if counts["failed"] or counts["unclear"] else "ask" if counts["waiting for the reviewer"] else "ok" if counts["complete"] else "review"
    note = [f"{counts[state]} {word}" for state, word in (("failed", "failed"), ("unclear", "unclear"), ("waiting for the reviewer", "waiting")) if counts[state]]
    note += [f"{idle} not run or not in scope"] if idle else []
    return tab(name, counts["complete"], counts.total(), ", ".join(note) or ("complete" if counts["complete"] else "no report yet"), style, report(name, cards, text))


def skills_tab(findings, needed):
    done = sum(finding.verdict in ("OK", "REVIEW") for finding in findings)
    details = "".join(group(name, [f for f in findings if f.verdict in verdicts], needed) for name, verdicts in GROUPS.items())
    return tab("Skills", done, len(findings), "accounted for", "ok" if done == len(findings) else "todo", details)


def check_tab(checks):
    """The reviewer's checks, and whether the change is of one kind. A check that does not apply is noted, not counted."""
    skipped = sum(check.verdict == "SKIPPED" for check in checks)
    passed = sum(check.verdict == "OK" for check in checks)
    total = len(checks) - skipped
    order = {"MISSING": ("todo", "⚠️", "Needs a fix"), "OK": ("ok", "✅", "Complete"), "SKIPPED": ("review", "➖", "Does not apply")}
    cards = "".join(f'<li class="card {order[check.verdict][0]}"><p class="check"><span class="icon">{order[check.verdict][1]}</span><span><strong>{escape(check.name)}</strong>'
                    f'<span class="label">{order[check.verdict][2]}</span><span>{rich(check.detail)}</span></span></p></li>'
                    for check in sorted(checks, key=lambda check: list(order).index(check.verdict)))
    note = ", ".join([*([f"{total - passed} to fix"] if passed < total else []), *([f"{skipped} do not apply"] if skipped else [])]) or "complete"
    return tab("Checks", passed, total, note, "ok" if passed == total else "todo", f'<h2>Checks</h2><ul class="cards">{cards}</ul>')


def review_tab(rounds, found, called_for):
    if not rounds and not found and not called_for:
        return tab("Findings fixed", 0, 0, "no review needed", "review", '<h2>Review rounds</h2><p class="note">Nobody has to review this change, or the reason to skip it is under Skills.</p>')
    fixed = sum(issue["closed"] for issue in found)
    passed = bool(rounds) and round_passed(rounds[-1])
    note = f"{len(rounds)} round{'' if len(rounds) == 1 else 's'}, {'the last one PASS' if passed else 'not complete yet'}"
    steps = "".join(step(row, found, place) for place, row in enumerate(rounds)) or "<li>No table of rounds under Reviews yet.</li>"
    others = rows(issue_text(issue) for issue in found if issue["Round"] not in [row[0] for row in rounds])
    details = f'<h2>Review rounds</h2><ol class="cards">{steps}</ol>' + (f"<h2>Found outside the rounds</h2><ul>{others}</ul>" if others else "")
    return tab("Findings fixed", fixed, len(found), note, "ok" if passed and fixed == len(found) else "todo", details)


def render(title, design, needed, findings, checks, body):
    reviews, proof = section(body, "Reviews"), blocks(body)
    entries, rounds = table(reviews, ENTRY_COLUMNS), table(reviews, ROUND_COLUMNS)
    # Not every change has journeys, or proofs under Staging verification.
    reports = {name: cases(body, name) for name in REPORTS if name in ("Requirements", "Tests") or section(body, name)}
    reviewed = any(finding.skill == "review" and finding.verdict != "REVIEW" for finding in findings)
    # Where nobody reviews the change, the author's word stands.
    unread = [] if reviewed or entries or rounds else ["", "PASS", ""]
    given = iter(pair([case for found in reports.values() for case in found], entries)[0])
    cards = {name: sorted([case_card(name, case, next(given) or unread, proof) for case in found], key=lambda item: list(STATES).index(item[0]))
             for name, found in reports.items()}
    failed = [f"{count} failed under {name}" for name, found in cards.items() if (count := sum(state == "failed" for state, _ in found))]
    tabs = [skills_tab(findings, needed), check_tab(checks), *(case_tab(name, found, section(body, name)) for name, found in cards.items()),
            review_tab(rounds, issues(reviews), reviewed)]
    # The page opens on the first report that needs someone.
    waiting = [place for place, (needs_someone, _) in enumerate(tabs) if needs_someone]
    opened = waiting[0] if waiting else 0
    complete = "" if waiting else '<p class="complete">✅ Description complete. CI says whether the tests pass.</p>'
    return Template((Path(__file__).parent / "page.html").read_text()).substitute(
        title=escape(title),
        design=escape(design) or "not linked yet",
        state=f'<p class="failed">❌ {", ".join(failed)}</p>' if failed else complete,
        tabs="".join(html.replace("<input ", "<input checked ", 1) if place == opened else html for place, (_, html) in enumerate(tabs)),
    )
