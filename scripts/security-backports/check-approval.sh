#!/usr/bin/env bash
# May this backport pull request be approved? Prints its head branch when it may, fails otherwise.
#
#   check-approval.sh <pr-number>        (GH_TOKEN, GITHUB_REPOSITORY)
#
# Trusts only what GitHub says about the pull request, never who started the workflow: it is open,
# comes from a backport/ branch of this repository into the default branch, carries the label
# "approve-backport", and the person who last added that label has write access.
set -euo pipefail
PR="${1:?usage: check-approval.sh <pr-number>}"
REPO="${GITHUB_REPOSITORY:?}"
LABEL=approve-backport
[[ "$PR" =~ ^[0-9]+$ ]] || { echo "not a pull request number: $PR" >&2; exit 1; }
no() { echo "not approved: $*" >&2; exit 1; }

IFS=$'\t' read -r state head_repo ref base default labelled < <(gh api "repos/$REPO/pulls/$PR" -q \
  "[.state, (.head.repo.full_name // \"none\"), .head.ref, .base.ref, .base.repo.default_branch, ([.labels[].name] | index(\"$LABEL\") != null)] | @tsv")
[[ "$state" == open ]] || no "pull request #$PR is $state"
[[ "$head_repo" == "$REPO" ]] || no "it comes from another repository"
[[ "$ref" =~ ^backport/[a-z0-9][a-z0-9+.-]*$ ]] || no "'$ref' is not a backport branch"
[[ "$base" == "$default" ]] || no "its base is '$base', not '$default'"
[[ "$labelled" == true ]] || no "it does not have the label $LABEL"
who="$(gh api --paginate "repos/$REPO/issues/$PR/events" -q ".[] | select(.event == \"labeled\" and .label.name == \"$LABEL\") | .actor.login" | tail -n1)"
[[ -n "$who" ]] || no "cannot tell who added the label"
perm="$(gh api "repos/$REPO/collaborators/$who/permission" -q .permission)" || no "cannot read the permission of the person who added the label"
case "$perm" in admin|maintain|write) ;; *) no "the person who added the label has '$perm' access" ;; esac
echo "$ref"
