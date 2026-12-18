#!/usr/bin/env node
// Unit tests for overlay/usr/share/obuntu/quickshell/overlays/SpotlightHelpers.js
// Covers offline unit conversion, DST-aware world time, and URL detection.

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const jsPath = path.resolve(__dirname, "../overlay/usr/share/obuntu/quickshell/overlays/SpotlightHelpers.js");
const src = fs.readFileSync(jsPath, "utf8").replace(/^\.pragma\s+library\s*\n/, "");

const sandbox = { Intl, Date, Math, Number, String, Object, Array, parseFloat, parseInt, isFinite, isNaN };
vm.createContext(sandbox);
vm.runInContext(
    src + "\nthis.__exports = { convertUnit, worldTime, detectUrl };",
    sandbox,
    { filename: jsPath }
);
const Spot = sandbox.__exports;

let passed = 0;
function test(name, fn) {
    fn();
    passed++;
}
const plain = (x) => (x && typeof x === "object" ? { ...x } : x);

// ---------- convertUnit ----------
test("convertUnit: length conversions including 'in' as unit and connector", () => {
    const kmToMi = Spot.convertUnit("100 km to mi");
    assert.deepEqual(plain(kmToMi), { value: "62.14 mi", raw: "62.14", summary: "100 km = 62.14 mi" });

    assert.equal(Spot.convertUnit("100km in miles").value, "62.14 mi");
    assert.equal(Spot.convertUnit("1000 mm as m").value, "1 m");
    assert.equal(Spot.convertUnit("2.54 cm = in").value, "1 in");
    assert.equal(Spot.convertUnit("12 inches to ft").value, "1 ft");
    assert.equal(Spot.convertUnit("10 in in cm").value, "25.4 cm");
    assert.equal(Spot.convertUnit("3 feet to yd").value, "1 yd");
    assert.equal(Spot.convertUnit("1,000 m to km").value, "1 km");
});

test("convertUnit: mass / weight conversions", () => {
    assert.equal(Spot.convertUnit("1 kg to g").value, "1000 g");
    assert.equal(Spot.convertUnit("1000 mg to g").value, "1 g");
    assert.equal(Spot.convertUnit("16 oz to lb").value, "1 lb");
    assert.equal(Spot.convertUnit("14 lbs to stone").value, "1 st");
    assert.equal(Spot.convertUnit("10 kg in pounds").raw, "22.05");
});

test("convertUnit: temperature conversions (including negative and decimals)", () => {
    assert.deepEqual(plain(Spot.convertUnit("0 c to f")), { value: "32 °F", raw: "32", summary: "0 °C = 32 °F" });
    assert.equal(Spot.convertUnit("100 °C in fahrenheit").value, "212 °F");
    assert.equal(Spot.convertUnit("-40 c to f").value, "-40 °F");
    assert.equal(Spot.convertUnit("273.15 k to c").value, "0 °C");
    assert.equal(Spot.convertUnit("98.6 fahrenheit to celsius").value, "37 °C");
    assert.equal(Spot.convertUnit("0 celsius as kelvin").value, "273.15 K");
});

test("convertUnit: volume conversions (including multi-word 'fl oz')", () => {
    assert.equal(Spot.convertUnit("1 l to ml").value, "1000 ml");
    assert.equal(Spot.convertUnit("2.5 litres to ml").value, "2500 ml");
    assert.equal(Spot.convertUnit("1 gal to qt").value, "4 qt");
    assert.equal(Spot.convertUnit("1 qt to pt").value, "2 pt");
    assert.equal(Spot.convertUnit("1 pt to cups").value, "2 cup");
    assert.equal(Spot.convertUnit("8 fl oz to cup").value, "1 cup");
    assert.equal(Spot.convertUnit("236.5882365 ml in fl oz").value, "8 fl oz");
});

test("convertUnit: speed conversions", () => {
    assert.equal(Spot.convertUnit("10 m/s to km/h").value, "36 km/h");
    assert.equal(Spot.convertUnit("100 kph to mph").value, "62.14 mph");
    assert.equal(Spot.convertUnit("100 knots to km/h").value, "185.2 km/h");
    assert.equal(Spot.convertUnit("1 kn to kt").value, "1 kn");
});

test("convertUnit: decimal and binary data conversions", () => {
    assert.equal(Spot.convertUnit("1 gb to mb").value, "1000 MB");
    assert.equal(Spot.convertUnit("1 tb to gb").value, "1000 GB");
    assert.equal(Spot.convertUnit("1024 b to kib").value, "1 KiB");
    assert.equal(Spot.convertUnit("1 gib to mib").value, "1024 MiB");
    assert.equal(Spot.convertUnit("1 tib to gib").value, "1024 GiB");
    assert.equal(Spot.convertUnit("1000 b to kb").value, "1 KB");
});

test("convertUnit: rejects mismatched categories and invalid queries", () => {
    assert.equal(Spot.convertUnit("10 kg to km"), null);
    assert.equal(Spot.convertUnit("20 c to lb"), null);
    assert.equal(Spot.convertUnit("hello world"), null);
    assert.equal(Spot.convertUnit("100 foo to bar"), null);
    assert.equal(Spot.convertUnit("2 + 2"), null);
    assert.equal(Spot.convertUnit(""), null);
    assert.equal(Spot.convertUnit(null), null);
});

// ---------- worldTime ----------
test("worldTime: resolves major cities accurately with deterministic timestamp", () => {
    const winter = new Date("2026-12-18T01:35:00Z");
    const tokyo = Spot.worldTime("time in tokyo", winter);
    assert.deepEqual(plain(tokyo), {
        value: "10:35 JST",
        summary: "Tokyo (Asia/Tokyo) · Fri 18 Dec",
    });

    const nyc = Spot.worldTime("time nyc", winter);
    assert.deepEqual(plain(nyc), {
        value: "20:35 EST",
        summary: "New York (America/New_York) · Thu 17 Dec",
    });

    const londonWinter = Spot.worldTime("Time in London?", winter);
    assert.deepEqual(plain(londonWinter), {
        value: "01:35 GMT",
        summary: "London (Europe/London) · Fri 18 Dec",
    });

    const mumbai = Spot.worldTime("time mumbai", winter);
    assert.equal(mumbai.value, "07:05 IST");
    assert.match(mumbai.summary, /^Mumbai \(Asia\/Kolkata\) · Fri 18 Dec$/);

    const sf = Spot.worldTime("time in sf", winter);
    assert.equal(sf.value, "17:35 PST");
    assert.match(sf.summary, /^San Francisco \(America\/Los_Angeles\)/);
});

test("worldTime: DST-aware summer timestamps and timezone abbreviations", () => {
    const summer = new Date("2026-07-15T00:05:00Z");
    const londonSummer = Spot.worldTime("time in london", summer);
    assert.equal(londonSummer.value, "01:05 BST");
    assert.match(londonSummer.summary, /^London \(Europe\/London\) · Wed 15 Jul$/);

    const parisSummer = Spot.worldTime("time paris", summer);
    assert.equal(parisSummer.value, "02:05 CEST");

    const utc = Spot.worldTime("time utc", summer);
    assert.equal(utc.value, "00:05 UTC");

    const gmt = Spot.worldTime("time gmt", summer);
    assert.equal(gmt.value, "00:05 GMT");

    const jst = Spot.worldTime("time jst", summer);
    assert.equal(jst.value, "09:05 JST");

    const aest = Spot.worldTime("time aest", summer);
    assert.equal(aest.value, "10:05 AEST");
});

test("worldTime: pure-JS no-Intl fallback (Qt6 QJSEngine) matches Intl across winter & summer", () => {
    const noIntlBox = { Date, Math, Number, String, Object, Array, parseFloat, parseInt, isFinite, isNaN };
    vm.createContext(noIntlBox);
    vm.runInContext(
        src + "\nthis.__exports = { worldTime };",
        noIntlBox,
        { filename: jsPath }
    );
    const SpotNoIntl = noIntlBox.__exports;

    const winter = new Date("2026-12-18T01:35:00Z");
    const summer = new Date("2026-07-15T00:05:00Z");
    for (const q of ["time in tokyo", "time nyc", "time in london", "time paris", "time sydney", "time mumbai", "time utc", "time gmt", "time auckland"]) {
        for (const ts of [winter, summer]) {
            assert.deepEqual(
                plain(SpotNoIntl.worldTime(q, ts)),
                plain(Spot.worldTime(q, ts)),
                `Mismatch for ${q} at ${ts.toISOString()}`
            );
        }
    }
});

test("worldTime: rejects unknown places and non-time queries", () => {
    assert.equal(Spot.worldTime("time in atlantis"), null);
    assert.equal(Spot.worldTime("time"), null);
    assert.equal(Spot.worldTime("timezone settings"), null);
    assert.equal(Spot.worldTime("tokyo"), null);
    assert.equal(Spot.worldTime(""), null);
});

// ---------- detectUrl ----------
test("detectUrl: matches explicit http/https, bare domains, and localhost:port", () => {
    assert.deepEqual(plain(Spot.detectUrl("https://obuntu.dev/docs")), {
        url: "https://obuntu.dev/docs",
        display: "obuntu.dev/docs",
    });
    assert.deepEqual(plain(Spot.detectUrl("http://example.org/")), {
        url: "http://example.org/",
        display: "example.org",
    });
    assert.deepEqual(plain(Spot.detectUrl("github.com")), {
        url: "https://github.com",
        display: "github.com",
    });
    assert.deepEqual(plain(Spot.detectUrl("obuntu.dev/docs")), {
        url: "https://obuntu.dev/docs",
        display: "obuntu.dev/docs",
    });
    assert.deepEqual(plain(Spot.detectUrl("localhost:3000")), {
        url: "http://localhost:3000",
        display: "localhost:3000",
    });
    assert.deepEqual(plain(Spot.detectUrl("localhost:8080/health")), {
        url: "http://localhost:8080/health",
        display: "localhost:8080/health",
    });
    assert.deepEqual(plain(Spot.detectUrl("127.0.0.1:8000")), {
        url: "http://127.0.0.1:8000",
        display: "127.0.0.1:8000",
    });
});

test("detectUrl: rejects ordinary words, paths, filenames, spaces, and unsafe schemes", () => {
    assert.equal(Spot.detectUrl("firefox"), null);
    assert.equal(Spot.detectUrl("open github.com"), null);
    assert.equal(Spot.detectUrl("/etc/hosts"), null);
    assert.equal(Spot.detectUrl("/ notes"), null);
    assert.equal(Spot.detectUrl("~/.config/obuntu"), null);
    assert.equal(Spot.detectUrl("zyxq-notes.txt"), null);
    assert.equal(Spot.detectUrl("MenuOverlay.qml"), null);
    assert.equal(Spot.detectUrl("script.py"), null);
    assert.equal(Spot.detectUrl("3.14"), null);
    assert.equal(Spot.detectUrl("javascript:alert(1)"), null);
    assert.equal(Spot.detectUrl("file:///etc/passwd"), null);
    assert.equal(Spot.detectUrl("localhost:99999"), null);
    assert.equal(Spot.detectUrl(""), null);
});

console.log(`spotlight helper tests ok (${passed} passed)`);
