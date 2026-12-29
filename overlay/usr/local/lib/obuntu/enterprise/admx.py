"""Windows Group Policy support: ADMX/ADML templates and Registry.pol conversion (Experimental).

Admins with a Windows Group Policy console (or Samba AD / Obuntu Directory plus RSAT) can
  * import `Obuntu.admx` + `en-US/Obuntu.adml` into the PolicyDefinitions store and edit Obuntu settings;
  * hand the resulting `Registry.pol` to `obuntu-policy admx import-pol`, which converts it into an
    ordinary Obuntu policy bundle (JSON) that is then signed and imported like any other.

Nothing here applies anything: the output is an unsigned bundle that `policy.validate()` accepted.

Canonical registry layout (one subkey per section, one value per key):

  HKLM\\Software\\Policies\\Obuntu\\<Section>\\<key>

  bool -> REG_DWORD 0/1          int -> REG_DWORD          list[str] -> REG_MULTI_SZ
  str, enum, url, ssid, hostname, identity -> REG_SZ       pem -> REG_MULTI_SZ (one line per entry)
  table, rules, sources -> REG_SZ holding JSON

Registry.pol is Microsoft's "PReg" format: b"PReg" + version 1 (uint32 LE), then records
`[key;value;type;size;data]` where key/value are NUL-terminated UTF-16LE, type and size are uint32 LE.
"""
from __future__ import annotations

import datetime as dt
import json
import re
import struct
import xml.etree.ElementTree as ET
from typing import NamedTuple

from enterprise import laps
from enterprise import policy as op

PReg_HEADER = b"PReg\x01\x00\x00\x00"
REG_SZ, REG_EXPAND_SZ, REG_BINARY, REG_DWORD, REG_MULTI_SZ, REG_QWORD = 1, 2, 3, 4, 7, 11
TYPE_NAMES = {REG_SZ: "REG_SZ", REG_EXPAND_SZ: "REG_EXPAND_SZ", REG_BINARY: "REG_BINARY", REG_DWORD: "REG_DWORD",
              REG_MULTI_SZ: "REG_MULTI_SZ", REG_QWORD: "REG_QWORD"}
MAX_POL = 4 * 1024 * 1024
BASE_KEY = "Software\\Policies\\Obuntu"
DEL_PREFIX = "**del."          # delete one value
DELVALS = "**delvals."         # delete every value in the key

# Registry subkey name per policy section (case-insensitive on import).
SECTION_NAMES = {"lock": "Lock", "screen": "Screen", "usb": "USB", "firewall": "Firewall", "apt": "Apt", "ai": "AI",
                 "voice": "Voice", "flatpak": "Flatpak", "snap": "Snap", "browser": "Browser",
                 "permissions": "Permissions", "wifi_8021x": "Wifi8021x", "laps": "LAPS"}
# Sections the shipped ADMX template exposes (the others stay in the signed-bundle workflow).
ADMX_SECTIONS = ("lock", "screen", "usb", "firewall", "ai", "voice", "flatpak", "snap", "browser",
                 "permissions", "wifi_8021x", "laps")

NS = "http://schemas.microsoft.com/GroupPolicy/2006/07/PolicyDefinitions"
ADMX_NAMESPACE = "Obuntu.Policies"


class PolEntry(NamedTuple):
    key: str
    value: str
    type: int
    data: object          # str | int | list[str] | bytes


# --------------------------------------------------------------------------- Registry.pol (PReg)


def _utf16z(buf: bytes, pos: int, what: str) -> tuple[str, int]:
    """Read a NUL-terminated UTF-16LE string at pos; returns (text, position after the NUL)."""
    i = pos
    while i + 1 < len(buf):
        if buf[i] == 0 and buf[i + 1] == 0:
            try:
                return buf[pos:i].decode("utf-16-le"), i + 2
            except UnicodeDecodeError:
                raise op.PolicyError(f"Registry.pol: {what} is not valid UTF-16") from None
        i += 2
    raise op.PolicyError(f"Registry.pol is truncated inside a {what}")


def _expect(buf: bytes, pos: int, ch: str) -> int:
    want = ch.encode("utf-16-le")
    if buf[pos:pos + 2] != want:
        raise op.PolicyError(f"Registry.pol is malformed (expected {ch!r} at byte {pos})")
    return pos + 2


def _decode_data(typ: int, raw: bytes):
    if typ in (REG_SZ, REG_EXPAND_SZ):
        return raw.decode("utf-16-le", "replace").split("\x00", 1)[0]
    if typ == REG_DWORD:
        if len(raw) != 4:
            raise op.PolicyError("Registry.pol: REG_DWORD data must be 4 bytes")
        return struct.unpack("<I", raw)[0]
    if typ == REG_QWORD:
        if len(raw) != 8:
            raise op.PolicyError("Registry.pol: REG_QWORD data must be 8 bytes")
        return struct.unpack("<Q", raw)[0]
    if typ == REG_MULTI_SZ:
        parts = raw.decode("utf-16-le", "replace").split("\x00")
        while parts and parts[-1] == "":
            parts.pop()
        return parts
    return bytes(raw)


def parse_registry_pol(data: bytes) -> list[PolEntry]:
    """Parse a Registry.pol (PReg v1) file. Raises PolicyError on a bad header or truncation."""
    if len(data) > MAX_POL:
        raise op.PolicyError("Registry.pol is larger than 4 MiB")
    if len(data) < 8 or data[:4] != b"PReg":
        raise op.PolicyError("not a Registry.pol file (missing PReg header)")
    if data[4:8] != b"\x01\x00\x00\x00":
        raise op.PolicyError(f"unsupported Registry.pol version {struct.unpack('<I', data[4:8])[0]}")
    out: list[PolEntry] = []
    pos = 8
    while pos < len(data):
        pos = _expect(data, pos, "[") if pos + 2 <= len(data) else pos
        key, pos = _utf16z(data, pos, "key name")
        pos = _expect(data, pos, ";")
        value, pos = _utf16z(data, pos, "value name")
        pos = _expect(data, pos, ";")
        if pos + 4 > len(data):
            raise op.PolicyError("Registry.pol is truncated inside a value type")
        typ = struct.unpack("<I", data[pos:pos + 4])[0]
        pos = _expect(data, pos + 4, ";")
        if pos + 4 > len(data):
            raise op.PolicyError("Registry.pol is truncated inside a value size")
        size = struct.unpack("<I", data[pos:pos + 4])[0]
        pos = _expect(data, pos + 4, ";")
        if pos + size + 2 > len(data):
            raise op.PolicyError("Registry.pol is truncated inside value data")
        raw = data[pos:pos + size]
        pos = _expect(data, pos + size, "]")
        out.append(PolEntry(key, value, typ, _decode_data(typ, raw)))
    return out


def _encode_data(e: PolEntry) -> bytes:
    t, d = e.type, e.data
    if t in (REG_SZ, REG_EXPAND_SZ):
        return (str(d) + "\x00").encode("utf-16-le")
    if t == REG_DWORD:
        return struct.pack("<I", int(d))
    if t == REG_QWORD:
        return struct.pack("<Q", int(d))
    if t == REG_MULTI_SZ:
        return ("".join(s + "\x00" for s in d) + "\x00").encode("utf-16-le")
    if isinstance(d, (bytes, bytearray)):
        return bytes(d)
    raise op.PolicyError(f"cannot serialise registry type {t}")


def build_registry_pol(entries) -> bytes:
    """Serialise PolEntry tuples (or (key, value, type, data) tuples) to a Registry.pol file."""
    out = bytearray(PReg_HEADER)
    u = lambda s: s.encode("utf-16-le")                                   # noqa: E731
    for e in entries:
        e = PolEntry(*e)
        raw = _encode_data(e)
        out += (u("[") + u(e.key + "\x00") + u(";") + u(e.value + "\x00") + u(";") + struct.pack("<I", e.type)
                + u(";") + struct.pack("<I", len(raw)) + u(";") + raw + u("]"))
    return bytes(out)


def delete_marker(key: str, value: str | None = None) -> PolEntry:
    """`**del.<value>` (or `**delvals.` for the whole key): Windows writes a single space as REG_SZ."""
    return PolEntry(key, DEL_PREFIX + value if value else DELVALS, REG_SZ, " ")


# --------------------------------------------------------------------------- policy <-> registry


def reg_key(section: str) -> str:
    return f"{BASE_KEY}\\{SECTION_NAMES[section]}"


def reg_type(kind: str) -> int:
    return {"bool": REG_DWORD, "int": REG_DWORD, "list[str]": REG_MULTI_SZ, "pem": REG_MULTI_SZ}.get(kind, REG_SZ)


def policy_to_entries(policy: dict) -> list[PolEntry]:
    """The inverse of pol_to_policy: an Obuntu policy's sections as Registry.pol entries."""
    out = []
    for sec, kinds in op.SCHEMA_KEYS.items():
        for key, val in (policy.get(sec) or {}).items():
            kind = kinds.get(key)
            if kind is None:
                continue
            if kind == "bool":
                data = 1 if val else 0
            elif kind == "pem":
                data = val.replace("\r\n", "\n").strip("\n").split("\n")
            elif kind in ("table", "rules", "sources"):
                data = json.dumps(val, sort_keys=True, separators=(",", ":"))
            else:
                data = val
            out.append(PolEntry(reg_key(sec), key, reg_type(kind), data))
    return out


def _convert(sec: str, key: str, kind: str, e: PolEntry):
    where = f"{sec}.{key}"
    t = e.type
    if kind == "bool":
        if t not in (REG_DWORD, REG_QWORD) or e.data not in (0, 1):
            raise op.PolicyError(f"{where} must be a REG_DWORD of 0 or 1")
        return bool(e.data)
    if kind == "int":
        if t not in (REG_DWORD, REG_QWORD):
            raise op.PolicyError(f"{where} must be a REG_DWORD")
        return int(e.data)
    if kind == "list[str]":
        if t != REG_MULTI_SZ:
            raise op.PolicyError(f"{where} must be a REG_MULTI_SZ")
        return [s for s in e.data if s != ""]
    if kind == "pem":
        if t == REG_MULTI_SZ:
            return "\n".join(e.data) + "\n"
        if t == REG_SZ:
            return e.data.replace("\r\n", "\n")
        raise op.PolicyError(f"{where} must be a REG_MULTI_SZ")
    if t not in (REG_SZ, REG_EXPAND_SZ):
        raise op.PolicyError(f"{where} must be a REG_SZ")
    if kind in ("table", "rules", "sources"):
        try:
            return json.loads(e.data)
        except ValueError:
            raise op.PolicyError(f"{where} must contain JSON") from None
    return e.data


def entries_to_sections(entries) -> tuple[dict, list[str]]:
    """Map PolEntry records to {section: {key: value}} plus human notes about what was skipped."""
    by_section = {v.lower(): k for k, v in SECTION_NAMES.items()}
    base = BASE_KEY.lower() + "\\"
    sections: dict[str, dict] = {}
    notes: list[str] = []
    for e in entries:
        k = e.key.strip("\\").lower()
        if not k.startswith(base):
            notes.append(f"ignored {e.key}\\{e.value} (not under {BASE_KEY})")
            continue
        sec = by_section.get(k[len(base):])
        if sec is None:
            notes.append(f"ignored {e.key}\\{e.value} (unknown Obuntu section)")
            continue
        if e.value.startswith("**"):
            notes.append(f"ignored delete marker {e.value} in {SECTION_NAMES[sec]} (unset means not managed)")
            continue
        keymap = {name.lower(): name for name in op.SCHEMA_KEYS[sec]}
        name = keymap.get(e.value.lower())
        if name is None:
            notes.append(f"ignored unknown setting {SECTION_NAMES[sec]}\\{e.value}")
            continue
        sections.setdefault(sec, {})[name] = _convert(sec, name, op.SCHEMA_KEYS[sec][name], e)
    return sections, notes


def convert_pol(data: bytes, org: str, serial: int = 1, valid_days: int = 365, targets=None,
                now: dt.datetime | None = None) -> tuple[dict, list[str]]:
    """Registry.pol bytes -> (validated Obuntu policy bundle, notes). Raises PolicyError."""
    sections, notes = entries_to_sections(parse_registry_pol(data))
    if not sections:
        raise op.PolicyError("Registry.pol has no Obuntu settings (expected keys under " + BASE_KEY + ")")
    now = (now or dt.datetime.now(dt.timezone.utc)).replace(microsecond=0)
    doc = {"schema": op.SCHEMA, "org": org, "serial": serial, "issued": now.isoformat().replace("+00:00", "Z"),
           "expires": (now + dt.timedelta(days=valid_days)).isoformat().replace("+00:00", "Z")}
    if targets:
        doc["targets"] = list(targets)
    doc.update(sections)
    out, warnings = op.validate(doc, now)
    return out, notes + warnings


def pol_to_policy(data: bytes, org: str, serial: int = 1, valid_days: int = 365, targets=None) -> dict:
    """Registry.pol bytes -> a validated Obuntu policy bundle dict (schema 1), ready to sign."""
    return convert_pol(data, org, serial, valid_days, targets)[0]


# --------------------------------------------------------------------------- ADMX / ADML generation

# (section, key) -> (display name, help text)
TEXT = {
    ("lock", "keys"): ("Locked settings", "Settings (for example ai.mode or screen.*) that users cannot change in the Obuntu panels. One per line."),
    ("screen", "lock_after_seconds"): ("Lock the screen after (seconds)", "Lock the screen after this many idle seconds (30 to 86400)."),
    ("screen", "require_password_on_resume"): ("Require a password on resume", "Ask for the password when the screen is unlocked again."),
    ("usb", "storage"): ("USB storage devices", "Allow, audit or block USB mass-storage devices."),
    ("usb", "allow"): ("Allowed USB devices", "USB devices that stay allowed when storage is blocked, as vendor:product (1050:0407) or vendor:* . One per line."),
    ("firewall", "enabled"): ("Turn the firewall on", "Enable the host firewall. Policy can turn it on, never off."),
    ("firewall", "default_incoming"): ("Default for incoming connections", "What the firewall does with incoming connections that no rule allows."),
    ("firewall", "allow"): ("Allowed incoming connections (JSON)", "JSON list of rules, for example [{\"port\":22,\"proto\":\"tcp\",\"from\":\"10.0.0.0/8\"}]."),
    ("ai", "mode"): ("AI mode", "Where Obuntu AI may run: local only, hybrid, or cloud."),
    ("ai", "allow_cloud_providers"): ("Allow cloud AI providers", "Permit AI requests to leave this computer."),
    ("ai", "approved_cloud_providers"): ("Approved cloud AI providers", "Provider IDs users may choose. One per line."),
    ("ai", "allow_subscriptions"): ("Allow AI subscriptions", "Permit signing in to a personal AI subscription."),
    ("ai", "computer_control"): ("Allow AI computer control", "Permit the AI to operate the desktop."),
    ("ai", "allow_mcp_control"): ("Allow MCP control", "Permit MCP clients to control this computer."),
    ("ai", "allow_remembered_grants"): ("Allow remembered permissions", "Permit \"always allow\" AI permission grants."),
    ("ai", "allow_secret_requests"): ("Allow AI secret requests", "Permit the AI to ask the user for secrets."),
    ("ai", "allow_phone_companion"): ("Allow the phone companion", "Permit pairing a phone as an AI companion."),
    ("ai", "allow_phone_polkit"): ("Allow root and permission prompts on phone", "Permit administrator password, sudo and USB approval prompts on a paired phone."),
    ("ai", "allow_phone_admin_commands"): ("Allow admin commands on phone", "Permit commands run as administrator (pkexec, GUI sudo) to be approved from a paired phone, which shows the exact command first. Off on each phone until the person turns it on."),
    ("ai", "allow_phone_view"): ("Allow seeing the screen on phone", "Permit a paired phone to see and, if the person allows it, use this computer's screen. Chat, mail and password windows are never shown. Off on each phone until the person turns it on."),
    ("ai", "allow_phone_while_locked"): ("Allow phone prompts while screen is locked", "Permit approval and authentication prompts on a paired phone while the computer's screen is locked."),
    ("ai", "phone_require_post_quantum"): ("Require post-quantum phone passwords", "Only accept passwords from a paired phone that are encrypted with the ML-KEM-768 + P-256 post-quantum hybrid."),
    ("ai", "phone_polkit_min_pair_hours"): ("Minimum pairing age for phone root prompts (hours)", "Hours a newly paired phone must wait (0 to 720, e.g. 24) before it can answer administrator password, sudo, or USB prompts."),
    ("ai", "phone_require_webauthn_uv"): ("Require biometric check before phone root passwords", "Require a verified WebAuthn user-verification (UP+UV) assertion on the phone before accepting administrator passwords."),
    ("ai", "allow_cloud_screenshots"): ("Allow screenshots to cloud AI", "Permit screenshots to be sent to a cloud AI provider."),
    ("ai", "cloud_screenshot_block_apps"): ("Apps whose screenshots never go to cloud AI", "Application IDs or window classes (for example org.keepassxc.KeePassXC) whose windows are never sent to a cloud AI provider. One per line."),
    ("ai", "allow_problem_reports"): ("Allow problem reports", "Permit AI-assisted problem reports."),
    ("voice", "cloud_dictation"): ("Allow cloud dictation", "Permit speech to leave this computer for dictation."),
    ("flatpak", "enabled"): ("Allow Flatpak", "Permit installing Flatpak applications."),
    ("flatpak", "allowed_remotes"): ("Allowed Flatpak remotes", "Remote names or https:// URLs. One per line."),
    ("flatpak", "allowed_apps"): ("Allowed Flatpak apps", "Reverse-DNS app IDs such as org.mozilla.firefox (a trailing .* is allowed). One per line."),
    ("flatpak", "remove_unlisted"): ("Remove unlisted Flatpak apps", "Uninstall Flatpak apps that are not in the allowed list."),
    ("snap", "enabled"): ("Allow Snap", "Permit installing Snap packages."),
    ("snap", "allowed_snaps"): ("Allowed Snap packages", "Snap package names. One per line."),
    ("snap", "block_unlisted"): ("Block unlisted Snap packages", "Refuse Snap packages that are not in the allowed list."),
    ("browser", "homepage"): ("Browser home page", "An https:// address used as the home page."),
    ("browser", "chromium_extension_allowlist"): ("Allowed Chromium extensions", "Extension IDs. One per line."),
    ("browser", "firefox_extension_allowlist"): ("Allowed Firefox extensions", "Extension IDs. One per line."),
    ("browser", "block_other_extensions"): ("Block other browser extensions", "Block every extension that is not in an allow list."),
    ("browser", "chromium_policies"): ("Extra Chromium policies (JSON)", "A JSON object of Chromium enterprise policies."),
    ("browser", "firefox_policies"): ("Extra Firefox policies (JSON)", "A JSON object of Firefox enterprise policies."),
    ("permissions", "groups"): ("Role group names (JSON)", "JSON object mapping roles (admin, helpdesk, user) to directory group names, for example {\"admin\":\"Obuntu Admins\",\"helpdesk\":\"Obuntu Helpdesk\"}."),
    ("permissions", "members"): ("Named role members (JSON)", "JSON object mapping admin and helpdesk to local user names, for example {\"admin\":[\"alice\"],\"helpdesk\":[\"hank\"]}."),
    ("permissions", "roles"): ("Per-role capabilities (JSON)", "JSON object setting capabilities and sudo level (full, approved, none) per role, for example {\"helpdesk\":{\"printers\":true,\"ai_computer_use\":false},\"user\":{\"camera\":false,\"usb_storage\":false}}."),
    ("permissions", "helpdesk_actions"): ("Approved helpdesk sudo actions", "Exact privileged action groups allowed for the helpdesk role (diagnostics, updates, network, printers, directory, policy, reboot). One per line."),
    ("permissions", "ssh_login_groups"): ("SSH sign-in groups", "Directory or local groups permitted to sign in over SSH (sshd AllowGroups). One per line."),
    ("permissions", "rdp_login_groups"): ("Remote-desktop sign-in groups", "Directory or local groups permitted to sign in over remote desktop (PAM obuntu-rdp-access). One per line."),
    ("permissions", "ssh_keep_local_admins"): ("Keep local sudo group in SSH AllowGroups", "Keep the local sudo group in sshd AllowGroups so an incorrect directory group name cannot lock administrators out."),
    ("wifi_8021x", "ssid"): ("Wi-Fi network name (SSID)", "The WPA-Enterprise network to configure. Passwords are never part of a policy."),
    ("wifi_8021x", "eap"): ("Wi-Fi EAP method", "Outer authentication method."),
    ("wifi_8021x", "phase2"): ("Wi-Fi inner authentication", "Inner (phase 2) authentication method."),
    ("wifi_8021x", "ca_cert_pem"): ("Wi-Fi server CA certificate (PEM)", "The CA certificate that must sign the RADIUS server. Paste the PEM, one line per line."),
    ("wifi_8021x", "server_name"): ("Wi-Fi server name", "RADIUS server name that must appear in its certificate, such as radius.example.com."),
    ("wifi_8021x", "anonymous_identity"): ("Wi-Fi anonymous identity", "Outer identity, such as anonymous@example.com."),
    ("laps", "enabled"): ("Rotate the local admin password", "Turn on local administrator password rotation (obuntu-laps)."),
    ("laps", "account"): ("Managed local account", "The local account whose password is rotated."),
    ("laps", "rotate_days"): ("Rotation interval (days)", "Rotate the password after this many days (1 to 365)."),
    ("laps", "password_length"): ("Password length", "Length of each generated password."),
    ("laps", "backend"): ("Password storage backend", "Where the rotated password is stored: LDAP directory attribute, Obuntu Directory service, or the local vault."),
    ("laps", "ldap_uri"): ("LDAP server address", "LDAP URI of the directory, such as ldaps://dc.example.com."),
    ("laps", "computer_dn"): ("Computer object DN", "Distinguished name of this computer's directory object."),
    ("laps", "directory_url"): ("Obuntu Directory URL", "An https:// address of the Obuntu Directory service."),
}
SECTION_TITLES = {"lock": "Locked settings", "screen": "Screen", "usb": "USB", "firewall": "Firewall", "ai": "AI",
                  "voice": "Voice", "flatpak": "Flatpak", "snap": "Snap", "browser": "Browser",
                  "permissions": "Roles and permissions",
                  "wifi_8021x": "Enterprise Wi-Fi (802.1X)", "laps": "Local admin password (LAPS)"}
ENUM_LABELS = {"allow": "Allow", "audit": "Audit only", "block": "Block", "deny": "Deny", "reject": "Reject",
               "local": "Local only", "hybrid": "Hybrid", "cloud": "Cloud", "peap": "PEAP", "ttls": "TTLS",
               "mschapv2": "MSCHAPv2", "pap": "PAP", "ldap": "LDAP attribute",
               "directory": "Obuntu Directory", "vault": "Local vault"}
INT_LIMITS = {("screen", "lock_after_seconds"): (30, 86400, 300), ("laps", "rotate_days"): (1, 365, 30),
              ("laps", "password_length"): (laps.MIN_LEN, laps.MAX_LEN, laps.DEFAULT_LEN)}
APPLIES = "Obuntu 26.04 or later"


def _pid(sec: str, key: str) -> str:
    return f"{sec}_{key}"


def _q(tag: str) -> str:
    return f"{{{NS}}}{tag}"


def _el(parent, tag, text=None, **attrs):
    e = ET.SubElement(parent, _q(tag), {k: str(v) for k, v in attrs.items()})
    if text is not None:
        e.text = text
    return e


def _dump(root) -> str:
    ET.register_namespace("", NS)
    ET.indent(root, space="  ")
    return '<?xml version="1.0" encoding="utf-8"?>\n' + ET.tostring(root, encoding="unicode") + "\n"


def generate_admx() -> str:
    root = ET.Element(_q("policyDefinitions"), {"revision": "1.0", "schemaVersion": "1.0"})
    ns = _el(root, "policyNamespaces")
    _el(ns, "target", prefix="obuntu", namespace=ADMX_NAMESPACE)
    _el(root, "resources", minRequiredRevision="1.0")
    so = _el(_el(root, "supportedOn"), "definitions")
    _el(so, "definition", name="SUPPORTED_Obuntu", displayName="$(string.SUPPORTED_Obuntu)")
    cats = _el(root, "categories")
    _el(cats, "category", name="Obuntu", displayName="$(string.Cat_Obuntu)")
    for sec in ADMX_SECTIONS:
        c = _el(cats, "category", name=f"Obuntu_{sec}", displayName=f"$(string.Cat_{sec})")
        _el(c, "parentCategory", ref="Obuntu")
    pols = _el(root, "policies")
    for sec in ADMX_SECTIONS:
        for key, kind in op.SCHEMA_KEYS[sec].items():
            pid = _pid(sec, key)
            attrs = {"name": pid, "class": "Machine", "displayName": f"$(string.{pid})",
                     "explainText": f"$(string.{pid}_Help)", "key": reg_key(sec)}
            if kind == "bool":
                attrs["valueName"] = key
            else:
                attrs["presentation"] = f"$(presentation.{pid})"
            p = _el(pols, "policy", **attrs)
            _el(p, "parentCategory", ref=f"Obuntu_{sec}")
            _el(p, "supportedOn", ref="SUPPORTED_Obuntu")
            if kind == "bool":
                _el(_el(p, "enabledValue"), "decimal", value=1)
                _el(_el(p, "disabledValue"), "decimal", value=0)
                continue
            els = _el(p, "elements")
            if kind == "int":
                lo, hi, _default = INT_LIMITS.get((sec, key), (0, 4294967295, 0))
                _el(els, "decimal", id=key, valueName=key, minValue=lo, maxValue=hi, required="true")
            elif kind == "enum":
                en = _el(els, "enum", id=key, valueName=key, required="true")
                for v in op.ENUMS[(sec, key)]:
                    _el(_el(_el(en, "item", displayName=f"$(string.{pid}_{v})"), "value"), "string", v)
            elif reg_type(kind) == REG_MULTI_SZ:
                _el(els, "multiText", id=key, valueName=key)
            else:
                _el(els, "text", id=key, valueName=key, maxLength=16384 if kind in ("table", "rules", "sources") else 1024)
    return _dump(root)


def generate_adml(lang: str = "en-US") -> str:
    """The display strings for `generate_admx()`. Only English text is shipped; `lang` is informational."""
    root = ET.Element(_q("policyDefinitionResources"), {"revision": "1.0", "schemaVersion": "1.0"})
    _el(root, "displayName", "Obuntu")
    _el(root, "description", "Group Policy settings for Obuntu computers. Imported with obuntu-policy admx import-pol.")
    res = _el(root, "resources")
    st = _el(res, "stringTable")
    strings: dict[str, str] = {"SUPPORTED_Obuntu": APPLIES, "Cat_Obuntu": "Obuntu"}
    pt = _el(res, "presentationTable")
    for sec in ADMX_SECTIONS:
        strings[f"Cat_{sec}"] = SECTION_TITLES[sec]
        for key, kind in op.SCHEMA_KEYS[sec].items():
            pid = _pid(sec, key)
            title, helptext = TEXT[(sec, key)]
            strings[pid] = title
            strings[f"{pid}_Help"] = helptext
            if kind == "bool":
                continue
            pres = _el(pt, "presentation", id=pid)
            if kind == "int":
                lo, hi, default = INT_LIMITS.get((sec, key), (0, 4294967295, 0))
                _el(pres, "decimalTextBox", title, refId=key, defaultValue=default)
            elif kind == "enum":
                for v in op.ENUMS[(sec, key)]:
                    strings[f"{pid}_{v}"] = ENUM_LABELS.get(v, v)
                _el(pres, "dropdownList", title, refId=key, noSort="true", defaultItem=0)
            elif reg_type(kind) == REG_MULTI_SZ:
                _el(pres, "text", title)
                _el(pres, "multiTextBox", refId=key)
            else:
                tb = _el(pres, "textBox", refId=key)
                _el(tb, "label", title)
    for sid, text in strings.items():
        _el(st, "string", text, id=sid)
    return _dump(root)


# --------------------------------------------------------------------------- verification

_REF = re.compile(r"\$\((string|presentation)\.([A-Za-z0-9_]+)\)")


def _local(tag: str) -> str:
    return tag.rsplit("}", 1)[-1]


def verify_admx(admx_xml: str, adml_xml: str | None = None) -> list[str]:
    """Check an ADMX (and optionally its ADML) for XML validity, reference integrity and schema alignment."""
    errors: list[str] = []
    try:
        root = ET.fromstring(admx_xml)
    except ET.ParseError as e:
        return [f"ADMX is not well-formed XML: {e}"]
    if root.tag != _q("policyDefinitions"):
        return [f"ADMX root must be {{{NS}}}policyDefinitions, found {root.tag}"]
    cats = {c.get("name"): c for c in root.iterfind(f"{_q('categories')}/{_q('category')}")}
    supported = {d.get("name") for d in root.iterfind(f".//{_q('supportedOn')}/{_q('definitions')}/{_q('definition')}")}
    refs: set[tuple[str, str]] = set()
    for el in root.iter():
        for v in el.attrib.values():
            refs.update(_REF.findall(v))
    for name, c in cats.items():
        pc = c.find(_q("parentCategory"))
        if pc is not None and pc.get("ref") not in cats:
            errors.append(f"category {name} has an unknown parent {pc.get('ref')}")
    seen: set[tuple[str, str]] = set()
    pres_ids: dict[str, set[str]] = {}
    for p in root.iterfind(f"{_q('policies')}/{_q('policy')}"):
        name = p.get("name", "?")
        pc = p.find(_q("parentCategory"))
        if pc is None or pc.get("ref") not in cats:
            errors.append(f"policy {name} has no valid parentCategory")
        so = p.find(_q("supportedOn"))
        if so is None or so.get("ref") not in supported:
            errors.append(f"policy {name} has no valid supportedOn")
        m = re.fullmatch(r"Software\\Policies\\Obuntu\\(\w+)", p.get("key", ""))
        sec = next((s for s, n in SECTION_NAMES.items() if m and n == m.group(1)), None)
        if sec is None:
            errors.append(f"policy {name}: key {p.get('key')!r} is not under {BASE_KEY}\\<Section>")
            continue
        els = p.find(_q("elements"))
        elements = list(els) if els is not None else []
        if p.get("valueName"):
            targets = [(p.get("valueName"), "bool", None)]
        else:
            targets = [(e.get("valueName"), _local(e.tag), e) for e in elements]
            pres_ids[name] = {e.get("id") for e in elements}
            if not elements:
                errors.append(f"policy {name} defines no value")
            if not p.get("presentation"):
                errors.append(f"policy {name} has elements but no presentation")
        for vname, etype, e in targets:
            kind = op.SCHEMA_KEYS[sec].get(vname)
            if kind is None:
                errors.append(f"policy {name}: {sec}.{vname} is not an Obuntu policy key")
                continue
            seen.add((sec, vname))
            want = {"bool": "bool", "int": "decimal", "enum": "enum"}.get(kind) or \
                ("multiText" if reg_type(kind) == REG_MULTI_SZ else "text")
            if etype != want:
                errors.append(f"policy {name}: {sec}.{vname} is {kind}, so it needs a {want} element, found {etype}")
            if etype == "enum":
                got = {s.text for s in e.iterfind(f"{_q('item')}/{_q('value')}/{_q('string')}")}
                if got != set(op.ENUMS[(sec, vname)]):
                    errors.append(f"policy {name}: enum values {sorted(got)} differ from the schema {sorted(op.ENUMS[(sec, vname)])}")
    for sec in ADMX_SECTIONS:
        for key in op.SCHEMA_KEYS[sec]:
            if (sec, key) not in seen:
                errors.append(f"schema key {sec}.{key} has no policy in the ADMX")
    if adml_xml is not None:
        errors += _verify_adml(adml_xml, refs, pres_ids, root)
    return errors


def _verify_adml(adml_xml: str, refs: set, pres_ids: dict, admx_root) -> list[str]:
    errors: list[str] = []
    try:
        root = ET.fromstring(adml_xml)
    except ET.ParseError as e:
        return [f"ADML is not well-formed XML: {e}"]
    if root.tag != _q("policyDefinitionResources"):
        return [f"ADML root must be {{{NS}}}policyDefinitionResources, found {root.tag}"]
    strings = {s.get("id") for s in root.iterfind(f".//{_q('stringTable')}/{_q('string')}")}
    pres = {p.get("id"): p for p in root.iterfind(f".//{_q('presentationTable')}/{_q('presentation')}")}
    for kind, ref in sorted(refs):
        if kind == "string" and ref not in strings:
            errors.append(f"ADML is missing string {ref!r}")
        if kind == "presentation" and ref not in pres:
            errors.append(f"ADML is missing presentation {ref!r}")
    for name, ids in pres_ids.items():
        p = pres.get(name)
        if p is None:
            continue
        used = {e.get("refId") for e in p.iter() if e.get("refId")}
        if used != ids:
            errors.append(f"presentation {name}: refIds {sorted(used)} do not match the policy elements {sorted(ids)}")
    return errors
