"""Tests for power/lidwait.py: a pretend laptop, a pretend phone, no real sleep."""
import json
import pathlib
import queue
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
from companion import cards  # noqa: E402
from power import lidwait as lw  # noqa: E402

T3 = ["sleep", "T3 Code", "Agents are working", "block", 1000, 1]
TIDY = ["sleep", "NetworkManager", "needs to turn off networks", "delay", 0, 2]


class Phone:
    def __init__(self, takes=True):
        self.connected, self.takes, self.ev, self.cards, self.log = True, takes, queue.Queue(), [], []

    def post(self, card):
        self.cards.append(card)
        return (self.takes, "" if self.takes else "busy")

    def withdraw(self):
        self.log.append("withdraw")

    def close(self):
        self.log.append("close")


class Lid(unittest.TestCase):
    def setUp(self):
        t = tempfile.TemporaryDirectory()
        self.addCleanup(t.cleanup)
        self.root, self.clock, self.slept, self.locks, self.plan, self.refuse = pathlib.Path(t.name), 0.0, [], [T3, TIDY], {}, False
        self.lid("closed")
        self.w("sys/class/power_supply/AC/type", "Mains")
        self.w("sys/class/power_supply/AC/online", "0")
        self.w("sys/class/power_supply/BAT0/type", "Battery")
        self.w("sys/class/power_supply/BAT0/capacity", "80")
        self.phone = Phone()
        self.env = lw.Env(t.name, run=self.run_cmd, now=lambda: self.clock, pause=self.pause)

    def w(self, p, v):
        f = self.root / p
        f.parent.mkdir(parents=True, exist_ok=True)
        f.write_text(v + "\n")

    def lid(self, s):
        self.w("proc/acpi/button/lid/LID0/state", "state:      " + s)

    def pause(self, secs):
        self.clock += secs
        self.assertLess(self.clock, 40_000, "waits for ever")
        for at in [a for a in self.plan if a <= self.clock]:
            self.plan.pop(at)()

    def run_cmd(self, argv, **kw):
        if argv[0] == "busctl":
            return subprocess.CompletedProcess(argv, 0, json.dumps({"data": [self.locks]}), "")
        self.slept.append((round(self.clock), argv[2:]))
        return subprocess.CompletedProcess(argv, 1 if self.refuse else 0, "", "")

    def say(self, decision):
        return lambda: self.phone.ev.put({"event": "decision", "decision": decision, "device": "Pixel"})

    def go(self):
        return lw.wait(self.env, self.phone)

    FORCED = ["--check-inhibitors=no"]

    def test_no_answer_sleeps_after_five_minutes(self):
        self.assertEqual((self.go(), self.slept), ("sleep", [(300, self.FORCED)]))
        c = self.phone.cards[0]
        self.assertEqual((c["summary"], c["allow_label"], c["deny_label"]), ("Lid closed, but T3 Code is still working", "Sleep now", "Keep going"))
        self.assertEqual((len(self.phone.cards), self.phone.log), (1, ["withdraw", "close"]))

    def test_sleep_now_from_the_phone(self):
        self.plan = {20: self.say("approve")}
        self.assertEqual((self.go(), self.slept[0][1]), ("sleep", self.FORCED))
        self.assertLess(self.slept[0][0], 25)

    def test_keep_going_lasts_until_the_work_is_done_and_then_it_sleeps(self):
        self.plan = {20: self.say("deny"), 3600: lambda: self.locks.remove(T3)}
        self.assertEqual((self.go(), self.slept[0][1]), ("free", []))
        self.assertGreaterEqual(self.slept[0][0], 3600)

    def test_keep_going_does_not_empty_the_battery(self):
        self.plan = {20: self.say("deny"), 7200: lambda: self.w("sys/class/power_supply/BAT0/capacity", "9")}
        self.assertEqual((self.go(), self.slept[0][1]), ("low", self.FORCED))

    def test_opening_the_lid_or_plugging_in_ends_it_without_sleep(self):
        for change, why in ((lambda: self.lid("open"), "opened"), (lambda: self.w("sys/class/power_supply/AC/online", "1"), "charging")):
            self.setUp()
            self.plan = {100: change}
            self.assertEqual((self.go(), self.slept), (why, []))
            self.assertIn("withdraw", self.phone.log)

    def test_without_a_phone_or_with_a_busy_one_the_five_minutes_still_count(self):
        self.phone = None
        self.assertEqual((self.go(), self.slept[0][0]), ("sleep", 300))
        self.setUp()
        self.phone.takes = False
        self.assertEqual((self.go(), self.slept[0][0]), ("sleep", 300))
        self.assertGreater(len(self.phone.cards), 5)

    def test_a_laptop_whose_lid_cannot_be_read_is_never_forced(self):
        (self.root / "proc/acpi/button/lid/LID0/state").unlink()
        self.assertEqual((self.go(), self.slept), ("opened", []))

    def test_a_delay_lock_holds_nothing_and_a_refused_sleep_is_said(self):
        self.locks = [TIDY]
        self.assertEqual((self.go(), self.slept), ("free", [(0, [])]))
        self.setUp()
        self.refuse = True
        self.assertEqual(self.go(), "failed")

    def test_the_phone_service_keeps_this_card_for_five_minutes_and_others_for_two(self):
        now = [1000.0]
        for action, life in (("obuntu.lid", 300), ("other", 120)):
            bus = cards.PermissionBus(clock=lambda: now[0], notifier=lambda *a: None, audit=lambda e: None)
            c = {**lw.card(["T3 Code"], 300), "action_id": action, "deadline": now[0] + 9999}
            self.assertEqual(bus.post(object(), c), (True, ""))
            self.assertEqual(bus.cur["card"]["deadline"] - now[0], life)
            self.assertEqual((bus.cur["card"]["allow_label"], bus.cur["card"]["warn"]), ("Sleep now", "Without an answer the laptop sleeps in 5 minutes."))


if __name__ == "__main__":
    unittest.main()
