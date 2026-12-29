"""Obuntu permissions: who may do what on a managed computer, by domain group (Experimental).

ONE model, two sources:
  * Obuntu Directory / Active Directory: the role comes from the user's group membership as the
    directory service (sssd or winbind) reports it, e.g. "Obuntu Admins".
  * Obuntu Cloud (local accounts): the signed policy lists which local users hold which role
    (`members`), per device group, because Cloud manages computers, not people.
Both arrive as the same signed `[permissions]` policy section and are enforced the same way.

Roles (names of the groups are configurable):
    admin     "Obuntu Admins"    full sudo, every capability on by default
    helpdesk  "Obuntu Helpdesk"  an approved list of sudo commands + the capabilities the policy gives it
    user      everyone else      no sudo; capabilities as the policy says ("Users" is only a label)

What is generated from the section (all root-owned files, written atomically by the policy engine,
backed up in a receipt, restorable with `obuntu-policy rollback`):
    /etc/sudoers.d/50-obuntu-permissions            sudo for the admin and helpdesk groups/users (visudo-checked first)
    /etc/polkit-1/rules.d/49-obuntu-permissions.rules   install apps, updates, network, printers, USB storage,
                                                         Secure Boot/firmware, virtual machines: per role
    /etc/ssh/sshd_config.d/50-obuntu-permissions.conf   AllowGroups for SSH sign-in (+ local admins, no lock-out)
    /etc/pam.d/obuntu-rdp-access                    PAM fragment for remote-desktop servers (substack)
    /etc/udev/rules.d/72-obuntu-permissions.rules   camera / microphone kernel access rules (strips uaccess, invokes media-acl)
    /etc/systemd/system/obuntu-media-acl.service    oneshot helper applying per-role POSIX ACLs to camera/microphone nodes
    /etc/systemd/system/obuntu-media-acl.path       watches /run/systemd/seats for login, logout, and VT switches
    /etc/obuntu/managed/permissions.json            the effective table, read by Obuntu tools and the Organisation card
Screen sharing, AI and the phone companion per role are enforced by Obuntu's own tools reading permissions.json
(see narrow_ai / allowed); camera and microphone per role are enforced at the Linux kernel via udev + POSIX ACLs.

This module only plans: it never touches the system itself (see enforcers.Engine).
"""
from __future__ import annotations

import difflib
import json
import os
import pathlib
import re
import shutil
import subprocess
import tempfile

from enterprise import policy as op

ROLES = ("admin", "helpdesk", "user")
ROLE_LABEL = {"admin": "Administrator", "helpdesk": "Helpdesk", "user": "User"}
DEFAULT_GROUPS = {"admin": "Obuntu Admins", "helpdesk": "Obuntu Helpdesk", "user": "Users"}
SUDO_LEVELS = ("full", "approved", "none")
DEFAULT_SUDO = {"admin": "full", "helpdesk": "approved", "user": "none"}

SUDOERS = "/etc/sudoers.d/50-obuntu-permissions"
POLKIT = "/etc/polkit-1/rules.d/49-obuntu-permissions.rules"
SSHD = "/etc/ssh/sshd_config.d/50-obuntu-permissions.conf"
RDP_PAM = "/etc/pam.d/obuntu-rdp-access"
UDEV = "/etc/udev/rules.d/72-obuntu-permissions.rules"
MEDIA_SERVICE = "/etc/systemd/system/obuntu-media-acl.service"
MEDIA_PATH = "/etc/systemd/system/obuntu-media-acl.path"
EFFECTIVE = "/etc/obuntu/managed/permissions.json"
FILES = (SUDOERS, POLKIT, SSHD, RDP_PAM, UDEV, MEDIA_SERVICE, MEDIA_PATH, EFFECTIVE)

MEDIA_CAPS = ("camera", "microphone")
VIDEO_DEV_RE = re.compile(r"^video[0-9]+$")
MIC_DEV_RE = re.compile(r"^pcmC[0-9]+D[0-9]+c$")

GROUP_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9 ._@-]{0,62}$")      # nothing sudoers, sshd or polkit could misread
USER_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_.@-]{0,63}$")


def _caps(label, polkit=(), auth="default", how="polkit", allow=(True, True, True), why=""):
    return {"label": label, "actions": tuple(polkit), "auth": auth, "how": how,
            "default": dict(zip(ROLES, allow)), "why": why}


# capability -> definition. `auth`: what "allowed" means in polkit: "self" = the person signs in with their own
# password (instead of an administrator's), "default" = leave polkit's own default alone.
CAPS = {
    "apps": _caps("Install and remove apps", auth="self", allow=(True, True, False), polkit=(
        "org.freedesktop.packagekit.package-install", "org.freedesktop.packagekit.package-install-untrusted",
        "org.freedesktop.packagekit.package-reinstall", "org.freedesktop.packagekit.package-downgrade",
        "org.freedesktop.packagekit.package-remove", "org.freedesktop.packagekit.repo-change",
        "org.freedesktop.Flatpak.app-install", "org.freedesktop.Flatpak.runtime-install",
        "org.freedesktop.Flatpak.app-uninstall", "org.freedesktop.Flatpak.runtime-uninstall",
        "org.freedesktop.Flatpak.install-bundle", "org.freedesktop.Flatpak.modify-repo",
        "io.snapcraft.snapd.manage")),
    "updates": _caps("Install system and firmware updates", auth="self", allow=(True, True, False), polkit=(
        "org.freedesktop.packagekit.system-update", "org.freedesktop.packagekit.upgrade-system",
        "org.freedesktop.packagekit.system-sources-refresh", "org.freedesktop.fwupd.update-internal",
        "org.freedesktop.fwupd.update-hotplug", "org.freedesktop.fwupd.downgrade-internal")),
    "network": _caps("Change network settings", auth="self", allow=(True, True, False), polkit=(
        "org.freedesktop.NetworkManager.settings.modify.system", "org.freedesktop.NetworkManager.settings.modify.hostname",
        "org.freedesktop.NetworkManager.enable-disable-network", "org.freedesktop.NetworkManager.enable-disable-wifi",
        "org.freedesktop.NetworkManager.enable-disable-wwan", "org.freedesktop.NetworkManager.wifi.share.protected",
        "org.freedesktop.NetworkManager.wifi.share.open", "org.freedesktop.NetworkManager.reload",
        "org.freedesktop.resolve1.set-dns-servers", "org.freedesktop.resolve1.set-domains",
        "org.freedesktop.resolve1.set-default-route", "org.freedesktop.resolve1.revert")),
    "vpn": _caps("Add your own VPN and Wi-Fi connections", allow=(True, True, True), polkit=(
        "org.freedesktop.NetworkManager.settings.modify.own",),
        why="This also covers Wi-Fi networks you add yourself; connections your organisation provides keep working."),
    "printers": _caps("Add and remove printers", auth="self", allow=(True, True, False), polkit=(
        "org.opensuse.cupspkhelper.mechanism.all-edit", "org.opensuse.cupspkhelper.mechanism.printer-add",
        "org.opensuse.cupspkhelper.mechanism.printer-edit", "org.opensuse.cupspkhelper.mechanism.printer-remove",
        "org.opensuse.cupspkhelper.mechanism.printer-enable", "org.opensuse.cupspkhelper.mechanism.printer-set-default",
        "org.opensuse.cupspkhelper.mechanism.class-add", "org.opensuse.cupspkhelper.mechanism.class-edit",
        "org.opensuse.cupspkhelper.mechanism.class-delete", "org.opensuse.cupspkhelper.mechanism.server-settings",
        "org.opensuse.cupspkhelper.mechanism.job-not-owned-edit")),
    "usb_storage": _caps("Use USB drives and external disks", allow=(True, True, True), polkit=(
        "org.freedesktop.udisks2.filesystem-mount", "org.freedesktop.udisks2.filesystem-mount-other-seat",
        "org.freedesktop.udisks2.encrypted-unlock", "org.freedesktop.udisks2.encrypted-unlock-other-seat"),
        why="Disk mounting is refused for this role; the organisation-wide [usb] rule blocks the device itself."),
    "secure_boot": _caps("Change Secure Boot and firmware configuration", auth="self", allow=(True, False, False), polkit=(
        "org.freedesktop.fwupd.modify-config", "org.freedesktop.fwupd.modify-remote",
        "org.freedesktop.fwupd.device-unlock", "org.freedesktop.fwupd.set-approved-firmware"),
        why="Enrolling Secure Boot keys needs administrator (sudo) rights as well."),
    "virtual_machines": _caps("Manage virtual machines", auth="self", allow=(True, True, False), polkit=(
        "org.libvirt.unix.manage",)),
    "camera": _caps("Use the camera", how="kernel", allow=(True, True, True)),
    "microphone": _caps("Use the microphone", how="kernel", allow=(True, True, True)),
    "screen_sharing": _caps("Share your screen", how="obuntu", allow=(True, True, True)),
    "phone_companion": _caps("Use the phone companion", how="obuntu", allow=(True, True, True)),
    "ai_cloud": _caps("Use cloud AI", how="obuntu", allow=(True, True, True)),
    "ai_computer_use": _caps("Let AI use the computer", how="obuntu", allow=(True, False, True)),
}
HOW_TEXT = {
    "polkit": "enforced by polkit",
    "kernel": "enforced by the Linux kernel (udev + per-user POSIX ACLs)",
    "obuntu": "enforced by Obuntu's own tools",
}

# helpdesk "approved actions": exact sudo commands (no wildcards, so no argument can be smuggled in)
HELPDESK_ACTIONS = {
    "diagnostics": ("/usr/local/bin/obuntu-diag", "/usr/bin/journalctl --no-pager -n 500 -b"),
    "updates": ("/usr/bin/apt-get update", "/usr/bin/apt-get -y upgrade"),
    "network": ("/usr/bin/systemctl restart NetworkManager.service", "/usr/bin/nmcli connection reload",
                "/usr/bin/resolvectl flush-caches"),
    "printers": ("/usr/bin/systemctl restart cups.service",),
    "directory": ("/usr/bin/systemctl restart sssd.service", "/usr/sbin/sssctl cache-expire -E"),
    "policy": ("/usr/local/bin/obuntu-policy sync", "/usr/local/bin/obuntu-policy apply",
               "/usr/local/bin/obuntu-enterprise cloud sync"),
    "reboot": ("/usr/bin/systemctl reboot",),
}
DEFAULT_HELPDESK_ACTIONS = ("diagnostics", "updates", "network", "printers", "directory", "policy")
HELPDESK_TIMEOUT_MIN = 5            # sudo asks again after 5 minutes: short-lived approval

SCHEMA_KEYS = {"groups": "table", "members": "table", "roles": "table", "helpdesk_actions": "list[str]",
               "ssh_login_groups": "list[str]", "rdp_login_groups": "list[str]", "ssh_keep_local_admins": "bool"}


# --------------------------------------------------------------------------- validate + normalise


def validate(sec) -> list[str]:
    """Deep checks for a [permissions] section (policy.validate calls this). Returns error strings."""
    if not isinstance(sec, dict):
        return ["permissions must be a table"]
    err: list[str] = []
    g = sec.get("groups", {})
    if not isinstance(g, dict):
        err.append("permissions.groups must be a table (admin, helpdesk, user)")
    else:
        for r, n in g.items():
            if r not in ROLES:
                err.append(f"permissions.groups.{r}: unknown role (admin, helpdesk, user)")
            elif not (isinstance(n, str) and GROUP_RE.match(n)):
                err.append(f"permissions.groups.{r} must be a group name (letters, digits, space . _ @ -)")
    m = sec.get("members", {})
    if not isinstance(m, dict):
        err.append("permissions.members must be a table (role -> list of local user names)")
    else:
        for r, lst in m.items():
            if r not in ("admin", "helpdesk"):
                err.append(f"permissions.members.{r}: only admin and helpdesk have named members")
            elif not (isinstance(lst, list) and all(isinstance(u, str) and USER_RE.match(u) for u in lst)):
                err.append(f"permissions.members.{r} must be a list of user names")
    roles = sec.get("roles", {})
    if not isinstance(roles, dict):
        err.append("permissions.roles must be a table")
    else:
        for r, caps in roles.items():
            if r not in ROLES:
                err.append(f"permissions.roles.{r}: unknown role (admin, helpdesk, user)")
                continue
            if not isinstance(caps, dict):
                err.append(f"permissions.roles.{r} must be a table")
                continue
            for k, v in caps.items():
                if k == "sudo":
                    if v not in SUDO_LEVELS:
                        err.append(f"permissions.roles.{r}.sudo must be one of {', '.join(SUDO_LEVELS)}")
                    elif r == "user" and v != "none":
                        err.append("permissions.roles.user.sudo must be none: put people in the helpdesk or admin group instead")
                elif k not in CAPS:
                    err.append(f"permissions.roles.{r}.{k}: unknown capability ({', '.join(CAPS)})")
                elif not isinstance(v, bool):
                    err.append(f"permissions.roles.{r}.{k} must be true or false")
    for k in ("ssh_login_groups", "rdp_login_groups"):
        v = sec.get(k, [])
        if not (isinstance(v, list) and all(isinstance(x, str) and GROUP_RE.match(x) for x in v)):
            err.append(f"permissions.{k} must be a list of group names")
    ha = sec.get("helpdesk_actions", [])
    if isinstance(ha, list):
        for a in ha:
            if a not in HELPDESK_ACTIONS:
                err.append(f"permissions.helpdesk_actions: unknown action {a!r} ({', '.join(HELPDESK_ACTIONS)})")
    return err


def normalise(sec: dict) -> dict:
    """A [permissions] section (already validated) -> the full model with every default filled in."""
    groups = {**DEFAULT_GROUPS, **{r: n for r, n in (sec.get("groups") or {}).items() if r in ROLES}}
    members = {r: sorted({u for u in (sec.get("members") or {}).get(r, [])}) for r in ("admin", "helpdesk")}
    roles = {}
    for r in ROLES:
        given = (sec.get("roles") or {}).get(r, {})
        roles[r] = {"sudo": given.get("sudo", DEFAULT_SUDO[r])}
        for c, d in CAPS.items():
            roles[r][c] = bool(given.get(c, d["default"][r]))
    ha = sec.get("helpdesk_actions")
    return {"groups": groups, "members": members, "roles": roles,
            "helpdesk_actions": list(ha) if ha is not None else list(DEFAULT_HELPDESK_ACTIONS),
            "ssh_login_groups": list(sec.get("ssh_login_groups") or []),
            "rdp_login_groups": list(sec.get("rdp_login_groups") or []),
            "ssh_keep_local_admins": sec.get("ssh_keep_local_admins", True) is not False}


# --------------------------------------------------------------------------- who is in which role


def norm_group(name: str) -> str:
    """'CORP\\Obuntu Admins', 'obuntu admins@corp.example' and 'Obuntu Admins' are the same group."""
    n = name.strip()
    if "\\" in n:
        n = n.split("\\", 1)[1]
    return n.split("@", 1)[0].casefold()


def system_groups(user: str) -> list[str]:
    """Group names of a user as NSS (files, sssd, winbind) reports them. Never raises."""
    import grp
    import pwd
    try:
        gid = pwd.getpwnam(user).pw_gid
        ids = os.getgrouplist(user, gid)
    except (KeyError, OSError):
        return []
    out = []
    for g in ids:
        try:
            out.append(grp.getgrgid(g).gr_name)
        except KeyError:
            continue
    return out


def role_of(model: dict, user: str, groups: list[str] | None = None) -> tuple[str, str]:
    """(role, why). The highest role wins: admin, then helpdesk, otherwise user."""
    have = {norm_group(g) for g in (groups if groups is not None else system_groups(user))}
    for r in ("admin", "helpdesk"):
        if user in model["members"][r]:
            return r, "your organisation lists you as " + ROLE_LABEL[r].lower()
        if norm_group(model["groups"][r]) in have:
            return r, f"you are in the group “{model['groups'][r]}”"
    return "user", "you are not in an administrator or helpdesk group"


def effective_for(model: dict, user: str, groups: list[str] | None = None) -> dict:
    role, via = role_of(model, user, groups)
    caps = {}
    for c, d in CAPS.items():
        ok = model["roles"][role][c]
        label = ROLE_LABEL[role]
        caps[c] = {"label": d["label"], "allowed": ok, "how": HOW_TEXT[d["how"]],
                   "why": (f"{label} role allows this ({via})." if ok else
                           f"Your organisation does not allow the {label.lower()} role to do this ({via})."
                           + (" " + d["why"] if d["why"] else ""))}
    sudo = model["roles"][role]["sudo"]
    return {"user": user, "role": role, "role_label": ROLE_LABEL[role], "via": via, "sudo": sudo, "caps": caps,
            "helpdesk_actions": model["helpdesk_actions"] if sudo == "approved" else []}


# --------------------------------------------------------------------------- generators


def _sudo_name(n: str) -> str:
    return n.replace(" ", "\\ ")


def _principals(model: dict, role: str) -> list[str]:
    return [f"%{_sudo_name(model['groups'][role])}"] + list(model["members"][role])


def gen_sudoers(model: dict, header: str) -> str | None:
    lines = [header]
    out = []
    for role, alias in (("admin", "OBUNTU_ADMINS"), ("helpdesk", "OBUNTU_HELPDESK")):
        level = model["roles"][role]["sudo"]
        if level == "none":
            continue
        out.append(f"User_Alias {alias} = " + ", ".join(_principals(model, role)))
        if level == "full":
            out.append(f"{alias} ALL=(ALL:ALL) ALL")
        else:
            cmds = [c for a in model["helpdesk_actions"] for c in HELPDESK_ACTIONS[a]]
            if cmds:
                out.append(f"Cmnd_Alias {alias}_CMDS = " + ", ".join(cmds))
                out.append(f"{alias} ALL=(root) {alias}_CMDS")
            out.append(f"Defaults:{alias} timestamp_timeout={HELPDESK_TIMEOUT_MIN}")
    if not out:
        return None
    return "\n".join(lines + out) + "\n"


def gen_polkit(model: dict, header: str) -> str | None:
    table, allow = {}, {}
    for c, d in CAPS.items():
        if d["how"] != "polkit":
            continue
        verdict = {r: model["roles"][r][c] for r in ROLES}
        if d["auth"] == "default" and all(verdict.values()):           # nobody refused, stock polkit already fits
            continue
        table[c] = {"actions": list(d["actions"]), "auth": d["auth"]}
        allow[c] = verdict
    if not table:
        return None
    js = ("// obuntu-permissions: role -> capability -> allowed. First the person's role is found from group\n"
          "// membership (users listed by name count too), then the polkit action is allowed with the person's own\n"
          "// password (auth: self), left alone (auth: default) or refused.\n"
          f"var ROLE_GROUPS = {json.dumps({r: model['groups'][r] for r in ('admin', 'helpdesk')})};\n"
          f"var ROLE_USERS = {json.dumps(model['members'])};\n"
          f"var CAPS = {json.dumps(table, indent=1)};\n"
          f"var ALLOW = {json.dumps(allow, indent=1)};\n"
          "function roleOf(subject) {\n"
          "  var roles = [\"admin\", \"helpdesk\"];\n"
          "  for (var i = 0; i < roles.length; i++) {\n"
          "    if (ROLE_USERS[roles[i]].indexOf(subject.user) >= 0 || subject.isInGroup(ROLE_GROUPS[roles[i]])) return roles[i];\n"
          "  }\n"
          "  return \"user\";\n"
          "}\n"
          "polkit.addRule(function(action, subject) {\n"
          "  for (var cap in CAPS) {\n"
          "    if (CAPS[cap].actions.indexOf(action.id) < 0) continue;\n"
          "    if (!ALLOW[cap][roleOf(subject)]) return polkit.Result.NO;\n"
          "    return CAPS[cap].auth === \"self\" ? polkit.Result.AUTH_SELF_KEEP : polkit.Result.NOT_HANDLED;\n"
          "  }\n"
          "  return polkit.Result.NOT_HANDLED;\n"
          "});\n")
    return header.replace("#", "//", 1) + js


def _ssh_arg(n: str) -> str:
    return f'"{n}"'


def gen_sshd(model: dict, header: str) -> str | None:
    g = model["ssh_login_groups"]
    if not g:
        return None
    allowed = list(g) + (["sudo"] if model["ssh_keep_local_admins"] else [])
    return (header + "# Only these groups may sign in over SSH. The local 'sudo' group is kept so a wrong group\n"
            "# name can never lock the administrators out (ssh_keep_local_admins = false removes it).\n"
            "AllowGroups " + " ".join(_ssh_arg(x) for x in allowed) + "\n")


def _pam_arg(n: str) -> str:
    return f"[{n}]" if " " in n else n


def gen_rdp_pam(model: dict, header: str) -> str | None:
    g = model["rdp_login_groups"]
    if not g:
        return None
    body = "".join(f"account sufficient pam_succeed_if.so quiet user ingroup {_pam_arg(x)}\n" for x in g)
    return (header + "# Add `account substack obuntu-rdp-access` to the PAM service of your remote-desktop server\n"
            "# (xrdp-sesman, gnome-remote-desktop, krdp): only these groups may then sign in remotely.\n"
            + body + "account requisite pam_deny.so\n")


def media_mode(model: dict, cap: str) -> str:
    """'all' (stock uaccess), 'none' (blocked for every role), or 'per_role' (kernel POSIX ACLs per active seat user)."""
    vals = [bool(model["roles"][r][cap]) for r in ROLES]
    if all(vals):
        return "all"
    if not any(vals):
        return "none"
    return "per_role"


def gen_udev(model: dict, header: str) -> str | None:
    lines = []
    cam = media_mode(model, "camera")
    mic = media_mode(model, "microphone")
    if cam != "all":
        lines.append(
            'SUBSYSTEM=="video4linux", ENV{ID_V4L_CAPABILITIES}=="*:capture:*", '
            'TAG-="uaccess", GROUP="root", MODE="0600", '
            'RUN+="/usr/local/bin/obuntu-policy media-acl --device $devnode --kind camera"'
        )
    if mic != "all":
        lines.append(
            'SUBSYSTEM=="sound", KERNEL=="pcmC[0-9]*D[0-9]*c", '
            'TAG-="uaccess", GROUP="root", MODE="0600", '
            'RUN+="/usr/local/bin/obuntu-policy media-acl --device $devnode --kind microphone"'
        )
    return (header + "".join(l + "\n" for l in lines)) if lines else None


def gen_media_units(model: dict, header: str) -> tuple[str | None, str | None]:
    """Systemd service + path watcher for per-role camera/microphone kernel ACLs on login/logout/VT switch."""
    if media_mode(model, "camera") != "per_role" and media_mode(model, "microphone") != "per_role":
        return None, None
    svc = (
        header
        + "[Unit]\n"
        + "Description=Apply Obuntu per-role kernel ACLs to camera and microphone devices\n"
        + f"ConditionPathExists={UDEV}\n\n"
        + "[Service]\n"
        + "Type=oneshot\n"
        + "ExecStart=/usr/local/bin/obuntu-policy media-acl\n"
        + "NoNewPrivileges=yes\n"
        + "PrivateNetwork=yes\n"
        + "PrivateTmp=yes\n"
        + "ProtectHome=read-only\n"
        + "CapabilityBoundingSet=CAP_FOWNER CAP_DAC_OVERRIDE\n"
    )
    pth = (
        header
        + "[Unit]\n"
        + "Description=Watch logind seat changes for Obuntu per-role camera/microphone ACLs\n"
        + f"ConditionPathExists={UDEV}\n\n"
        + "[Path]\n"
        + "PathChanged=/run/systemd/seats\n"
        + "Unit=obuntu-media-acl.service\n\n"
        + "[Install]\n"
        + "WantedBy=multi-user.target\n"
    )
    return svc, pth


def active_seat_users(
    seats_dir: pathlib.Path = pathlib.Path("/run/systemd/seats"),
    uid_to_name=None,
) -> list[tuple[int, str]]:
    """Return sorted [(uid, username), ...] for active local seat users (uid >= 1000). Never grants to SSH sessions."""
    import pwd

    if uid_to_name is None:
        def uid_to_name(uid: int) -> str | None:
            try:
                return pwd.getpwuid(uid).pw_name
            except KeyError:
                return None

    if not seats_dir.is_dir():
        return []
    uids: set[int] = set()
    for seat in sorted(seats_dir.glob("seat*")):
        if not seat.is_file():
            continue
        try:
            text = seat.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        for line in text.splitlines():
            if not line.startswith("ACTIVE_UID="):
                continue
            raw = line.split("=", 1)[1].strip()
            if raw.isdigit():
                uid = int(raw)
                if uid >= 1000:
                    uids.add(uid)
    out: list[tuple[int, str]] = []
    for uid in sorted(uids):
        name = uid_to_name(uid)
        if name:
            out.append((uid, name))
    return out


def _validate_media_device(device: str, kind: str, dev_root: pathlib.Path) -> pathlib.Path | None:
    """Reject symlinks, traversal, or paths outside /dev/video[0-9]+ or /dev/snd/pcmC*D*c."""
    if not device or kind not in MEDIA_CAPS:
        return None
    p = pathlib.Path(device)
    if p.is_symlink():
        return None
    try:
        rel = p.resolve(strict=False).relative_to(dev_root.resolve(strict=False))
    except ValueError:
        return None
    parts = rel.parts
    if kind == "camera":
        if len(parts) != 1 or not VIDEO_DEV_RE.match(parts[0]):
            return None
    else:
        if len(parts) != 2 or parts[0] != "snd" or not MIC_DEV_RE.match(parts[1]):
            return None
    return p if p.exists() else None


def _is_v4l_capture_node(dev: pathlib.Path, udev_data_dir: pathlib.Path) -> bool:
    """Check udev metadata for :capture: capability when available; default True in test roots without udev data."""
    if not udev_data_dir.is_dir():
        return True
    try:
        st = dev.stat()
    except OSError:
        return False
    major, minor = os.major(st.st_rdev), os.minor(st.st_rdev)
    if major == 0:
        return True
    meta = udev_data_dir / f"c{major}:{minor}"
    if not meta.is_file():
        return True
    try:
        for line in meta.read_text(encoding="utf-8", errors="replace").splitlines():
            if line.startswith("E:ID_V4L_CAPABILITIES="):
                return ":capture:" in line
    except OSError:
        return True
    return True


def discover_media_devices(
    dev_root: pathlib.Path = pathlib.Path("/dev"),
    udev_data_dir: pathlib.Path = pathlib.Path("/run/udev/data"),
) -> dict[str, list[pathlib.Path]]:
    cams: list[pathlib.Path] = []
    if dev_root.is_dir():
        for p in sorted(dev_root.iterdir()):
            if VIDEO_DEV_RE.match(p.name) and not p.is_symlink() and _is_v4l_capture_node(p, udev_data_dir):
                cams.append(p)
    mics: list[pathlib.Path] = []
    snd = dev_root / "snd"
    if snd.is_dir():
        for p in sorted(snd.iterdir()):
            if MIC_DEV_RE.match(p.name) and not p.is_symlink():
                mics.append(p)
    return {"camera": cams, "microphone": mics}


def sync_media_acls(
    paths: op.Paths | None = None,
    device: str | None = None,
    kind: str | None = None,
    seats_dir: pathlib.Path = pathlib.Path("/run/systemd/seats"),
    dev_root: pathlib.Path = pathlib.Path("/dev"),
    udev_data_dir: pathlib.Path = pathlib.Path("/run/udev/data"),
    runner=None,
    uid_to_name=None,
    groups_for=None,
    setfacl_path: str | None = None,
) -> dict:
    """Apply kernel POSIX ACLs on camera/microphone device nodes for active local seat users by role."""
    doc = load_effective(paths)
    if not doc:
        return {"managed": False, "updated": [], "errors": []}
    model = doc["model"]
    setfacl = setfacl_path if setfacl_path is not None else (shutil.which("setfacl") or "/usr/bin/setfacl")
    if runner is None:
        def runner(argv):
            try:
                r = subprocess.run(argv, capture_output=True, text=True, timeout=15)
                return r.returncode, (r.stdout + r.stderr).strip()
            except (OSError, subprocess.TimeoutExpired) as e:
                return 127, str(e)

    if kind and kind not in MEDIA_CAPS:
        return {"managed": True, "updated": [], "errors": [f"unknown media kind: {kind}"]}
    kinds = (kind,) if kind else MEDIA_CAPS
    seats = active_seat_users(seats_dir=seats_dir, uid_to_name=uid_to_name)
    discovered = None if device else discover_media_devices(dev_root=dev_root, udev_data_dir=udev_data_dir)
    updated: list[dict] = []
    errors: list[str] = []

    for cap in kinds:
        mode = media_mode(model, cap)
        if mode == "all":
            continue
        if device:
            dev_path = _validate_media_device(device, cap, dev_root)
            if dev_path is None:
                errors.append(f"refused media device path for {cap}: {device}")
                continue
            targets = [dev_path]
        else:
            targets = discovered[cap]

        allowed_uids: list[int] = []
        if mode == "per_role":
            for uid, uname in seats:
                grps = groups_for(uname) if groups_for is not None else None
                if effective_for(model, uname, grps)["caps"][cap]["allowed"]:
                    allowed_uids.append(uid)

        for target in targets:
            rc_b, out_b = runner([setfacl, "-b", str(target)])
            if rc_b != 0:
                errors.append(f"setfacl -b {target}: {out_b}")
                continue
            if allowed_uids:
                spec = ",".join(f"u:{uid}:rw" for uid in allowed_uids)
                rc_m, out_m = runner([setfacl, "-m", spec, str(target)])
                if rc_m != 0:
                    errors.append(f"setfacl -m {spec} {target}: {out_m}")
                    continue
            updated.append({"path": str(target), "kind": cap, "mode": mode, "allowed_uids": list(allowed_uids)})

    return {"managed": True, "updated": updated, "errors": errors}


def effective_doc(model: dict, ctx_org: str, serial: int) -> str:
    doc = {"schema": 1, "managed": True, "org": ctx_org, "serial": serial, "model": model,
           "caps": {c: {"label": d["label"], "how": HOW_TEXT[d["how"]]} for c, d in CAPS.items()}}
    return op.dumps(doc)


# --------------------------------------------------------------------------- the enforcer


def check_sudoers(content: str, which=shutil.which) -> str | None:
    """Run `visudo -cf` on a temporary copy when visudo exists. Returns an error text or None."""
    visudo = which("visudo")
    if not visudo:
        return None
    with tempfile.TemporaryDirectory() as d:
        f = pathlib.Path(d) / "50-obuntu-permissions"
        f.write_text(content)
        f.chmod(0o440)
        r = subprocess.run([visudo, "-cf", str(f)], capture_output=True, text=True, timeout=30)
    return None if r.returncode == 0 else (r.stdout + r.stderr).strip()[-400:]


def plan(settings: dict, ctx):
    """enforcers.ENFORCERS entry. (settings, Context) -> (actions, notes)."""
    from enterprise.enforcers import Action, _rm, _w
    sec = settings.get("permissions")
    notes: list[str] = []
    if not sec:
        acts = [_rm(p, "permissions no longer managed") for p in FILES]
        if ctx.real(MEDIA_PATH).exists():
            acts += [
                Action("run", argv=["systemctl", "disable", "--now", "obuntu-media-acl.path"],
                       why="stop media ACL seat watcher", dest=MEDIA_PATH),
                Action("run", argv=["systemctl", "daemon-reload"],
                       why="reload systemd units", dest=MEDIA_PATH),
            ]
        if ctx.real(UDEV).exists():
            acts += [
                Action("run", argv=["udevadm", "control", "--reload"],
                       why="reload udev rules", dest=UDEV),
                Action("run", argv=["udevadm", "trigger", "--subsystem-match=video4linux",
                                    "--subsystem-match=sound", "--action=change"],
                       why="restore stock uaccess on camera/microphone devices", dest=UDEV),
            ]
        return acts, notes
    errs = validate(sec)
    if errs:
        return [], ["permissions NOT applied: " + "; ".join(errs[:4])]
    model = normalise(sec)
    acts = []
    hdr = ctx.header()

    sud = gen_sudoers(model, hdr)
    bad = check_sudoers(sud, ctx.which) if sud else None
    if bad:
        notes.append("sudoers NOT written, visudo refused it: " + bad)
        sud = None
    acts.append(_w(SUDOERS, sud, "sudo for the admin and helpdesk roles", 0o440) if sud else _rm(SUDOERS, "no sudo rules"))

    pk = gen_polkit(model, hdr)
    acts.append(_w(POLKIT, pk, "polkit: what each role may do") if pk else _rm(POLKIT, "stock polkit behaviour"))

    ssh = gen_sshd(model, hdr)
    if ssh and not ctx.real("/etc/ssh").is_dir():
        notes.append("openssh-server is not installed: the SSH sign-in groups were not written")
        ssh = None
    if ssh:
        acts += [_w(SSHD, ssh, "SSH sign-in groups"),
                 Action("run", argv=["sshd", "-t"], why="check the sshd configuration (rolled back if it fails)", dest=SSHD),
                 Action("run", argv=["systemctl", "try-reload-or-restart", "ssh.service"], why="reload sshd", dest=SSHD)]
    else:
        acts.append(_rm(SSHD, "no SSH sign-in groups"))
        if ctx.real(SSHD).exists():
            acts.append(Action("run", argv=["systemctl", "try-reload-or-restart", "ssh.service"], why="reload sshd", dest=SSHD))

    rdp = gen_rdp_pam(model, hdr)
    acts.append(_w(RDP_PAM, rdp, "remote-desktop sign-in groups (PAM fragment)") if rdp else _rm(RDP_PAM))
    if rdp:
        notes.append("remote desktop: obuntu-rdp-access is a PAM fragment; add `account substack obuntu-rdp-access` "
                     "to your remote-desktop server's PAM service (Obuntu does not ship one)")

    acts.append(_w(EFFECTIVE, effective_doc(model, ctx.org, ctx.serial), "read by Obuntu tools and the Organisation card"))

    ud = gen_udev(model, hdr)
    ud_why = "camera/microphone per-role kernel access rules" if any(
        media_mode(model, c) == "per_role" for c in MEDIA_CAPS
    ) else "camera/microphone refused to every role"
    acts.append(_w(UDEV, ud, ud_why) if ud else _rm(UDEV))
    if ud or ctx.real(UDEV).exists():
        acts += [
            Action("run", argv=["udevadm", "control", "--reload"], why="load udev rules", dest=UDEV),
            Action("run", argv=["udevadm", "trigger", "--subsystem-match=video4linux",
                                "--subsystem-match=sound", "--action=change"],
                   why="re-apply camera/microphone device rules", dest=UDEV),
        ]
    if ud:
        acts.append(Action("run", argv=["obuntu-policy", "media-acl"],
                           why="sync per-role camera/microphone kernel ACLs", dest=EFFECTIVE))

    svc, pth = gen_media_units(model, hdr)
    acts.append(_w(MEDIA_SERVICE, svc, "per-role camera/microphone kernel ACL helper") if svc else _rm(MEDIA_SERVICE))
    acts.append(_w(MEDIA_PATH, pth, "watch logind seat changes for per-role camera/microphone ACLs") if pth else _rm(MEDIA_PATH))
    if pth:
        acts += [
            Action("run", argv=["systemctl", "daemon-reload"], why="load media ACL seat watcher units", dest=MEDIA_PATH),
            Action("run", argv=["systemctl", "enable", "--now", "obuntu-media-acl.path"],
                   why="enable seat watcher for per-role camera/microphone ACLs", dest=MEDIA_PATH),
        ]
    elif ctx.real(MEDIA_PATH).exists():
        acts += [
            Action("run", argv=["systemctl", "disable", "--now", "obuntu-media-acl.path"],
                   why="stop media ACL seat watcher", dest=MEDIA_PATH),
            Action("run", argv=["systemctl", "daemon-reload"], why="reload systemd units", dest=MEDIA_PATH),
        ]

    for r in ROLES:
        if any(CAPS[c]["how"] == "obuntu" and model["roles"][r][c] != CAPS[c]["default"][r] for c in CAPS):
            notes.append("screen sharing, AI and phone companion limits for a role are enforced by Obuntu's own tools")
            break
    return acts, notes


# --------------------------------------------------------------------------- consumers (Obuntu tools)


def load_effective(paths: op.Paths | None = None) -> dict | None:
    doc = op.read_json((paths or op.Paths()).p(EFFECTIVE), None)
    return doc if isinstance(doc, dict) and doc.get("managed") and isinstance(doc.get("model"), dict) else None


def current_user() -> str:
    import pwd
    try:
        return pwd.getpwuid(os.getuid()).pw_name
    except KeyError:
        return ""


def allowed(cap: str, user: str | None = None, paths: op.Paths | None = None, groups: list[str] | None = None) -> bool:
    """True unless a managed permissions table exists and refuses `cap` to this user's role.
    Root and system accounts (uid < 1000) are never narrowed: they are services, not people."""
    doc = load_effective(paths)
    if not doc or cap not in CAPS:
        return True
    if user is None:
        if os.getuid() < 1000:
            return True
        user = current_user()
    return effective_for(doc["model"], user, groups)["caps"][cap]["allowed"]


def narrow_ai(managed: dict | None, user: str | None = None, paths: op.Paths | None = None,
              groups: list[str] | None = None) -> dict | None:
    """Tighten the organisation-wide AI policy for this person's role. It can only restrict, never loosen."""
    doc = load_effective(paths)
    if not doc or (user is None and os.getuid() < 1000):
        return managed
    eff = effective_for(doc["model"], user or current_user(), groups)["caps"]
    ai: dict = {}
    if not eff["ai_cloud"]["allowed"]:
        ai.update(allow_cloud_providers=False, mode="local", allow_subscriptions=False)
    if not eff["ai_computer_use"]["allowed"]:
        ai.update(computer_control=False, allow_mcp_control=False)
    if not eff["phone_companion"]["allowed"]:
        ai.update(allow_phone_companion=False)
    if not ai:
        return managed
    out = dict(managed or {"schema": 1, "managed": True, "org": doc.get("org", "")})
    out["ai"] = {**(out.get("ai") or {}), **ai}
    return out


# --------------------------------------------------------------------------- CLI helpers


def plan_report(paths: op.Paths, which=shutil.which) -> dict:
    """What `apply` would change for permissions, with unified diffs. Reads the stored policy; changes nothing."""
    from enterprise import enforcers as pe
    bundles, notes = op.cached_bundles(paths)
    merged = op.merge(bundles)
    st = op.load_state(paths)
    serial = max((b["serial"] for b in bundles.values()), default=0)
    ctx = pe.Context(paths=paths, org=merged["org"], serial=serial, state=st["enforcers"].get("permissions", {}),
                     which=which, locks=merged["locks"])
    acts, enotes = plan(merged["settings"], ctx)
    eng = pe.Engine(paths, dry_run=True)
    changes = []
    for a in acts:
        if not eng.needed(a) or a.kind == "run":
            continue
        cur = ""
        try:
            cur = paths.p(a.path).read_text()
        except OSError:
            pass
        kind = ("create" if not cur and a.kind == "write" else "modify" if a.kind == "write" else "remove")
        new = a.content if a.kind == "write" else ""
        diff = "".join(difflib.unified_diff(cur.splitlines(True), new.splitlines(True), f"a{a.path}", f"b{a.path}"))
        changes.append({"path": a.path, "change": kind, "why": a.why, "diff": diff})
    return {"managed": bool(merged["settings"].get("permissions")), "org": merged["org"], "changes": changes,
            "notes": notes + enotes, "in_sync": not changes}


def mine_text(eff: dict) -> str:
    out = [f"Role: {eff['role_label']} ({eff['via']})", "Administrator rights (sudo): " +
           {"full": "yes, full", "approved": "only approved actions: " + ", ".join(eff["helpdesk_actions"]), "none": "no"}[eff["sudo"]], ""]
    for c in eff["caps"].values():
        out.append(f"{'Allowed' if c['allowed'] else 'Blocked':<8}{c['label']}")
        if not c["allowed"]:
            out.append(f"        {c['why']}")
    return "\n".join(out)


def cli(argv: list[str], paths: op.Paths | None = None, out=print, call=subprocess.call) -> int:
    """obuntu-enterprise permissions plan|apply|show|mine|allowed ..."""
    paths = paths or op.Paths()
    sub = argv[0] if argv else "show"
    rest = argv[1:]
    as_json = "--json" in rest
    user = next((rest[i + 1] for i, a in enumerate(rest[:-1]) if a == "--user"), None)
    if sub == "plan":
        rep = plan_report(paths)
        if as_json:
            out(json.dumps(rep, indent=2))
            return 0
        if not rep["managed"] and not rep["changes"]:
            out("No [permissions] section in the organisation's policy: nothing is managed.")
        for c in rep["changes"]:
            out(f"{c['change'].upper():<7}{c['path']}  ({c['why']})")
            out(c["diff"] or "")
        for n in rep["notes"]:
            out("note: " + n)
        if rep["in_sync"] and rep["managed"]:
            out("Permissions are applied and nothing has drifted.")
        out("(dry run: nothing was changed. `obuntu-enterprise permissions apply` applies it; "
            "`obuntu-policy rollback` undoes it.)")
        return 0 if rep["in_sync"] else 4
    if sub == "apply":
        argvp = ["obuntu-policy", "apply"] + (["--dry-run"] if "--dry-run" in rest else [])
        return call(argvp if os.geteuid() == 0 or "--dry-run" in rest else ["pkexec"] + argvp)
    if sub in ("show", "mine"):
        doc = load_effective(paths)
        if not doc:
            out(json.dumps({"managed": False}) if as_json else "Permissions are not managed by your organisation.")
            return 0
        who = user or current_user()
        eff = effective_for(doc["model"], who)
        if as_json:
            out(json.dumps({"managed": True, "org": doc.get("org"), "serial": doc.get("serial"), "effective": eff,
                            **({"model": doc["model"]} if sub == "show" else {})}, indent=2))
        else:
            if sub == "show":
                m = doc["model"]
                out(f"Permissions managed by {doc.get('org') or 'your organisation'} (policy serial {doc.get('serial')})")
                for r in ROLES:
                    names = [m["groups"][r]] + ([f"+ {', '.join(m['members'][r])}"] if r in m["members"] and m["members"][r] else [])
                    out(f"  {ROLE_LABEL[r]:<14} group: {' '.join(names)}   sudo: {m['roles'][r]['sudo']}")
                out("")
            out(mine_text(eff))
        return 0
    if sub == "allowed":
        cap = rest[0] if rest and not rest[0].startswith("--") else ""
        if cap not in CAPS:
            out("usage: obuntu-enterprise permissions allowed CAPABILITY [--user U]  (" + ", ".join(CAPS) + ")")
            return 2
        ok = allowed(cap, user)
        out("yes" if ok else "no")
        return 0 if ok else 1
    out("usage: obuntu-enterprise permissions plan|apply|show|mine|allowed [--user U] [--json] [--dry-run]")
    return 2
