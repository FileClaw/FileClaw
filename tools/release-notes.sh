#!/usr/bin/env bash
# Prints the release notes for a tag: GitHub's generated notes, made shorter.
#
#   tools/release-notes.sh v0.2.0
#
# Pull requests become "- Title (#12)" without the author, with #12 written
# as a Markdown link because release notes do not link a bare "#12".
# Dependabot's updates get their own list, and the list of new contributors
# is left out. The repository is GH_REPO, or the one this checkout is from.
# Needs the GitHub CLI, signed in.
set -euo pipefail

tag=${1:?usage: $0 TAG}
repo=${GH_REPO:-$(gh repo view --json nameWithOwner -q .nameWithOwner)}

gh api -X POST "repos/$repo/releases/generate-notes" -f tag_name="$tag" -q .body |
    awk '
        # "* Title by @author in https://github.com/owner/repo/pull/12"
        /^\* .* by @[^ ]+ in https:\/\/github\.com\/[^ ]+\/pull\/[0-9]+$/ {
            n = split($0, words, " ")
            url = words[n]
            number = url
            sub(/.*\//, "", number)
            author = words[n - 2]
            title = $0
            sub(/^\* /, "", title)
            sub(/ by @[^ ]+ in [^ ]+$/, "", title)
            line = "- " title " ([#" number "](" url "))"
            if (author ~ /^@dependabot/)
                dependencies = dependencies line "\n"
            else
                changes = changes line "\n"
            next
        }
        /^\*\*Full Changelog\*\*: / {
            changelog = "[Full changelog](" $3 ")"
            next
        }
        END {
            if (changes != "")
                printf "## Changes\n\n%s\n", changes
            if (dependencies != "")
                printf "## Dependency updates\n\n%s\n", dependencies
            if (changelog != "")
                print changelog
        }
    '
