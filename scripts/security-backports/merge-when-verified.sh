#!/usr/bin/env bash
# Merge a security-backport pull request once master's required check has passed on its head,
# then ask for the publish run.
#
#   merge-when-verified.sh <pr-number>        (GH_TOKEN, GITHUB_REPOSITORY; needs actions: write, checks: read, statuses: write)
#
# master requires "verify-and-package" (upstream-apt-release.yml). Pull requests and pushes made
# with the workflow token start no other workflows, so a pipeline pull request never got that check
# and could never merge. workflow_dispatch is the exception GitHub allows: this script dispatches
# the workflow on the pull request's branch (its deploy jobs only run on master), waits for the
# check on that exact commit and merges only when it passed. A failed check leaves the pull request
# open with a comment; nothing is merged or published.
set -euo pipefail
PR="${1:?usage: merge-when-verified.sh <pr-number>}"
REPO="${GITHUB_REPOSITORY:?}"
CHECK="${REQUIRED_CHECK:-verify-and-package}"
WAIT_MIN="${WAIT_MINUTES:-120}"
DEFAULT_BRANCH="${DEFAULT_BRANCH:-master}"

pr_head() { gh pr view "$PR" --repo "$REPO" --json headRefName,headRefOid -q '.headRefName + " " + .headRefOid'; }
read -r ref sha < <(pr_head)
[[ "$ref" == backport/* || "$ref" == backport-retire/* ]] || { echo "not a backport branch: $ref" >&2; exit 1; }
# Right after a push the pull request still shows its previous commit for a moment: the branch itself
# says what the head is; wait until the pull request agrees.
tip="$(gh api "repos/$REPO/git/ref/heads/$ref" -q .object.sha)"
for _ in {1..30}; do
  [[ "$sha" == "$tip" ]] && break
  sleep 4; read -r ref sha < <(pr_head)
done
[[ "$sha" == "$tip" ]] || { echo "the pull request does not show the head of $ref ($tip) yet" >&2; exit 1; }

state() {   # conclusion of the newest $CHECK run on $sha: "" while none finished yet
  gh api "repos/$REPO/commits/$sha/check-runs?check_name=$CHECK&per_page=50" \
    -q '[.check_runs[] | select(.status == "completed")] | sort_by(.completed_at) | last | .conclusion // ""'
}

runs() {    # runs of the workflow that makes $CHECK on $sha, queued, running or done ($CHECK itself only
            # appears once its job starts, after the Quickshell builds). A push made with the workflow
            # token leaves a run that waits for approval (action_required) and never starts: not counted.
  gh api "repos/$REPO/actions/workflows/upstream-apt-release.yml/runs?head_sha=$sha&per_page=20" \
    -q '[.workflow_runs[] | select(.conclusion != "action_required")] | length'
}

if [[ "$(runs)" == 0 ]]; then
  echo "dispatching upstream-apt-release.yml on $ref ($sha) for the required check $CHECK"
  gh workflow run upstream-apt-release.yml --repo "$REPO" --ref "$ref"
fi
for ((i = 0; i < WAIT_MIN * 2; i++)); do
  c="$(state)" || c=""          # GitHub did not answer: ask again, that is not a failed check
  case "$c" in
    success) break ;;
    "") sleep 30 ;;
    *) gh pr comment "$PR" --repo "$REPO" --body "The required check \`$CHECK\` ended with \`$c\` on $sha: not merged. Fix it and run the pipeline again (Actions -> Security backports)."
       echo "$CHECK: $c" >&2; exit 1 ;;
  esac
done
[[ "$(state)" == success ]] || { echo "$CHECK did not finish within $WAIT_MIN minutes" >&2; exit 1; }

# GitHub does not count the check of a dispatched run towards the pull request, although it ran on this
# very commit. Report that result on the commit, linked to the job, under the name the rule asks for.
# Only reached when the real check passed on $sha.
url="$(gh api "repos/$REPO/commits/$sha/check-runs?check_name=$CHECK&per_page=50" \
  -q '[.check_runs[] | select(.status == "completed")] | sort_by(.completed_at) | last | select(.conclusion == "success") | .details_url')"
[[ -n "$url" ]] || { echo "no passed $CHECK on $sha" >&2; exit 1; }
gh api -X POST "repos/$REPO/statuses/$sha" -f state=success -f context="$CHECK" -f target_url="$url" \
  -f description="Passed on this commit in a run started by the backport pipeline" -q '.context + ": " + .state'

# --match-head-commit: never merge a commit other than the one that was checked. GitHub needs a moment
# to take the status into account.
merged=no
for _ in 1 2 3 4 5 6; do
  if gh pr merge "$PR" --repo "$REPO" --squash --delete-branch --match-head-commit "$sha"; then merged=yes; break; fi
  sleep 10
done
[[ "$merged" == yes ]] || { echo "GitHub refused the merge of $sha" >&2; exit 1; }
gh workflow run security-backports.yml --repo "$REPO" --ref "$DEFAULT_BRANCH" -f publish=true
