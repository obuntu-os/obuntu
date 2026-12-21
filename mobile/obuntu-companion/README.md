# Obuntu Companion — Native Mobile Apps (Android & iOS)

Native Android (Kotlin + Jetpack Compose + Material 3) and iOS (Swift 5.9+ + SwiftUI) companion apps for Obuntu.
They connect directly to `obuntu-phone.service` over your local network or Tailscale mesh with real-time Server-Sent Events (`GET /api/events`) so permission approvals, USB device prompts, `sudo -A` prompts, and polkit root password prompts wake your phone instantaneously with zero polling delay.

## Architecture

```text
Obuntu Desktop
 ├─ Approval / Access / Password cards (cards.py Desk)
 └─ polkit / sudo -A / USBGuard (PermissionBus over 0600 perm.sock)
         │
         ▼
obuntu-phone.service (overlay/usr/local/lib/obuntu/companion/server.py)
 ├─ GET  /api/events       (authenticated real-time SSE push stream)
 ├─ GET  /api/native-info  (TLS leaf cert / SPKI SHA-256 pin + capabilities)
 ├─ GET  /api/cards        (backwards-compatible polling endpoint)
 ├─ POST /api/answer       (signed approve / deny / abort)
 └─ POST /api/password     (E2E encrypted password; forwarded unopened for system-auth)
         │  HTTPS (TLS 1.2+ direct leaf/SPKI pin, LAN or Tailscale only)
         ▼
Native Companion App (Android Kotlin / iOS Swift)
 ├─ Direct TLS certificate SHA-256 / SPKI pinning (no manual CA import or .mobileconfig)
 ├─ Non-extractable P-256 signing key (AndroidKeyStore / iOS Secure Enclave)
 ├─ BiometricPrompt / Face ID & Touch ID gate for root, USB, and password prompts
 └─ Interactive native notifications with Approve / Deny / Authenticate actions
```

## Security Guarantees

- **Zero telemetry, zero cloud relay**: No FCM, no APNs broker, no analytics, no third-party servers. Every byte stays on your private LAN or Tailscale tailnet.
- **Direct TLS pinning**: Native apps verify the laptop's leaf certificate SHA-256, SPKI SHA-256, or P-256 identity key directly—no manual Android CA import and no iOS `.mobileconfig` profile required.
- **Mutual cryptographic identity**: Every phone request is signed with a non-extractable hardware-backed P-256 key (`X-Sig`), and every server response (including the `GET /api/events` handshake) is verified against the laptop's pinned P-256 identity key (`X-Srv-Sig`).
- **2FA QR Pairing**: Supports both `obp1://pair?...` and existing `https://<host>:<port>/pair#t=...&k=...` QR codes, verified by the 128-bit identity fingerprint (`k`) plus the laptop user's PAM-verified login password encrypted end-to-end.
- **AAD-bound E2E password encryption**: Passwords for pairing, secret cards, and `system-auth` (polkit / `sudo -A`) are encrypted with ephemeral ECDH P-256 + HKDF-SHA256 (`obuntu-phone/pw/v1|<aad>`) + AES-256-GCM bound to the prompt's `card.id` (`bind_id(nonce, action_id, polkit_cookie)`). Plaintext buffers are cleared immediately after encryption and never stored on the phone.
- **Biometric & tap-jacking protection**: `BiometricPrompt` (Android) and `LAContext` Face ID / Touch ID (iOS) gate sensitive root/USB/password submissions, alongside a 900 ms anti-tapjacking unlock delay on newly arriving cards.

## Protocol & Test Vectors

- Full wire specification: [`PROTOCOL.md`](./PROTOCOL.md)
- Deterministic cross-platform cryptographic test vectors: [`test-vectors.json`](./test-vectors.json)
- Verify test vectors against Python `companion/core.py` and the live SSE server:
  ```bash
  (cd overlay/usr/local/lib/obuntu && python3 -m unittest -q companion.native_app_tests companion.companion_tests)
  ```

---

## Building & Installing on Android

### Prerequisites
- Android Studio Ladybug+ (or Android SDK 35 + JDK 17 + Gradle 8.9+)
- Android 8.0+ (API 26+) device on the same LAN or Tailscale tailnet as your Obuntu computer

### Build APK
```bash
cd mobile/obuntu-companion/android

# Run JVM cryptographic test-vector unit tests
gradle :app:testDebugUnitTest

# Build debug APK
gradle :app:assembleDebug
# Output: app/build/outputs/apk/debug/app-debug.apk
# Debug builds are signed with the fixed, public key in app/debug.keystore (password "android"),
# so a newer test build installs over an older one and the phone stays paired.
# Never use that key for a release.

# Or build release APK (configure your keystore signingConfig in app/build.gradle.kts)
gradle :app:assembleRelease
```

### Install via USB or Wireless ADB
```bash
# USB ADB
adb install -r app/build/outputs/apk/debug/app-debug.apk

# Wireless ADB (Android 11+: Developer options -> Wireless debugging)
adb pair <phone-lan-ip>:<pair-port>
adb connect <phone-lan-ip>:<connect-port>
adb install -r app/build/outputs/apk/debug/app-debug.apk
```

---

## Building & Installing on iOS

### Prerequisites
- macOS with Xcode 15.4+ (Swift 5.9+, iOS 16.0+ deployment target)
- [XcodeGen](https://github.com/yonaskolb/XcodeGen) (`brew install xcodegen`)

### Run Core Crypto Tests via SwiftPM
```bash
cd mobile/obuntu-companion/ios
swift test
```

### Generate Xcode Project & Build for iPhone / iPad
```bash
cd mobile/obuntu-companion/ios
xcodegen generate
open ObuntuCompanion.xcodeproj
```
1. Select the **ObuntuCompanion** target → **Signing & Capabilities** → choose your Apple Development Team.
2. Connect your iPhone or iPad and press **Run (`⌘R`)** to install.
3. On Obuntu, open **Super+Space → Connect → Phone companion → Pair a phone** and scan/paste the pairing QR code.

---

## CI Builds & GitHub Release Artifacts

The GitHub Actions workflow [`.github/workflows/build-phone-companion.yml`](../../.github/workflows/build-phone-companion.yml) automatically builds, tests, and packages both native companion apps on pushes to `master`, pull requests touching `mobile/obuntu-companion/**`, version tags (`v*`), and manual `workflow_dispatch` runs:

- **Android (`obuntu-companion-android`)**:
  - Runs JVM cryptographic test-vector unit tests (`:app:testDebugUnitTest`) and builds `:app:assembleDebug` + `:app:assembleRelease`.
  - Produces `Obuntu-Companion-debug.apk`, `Obuntu-Companion-release-unsigned.apk` (or signed `Obuntu-Companion-release.apk` when signing secrets are configured), and `SHA256SUMS`.
- **iOS (`obuntu-companion-ios`)**:
  - Runs SwiftPM cryptographic test-vector unit tests (`swift test`), generates `ObuntuCompanion.xcodeproj` via XcodeGen, compiles an unsigned Release `iphoneos` bundle, and packages `Obuntu-Companion-iOS-unsigned.ipa` (for re-signing with your Apple Development Team via Xcode / AltStore / SideStore) plus `SHA256SUMS`.
- **Tagged Releases (`v*`)**:
  - Automatically attaches the Android APKs, unsigned iOS IPA, and combined `SHA256SUMS-phone-companion` to the corresponding GitHub Release.

### Optional Android Release Signing Secrets

Release signing is safely skipped on pull requests and when secrets are unset. To publish a signed `Obuntu-Companion-release.apk` on `master` pushes and `v*` releases, configure these repository secrets in GitHub Actions:

| Secret | Description |
|---|---|
| `ANDROID_KEYSTORE_BASE64` | Base64-encoded PKCS#12 / JKS release keystore (`base64 -w0 release.keystore`) |
| `ANDROID_KEYSTORE_PASSWORD` | Keystore password |
| `ANDROID_KEY_ALIAS` | Signing key alias inside the keystore |
| `ANDROID_KEY_PASSWORD` | Password for the signing key alias |
