# Automated Upstream Release Sync

Obuntu packages and integrates select upstream desktop tools (such as **Flea**, **Gliff**, and **Spacedock**) with strict cryptographic pinning and packaging hygiene. To ensure users never fall behind the upstream creators, `.github/workflows/upstream-sync.yml` and `scripts/upstream-sync.py` automate version detection, digest verification, build/unit-test verification, and pull request creation.

## Tracked Packages

| Obuntu package | Upstream repository | Pin mechanism | Build script / module | Architectures |
|---|---|---|---|---|
| `obuntu-flea` | `thisisgm/flea` | Release tag + SHA-256 digests | `scripts/build-flea-deb.sh` | `amd64`, `arm64` |
| `obuntu-gliff` | `omacom/gliff` | Release tag + resolved git commit SHA | `scripts/build-gliff-deb.sh`, `docker/Dockerfile.gliff` | `amd64` |
| `obuntu-spacedock` | `priard/spacedock` | Release tag + tag tarball SHA-256 (`python-tarball-pin`) | `overlay/usr/local/lib/obuntu/desktop/spacedock.py` | `all` |

> **Note:** `quickshell` already resolves the latest upstream tag automatically during the daily `.github/workflows/upstream-apt-release.yml` run, so it does not require a pin-bump PR.

## End-to-End Flow

1. **Daily Check (or Manual Trigger):**
   `.github/workflows/upstream-sync.yml` runs daily at `05:17 UTC` (`17 5 * * *`) and on `workflow_dispatch` (with optional `package` and `version` inputs).
2. **Release Discovery (`scripts/upstream-sync.py check --json`):**
   Reads the currently pinned version from each build script and queries the GitHub Releases API. Drafts, prereleases (`-rc1`, `-beta.1`, etc.), and non-semver feed tags (such as `update-feed`) are ignored, and versions are compared with strict numeric semver (`v0.10.0 > v0.5.1`).
3. **Cryptographic Pin Update (`scripts/upstream-sync.py update`):**
   - For release-asset packages (`obuntu-flea`): verifies all required architectures (`amd64` and `arm64`) are present, streams each release tarball into a throwaway temporary directory (never extracting or executing downloaded binaries), computes real SHA-256 digests, and cross-checks them against upstream `SHASUMS256.txt` and per-asset `.sha256` files when present.
   - For source-built tag+commit packages (`obuntu-gliff`): dereferences lightweight or annotated git tags to the exact 40-character commit SHA.
   - For Python tarball-pinned integrations (`obuntu-spacedock`): streams the GitHub tag archive (`https://github.com/<repo>/archive/refs/tags/<tag>.tar.gz`) into a throwaway temporary directory without extracting it, computes its exact SHA-256 digest, updates `PINNED_REF` and `PINNED_SHA256`, and validates with `py_compile` and `desktop.spacedock_tests`.
   - Rewrites **only** the pinned version and digest/commit lines atomically, and verifies shell syntax with `bash -n` or Python syntax with `py_compile`.
4. **Real Package Build Smoke Check / Unit Test Verification:**
   Before committing or opening a PR, the workflow runs the actual `.deb` build script (`scripts/build-flea-deb.sh` for both `amd64` and `arm64`, or `scripts/build-gliff-deb.sh` for `amd64`), inspects `dpkg-deb --info`, and verifies every directory inside the `.deb` has strict `0755` (`drwxr-xr-x`) permissions with zero group/other-writable entries. For `obuntu-spacedock`, it runs `python3 -m py_compile`, `desktop.spacedock_tests`, and `tests/test-upstream-sync.py`. Broken upstream releases fail here and **never** open a noisy PR.
5. **Verified PR & Automatic Signed APT Publish:**
   The workflow commits as `Obuntu Bot <security@obuntu.local>` on branch `chore/upstream-<package>-<version>` and opens (or updates) a PR against `master` titled `chore(upstream): bump <package> to <version>` with the upstream release link, verified SHA-256 table, and `dpkg-deb` smoke output.
   Once reviewed and merged, the push to `master` automatically triggers `.github/workflows/upstream-apt-release.yml`, which builds and publishes the newly signed `.deb` to `https://obuntu.dev` APT for all users.

## Safety Guarantees

- **Stdlib-only Python 3:** `scripts/upstream-sync.py` has zero third-party dependencies.
- **No binary execution during sync:** Tarballs are streamed solely to compute SHA-256 hashes; nothing downloaded is executed by the sync tool.
- **No silent downgrades:** Refuses any version older than the current pin unless `--force` is explicitly passed.
- **All architectures required:** Refuses releases missing any supported architecture asset.
- **Strict hash validation:** Every SHA-256 digest must be exactly 64 lowercase hexadecimal characters (`^[0-9a-f]{64}$`), and every git commit SHA must be 40 lowercase hexadecimal characters (`^[0-9a-f]{40}$`).

## Local CLI Usage

```bash
# Check all registered upstream packages (read-only)
python3 scripts/upstream-sync.py check
python3 scripts/upstream-sync.py check --json

# Preview an update without modifying files
python3 scripts/upstream-sync.py update --package obuntu-flea --dry-run --json
python3 scripts/upstream-sync.py update --package obuntu-spacedock --dry-run --json

# Apply an update locally (or pin a specific release tag)
python3 scripts/upstream-sync.py update --package obuntu-flea
python3 scripts/upstream-sync.py update --package obuntu-flea --version v0.5.2
python3 scripts/upstream-sync.py update --package obuntu-spacedock --version v0.13.2

# Run the offline unit test suite
python3 tests/test-upstream-sync.py -v
```

## Adding Another Pinned Upstream Package

1. Add a `PackageSpec` entry to `REGISTRY` in `scripts/upstream-sync.py`.
2. Add a corresponding smoke-build case in `.github/workflows/upstream-sync.yml`.
3. Add a parsing/update test case in `tests/test-upstream-sync.py`.
