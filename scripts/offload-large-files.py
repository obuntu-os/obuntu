#!/usr/bin/env python3
"""Move files Cloudflare Pages refuses (over 25 MiB) to R2 and redirect to them.

  offload-large-files.py DIR [--dry-run]

One oversized file makes Pages reject the whole deploy, so no update at all reaches obuntu.dev. The
usual one is a big source archive in the APT pool (qt6-base's is 46 MiB), which has to stay available
with the packages built from it. apt follows redirects and checks the file against the signed index.

Only files under DIR/pool/ are moved; a large file anywhere else is a mistake and stops the deploy.
The R2 name is the file's SHA-256, so a file never changes under a name that was already published.
"""
import hashlib
import pathlib
import subprocess
import sys

LIMIT = 25 * 1024 * 1024
BUCKET, PREFIX, BASE = "obuntu-assets", "apt-large", "https://assets.obuntu.dev"


def sha256(path: pathlib.Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fp:
        for chunk in iter(lambda: fp.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def spellings(rel: str) -> list[str]:
    """The URL paths clients use for a file: apt asks for "+" as "%2b", browsers and curl as "+"."""
    return list(dict.fromkeys("/" + rel.replace("+", plus) for plus in ("+", "%2B", "%2b")))


def plan(root: pathlib.Path) -> list[tuple[pathlib.Path, str]]:
    big = sorted(p for p in root.rglob("*") if p.is_file() and p.stat().st_size > LIMIT)
    stray = [str(p.relative_to(root)) for p in big if p.relative_to(root).parts[0] != "pool"]
    if stray:
        sys.exit("offload-large-files: over Cloudflare Pages' 25 MiB limit and not in pool/: " + ", ".join(stray))
    return [(p, f"{PREFIX}/{sha256(p)}") for p in big]


def main(argv: list[str]) -> int:
    dry = "--dry-run" in argv
    root = pathlib.Path([a for a in argv if not a.startswith("--")][0])
    lines = []
    for path, key in plan(root):
        rel = path.relative_to(root).as_posix()
        if not dry:
            subprocess.run([sys.executable, str(pathlib.Path(__file__).with_name("upload-r2.py")), BUCKET, key, str(path),
                            "application/octet-stream", "public, max-age=31536000, immutable"], check=True)
        lines += [f"{url} {BASE}/{key} 302" for url in spellings(rel)]
        path.unlink()
        print(f"{rel} -> {BASE}/{key}")
    if lines:
        with (root / "_redirects").open("a", encoding="utf-8") as fp:
            fp.write("\n".join(lines) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
