//! Texts with a number in them (`.stringsdict`): "1 file", "2 files". A text of this kind is given
//! out with a mark in it, by which [`crate::format`] finds its forms again when the number is known.

use obuntu_macho::PlistValue;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// One number of a text, and what is said for each kind of number.
#[derive(Clone, Debug, Default)]
pub struct Forms {
    pub by_kind: HashMap<String, String>,
}
#[derive(Default)]
struct Entry {
    text: String,
    numbers: HashMap<String, Forms>,
}
type Table = Arc<HashMap<String, usize>>;
#[derive(Default)]
struct Known {
    entries: Vec<Entry>,
    tables: HashMap<PathBuf, Table>,
}
static KNOWN: Mutex<Option<Known>> = Mutex::new(None);
fn known<R>(f: impl FnOnce(&mut Known) -> R) -> R {
    f(KNOWN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default())
}

fn entry(v: &PlistValue) -> Option<Entry> {
    let PlistValue::Dict(all) = v else { return None };
    let words = |v: &PlistValue| if let PlistValue::String(s) = v { Some(s.clone()) } else { None };
    let text = words(all.get("NSStringLocalizedFormatKey")?)?;
    let numbers = all.iter().filter_map(|(k, v)| {
        let PlistValue::Dict(d) = v else { return None };
        let by_kind = d.iter().filter(|(k, _)| !k.starts_with("NSString")).filter_map(|(k, v)| Some((k.clone(), words(v)?))).collect();
        Some((k.clone(), Forms { by_kind }))
    });
    Some(Entry { numbers: numbers.collect(), text })
}
/// Marks each number of a text with the entry it is of: `%#@files@` as `%#@7:files@`.
fn marked(text: &str, id: usize) -> String {
    text.replace("#@", &format!("#@{id}:"))
}
fn table(file: &Path) -> Table {
    if let Some(t) = known(|k| k.tables.get(file).cloned()) {
        return t;
    }
    let read = std::fs::read(file).ok().and_then(|b| obuntu_macho::plist::parse_plist(&b).ok());
    let all: Vec<(String, Entry)> = match read {
        Some(PlistValue::Dict(d)) => d.iter().filter_map(|(k, v)| Some((k.clone(), entry(v)?))).collect(),
        _ => Vec::new(),
    };
    known(|k| {
        let mut own = HashMap::new();
        for (key, e) in all {
            own.insert(key, k.entries.len());
            k.entries.push(e);
        }
        k.tables.entry(file.to_owned()).or_insert(Arc::new(own)).clone()
    })
}
/// The text a file has for a key.
pub(crate) fn text_in(file: &Path, key: &str) -> Option<String> {
    let id = *table(file).get(key)?;
    known(|k| k.entries.get(id).map(|e| marked(&e.text, id)))
}
/// The forms of the number with this mark, such as `7:files`. They may hold other numbers.
pub(crate) fn forms(mark: &str) -> Option<Forms> {
    let (id, name) = mark.split_once(':')?;
    let id: usize = id.parse().ok()?;
    known(|k| {
        let f = k.entries.get(id)?.numbers.get(name)?;
        Some(Forms { by_kind: f.by_kind.iter().map(|(k, v)| (k.clone(), marked(v, id))).collect() })
    })
}
/// Which form a number takes. Nought has its own wherever one is given.
pub(crate) fn kind(forms: &Forms, number: f64) -> String {
    let has = |k: &str| forms.by_kind.contains_key(k);
    if number == 0.0 && has("zero") {
        return "zero".into();
    }
    let kind = crate::icu::plural_kind(&crate::system::current_locale_identifier(), number);
    if has(&kind) { kind } else { "other".into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_agrees_with_its_number() {
        crate::init_foundation_classes();
        let file = std::env::temp_dir().join(format!("obuntu-plurals-{}.stringsdict", std::process::id()));
        let number = |name: &str, forms: &str| format!("<key>{name}</key><dict><key>NSStringFormatSpecTypeKey</key><string>NSStringPluralRuleType</string><key>NSStringFormatValueTypeKey</key><string>lld</string>{forms}</dict>");
        let body = format!(
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>k</key><dict><key>NSStringLocalizedFormatKey</key><string>%@: %#@files@ in %#@folders@</string>{}{}</dict></dict></plist>",
            number("files", "<key>zero</key><string>nothing</string><key>one</key><string>one file</string><key>other</key><string>%lld files</string>"),
            number("folders", "<key>one</key><string>%lld folder</string><key>other</key><string>%lld folders</string>"),
        );
        std::fs::write(&file, body).unwrap();
        let text = text_in(&file, "k").unwrap();
        assert!(text_in(&file, "other").is_none());
        let say = |files: u64, folders: u64| {
            let words = [crate::support::text("Disk") as u64, files, folders];
            crate::format::format(&text, &mut obuntu_abi_objc::variadic::VaArgs::in_slots(words.as_ptr()), None)
        };
        assert_eq!(say(1, 2), "Disk: one file in 2 folders");
        assert_eq!(say(0, 1), "Disk: nothing in 1 folder");
        assert_eq!(say(5, 0), "Disk: 5 files in 0 folders");
        std::fs::remove_file(&file).unwrap();
    }
}
