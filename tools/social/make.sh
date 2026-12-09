#!/usr/bin/env bash
# Rebuilds the "Corral in numbers" social images: refreshes data.js from git and GitHub,
# then renders corral-stats-es.png and corral-stats-en.png (1080×1080 at 2x) with a
# headless Chrome. Run from anywhere; set CHROME to a chrome-headless-shell if the
# default below is not installed. Needs gh signed in.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
cd "$here"
# The refspec gives origin/main to a single-branch clone too, and a shallow clone
# fetches its whole history, or the commit count and the first date would be wrong.
main_ref=+refs/heads/main:refs/remotes/origin/main
if [ "$(git rev-parse --is-shallow-repository)" = true ]; then
  git fetch -q --unshallow origin "$main_ref"
else
  git fetch -q origin "$main_ref"
fi
# Each list is read before data.js is written, so a failing git or gh stops the run
# here instead of leaving a data.js with empty lists and a broken image.
commits=$(git log origin/main --format=%at | sort -n | paste -sd,)
prs=$(gh pr list --state merged --limit 5000 --json mergedAt --jq '.[].mergedAt | fromdate' | sort -n | paste -sd,)
releases=$(gh release list --exclude-drafts --limit 1000 --json tagName,publishedAt \
  --jq 'sort_by(.publishedAt) | map("[\(.publishedAt | fromdate),\"\(.tagName)\"]") | join(",")')
if [ -z "$commits" ] || [ -z "$releases" ]; then
  echo "No commits or releases came back from git and gh; nothing rendered." >&2
  exit 1
fi
cat > data.js <<EOF
// Written by make.sh from git log origin/main (author dates) and gh. Do not edit.
window.CORRAL_DATA = {
  asOf: $(date +%s),
  commits: [$commits],
  prs: [$prs],
  releases: [$releases]
};
EOF
chrome=${CHROME:-$(ls ~/.cache/puppeteer/chrome-headless-shell/*/*/chrome-headless-shell 2>/dev/null | tail -1 || true)}
if [ -z "$chrome" ] || [ ! -x "$chrome" ]; then
  echo "No chrome-headless-shell found; set CHROME to one (npx @puppeteer/browsers install chrome-headless-shell)." >&2
  exit 1
fi
for lang in es en; do
  "$chrome" --headless --hide-scrollbars --window-size=1080,1080 --force-device-scale-factor=2 \
    --virtual-time-budget=8000 --screenshot="$here/corral-stats-$lang.png" \
    "file://$here/corral-stats.html?lang=$lang" 2>/dev/null
done
echo "corral-stats-es.png and corral-stats-en.png are ready in $here"
