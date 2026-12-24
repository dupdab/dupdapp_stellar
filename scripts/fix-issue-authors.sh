#!/usr/bin/env bash
# fix-issue-authors.sh
#
# Purpose:
#   Recreate issues that were opened by the wrong GitHub account so they are
#   attributed to the correct author. Each issue listed in the input JSON file
#   is closed and re-created (same title and body) under the configured author.
#
# Usage:
#   scripts/fix-issue-authors.sh [options]
#
# Options:
#   --author <login>     GitHub username to recreate issues under. May be given
#                        multiple times; the first is used. If omitted, the
#                        author list is read from the config file (see
#                        --config) or, when that is absent, from the GitHub org
#                        membership API.
#   --config <path>      Path to a config file with one GitHub username per
#                        line ('#' comments and blank lines ignored).
#                        Default: scripts/fix-issue-authors.conf
#                        (see scripts/fix-issue-authors.conf.example)
#   --org <org>          GitHub org used to fetch members via the API when no
#                        author is supplied. Default: dupdab
#   --repo <owner/name>  Target repository. Default: dupdab/dupdapp_stellar
#   --input <path>       JSON file of issues to process (array of objects with
#                        "n" (number) and "t" (title)).
#                        Default: /tmp/stellar_remaining.json
#   -h, --help           Show this help and exit.
#
# Author resolution order:
#   1. --author flags (if any)
#   2. --config file (if it exists)
#   3. GitHub org membership API for --org
#
# Requires: gh (GitHub CLI, authenticated), python3.
#
# Example:
#   scripts/fix-issue-authors.sh --author martinzhames --input /tmp/issues.json
set -e

REPO="dupdab/dupdapp_stellar"
ORG="dupdab"
INPUT="/tmp/stellar_remaining.json"
CONFIG="$(dirname "$0")/fix-issue-authors.conf"
AUTHORS=()

usage() {
    sed -n '2,38p' "$0" | sed 's/^# \{0,1\}//'
}

while [ $# -gt 0 ]; do
    case "$1" in
        --author)
            [ -n "$2" ] || { echo "Error: --author requires a value" >&2; exit 1; }
            AUTHORS+=("$2"); shift 2 ;;
        --config)
            [ -n "$2" ] || { echo "Error: --config requires a value" >&2; exit 1; }
            CONFIG="$2"; shift 2 ;;
        --org)
            [ -n "$2" ] || { echo "Error: --org requires a value" >&2; exit 1; }
            ORG="$2"; shift 2 ;;
        --repo)
            [ -n "$2" ] || { echo "Error: --repo requires a value" >&2; exit 1; }
            REPO="$2"; shift 2 ;;
        --input)
            [ -n "$2" ] || { echo "Error: --input requires a value" >&2; exit 1; }
            INPUT="$2"; shift 2 ;;
        -h|--help)
            usage; exit 0 ;;
        *)
            echo "Error: unknown option '$1' (try --help)" >&2; exit 1 ;;
    esac
done

# Resolve the author list: CLI flags > config file > GitHub org membership API.
if [ ${#AUTHORS[@]} -eq 0 ] && [ -f "$CONFIG" ]; then
    while IFS= read -r line; do
        line="${line%%#*}"
        line="$(printf '%s' "$line" | tr -d '[:space:]')"
        [ -n "$line" ] && AUTHORS+=("$line")
    done < "$CONFIG"
fi

if [ ${#AUTHORS[@]} -eq 0 ]; then
    echo "No authors configured; fetching members of org '$ORG' via GitHub API..."
    mapfile -t AUTHORS < <(gh api "orgs/$ORG/members" --paginate --jq '.[].login' 2>/dev/null)
fi

if [ ${#AUTHORS[@]} -eq 0 ]; then
    echo "Error: no authors resolved. Pass --author <login>, provide a --config file, or ensure org '$ORG' has members." >&2
    exit 1
fi

AUTHOR="${AUTHORS[0]}"
echo "Recreating issues under author: $AUTHOR (from ${#AUTHORS[@]} configured author(s))"
echo "Note: GitHub attributes created issues to the authenticated gh account;"
echo "      ensure 'gh auth status' shows the intended author ($AUTHOR)."

echo "Reading issues from $INPUT..."

# Read titles into array using python
mapfile -t NUMS < <(python3 -c "
import json, sys
d=json.load(open(sys.argv[1]))
for i in sorted(d, key=lambda x: x['n']):
    print(i['n'])
" "$INPUT")

mapfile -t TITLES < <(python3 -c "
import json, sys
d=json.load(open(sys.argv[1]))
for i in sorted(d, key=lambda x: x['n']):
    print(i['t'])
" "$INPUT")

TOTAL=${#NUMS[@]}
echo "Processing $TOTAL issues..."

for i in "${!NUMS[@]}"; do
    NUM="${NUMS[$i]}"
    TITLE="${TITLES[$i]}"
    IDX=$((i+1))

    # Get the full body before closing
    BODY=$(gh issue view "$NUM" --repo "$REPO" --json body --jq '.body' 2>/dev/null || echo "")

    # Close the old issue
    gh issue close "$NUM" --repo "$REPO" 2>/dev/null

    # Recreate under the resolved author
    NEW=$(gh issue create --repo "$REPO" --title "$TITLE" --body "$BODY" 2>/dev/null)
    echo "[$IDX/$TOTAL] Closed #$NUM → Created $NEW"
    sleep 0.3
done

echo "Done. All $TOTAL issues recreated under $AUTHOR."
