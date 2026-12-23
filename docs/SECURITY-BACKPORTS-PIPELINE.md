# Security backports pipeline

> **Status: Tested** (2026-12-17). The decision logic passes `tests/test-security-backports.sh`, and a signed
> repository built by the pipeline was verified in the practice VM. The default still only lets one kind of backport
> approve itself; the scheduled workflow's first live runs on GitHub remain the real-world check.

Ubuntu ships some universe-package security fixes only in Ubuntu Pro. Obuntu rebuilds those
packages and serves them from its own signed APT suite, without Ubuntu Pro
(see `scripts/security-backports/README.md` for the recipe kinds and build gates). This page is
about how that happens **automatically** when a new notice appears.

## What happens, step by step

Every day (and on demand: Actions -> Security backports -> Run workflow):

1. **watch** finds Pro-only notices for packages an Obuntu install contains (`status.json`). The upstream
   fixes come from Debian's security tracker, Ubuntu's public CVE tracker (`Patches_<source>`, or links to
   the project's own repository) and `known-fixes.json` (fixes a person found that neither lists). Then
   `pipeline.py progress` records per notice what Obuntu is doing about it (`obuntu_progress`:
   published, publishing, in-review, queued, build-failed, no-route, blocked, newer-release-only,
   no-public-fix, with a plain note). `obuntu-security backports status`, obuntu-diag (VS-01) and the
   Security Center show it, so nobody is promised a backport that cannot be built yet.
2. **plan** (`pipeline.py plan`) picks the packages that need work: a new notice, a recipe older
   than the newest notice, a partial backport for which a missing fix has become known, or a trial
   recipe nobody has built yet. One open pull request per package, at most `max_new_per_run` per
   day. A package with no route is left alone until a newer notice arrives **or a fix commit for
   one of its CVEs becomes known** (the stuck marker is `<package>:<newest esm>:<CVEs with a known fix>`,
   `pipeline.py fingerprint`). A partial backport is not redrafted while nothing changed.
3. **draft** (`draft-recipe.py --kind auto`) chooses the route and records the evidence per CVE:
   Debian's fixed release (`debian-rebuild`: Debian's own source package rebuilt as it is, so its
   build steps and test data come with it) > the upstream point release of the same branch with
   Ubuntu's packaging > fix patches. A release that is not shown to fix every CVE can never be
   approved, so then the fix patches are used instead when they cover at least the oldest notice.
   Fix patches are fetched as real patches (gitweb `/patch/<sha>`, cgit `/patch/?id=`), anything that
   is not a unified diff (an HTML page, a bot check) is refused, and the same fix cherry-picked to two
   branches is used once.
   **Partial backports:** a notice is only claimed when every one of its CVEs has a fix. When a later
   notice has a CVE without a known fix, the recipe covers the oldest fully fixed notices
   (`version_scheme: partial`, `evidence.partial`) and is versioned `<ESM version>+obuntuN`, which
   sorts above that notice's Pro fix but **below the next notice's**, so `obuntu-security vulns`,
   the Security Center and scanners keep reporting what is still open. (The normal scheme,
   `esm` -> `obuntu`, sorts above every later ESM version, so it is only used when all notices are fixed.)
   No route (not even the oldest notice is covered): one issue ("No automatic backport route"), no pull request.
4. **build** runs `build-backport.sh` in a clean `ubuntu:26.04` container. The gates are:

   | gate | meaning |
   |---|---|
   | `patches` | every Ubuntu and recipe patch applies with fuzz 0 |
   | `build` | the package builds |
   | `tests` | the package's own test suite ran and passed |
   | `closure` | the allow-list covers every sibling needed at the exact same version |
   | `abi` | shared libraries keep their SONAME and lose no exported symbol compared with Ubuntu's binary (only an internal symbol the recipe lists with a reason, and no public header names, is accepted; such a recipe always waits for the owner) |
   | `smoke` | installs over Ubuntu's package, versions are right, every `.so` resolves |

   A failed gate: one issue ("Automatic backport build failed"), nothing approved or published.
5. **pull request** `backport/<package>`: the recipe (gate results recorded in its `evidence`),
   and a description with the route, CVEs, evidence, gate table and what happens next.
6. **decision** (`pipeline.py evaluate`, rules from `policy.json` on the **default branch**):
   * every gate passed **and** the route is in `auto_approve_routes` **and** every CVE is shown
     fixed **and** nothing needs a person's eye -> the recipe is approved with
     `approved_by: "policy:auto-approve (<route>)"`, the pull request is merged and the package is
     published (`publish-auto`, environment `security-backports-auto`);
   * anything else -> the pull request waits. The owner reads the evidence and adds the label
     **`approve-backport`** (people with write access only). The label approves the evidence, it can
     never override a failed gate. The recipe is then approved as `owner via PR #N`, merged and
     published (`publish`, environment `security-backports`, which can also require a reviewer).
7. **publish** builds the approved recipes that are not in the live suite yet, uploads them to the
   `security-backports` release, and the APT repository build signs them into
   `resolute-security-backports` with the Obuntu archive key. Machines pick them up through the
   updater (`obuntu-security backports auto` turns the suite on once it is published and signed).
8. **retire**, daily: when Ubuntu's own archive (release, security or updates pocket) has a
   version at least as new as ours, the recipe is set to `status: retired` (file and history kept),
   dropped from the APT allow-list, its packages are pruned from the release, and the suite is
   rebuilt. Our versions are always below any Ubuntu build of the same fix, so apt already prefers
   Ubuntu's package before this happens; retiring just stops serving ours.

Notifications are pull requests and issues only. Nothing is sent anywhere else.

## Safe by default

* Default policy (`scripts/security-backports/policy.json`): only `debian-rebuild` (Debian's fixed
  release plus Ubuntu's packaging) can approve itself. Upstream point releases, patches and
  anything partly unproven (CVEs without evidence, Ubuntu patches only partly in the new release,
  feature releases, tests that did not run) wait for the owner.
* The policy is read from the default branch, so a pull request cannot loosen the rules it is
  judged by. A missing or unreadable `policy.json` means nothing auto-approves.
* A pipeline pull request may only change `recipes/<package>.json`, a hand-ported patch under `patches/<package>/` and the generated APT pin
  (`pipeline.py files-ok`); the owner-approval workflow runs the default branch's scripts on the
  pull request's files, never the pull request's own scripts.
* Only binaries named in an approved recipe are installable (APT pin priority 1 for everything
  else in the suite); versions stay below any later Ubuntu build; CI builds in a throwaway
  container; the suite is signed with the Obuntu archive key.

## Hand-ported patches

When an upstream fix does not apply to Ubuntu's older source only because of unchanged context,
the ported patch is kept in `scripts/security-backports/patches/<package>/` and the recipe names it
with `path` (still pinned by sha256) and `ported_from` (the upstream URL, its sha256 and what was
changed). Such a recipe is route `hand-patch` and always waits for the owner.

## Known blocked packages (accepted risk)

A package named in `policy.json` under `blocked` is not built again until the entry is removed.
An entry can also be `{"routes": ["debian-rebuild", "upstream-point-release"], "reason": ...}`:
then only those routes are blocked and the pipeline tries the fix-patch route (on Ubuntu's own
source, so the ABI does not change).

* **Tesseract**, release routes only: Debian's 5.5.4 `libtesseract.so.5` exports 22 symbols fewer than
  Ubuntu's 5.5.0 whose classes the installed `libtesseract-dev` headers name (for example `BlamerBundle`,
  `ColPartition`), so the ABI gate refuses it (owner decision 2026-12-16). Since 2026-12-21 the fixes are
  patches on Ubuntu's own 5.5.0, which keeps the ABI; new notices go through the fix-patch route.
* **python-pip**, whole package (accepted risk for now, 2026-12-21, issue #144): most of its CVEs are in the
  libraries pip bundles, and those fixes do not port to Ubuntu's 25.1. Debian's 26.3 would fix all of them, but
  it upgrades the system pip from 25 to 26 and its build runs no tests.

## How to turn things off

| to stop | do |
|---|---|
| automatic approval, keep the pull requests | set `"auto_approve_routes": []` (or `"enabled": false`) in `scripts/security-backports/policy.json` on the default branch |
| automatic publishing of policy-approved recipes | give the `security-backports-auto` environment a required reviewer |
| the whole pipeline (plan, build, retire, owner approval) | set the repository variable `BACKPORTS_PIPELINE` to `off` |
| automatic retirement only | `"auto_retire": false` in `policy.json` |
| allow another route to approve itself | add it to `auto_approve_routes` (known routes: `debian-rebuild`, `debian-patch`, `upstream-point-release`, `upstream-patch`, `hand-patch`) |

## One-time repository setup

* Settings -> Actions -> General: "Allow GitHub Actions to create and approve pull requests".
* master requires `verify-and-package` (upstream-apt-release.yml). Pull requests and pushes made
  with the workflow token start no other workflows, so the pipeline merges through
  `merge-when-verified.sh`: it dispatches that workflow on the backport branch (its deploy jobs only
  run on master), waits for the check on the exact commit, reports its result on that commit (GitHub
  does not count a dispatched run towards a pull request by itself), then merges it (`--match-head-commit`)
  and asks for the publish run. A failed check leaves the pull request open with a comment.
  Repository auto-merge is not needed.
* Environments: `security-backports` (required reviewer, for owner-approved recipes) and
  `security-backports-auto` (no reviewer, for policy-approved ones).

## Files

| file | job |
|---|---|
| `.github/workflows/security-backports.yml` | watch, plan, build, retire, select, publish, publish-auto |
| `.github/workflows/security-backports-label.yml` | the `approve-backport` label: only starts the approval on the default branch (GitHub blocks `pull_request_target` on public repositories) |
| `.github/workflows/security-backports-approve.yml`, `scripts/security-backports/check-approval.sh` | the approval: who added the label, approve, merge, publish. Can be started by hand with the pull request number |
| `scripts/security-backports/merge-when-verified.sh` | every pipeline merge: master's required check on the exact commit first |
| `scripts/security-backports/pipeline.py` | every decision (plan, evaluate, body, owner-approve, retire, unpublished, files-ok), tested by `pipeline_tests.py` |
| `scripts/security-backports/policy.json` | which routes may approve themselves |
| `scripts/security-backports/routes.py`, `upstreams.json`, `draft-recipe.py` | route choice and evidence |
| `scripts/security-backports/build-backport.sh`, `build-in-container.sh` | the build and the gates (`gates.tsv`) |
