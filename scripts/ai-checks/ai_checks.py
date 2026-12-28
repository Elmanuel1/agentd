#!/usr/bin/env python3
"""Checks what a pull request's description says was done: each skill it needs, each review check, one kind of change.

It runs no AI. It reads the verdicts the reviewer gave, and fails until every one is a pass.

Usage: ai_checks.py <pull-request.json> <files.json> <artifact.json>
  pull-request.json and files.json: the pull request, with its description as HTML, and its files from the GitHub API;
  artifact.json: written here, the request that publishes the status page (page.py) to the Artifacts tab.
Prints one GitHub message per gap and a Markdown report to GITHUB_STEP_SUMMARY. Exits 1 on a gap, or 0 while the pull
request is a draft.
The triggers are in rules.toml beside this file.
"""
import json
import os
import re
import sys
from dataclasses import dataclass, replace
from pathlib import Path

import page
from checks import judge_checks, judge_files, judge_latest, judge_requirements
from pr_body import SKILL_COLUMNS, USER_OK, is_empty, prose, section, sections, table
from results import REPORTS, cases
from reviews import judge_entries, judge_outcomes, judge_rounds, judge_why, refused_skills, skill_name
from rendered import markdown, shown
from rules import load_rules, paths, triggered

DESIGN = re.compile(r"\s*(?:##? [^\w\n]*Summary\b[^\n]*\s+)?\**Design\**:\**\s*(?:\[[^\]]*\]\(|<)?(https://github\.com/[\w.-]+/[\w.-]+/pull/\d+|(?:[\w.-]+/[\w.-]+)?#\d+)", re.I)
VERDICT_ICONS = {"OK": "✅", "SKIPPED": "➖", "MISSING": "⚠️", "ASK": "🙋", "REVIEW": "👀"}
TEMPLATE = f"| {' | '.join(SKILL_COLUMNS)} |\n|---|---|---|"


@dataclass(frozen=True)
class Finding:
    skill: str
    verdict: str             # OK, MISSING, ASK (the user decides) or REVIEW (a reviewer judges the reason)
    detail: str
    why: str = ""            # the reviewer's reason, in plain words


def skill_rows(body):
    """What each skill's rows say. A skill has one row."""
    found = {}
    for skill, _, result in table(section(body, "Skills"), SKILL_COLUMNS):
        found.setdefault(skill_name(skill), []).append(result)
    return found


def judge_used(proof, body, reasons):
    if is_empty(proof):
        return "MISSING", "says used but names no proof"
    for rule in reasons:
        if rule.design and not DESIGN.match(shown(body)):
            return "MISSING", 'the description must open with its design: "Design: <link to the design pull request>"'
        text = section(body, rule.section) if rule.section else ""
        if rule.section and is_empty(text):
            return "MISSING", f"says used, but there is nothing under ## {rule.section}"
        found = cases(body, rule.section) if rule.section in REPORTS else []
        if rule.section == "Tests" and not found:
            return "MISSING", "## Tests needs a table with the columns Test, What it proves, Result"
        if any(case.outcome in ("failed", "unclear") for case in found):
            return "MISSING", f"says used, but under ## {rule.section} {judge_outcomes(body)}"
        if found and not any(case.outcome == "passed" for case in found):
            return "MISSING", f"says used, but nothing under ## {rule.section} passed"
        gap = judge_rounds(proof, text) or judge_entries(body) if rule.rounds else ""
        if gap:
            return "MISSING", gap
    return "OK", proof


def judge_skipped(skill, reason, config, high_stakes):
    if is_empty(USER_OK.sub("", reason)):
        return "MISSING", "gives no reason"
    if (skill in config["required"] or high_stakes) and not USER_OK.search(reason):
        return "ASK", 'skipping this needs the user: do it, or add "(user OK YYYY-MM-DD)" once they agree'
    return "REVIEW", reason


def judge(skill, results, body, config, reasons, high_stakes):
    if len(results) > 1:
        return Finding(skill, "MISSING", f"has {len(results)} rows in ## Skills: keep one")
    word, _, rest = results[0].partition(": ")
    if word == "Used":
        return Finding(skill, *judge_used(rest, body, reasons))
    if word == "Not used":
        verdict, detail = judge_skipped(skill, rest, config, high_stakes)
        return Finding(skill, verdict, detail, detail if verdict == "REVIEW" else "")
    return Finding(skill, "MISSING", 'the result must open with exactly "Used: " or "Not used: "')


def why(reasons):
    return "; ".join(dict.fromkeys(rule.why for rule in reasons))


def is_reviewed(needed, body):
    """Whether a reviewer reads the change: its row says so, or the change needs one and no row says "Not used"."""
    said = skill_rows(body).get("review", [])
    return any(result.startswith("Used: ") for result in said) or "review" in needed and not any(result.startswith("Not used: ") for result in said)


def check(config, rules, body, files):
    needed, rows = triggered(config, rules, files), skill_rows(body)
    read = is_reviewed(needed, body)
    # Where no reviewer reads the change, only the user can judge the reason for a skip.
    high_stakes = not read or any(re.search(config["risky_paths"], path) for file in files for path in paths(file))
    findings = [judge(skill, rows[skill], body, config, reasons, high_stakes) if skill in rows
                else Finding(skill, "MISSING", f"no row in ## Skills. It covers {why(reasons)}")
                for skill, reasons in needed.items()]
    # A skill the change does not call for can be left out with any reason, and every other row counts.
    others = {skill: judge(skill, results, body, config, [rule for rule in rules if rule.skill == skill and rule.section], high_stakes) for skill, results in rows.items() if skill not in needed}
    findings += [finding for skill, finding in others.items() if finding.verdict in ("OK", "MISSING")]
    if read:
        listed = {finding.skill for finding in findings}
        findings += [Finding(skill, *judge_why(skill, section(body, "Reviews"))) for skill in refused_skills(section(body, "Reviews")) if skill not in listed]
        findings = [explain(finding, section(body, "Reviews")) for finding in findings]
    return needed, findings


def explain(finding, reviews):
    if finding.verdict in ("MISSING", "ASK"):
        return finding
    if finding.skill == "review" and "review" not in refused_skills(reviews):
        return replace(finding, why=f"The last of {finding.detail.split(',')[0]} found nothing to fix, and nothing from earlier rounds is still open.")
    verdict, why = judge_why(finding.skill, reviews)
    return replace(finding, why=why) if verdict == "PASS" else Finding(finding.skill, verdict, why)


def cell(text):
    return text.replace("|", "\\|")


def report(needed, findings, checks, body):
    open_count = len(gaps([*findings, *checks]))
    callout = ["> [!WARNING]", f"> {open_count} of {len(findings) + len(checks)} skills and checks need attention."] if open_count else \
        ["> [!TIP]", f"> Description complete: {len(findings)} skills and {len(checks)} checks are accounted for. The other checks of this pull request say whether the code works."]
    lines = ["## Skills", "", *callout, "", "| Skill | Verdict | Detail |", "|---|---|---|"]
    lines += [f"| {f.skill} | {VERDICT_ICONS[f.verdict]} {f.verdict} | {cell(f.why or f.detail)} |" for f in findings]
    lines += ["", "## Checks", "", "| Check | Verdict | Detail |", "|---|---|---|"]
    lines += [f"| {check.name} | {VERDICT_ICONS[check.verdict]} {check.verdict} | {cell(check.detail)} |" for check in checks]
    absent = [skill for skill in needed if skill not in skill_rows(body)]
    if absent:
        rows = [f"| {skill} | {why(needed[skill])} | Used: |" for skill in absent]
        # The description keeps one "## Skills" heading.
        heading = [] if sections(body, "Skills") else ["## Skills"]
        template = [] if re.search(r"^\s*\|", prose(section(body, "Skills")), re.M) else [TEMPLATE]
        place = "the ## Skills section" if not heading else "the description"
        lines += ["", f'Add to {place}, with "Used: <proof>" or "Not used: <reason>":', "", "```markdown", *heading, *template, *rows, "```"]
    return "\n".join(lines) + "\n"


def gaps(results):
    return [result for result in results if result.verdict in ("MISSING", "ASK")]


def message(level, name, detail):
    text = f"{name}: {detail}".replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
    return f"::{level} title=ai-checks::{text}"


def main(pull_request_path, files_path, artifact_path):
    pull_request = json.loads(Path(pull_request_path).read_text())
    files = json.loads(Path(files_path).read_text())
    config, rules = load_rules()
    body = markdown(pull_request["body_html"])
    needed, findings = check(config, rules, body, files)
    reviewed = is_reviewed(needed, body)
    checks = [*judge_files(files, pull_request["changed_files"]), *judge_checks(config, files, body, reviewed), *judge_requirements(config, files, body), *(judge_latest(body, pull_request["head"]["sha"]) if reviewed else [])]
    text = shown(report(needed, findings, checks, body))
    with open(os.environ.get("GITHUB_STEP_SUMMARY", os.devnull), "a") as summary:
        summary.write(text)
    print(text)
    Path(artifact_path).write_text(json.dumps({
        "type": "embedded_html", "commit_oid": pull_request["head"]["sha"],
        "body": shown(page.render(pull_request["title"], (DESIGN.match(shown(body)) or ["", ""])[1], needed, findings, checks, body, reviewed))}))
    open_ones = [(finding.skill, finding.detail) for finding in gaps(findings)] + [(check.name, check.detail) for check in gaps(checks)]
    draft = pull_request.get("draft", False)
    for name, detail in open_ones:
        print(shown(message("warning" if draft else "error", name, detail)))
    return 1 if open_ones and not draft else 0


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:4]))
