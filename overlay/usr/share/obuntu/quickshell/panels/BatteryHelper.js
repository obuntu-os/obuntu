.pragma library

// Pure-JS battery level & low-battery warning helpers for Obuntu's TopBar (TopBar.qml).
// Zero external dependencies, compatible with Qt6 QML (`import "BatteryHelper.js" as BatteryHelper`)
// and Node.js unit testing (`tests/test-battery-helper.mjs`).

function _parseNumber(pct) {
    if (pct === null || pct === undefined || pct === "" || typeof pct === "boolean") return NaN;
    const n = Number(pct);
    return isFinite(n) ? n : NaN;
}

function _normStatus(status) {
    return status === null || status === undefined ? "" : String(status).trim().toLowerCase();
}

// Clamps battery percentage (0..100) to 0.0..1.0; returns 0 on invalid input.
function fillRatio(pct) {
    const n = _parseNumber(pct);
    if (isNaN(n) || n <= 0) return 0;
    if (n >= 100) return 1;
    return n / 100;
}

// Classifies the visual state of the battery icon:
//   "charging" | "critical" | "low" | "normal"
function levelState(pct, status) {
    const st = _normStatus(status);
    if (st === "charging") return "charging";
    const n = _parseNumber(pct);
    if (st === "discharging" && !isNaN(n) && n >= 0 && n <= 100) {
        if (n <= 10) return "critical";
        if (n <= 20) return "low";
    }
    return "normal";
}

// Computes the next low-battery desktop notification with hysteresis and anti-spam.
// Only warns when discharging with a valid integer percentage 0..100 and crossing
// strictly below lastWarnedTier (initial value 100).
function nextWarning(pct, status, lastWarnedTier) {
    const prev = (typeof lastWarnedTier === "number" && isFinite(lastWarnedTier)) ? lastWarnedTier : 100;
    const st = _normStatus(status);

    // Any non-discharging state resets the discharge cycle so future warnings fire cleanly.
    if (st !== "discharging") {
        return { tier: 0, newLastTier: 100 };
    }

    const n = _parseNumber(pct);
    if (isNaN(n) || Math.floor(n) !== n || n < 0 || n > 100) {
        return { tier: 0, newLastTier: prev };
    }

    // Hysteresis recovery reset (e.g., gauge recovered by >= 5% or brief charge between polls).
    if (n >= prev + 5) {
        return { tier: 0, newLastTier: 100 };
    }

    let tier = 0;
    let urgency = "";
    let title = "";
    let body = "";

    if (n <= 5) {
        tier = 5;
        urgency = "critical";
        title = "Battery critical";
        body = "Battery is at " + n + "%. Plug in immediately before shutdown.";
    } else if (n <= 10) {
        tier = 10;
        urgency = "critical";
        title = "Battery very low";
        body = "Battery is at " + n + "%. Plug in now to avoid losing work.";
    } else if (n <= 20) {
        tier = 20;
        urgency = "normal";
        title = "Battery low";
        body = "Battery is at " + n + "%. Plug in your charger soon.";
    }

    if (tier > 0 && tier < prev) {
        return {
            tier: tier,
            urgency: urgency,
            title: title,
            body: body,
            newLastTier: tier,
        };
    }

    return { tier: 0, newLastTier: prev };
}
