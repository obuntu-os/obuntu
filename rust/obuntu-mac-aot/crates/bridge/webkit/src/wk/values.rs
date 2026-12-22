//! Values between pages and apps: BiDi's serialized values and Foundation objects.

use super::driver::json::Json;
use crate::jsobjc::convert::array_items;
use crate::objc::*;
use obuntu_abi_foundation::collections::{nsdict_from_pairs, nsdict_to_pairs, nsmutablearray_from_vec, nsmutabledict_empty};
use obuntu_abi_foundation::json::nsnull_singleton;
use obuntu_abi_foundation::strings::nsstring_to_string;
use obuntu_abi_foundation::url_date::{nsdate_from_unix_secs, nsdate_to_unix_secs};
use obuntu_abi_foundation::values::{nsnumber_bool, nsnumber_double, nsnumber_int, nsnumber_to_val, NumberVal};
use std::collections::HashMap;

/// The page value has no Foundation counterpart (a function, a DOM node ...).
#[derive(Debug, PartialEq)]
pub struct Unsupported;

/// A serialized page value as an autoreleased Foundation object; nil for undefined.
pub fn to_foundation(v: &Json) -> Result<Id, Unsupported> {
    convert(v, &mut HashMap::new())
}

/// `seen` maps BiDi's ids of containers that occur more than once to their objects.
fn convert(v: &Json, seen: &mut HashMap<String, Id>) -> Result<Id, Unsupported> {
    let val = v.at("value");
    let or_null = |o: Id| if o.is_null() { nsnull_singleton() } else { o };
    let id = v.str_of("internalId");
    let mut remember = |o: Id| {
        if !id.is_empty() {
            seen.insert(id.clone(), o);
        }
    };
    Ok(match v.str_of("type").as_str() {
        "undefined" => NIL,
        "null" => nsnull_singleton(),
        "string" => ns(val.as_str().unwrap_or_default()),
        "boolean" => auto(nsnumber_bool(val.as_bool().unwrap_or_default())),
        "number" => auto(nsnumber_double(number(val).ok_or(Unsupported)?)),
        "bigint" => {
            let s = val.as_str().unwrap_or_default();
            s.parse().map_or_else(|_| ns(s), |i| auto(nsnumber_int(i)))
        }
        "date" => auto(nsdate_from_unix_secs(iso_date(val.as_str().unwrap_or_default()).ok_or(Unsupported)?)),
        "array" | "set" => {
            let Some(items) = val.as_array() else { return seen.get(&id).copied().ok_or(Unsupported) };
            let a = auto(nsmutablearray_from_vec(Vec::new()));
            remember(a);
            for e in items {
                send(a, "addObject:", &[or_null(convert(e, seen)?) as usize]);
            }
            a
        }
        "object" | "map" => {
            let Some(pairs) = val.as_array() else { return seen.get(&id).copied().ok_or(Unsupported) };
            let d = auto(nsmutabledict_empty());
            remember(d);
            for p in pairs {
                let key = match p.idx(0) {
                    Some(Json::Str(s)) => ns(s),
                    Some(k) => convert(k, seen)?,
                    None => return Err(Unsupported),
                };
                let o = convert(p.idx(1).unwrap_or(&Json::Null), seen)?;
                send(d, "setObject:forKey:", &[or_null(o) as usize, or_null(key) as usize]);
            }
            d
        }
        _ => return Err(Unsupported),
    })
}

fn number(v: &Json) -> Option<f64> {
    match v {
        Json::Num(n) => Some(*n),
        Json::Str(s) => match s.as_str() {
            "-0" => Some(-0.0),
            other => other.parse().ok(), // NaN, Infinity, -Infinity
        },
        _ => None,
    }
}

/// `2024-05-06T07:08:09.123Z` (or `+012024-...`) in seconds since 1970.
fn iso_date(s: &str) -> Option<f64> {
    let (date, time) = s.strip_suffix('Z')?.split_once('T')?;
    let (sign, digits) = match date.as_bytes().first()? {
        b'-' => (-1, &date[1..]),
        b'+' => (1, &date[1..]),
        _ => (1, date),
    };
    let mut d = digits.splitn(3, '-').map(|p| p.parse::<i64>().ok());
    let (y, m, day) = (sign * d.next()??, d.next()??, d.next()??);
    let mut t = time.splitn(3, ':');
    let (h, min, sec): (i64, i64, f64) = (t.next()?.parse().ok()?, t.next()?.parse().ok()?, t.next()?.parse().ok()?);
    // Days since the epoch in the proleptic Gregorian calendar, years starting in March.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + day - 1;
    let doe = y.rem_euclid(400) * 365 + y.rem_euclid(400) / 4 - y.rem_euclid(400) / 100 + doy;
    Some(((era * 146097 + doe - 719468) * 86400 + h * 3600 + min * 60) as f64 + sec)
}

/// A Foundation object as a BiDi argument; `None` for objects a page cannot receive.
pub fn from_foundation(o: Id) -> Option<Json> {
    let of = |t: &str, v: Json| Some(Json::obj().with("type", t).with("value", v));
    if o.is_null() || o == nsnull_singleton() {
        return Some(Json::obj().with("type", "null"));
    }
    if let Some(s) = nsstring_to_string(o) {
        return of("string", s.into());
    }
    if let Some(n) = nsnumber_to_val(o) {
        let d = match n {
            NumberVal::Bool(b) => return of("boolean", b.into()),
            NumberVal::Int(i) => i as f64,
            NumberVal::UInt(u) => u as f64,
            NumberVal::Double(d) => d,
        };
        return of("number", match d {
            d if d.is_nan() => "NaN".into(),
            d if d.is_infinite() => if d > 0.0 { "Infinity" } else { "-Infinity" }.into(),
            d if d == 0.0 && d.is_sign_negative() => "-0".into(),
            d => d.into(),
        });
    }
    if let Some(s) = nsdate_to_unix_secs(o) {
        return of("date", iso_string(s).into());
    }
    if is_kind(o, "NSArray") {
        return of("array", Json::Arr(array_items(o).into_iter().map(from_foundation).collect::<Option<_>>()?));
    }
    if is_kind(o, "NSDictionary") {
        let pairs = nsdict_to_pairs(o)?.into_iter().map(|(k, v)| Some(Json::Arr(vec![nsstring_to_string(k)?.into(), from_foundation(v)?])));
        return of("object", Json::Arr(pairs.collect::<Option<_>>()?));
    }
    None
}

fn iso_string(secs: f64) -> String {
    let ms = (secs * 1000.0).round() as i64;
    let (days, ms) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    let z = days + 719468;
    let (era, doe) = (z.div_euclid(146097), z.rem_euclid(146097));
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let year = if (0..10000).contains(&y) { format!("{y:04}") } else { format!("{}{:06}", if y < 0 { '-' } else { '+' }, y.abs()) };
    format!("{year}-{m:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z", doy - (153 * mp + 2) / 5 + 1, ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

pub fn dictionary(pairs: &[(Id, Id)]) -> Id {
    auto(nsdict_from_pairs(pairs.to_vec()))
}

/// An autoreleased `NSError`.
pub fn error(domain: &str, code: i64, message: &str, more: &[(&str, Id)]) -> Id {
    let mut info = vec![(ns("NSLocalizedDescription"), ns(message))];
    info.extend(more.iter().map(|(k, v)| (ns(k), *v)));
    send(cls("NSError"), "errorWithDomain:code:userInfo:", &[ns(domain) as usize, code as usize, dictionary(&info) as usize])
}

pub fn url(s: &str) -> Id {
    send(cls("NSURL"), "URLWithString:", &[ns(s) as usize])
}
pub fn url_text(u: Id) -> String {
    if u.is_null() { String::new() } else { text(send(u, "absoluteString", &[])) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_survive_the_trip_through_bidi() {
        obuntu_abi_foundation::init_foundation_classes();
        let src = r#"{"type":"object","value":[["n",{"type":"number","value":"-Infinity"}],["d",{"type":"date","value":"2024-02-29T23:59:59.250Z"}],
            ["l",{"type":"array","value":[{"type":"undefined"},{"type":"null"},{"type":"boolean","value":true},{"type":"string","value":"h\u00e9"}]}]]}"#;
        let d = to_foundation(&Json::parse(src).unwrap()).unwrap();
        let back = from_foundation(d).unwrap();
        assert_eq!(back.at("value").idx(0).unwrap().idx(1).unwrap().str_of("value"), "-Infinity");
        assert_eq!(back.at("value").idx(1).unwrap().idx(1).unwrap().str_of("value"), "2024-02-29T23:59:59.250Z");
        let list = back.at("value").idx(2).unwrap().idx(1).unwrap().at("value");
        assert_eq!(list.idx(0).unwrap().str_of("type"), "null", "arrays have no holes");
        assert_eq!(list.idx(3).unwrap().str_of("value"), "h\u{e9}");
        for (iso, secs) in [("1970-01-01T00:00:00.000Z", 0.0), ("1969-12-31T23:59:59.500Z", -0.5), ("+012024-01-01T00:00:00.000Z", 317_273_587_200.0)] {
            assert_eq!((iso_date(iso), iso_string(secs).as_str()), (Some(secs), iso));
        }
    }

    #[test]
    fn repeated_and_unsupported_values() {
        obuntu_abi_foundation::init_foundation_classes();
        let v = Json::parse(r#"{"type":"object","internalId":"1","value":[["me",{"type":"object","internalId":"1"}]]}"#).unwrap();
        let d = to_foundation(&v).unwrap();
        assert_eq!(send(d, "objectForKey:", &[ns("me") as usize]), d);
        send(d, "removeAllObjects", &[]);
        assert_eq!(to_foundation(&Json::parse(r#"{"type":"function"}"#).unwrap()), Err(Unsupported));
        assert!(from_foundation(send(send(cls("NSObject"), "alloc", &[]), "init", &[])).is_none());
    }
}
