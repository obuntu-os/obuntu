# Obuntu security backports

Ubuntu ships some universe-package security fixes only in Ubuntu Pro. Obuntu rebuilds those
packages itself and serves them from its own signed APT suite (`resolute-security-backports`
on obuntu.dev). No Ubuntu Pro account is involved.

## Recipe kinds (`recipes/<source>.json`)

| kind | what it is | used when |
|---|---|---|
| `patch` | Ubuntu's source plus pinned fix patches (Debian's security patches, or upstream fix commits) | the fix is a few commits that apply cleanly (libass, mpv, srt) |
| `point-release` (origin `upstream`) | Ubuntu's packaging (`debian/`) around the fixed upstream release of the **same branch** (same SONAMEs), pinned by sha256 | upstream fixed it by cutting a release (mbedTLS 3.6.x) |
| `point-release` (origin `debian`, "debian-rebuild") | **Debian's own source package** (its `debian/`, its test data, every orig component) for the fixed release, pinned by the `.dsc` sha256, rebuilt for 26.04 with only the version changed | Debian already ships the fixed release (Tesseract 5.5.4). Ubuntu's packaging is deliberately not mixed with Debian's tarball: its tests and build steps expect the files Ubuntu's own source has |

Route order (`routes.py`, used by `draft-recipe.py --kind auto`): Debian already ships a release
that fixes every CVE (use Debian's orig tarball) -> the upstream point release of the same branch
-> hand-ported patches. Evidence per CVE: Debian security tracker fixed version, upstream release
notes, the CVE text, fix commits found in the release. A CVE without evidence is listed in
`evidence.uncovered_cves`; such a recipe cannot be approved. Packages are only configured for the
point-release route in `upstreams.json` (branch regex = the only versions Obuntu may move to).

## Partial backports and hand-ported patches

A notice is only claimed when every one of its CVEs has a fix. If a later notice has a CVE with no
known fix, `draft-recipe.py` covers the oldest fully fixed notices only (`version_scheme: partial`):
the version is `<ESM version>+obuntuN` (`obvers.py make ESM N partial`), above that notice's Pro fix
and below the next one's, and `obvers.py check ... partial` proves it. A patch that needs a small,
context-only port lives in `patches/<source>/` and is named with `path` + `ported_from` in the recipe.

## Gates a point-release must pass (`build-in-container.sh`, clean ubuntu:26.04 container)

1. the new tarball matches the sha256 in the recipe;
2. every Ubuntu patch still applies with fuzz 0 after the ones the release already contains
   (`drop_patches`) are removed;
3. the package's own test suite runs and passes (`tests: run`; `none` needs a written reason);
4. **ABI**: for every shared library Ubuntu ships, the SONAME is unchanged and no exported symbol
   is missing compared with Ubuntu's own binary (`pointrelease.py abi`). The one exception is an
   explicit, reviewed `abi_allow_removed` entry in the recipe (`library`, `symbol`, `reason`) for a
   symbol that was never public API (or `symbol_regex` + `namespace` for a C++ library: each match is checked after
   demangling, by the class it belongs to): it is accepted only if no header of Ubuntu's `-dev` package
   names the symbol or class, it is listed in the report and the pull request, and a recipe with such an
   entry never approves itself, whatever the policy says. Any other removed symbol still refuses
   the build;
5. the allow-list covers every sibling that needs ours at an exact version (`pointrelease.py closure`);
6. smoke test: install over Ubuntu's, every `.so` resolves.

The result is written to `BACKPORT-REPORT.txt` next to the packages.

## Why the suite is safe for everyone

* Only the binaries named in an **approved** recipe are installable (`make-pin.py` writes the APT
  pin: everything else in the suite has priority 1). `status` stays `trial` until a person reads the
  patches/evidence and sets `approved` + `approved_by`.
* `patch` backports: version = Ubuntu's Pro (ESM) version with `esm` -> `obuntu` (above the Pro
  fix, below any later Ubuntu update). `point-release`: `<upstream>-0~obuntuN`: above the Pro fix,
  below *any* distro build of that same upstream, so Ubuntu's or Debian's own package replaces
  ours as soon as it exists.
* CI builds in a throwaway container, publishing waits for a reviewer on the `security-backports`
  environment, the suite is signed with the Obuntu archive key, and the updater only enables it once
  it is published and signed (`obuntu-security backports auto`).

## Commands

    draft-recipe.py SOURCE --kind auto|patch|point-release [--status status.json] --out recipes/SOURCE.json
    build-backport.sh recipes/SOURCE.json [out-dir]     # container build + gates
    make-pin.py                                         # after approving
    tools_tests.py                                      # offline tests of the tooling

## Automatic pipeline

New notices are drafted, built, gated and turned into pull requests by the daily workflow; see
`docs/SECURITY-BACKPORTS-PIPELINE.md` (what happens, the approval policy `policy.json`, how to turn it off).
