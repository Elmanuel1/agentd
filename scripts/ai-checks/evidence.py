"""What shows that a requirement or user journey works: a "### <ID>: <what it shows>" block with words and API calls."""
import json
import re
from html import escape

from pr_body import FENCE, PICTURE, masked, requirement, section
from results import heading, name_in_heading, plain, proof_title

# Around a number while its JSON is laid out, so that 12.50 is not shown as 12.5.
NUMBER = "\ue000"
TOKENS = re.compile(r"""
    (?P<key>"(?:[^"\\\n]|\\.)*"(?=\s*:)) | (?P<string>"(?:[^"\\\n]|\\.)*") |
    (?P<verb>^(?:GET|POST|PUT|PATCH|DELETE)\b) | (?P<good>^HTTP/\S+\ [23].*$) | (?P<bad>^HTTP/\S+\ [45].*$) |
    (?P<key2>^[A-Za-z][\w-]*(?=:\ )) | (?P<word>\b(?:true|false|null)\b) | (?P<number>(?<![\w.-])-?\d+(?:\.\d+)?(?![\w.-]))
""", re.M | re.X)


def blocks(body):
    """The text under each "### <ID>, <ID>: <what it shows>" heading, by requirement ID."""
    found, one, names, text = {}, name_in_heading(body), heading(body), section(body, "Staging verification")
    starts = [start.end() for start in re.finditer(r"^### ", masked(text), re.M)]
    for start, end in zip(starts, [*(start - len("### ") for start in starts[1:]), len(text)]):
        line, _, rest = text[start:end].partition("\n")
        line = line.replace("`", "")
        title = proof_title(line, names)
        for name in re.findall(rf"(?:{one})(?=, |$)", title[0]) if title else []:
            found[name] = found.get(name, "") + line[title.end():].strip(" :-–") + "\n\n" + rest.strip() + "\n\n"
    return found


def proof_of(case, found):
    """The blocks under the case's name, or under the ID of the requirement its row is about."""
    return found.get(case.name) or found.get(plain(case.name)) or found.get(requirement(case.record), "")


def fields(pairs):
    """An object of an answer. One that repeats a key is shown as it was written."""
    if len(dict(pairs)) < len(pairs):
        raise ValueError("a repeated key")
    return dict(pairs)


def highlight(code):
    """The code with its JSON laid out and its parts marked for color."""
    head, gap, payload = code.strip().rpartition("\n\n")
    try:
        if NUMBER in payload or repr(NUMBER)[1:-1] in payload.lower():
            raise ValueError("text that looks like a marked number")
        parsed = json.loads(payload, parse_float=lambda text: f"{NUMBER}{text}{NUMBER}", parse_int=lambda text: f"{NUMBER}{text}{NUMBER}", object_pairs_hook=fields)
        code = head + gap + re.sub(rf'"{NUMBER}(.*?){NUMBER}"', r"\1", json.dumps(parsed, indent=2, ensure_ascii=False))
    except (ValueError, RecursionError):
        code = code.strip()
    marked, end = "", 0
    for token in TOKENS.finditer(code):
        marked += f'{escape(code[end:token.start()])}<span class="{token.lastgroup.rstrip("2")}">{escape(token[0])}</span>'
        end = token.end()
    return marked + escape(code[end:])


def words(text):
    # A star in code is written as an entity, so it never reads as bold.
    coded = re.sub(r"`([^`]+)`", lambda code: f"<code>{code[1].replace('*', '&#42;')}</code>", escape(PICTURE.sub(r"Picture: \1", text)))
    return re.sub(r"\*\*(.+?)\*\*", r"<strong>\1</strong>", coded, flags=re.S)


def show(text):
    """One block as HTML: words and colored code."""
    parts = FENCE.split(text)
    shown = ""
    for place in range(0, len(parts), 3):
        shown += "".join(f"<div>{words(part)}</div>" for part in re.split(r"\n\s*\n", parts[place]) if part.strip())
        if place + 2 < len(parts):
            shown += f"<pre><code>{highlight(parts[place + 2])}</code></pre>"
    return shown
