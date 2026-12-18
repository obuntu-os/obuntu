.pragma library

// Pure-JS offline Spotlight helpers for Obuntu's Super+Space launcher (MenuOverlay.qml).
// Zero network, <1 ms, compatible with Qt6 QML (`import "SpotlightHelpers.js" as Spot`)
// and Node.js unit testing (`tests/test-spotlight-helpers.mjs`).

const LENGTH_UNITS = {
    mm: { factor: 0.001, label: "mm" },
    millimeter: { factor: 0.001, label: "mm" },
    millimeters: { factor: 0.001, label: "mm" },
    millimetre: { factor: 0.001, label: "mm" },
    millimetres: { factor: 0.001, label: "mm" },
    cm: { factor: 0.01, label: "cm" },
    centimeter: { factor: 0.01, label: "cm" },
    centimeters: { factor: 0.01, label: "cm" },
    centimetre: { factor: 0.01, label: "cm" },
    centimetres: { factor: 0.01, label: "cm" },
    m: { factor: 1, label: "m" },
    meter: { factor: 1, label: "m" },
    meters: { factor: 1, label: "m" },
    metre: { factor: 1, label: "m" },
    metres: { factor: 1, label: "m" },
    km: { factor: 1000, label: "km" },
    kilometer: { factor: 1000, label: "km" },
    kilometers: { factor: 1000, label: "km" },
    kilometre: { factor: 1000, label: "km" },
    kilometres: { factor: 1000, label: "km" },
    "in": { factor: 0.0254, label: "in" },
    inch: { factor: 0.0254, label: "in" },
    inches: { factor: 0.0254, label: "in" },
    ft: { factor: 0.3048, label: "ft" },
    foot: { factor: 0.3048, label: "ft" },
    feet: { factor: 0.3048, label: "ft" },
    yd: { factor: 0.9144, label: "yd" },
    yard: { factor: 0.9144, label: "yd" },
    yards: { factor: 0.9144, label: "yd" },
    mi: { factor: 1609.344, label: "mi" },
    mile: { factor: 1609.344, label: "mi" },
    miles: { factor: 1609.344, label: "mi" },
};

const MASS_UNITS = {
    mg: { factor: 0.001, label: "mg" },
    milligram: { factor: 0.001, label: "mg" },
    milligrams: { factor: 0.001, label: "mg" },
    g: { factor: 1, label: "g" },
    gram: { factor: 1, label: "g" },
    grams: { factor: 1, label: "g" },
    kg: { factor: 1000, label: "kg" },
    kilogram: { factor: 1000, label: "kg" },
    kilograms: { factor: 1000, label: "kg" },
    oz: { factor: 28.349523125, label: "oz" },
    ounce: { factor: 28.349523125, label: "oz" },
    ounces: { factor: 28.349523125, label: "oz" },
    lb: { factor: 453.59237, label: "lb" },
    lbs: { factor: 453.59237, label: "lb" },
    pound: { factor: 453.59237, label: "lb" },
    pounds: { factor: 453.59237, label: "lb" },
    st: { factor: 6350.29318, label: "st" },
    stone: { factor: 6350.29318, label: "st" },
    stones: { factor: 6350.29318, label: "st" },
};

const TEMP_UNITS = {
    c: { kind: "c", label: "°C" },
    "°c": { kind: "c", label: "°C" },
    degc: { kind: "c", label: "°C" },
    celsius: { kind: "c", label: "°C" },
    f: { kind: "f", label: "°F" },
    "°f": { kind: "f", label: "°F" },
    degf: { kind: "f", label: "°F" },
    fahrenheit: { kind: "f", label: "°F" },
    k: { kind: "k", label: "K" },
    kelvin: { kind: "k", label: "K" },
};

const VOLUME_UNITS = {
    ml: { factor: 1, label: "ml" },
    milliliter: { factor: 1, label: "ml" },
    milliliters: { factor: 1, label: "ml" },
    millilitre: { factor: 1, label: "ml" },
    millilitres: { factor: 1, label: "ml" },
    l: { factor: 1000, label: "l" },
    liter: { factor: 1000, label: "l" },
    liters: { factor: 1000, label: "l" },
    litre: { factor: 1000, label: "l" },
    litres: { factor: 1000, label: "l" },
    "fl oz": { factor: 29.5735295625, label: "fl oz" },
    floz: { factor: 29.5735295625, label: "fl oz" },
    "fluid ounce": { factor: 29.5735295625, label: "fl oz" },
    "fluid ounces": { factor: 29.5735295625, label: "fl oz" },
    cup: { factor: 236.5882365, label: "cup" },
    cups: { factor: 236.5882365, label: "cup" },
    pt: { factor: 473.176473, label: "pt" },
    pint: { factor: 473.176473, label: "pt" },
    pints: { factor: 473.176473, label: "pt" },
    qt: { factor: 946.352946, label: "qt" },
    quart: { factor: 946.352946, label: "qt" },
    quarts: { factor: 946.352946, label: "qt" },
    gal: { factor: 3785.411784, label: "gal" },
    gallon: { factor: 3785.411784, label: "gal" },
    gallons: { factor: 3785.411784, label: "gal" },
};

const SPEED_UNITS = {
    "m/s": { factor: 1, label: "m/s" },
    mps: { factor: 1, label: "m/s" },
    "km/h": { factor: 1000 / 3600, label: "km/h" },
    kph: { factor: 1000 / 3600, label: "km/h" },
    kmh: { factor: 1000 / 3600, label: "km/h" },
    mph: { factor: 1609.344 / 3600, label: "mph" },
    kn: { factor: 1852 / 3600, label: "kn" },
    kt: { factor: 1852 / 3600, label: "kn" },
    kts: { factor: 1852 / 3600, label: "kn" },
    knot: { factor: 1852 / 3600, label: "kn" },
    knots: { factor: 1852 / 3600, label: "kn" },
};

const DATA_UNITS = {
    b: { factor: 1, label: "B" },
    byte: { factor: 1, label: "B" },
    bytes: { factor: 1, label: "B" },
    kb: { factor: 1e3, label: "KB" },
    kilobyte: { factor: 1e3, label: "KB" },
    kilobytes: { factor: 1e3, label: "KB" },
    mb: { factor: 1e6, label: "MB" },
    megabyte: { factor: 1e6, label: "MB" },
    megabytes: { factor: 1e6, label: "MB" },
    gb: { factor: 1e9, label: "GB" },
    gigabyte: { factor: 1e9, label: "GB" },
    gigabytes: { factor: 1e9, label: "GB" },
    tb: { factor: 1e12, label: "TB" },
    terabyte: { factor: 1e12, label: "TB" },
    terabytes: { factor: 1e12, label: "TB" },
    kib: { factor: 1024, label: "KiB" },
    kibibyte: { factor: 1024, label: "KiB" },
    kibibytes: { factor: 1024, label: "KiB" },
    mib: { factor: 1048576, label: "MiB" },
    mebibyte: { factor: 1048576, label: "MiB" },
    mebibytes: { factor: 1048576, label: "MiB" },
    gib: { factor: 1073741824, label: "GiB" },
    gibibyte: { factor: 1073741824, label: "GiB" },
    gibibytes: { factor: 1073741824, label: "GiB" },
    tib: { factor: 1099511627776, label: "TiB" },
    tebibyte: { factor: 1099511627776, label: "TiB" },
    tebibytes: { factor: 1099511627776, label: "TiB" },
};

const LINEAR_CATEGORIES = [LENGTH_UNITS, MASS_UNITS, VOLUME_UNITS, SPEED_UNITS, DATA_UNITS];

function _formatNumber(n) {
    if (!isFinite(n)) return "";
    if (Math.abs(n) < 1e-12) return "0";
    const nearInt = Math.round(n);
    if (Math.abs(n - nearInt) < 1e-9 && Math.abs(nearInt) < 1e15) {
        return String(nearInt);
    }
    const abs = Math.abs(n);
    let decimals = 2;
    if (abs < 0.01) decimals = 6;
    else if (abs < 1) decimals = 4;
    const rounded = Number(n.toFixed(decimals));
    if (Object.is(rounded, -0)) return "0";
    return String(rounded);
}

function _normUnit(u) {
    return String(u || "").trim().toLowerCase().replace(/\s+/g, " ");
}

function _convertTemp(val, fromKind, toKind) {
    let c = val;
    if (fromKind === "f") c = (val - 32) * 5 / 9;
    else if (fromKind === "k") c = val - 273.15;

    if (toKind === "c") return c;
    if (toKind === "f") return c * 9 / 5 + 32;
    return c + 273.15;
}

function convertUnit(query) {
    if (typeof query !== "string") return null;
    const m = query.match(/^\s*([+-]?(?:\d{1,3}(?:,\d{3})+|\d+)(?:\.\d+)?|[+-]?\.\d+)\s*([a-zA-Z°/]+(?:\s+[a-zA-Z°/]+)?)\s*(?:\s+(?:to|in|as)\s+|\s*=\s*)([a-zA-Z°/]+(?:\s+[a-zA-Z°/]+)?)\s*$/i);
    if (!m) return null;

    const val = parseFloat(m[1].replace(/,/g, ""));
    if (!isFinite(val)) return null;

    const fromKey = _normUnit(m[2]);
    const toKey = _normUnit(m[3]);
    if (!fromKey || !toKey) return null;

    if (TEMP_UNITS[fromKey] && TEMP_UNITS[toKey]) {
        const fu = TEMP_UNITS[fromKey];
        const tu = TEMP_UNITS[toKey];
        const out = _convertTemp(val, fu.kind, tu.kind);
        if (!isFinite(out)) return null;
        const raw = _formatNumber(out);
        const value = raw + " " + tu.label;
        return {
            value: value,
            raw: raw,
            summary: _formatNumber(val) + " " + fu.label + " = " + value,
        };
    }

    for (let i = 0; i < LINEAR_CATEGORIES.length; i++) {
        const table = LINEAR_CATEGORIES[i];
        const fu = table[fromKey];
        const tu = table[toKey];
        if (fu && tu) {
            const out = (val * fu.factor) / tu.factor;
            if (!isFinite(out)) return null;
            const raw = _formatNumber(out);
            const value = raw + " " + tu.label;
            return {
                value: value,
                raw: raw,
                summary: _formatNumber(val) + " " + fu.label + " = " + value,
            };
        }
    }

    return null;
}

const WORLD_ZONES = {
    // Cities
    london: { tz: "Europe/London", name: "London" },
    "new york": { tz: "America/New_York", name: "New York" },
    nyc: { tz: "America/New_York", name: "New York" },
    "los angeles": { tz: "America/Los_Angeles", name: "Los Angeles" },
    la: { tz: "America/Los_Angeles", name: "Los Angeles" },
    "san francisco": { tz: "America/Los_Angeles", name: "San Francisco" },
    sf: { tz: "America/Los_Angeles", name: "San Francisco" },
    chicago: { tz: "America/Chicago", name: "Chicago" },
    toronto: { tz: "America/Toronto", name: "Toronto" },
    vancouver: { tz: "America/Vancouver", name: "Vancouver" },
    seattle: { tz: "America/Los_Angeles", name: "Seattle" },
    boston: { tz: "America/New_York", name: "Boston" },
    denver: { tz: "America/Denver", name: "Denver" },
    miami: { tz: "America/New_York", name: "Miami" },
    paris: { tz: "Europe/Paris", name: "Paris" },
    berlin: { tz: "Europe/Berlin", name: "Berlin" },
    amsterdam: { tz: "Europe/Amsterdam", name: "Amsterdam" },
    madrid: { tz: "Europe/Madrid", name: "Madrid" },
    dublin: { tz: "Europe/Dublin", name: "Dublin" },
    zurich: { tz: "Europe/Zurich", name: "Zurich" },
    "zürich": { tz: "Europe/Zurich", name: "Zurich" },
    rome: { tz: "Europe/Rome", name: "Rome" },
    lisbon: { tz: "Europe/Lisbon", name: "Lisbon" },
    stockholm: { tz: "Europe/Stockholm", name: "Stockholm" },
    warsaw: { tz: "Europe/Warsaw", name: "Warsaw" },
    athens: { tz: "Europe/Athens", name: "Athens" },
    istanbul: { tz: "Europe/Istanbul", name: "Istanbul" },
    tokyo: { tz: "Asia/Tokyo", name: "Tokyo" },
    seoul: { tz: "Asia/Seoul", name: "Seoul" },
    singapore: { tz: "Asia/Singapore", name: "Singapore" },
    "hong kong": { tz: "Asia/Hong_Kong", name: "Hong Kong" },
    hk: { tz: "Asia/Hong_Kong", name: "Hong Kong" },
    shanghai: { tz: "Asia/Shanghai", name: "Shanghai" },
    beijing: { tz: "Asia/Shanghai", name: "Beijing" },
    taipei: { tz: "Asia/Taipei", name: "Taipei" },
    bangkok: { tz: "Asia/Bangkok", name: "Bangkok" },
    sydney: { tz: "Australia/Sydney", name: "Sydney" },
    melbourne: { tz: "Australia/Melbourne", name: "Melbourne" },
    auckland: { tz: "Pacific/Auckland", name: "Auckland" },
    mumbai: { tz: "Asia/Kolkata", name: "Mumbai" },
    delhi: { tz: "Asia/Kolkata", name: "Delhi" },
    "new delhi": { tz: "Asia/Kolkata", name: "Delhi" },
    bangalore: { tz: "Asia/Kolkata", name: "Bangalore" },
    bengaluru: { tz: "Asia/Kolkata", name: "Bangalore" },
    dubai: { tz: "Asia/Dubai", name: "Dubai" },
    "tel aviv": { tz: "Asia/Jerusalem", name: "Tel Aviv" },
    "sao paulo": { tz: "America/Sao_Paulo", name: "Sao Paulo" },
    "são paulo": { tz: "America/Sao_Paulo", name: "Sao Paulo" },
    "mexico city": { tz: "America/Mexico_City", name: "Mexico City" },
    johannesburg: { tz: "Africa/Johannesburg", name: "Johannesburg" },
    cairo: { tz: "Africa/Cairo", name: "Cairo" },
    // Timezone abbreviations
    utc: { tz: "UTC", name: "UTC" },
    gmt: { tz: "Etc/GMT", name: "GMT" },
    est: { tz: "America/New_York", name: "Eastern" },
    edt: { tz: "America/New_York", name: "Eastern" },
    cst: { tz: "America/Chicago", name: "Central" },
    cdt: { tz: "America/Chicago", name: "Central" },
    mst: { tz: "America/Denver", name: "Mountain" },
    mdt: { tz: "America/Denver", name: "Mountain" },
    pst: { tz: "America/Los_Angeles", name: "Pacific" },
    pdt: { tz: "America/Los_Angeles", name: "Pacific" },
    cet: { tz: "Europe/Paris", name: "Central European" },
    cest: { tz: "Europe/Paris", name: "Central European" },
    bst: { tz: "Europe/London", name: "London" },
    jst: { tz: "Asia/Tokyo", name: "Tokyo" },
    ist: { tz: "Asia/Kolkata", name: "India" },
    aest: { tz: "Australia/Sydney", name: "Sydney" },
    aedt: { tz: "Australia/Sydney", name: "Sydney" },
};

const TZ_OFFSET_ABBR = {
    "Europe/London": { GMT: "GMT", "GMT+1": "BST" },
    "Europe/Dublin": { GMT: "GMT", "GMT+1": "IST" },
    "Europe/Lisbon": { GMT: "WET", "GMT+1": "WEST" },
    "Europe/Paris": { "GMT+1": "CET", "GMT+2": "CEST" },
    "Europe/Berlin": { "GMT+1": "CET", "GMT+2": "CEST" },
    "Europe/Amsterdam": { "GMT+1": "CET", "GMT+2": "CEST" },
    "Europe/Madrid": { "GMT+1": "CET", "GMT+2": "CEST" },
    "Europe/Zurich": { "GMT+1": "CET", "GMT+2": "CEST" },
    "Europe/Rome": { "GMT+1": "CET", "GMT+2": "CEST" },
    "Europe/Stockholm": { "GMT+1": "CET", "GMT+2": "CEST" },
    "Europe/Warsaw": { "GMT+1": "CET", "GMT+2": "CEST" },
    "Europe/Athens": { "GMT+2": "EET", "GMT+3": "EEST" },
    "Europe/Istanbul": { "GMT+3": "TRT" },
    "Asia/Tokyo": { "GMT+9": "JST" },
    "Asia/Seoul": { "GMT+9": "KST" },
    "Asia/Singapore": { "GMT+8": "SGT" },
    "Asia/Hong_Kong": { "GMT+8": "HKT" },
    "Asia/Shanghai": { "GMT+8": "CST" },
    "Asia/Taipei": { "GMT+8": "CST" },
    "Asia/Bangkok": { "GMT+7": "ICT" },
    "Asia/Kolkata": { "GMT+5:30": "IST" },
    "Asia/Dubai": { "GMT+4": "GST" },
    "Asia/Jerusalem": { "GMT+2": "IST", "GMT+3": "IDT" },
    "Australia/Sydney": { "GMT+10": "AEST", "GMT+11": "AEDT" },
    "Australia/Melbourne": { "GMT+10": "AEST", "GMT+11": "AEDT" },
    "Pacific/Auckland": { "GMT+12": "NZST", "GMT+13": "NZDT" },
    "America/Sao_Paulo": { "GMT-3": "BRT" },
    "America/Mexico_City": { "GMT-6": "CST", "GMT-5": "CDT" },
    "Africa/Johannesburg": { "GMT+2": "SAST" },
    "Africa/Cairo": { "GMT+2": "EET", "GMT+3": "EEST" },
    "Etc/GMT": { GMT: "GMT", UTC: "GMT" },
    UTC: { UTC: "UTC", GMT: "UTC" },
};

const TZ_RULES = {
    "Europe/London": { std: 0, dst: 60, stdAbbr: "GMT", dstAbbr: "BST", rule: "eu" },
    "Europe/Dublin": { std: 0, dst: 60, stdAbbr: "GMT", dstAbbr: "IST", rule: "eu" },
    "Europe/Lisbon": { std: 0, dst: 60, stdAbbr: "WET", dstAbbr: "WEST", rule: "eu" },
    "Europe/Paris": { std: 60, dst: 120, stdAbbr: "CET", dstAbbr: "CEST", rule: "eu" },
    "Europe/Berlin": { std: 60, dst: 120, stdAbbr: "CET", dstAbbr: "CEST", rule: "eu" },
    "Europe/Amsterdam": { std: 60, dst: 120, stdAbbr: "CET", dstAbbr: "CEST", rule: "eu" },
    "Europe/Madrid": { std: 60, dst: 120, stdAbbr: "CET", dstAbbr: "CEST", rule: "eu" },
    "Europe/Zurich": { std: 60, dst: 120, stdAbbr: "CET", dstAbbr: "CEST", rule: "eu" },
    "Europe/Rome": { std: 60, dst: 120, stdAbbr: "CET", dstAbbr: "CEST", rule: "eu" },
    "Europe/Stockholm": { std: 60, dst: 120, stdAbbr: "CET", dstAbbr: "CEST", rule: "eu" },
    "Europe/Warsaw": { std: 60, dst: 120, stdAbbr: "CET", dstAbbr: "CEST", rule: "eu" },
    "Europe/Athens": { std: 120, dst: 180, stdAbbr: "EET", dstAbbr: "EEST", rule: "eu" },
    "Europe/Istanbul": { std: 180, dst: 180, stdAbbr: "TRT", dstAbbr: "TRT", rule: "none" },
    "America/New_York": { std: -300, dst: -240, stdAbbr: "EST", dstAbbr: "EDT", rule: "us" },
    "America/Toronto": { std: -300, dst: -240, stdAbbr: "EST", dstAbbr: "EDT", rule: "us" },
    "America/Chicago": { std: -360, dst: -300, stdAbbr: "CST", dstAbbr: "CDT", rule: "us" },
    "America/Denver": { std: -420, dst: -360, stdAbbr: "MST", dstAbbr: "MDT", rule: "us" },
    "America/Los_Angeles": { std: -480, dst: -420, stdAbbr: "PST", dstAbbr: "PDT", rule: "us" },
    "America/Vancouver": { std: -480, dst: -420, stdAbbr: "PST", dstAbbr: "PDT", rule: "us" },
    "America/Sao_Paulo": { std: -180, dst: -180, stdAbbr: "BRT", dstAbbr: "BRT", rule: "none" },
    "America/Mexico_City": { std: -360, dst: -360, stdAbbr: "CST", dstAbbr: "CST", rule: "none" },
    "Asia/Tokyo": { std: 540, dst: 540, stdAbbr: "JST", dstAbbr: "JST", rule: "none" },
    "Asia/Seoul": { std: 540, dst: 540, stdAbbr: "KST", dstAbbr: "KST", rule: "none" },
    "Asia/Singapore": { std: 480, dst: 480, stdAbbr: "SGT", dstAbbr: "SGT", rule: "none" },
    "Asia/Hong_Kong": { std: 480, dst: 480, stdAbbr: "HKT", dstAbbr: "HKT", rule: "none" },
    "Asia/Shanghai": { std: 480, dst: 480, stdAbbr: "CST", dstAbbr: "CST", rule: "none" },
    "Asia/Taipei": { std: 480, dst: 480, stdAbbr: "CST", dstAbbr: "CST", rule: "none" },
    "Asia/Bangkok": { std: 420, dst: 420, stdAbbr: "ICT", dstAbbr: "ICT", rule: "none" },
    "Asia/Kolkata": { std: 330, dst: 330, stdAbbr: "IST", dstAbbr: "IST", rule: "none" },
    "Asia/Dubai": { std: 240, dst: 240, stdAbbr: "GST", dstAbbr: "GST", rule: "none" },
    "Asia/Jerusalem": { std: 120, dst: 180, stdAbbr: "IST", dstAbbr: "IDT", rule: "il" },
    "Australia/Sydney": { std: 600, dst: 660, stdAbbr: "AEST", dstAbbr: "AEDT", rule: "au" },
    "Australia/Melbourne": { std: 600, dst: 660, stdAbbr: "AEST", dstAbbr: "AEDT", rule: "au" },
    "Pacific/Auckland": { std: 720, dst: 780, stdAbbr: "NZST", dstAbbr: "NZDT", rule: "nz" },
    "Africa/Johannesburg": { std: 120, dst: 120, stdAbbr: "SAST", dstAbbr: "SAST", rule: "none" },
    "Africa/Cairo": { std: 120, dst: 180, stdAbbr: "EET", dstAbbr: "EEST", rule: "eg" },
    "Etc/GMT": { std: 0, dst: 0, stdAbbr: "GMT", dstAbbr: "GMT", rule: "none" },
    UTC: { std: 0, dst: 0, stdAbbr: "UTC", dstAbbr: "UTC", rule: "none" },
};

const WEEKDAYS_SHORT = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS_SHORT = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

function _nthWeekdayUTC(year, month0, weekday, n) {
    if (n > 0) {
        const firstDow = new Date(Date.UTC(year, month0, 1)).getUTCDay();
        return 1 + ((weekday - firstDow + 7) % 7) + (n - 1) * 7;
    }
    const lastDay = new Date(Date.UTC(year, month0 + 1, 0)).getUTCDate();
    const lastDow = new Date(Date.UTC(year, month0, lastDay)).getUTCDay();
    return lastDay - ((lastDow - weekday + 7) % 7);
}

function _isDst(rule, utcMs, year, stdOffMin) {
    if (!rule || rule === "none") return false;
    if (rule === "eu") {
        const start = Date.UTC(year, 2, _nthWeekdayUTC(year, 2, 0, -1), 1, 0, 0);
        const end = Date.UTC(year, 9, _nthWeekdayUTC(year, 9, 0, -1), 1, 0, 0);
        return utcMs >= start && utcMs < end;
    }
    if (rule === "us") {
        const start = Date.UTC(year, 2, _nthWeekdayUTC(year, 2, 0, 2), 2, 0, 0) - stdOffMin * 60000;
        const end = Date.UTC(year, 10, _nthWeekdayUTC(year, 10, 0, 1), 1, 0, 0) - stdOffMin * 60000;
        return utcMs >= start && utcMs < end;
    }
    if (rule === "au") {
        const end = Date.UTC(year, 3, _nthWeekdayUTC(year, 3, 0, 1), 2, 0, 0) - stdOffMin * 60000;
        const start = Date.UTC(year, 9, _nthWeekdayUTC(year, 9, 0, 1), 2, 0, 0) - stdOffMin * 60000;
        return utcMs < end || utcMs >= start;
    }
    if (rule === "nz") {
        const end = Date.UTC(year, 3, _nthWeekdayUTC(year, 3, 0, 1), 2, 0, 0) - stdOffMin * 60000;
        const start = Date.UTC(year, 8, _nthWeekdayUTC(year, 8, 0, -1), 2, 0, 0) - stdOffMin * 60000;
        return utcMs < end || utcMs >= start;
    }
    if (rule === "il") {
        const lastSunMar = _nthWeekdayUTC(year, 2, 0, -1);
        const start = Date.UTC(year, 2, lastSunMar - 2, 2, 0, 0) - stdOffMin * 60000;
        const end = Date.UTC(year, 9, _nthWeekdayUTC(year, 9, 0, -1), 1, 0, 0) - stdOffMin * 60000;
        return utcMs >= start && utcMs < end;
    }
    if (rule === "eg") {
        const start = Date.UTC(year, 3, _nthWeekdayUTC(year, 3, 5, -1), 0, 0, 0) - stdOffMin * 60000;
        const end = Date.UTC(year, 9, _nthWeekdayUTC(year, 9, 4, -1), 23, 0, 0) - stdOffMin * 60000;
        return utcMs >= start && utcMs < end;
    }
    return false;
}

function _pad2(n) {
    return n < 10 ? "0" + n : String(n);
}

function _worldTimeFallback(entry, now) {
    const meta = TZ_RULES[entry.tz];
    if (!meta) return null;
    const utcMs = now.getTime();
    const year = now.getUTCFullYear();
    const dst = _isDst(meta.rule, utcMs, year, meta.std);
    const offsetMin = dst ? meta.dst : meta.std;
    const abbr = dst ? meta.dstAbbr : meta.stdAbbr;
    const shifted = new Date(utcMs + offsetMin * 60000);
    const hh = _pad2(shifted.getUTCHours());
    const mm = _pad2(shifted.getUTCMinutes());
    const wd = WEEKDAYS_SHORT[shifted.getUTCDay()];
    const day = shifted.getUTCDate();
    const mon = MONTHS_SHORT[shifted.getUTCMonth()];
    return {
        value: hh + ":" + mm + (abbr ? " " + abbr : ""),
        summary: entry.name + " (" + entry.tz + ") · " + wd + " " + day + " " + mon,
    };
}

function _resolveTzAbbr(tz, rawTzName) {
    const clean = String(rawTzName || "").trim();
    const map = TZ_OFFSET_ABBR[tz];
    if (map && map[clean]) return map[clean];
    return clean || tz;
}

function worldTime(query, nowDate) {
    if (typeof query !== "string") return null;
    const m = query.match(/^\s*time(?:\s+in)?\s+(.+?)\s*\??\s*$/i);
    if (!m) return null;

    const key = m[1].trim().toLowerCase().replace(/\s+/g, " ");
    const entry = WORLD_ZONES[key];
    if (!entry) return null;

    const now = (nowDate && typeof nowDate.getTime === "function" && !isNaN(nowDate.getTime())) ? nowDate : new Date();
    if (typeof Intl !== "undefined" && Intl && typeof Intl.DateTimeFormat === "function") {
        try {
            const fmt = new Intl.DateTimeFormat("en-US", {
                timeZone: entry.tz,
                hour: "2-digit",
                minute: "2-digit",
                hourCycle: "h23",
                timeZoneName: "short",
                weekday: "short",
                day: "numeric",
                month: "short",
            });
            if (typeof fmt.formatToParts === "function") {
                const parts = fmt.formatToParts(now);
                const byType = {};
                for (let i = 0; i < parts.length; i++) {
                    byType[parts[i].type] = parts[i].value;
                }
                const hh = byType.hour === "24" ? "00" : (byType.hour || "00");
                const mm = byType.minute || "00";
                const tzAbbr = _resolveTzAbbr(entry.tz, byType.timeZoneName);
                const dateStr = [byType.weekday, byType.day, byType.month].filter(function(x) { return !!x; }).join(" ");
                const value = hh + ":" + mm + (tzAbbr ? " " + tzAbbr : "");
                const summary = entry.name + " (" + entry.tz + ")" + (dateStr ? " · " + dateStr : "");
                return { value: value, summary: summary };
            }
        } catch (e) {}
    }
    // Pure-JS DST-aware fallback for engines without ECMA-402 Intl (e.g. Qt6 V4 QJSEngine)
    return _worldTimeFallback(entry, now);
}

// Common real TLDs for bare-domain detection (avoids false positives on filenames like notes.txt or main.rs).
const KNOWN_TLDS = {
    com: true, org: true, net: true, io: true, dev: true, app: true, ai: true,
    co: true, uk: true, us: true, ca: true, de: true, fr: true, eu: true,
    nl: true, es: true, it: true, ch: true, se: true, no: true, fi: true,
    dk: true, jp: true, kr: true, cn: true, au: true, nz: true, "in": true,
    br: true, mx: true, ie: true, be: true, at: true, pt: true, cz: true,
    sg: true, hk: true, tw: true, za: true, il: true, ae: true,
    gov: true, edu: true, mil: true, int: true,
    info: true, biz: true, me: true, tv: true, gg: true, xyz: true,
    tech: true, cloud: true, site: true, online: true, store: true,
    blog: true, news: true, wiki: true, page: true, link: true,
    social: true, tools: true, codes: true, software: true, systems: true,
    design: true, studio: true, digital: true, world: true, today: true,
    live: true, pro: true, land: true, run: true, chat: true, build: true,
    local: true, lan: true, home: true, internal: true,
};

function _validPort(portStr) {
    if (!portStr) return true;
    const p = parseInt(portStr, 10);
    return p >= 1 && p <= 65535;
}

function detectUrl(query) {
    if (typeof query !== "string") return null;
    const trimmed = query.trim();
    if (!trimmed || /\s/.test(trimmed)) return null;
    if (/^[/.~?!@=]/.test(trimmed)) return null;

    // 1. Explicit http:// or https:// URL
    const protoMatch = trimmed.match(/^(https?):\/\/([^/?#:]+)(?::(\d{1,5}))?(\/[^\s]*)?$/i);
    if (protoMatch) {
        const host = protoMatch[2];
        if (!host || host.startsWith(".") || host.endsWith(".") || host.indexOf("..") >= 0) return null;
        if (!_validPort(protoMatch[3])) return null;
        const display = trimmed.replace(/^https?:\/\//i, "").replace(/\/+$/, "") || trimmed;
        return { url: trimmed, display: display };
    }

    // Reject other schemes (javascript:, file:, data:, mailto:, etc.)
    if (/^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//.test(trimmed)) return null;

    // 2. localhost:port[/path] or localhost/path
    const localMatch = trimmed.match(/^localhost(?::(\d{1,5}))(\/[^\s]*)?$/i)
        || trimmed.match(/^localhost(\/[^\s]+)$/i);
    if (localMatch) {
        const port = trimmed.indexOf(":") >= 0 ? localMatch[1] : "";
        if (!_validPort(port)) return null;
        const display = trimmed.replace(/\/+$/, "") || trimmed;
        return { url: "http://" + trimmed, display: display };
    }

    // 3. IPv4 with explicit port (e.g. 127.0.0.1:8080/api)
    const ipMatch = trimmed.match(/^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3}):(\d{1,5})(\/[^\s]*)?$/);
    if (ipMatch) {
        for (let i = 1; i <= 4; i++) {
            const oct = parseInt(ipMatch[i], 10);
            if (oct < 0 || oct > 255) return null;
        }
        if (!_validPort(ipMatch[5])) return null;
        const display = trimmed.replace(/\/+$/, "") || trimmed;
        return { url: "http://" + trimmed, display: display };
    }

    // 4. Bare domain (e.g. github.com, obuntu.dev/docs, bbc.co.uk)
    const domMatch = trimmed.match(/^((?:[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?\.)+)([a-zA-Z]{2,24})(?::(\d{1,5}))?(\/[^\s]*)?$/);
    if (domMatch) {
        const tld = domMatch[2].toLowerCase();
        if (!KNOWN_TLDS[tld]) return null;
        if (!_validPort(domMatch[3])) return null;
        const display = trimmed.replace(/\/+$/, "") || trimmed;
        return { url: "https://" + trimmed, display: display };
    }

    return null;
}
