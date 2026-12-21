"""Obuntu Directory, the client half: join codes -> join parameters, and policy delivery from SYSVOL.

A joined PC reads `\\\\<dc>\\sysvol\\<domain>\\obuntu\\...` over SMB 3 with signing, authenticated as its own
computer account (Kerberos, from /etc/krb5.keytab). What it reads is only a delivery channel: every policy file
is verified against the organisation's key by obuntu-policy before anything is applied, so a hostile or
broken share cannot make a PC enforce anything that was not signed.
"""
from __future__ import annotations

import os
import pathlib
import re
import shutil
import tempfile

from directory import core
from directory.core import DirectoryError
from enterprise import policy as op
from enterprise.join import run

KEYTAB = "/etc/krb5.keytab"
MAX_FILE = 1024 * 1024


def directory_cfg(server: str, domain: str) -> dict:
    """The `directory` block of policy-source.json."""
    return {"server": core.need(server.lower(), core.FQDN_RE, "The directory server"),
            "domain": core.need((domain or server.split(".", 1)[-1]).lower(), core.DOMAIN_RE, "The domain")}


def params_from_code(code: str, domain: str = "", dc: str = "", now: float | None = None) -> dict:
    """A join code (long `obd1.` form, or the short 16-character form + the domain) -> form values for the
    'obuntu' join kind. The password is returned separately, never inside the params."""
    c = (code or "").strip()
    if c.startswith(core.LONG_PREFIX):
        info = core.decode_long_code(c, now)
        if info["expired"]:
            raise DirectoryError("This join code has expired. Ask the administrator for a new one.")
        params = {"domain": info["domain"], "dc": info["dc"], "dc_ip": info["ip"], "admin_user": info["user"],
                  "org": info["org"], "code": info["pubkey"], "host_groups": [info["group"]] if info["group"] else []}
        return {"params": params, "password": info["password"]}
    user, pw = core.parse_short_code(c)
    d = core.need((domain or "").lower(), core.DOMAIN_RE, "The domain", "like corp.example")
    server = core.need((dc or f"dc1.{d}").lower(), core.FQDN_RE, "The server")
    return {"params": {"domain": d, "dc": server, "dc_ip": "", "admin_user": user, "org": "", "code": "",
                       "host_groups": []}, "password": pw}


# --------------------------------------------------------------------------- reading SYSVOL


def machine_principal(realm: str, runner=run, keytab: str = KEYTAB) -> str:
    rc, out = runner(["klist", "-k", keytab], timeout=15)
    if rc:
        raise op.PolicyError("this computer has no Kerberos keytab (is it joined?)")
    for ln in out.splitlines():
        m = re.search(rf"\s([A-Za-z0-9-]{{1,15}}\$@{re.escape(realm)})\s*$", ln)
        if m:
            return m.group(1)
    raise op.PolicyError(f"no computer account for {realm} in {keytab}")


def smb_get(server: str, domain: str, rels: list[str], dest: pathlib.Path, runner=run,
            keytab: str = KEYTAB) -> dict[str, bytes]:
    """Download files from //server/sysvol/<domain>/obuntu/<rel>. Missing files are simply absent from the result."""
    core.need(server, core.FQDN_RE, "server")
    core.need(domain, core.DOMAIN_RE, "domain")
    for r in rels:
        if not re.fullmatch(r"[A-Za-z0-9_./-]{1,120}", r) or ".." in r or r.startswith("/"):
            raise op.PolicyError(f"refusing path {r!r}")
    cc = f"FILE:{dest}/cc"
    env = {"KRB5CCNAME": cc}
    principal = machine_principal(domain.upper(), runner, keytab)
    rc, out = runner(["kinit", "-k", "-t", keytab, "-c", cc, principal], timeout=30, env=env)
    if rc:
        raise op.PolicyError(f"could not sign in to the directory as this computer: {out[-200:]}")
    cmds = [f"lcd {dest}"] + [f"get {domain}/obuntu/{r} {i}.dl" for i, r in enumerate(rels)]
    rc, out = runner(["smbclient", f"//{server}/sysvol", "--use-kerberos=required", "--option=client min protocol=SMB3",
                      "--option=client signing=required", "-c", "; ".join(cmds)], timeout=60, env=env)
    got = {}
    for i, r in enumerate(rels):
        f = dest / f"{i}.dl"
        if f.is_file():
            if f.stat().st_size > MAX_FILE:
                raise op.PolicyError(f"{r} is larger than 1 MiB")
            got[r] = f.read_bytes()
    if rc and not got and "NT_STATUS_OBJECT_NAME_NOT_FOUND" not in out:
        raise op.PolicyError(f"could not read the directory's policy share: {' '.join(out.split())[-200:]}")
    return got


def fetch_policies(cfg: dict, runner=run, keytab: str = KEYTAB) -> dict:
    """{'bundles': {source: (raw, sig_text, name)}, 'complete': bool, 'org': {...}}.

    'default' becomes source `directory`; the policy of the host group (config `host_groups`, first one that has a
    policy) becomes `directory-group`. Signatures are checked later, by obuntu-policy, against the trusted key."""
    d = cfg.get("directory") or {}
    server, domain = d.get("server", ""), d.get("domain", "")
    groups = [g for g in cfg.get("host_groups", []) if core.SCOPE_RE.match(g)]
    rels = ["policy/default.toml", "policy/default.toml.minisig"]
    for g in groups:
        rels += [f"policy/groups/{g}.toml", f"policy/groups/{g}.toml.minisig"]
    tmp = pathlib.Path(tempfile.mkdtemp(prefix="obuntu-dir-"))
    try:
        os.chmod(tmp, 0o700)
        files = smb_get(server, domain, rels, tmp, runner, keytab)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    bundles: dict = {}

    def pair(rel):
        raw, sig = files.get(rel), files.get(rel + ".minisig")
        if raw is None:
            return None
        if sig is None:
            raise op.PolicyError(f"{rel} has no signature yet (the administrator is still publishing?)")
        return raw, sig.decode("ascii", "replace"), pathlib.PurePosixPath(rel).name
    if (p := pair("policy/default.toml")):
        bundles["directory"] = p
    for g in groups:
        if (p := pair(f"policy/groups/{g}.toml")):
            bundles["directory-group"] = p
            break
    return {"bundles": bundles, "complete": True}


def fetch_org(server: str, domain: str, runner=run, keytab: str = KEYTAB) -> dict:
    """org.json (name, public key, fingerprint) and the directory CA, as published by the server."""
    tmp = pathlib.Path(tempfile.mkdtemp(prefix="obuntu-dir-"))
    try:
        os.chmod(tmp, 0o700)
        files = smb_get(server, domain, ["org.json", "ca.pem"], tmp, runner, keytab)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    if "org.json" not in files:
        raise op.PolicyError("the directory publishes no organisation information (is it an Obuntu Directory?)")
    import json
    info = json.loads(files["org.json"].decode("utf-8", "replace"))
    key = str(info.get("pubkey", ""))
    if op.key_fingerprint(key) != info.get("fingerprint"):
        raise op.PolicyError("the directory's organisation key does not match its fingerprint")
    return {"org": str(info.get("org", ""))[:80], "domain": info.get("domain", ""), "pubkey": key,
            "fingerprint": info["fingerprint"], "ca": files.get("ca.pem", b"").decode("ascii", "replace")}
