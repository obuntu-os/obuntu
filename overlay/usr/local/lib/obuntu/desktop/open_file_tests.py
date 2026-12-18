"""Hermetic unit tests for desktop.open_file (obuntu-open).

Run:
    (cd overlay/usr/local/lib/obuntu && python3 -m unittest -v desktop.open_file_tests)
"""
from __future__ import annotations

import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402

_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import contextlib
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest

from desktop import open_file as of


class FakeEnv:
    """Self-contained fake environment for open_file.Runtime."""

    def __init__(self, tmp_root: Path):
        self.root = tmp_root
        self.apps_dir = tmp_root / "applications"
        self.apps_dir.mkdir(parents=True, exist_ok=True)
        self.bins: set[str] = {"xdg-mime", "xdg-open", "gio", "obuntu-form", "obuntu-launch"}
        self.filetypes: dict[str, str] = {}
        self.defaults: dict[str, str] = {}
        self.form_reply: tuple[int, str, str] = (1, '{"ok": false}', "")
        self.gui: bool = True
        self.tty: bool = False
        self.spawned: list[list[str]] = []
        self.interactive: list[list[str]] = []
        self.ran: list[list[str]] = []
        self.stderr = io.StringIO()

    def write_desktop(self, desktop_id: str, body: str) -> Path:
        p = self.apps_dir / desktop_id
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(f"[Desktop Entry]\nType=Application\n{body}\n", encoding="utf-8")
        return p

    def runtime(self) -> of.Runtime:
        def fake_which(name: str) -> str | None:
            if name in self.bins:
                return f"/usr/bin/{name}"
            return None

        def fake_run(argv: list[str], timeout: float = 10.0) -> tuple[int, str, str]:
            self.ran.append(list(argv))
            if argv[:3] == ["xdg-mime", "query", "filetype"]:
                p = argv[3]
                if p in self.filetypes:
                    return 0, self.filetypes[p] + "\n", ""
                return 0, "", ""
            if argv[:3] == ["xdg-mime", "query", "default"]:
                mime = argv[3]
                val = self.defaults.get(mime, "")
                return 0, (val + "\n" if val else ""), ""
            if argv and argv[0] == "obuntu-form":
                return self.form_reply
            return 0, "", ""

        def fake_spawn(argv: list[str]) -> int:
            self.spawned.append(list(argv))
            return 0

        def fake_interactive(argv: list[str]) -> int:
            self.interactive.append(list(argv))
            return 0

        return of.Runtime(
            run=fake_run,
            spawn=fake_spawn,
            run_interactive=fake_interactive,
            which=fake_which,
            app_dirs=lambda: [self.apps_dir],
            is_gui=lambda: self.gui,
            is_tty=lambda: self.tty,
            environ={},
            stderr=self.stderr,
        )


class ExpandExecTests(unittest.TestCase):
    def test_field_codes_and_deprecated_stripping(self):
        self.assertEqual(
            of.expand_exec("nvim %F", "/tmp/README.md"),
            ["nvim", "/tmp/README.md"],
        )
        self.assertEqual(
            of.expand_exec("code --reuse-window %U %i %c %k", "/tmp/notes.md"),
            ["code", "--reuse-window", "/tmp/notes.md"],
        )
        self.assertEqual(
            of.expand_exec('"/opt/My Editor/bin/ed" --file=%f %%f %d %n', "/tmp/a b.md"),
            ["/opt/My Editor/bin/ed", "--file=/tmp/a b.md", "%f"],
        )
        self.assertEqual(
            of.expand_exec("imv", "/tmp/pic.png"),
            ["imv", "/tmp/pic.png"],
        )

    def test_no_shell_injection_on_hostile_filenames(self):
        hostile = "/tmp/evil; rm -rf /tmp/should-not-run $(id) `uname`.md"
        argv = of.expand_exec("nvim %F %i %c %k", hostile)
        self.assertEqual(argv, ["nvim", hostile])
        self.assertEqual(len(argv), 2)


class OpenFileResolutionTests(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)
        self.env = FakeEnv(self.root)

    def tearDown(self):
        self._tmp.cleanup()

    def _file(self, name: str, content: bytes = b"# Hello\n") -> str:
        p = self.root / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(content)
        return str(p)

    def test_md_with_nvim_terminal_true_opens_in_obuntu_terminal(self):
        md = self._file("README.md", b"# Obuntu\n")
        self.env.bins.add("nvim")
        self.env.filetypes[md] = "text/plain"  # xdg-mime reports text/plain for .md
        self.env.defaults["text/plain"] = "nvim.desktop"
        self.env.write_desktop(
            "nvim.desktop",
            "Name=Neovim\nExec=nvim %F\nTerminal=true\nMimeType=text/plain;text/markdown;",
        )

        plan = of.plan_open(md, rt=self.env.runtime())
        self.assertEqual(plan["mode"], "terminal")
        self.assertEqual(plan["mime"], "text/markdown")
        self.assertEqual(plan["desktop"], "nvim.desktop")
        self.assertTrue(plan["terminal"])
        self.assertEqual(
            plan["argv"],
            ["obuntu-launch", "terminal", "--title", "README.md", "--", "nvim", md],
        )

        rc = of.open_target(md, rt=self.env.runtime())
        self.assertEqual(rc, 0)
        self.assertEqual(self.env.spawned, [plan["argv"]])
        self.assertNotIn("xdg-open", self.env.spawned[0])

    def test_md_with_gui_editor_opens_as_gui(self):
        md = self._file("guide.md", b"# Guide\n")
        self.env.bins.add("zed")
        self.env.filetypes[md] = "text/plain"
        self.env.defaults["text/markdown"] = "dev.zed.Zed.desktop"
        dp = self.env.write_desktop(
            "dev.zed.Zed.desktop",
            "Name=Zed\nExec=zed %U\nTerminal=false\nMimeType=text/markdown;text/plain;",
        )

        plan = of.plan_open(md, rt=self.env.runtime())
        self.assertEqual(plan["mode"], "gui")
        self.assertEqual(plan["desktop"], "dev.zed.Zed.desktop")
        self.assertFalse(plan["terminal"])
        self.assertEqual(plan["argv"], ["gio", "launch", str(dp), md])

        # Without gio, falls back cleanly to expanded argv
        self.env.bins.discard("gio")
        plan_no_gio = of.plan_open(md, rt=self.env.runtime())
        self.assertEqual(plan_no_gio["mode"], "gui")
        self.assertEqual(plan_no_gio["argv"], ["zed", md])

    def test_md_with_no_handler_prompts_with_zed_recommended_and_terminal_reader(self):
        md = self._file("notes.md", b"# Notes\n")
        self.env.bins.update({"batcat", "less"})
        self.env.filetypes[md] = "text/plain"

        plan = of.plan_open(md, rt=self.env.runtime())
        self.assertEqual(plan["mode"], "prompt")
        self.assertEqual(plan["mime"], "text/markdown")
        self.assertEqual(plan["argv"], [])

        recs = plan["recommendations"]
        self.assertGreaterEqual(len(recs), 2)
        self.assertEqual(recs[0]["id"], "zed")
        self.assertTrue(recs[0]["recommended"])
        self.assertIn("(Recommended)", recs[0]["label"])
        self.assertEqual(recs[0]["install_cmd"], "obuntu-install-item zed")
        self.assertIn("vscode", [r["id"] for r in recs])
        self.assertIn("neovim", [r["id"] for r in recs])

        self.assertIsNotNone(plan["terminal_fallback"])
        self.assertEqual(plan["terminal_fallback"]["tool"], "batcat")
        self.assertEqual(
            plan["terminal_fallback"]["argv"],
            ["obuntu-launch", "terminal", "--title", "notes.md", "--", "batcat", "--paging=always", md],
        )

        opts = plan["dialog"]["spec"]["fields"][0]["options"]
        self.assertEqual(opts[0]["value"], "terminal_fallback")
        self.assertIn("batcat", opts[0]["label"])
        self.assertEqual(opts[1]["value"], "install:zed")
        self.assertIn("(Recommended)", opts[1]["label"])
        self.assertIn("show_in_files", [o["value"] for o in opts])
        self.assertIn("browse_apps", [o["value"] for o in opts])

    def test_unhandled_binary_types_recommend_correct_apps(self):
        cases = [
            ("doc.pdf", "application/pdf", "zathura", "obuntu-pkg install zathura", True),
            ("report.docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document", "libreoffice", "obuntu-pkg install libreoffice", False),
            ("photo.png", "image/png", "imv", "obuntu-pkg install imv", False),
            ("movie.mp4", "video/mp4", "mpv", "obuntu-pkg install mpv", False),
            ("track.flac", "audio/flac", "mpv", "obuntu-pkg install mpv", False),
            ("vault.kdbx", "application/x-keepass2", "keepassxc", "obuntu-pkg install keepassxc", False),
        ]
        for fname, mime, expected_id, expected_cmd, expect_browser in cases:
            with self.subTest(fname=fname):
                f = self._file(fname, b"\x00\x01\x02binary")
                self.env.filetypes[f] = mime
                plan = of.plan_open(f, rt=self.env.runtime())
                self.assertEqual(plan["mode"], "prompt")
                self.assertIsNone(plan["terminal_fallback"])
                self.assertTrue(plan["recommendations"])
                top = plan["recommendations"][0]
                self.assertEqual(top["id"], expected_id)
                self.assertTrue(top["recommended"])
                self.assertIn("(Recommended)", top["label"])
                self.assertEqual(top["install_cmd"], expected_cmd)

                opt_values = [o["value"] for o in plan["dialog"]["spec"]["fields"][0]["options"]]
                self.assertIn("show_in_files", opt_values)
                self.assertIn("browse_apps", opt_values)
                if expect_browser:
                    self.assertIn("open_browser", opt_values)
                else:
                    self.assertNotIn("open_browser", opt_values)

    def test_unknown_extension_prompts_with_show_in_files_and_browse_apps(self):
        f = self._file("mystery.xyz", b"\x00\xff\x00\xfe")
        self.env.filetypes[f] = "application/octet-stream"

        plan = of.plan_open(f, rt=self.env.runtime())
        self.assertEqual(plan["mode"], "prompt")
        self.assertEqual(plan["recommendations"], [])
        self.assertIsNone(plan["terminal_fallback"])
        opt_values = [o["value"] for o in plan["dialog"]["spec"]["fields"][0]["options"]]
        self.assertEqual(opt_values, ["show_in_files", "browse_apps"])

    def test_extensionless_utf8_file_detected_as_text_with_terminal_fallback(self):
        f = self._file("README", b"Plain UTF-8 documentation without an extension.\n")
        self.env.bins.add("less")
        self.env.filetypes[f] = "application/octet-stream"

        plan = of.plan_open(f, rt=self.env.runtime())
        self.assertEqual(plan["mode"], "prompt")
        self.assertEqual(plan["mime"], "text/plain")
        self.assertIsNotNone(plan["terminal_fallback"])
        self.assertEqual(plan["terminal_fallback"]["tool"], "less")
        self.assertEqual(plan["recommendations"][0]["id"], "zed")

    def test_stale_or_missing_desktop_binary_falls_back_to_prompt(self):
        md = self._file("broken.md", b"# Test\n")
        self.env.filetypes[md] = "text/markdown"
        self.env.defaults["text/markdown"] = "ghost.desktop"
        self.env.write_desktop(
            "ghost.desktop",
            "Name=Ghost Editor\nExec=ghost-editor-not-installed %F\nTerminal=false",
        )
        self.env.bins.add("less")

        plan = of.plan_open(md, rt=self.env.runtime())
        self.assertEqual(plan["mode"], "prompt")
        self.assertEqual(plan["desktop"], "")

    def test_directory_and_urls(self):
        d = self.root / "subdir"
        d.mkdir()

        plan_dir = of.plan_open(str(d), rt=self.env.runtime())
        self.assertEqual(plan_dir["mode"], "gui")
        self.assertEqual(plan_dir["mime"], "inode/directory")
        self.assertEqual(plan_dir["argv"], ["xdg-open", str(d)])

        # Without xdg-open, falls back to obuntu-launch files <dir>
        self.env.bins.discard("xdg-open")
        plan_dir_fb = of.plan_open(str(d), rt=self.env.runtime())
        self.assertEqual(plan_dir_fb["argv"], ["obuntu-launch", "files", str(d)])

        plan_url = of.plan_open("https://obuntu.dev/docs", rt=self.env.runtime())
        self.assertEqual(plan_url["mode"], "gui")
        self.assertEqual(plan_url["mime"], "x-scheme-handler/https")
        self.assertEqual(plan_url["argv"], ["xdg-open", "https://obuntu.dev/docs"])

        # file:// URL unwraps to local path and resolves its .desktop handler
        md = self._file("via url.md", b"# Hello\n")
        self.env.bins.add("nvim")
        self.env.filetypes[md] = "text/plain"
        self.env.defaults["text/plain"] = "nvim.desktop"
        self.env.write_desktop("nvim.desktop", "Name=Neovim\nExec=nvim %F\nTerminal=true")
        file_url = Path(md).as_uri()
        plan_file_url = of.plan_open(file_url, rt=self.env.runtime())
        self.assertEqual(plan_file_url["mode"], "terminal")
        self.assertEqual(plan_file_url["target"], md)
        self.assertEqual(
            plan_file_url["argv"],
            ["obuntu-launch", "terminal", "--title", "via url.md", "--", "nvim", md],
        )

    def test_choose_mode_lists_installed_apps_terminal_reader_and_recommendations(self):
        md = self._file("spec.md", b"# Spec\n")
        self.env.bins.update({"nvim", "glow"})
        self.env.filetypes[md] = "text/plain"
        self.env.defaults["text/plain"] = "nvim.desktop"
        self.env.write_desktop(
            "nvim.desktop",
            "Name=Neovim\nExec=nvim %F\nTerminal=true\nMimeType=text/plain;text/markdown;",
        )

        plan = of.plan_open(md, choose=True, rt=self.env.runtime())
        self.assertEqual(plan["mode"], "prompt")
        self.assertTrue(plan["choose"])
        self.assertEqual([a["desktop"] for a in plan["installed_apps"]], ["nvim.desktop"])
        # Neovim is already installed so it's not suggested for install; Zed & VS Code are
        rec_ids = [r["id"] for r in plan["recommendations"]]
        self.assertEqual(rec_ids, ["zed", "vscode"])
        # Terminal reader prefers glow (not duplicating nvim)
        self.assertEqual(plan["terminal_fallback"]["tool"], "glow")

        opts = plan["dialog"]["spec"]["fields"][0]["options"]
        values = [o["value"] for o in opts]
        self.assertEqual(
            values,
            ["app:nvim.desktop", "terminal_fallback", "install:zed", "install:vscode", "show_in_files", "browse_apps"],
        )
        self.assertIn("(Default)", opts[0]["label"])
        self.assertIn("(Recommended)", opts[2]["label"])

    def test_prompt_executes_selected_install_action_via_obuntu_task(self):
        md = self._file("todo.md", b"- item\n")
        self.env.filetypes[md] = "text/markdown"
        self.env.form_reply = (0, json.dumps({"ok": True, "values": {"action": "install:zed"}}), "")

        rc = of.open_target(md, rt=self.env.runtime())
        self.assertEqual(rc, 0)
        self.assertEqual(
            self.env.spawned,
            [["obuntu-task", "Installing Zed", "obuntu-install-item zed"]],
        )

    def test_prompt_cancel_spawns_nothing(self):
        pdf = self._file("manual.pdf", b"%PDF-1.7\x00")
        self.env.filetypes[pdf] = "application/pdf"
        self.env.form_reply = (1, '{"ok": false}', "")

        rc = of.open_target(pdf, rt=self.env.runtime())
        self.assertEqual(rc, 0)
        self.assertEqual(self.env.spawned, [])

    def test_nongui_tty_fallback_prints_recommendation_and_opens_pager_for_text(self):
        md = self._file("notes.md", b"# Hello\n")
        self.env.bins.add("less")
        self.env.filetypes[md] = "text/markdown"
        self.env.gui = False
        self.env.tty = True

        rc = of.open_target(md, rt=self.env.runtime())
        self.assertEqual(rc, 0)
        self.assertEqual(self.env.interactive, [["less", md]])
        err = self.env.stderr.getvalue()
        self.assertIn(".md", err)
        self.assertIn("Zed", err)
        self.assertIn("obuntu-install-item zed", err)

    def test_nongui_fallback_returns_nonzero_with_message_for_binary(self):
        pdf = self._file("invoice.pdf", b"%PDF-1.7\x00")
        self.env.filetypes[pdf] = "application/pdf"
        self.env.gui = False
        self.env.tty = False

        rc = of.open_target(pdf, rt=self.env.runtime())
        self.assertEqual(rc, 1)
        err = self.env.stderr.getvalue()
        self.assertIn(".pdf", err)
        self.assertIn("Zathura", err)
        self.assertIn("obuntu-pkg install zathura", err)

    def test_cli_plan_json_and_wrapper(self):
        md = self._file("README.md", b"# Hi\n")
        self.env.bins.add("nvim")
        self.env.filetypes[md] = "text/plain"
        self.env.defaults["text/plain"] = "nvim.desktop"
        self.env.write_desktop("nvim.desktop", "Name=Neovim\nExec=nvim %F\nTerminal=true")

        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = of.main(["--plan", "--json", md], rt=self.env.runtime())
        self.assertEqual(rc, 0)
        data = json.loads(buf.getvalue())
        self.assertEqual(data["mode"], "terminal")
        self.assertEqual(data["mime"], "text/markdown")
        self.assertEqual(data["desktop"], "nvim.desktop")
        self.assertEqual(
            data["argv"],
            ["obuntu-launch", "terminal", "--title", "README.md", "--", "nvim", md],
        )

        # Verify the executable wrapper script runs cleanly with --plan --json
        wrapper = Path(__file__).resolve().parents[2].parent / "bin" / "obuntu-open"
        self.assertTrue(wrapper.is_file())
        proc = subprocess.run(
            [str(wrapper), "--plan", "--json", "https://obuntu.dev"],
            capture_output=True,
            text=True,
            check=True,
        )
        wdata = json.loads(proc.stdout)
        self.assertEqual(wdata["mode"], "gui")
        self.assertEqual(wdata["argv"], ["xdg-open", "https://obuntu.dev"])


if __name__ == "__main__":
    unittest.main()
