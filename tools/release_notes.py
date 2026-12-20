"""Generate GitHub release notes from the tagged checkout, including direct pushes."""
import os
from pathlib import Path
import re
import subprocess
import sys


def git(*args):
    return subprocess.check_output(["git", *args], text=True).strip()


def previous_tag(tag):
    if git("rev-parse", "--is-shallow-repository") == "true":
        sys.exit("Release notes require the full Git history and tags.")
    # Include pre-releases, but ignore higher versions on maintenance branches.
    tags = git("tag", "--merged", tag, "--list", "v[0-9]*", "--sort=-version:refname")
    current = tuple(map(int, tag[1:].split(".")))
    for candidate in tags.splitlines():
        if re.fullmatch(r"v\d+\.\d+\.\d+", candidate):
            if tuple(map(int, candidate[1:].split("."))) < current:
                return candidate
    return None


def change_list(history, url):
    items = []
    seen = set()
    for record in history.split("\0"):
        if not record.strip():
            continue
        subject, *notes = record.strip().splitlines()
        pr = re.search(r" \(#(\d+)\)$", subject)
        if pr:
            subject = subject[:pr.start()]
        if not notes:
            if not pr and (re.match(r"(?i)^(?:bump |merge |(?:ci|docs|test|build|chore|refactor|style)(?:\(.+?\))?!?:"
                        r"|release v?\d)", subject) or re.search(r"readme|release notes", subject, re.I)):
                continue
            subject = re.sub(r"^(?:feat|fix|perf)(?:\([^)]+\))?!?:\s*", "", subject)
            notes = [subject[:1].upper() + subject[1:]]
        for note in notes:
            note = note.strip()
            if not note or note.lower() == "skip" or note in seen:
                continue
            seen.add(note)
            if pr:
                note += f" ([#{pr[1]}]({url}/pull/{pr[1]}))"
            items.append("- " + note)
    return "\n".join(items) or "- Routine maintenance."


def main(tag):
    if not re.fullmatch(r"v\d+\.\d+\.\d+", tag):
        sys.exit("Expected a version tag such as v0.2.1")
    url = "https://github.com/" + os.environ["GH_REPO"]
    previous = previous_tag(tag)
    custom = Path(__file__).with_name("release-notes") / f"{tag}.md"
    body = custom.read_text(encoding="utf-8").strip() if custom.exists() else ""
    if not body:
        revision = f"{previous}..{tag}" if previous else tag
        history = git("log", "--reverse", "--no-merges", "-z",
                      "--format=%s%n%(trailers:key=Release-note,valueonly,unfold)", revision)
        body = change_list(history, url)
    if any(not line.startswith("- ") or not line[2:].strip() for line in body.splitlines()):
        sys.exit(f"Expected one Markdown bullet per line in {custom}")
    print(f"## Changes\n\n{body}")
    if previous:
        print(f"\n[Full changelog]({url}/compare/{previous}...{tag})")


if __name__ == "__main__":
    main(sys.argv[1])
