#!/usr/bin/env python3
"""obuntu_vm: throwaway, HEADLESS QEMU virtual machines running Obuntu, for computer-use training data.

  fetch                 download the latest release's amd64 ISO into the cache and sha256-verify it
  build-base            unattended install of that ISO into base.qcow2 (generated throwaway user + key)
  clone NAME            new copy-on-write overlay disk (qcow2 backing file = base.qcow2)
  boot NAME             start the clone headless; prints its localhost-only SSH port
  ssh NAME -- CMD...    run a command in the guest (SSH on 127.0.0.1:<port>, per-build key)
  push NAME SRC... DEST / pull NAME SRC DEST    copy files in / out (scp)
  destroy NAME          stop the clone's QEMU (only the PID this tool started) and delete its files
  status                what exists and what is running
  capture               clone + boot + sync overlay/usr + run the guest capture script + copy back + destroy

Everything lives under the VM directory (default ~/obuntu-models/vm, never in git):
  obuntu-<ver>-amd64.iso (+ .sha256)   verified ISO
  base/base.qcow2, base/vars.fd        installed image (read-only once built) + its UEFI variables
  base/base.json, base/id_ed25519      generated throwaway user, password and SSH key (mode 600)
  runs/<name>/                         clone disk, UEFI vars copy, serial log, run.json (pid, port)

Isolation (checked by check_isolation() before every QEMU start; unit-tested):
  * -display none, -nodefaults, virtio-gpu-pci WITHOUT virgl/OpenGL: software rendering only in the guest.
    No VNC/SPICE, no GPU or PCI passthrough, no /dev/dri, no host input or USB devices, no shared folders.
  * KVM acceleration; at most 4 vCPUs and 8 GiB RAM; started under `nice -n 10`; one VM at a time (lock).
  * user-mode NAT networking; the only host forward is SSH, bound to 127.0.0.1.
  * the guest learns it is a datagen VM from an SMBIOS product name set here, plus a marker file written
    by the install seed; the guest capture script refuses to run anywhere else.
Compositors (Hyprland) only ever run inside the guest. This tool never starts one on the host.
"""
from __future__ import annotations

import argparse
import contextlib
import fcntl
import hashlib
import json
import os
import pathlib
import re
import secrets
import shlex
import shutil
import socket
import subprocess
import sys
import time
import urllib.request
from typing import Any, Iterator

HERE = pathlib.Path(__file__).resolve().parent
REPO = HERE.parents[1]
DEFAULT_DIR = pathlib.Path(os.environ.get("OBUNTU_VM_DIR") or (pathlib.Path.home() / "obuntu-models" / "vm"))
DEFAULT_DATA = pathlib.Path(os.environ.get("OBUNTU_DATA_DIR") or (pathlib.Path.home() / "obuntu-models" / "data"))
GH_REPO = "obuntu-os/obuntu"

MAX_CPUS = 4
MAX_MEM_MB = 8192
SMBIOS_PRODUCT = "obuntu-datagen-vm"      # what the guest guard looks for in /sys/class/dmi/id/product_name
MARKER = "/etc/obuntu-datagen/disposable"  # written into the guest by the install seed
SCREEN = (1920, 1080)
CPU_MODEL_ID = "Obuntu-Virtual-CPU"  # the host's CPU name would otherwise show up in guest screenshots
OVMF_CODE = ("/usr/share/OVMF/OVMF_CODE_4M.fd", "/usr/share/ovmf/OVMF.fd")
OVMF_VARS = ("/usr/share/OVMF/OVMF_VARS_4M.fd",)
SSH_OPTS = ["-F", "/dev/null", "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null",
            "-o", "LogLevel=ERROR", "-o", "BatchMode=yes", "-o", "IdentitiesOnly=yes", "-o", "ConnectTimeout=5",
            "-o", "ServerAliveInterval=15"]
NAME_RE = re.compile(r"^[a-z0-9][a-z0-9-]{0,40}$")


class VmError(SystemExit):
    pass


# ------------------------------------------------------------------------------------------------ release
def parse_release(body: str, sums: str, arch: str = "amd64") -> dict[str, str]:
    """ISO name, URL and sha256 from a release body (link) and its SHA256SUMS asset. Pure; unit-tested."""
    m = re.search(rf"\((https://[^)\s]+/(obuntu-[0-9.]+-{arch}\.iso))\)", body)
    if not m:
        raise VmError(f"no {arch} ISO link in the release notes")
    url, name = m.group(1), m.group(2)
    sha = ""
    for line in sums.splitlines():
        parts = line.split()
        if len(parts) == 2 and parts[1].lstrip("*") == name and re.fullmatch(r"[0-9a-f]{64}", parts[0]):
            sha = parts[0]
    if not sha:
        raise VmError(f"{name} is not listed in SHA256SUMS")
    if not url.startswith("https://"):
        raise VmError("refusing a non-https ISO URL")
    return {"name": name, "url": url, "sha256": sha}


def _gh_get(url: str) -> bytes:
    req = urllib.request.Request(url, headers={"Accept": "application/vnd.github+json",
                                               "User-Agent": "obuntu-vm-tool"})
    tok = os.environ.get("GH_TOKEN") or os.environ.get("GITHUB_TOKEN")
    if tok and url.startswith("https://api.github.com/"):
        req.add_header("Authorization", f"Bearer {tok}")
    with urllib.request.urlopen(req, timeout=60) as r:
        return r.read()


def latest_release(repo: str = GH_REPO, arch: str = "amd64") -> dict[str, str]:
    rel = json.loads(_gh_get(f"https://api.github.com/repos/{repo}/releases/latest"))
    sums_url = next((a["url"] for a in rel.get("assets", []) if a["name"] == "SHA256SUMS"), None)
    if not sums_url:
        raise VmError("latest release has no SHA256SUMS asset")
    req = urllib.request.Request(sums_url, headers={"Accept": "application/octet-stream",
                                                    "User-Agent": "obuntu-vm-tool"})
    tok = os.environ.get("GH_TOKEN") or os.environ.get("GITHUB_TOKEN")
    if tok:
        req.add_header("Authorization", f"Bearer {tok}")
    with urllib.request.urlopen(req, timeout=60) as r:
        sums = r.read().decode()
    info = parse_release(rel.get("body") or "", sums, arch)
    info["tag"] = rel.get("tag_name", "")
    return info


def sha256_file(path: pathlib.Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 22), b""):
            h.update(chunk)
    return h.hexdigest()


def fetch_iso(vm_dir: pathlib.Path, info: dict[str, str]) -> pathlib.Path:
    """Download (resumable) to <name>.part, verify sha256, then rename. A verified ISO is never re-fetched."""
    vm_dir.mkdir(parents=True, exist_ok=True)
    iso = vm_dir / info["name"]
    stamp = vm_dir / (info["name"] + ".sha256")
    if iso.is_file() and stamp.is_file() and stamp.read_text().split()[0] == info["sha256"]:
        return iso
    part = vm_dir / (info["name"] + ".part")
    if iso.is_file():
        iso.rename(part)
    if not (part.is_file() and sha256_file(part) == info["sha256"]):
        subprocess.run(["curl", "-fL", "--retry", "5", "-C", "-", "-o", str(part), info["url"]], check=True)
    got = sha256_file(part)
    if got != info["sha256"]:
        raise VmError(f"sha256 mismatch for {part.name}: got {got}, expected {info['sha256']} (file kept for resume)")
    part.rename(iso)
    stamp.write_text(f"{got}  {info['name']}\n")
    return iso


def cached_iso(vm_dir: pathlib.Path) -> pathlib.Path:
    for stamp in sorted(vm_dir.glob("obuntu-*-amd64.iso.sha256"), reverse=True):
        iso = vm_dir / stamp.name[:-len(".sha256")]
        if iso.is_file():
            return iso
    raise VmError(f"no verified ISO in {vm_dir}: run `obuntu_vm.py fetch` first")


# ------------------------------------------------------------------------------------------------ seed
def gen_credentials() -> dict[str, str]:
    """A throwaway account, new for every base build. Never a real person's account."""
    user = "demo" + secrets.token_hex(2)
    return {"username": user, "password": secrets.token_urlsafe(18), "hostname": "obuntu-demo",
            "realname": "Demo User"}


def hash_password(password: str) -> str:
    r = subprocess.run(["openssl", "passwd", "-6", "-stdin"], input=password + "\n", capture_output=True,
                       text=True, check=True)
    h = r.stdout.strip()
    if not h.startswith("$6$"):
        raise VmError("openssl did not return a SHA-512 crypt hash")
    return h


def iso_late_commands() -> list[str]:
    """The released ISO's own late-commands (iso/autoinstall/user-data): same Obuntu install path as users get."""
    return [
        "mkdir -p /target/tmp/obuntu-install",
        "cp -a /cdrom/obuntu-overlay /target/tmp/obuntu-install/overlay",
        "cp -a /cdrom/obuntu-repo /target/tmp/obuntu-install/repo",
        "cp /cdrom/install-obuntu-overlay.sh /target/tmp/obuntu-install/install-obuntu-overlay.sh",
        "chmod +x /target/tmp/obuntu-install/install-obuntu-overlay.sh",
        "mkdir -p /target/tmp/obuntu-install/offline",
        "if [ -d /cdrom/obuntu-offline ]; then mount --bind /cdrom/obuntu-offline /target/tmp/obuntu-install/offline || true; fi",
        "curtin in-target --target=/target -- /tmp/obuntu-install/install-obuntu-overlay.sh "
        "/tmp/obuntu-install/overlay /tmp/obuntu-install/repo /tmp/obuntu-install/offline",
        "umount /target/tmp/obuntu-install/offline 2>/dev/null || true",
        "rm -rf /target/tmp/obuntu-install",
    ]


def datagen_late_commands(user: str) -> list[str]:
    """Throwaway-VM-only changes: marker, passwordless sudo for the demo user, greetd autologin into the
    Obuntu session, SSH through ufw, accessibility on for Qt/GTK/browsers. Never used on a real install."""
    if not re.fullmatch(r"[a-z][a-z0-9]{1,30}", user):
        raise VmError(f"bad generated username {user!r}")
    t = "/target"
    env_conf = (
        "QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1\\nQT_ACCESSIBILITY=1\\nGTK_A11Y=atspi\\n"
        "GNOME_ACCESSIBILITY=1\\nACCESSIBILITY_ENABLED=1\\nNO_AT_BRIDGE=0\\n")
    return [
        f"mkdir -p {t}/etc/obuntu-datagen",
        f"sh -c 'echo \"throwaway Obuntu datagen VM: built by tools/vm/obuntu_vm.py; demo data only\" > {t}{MARKER}'",
        f"sh -c 'echo \"{user} ALL=(ALL) NOPASSWD:ALL\" > {t}/etc/sudoers.d/90-obuntu-datagen && chmod 0440 {t}/etc/sudoers.d/90-obuntu-datagen'",
        # greetd autologin into the normal Obuntu session (the default_session greeter stays configured)
        f"sh -c 'printf \"\\n[initial_session]\\ncommand = \\\"/usr/local/bin/obuntu-session\\\"\\nuser = \\\"{user}\\\"\\n\" >> {t}/etc/greetd/config.toml'",
        # ufw is enabled by Obuntu: allow SSH once at boot (only reachable through QEMU's 127.0.0.1 forward)
        f"sh -c 'printf \"[Unit]\\nDescription=Obuntu datagen: allow SSH\\nAfter=ufw.service\\n[Service]\\nType=oneshot\\nExecStart=-/usr/sbin/ufw allow 22/tcp\\n[Install]\\nWantedBy=multi-user.target\\n\" > {t}/etc/systemd/system/obuntu-datagen-ssh.service'",
        "curtin in-target --target=/target -- systemctl enable obuntu-datagen-ssh.service ssh.service",
        f"mkdir -p {t}/home/{user}/.config/environment.d",
        f"sh -c 'printf \"{env_conf}\" > {t}/home/{user}/.config/environment.d/90-obuntu-datagen.conf'",
        f"curtin in-target --target=/target -- chown -R {user}:{user} /home/{user}/.config",
        # the session must not lock or blank while captures run
        f"curtin in-target --target=/target -- sh -c 'mkdir -p /home/{user}/.config/obuntu && "
        f"touch /home/{user}/.config/obuntu/datagen && chown -R {user}:{user} /home/{user}/.config/obuntu'",
    ]


def make_user_data(creds: dict[str, str], pw_hash: str, pubkey: str) -> str:
    """cloud-init user-data with the autoinstall config. JSON is valid YAML, so tests can json.loads it."""
    if not pubkey.startswith("ssh-ed25519 "):
        raise VmError("expected an ed25519 public key")
    cfg = {"autoinstall": {
        "version": 1,
        "source": {"id": "ubuntu-server-minimal", "search_drivers": False},
        "locale": "en_US.UTF-8",
        "keyboard": {"layout": "us"},
        "timezone": "Etc/UTC",
        "identity": {"hostname": creds["hostname"], "username": creds["username"], "realname": creds["realname"],
                     "password": pw_hash},
        "ssh": {"install-server": True, "allow-pw": False, "authorized-keys": [pubkey.strip()]},
        "storage": {"layout": {"name": "direct"}},
        "updates": "security",
        "apt": {"fallback": "continue-anyway", "geoip": False, "preserve_sources_list": False},
        "late-commands": iso_late_commands() + datagen_late_commands(creds["username"]),
        "shutdown": "poweroff",
    }}
    return "#cloud-config\n" + json.dumps(cfg, indent=1) + "\n"


def write_seed(dest: pathlib.Path, user_data: str, instance_id: str) -> pathlib.Path:
    """NoCloud seed ISO (volume label CIDATA) found by cloud-init in the live installer."""
    src = dest / "seed"
    src.mkdir(parents=True, exist_ok=True)
    (src / "user-data").write_text(user_data)
    (src / "meta-data").write_text(f"instance-id: {instance_id}\nlocal-hostname: obuntu-demo\n")
    iso = dest / "seed.iso"
    subprocess.run(["xorriso", "-as", "mkisofs", "-quiet", "-V", "CIDATA", "-J", "-R", "-o", str(iso),
                    str(src / "user-data"), str(src / "meta-data")], check=True)
    return iso


# ------------------------------------------------------------------------------------------------ qemu
def first_existing(paths: tuple[str, ...]) -> str:
    for p in paths:
        if pathlib.Path(p).is_file():
            return p
    raise VmError(f"none of {paths} exists (apt install ovmf)")


def qemu_argv(*, disk: pathlib.Path, vars_fd: pathlib.Path, ssh_port: int, serial_log: pathlib.Path,
              cpus: int = MAX_CPUS, mem_mb: int = MAX_MEM_MB, cdroms: tuple[pathlib.Path, ...] = (),
              kernel: pathlib.Path | None = None, initrd: pathlib.Path | None = None, append: str = "",
              ovmf_code: str | None = None, no_reboot: bool = False, run_id: str = "",
              vsock_cid: int = 0, link: tuple[str, int, str] | None = None) -> list[str]:
    """The full QEMU command line. Pure; check_isolation() and the unit tests hold it to the rules.

    `link` = ("listen" | "connect", port, mac) adds a second NIC wired to the other VM of a pair through a
    loopback TCP socket on 127.0.0.1 (a private VM-to-VM cable: it reaches nothing else), and then the NAT NIC
    is `restrict=on` too: the guest can only be reached over the SSH forward and cannot reach anything outside."""
    code = ovmf_code or first_existing(OVMF_CODE)
    argv = [
        "qemu-system-x86_64", "-name", "obuntu-datagen", "-nodefaults", "-no-user-config",
        "-machine", "q35,accel=kvm", "-cpu", f"host,model-id={CPU_MODEL_ID}", "-smp", str(cpus), "-m", str(mem_mb),
        "-display", "none", "-monitor", "none", "-serial", f"file:{serial_log}",
        # software graphics only: plain virtio-gpu (2D), no virgl/gl, no host GPU
        "-device", f"virtio-gpu-pci,xres={SCREEN[0]},yres={SCREEN[1]}",
        "-drive", f"if=pflash,format=raw,unit=0,readonly=on,file={code}",
        "-drive", f"if=pflash,format=raw,unit=1,file={vars_fd}",
        "-drive", f"file={disk},if=virtio,format=qcow2,discard=unmap,cache=writeback",
        "-netdev", f"user,id=n0{',restrict=on' if link else ''},hostfwd=tcp:127.0.0.1:{int(ssh_port)}-:22",
        "-device", "virtio-net-pci,netdev=n0",
        "-device", "virtio-rng-pci",
        "-smbios", f"type=1,manufacturer=Obuntu,product={SMBIOS_PRODUCT},serial={run_id or 'base'}",
    ]
    if link:
        role, lport, mac = link
        if role not in ("listen", "connect") or not re.fullmatch(r"52:54:00:[0-9a-f]{2}:[0-9a-f]{2}:[0-9a-f]{2}", mac):
            raise VmError(f"bad private link {link!r}")
        argv += ["-netdev", f"socket,id=n1,{role}=127.0.0.1:{int(lport)}",
                 "-device", f"virtio-net-pci,netdev=n1,mac={mac}"]
    for i, cd in enumerate(cdroms):
        argv += ["-drive", f"file={cd},media=cdrom,if=ide,index={i},readonly=on"]
    if kernel:
        argv += ["-kernel", str(kernel), "-initrd", str(initrd), "-append", append]
    if no_reboot:
        argv.append("-no-reboot")
    if vsock_cid:
        # optional host<->guest channel for the agent layer (obuntu-agentd --vsock-port); not a network
        if not 3 <= int(vsock_cid) <= 0xFFFFFFFE:
            raise VmError(f"bad vsock guest CID {vsock_cid}")
        argv += ["-device", f"vhost-vsock-pci,guest-cid={int(vsock_cid)}"]
    check_isolation(argv)
    return argv


# substrings that must not appear anywhere, and flags that must not be used at all
FORBIDDEN = ("virgl", "gl=on", "vfio", "usb-host", "virtiofs", "vhost-user", "/dev/dri", "egl-headless",
             "pci-assign", "smb=", "guestfwd", "input-linux", "hostfwd=udp", "spice", "vnc")
FORBIDDEN_FLAGS = ("-vnc", "-spice", "-virtfs", "-usb", "-usbdevice", "-sdl", "-gtk", "-chardev", "-fsdev",
                   "-net", "-nic", "-vga", "-full-screen", "-object", "-qmp", "-gdb", "-s", "-incoming")


def check_isolation(argv: list[str]) -> None:
    """Refuse any QEMU command line that is not headless, software-only, isolated and within the caps."""
    joined = " ".join(argv)
    for bad in FORBIDDEN:
        if bad in joined:
            raise VmError(f"refusing QEMU command line: contains {bad!r}")
    for flag in FORBIDDEN_FLAGS:
        if flag in argv:
            raise VmError(f"refusing QEMU command line: flag {flag} is not allowed")

    def val(flag: str) -> list[str]:
        return [argv[i + 1] for i, a in enumerate(argv[:-1]) if a == flag]

    if val("-display") != ["none"]:
        raise VmError("refusing: the VM must use -display none")
    if "-nodefaults" not in argv:
        raise VmError("refusing: -nodefaults is required (no default VGA/serial/net devices)")
    smp = val("-smp")
    if len(smp) != 1 or not smp[0].isdigit() or not 1 <= int(smp[0]) <= MAX_CPUS:
        raise VmError(f"refusing: -smp must be 1..{MAX_CPUS}")
    mem = val("-m")
    if len(mem) != 1 or not mem[0].isdigit() or not 512 <= int(mem[0]) <= MAX_MEM_MB:
        raise VmError(f"refusing: -m must be 512..{MAX_MEM_MB} (MiB)")
    for nd in val("-netdev"):
        if re.fullmatch(r"socket,id=n\d,(listen|connect)=127\.0\.0\.1:\d{2,5}", nd):
            continue                                       # the private VM-to-VM link: loopback only, nothing else
        if not nd.startswith("user,"):
            raise VmError("refusing: only user-mode (NAT) networking and the loopback VM-to-VM link are allowed")
        for fwd in re.findall(r"hostfwd=([^,]+)", nd):
            if not fwd.startswith("tcp:127.0.0.1:"):
                raise VmError(f"refusing host forward {fwd!r}: must be bound to 127.0.0.1")
    for dev in val("-device"):
        if dev.startswith("vhost-vsock-pci"):
            # the agent-layer host<->guest channel: exactly one guest CID, nothing else (no chardev, no fds)
            if not re.fullmatch(r"vhost-vsock-pci,guest-cid=\d+", dev):
                raise VmError(f"refusing device {dev!r}")
            continue
        if dev.split(",")[0] not in ("virtio-gpu-pci", "virtio-net-pci", "virtio-rng-pci"):
            raise VmError(f"refusing device {dev!r}")
        if dev.startswith("virtio-gpu") and ("gl" in dev.split(",")[1:] or "blob=" in dev):
            raise VmError("refusing: virtio-gpu must not use OpenGL")
    for drv in val("-drive"):
        f = re.search(r"file=([^,]+)", drv)
        if f and f.group(1).startswith("/dev/"):
            raise VmError(f"refusing raw host device {f.group(1)}")


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


@contextlib.contextmanager
def vm_lock(vm_dir: pathlib.Path) -> Iterator[None]:
    """One VM at a time: an exclusive lock held for as long as a VM this tool started is running."""
    vm_dir.mkdir(parents=True, exist_ok=True)
    with (vm_dir / ".vm.lock").open("w") as f:
        try:
            fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise VmError("another obuntu_vm VM is running (one VM at a time)")
        yield


def running_runs(vm_dir: pathlib.Path) -> list[str]:
    out = []
    for rj in sorted((vm_dir / "runs").glob("*/run.json")):
        info = json.loads(rj.read_text())
        if pid_is_ours(info.get("pid", 0), info.get("disk", "")):
            out.append(rj.parent.name)
    return out


def pid_is_ours(pid: int, disk: str) -> bool:
    """True only for a live QEMU whose command line names this tool's disk: never touch anything else."""
    if not pid or not disk:
        return False
    try:
        cmd = pathlib.Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")
    except OSError:
        return False
    return bool(cmd) and cmd[0].endswith(b"qemu-system-x86_64") and any(disk.encode() in c for c in cmd)


def launch(argv: list[str], log: pathlib.Path) -> subprocess.Popen:
    check_isolation(argv)
    # nice -n 10 execs QEMU, so the Popen PID is QEMU's PID
    return subprocess.Popen(["nice", "-n", "10", *argv], stdin=subprocess.DEVNULL,
                            stdout=log.open("ab"), stderr=subprocess.STDOUT, start_new_session=True)


def proc_usage(pid: int) -> dict[str, Any]:
    """Peak RSS and CPU seconds of a process (for the report)."""
    out: dict[str, Any] = {}
    try:
        for line in pathlib.Path(f"/proc/{pid}/status").read_text().splitlines():
            if line.startswith(("VmHWM:", "VmRSS:")):
                k, v = line.split(":", 1)
                out[k.lower() + "_mb"] = round(int(v.split()[0]) / 1024)
        st = pathlib.Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
        tck = os.sysconf("SC_CLK_TCK")
        out["cpu_seconds"] = round((int(st[11]) + int(st[12])) / tck, 1)
    except (OSError, IndexError, ValueError):
        pass
    return out


def stop_pid(pid: int, disk: str, timeout: float = 30) -> None:
    if not pid_is_ours(pid, disk):
        return
    os.kill(pid, 15)
    end = time.time() + timeout
    while time.time() < end and pid_is_ours(pid, disk):
        time.sleep(0.5)
    if pid_is_ours(pid, disk):
        os.kill(pid, 9)


# ------------------------------------------------------------------------------------------------ base
def extract_boot(iso: pathlib.Path, dest: pathlib.Path) -> tuple[pathlib.Path, pathlib.Path]:
    k, i = dest / "vmlinuz", dest / "initrd"
    subprocess.run(["xorriso", "-indev", str(iso), "-osirrox", "on", "-extract", "/casper/vmlinuz", str(k),
                    "-extract", "/casper/initrd", str(i)], check=True, capture_output=True)
    return k, i


def build_base(vm_dir: pathlib.Path, *, cpus: int, mem_mb: int, disk_gb: int, timeout: int, force: bool) -> None:
    base = vm_dir / "base"
    if (base / "base.qcow2").exists() and not force:
        raise VmError(f"{base}/base.qcow2 exists (use --force to rebuild)")
    iso = cached_iso(vm_dir)
    if base.exists():
        for f in base.iterdir():
            f.chmod(0o600)
        shutil.rmtree(base)
    work = vm_dir / "build"
    shutil.rmtree(work, ignore_errors=True)
    base.mkdir(parents=True)
    work.mkdir(parents=True)
    os.chmod(base, 0o700)
    creds = gen_credentials()
    key = base / "id_ed25519"
    subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "obuntu-datagen", "-f", str(key)],
                   check=True)
    pub = key.with_suffix(".pub").read_text()
    ud = make_user_data(creds, hash_password(creds["password"]), pub)
    seed = write_seed(work, ud, f"obuntu-datagen-{secrets.token_hex(4)}")
    kernel, initrd = extract_boot(iso, work)
    disk = base / "base.qcow2"
    subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", str(disk), f"{disk_gb}G"], check=True)
    vars_fd = base / "vars.fd"
    shutil.copyfile(first_existing(OVMF_VARS), vars_fd)
    serial = work / "install-serial.log"
    argv = qemu_argv(disk=disk, vars_fd=vars_fd, ssh_port=free_port(), serial_log=serial, cpus=cpus,
                     mem_mb=mem_mb, cdroms=(iso, seed), kernel=kernel, initrd=initrd,
                     append="autoinstall ds=nocloud console=ttyS0,115200 ---", no_reboot=True, run_id="install")
    t0 = time.time()
    with vm_lock(vm_dir):
        proc = launch(argv, work / "qemu.log")
        print(f"installing (QEMU pid {proc.pid}, serial log {serial}) ...", flush=True)
        peak: dict[str, Any] = {}
        try:
            while proc.poll() is None:
                if time.time() - t0 > timeout:
                    raise VmError(f"install did not finish within {timeout}s (see {serial})")
                peak = proc_usage(proc.pid) or peak
                time.sleep(10)
        finally:
            if proc.poll() is None:
                stop_pid(proc.pid, str(disk))
    secs = round(time.time() - t0)
    log = serial.read_text(errors="replace") if serial.exists() else ""
    used = json.loads(subprocess.run(["qemu-img", "info", "-U", "--output=json", str(disk)], capture_output=True,
                                     text=True, check=True).stdout).get("actual-size", 0)
    if proc.returncode != 0 or used < 4 << 30:
        print(log[-4000:], file=sys.stderr)
        raise VmError(f"install failed or did not reach the end (QEMU exit {proc.returncode}); see {serial}")
    meta = {"username": creds["username"], "password": creds["password"], "hostname": creds["hostname"],
            "iso": iso.name, "iso_sha256": (vm_dir / (iso.name + ".sha256")).read_text().split()[0],
            "built": time.strftime("%Y-%m-%dT%H:%M:%S"), "install_seconds": secs, "cpus": cpus, "mem_mb": mem_mb,
            "qemu_peak": peak, "note": "throwaway demo account for a disposable VM; not a real person"}
    (base / "base.json").write_text(json.dumps(meta, indent=1))
    os.chmod(base / "base.json", 0o600)
    disk.chmod(0o444)  # clones use it as a read-only backing file
    shutil.copyfile(serial, base / "install-serial.log")
    shutil.rmtree(work)  # seed (with the password hash), kernel, initrd, logs
    print(json.dumps({k: v for k, v in meta.items() if k != "password"}, indent=1))


def load_base(vm_dir: pathlib.Path) -> dict[str, Any]:
    p = vm_dir / "base" / "base.json"
    if not p.is_file():
        raise VmError("no base image: run `obuntu_vm.py build-base` first")
    return json.loads(p.read_text())


# ------------------------------------------------------------------------------------------------ clones
def run_dir(vm_dir: pathlib.Path, name: str) -> pathlib.Path:
    if not NAME_RE.fullmatch(name):
        raise VmError(f"bad clone name {name!r} (lowercase letters, digits, '-')")
    return vm_dir / "runs" / name


def clone(vm_dir: pathlib.Path, name: str) -> pathlib.Path:
    load_base(vm_dir)
    rd = run_dir(vm_dir, name)
    if rd.exists():
        raise VmError(f"clone {name} exists (destroy it first)")
    rd.mkdir(parents=True)
    base = vm_dir / "base"
    subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", "-b", str(base / "base.qcow2"), "-F", "qcow2",
                    str(rd / "disk.qcow2")], check=True)
    shutil.copyfile(base / "vars.fd", rd / "vars.fd")
    return rd


def boot(vm_dir: pathlib.Path, name: str, *, cpus: int, mem_mb: int, wait: int = 600,
         vsock_cid: int = 0) -> dict[str, Any]:
    rd = run_dir(vm_dir, name)
    if not (rd / "disk.qcow2").is_file():
        raise VmError(f"no clone {name} (run `clone {name}` first)")
    if running_runs(vm_dir):
        raise VmError(f"a VM is already running: {running_runs(vm_dir)} (one VM at a time)")
    port = free_port()
    argv = qemu_argv(disk=rd / "disk.qcow2", vars_fd=rd / "vars.fd", ssh_port=port,
                     serial_log=rd / "serial.log", cpus=cpus, mem_mb=mem_mb, run_id=name, vsock_cid=vsock_cid)
    proc = launch(argv, rd / "qemu.log")
    info = {"name": name, "pid": proc.pid, "ssh_port": port, "disk": str(rd / "disk.qcow2"), "cpus": cpus,
            "mem_mb": mem_mb, "started": time.time(), "vsock_cid": vsock_cid or None}
    (rd / "run.json").write_text(json.dumps(info, indent=1))
    t0 = time.time()
    while time.time() - t0 < wait:
        if proc.poll() is not None:
            raise VmError(f"QEMU exited with {proc.returncode}; see {rd}/qemu.log")
        if ssh(vm_dir, name, ["true"], check=False, timeout=20).returncode == 0:
            info["boot_seconds"] = round(time.time() - t0)
            (rd / "run.json").write_text(json.dumps(info, indent=1))
            return info
        time.sleep(5)
    raise VmError(f"SSH did not come up within {wait}s; see {rd}/serial.log")


def ssh_base_argv(vm_dir: pathlib.Path, name: str, tool: str = "ssh") -> tuple[list[str], str]:
    meta = load_base(vm_dir)
    info = json.loads((run_dir(vm_dir, name) / "run.json").read_text())
    port_flag = "-p" if tool == "ssh" else "-P"
    argv = [tool, *SSH_OPTS, "-i", str(vm_dir / "base" / "id_ed25519"), port_flag, str(info["ssh_port"])]
    return argv, f"{meta['username']}@127.0.0.1"


def ssh(vm_dir: pathlib.Path, name: str, cmd: list[str], *, check: bool = True, timeout: float | None = None,
        capture: bool = True, stdin: Any = None, stdout: Any = None) -> subprocess.CompletedProcess:
    argv, dest = ssh_base_argv(vm_dir, name)
    env = {k: v for k, v in os.environ.items() if k != "SSH_AUTH_SOCK"}  # never offer the host's agent keys
    remote = " ".join(shlex.quote(c) for c in cmd)
    kw: dict[str, Any] = {"env": env, "timeout": timeout, "stdin": stdin if stdin is not None else subprocess.DEVNULL}
    if stdout is not None:
        kw["stdout"] = stdout
    elif capture:
        kw.update(capture_output=True, text=True, errors="replace")
    try:
        r = subprocess.run([*argv, dest, remote], **kw)
    except subprocess.TimeoutExpired:
        r = subprocess.CompletedProcess(argv, 124, "", "timeout")
    if check and r.returncode != 0:
        raise VmError(f"guest command failed ({r.returncode}): {remote}\n{getattr(r, 'stderr', '') or ''}")
    return r


def push(vm_dir: pathlib.Path, name: str, srcs: list[str], dest: str) -> None:
    argv, host = ssh_base_argv(vm_dir, name, "scp")
    subprocess.run([*argv, "-r", *srcs, f"{host}:{dest}"], check=True,
                   env={k: v for k, v in os.environ.items() if k != "SSH_AUTH_SOCK"})


def pull_tar(vm_dir: pathlib.Path, name: str, guest_dir: str, dest: pathlib.Path) -> None:
    """Copy a guest directory back with tar over SSH (fast for many small files)."""
    dest.mkdir(parents=True, exist_ok=True)
    argv, host = ssh_base_argv(vm_dir, name)
    env = {k: v for k, v in os.environ.items() if k != "SSH_AUTH_SOCK"}
    p1 = subprocess.Popen([*argv, host, f"tar -C {shlex.quote(guest_dir)} -cf - ."], stdout=subprocess.PIPE, env=env)
    subprocess.run(["tar", "-C", str(dest), "--no-same-owner", "-xf", "-"], stdin=p1.stdout, check=True)
    if p1.wait() != 0:
        raise VmError("copying results out of the guest failed")


def overlay_sync_paths(overlay: pathlib.Path) -> list[str]:
    """What sync_overlay copies, relative to the overlay root: usr, plus the systemd units when present."""
    paths = ["usr"]
    for rel in ("etc/systemd/user", "etc/systemd/system"):
        if (overlay / rel).is_dir():
            paths.append(rel)
    return paths


def sync_overlay(vm_dir: pathlib.Path, name: str, overlay: pathlib.Path = REPO / "overlay") -> None:
    """Copy this checkout's overlay/usr (Obuntu's scripts, Quickshell QML, menus, themes) over the clone's
    copy and restart the clone's shell, so captures show the branch's desktop rather than the release's.
    Only ever applied to a throwaway clone; the base image and the host are untouched."""
    argv, host = ssh_base_argv(vm_dir, name)
    env = {k: v for k, v in os.environ.items() if k != "SSH_AUTH_SOCK"}
    p1 = subprocess.Popen(["tar", "-C", str(overlay), "--exclude=__pycache__", "-cf", "-",
                           *overlay_sync_paths(overlay)],
                          stdout=subprocess.PIPE)
    r = subprocess.run([*argv, host, "sudo tar -C / --no-same-owner -xf -"], stdin=p1.stdout, env=env,
                       capture_output=True, text=True)
    if p1.wait() != 0 or r.returncode != 0:
        raise VmError(f"overlay sync failed: {r.stderr[-500:]}")
    # new/changed units: best-effort (the user manager or its bus may not be up yet)
    ssh(vm_dir, name, ["sh", "-c", "sudo systemctl daemon-reload; "
                       "XDG_RUNTIME_DIR=/run/user/$(id -u) systemctl --user daemon-reload"], check=False, timeout=60)
    restart = ("export XDG_RUNTIME_DIR=/run/user/$(id -u) WAYLAND_DISPLAY=wayland-1 "
               "HYPRLAND_INSTANCE_SIGNATURE=$(ls /run/user/$(id -u)/hypr/ | tail -n1); "
               # what the newer obuntu-session does before Hyprland reads its config, then reload it
               "c=${XDG_CONFIG_HOME:-$HOME/.config}; mkdir -p $c/hypr $c/obuntu; "
               "obuntu-display write >/dev/null 2>&1 || touch $c/hypr/monitors.conf; "
               "obuntu-titlebars write >/dev/null 2>&1 || touch $c/obuntu/titlebars.conf; "
               "obuntu-theme-set --apply-corners >/dev/null 2>&1; [ -f $c/obuntu/corners.conf ] || "
               "echo '# theme default' > $c/obuntu/corners.conf; "
               "/usr/local/lib/obuntu/sh/init-user.sh >/dev/null 2>&1; hyprctl reload >/dev/null; sleep 2; "
               "hyprctl dispatch exec obuntu-shell-launcher >/dev/null; "
               "for i in $(seq 60); do qs -p /usr/share/obuntu/quickshell/shell.qml ipc show 2>/dev/null "
               "| grep -q 'target panel' && exit 0; sleep 1; done; exit 1")
    if ssh(vm_dir, name, ["sh", "-c", restart], check=False, timeout=120).returncode != 0:
        raise VmError("the clone's shell did not come back with IPC after the overlay sync")


def destroy(vm_dir: pathlib.Path, name: str) -> dict[str, Any]:
    rd = run_dir(vm_dir, name)
    usage: dict[str, Any] = {}
    rj = rd / "run.json"
    if rj.is_file():
        info = json.loads(rj.read_text())
        if pid_is_ours(info.get("pid", 0), info.get("disk", "")):
            usage = proc_usage(info["pid"])
            with contextlib.suppress(Exception):  # polite shutdown first
                ssh(vm_dir, name, ["sudo", "systemctl", "poweroff"], check=False, timeout=15)
                end = time.time() + 40
                while time.time() < end and pid_is_ours(info["pid"], info["disk"]):
                    time.sleep(1)
            stop_pid(info["pid"], info["disk"])
    if rd.exists():
        shutil.rmtree(rd)
    return usage


# ------------------------------------------------------------------------------------------------ capture
def wait_for_session(vm_dir: pathlib.Path, name: str, wait: int = 300) -> None:
    t0 = time.time()
    probe = ("d=/run/user/$(id -u); ls \"$d\"/hypr/*/.socket.sock >/dev/null 2>&1 && "
             "pgrep -u $(id -u) -x qs >/dev/null || pgrep -u $(id -u) -f 'quickshell|qs -p' >/dev/null")
    while time.time() - t0 < wait:
        if ssh(vm_dir, name, ["sh", "-c", probe], check=False, timeout=20).returncode == 0:
            return
        time.sleep(5)
    r = ssh(vm_dir, name, ["sh", "-c", "journalctl -b -u greetd --no-pager | tail -40; ls -la /run/user/*/ 2>&1"],
            check=False, timeout=30)
    raise VmError(f"the guest's Hyprland session did not start within {wait}s\n{r.stdout}")


def capture(vm_dir: pathlib.Path, data_dir: pathlib.Path, *, cpus: int, mem_mb: int, target: int,
            themes: int, keep: bool, extra: list[str], per_scene: int = 16,
            sync: bool = True) -> dict[str, Any]:
    name = "cap-" + time.strftime("%Y%m%d-%H%M%S")
    out = data_dir / "grounding" / name
    if REPO in out.resolve().parents:
        raise VmError("refusing to write samples inside the repository")
    t0 = time.time()
    report: dict[str, Any] = {"run": name}
    clone(vm_dir, name)
    try:
        with vm_lock(vm_dir):
            info = boot(vm_dir, name, cpus=cpus, mem_mb=mem_mb)
            report["boot_seconds"] = info.get("boot_seconds")
            wait_for_session(vm_dir, name)
            report["session_seconds"] = round(time.time() - t0)
            if sync:  # the v1.3.0 release shell has no Quickshell IPC, so panels can't be opened by script
                sync_overlay(vm_dir, name)
                report["overlay"] = "repo checkout (overlay/usr) synced into the clone"
            else:
                report["overlay"] = "release as installed"
            ssh(vm_dir, name, ["mkdir", "-p", "datagen"])
            push(vm_dir, name, [str(HERE / "guest" / "obuntu_capture.py"),
                                str(HERE / "guest" / "vm_guard.py")], "datagen/")
            cmd = ["env", "OBUNTU_DATAGEN_DISPOSABLE=1", "python3", "datagen/obuntu_capture.py", "--disposable-vm",
                   "--out", "capture", "--target", str(target), "--themes", str(themes), *extra]
            t1 = time.time()
            r = ssh(vm_dir, name, cmd, check=False, capture=False, timeout=6 * 3600)
            report["capture_seconds"] = round(time.time() - t1)
            report["capture_exit"] = r.returncode
            pull_tar(vm_dir, name, "capture", out)
            rj = json.loads((run_dir(vm_dir, name) / "run.json").read_text())
            report["qemu"] = proc_usage(rj["pid"])
            report["vm"] = {"cpus": cpus, "mem_mb": mem_mb}
            if keep:
                report["kept"] = True
                return report
            report["qemu_at_destroy"] = destroy(vm_dir, name)
    finally:
        if not keep and run_dir(vm_dir, name).exists():
            destroy(vm_dir, name)
    ai_datasets = pathlib.Path(os.environ.get("OBUNTU_AI_DIR") or (REPO.parent / "obuntu-ai")) / "tools/datasets"
    if (out / "captures.json").is_file() and (ai_datasets / "gen_ui_grounding.py").is_file():
        sys.path.insert(0, str(ai_datasets))
        import gen_ui_grounding as G  # noqa: E402
        report["records"] = G.build_records(out, limit=100000, seed=7, per_scene=per_scene)
        n = len(json.loads((out / "captures.json").read_text()).get("captures", []))
        report["screenshots"] = n
        if n:
            report["seconds_per_screenshot"] = round(report["capture_seconds"] / n, 2)
    report["total_seconds"] = round(time.time() - t0)
    (out / "run-report.json").write_text(json.dumps(report, indent=1))
    return report


# ------------------------------------------------------------------------------------------------ cli
def build_parser() -> argparse.ArgumentParser:
    ap = argparse.ArgumentParser(prog="obuntu_vm.py", description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--vm-dir", type=pathlib.Path, default=DEFAULT_DIR)
    sub = ap.add_subparsers(dest="cmd", required=True)

    def res(p: argparse.ArgumentParser, mem: int = MAX_MEM_MB) -> None:
        p.add_argument("--cpus", type=int, default=MAX_CPUS)
        p.add_argument("--mem-mb", type=int, default=mem)

    p = sub.add_parser("fetch", help="download + verify the latest amd64 ISO")
    p.add_argument("--repo", default=GH_REPO)
    p = sub.add_parser("build-base", help="unattended install into base.qcow2")
    res(p)
    p.add_argument("--disk-gb", type=int, default=48)
    p.add_argument("--timeout", type=int, default=5400)
    p.add_argument("--force", action="store_true")
    p = sub.add_parser("clone")
    p.add_argument("name")
    p = sub.add_parser("boot")
    p.add_argument("name")
    res(p)
    p = sub.add_parser("ssh")
    p.add_argument("name")
    p.add_argument("command", nargs=argparse.REMAINDER)
    p = sub.add_parser("push")
    p.add_argument("name")
    p.add_argument("paths", nargs="+", help="SRC... DEST")
    p = sub.add_parser("pull")
    p.add_argument("name")
    p.add_argument("guest_dir")
    p.add_argument("dest", type=pathlib.Path)
    p = sub.add_parser("destroy")
    p.add_argument("name")
    p = sub.add_parser("sync-overlay", help="copy this checkout's overlay (usr + systemd units) into a running clone")
    p.add_argument("name")
    sub.add_parser("status")
    p = sub.add_parser("capture", help="clone, boot, capture, copy back, destroy")
    res(p)
    p.add_argument("--data-dir", type=pathlib.Path, default=DEFAULT_DATA)
    p.add_argument("--target", type=int, default=220, help="screenshots to aim for")
    p.add_argument("--themes", type=int, default=4)
    p.add_argument("--keep", action="store_true", help="leave the clone running (debug)")
    p.add_argument("--per-scene", type=int, default=16, help="max grounding records per screenshot")
    p.add_argument("--no-sync-overlay", action="store_true",
                   help="capture the release as installed (default: sync this checkout's overlay/usr into the clone)")
    p.add_argument("extra", nargs=argparse.REMAINDER, help="-- extra args for the guest capture script")
    return ap


def validate_resources(a: argparse.Namespace) -> None:
    if hasattr(a, "cpus") and not 1 <= a.cpus <= MAX_CPUS:
        raise VmError(f"--cpus must be 1..{MAX_CPUS}")
    if hasattr(a, "mem_mb") and not 1024 <= a.mem_mb <= MAX_MEM_MB:
        raise VmError(f"--mem-mb must be 1024..{MAX_MEM_MB}")
    vm_dir = a.vm_dir.resolve()
    if REPO == vm_dir or REPO in vm_dir.parents:
        raise VmError("the VM directory must be outside the git repository")


def main(argv: list[str] | None = None) -> int:
    a = build_parser().parse_args(argv)
    if argv is None and a.cmd in ("build-base", "boot", "capture"):
        # heavy: run in obuntu-heavy.slice (CPU cap from "Background AI work", low priority, paused when hot)
        sys.path.append(str(pathlib.Path(__file__).resolve().parents[1]))
        import heavy_guard
        heavy_guard.reexec()
    validate_resources(a)
    d: pathlib.Path = a.vm_dir.resolve()
    if a.cmd == "fetch":
        info = latest_release(a.repo)
        print(json.dumps({**info, "path": str(fetch_iso(d, info))}, indent=1))
    elif a.cmd == "build-base":
        build_base(d, cpus=a.cpus, mem_mb=a.mem_mb, disk_gb=a.disk_gb, timeout=a.timeout, force=a.force)
    elif a.cmd == "clone":
        print(clone(d, a.name))
    elif a.cmd == "boot":
        print(json.dumps(boot(d, a.name, cpus=a.cpus, mem_mb=a.mem_mb), indent=1))
    elif a.cmd == "ssh":
        cmd = a.command[1:] if a.command[:1] == ["--"] else a.command
        return ssh(d, a.name, cmd or ["true"], check=False, capture=False, stdin=sys.stdin).returncode
    elif a.cmd == "push":
        if len(a.paths) < 2:
            raise VmError("push NAME SRC... DEST")
        push(d, a.name, a.paths[:-1], a.paths[-1])
    elif a.cmd == "pull":
        pull_tar(d, a.name, a.guest_dir, a.dest)
    elif a.cmd == "sync-overlay":
        sync_overlay(d, a.name)
    elif a.cmd == "destroy":
        print(json.dumps(destroy(d, a.name)))
    elif a.cmd == "status":
        runs = sorted(p.name for p in (d / "runs").glob("*")) if (d / "runs").is_dir() else []
        print(json.dumps({"vm_dir": str(d), "base": (d / "base/base.qcow2").is_file(), "clones": runs,
                          "running": running_runs(d) if runs else []}, indent=1))
    elif a.cmd == "capture":
        extra = a.extra[1:] if a.extra[:1] == ["--"] else a.extra
        print(json.dumps(capture(d, pathlib.Path(a.data_dir).resolve(), cpus=a.cpus, mem_mb=a.mem_mb,
                                 target=a.target, themes=a.themes, keep=a.keep, extra=extra,
                                 per_scene=a.per_scene, sync=not a.no_sync_overlay), indent=1))
    return 0


if __name__ == "__main__":
    sys.exit(main())
