# Code Signing Policy

When SignPath signing is enabled for a release, free code signing for Obuntu Windows binaries is provided by [SignPath.io](https://signpath.io), certificate by [SignPath Foundation](https://signpath.org).

## Scope

This policy applies to official release artefacts published from the public [obuntu-os/obuntu](https://github.com/obuntu-os/obuntu) repository:

- `Try-Obuntu-Windows-x64.exe` — native Windows x64 launcher for the Obuntu local VM (WHPX + QEMU) and Obuntu WSL2 environment
- `Try-Obuntu-Windows-x64.msix` — Microsoft Store MSIX package (signed directly by Microsoft Store on publication)

## Team Roles

- **Committers & Reviewers:** Project maintainers listed in the [obuntu-os/obuntu](https://github.com/obuntu-os/obuntu) repository (`Jordan-Hall`)
- **Approvers:** Repository owner (`Jordan-Hall`), protected by GitHub and SignPath Multi-Factor Authentication (MFA)

## Build Integrity

- Signing runs only when the SignPath organisation is configured for the build; otherwise the Windows EXE is published unsigned. Check the file's digital signature before running it.
- All Windows binaries are compiled exclusively on official **GitHub-hosted runners** (`windows-latest`) from the public `master` branch or signed release tags (`v*`) via [`.github/workflows/build-try-apps.yml`](../.github/workflows/build-try-apps.yml).
- No local developer builds are submitted for signing.
- Every release publishes verifiable `SHA256SUMS-try-apps` checksums alongside the binaries.

## Privacy Policy

Obuntu and the Try Obuntu launchers collect **zero telemetry, zero analytics, and zero crash reports**.

- The Windows launcher connects to GitHub Releases (`github.com/obuntu-os/obuntu`) and `raw.githubusercontent.com` to download the Obuntu ISO, scripts or overlay, `assets.obuntu.dev`, Microsoft's Windows Package Manager (`winget`) if QEMU needs installing, and Canonical's official Ubuntu release mirror (`releases.ubuntu.com`) when setting up Obuntu in WSL2. Inside WSL2, setup also reaches `obuntu.dev` and the Ubuntu package archive.
- No personal data, device identifiers, or usage metrics are transmitted to Obuntu maintainers or third-party analytics services.
