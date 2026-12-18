"""Smart file & URL opener for Obuntu (``obuntu-open``).

Fixes headless silent failures when opening ``Terminal=true`` handlers (e.g.
``nvim.desktop`` for ``.md`` files) on Hyprland, and shows a native Quickshell
``obuntu-form`` dialog with curated ``(Recommended)`` app installers and
instant terminal fallbacks whenever no handler is installed (or ``--choose``
is requested).

Pure Python stdlib, zero bloat, and fully injectable via :class:`Runtime` for
hermetic unit tests.
"""
from __future__ import annotations

import argparse
from dataclasses import dataclass, field
import json
import mimetypes
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
from typing import Any, Callable, Mapping, TextIO
from urllib.parse import unquote, urlparse

# Extensions always refined to text/markdown even when xdg-mime reports text/plain.
MARKDOWN_EXTS = frozenset({".md", ".markdown", ".mdx", ".mkd", ".mdown"})

# Common text / code / config extensions (safe to offer terminal reading even if empty).
TEXT_EXTS = MARKDOWN_EXTS | frozenset({
    ".txt", ".text", ".log", ".cfg", ".conf", ".ini", ".env",
    ".json", ".jsonc", ".toml", ".yaml", ".yml", ".xml", ".csv", ".tsv",
    ".py", ".pyi", ".sh", ".bash", ".zsh", ".fish",
    ".js", ".mjs", ".cjs", ".ts", ".tsx", ".jsx",
    ".rs", ".go", ".c", ".h", ".cc", ".cpp", ".hpp", ".java", ".kt", ".rb", ".php", ".lua",
    ".qml", ".css", ".scss", ".html", ".htm", ".sql", ".nix", ".vim", ".el",
    ".rst", ".org", ".tex", ".diff", ".patch",
})

# Known binary extensions that should never be UTF-8 sniffed as plain text.
BINARY_EXTS = frozenset({
    ".pdf",
    ".docx", ".doc", ".odt", ".xlsx", ".xls", ".ods", ".pptx", ".ppt", ".odp", ".rtf",
    ".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp", ".avif", ".ico", ".tiff", ".tif",
    ".mp4", ".mkv", ".webm", ".mov", ".avi", ".m4v", ".mpeg", ".mpg", ".wmv",
    ".mp3", ".flac", ".ogg", ".wav", ".m4a", ".opus", ".aac", ".wma",
    ".kdbx",
    ".zip", ".tar", ".gz", ".bz2", ".xz", ".zst", ".7z", ".rar", ".deb", ".rpm", ".iso", ".img",
})

EXT_MIME_FALLBACK: dict[str, str] = {
    ".md": "text/markdown",
    ".markdown": "text/markdown",
    ".mdx": "text/markdown",
    ".mkd": "text/markdown",
    ".mdown": "text/markdown",
    ".txt": "text/plain",
    ".pdf": "application/pdf",
    ".docx": "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    ".doc": "application/msword",
    ".odt": "application/vnd.oasis.opendocument.text",
    ".xlsx": "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    ".xls": "application/vnd.ms-excel",
    ".ods": "application/vnd.oasis.opendocument.spreadsheet",
    ".pptx": "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    ".ppt": "application/vnd.ms-powerpoint",
    ".odp": "application/vnd.oasis.opendocument.presentation",
    ".rtf": "application/rtf",
    ".png": "image/png",
    ".jpg": "image/jpeg",
    ".jpeg": "image/jpeg",
    ".webp": "image/webp",
    ".gif": "image/gif",
    ".bmp": "image/bmp",
    ".svg": "image/svg+xml",
    ".avif": "image/avif",
    ".mp4": "video/mp4",
    ".mkv": "video/x-matroska",
    ".webm": "video/webm",
    ".mov": "video/quicktime",
    ".avi": "video/x-msvideo",
    ".mp3": "audio/mpeg",
    ".flac": "audio/flac",
    ".ogg": "audio/ogg",
    ".wav": "audio/wav",
    ".m4a": "audio/mp4",
    ".opus": "audio/opus",
    ".kdbx": "application/x-keepass2",
}

OFFICE_EXTS = frozenset({
    ".docx", ".doc", ".odt", ".xlsx", ".xls", ".ods", ".pptx", ".ppt", ".odp", ".rtf",
})
OFFICE_MIMES = frozenset({
    "application/msword",
    "application/vnd.ms-excel",
    "application/vnd.ms-powerpoint",
    "application/rtf",
    "text/rtf",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    "application/vnd.oasis.opendocument.text",
    "application/vnd.oasis.opendocument.spreadsheet",
    "application/vnd.oasis.opendocument.presentation",
})

IMAGE_EXTS = frozenset({".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp", ".svg", ".avif"})
MEDIA_EXTS = frozenset({
    ".mp4", ".mkv", ".webm", ".mov", ".avi",
    ".mp3", ".flac", ".ogg", ".wav", ".m4a", ".opus",
})
TEXT_MIMES = frozenset({
    "application/json",
    "application/xml",
    "application/javascript",
    "application/x-javascript",
    "application/x-shellscript",
    "application/x-yaml",
    "application/toml",
})

URL_RE = re.compile(r"^([a-zA-Z][a-zA-Z0-9+.-]*):")
FIELD_CODE_RE = re.compile(r"%(.)")
DEPRECATED_CODES = frozenset({"i", "c", "k", "d", "D", "n", "N", "v", "m"})
TARGET_CODES = frozenset({"f", "F", "u", "U"})
RECURSIVE_OPENERS = frozenset({"xdg-open", "obuntu-open"})

BROWSER_BINARIES = (
    "zen",
    "brave-browser",
    "chromium",
    "chromium-browser",
    "google-chrome-stable",
    "google-chrome",
    "firefox",
)


@dataclass(frozen=True)
class AppRecommendation:
    id: str
    name: str
    description: str
    install_cmd: str
    task_title: str
    recommended: bool = False
    binaries: tuple[str, ...] = ()
    desktop_ids: tuple[str, ...] = ()

    @property
    def label(self) -> str:
        if self.recommended:
            return f"Install {self.name} (Recommended)"
        return f"Install {self.name}"

    @property
    def full_label(self) -> str:
        if self.description:
            return f"{self.label} — {self.description}"
        return self.label

    def to_dict(self) -> dict[str, Any]:
        return {
            "id": self.id,
            "name": self.name,
            "recommended": self.recommended,
            "label": self.label,
            "full_label": self.full_label,
            "hint": self.description,
            "install_cmd": self.install_cmd,
            "task_title": self.task_title,
        }


TEXT_RECOMMENDATIONS: tuple[AppRecommendation, ...] = (
    AppRecommendation(
        id="zed",
        name="Zed",
        description="fast native editor with Markdown preview",
        install_cmd="obuntu-install-item zed",
        task_title="Installing Zed",
        recommended=True,
        binaries=("zed", "zeditor"),
        desktop_ids=("dev.zed.Zed.desktop", "zed.desktop"),
    ),
    AppRecommendation(
        id="vscode",
        name="VS Code",
        description="full-featured editor with Markdown preview",
        install_cmd="obuntu-install-item vscode",
        task_title="Installing VS Code",
        recommended=False,
        binaries=("code",),
        desktop_ids=("code.desktop",),
    ),
    AppRecommendation(
        id="neovim",
        name="Neovim",
        description="fast terminal text editor",
        install_cmd="obuntu-pkg install neovim",
        task_title="Installing Neovim",
        recommended=False,
        binaries=("nvim",),
        desktop_ids=("nvim.desktop",),
    ),
)

PDF_RECOMMENDATIONS: tuple[AppRecommendation, ...] = (
    AppRecommendation(
        id="zathura",
        name="Zathura",
        description="fast PDF viewer",
        install_cmd="obuntu-pkg install zathura",
        task_title="Installing Zathura",
        recommended=True,
        binaries=("zathura",),
        desktop_ids=("org.pwmt.zathura.desktop", "zathura.desktop"),
    ),
)

OFFICE_RECOMMENDATIONS: tuple[AppRecommendation, ...] = (
    AppRecommendation(
        id="libreoffice",
        name="LibreOffice",
        description="full office suite",
        install_cmd="obuntu-pkg install libreoffice",
        task_title="Installing LibreOffice",
        recommended=True,
        binaries=("libreoffice", "soffice"),
        desktop_ids=("libreoffice-startcenter.desktop", "libreoffice-writer.desktop"),
    ),
)

IMAGE_RECOMMENDATIONS: tuple[AppRecommendation, ...] = (
    AppRecommendation(
        id="imv",
        name="imv",
        description="fast Wayland image viewer",
        install_cmd="obuntu-pkg install imv",
        task_title="Installing imv",
        recommended=True,
        binaries=("imv", "imv-wayland"),
        desktop_ids=("imv.desktop",),
    ),
    AppRecommendation(
        id="gimp",
        name="GIMP",
        description="image editor",
        install_cmd="obuntu-pkg install gimp",
        task_title="Installing GIMP",
        recommended=False,
        binaries=("gimp",),
        desktop_ids=("gimp.desktop", "org.gimp.GIMP.desktop"),
    ),
)

MEDIA_RECOMMENDATIONS: tuple[AppRecommendation, ...] = (
    AppRecommendation(
        id="mpv",
        name="mpv",
        description="hardware-accelerated media player",
        install_cmd="obuntu-pkg install mpv",
        task_title="Installing mpv",
        recommended=True,
        binaries=("mpv",),
        desktop_ids=("mpv.desktop",),
    ),
)

KEEPASS_RECOMMENDATIONS: tuple[AppRecommendation, ...] = (
    AppRecommendation(
        id="keepassxc",
        name="KeePassXC",
        description="password manager for .kdbx vaults",
        install_cmd="obuntu-pkg install keepassxc",
        task_title="Installing KeePassXC",
        recommended=True,
        binaries=("keepassxc",),
        desktop_ids=("org.keepassxc.KeePassXC.desktop", "keepassxc.desktop"),
    ),
)


def _default_run(argv: list[str], timeout: float = 10.0) -> tuple[int, str, str]:
    try:
        r = subprocess.run(argv, capture_output=True, text=True, timeout=timeout)
        return r.returncode, r.stdout, r.stderr
    except (OSError, subprocess.SubprocessError) as exc:
        return 127, "", str(exc)


def _default_spawn(argv: list[str]) -> int:
    try:
        subprocess.Popen(
            argv,
            start_new_session=True,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        return 0
    except OSError:
        return 1


def _default_run_interactive(argv: list[str]) -> int:
    try:
        return subprocess.run(argv).returncode
    except OSError:
        return 1


def _default_app_dirs(environ: Mapping[str, str] | None = None) -> list[Path]:
    env = os.environ if environ is None else environ
    home = Path(env.get("HOME", str(Path.home())))
    data_home = Path(env.get("XDG_DATA_HOME") or (home / ".local/share"))
    raw_dirs: list[Path] = [
        data_home / "applications",
        Path("/usr/local/share/applications"),
        Path("/usr/share/applications"),
        Path("/var/lib/flatpak/exports/share/applications"),
        home / ".local/share/flatpak/exports/share/applications",
    ]
    for d in env.get("XDG_DATA_DIRS", "").split(":"):
        if d:
            p = Path(d) / "applications"
            if p not in raw_dirs:
                raw_dirs.append(p)
    seen: list[Path] = []
    for p in raw_dirs:
        if p not in seen:
            seen.append(p)
    return seen


@dataclass
class Runtime:
    """Injectable OS/process boundary so every function is hermetically testable."""

    run: Callable[[list[str], float], tuple[int, str, str]] = _default_run
    spawn: Callable[[list[str]], int] = _default_spawn
    run_interactive: Callable[[list[str]], int] = _default_run_interactive
    which: Callable[[str], str | None] = shutil.which
    app_dirs: Callable[[], list[Path]] | None = None
    is_gui: Callable[[], bool] | None = None
    is_tty: Callable[[], bool] | None = None
    environ: Mapping[str, str] = field(default_factory=lambda: os.environ)
    stderr: TextIO = field(default_factory=lambda: sys.stderr)

    def get_app_dirs(self) -> list[Path]:
        if self.app_dirs is not None:
            return list(self.app_dirs())
        return _default_app_dirs(self.environ)

    def has_gui(self) -> bool:
        if self.is_gui is not None:
            return bool(self.is_gui())
        return bool(self.environ.get("WAYLAND_DISPLAY") or self.environ.get("DISPLAY"))

    def has_tty(self) -> bool:
        if self.is_tty is not None:
            return bool(self.is_tty())
        try:
            return sys.stdin.isatty() and sys.stderr.isatty()
        except Exception:
            return False


def _rt(rt: Runtime | None) -> Runtime:
    return rt if rt is not None else Runtime()


def parse_target(target: str) -> tuple[str, str]:
    """Classify *target* as ``("url", url)`` or ``("path", abs_path)``.

    ``file://`` URLs are stripped and returned as local filesystem paths.
    """
    m = URL_RE.match(target)
    if m:
        scheme = m.group(1).lower()
        # Treat single-letter schemes as local paths (unlikely on Linux, safe guard)
        if len(scheme) > 1 and (target.startswith(f"{scheme}://") or scheme == "mailto"):
            if scheme == "file":
                parsed = urlparse(target)
                local = unquote(parsed.path)
                if local:
                    return "path", os.path.abspath(os.path.expanduser(local))
            return "url", target
    return "path", os.path.abspath(os.path.expanduser(target))


def sniff_utf8_text(path: str, max_bytes: int = 4096) -> bool:
    """Return True if *path* exists and its first *max_bytes* look like UTF-8 text."""
    ext = Path(path).suffix.lower()
    if ext in BINARY_EXTS:
        return False
    try:
        if not os.path.isfile(path):
            return False
        with open(path, "rb") as fh:
            chunk = fh.read(max_bytes)
    except OSError:
        return False
    if not chunk or b"\x00" in chunk:
        return False
    try:
        text = chunk.decode("utf-8")
    except UnicodeDecodeError:
        return False
    # Reject mostly non-printable control data (allow standard whitespace: \t \n \r \f)
    bad = sum(1 for ch in text if ord(ch) < 32 and ch not in "\t\n\r\f")
    return bad <= max(1, len(text) // 100)


def is_text_like(path: str, mime: str) -> bool:
    ext = Path(path).suffix.lower()
    if ext in MARKDOWN_EXTS or ext in TEXT_EXTS:
        return True
    if ext in BINARY_EXTS:
        return False
    if mime.startswith("text/") or mime in TEXT_MIMES:
        return True
    return sniff_utf8_text(path)


def detect_mime(path: str, rt: Runtime | None = None) -> str:
    """Detect MIME type via ``xdg-mime query filetype`` + extension refinement."""
    r = _rt(rt)
    ext = Path(path).suffix.lower()
    mime = ""
    if r.which("xdg-mime"):
        rc, out, _ = r.run(["xdg-mime", "query", "filetype", path], 5.0)
        if rc == 0:
            mime = out.strip().splitlines()[0].strip() if out.strip() else ""

    # Always refine Markdown extensions even when xdg-mime reports text/plain.
    if ext in MARKDOWN_EXTS:
        return "text/markdown"

    if not mime or mime == "application/octet-stream":
        if ext in EXT_MIME_FALLBACK:
            return EXT_MIME_FALLBACK[ext]
        guessed, _ = mimetypes.guess_type(path)
        if guessed:
            return guessed
        if sniff_utf8_text(path):
            return "text/plain"
        return mime or "application/octet-stream"

    return mime


def parse_desktop_file(path: Path) -> dict[str, str] | None:
    """Parse the ``[Desktop Entry]`` section of a ``.desktop`` file."""
    try:
        raw = path.read_text(encoding="utf-8", errors="replace")
    except OSError:
        return None
    in_entry = False
    data: dict[str, str] = {}
    for line in raw.splitlines():
        s = line.strip()
        if not s or s.startswith("#"):
            continue
        if s.startswith("[") and s.endswith("]"):
            if in_entry:
                break
            in_entry = s == "[Desktop Entry]"
            continue
        if not in_entry or "=" not in line:
            continue
        key, val = line.split("=", 1)
        key = key.strip()
        if key not in data:
            data[key] = val.strip()
    return data if data else None


def find_desktop_file(desktop_id: str, rt: Runtime | None = None) -> Path | None:
    """Locate *desktop_id* (e.g. ``nvim.desktop``) across XDG application dirs."""
    if not desktop_id:
        return None
    r = _rt(rt)
    cand_id = desktop_id if desktop_id.endswith(".desktop") else f"{desktop_id}.desktop"
    for d in r.get_app_dirs():
        if not d.is_dir():
            continue
        p = d / cand_id
        if p.is_file():
            return p
        if "-" in cand_id:
            nested = d / cand_id.replace("-", "/", 1)
            if nested.is_file():
                return nested
    return None


def scan_desktop_entries(rt: Runtime | None = None) -> dict[str, tuple[Path, dict[str, str]]]:
    """Return all desktop entries keyed by desktop ID (earlier XDG dirs win)."""
    r = _rt(rt)
    seen: dict[str, tuple[Path, dict[str, str]]] = {}
    for d in r.get_app_dirs():
        if not d.is_dir():
            continue
        for f in sorted(d.rglob("*.desktop")):
            did = str(f.relative_to(d)).replace("/", "-")
            if did in seen:
                continue
            parsed = parse_desktop_file(f)
            if parsed is not None:
                seen[did] = (f, parsed)
    return seen


def _is_executable(prog: str, rt: Runtime) -> bool:
    if not prog:
        return False
    if os.path.isabs(prog):
        return os.path.isfile(prog) and os.access(prog, os.X_OK)
    return rt.which(prog) is not None


def _exec_program(exec_str: str) -> str:
    try:
        words = shlex.split(exec_str)
    except ValueError:
        words = exec_str.split()
    while words and (words[0] == "env" or ("=" in words[0] and not words[0].startswith("/"))):
        words.pop(0)
    return words[0] if words else ""


def verify_desktop_runnable(entry: dict[str, str], rt: Runtime | None = None) -> bool:
    """Verify a ``.desktop`` entry has a real executable and isn't hidden/recursive."""
    r = _rt(rt)
    if entry.get("Type", "Application") != "Application":
        return False
    if entry.get("Hidden", "").lower() == "true":
        return False
    exec_str = entry.get("Exec", "").strip()
    if not exec_str:
        return False
    prog = _exec_program(exec_str)
    if not prog or os.path.basename(prog) in RECURSIVE_OPENERS:
        return False
    try_exec = entry.get("TryExec", "").strip()
    if try_exec and not _is_executable(try_exec, r):
        return False
    return _is_executable(prog, r)


def expand_exec(exec_str: str, target_path: str) -> list[str]:
    """Expand a ``.desktop`` ``Exec=`` line into a safe argv list (zero shell).

    Expands ``%f``/``%F``/``%u``/``%U`` to *target_path*, strips deprecated
    ``%i``/``%c``/``%k`` (and ``%d``/``%D``/``%n``/``%N``/``%v``/``%m``),
    converts ``%%`` to literal ``%``, and appends *target_path* when no target
    field code was present.
    """
    try:
        tokens = shlex.split(exec_str)
    except ValueError:
        tokens = exec_str.split()

    out: list[str] = []
    inserted = False
    for tok in tokens:
        if len(tok) == 2 and tok[0] == "%":
            code = tok[1]
            if code in TARGET_CODES:
                if target_path:
                    out.append(target_path)
                inserted = True
                continue
            if code in DEPRECATED_CODES:
                continue
            if code == "%":
                out.append("%")
                continue

        if "%" not in tok:
            out.append(tok)
            continue

        def _repl(match: re.Match[str]) -> str:
            nonlocal inserted
            code = match.group(1)
            if code == "%":
                return "%"
            if code in TARGET_CODES:
                inserted = True
                return target_path
            if code in DEPRECATED_CODES:
                return ""
            return match.group(0)

        expanded = FIELD_CODE_RE.sub(_repl, tok)
        if expanded:
            out.append(expanded)

    if not inserted and target_path:
        out.append(target_path)
    return out


def _query_xdg_default(mime: str, rt: Runtime) -> str:
    if not mime or not rt.which("xdg-mime"):
        return ""
    rc, out, _ = rt.run(["xdg-mime", "query", "default", mime], 5.0)
    if rc != 0:
        return ""
    lines = [ln.strip() for ln in out.splitlines() if ln.strip()]
    return lines[0] if lines else ""


def _build_handler_info(
    desktop_id: str,
    desktop_path: Path,
    entry: dict[str, str],
    target_path: str,
    rt: Runtime,
) -> dict[str, Any]:
    exec_argv = expand_exec(entry.get("Exec", ""), target_path)
    terminal = entry.get("Terminal", "").strip().lower() == "true"
    app_name = entry.get("Name", "").strip() or desktop_id.removesuffix(".desktop")
    basename = os.path.basename(target_path) or target_path
    if terminal:
        argv = ["obuntu-launch", "terminal", "--title", basename, "--", *exec_argv]
        mode = "terminal"
    elif rt.which("gio"):
        argv = ["gio", "launch", str(desktop_path), target_path]
        mode = "gui"
    else:
        argv = list(exec_argv)
        mode = "gui"
    return {
        "desktop": desktop_id,
        "desktop_path": str(desktop_path),
        "app_name": app_name,
        "terminal": terminal,
        "mode": mode,
        "exec_argv": exec_argv,
        "argv": argv,
    }


def resolve_handler(path: str, rt: Runtime | None = None) -> dict[str, Any]:
    """Resolve MIME type and default ``.desktop`` handler for *path* or URL."""
    r = _rt(rt)
    kind, normalized = parse_target(path)

    if kind == "url":
        scheme = urlparse(normalized).scheme.lower() or "http"
        return {
            "kind": "url",
            "target": normalized,
            "mime": f"x-scheme-handler/{scheme}",
            "handler": {
                "desktop": "",
                "desktop_path": "",
                "app_name": "Default URL handler",
                "terminal": False,
                "mode": "gui",
                "exec_argv": ["xdg-open", normalized],
                "argv": ["xdg-open", normalized],
            },
        }

    if os.path.isdir(normalized):
        dir_argv = (
            ["xdg-open", normalized]
            if r.which("xdg-open")
            else ["obuntu-launch", "files", normalized]
        )
        return {
            "kind": "directory",
            "target": normalized,
            "mime": "inode/directory",
            "handler": {
                "desktop": "",
                "desktop_path": "",
                "app_name": "Files",
                "terminal": False,
                "mode": "gui",
                "exec_argv": dir_argv,
                "argv": dir_argv,
            },
        }

    mime = detect_mime(normalized, r)
    mimes_to_try = [mime]
    if mime == "text/markdown":
        mimes_to_try.append("text/plain")

    handler: dict[str, Any] | None = None
    for candidate_mime in mimes_to_try:
        did = _query_xdg_default(candidate_mime, r)
        if not did:
            continue
        dp = find_desktop_file(did, r)
        if dp is None:
            continue
        entry = parse_desktop_file(dp)
        if entry is None or not verify_desktop_runnable(entry, r):
            continue
        handler = _build_handler_info(did, dp, entry, normalized, r)
        break

    return {
        "kind": "file",
        "target": normalized,
        "mime": mime,
        "handler": handler,
    }


def find_terminal_viewer(
    path: str,
    mime: str,
    rt: Runtime | None = None,
    *,
    exclude_tools: set[str] | None = None,
) -> dict[str, Any] | None:
    """Return the best installed terminal viewer/editor for a readable text file."""
    if not is_text_like(path, mime):
        return None
    r = _rt(rt)
    excluded = exclude_tools or set()
    ext = Path(path).suffix.lower()
    is_md = mime == "text/markdown" or ext in MARKDOWN_EXTS
    basename = os.path.basename(path) or path

    candidates: list[tuple[str, list[str]]] = []
    if is_md:
        candidates.append(("glow", ["glow", "-p", path]))
    candidates.extend([
        ("batcat", ["batcat", "--paging=always", path]),
        ("bat", ["bat", "--paging=always", path]),
        ("nvim", ["nvim", path]),
        ("vim", ["vim", path]),
        ("nano", ["nano", path]),
        ("less", ["less", path]),
    ])

    for tool, cmd in candidates:
        if tool in excluded:
            continue
        if r.which(tool):
            return {
                "tool": tool,
                "cmd": cmd,
                "argv": ["obuntu-launch", "terminal", "--title", basename, "--", *cmd],
            }
    return None


def _file_category(path: str, mime: str) -> str:
    ext = Path(path).suffix.lower()
    if ext == ".pdf" or mime == "application/pdf":
        return "pdf"
    if ext in OFFICE_EXTS or mime in OFFICE_MIMES:
        return "office"
    if ext == ".kdbx" or mime == "application/x-keepass2":
        return "keepass"
    if ext in IMAGE_EXTS or mime.startswith("image/"):
        return "image"
    if ext in MEDIA_EXTS or mime.startswith(("video/", "audio/")):
        return "media"
    if is_text_like(path, mime):
        return "text"
    return "other"


def _recommendation_installed(
    rec: AppRecommendation,
    entries: dict[str, tuple[Path, dict[str, str]]],
    rt: Runtime,
) -> bool:
    for did in rec.desktop_ids:
        if did in entries and verify_desktop_runnable(entries[did][1], rt):
            return True
    for b in rec.binaries:
        if rt.which(b):
            return True
    return False


def recommendations_for(
    path: str,
    mime: str,
    rt: Runtime | None = None,
    *,
    entries: dict[str, tuple[Path, dict[str, str]]] | None = None,
    exclude_installed: bool = True,
) -> list[dict[str, Any]]:
    """Return curated installable app recommendations for *path*/*mime*."""
    r = _rt(rt)
    cat = _file_category(path, mime)
    table: dict[str, tuple[AppRecommendation, ...]] = {
        "text": TEXT_RECOMMENDATIONS,
        "pdf": PDF_RECOMMENDATIONS,
        "office": OFFICE_RECOMMENDATIONS,
        "image": IMAGE_RECOMMENDATIONS,
        "media": MEDIA_RECOMMENDATIONS,
        "keepass": KEEPASS_RECOMMENDATIONS,
    }
    recs = table.get(cat, ())
    if not recs:
        return []
    ent = entries if entries is not None else scan_desktop_entries(r)
    out: list[dict[str, Any]] = []
    for rec in recs:
        if exclude_installed and _recommendation_installed(rec, ent, r):
            continue
        out.append(rec.to_dict())
    return out


def find_installed_apps_for_mime(
    path: str,
    mime: str,
    default_desktop: str,
    rt: Runtime | None = None,
    *,
    entries: dict[str, tuple[Path, dict[str, str]]] | None = None,
) -> list[dict[str, Any]]:
    """Find runnable installed ``.desktop`` apps declaring support for *mime*."""
    r = _rt(rt)
    ent = entries if entries is not None else scan_desktop_entries(r)
    want_mimes = {mime}
    if mime == "text/markdown":
        want_mimes.add("text/plain")
    major = mime.split("/", 1)[0] + "/*" if "/" in mime else ""

    matches: list[dict[str, Any]] = []
    for did, (dp, entry) in ent.items():
        if entry.get("NoDisplay", "").lower() == "true" and did != default_desktop:
            continue
        if not verify_desktop_runnable(entry, r):
            continue
        mimes = set(filter(None, entry.get("MimeType", "").split(";")))
        if did == default_desktop or (want_mimes & mimes) or (major and major in mimes):
            info = _build_handler_info(did, dp, entry, path, r)
            info["is_default"] = did == default_desktop
            matches.append(info)

    matches.sort(key=lambda m: (not m["is_default"], m["app_name"].lower()))
    return matches


def _browser_open_argv(path: str, rt: Runtime) -> list[str]:
    did = _query_xdg_default("x-scheme-handler/https", rt)
    if did:
        dp = find_desktop_file(did, rt)
        if dp is not None:
            entry = parse_desktop_file(dp)
            if entry is not None and verify_desktop_runnable(entry, rt):
                return expand_exec(entry.get("Exec", ""), path)
    for b in BROWSER_BINARIES:
        if rt.which(b):
            return [b, path]
    return ["obuntu-launch", "browser"]


def _parent_dir_argv(path: str, rt: Runtime) -> list[str]:
    parent = os.path.dirname(os.path.abspath(path)) or "/"
    if rt.which("xdg-open"):
        return ["xdg-open", parent]
    return ["obuntu-launch", "files", parent]


def _build_dialog(
    path: str,
    mime: str,
    choose: bool,
    installed_apps: list[dict[str, Any]],
    recommendations: list[dict[str, Any]],
    terminal_fallback: dict[str, Any] | None,
    rt: Runtime,
) -> dict[str, Any]:
    basename = os.path.basename(path) or path
    ext = Path(path).suffix.lower()
    ext_label = f"{ext} files" if ext else "this file"
    cat = _file_category(path, mime)

    options: list[dict[str, str]] = []
    actions: dict[str, dict[str, Any]] = {}

    if choose:
        for app in installed_apps:
            key = f"app:{app['desktop']}"
            lbl = f"{app['app_name']} (Default)" if app.get("is_default") else app["app_name"]
            hint = "Opens in terminal" if app["terminal"] else app["desktop"]
            options.append({"value": key, "label": lbl, "hint": hint})
            actions[key] = {"kind": "spawn", "argv": app["argv"]}

    if terminal_fallback is not None:
        tool = terminal_fallback["tool"]
        lbl = f"Read / edit in terminal ({tool})" if choose else f"Read in terminal ({tool})"
        options.append({
            "value": "terminal_fallback",
            "label": lbl,
            "hint": "Opens immediately without installing anything",
        })
        actions["terminal_fallback"] = {"kind": "spawn", "argv": terminal_fallback["argv"]}

    for rec in recommendations:
        key = f"install:{rec['id']}"
        options.append({
            "value": key,
            "label": rec["label"],
            "hint": rec["hint"],
        })
        actions[key] = {
            "kind": "spawn",
            "argv": ["obuntu-task", rec["task_title"], rec["install_cmd"]],
        }

    if cat == "pdf":
        options.append({
            "value": "open_browser",
            "label": "Open in Browser",
            "hint": "View this PDF in your web browser",
        })
        actions["open_browser"] = {"kind": "spawn", "argv": _browser_open_argv(path, rt)}

    options.append({
        "value": "show_in_files",
        "label": "Show in Files",
        "hint": "Open the containing folder",
    })
    actions["show_in_files"] = {"kind": "spawn", "argv": _parent_dir_argv(path, rt)}

    options.append({
        "value": "browse_apps",
        "label": "Browse Get Apps",
        "hint": "Search the approved Obuntu app catalogue",
    })
    actions["browse_apps"] = {"kind": "spawn", "argv": ["obuntu-pkg", "interactive-install"]}

    if choose:
        title = f"Open {basename} with…"
        text = f"Choose an app for {basename} ({mime})."
        icon = "󰀻"
    else:
        title = f"Open {basename}"
        text = f"No default app is set for {ext_label} ({mime})."
        icon = "󰈙"

    spec = {
        "title": title,
        "text": text,
        "icon": icon,
        "ok": "Open",
        "cancel": "Cancel",
        "fields": [
            {
                "id": "action",
                "type": "choice",
                "label": "Choose an action",
                "options": options,
            }
        ],
    }
    return {"spec": spec, "actions": actions}


def plan_open(path: str, choose: bool = False, rt: Runtime | None = None) -> dict[str, Any]:
    """Compute the full action plan for opening *path* without executing anything."""
    r = _rt(rt)
    resolved = resolve_handler(path, r)
    target = resolved["target"]
    mime = resolved["mime"]
    handler = resolved["handler"]

    if resolved["kind"] in ("url", "directory") and not choose:
        assert handler is not None
        return {
            "target": target,
            "mode": "gui",
            "choose": False,
            "mime": mime,
            "desktop": "",
            "desktop_path": "",
            "app_name": handler["app_name"],
            "terminal": False,
            "argv": handler["argv"],
            "installed_apps": [],
            "recommendations": [],
            "terminal_fallback": None,
            "dialog": None,
        }

    entries = scan_desktop_entries(r) if (choose or handler is None) else None
    default_desktop = handler["desktop"] if handler else ""

    if not choose and handler is not None:
        return {
            "target": target,
            "mode": handler["mode"],
            "choose": False,
            "mime": mime,
            "desktop": handler["desktop"],
            "desktop_path": handler["desktop_path"],
            "app_name": handler["app_name"],
            "terminal": handler["terminal"],
            "argv": handler["argv"],
            "installed_apps": [handler],
            "recommendations": [],
            "terminal_fallback": find_terminal_viewer(target, mime, r),
            "dialog": None,
        }

    installed_apps = (
        find_installed_apps_for_mime(target, mime, default_desktop, r, entries=entries)
        if choose
        else []
    )
    # In --choose, avoid duplicating an already-listed terminal app (e.g. nvim) as the terminal fallback
    # when a dedicated pager like glow/batcat/less is available.
    installed_bins = {
        os.path.basename(_exec_program(entries[a["desktop"]][1].get("Exec", "")))
        for a in installed_apps
        if entries and a["desktop"] in entries
    } if choose else set()
    term_fb = find_terminal_viewer(target, mime, r, exclude_tools=installed_bins)
    if term_fb is None and choose:
        term_fb = find_terminal_viewer(target, mime, r)

    recs = recommendations_for(target, mime, r, entries=entries, exclude_installed=True)
    dialog = _build_dialog(target, mime, choose, installed_apps, recs, term_fb, r)

    return {
        "target": target,
        "mode": "prompt",
        "choose": choose,
        "mime": mime,
        "desktop": default_desktop,
        "desktop_path": handler["desktop_path"] if handler else "",
        "app_name": handler["app_name"] if handler else "",
        "terminal": handler["terminal"] if handler else False,
        "argv": [],
        "installed_apps": installed_apps,
        "recommendations": recs,
        "terminal_fallback": term_fb,
        "dialog": dialog,
    }


def _fallback_cli(plan: dict[str, Any], rt: Runtime) -> int:
    target = plan["target"]
    mime = plan["mime"]
    ext = Path(target).suffix.lower()
    ext_label = f"{ext} files" if ext else "this file"
    print(f"No default app is set for {ext_label} ({mime}).", file=rt.stderr)
    recs = plan.get("recommendations") or []
    if recs:
        top = recs[0]
        print(
            f"Recommended: {top['name']} ({top['hint']}) — install with: {top['install_cmd']}",
            file=rt.stderr,
        )
    term_fb = plan.get("terminal_fallback")
    if term_fb and rt.has_tty():
        return rt.run_interactive(term_fb["cmd"])
    return 1


def open_target(path: str, choose: bool = False, rt: Runtime | None = None) -> int:
    """Resolve and execute the open action for *path* or URL."""
    r = _rt(rt)
    plan = plan_open(path, choose=choose, rt=r)
    mode = plan["mode"]

    if mode in ("gui", "terminal"):
        return r.spawn(plan["argv"])

    dialog = plan.get("dialog") or {}
    spec = dialog.get("spec")
    actions = dialog.get("actions") or {}

    if spec and r.has_gui() and r.which("obuntu-form"):
        rc, out, _ = r.run(["obuntu-form", json.dumps(spec)], 1800.0)
        if rc == 0:
            try:
                data = json.loads(out)
            except ValueError:
                return 1
            if not data.get("ok"):
                return 0
            choice = str(data.get("values", {}).get("action", ""))
            act = actions.get(choice)
            if not act:
                return 0
            return r.spawn(act["argv"])
        if rc == 1:
            return 0  # user cancelled
        # rc == 2 (or other error): shell not running -> fall through to CLI fallback

    return _fallback_cli(plan, r)


def _format_plan_text(plan: dict[str, Any]) -> str:
    lines = [
        f"target: {plan['target']}",
        f"mode:   {plan['mode']}",
        f"mime:   {plan['mime']}",
    ]
    if plan["desktop"]:
        lines.append(f"app:    {plan['app_name']} ({plan['desktop']}, terminal={plan['terminal']})")
    if plan["argv"]:
        lines.append(f"argv:   {shlex.join(plan['argv'])}")
    if plan["terminal_fallback"]:
        lines.append(f"pager:  {shlex.join(plan['terminal_fallback']['cmd'])}")
    for rec in plan["recommendations"]:
        lines.append(f"rec:    {rec['full_label']} [{rec['install_cmd']}]")
    return "\n".join(lines)


def main(argv: list[str] | None = None, rt: Runtime | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="obuntu-open",
        description="Smart file & URL opener with terminal support and app recommendations.",
    )
    parser.add_argument(
        "--choose",
        action="store_true",
        help="Always show the 'Open with…' dialog (installed apps, terminal reader, recommendations).",
    )
    parser.add_argument(
        "--plan",
        action="store_true",
        help="Print the resolved action plan without executing anything.",
    )
    parser.add_argument(
        "--json",
        action="store_true",
        help="Output the resolved action plan as JSON (implies --plan).",
    )
    parser.add_argument("target", help="File path, directory, or URL to open.")
    args = parser.parse_args(argv)

    r = _rt(rt)
    if args.plan or args.json:
        plan = plan_open(args.target, choose=args.choose, rt=r)
        if args.json:
            print(json.dumps(plan, indent=2))
        else:
            print(_format_plan_text(plan))
        return 0

    return open_target(args.target, choose=args.choose, rt=r)


if __name__ == "__main__":
    raise SystemExit(main())
