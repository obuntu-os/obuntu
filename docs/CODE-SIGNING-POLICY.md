# Code Signing Policy

Free code signing for Obuntu Windows binaries is provided by [SignPath.io](https://signpath.io), certificate by [SignPath Foundation](https://signpath.org).

## Scope

This policy applies to official release artefacts published from the public [Jordan-Hall/obuntu](https://github.com/Jordan-Hall/obuntu) repository:

- `Try-Obuntu-Windows-x64.exe` — native Windows x64 launcher for the Obuntu local VM (WHPX + QEMU) and Obuntu WSL2 environment
- `Try-Obuntu-Windows-x64.msix` — Microsoft Store MSIX package (signed directly by Microsoft Store on publication)

## Team Roles

- **Committers & Reviewers:** Project maintainers listed in the [Jordan-Hall/obuntu](https://github.com/Jordan-Hall/obuntu) repository (`Jordan-Hall`)
- **Approvers:** Repository owner (`Jordan-Hall`), protected by GitHub and SignPath Multi-Factor Authentication (MFA)

## Build Integrity

- All signed Windows binaries are compiled exclusively on official **GitHub-hosted runners** (`windows-latest`) from the public `master` branch or signed release tags (`v*`) via [`.github/workflows/build-try-apps.yml`](../.github/workflows/build-try-apps.yml).
- No local developer builds are submitted for signing.
- Every release publishes verifiable `SHA256SUMS-try-apps` checksums alongside the signed binaries.

## Privacy Policy

Obuntu and the Try Obuntu launchers collect **zero telemetry, zero analytics, and zero crash reports**.

- The Windows launcher connects only to GitHub Releases (`github.com/Jordan-Hall/obuntu`) to download the verified Obuntu ISO or overlay, Microsoft's Windows Package Manager (`winget`) if QEMU needs installing, and Canonical's official Ubuntu release mirror (`releases.ubuntu.com`) when setting up Obuntu in WSL2.
- No personal data, device identifiers, or usage metrics are transmitted to Obuntu maintainers or third-party analytics services.
