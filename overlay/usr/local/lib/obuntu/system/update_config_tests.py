"""Static checks on Obuntu's update configuration (no apt, no network)."""
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401
import pathlib
import re
import unittest

# overlay/ in the repo, / when installed
ETC = pathlib.Path(__file__).resolve().parents[5] / "etc"


class InstantUpgrades(unittest.TestCase):
    conf = (ETC / "apt/apt.conf.d/51obuntu-instant-upgrades").read_text()

    def test_conffile_prompts_never_block_upgrades(self):
        # unattended-upgrade skips every package with a changed conffile unless dpkg is told
        # what to do; Obuntu's own packages then never update again (seen in the practice VM).
        opts = re.search(r"Dpkg::Options\s*\{([^}]*)\}", self.conf)
        self.assertIsNotNone(opts)
        self.assertIn('"--force-confold"', opts.group(1))
        self.assertIn('"--force-confdef"', opts.group(1))

    def test_obuntu_and_third_party_origins_allowed(self):
        for o in ('"Obuntu:${distro_codename}"', '"${distro_id}:${distro_codename}-security"',
                  '"${distro_id}:${distro_codename}-updates"', '"site=obuntu.dev"'):
            self.assertIn(o, self.conf)


if __name__ == "__main__":
    unittest.main()
