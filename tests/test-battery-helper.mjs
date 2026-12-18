#!/usr/bin/env node
// Unit tests for overlay/usr/share/obuntu/quickshell/panels/BatteryHelper.js
// Covers fillRatio, levelState, and nextWarning (20%/10%/5% tiers, hysteresis, resets, invalid/desktop inputs).

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const jsPath = path.resolve(__dirname, "../overlay/usr/share/obuntu/quickshell/panels/BatteryHelper.js");
const src = fs.readFileSync(jsPath, "utf8").replace(/^\.pragma\s+library\s*\n/, "");

const sandbox = { Math, Number, String, Object, Array, parseFloat, parseInt, isFinite, isNaN };
vm.createContext(sandbox);
vm.runInContext(
    src + "\nthis.__exports = { fillRatio, levelState, nextWarning };",
    sandbox,
    { filename: jsPath }
);
const Bat = sandbox.__exports;

let passed = 0;
function test(name, fn) {
    fn();
    passed++;
}
const plain = (x) => (x && typeof x === "object" ? { ...x } : x);

// ---------- fillRatio ----------
test("fillRatio: scales 0..100 cleanly and shrinks monotonically", () => {
    assert.equal(Bat.fillRatio(100), 1);
    assert.equal(Bat.fillRatio(75), 0.75);
    assert.equal(Bat.fillRatio(50), 0.5);
    assert.equal(Bat.fillRatio(25), 0.25);
    assert.equal(Bat.fillRatio(20), 0.2);
    assert.equal(Bat.fillRatio(15), 0.15);
    assert.equal(Bat.fillRatio(10), 0.1);
    assert.equal(Bat.fillRatio(5), 0.05);
    assert.equal(Bat.fillRatio(0), 0);

    // Pixel fill width (14px max, 1px min for >0%) visibly shrinks as level drops
    const px = (p) => Math.max(p > 0 ? 1 : 0, Math.round(14 * Bat.fillRatio(p)));
    assert.equal(px(100), 14);
    assert.equal(px(75), 11);
    assert.equal(px(50), 7);
    assert.equal(px(20), 3);
    assert.equal(px(10), 1);
    assert.equal(px(5), 1);
    assert.equal(px(0), 0);
});

test("fillRatio: clamps out-of-range values and returns 0 on invalid / desktop (-1) input", () => {
    assert.equal(Bat.fillRatio(-1), 0);
    assert.equal(Bat.fillRatio(-50), 0);
    assert.equal(Bat.fillRatio(120), 1);
    assert.equal(Bat.fillRatio(NaN), 0);
    assert.equal(Bat.fillRatio(Infinity), 0);
    assert.equal(Bat.fillRatio(-Infinity), 0);
    assert.equal(Bat.fillRatio(null), 0);
    assert.equal(Bat.fillRatio(undefined), 0);
    assert.equal(Bat.fillRatio(""), 0);
    assert.equal(Bat.fillRatio("abc"), 0);
    assert.equal(Bat.fillRatio(true), 0);
    assert.equal(Bat.fillRatio(false), 0);
});

// ---------- levelState ----------
test("levelState: classifies charging (case-insensitive), critical, low, normal", () => {
    for (const st of ["Charging", "charging", "CHARGING", " Charging "]) {
        assert.equal(Bat.levelState(100, st), "charging");
        assert.equal(Bat.levelState(20, st), "charging");
        assert.equal(Bat.levelState(10, st), "charging");
        assert.equal(Bat.levelState(5, st), "charging");
        assert.equal(Bat.levelState(0, st), "charging");
    }

    assert.equal(Bat.levelState(100, "Discharging"), "normal");
    assert.equal(Bat.levelState(75, "Discharging"), "normal");
    assert.equal(Bat.levelState(25, "Discharging"), "normal");
    assert.equal(Bat.levelState(21, "Discharging"), "normal");

    assert.equal(Bat.levelState(20, "Discharging"), "low");
    assert.equal(Bat.levelState(15, "Discharging"), "low");
    assert.equal(Bat.levelState(11, "discharging"), "low");

    assert.equal(Bat.levelState(10, "Discharging"), "critical");
    assert.equal(Bat.levelState(5, "Discharging"), "critical");
    assert.equal(Bat.levelState(0, "Discharging"), "critical");
});

test("levelState: non-discharging and desktop no-battery (-1) return normal", () => {
    assert.equal(Bat.levelState(10, "Full"), "normal");
    assert.equal(Bat.levelState(5, "Not charging"), "normal");
    assert.equal(Bat.levelState(5, "Unknown"), "normal");
    assert.equal(Bat.levelState(5, ""), "normal");
    assert.equal(Bat.levelState(-1, "Discharging"), "normal");
    assert.equal(Bat.levelState(-1, ""), "normal");
    assert.equal(Bat.levelState(NaN, "Discharging"), "normal");
});

// ---------- nextWarning ----------
test("nextWarning: normal levels (100%, 75%, 25%, 21%) do not warn", () => {
    for (const pct of [100, 75, 25, 21]) {
        assert.deepEqual(plain(Bat.nextWarning(pct, "Discharging", 100)), {
            tier: 0,
            newLastTier: 100,
        });
    }
});

test("nextWarning: fires 20%, 10%, 5% tiers once each with exact urgency/title/body and anti-spam", () => {
    let last = 100;

    // 20% threshold
    const w20 = Bat.nextWarning(20, "Discharging", last);
    assert.deepEqual(plain(w20), {
        tier: 20,
        urgency: "normal",
        title: "Battery low",
        body: "Battery is at 20%. Plug in your charger soon.",
        newLastTier: 20,
    });
    last = w20.newLastTier;

    // Duplicate polls at 20%, 15%, 11% do not re-fire
    for (const pct of [20, 19, 15, 11]) {
        const dup = Bat.nextWarning(pct, "Discharging", last);
        assert.deepEqual(plain(dup), { tier: 0, newLastTier: 20 });
        last = dup.newLastTier;
    }

    // 10% threshold
    const w10 = Bat.nextWarning(10, "Discharging", last);
    assert.deepEqual(plain(w10), {
        tier: 10,
        urgency: "critical",
        title: "Battery very low",
        body: "Battery is at 10%. Plug in now to avoid losing work.",
        newLastTier: 10,
    });
    last = w10.newLastTier;

    // Duplicate polls at 10%, 8%, 6% do not re-fire
    for (const pct of [10, 8, 6]) {
        const dup = Bat.nextWarning(pct, "Discharging", last);
        assert.deepEqual(plain(dup), { tier: 0, newLastTier: 10 });
        last = dup.newLastTier;
    }

    // 5% threshold
    const w5 = Bat.nextWarning(5, "Discharging", last);
    assert.deepEqual(plain(w5), {
        tier: 5,
        urgency: "critical",
        title: "Battery critical",
        body: "Battery is at 5%. Plug in immediately before shutdown.",
        newLastTier: 5,
    });
    last = w5.newLastTier;

    // Duplicate polls at 5%, 2%, 0% do not re-fire
    for (const pct of [5, 2, 0]) {
        const dup = Bat.nextWarning(pct, "Discharging", last);
        assert.deepEqual(plain(dup), { tier: 0, newLastTier: 5 });
        last = dup.newLastTier;
    }
});

test("nextWarning: jumping straight from 100% to 15%, 10%, or 0% warns for the matching tier", () => {
    const at15 = Bat.nextWarning(15, "Discharging", 100);
    assert.equal(at15.tier, 20);
    assert.equal(at15.urgency, "normal");
    assert.equal(at15.body, "Battery is at 15%. Plug in your charger soon.");

    const at8 = Bat.nextWarning(8, "Discharging", 100);
    assert.equal(at8.tier, 10);
    assert.equal(at8.urgency, "critical");
    assert.equal(at8.body, "Battery is at 8%. Plug in now to avoid losing work.");

    const at0 = Bat.nextWarning(0, "Discharging", 100);
    assert.equal(at0.tier, 5);
    assert.equal(at0.urgency, "critical");
    assert.equal(at0.body, "Battery is at 0%. Plug in immediately before shutdown.");
});

test("nextWarning: charging / full / not-charging resets tier so next discharge cycle warns again", () => {
    for (const st of ["Charging", "Full", "Not charging", "Unknown", ""]) {
        assert.deepEqual(plain(Bat.nextWarning(10, st, 10)), {
            tier: 0,
            newLastTier: 100,
        });
    }

    // Full cycle: warn at 20 -> plug in (reset) -> unplug at 20 -> warns again
    let last = 100;
    last = Bat.nextWarning(20, "Discharging", last).newLastTier;
    assert.equal(last, 20);
    last = Bat.nextWarning(20, "Charging", last).newLastTier;
    assert.equal(last, 100);
    const again = Bat.nextWarning(20, "Discharging", last);
    assert.equal(again.tier, 20);
    assert.equal(again.newLastTier, 20);
});

test("nextWarning: recovery hysteresis holds below +5% and resets at >= lastWarnedTier + 5", () => {
    let last = 20;

    // Small upward wobble (21%..24%) must NOT reset tier, preventing spam when dropping back to 20%
    for (const pct of [21, 22, 24]) {
        const w = Bat.nextWarning(pct, "Discharging", last);
        assert.deepEqual(plain(w), { tier: 0, newLastTier: 20 });
        last = w.newLastTier;
    }
    assert.deepEqual(plain(Bat.nextWarning(20, "Discharging", last)), { tier: 0, newLastTier: 20 });

    // Recovery by >= +5% (25%) resets lastWarnedTier to 100
    const rec = Bat.nextWarning(25, "Discharging", last);
    assert.deepEqual(plain(rec), { tier: 0, newLastTier: 100 });
    last = rec.newLastTier;

    // Dropping back to 20% after real recovery warns again
    const reWarn = Bat.nextWarning(20, "Discharging", last);
    assert.equal(reWarn.tier, 20);
    assert.equal(reWarn.newLastTier, 20);

    // Same hysteresis at 10% tier: 14% holds, 15% resets
    assert.deepEqual(plain(Bat.nextWarning(14, "Discharging", 10)), { tier: 0, newLastTier: 10 });
    assert.deepEqual(plain(Bat.nextWarning(15, "Discharging", 10)), { tier: 0, newLastTier: 100 });
});

test("nextWarning: desktop no-battery (-1) and invalid inputs never warn", () => {
    assert.deepEqual(plain(Bat.nextWarning(-1, "", 100)), { tier: 0, newLastTier: 100 });
    assert.deepEqual(plain(Bat.nextWarning(-1, "Discharging", 100)), { tier: 0, newLastTier: 100 });
    assert.deepEqual(plain(Bat.nextWarning(15.5, "Discharging", 100)), { tier: 0, newLastTier: 100 });
    assert.deepEqual(plain(Bat.nextWarning(101, "Discharging", 100)), { tier: 0, newLastTier: 100 });
    assert.deepEqual(plain(Bat.nextWarning(NaN, "Discharging", 100)), { tier: 0, newLastTier: 100 });
    assert.deepEqual(plain(Bat.nextWarning(null, "Discharging", 100)), { tier: 0, newLastTier: 100 });
    assert.deepEqual(plain(Bat.nextWarning(undefined, "Discharging", 100)), { tier: 0, newLastTier: 100 });
    assert.deepEqual(plain(Bat.nextWarning("", "Discharging", 100)), { tier: 0, newLastTier: 100 });
});

console.log(`battery helper tests ok (${passed} passed)`);
