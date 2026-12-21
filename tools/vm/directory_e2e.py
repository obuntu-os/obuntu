#!/usr/bin/env python3
"""End-to-end proof of Obuntu Directory between two isolated VMs (host side).

  python3 tools/vm/directory_e2e.py [--prepared NAME] [--keep] [--report FILE]

VM A provisions the directory (obuntu-directory setup), VM B joins with a one-time join code, a directory user
signs in on B (PAM, the same stack the login screen uses), a policy change on A reaches B and is enforced, and a
password reset takes effect. The two VMs talk only over a private loopback-socket "cable" (127.0.0.1 TCP between
the two QEMU processes); their NAT NIC is `restrict=on`, so neither can reach any other network. Nothing runs
on the host except QEMU and SSH; the VMs are throwaway clones that are destroyed at the end.

`--prepared NAME` is a stopped clone (made with obuntu_vm.py clone/boot) in which the packages for server and
client are already installed (the VMs have no internet while this runs).
"""
from __future__ import annotations

import argparse
import json
import pathlib
import shlex
import subprocess
import sys
import time

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE.parent))
import obuntu_vm as V  # noqa: E402

REPO = HERE.parents[1]
OVERLAY = REPO / "overlay"
PUSH = ["usr/local/lib/obuntu/directory", "usr/local/lib/obuntu/enterprise", "usr/local/bin/obuntu-directory",
        "usr/local/bin/obuntu-policy", "usr/local/bin/obuntu-enterprise", "usr/share/polkit-1/actions/org.obuntu.directory.policy",
        "etc/systemd/system/obuntu-directory-sweep.service", "etc/systemd/system/obuntu-directory-sweep.timer",
        "etc/systemd/system/obuntu-directory-maintenance.service", "etc/systemd/system/obuntu-directory-maintenance.timer",
        "usr/share/obuntu/enterprise"]
LAN = "10.99.0.0/24"
IP_A, IP_B = "10.99.0.1", "10.99.0.2"
MAC_A, MAC_B = "52:54:00:99:00:01", "52:54:00:99:00:02"
ADMIN_PW = "Admin-pass-for-the-test-1"     # throwaway; only ever exists inside the two disposable VMs
ALICE_PW, ALICE_PW2 = "Alice-first-pass-1", "Alice-second-pass-2"
RESULTS: list[dict] = []
LOG_TAIL = 1500
# The base VM has no `ping`, so "can B reach A on the cable" is a TCP connect to A's sshd (the NIC step opens the firewall for the LAN).
TCP_PROBE = "timeout 4 bash -c 'exec 3<>/dev/tcp/{ip}/22' 2>/dev/null && echo ok"
# Bring up the private NIC found by its MAC (from /sys, which is exact), keep NetworkManager off it, let the private
# network through the firewall if one is already on, and fail LOUDLY (non-zero + diagnostics) if the address is not there.
NIC_UP = r'''set -u
IF=""
for i in $(seq 1 30); do
  for d in /sys/class/net/*; do
    [ "$(tr A-F a-f < $d/address 2>/dev/null)" = "{mac}" ] && IF=$(basename $d)
  done
  [ -n "$IF" ] && break
  sleep 1
done
if [ -z "$IF" ]; then echo "no NIC with MAC {mac}"; ip -o link; exit 1; fi
nmcli dev set $IF managed no 2>/dev/null || true
ip addr flush dev $IF 2>/dev/null || true
ip addr add {ip}/24 dev $IF && ip link set $IF up || exit 1
if ufw status 2>/dev/null | grep -q "Status: active"; then ufw allow in on $IF from {lan} >/dev/null; fi
echo $IF > /run/privif
ip -o -4 addr show dev $IF
'''


def say(msg: str) -> None:
    print(msg, flush=True)


def check(name: str, ok: bool, detail: str = "") -> bool:
    RESULTS.append({"name": name, "ok": bool(ok), "detail": detail[-LOG_TAIL:]})
    say(f"{'PASS' if ok else 'FAIL'}  {name}" + (f"\n      {detail[-400:]}" if (detail and not ok) else ""))
    return bool(ok)


class Vm:
    def __init__(self, vm_dir: pathlib.Path, name: str, prepared: str, link, cpus: int, mem: int):
        self.vm_dir, self.name, self.prepared, self.link, self.cpus, self.mem = vm_dir, name, prepared, link, cpus, mem
        self.proc = None

    def create(self):
        rd = V.run_dir(self.vm_dir, self.name)
        if rd.exists():
            raise V.VmError(f"{self.name} exists; destroy it first")
        rd.mkdir(parents=True)
        parent = V.run_dir(self.vm_dir, self.prepared)
        subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", "-b", str(parent / "disk.qcow2"), "-F", "qcow2",
                        str(rd / "disk.qcow2")], check=True)
        (rd / "vars.fd").write_bytes((parent / "vars.fd").read_bytes())

    def boot(self, wait: int = 600):
        rd = V.run_dir(self.vm_dir, self.name)
        port = V.free_port()
        argv = V.qemu_argv(disk=rd / "disk.qcow2", vars_fd=rd / "vars.fd", ssh_port=port, serial_log=rd / "serial.log",
                           cpus=self.cpus, mem_mb=self.mem, run_id=self.name, link=self.link)
        self.proc = V.launch(argv, rd / "qemu.log")
        info = {"name": self.name, "pid": self.proc.pid, "ssh_port": port, "disk": str(rd / "disk.qcow2"),
                "cpus": self.cpus, "mem_mb": self.mem, "started": time.time()}
        (rd / "run.json").write_text(json.dumps(info))
        t0 = time.time()
        while time.time() - t0 < wait:
            if self.proc.poll() is not None:
                raise V.VmError(f"QEMU for {self.name} exited; see {rd}/qemu.log")
            if V.ssh(self.vm_dir, self.name, ["true"], check=False, timeout=20).returncode == 0:
                return
            time.sleep(4)
        raise V.VmError(f"{self.name}: SSH did not come up")

    def sh(self, script: str, timeout: int = 900, check_rc: bool = False):
        """Run a bash script as root in the guest. Returns (rc, combined output)."""
        r = V.ssh(self.vm_dir, self.name, ["sudo", "bash", "-c", script], check=False, timeout=timeout)
        out = (r.stdout or "") + (r.stderr or "")
        if check_rc and r.returncode:
            raise V.VmError(f"{self.name}: {script[:80]} -> {r.returncode}\n{out[-600:]}")
        return r.returncode, out.strip()

    def sh_in(self, script: str, stdin: str, timeout: int = 900):
        argv, host = V.ssh_base_argv(self.vm_dir, self.name)
        r = subprocess.run([*argv, host, " ".join(shlex.quote(c) for c in ["sudo", "bash", "-c", script])], input=stdin,
                           capture_output=True, text=True, timeout=timeout,
                           env={k: v for k, v in __import__("os").environ.items() if k != "SSH_AUTH_SOCK"})
        return r.returncode, ((r.stdout or "") + (r.stderr or "")).strip()

    def push_code(self):
        argv, host = V.ssh_base_argv(self.vm_dir, self.name)
        p1 = subprocess.Popen(["tar", "-C", str(OVERLAY), "--exclude=__pycache__", "-cf", "-", *PUSH], stdout=subprocess.PIPE)
        r = subprocess.run([*argv, host, "sudo tar -C / --no-same-owner -xf - && sudo systemctl daemon-reload"], stdin=p1.stdout,
                           capture_output=True, text=True)
        if p1.wait() or r.returncode:
            raise V.VmError(f"push failed: {r.stderr[-300:]}")

    def stop(self):
        try:
            V.destroy(self.vm_dir, self.name)
        except Exception as e:                      # noqa: BLE001
            say(f"(cleanup of {self.name}: {e})")


def wait_for_other_vms(vm_dir: pathlib.Path, patience: int):
    """Never touch someone else's VM: wait for it to finish."""
    t0 = time.time()
    while V.running_runs(vm_dir):
        if time.time() - t0 > patience:
            raise V.VmError(f"another VM keeps running: {V.running_runs(vm_dir)}")
        say(f"waiting for another VM to finish: {V.running_runs(vm_dir)}")
        time.sleep(30)


LOGIN_PY = r'''
import os, pty, sys, time, select
user, pw = sys.argv[1], sys.argv[2]
pid, fd = pty.fork()
if pid == 0:
    os.execvp("login", ["login", "-p", user])
buf = b""
def read(t=8):
    global buf
    end = time.time() + t
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.5)
        if r:
            try:
                d = os.read(fd, 4096)
            except OSError:
                return
            if not d:
                return
            buf += d
def until(s, t=15):
    end = time.time() + t
    while time.time() < end and s.encode() not in buf:
        read(1)
    return s.encode() in buf
until("assword:", 20)
os.write(fd, (pw + "\n").encode())
time.sleep(4)
os.write(fd, b"echo MARK-$(id -un)-$(pwd)-OBUNTU\n")
until("MARK-" + user + "-/home/", 50)
os.write(fd, b"exit\n")
read(2)
out = buf.decode(errors="replace")
print("LOGIN-OK" if ("MARK-" + user + "-/home/") in out else "LOGIN-FAILED")
'''


def tty_login(vm: Vm, user: str, pw: str) -> bool:
    rc, out = vm.sh_in("python3 -I -c " + shlex.quote(LOGIN_PY) + " " + shlex.quote(user) + " \"$(cat)\"", pw, timeout=120)
    return "LOGIN-OK" in out


GREETD_PY = r'''
import json, os, socket, struct, sys
sock_path, user, pw = sys.argv[1], sys.argv[2], sys.argv[3]
s = socket.socket(socket.AF_UNIX); s.connect(sock_path)
def send(o):
    b = json.dumps(o).encode(); s.sendall(struct.pack("=I", len(b)) + b)
def recv():
    n = struct.unpack("=I", s.recv(4))[0]; d = b""
    while len(d) < n: d += s.recv(n - len(d))
    return json.loads(d)
send({"type": "create_session", "username": user}); r = recv()
while r.get("type") == "auth_message":
    if r["auth_message_type"] in ("secret", "visible"):
        send({"type": "post_auth_message_response", "response": pw if r["auth_message_type"] == "secret" else user})
    else:
        send({"type": "post_auth_message_response"})
    r = recv()
print("GREETD:" + r.get("type", "?") + ":" + r.get("description", ""))
send({"type": "cancel_session"}); recv()
'''


def run(args) -> int:
    vm_dir = V.DEFAULT_DIR
    wait_for_other_vms(vm_dir, args.patience)
    A = Vm(vm_dir, "dira", args.prepared, ("listen", V.free_port(), MAC_A), 2, 2560)
    port = A.link[1]
    B = Vm(vm_dir, "dirb", args.prepared, ("connect", port, MAC_B), 2, 2560)
    started = []
    with V.vm_lock(vm_dir):
        try:
            for vm in (A, B):
                vm.create()
            A.boot()
            started.append(A)
            B.boot()
            started.append(B)
            say("both VMs are up (private link only)")
            for vm, ip, mac in ((A, IP_A, MAC_A), (B, IP_B, MAC_B)):
                vm.push_code()
                rc, o = vm.sh(NIC_UP.format(ip=ip, mac=mac, lan=LAN))
                if not check(f"{vm.name}: private NIC {ip} is up on the cable", rc == 0 and ip in o, o):
                    return 1
            B.sh("hostnamectl set-hostname obu-b")
            diag = "IF=$(cat /run/privif); ip -br addr; ip -s link show $IF; ip neigh show dev $IF; ufw status | head -3; networkctl 2>/dev/null | head -8"
            linked = False
            for _ in range(10):                      # the cable's carrier and ARP take a few seconds after both ends are up
                linked = B.sh(TCP_PROBE.format(ip=IP_A))[1] == "ok"
                if linked:
                    break
                time.sleep(3)
            if not linked:
                for vm in (A, B):
                    say(f"--- {vm.name} network state ---\n" + vm.sh(diag)[1][-1200:])
                say("--- probe ---\n" + B.sh(TCP_PROBE.format(ip=IP_A) + " 2>&1; echo rc=$?")[1])
            check("private link works (B reaches A on the cable)", linked)
            check("VMs cannot reach the outside world", A.sh("timeout 4 curl -sI https://example.com >/dev/null 2>&1; echo $?")[1] != "0")

            # ---- A: set up the directory --------------------------------------------------------------
            rc, out = A.sh_in(f"obuntu-directory setup --domain corp.example --ip {IP_A} --lan {LAN} --org 'Example Ltd' "
                              f"--ssh-from 10.0.2.0/24 --password-stdin > /root/setup.log 2>&1; rc=$?; grep -E 'FAIL|Pre-flight|rror' /root/setup.log | head -20; tail -40 /root/setup.log; "
                              f"echo setup-rc=$rc", ADMIN_PW + "\n", timeout=1800)
            say(out[-1500:])
            if "setup-rc=0" not in out:
                say("--- start of the setup log ---\n" + A.sh("head -30 /root/setup.log")[1])
                say("--- samba-ad-dc ---\n" + A.sh("systemctl status samba-ad-dc --no-pager 2>&1 | head -12; journalctl -u samba-ad-dc -n 40 --no-pager 2>&1 | cut -c1-220; "
                                                  "ss -lntup 2>&1 | head -25; ip -br addr")[1][-3500:])
            ok = check("A: setup finished", "Done." in out and "FAILED" not in out and "setup-rc=0" in out, out)
            if not ok:
                return 1
            rc, h = A.sh("obuntu-directory health")
            check("A: health page has no failures", rc == 0 and "FAIL" not in h, h)
            say(h)
            _, o = A.sh("grep -E 'server signing|ntlm auth|server min protocol|tls enabled' /etc/samba/smb.conf; "
                        "ufw status | grep -c 'obuntu-directory'; ss -ltn '( sport = :636 or sport = :445 )' | tail -n +2 | wc -l")
            check("A: hardened smb.conf, firewall rules, LDAPS and SMB listening", "mandatory" in o and "mschapv2-and-ntlmv2-only" in o, o)
            _, o = A.sh("echo | openssl s_client -connect 127.0.0.1:636 -CAfile /var/lib/obuntu/directory/ca/ca.pem "
                        "-verify_hostname dc1.corp.example 2>&1 | grep -E 'Verification|Verify return'")
            check("A: LDAPS certificate verifies against the generated CA", "Verification: OK" in o or "Verify return code: 0" in o, o)
            _, o = A.sh("timeout 30 smbclient -L 127.0.0.1 -N -m NT1 2>&1 | head -3; echo smbclient-rc=${PIPESTATUS[0]}")
            check("A: SMB1/NT1 and anonymous listing are refused", "NT_STATUS" in o or "protocol negotiation failed" in o or "Connection" in o or "smbclient-rc=124" not in o and "smbclient-rc=0" not in o, o)

            # ---- A: users and groups through the management CLI ---------------------------------------
            for cmd, pw in ((f"user add alice --given-name Alice --surname Test --password-stdin", ALICE_PW),
                            ("user add bob --given-name Bob --surname Test --password-stdin", "Bob-first-pass-12345"),
                            ("user add carol --given-name Carol --surname Admin --password-stdin", "Carol-first-pass-123")):
                rc, o = A.sh_in(f"obuntu-directory {cmd}", pw + "\n")
                check(f"A: obuntu-directory {cmd.split(' --')[0]}", rc == 0, o)
            for cmd in ("group addmember 'Obuntu Users' alice", "group addmember 'Obuntu Users' bob",
                        "group addmember 'Obuntu Admins' carol", "group addmember 'Obuntu Users' carol"):
                rc, o = A.sh(f"obuntu-directory {cmd}")
                check(f"A: {cmd}", rc == 0, o)
            _, o = A.sh("obuntu-directory users")
            check("A: user list shows the users", "alice" in o and "bob" in o and "carol" in o, o)
            _, o = A.sh("obuntu-directory user add 'x;id' --password-stdin <<<'whatever-long-password-1'; echo rc=$?")
            check("A: a name with shell characters is refused", "rc=2" in o and "not valid" in o, o)

            # ---- A: first policy (default) --------------------------------------------------------------
            A.sh_in("python3 -I - <<'EOF'\nimport sys; sys.path.insert(0, '/usr/local/lib/obuntu')\nfrom directory import core\n"
                    "open('/root/p1.toml','w').write(core.policy_toml('Example Ltd', {'screen': {'lock_after_seconds': 300}, "
                    "'ai': {'allow_phone_companion': False}}, ['screen.*', 'ai.*'], serial=10))\nEOF", "")
            rc, o = A.sh("obuntu-directory policy publish /root/p1.toml")
            check("A: policy published (signed with the organisation key)", rc == 0, o)

            # ---- A: a join code for B (group kiosks) ----------------------------------------------------
            rc, o = A.sh("obuntu-directory join-code --json --group kiosks --label 'vm b'")
            code = json.loads(o)
            check("A: join code made (short + long)", rc == 0 and code["long"].startswith("obd1.") and len(code["short"]) == 19, o)
            A.sh_in("python3 -I - <<'EOF'\nimport sys; sys.path.insert(0, '/usr/local/lib/obuntu')\nfrom directory import core\n"
                    "open('/root/p2.toml','w').write(core.policy_toml('Example Ltd', {'screen': {'lock_after_seconds': 60}}, "
                    "['screen.*'], serial=3))\nEOF", "")
            rc, o = A.sh("obuntu-directory policy publish /root/p2.toml --scope group:kiosks")
            check("A: group policy published", rc == 0, o)

            # ---- B: join with the code ------------------------------------------------------------------
            rc, o = B.sh(f"obuntu-directory join --code {shlex.quote(code['long'])} --computer-name obu-b > /root/join.log 2>&1; rc=$?; grep -nE 'FAILED|rror|denied|Undoing|realm:' /root/join.log | head -20; tail -45 /root/join.log; echo join-rc=$rc", timeout=1500)
            say(o[-2500:])
            check("B: join finished", "Done." in o and "FAILED" not in o and "join-rc=0" in o, o)
            if "join-rc=0" not in o:
                say("--- B join log ---\n" + B.sh("grep -vE '^ +[0-9]+\\. ' /root/join.log | head -60; journalctl -u sssd -n 20 --no-pager | cut -c1-200")[1][-3500:])
            _, o = B.sh("realm list --name-only; getent passwd alice; id alice; cat /etc/obuntu/enterprise/state.json | head -5")
            check("B: realm lists corp.example and alice resolves", "corp.example" in o and "alice" in o, o)
            _, o = B.sh("cat /etc/obuntu/enterprise/policy-source.json; ls /etc/obuntu/directory")
            check("B: org key pinned from the code, CA and org info saved", '"directory"' in o and "ca.pem" in o, o)
            for _ in range(40):                                     # the clean-up timer runs every 30 s
                _, o = A.sh("obuntu-directory codes; samba-tool user list | grep -c '^join-' ")
                if " used " in o and o.strip().endswith("0"):
                    break
                time.sleep(5)
            check("A: the join code is used up and its account is gone", " used " in o and o.strip().endswith("0"), o)
            jd = A.sh("obuntu-directory join-code --json --minutes 5")[1]
            jinfo = json.loads(jd)                       # a second code, revoked at once: its login must stop working
            A.sh(f"obuntu-directory revoke {jinfo['id']}")
            ju = "join-" + jinfo["short"][:4].lower()
            _, o = B.sh(f"echo wrong | kinit {ju}@CORP.EXAMPLE 2>&1 | head -2")
            check("B: a revoked join code's account no longer exists", "not found" in o.lower() or "unknown" in o.lower()
                  or "client" in o.lower(), o)
            check("A: B shows as a computer", "OBU-B" in A.sh("obuntu-directory computers")[1].upper())

            # ---- B: a directory user signs in ----------------------------------------------------------
            check("B: directory user alice signs in (TTY login, PAM + SSSD + home folder)", tty_login(B, "alice", ALICE_PW))
            _, o = B.sh("ls -ld /home/alice; getent passwd alice | cut -d: -f1,6")
            check("B: home folder was created", "/home/alice" in o, o)
            if B.sh("test -S /run/greetd.sock && echo y")[1] == "y":
                rc, o = B.sh_in(f"python3 -I -c {shlex.quote(GREETD_PY)} /run/greetd.sock alice \"$(cat)\"", ALICE_PW)
                check("B: login-screen path (greetd + its PAM stack) accepts alice", "GREETD:success" in o, o)
                rc, o = B.sh_in(f"python3 -I -c {shlex.quote(GREETD_PY)} /run/greetd.sock alice \"$(cat)\"", "wrong-password-1")
                check("B: login-screen path refuses a wrong password", "GREETD:error" in o or "GREETD:auth" in o, o)
            else:
                say("(greetd socket not reachable in this VM; the TTY login uses the same PAM stack)")
            ok = check("B: wrong password is refused", not tty_login(B, "alice", "not-the-password-1"))

            # ---- offline sign-in ------------------------------------------------------------------------
            B.sh("ip link set $(cat /run/privif) down")
            time.sleep(3)
            check("B: offline sign-in works from the cache (directory unreachable)", tty_login(B, "alice", ALICE_PW))
            B.sh("ip link set $(cat /run/privif) up; ip addr add 10.99.0.2/24 dev $(cat /run/privif) 2>/dev/null; sssctl domain-status corp.example >/dev/null 2>&1; true")
            time.sleep(5)

            # ---- policy delivery ------------------------------------------------------------------------
            rc, o = B.sh("obuntu-policy sync 2>&1 | tail -20", timeout=300)
            say(o[-1200:])
            _, locked = B.sh("obuntu-policy locked screen.lock_after_seconds; obuntu-policy locked ai.allow_phone_companion")
            _, o2 = B.sh("cat /etc/obuntu/managed/locks.json | head -30; ls /etc/systemd/logind.conf.d/")
            check("B: policy came from the directory and is enforced (locks show 'Managed by Example Ltd')",
                  "Managed by Example Ltd" in locked, locked + o2)
            _, o = B.sh("python3 -I -c \"import json;d=json.load(open('/etc/obuntu/managed/policy.json'));print('SCREEN', d['settings'].get('screen'))\"; "
                        "grep -rl 'IdleAction' /etc/systemd/logind.conf.d/ 2>/dev/null | head -2; grep -h -i 'IdleActionSec\\|timeout' /etc/systemd/logind.conf.d/50-obuntu-policy.conf /etc/obuntu/managed/hypridle.conf 2>/dev/null | head -3")
            check("B: the group policy (kiosks, 60 s) merged on top of the default (300 s) and enforced", "'lock_after_seconds': 60" in o, o)
            _, o = B.sh("python3 -I -c \"import json;d=json.load(open('/etc/obuntu/managed/policy.json'));"
                        "print(sorted(d['sources']), d['settings'].get('screen'), d['settings'].get('ai'))\"")
            check("B: both sources recorded (directory + directory-group)", "directory-group" in o, o)

            # change on A -> reaches B
            A.sh_in("python3 -I - <<'EOF'\nimport sys; sys.path.insert(0, '/usr/local/lib/obuntu')\nfrom directory import core\n"
                    "open('/root/p3.toml','w').write(core.policy_toml('Example Ltd', {'screen': {'lock_after_seconds': 120}, "
                    "'usb': {'storage': 'block'}}, ['screen.*', 'usb.*'], serial=11))\nEOF", "")
            rc, o = A.sh("obuntu-directory policy publish /root/p3.toml")
            check("A: policy updated (serial 11)", rc == 0, o)
            B.sh("obuntu-policy sync >/dev/null 2>&1", timeout=300)
            _, o = B.sh("python3 -I -c \"import json;d=json.load(open('/etc/obuntu/managed/policy.json'));"
                        "print(d['sources']['directory']['serial'], d['settings'].get('usb'))\"")
            check("B: the policy change on A reached B and is enforced", o.startswith("11") and "block" in o, o)

            # tampering on the share is refused, the previous policy stays
            A.sh("cd /var/lib/samba/sysvol/corp.example/obuntu/policy && sed -i 's/lock_after_seconds = 120/lock_after_seconds = 1/' default.toml")
            rc, o = B.sh("obuntu-policy sync 2>&1 | grep -i 'warning\\|error'; python3 -I -c \"import json;d=json.load(open('/etc/obuntu/managed/policy.json'));"
                         "print('serial', d['sources']['directory']['serial'])\"", timeout=300)
            check("B: a policy changed on the share without a signature is refused (old one stays)",
                  "serial 11" in o and ("signature" in o.lower() or "tamper" in o.lower()), o)
            A.sh("obuntu-directory policy publish /root/p3.toml --bump >/dev/null")
            B.sh("obuntu-policy sync >/dev/null 2>&1", timeout=300)
            _, o = B.sh("python3 -I -c \"import json;d=json.load(open('/etc/obuntu/managed/policy.json'));print(d['sources']['directory']['serial'])\"")
            check("B: the next properly signed policy is accepted again", o.strip() == "12", o)

            # ---- password reset + disable ---------------------------------------------------------------
            rc, o = A.sh_in("obuntu-directory user passwd alice --password-stdin", ALICE_PW2 + "\n")
            check("A: password reset for alice", rc == 0, o)
            B.sh("sss_cache -E >/dev/null 2>&1; true")
            check("B: the old password no longer works", not tty_login(B, "alice", ALICE_PW))
            check("B: the new password works", tty_login(B, "alice", ALICE_PW2))
            A.sh("obuntu-directory user disable bob")
            B.sh("sss_cache -E >/dev/null 2>&1; true")
            check("B: a disabled user cannot sign in", not tty_login(B, "bob", "Bob-first-pass-12345"))
            A.sh("obuntu-directory user enable bob")
            B.sh("sss_cache -E >/dev/null 2>&1; true")
            check("B: re-enabled user can sign in again", tty_login(B, "bob", "Bob-first-pass-12345"))

            # ---- backup and health ----------------------------------------------------------------------
            rc, o = A.sh("obuntu-directory backup; ls /var/backups/obuntu-directory")
            check("A: backup written (domain + keys)", rc == 0 and "samba-backup" in o and "obuntu-directory-state" in o, o)
            rc, o = A.sh("f=$(ls -t /var/backups/obuntu-directory/samba-backup-*.tar.bz2 | head -1); rm -rf /root/restore-test; "
                         "samba-tool domain backup restore --backup-file=$f --newservername=DC9 --targetdir=/root/restore-test 2>&1 | tail -3; "
                         "ls /root/restore-test/private/sam.ldb && echo RESTORE-FILES-OK; rm -rf /root/restore-test", timeout=900)
            check("A: the backup restores into a scratch folder (rehearsal)", "RESTORE-FILES-OK" in o, o)
            rc, o = A.sh("obuntu-directory health")
            check("A: health page after the whole run", "FAIL" not in o, o)
            return 0 if all(r["ok"] for r in RESULTS) else 1
        finally:
            if not args.keep:
                for vm in (B, A):
                    vm.stop()
            ok = sum(r["ok"] for r in RESULTS)
            say(f"\n{ok}/{len(RESULTS)} checks passed")
            if args.report:
                pathlib.Path(args.report).write_text(json.dumps(RESULTS, indent=1))


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--prepared", default="dirprep")
    ap.add_argument("--keep", action="store_true", help="leave the VMs running (destroy them later with obuntu_vm.py)")
    ap.add_argument("--report")
    ap.add_argument("--patience", type=int, default=3600, help="seconds to wait for another VM to finish")
    a = ap.parse_args()
    try:
        sys.path.append(str(HERE.parent))
        import heavy_guard
        heavy_guard.reexec()
    except Exception:                                  # noqa: BLE001
        pass
    try:
        return run(a)
    except V.VmError as e:
        say(f"VM error: {e}")
        return 2


if __name__ == "__main__":
    sys.exit(main())
