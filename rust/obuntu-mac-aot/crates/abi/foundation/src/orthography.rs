//! `NSOrthography`: the dominant script and per-script language map of a piece of text.

use crate::support::*;
use std::collections::BTreeMap;

#[derive(Default)]
struct Orthography {
    script: String,
    map: BTreeMap<String, Vec<String>>,
}

fn script_for_language(lang: &str) -> &'static str {
    let base = lang.split(['-', '_']).next().unwrap_or(lang).to_ascii_lowercase();
    match base.as_str() {
        "ru" | "uk" | "bg" | "sr" | "be" | "mk" => "Cyrl",
        "el" => "Grek",
        "ar" | "fa" | "ur" | "ps" => "Arab",
        "he" | "iw" | "yi" => "Hebr",
        "ja" => "Jpan",
        "ko" => "Kore",
        "zh" => if lang.contains("Hant") || lang.contains("TW") || lang.contains("HK") { "Hant" } else { "Hans" },
        "hi" | "mr" | "ne" | "sa" => "Deva",
        "th" => "Thai",
        "hy" => "Armn",
        "ka" => "Geor",
        _ => "Latn",
    }
}

fn read_language_map(dict: Id) -> BTreeMap<String, Vec<String>> {
    let mut out = BTreeMap::new();
    if dict.is_null() {
        return out;
    }
    for k in list(send(dict, "allKeys", &[])) {
        let Some(script) = string(k) else { continue };
        let val = send(dict, "objectForKey:", &[k as usize]);
        let langs: Vec<String> = list(val).into_iter().filter_map(string).collect();
        out.insert(script, langs);
    }
    out
}

extern "C-unwind" fn init_with(this: Id, _: Sel, script: Id, map: Id) -> Id {
    let s = string(script).unwrap_or_else(|| "Latn".to_owned());
    let m = read_language_map(map);
    with::<Orthography, _>(this, |o| {
        o.script = s;
        o.map = m;
    });
    this
}

extern "C-unwind" fn with_script_map(cls: Id, _: Sel, script: Id, map: Id) -> Id {
    let s = string(script).unwrap_or_else(|| "Latn".to_owned());
    let m = read_language_map(map);
    make(cls, Orthography { script: s, map: m })
}

extern "C-unwind" fn default_for_lang(cls: Id, _: Sel, lang: Id) -> Id {
    let l = string(lang).filter(|s| !s.is_empty()).unwrap_or_else(|| "en".to_owned());
    let script = script_for_language(&l).to_owned();
    let mut map = BTreeMap::new();
    map.insert(script.clone(), vec![l]);
    make(cls, Orthography { script, map })
}

extern "C-unwind" fn dominant_script(this: Id, _: Sel) -> Id {
    with::<Orthography, _>(this, |o| text(&o.script))
}

extern "C-unwind" fn language_map(this: Id, _: Sel) -> Id {
    let pairs: Vec<(Id, Id)> = with::<Orthography, _>(this, |o| {
        o.map
            .iter()
            .map(|(k, v)| (text(k), array(v.iter().map(|s| text(s)).collect())))
            .collect()
    });
    objc_autorelease(crate::collections::nsdict_from_pairs(pairs))
}

extern "C-unwind" fn languages_for_script(this: Id, _: Sel, script: Id) -> Id {
    let Some(s) = string(script) else { return NIL };
    with::<Orthography, _>(this, |o| {
        o.map
            .get(&s)
            .map_or(NIL, |v| array(v.iter().map(|l| text(l)).collect()))
    })
}

extern "C-unwind" fn dominant_language_for_script(this: Id, _: Sel, script: Id) -> Id {
    let Some(s) = string(script) else { return NIL };
    with::<Orthography, _>(this, |o| {
        o.map
            .get(&s)
            .and_then(|v| v.first())
            .map_or(NIL, |l| text(l))
    })
}

extern "C-unwind" fn dominant_language(this: Id, _: Sel) -> Id {
    with::<Orthography, _>(this, |o| {
        o.map
            .get(&o.script)
            .and_then(|v| v.first())
            .or_else(|| o.map.values().flatten().next())
            .map_or_else(|| text("und"), |l| text(l))
    })
}

extern "C-unwind" fn all_scripts(this: Id, _: Sel) -> Id {
    with::<Orthography, _>(this, |o| {
        let mut keys: Vec<String> = o.map.keys().cloned().collect();
        if !o.script.is_empty() && !keys.contains(&o.script) {
            keys.insert(0, o.script.clone());
        }
        array(keys.iter().map(|k| text(k)).collect())
    })
}

extern "C-unwind" fn all_languages(this: Id, _: Sel) -> Id {
    with::<Orthography, _>(this, |o| {
        let mut langs = Vec::new();
        for list in o.map.values() {
            for l in list {
                if !langs.contains(l) {
                    langs.push(l.clone());
                }
            }
        }
        array(langs.iter().map(|l| text(l)).collect())
    })
}

extern "C-unwind" fn copy_with_zone(this: Id, _: Sel, _zone: usize) -> Id {
    objc_retain(this)
}

extern "C-unwind" fn is_equal(this: Id, _: Sel, other: Id) -> bool {
    if this == other {
        return true;
    }
    if !is_a(other, "NSOrthography") {
        return false;
    }
    let a = with::<Orthography, _>(this, |o| (o.script.clone(), o.map.clone()));
    let b = with::<Orthography, _>(other, |o| (o.script.clone(), o.map.clone()));
    a == b
}

pub fn register() {
    let cls = define::<Orthography>("NSOrthography", "NSObject");
    class_methods(cls, &[
        ("defaultOrthographyForLanguage:", default_for_lang as P),
        ("orthographyWithDominantScript:languageMap:", with_script_map as P),
    ]);
    methods(cls, &[
        ("init", init::<Orthography> as P),
        ("initWithDominantScript:languageMap:", init_with as P),
        ("dominantScript", dominant_script as P),
        ("languageMap", language_map as P),
        ("dominantLanguage", dominant_language as P),
        ("dominantLanguageForScript:", dominant_language_for_script as P),
        ("languagesForScript:", languages_for_script as P),
        ("allScripts", all_scripts as P),
        ("allLanguages", all_languages as P),
        ("copyWithZone:", copy_with_zone as P),
        ("isEqual:", is_equal as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_orthography_maps_language_to_script() {
        crate::init_foundation_classes();
        let en = send(class("NSOrthography"), "defaultOrthographyForLanguage:", &[text("en-US") as usize]);
        assert_eq!(string(send(en, "dominantScript", &[])).as_deref(), Some("Latn"));
        assert_eq!(string(send(en, "dominantLanguage", &[])).as_deref(), Some("en-US"));
        let ja = send(class("NSOrthography"), "defaultOrthographyForLanguage:", &[text("ja") as usize]);
        assert_eq!(string(send(ja, "dominantScript", &[])).as_deref(), Some("Jpan"));
        assert_eq!(list(send(ja, "allLanguages", &[])).len(), 1);
    }
}
