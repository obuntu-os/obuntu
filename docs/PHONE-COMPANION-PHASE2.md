# Phone companion, phase 2 (plan only): system password prompts on the phone

Goal: when the desktop asks for the **administrator password** (polkit: installing a package from the panel,
changing a system setting, `pkexec`), let the owner answer from the paired phone. Nothing here is built. Phase 1
(notifications, approval and password cards for Obuntu's own AI cards) must prove itself on a real phone first.

## Where prompts come from today

* **polkit** prompts are drawn by the session's polkit authentication agent (`hyprpolkitagent`). One agent per session.
  The agent calls `polkit-agent-helper-1` (setuid root) which talks to PAM; the agent only supplies the typed text.
* `sudo` in a terminal uses the tty, not polkit. Out of scope here (a `SUDO_ASKPASS` helper is a possible phase 3).

## Design

1. **Obuntu polkit agent** (`obuntu-polkit-agent`, per-user systemd unit) using libpolkit-agent
   (`PolkitAgent.Listener`, registered at session start; `hyprpolkitagent` is stopped while ours runs and restarted by
   systemd if ours exits, so a prompt can always be answered at the desk).
2. It shows the same local prompt as today (the shell's password prompt, which keeps the "prompt always on top" behaviour of
   popup-dismiss), and, if the phone companion is on and phone prompts are allowed, **also** offers it to the phone as a new
   card kind `system-auth`: action description (`message`), the polkit action id, **the program that asked** (from
   polkit's `details`/caller pid, shown as a plain name), and the account being authenticated.
3. The password path, so it is never stored: phone browser encrypts it (the phase 1 ECDH + AES-GCM scheme, bound to the
   card id and **the action id**) → the companion server decrypts into a **C buffer via `ctypes` (not a Python `str`)** →
   `polkit_agent_session_response()` writes it to the helper's stdin pipe → the buffer is zeroed at once. The password is in
   our memory for milliseconds and never in a file, argument, environment, log or the audit record. A PAM failure goes back
   as "wrong password" (the helper allows its usual retries). The first answer (desk or phone) wins and cancels the other
   prompt (`polkit_agent_session_cancel`).
4. **Never a blind approve**: the phone cannot "approve" a polkit prompt without a password; the phone is just a keyboard.

## Risks and how each is handled

| Risk | Handling |
|---|---|
| A stolen unlocked phone becomes a root-password keyboard | Separate switch **Allow system password prompts from phones** (default off, per phone, shown in the device list), in addition to phase 1's on/off; organisation key `allow_phone_polkit` (default false); a phone must be paired for 24 hours before it counts; each prompt needs the phone's own screen lock (WebAuthn user-verification with a platform authenticator) before the password field appears |
| A fake prompt tricks the owner (a program that triggers `pkexec` with a misleading message) | Show the **real** requester (program path and action id) next to polkit's message; high-risk action ids (disk encryption, user and group management, polkit rules, the Obuntu enterprise tooling, `org.freedesktop.policykit.exec` for an unknown program) are **never** offered to a phone, only at the desk |
| Replay or relay of a phone's answer | Card nonce + action cookie are one-use; the ciphertext's AAD includes card id + action id + cookie; 60 s lifetime; one prompt at a time |
| Password lingers in memory | `ctypes` buffer, zeroed after `session_response`; no Python `str`; `PR_SET_DUMPABLE=0`, no core dumps (as the secret broker); the agent process is separate from the phone server (the server hands over only ciphertext on a 0600 socket) |
| The agent is a high-value target (one per session) | Small, no network code of its own (the phone server is a separate unit); AppArmor profile; unit hardening as `obuntu-phone.service`; fail-safe: if it dies, systemd restarts `hyprpolkitagent` |
| Locked screen | Prompts do not appear while locked; a pending phone prompt is cancelled when the session locks |
| Brute-forcing from the phone | Same limits as the desk (PAM's own delay/lockout via the helper) plus a per-phone 3 attempts / minute |
| Notification leakage | The phone shows polkit's message after the Ask-AI redaction; the password is never in a notification |

## Safe rollout

1. **2a: mirror only.** The phone shows "Authentication needed: <action>, asked by <program>" with a **Cancel** button (can only
   cancel). No password flows. Ship behind Experimental; real-phone test.
2. **2b: password entry** for an allow-list of low-risk action ids (package install/update from Obuntu's panels, network
   and printer settings), off by default, org-policy gated, VM-tested with a synthetic action (`pkexec true` in a throwaway VM
   with a test-only polkit rule file) and a leak scan like `phone_e2e.py` (files, journal, argv/environ).
3. **2c: widen** only after 2b runs for a release with no incident; review the allow-list with the Cyber Essentials Plus notes.
4. Kill switch at every stage: `obuntu-phone off`, the policy key, or removing the phone, each effective at the next prompt.

## Tests to write with it

Unit: the allow-list, the AAD binding, expiry, first-answer-wins, "phone prompts" switch/policy off. VM: a real `pkexec`
prompt answered from the second-namespace stand-in phone, the password absent from everything, and a denied high-risk action id.
