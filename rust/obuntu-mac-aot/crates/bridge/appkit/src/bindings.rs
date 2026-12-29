//! Cocoa Bindings: controls that show a value of another object and change it, and the
//! controllers between them and an app's own data.
//!
//! What a binding shows is asked for again whenever anything along its key path changes. What a
//! person does to a control goes the other way before the control's action is sent.

use obuntu_abi_foundation::kvc;
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use std::collections::HashMap;

const NOT_FOUND: usize = isize::MAX as usize;

fn key(k: &str) -> usize {
    text(k) as usize
}
fn number(n: usize) -> Id {
    send(class("NSNumber"), "numberWithInteger:", &[n])
}
fn truth(b: bool) -> Id {
    send(class("NSNumber"), "numberWithBool:", &[b as usize])
}
fn is_true(v: Id) -> bool {
    !v.is_null() && !is_marker(v) && responds(v, "boolValue") && asks(v, "boolValue", &[])
}

// ---------------------------------------------------------------- Markers

/// What stands for a value where there is not just one.
struct Marker(&'static str);
impl Default for Marker {
    fn default() -> Marker {
        Marker("NSNotApplicableMarker")
    }
}
const MARKERS: [&str; 3] = ["NSMultipleValuesMarker", "NSNoSelectionMarker", "NSNotApplicableMarker"];
pub(crate) fn marker(name: &'static str) -> Id {
    static ALL: std::sync::Mutex<Vec<(&str, usize)>> = std::sync::Mutex::new(Vec::new());
    let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(m) = all.iter().find(|m| m.0 == name) {
        return m.1 as Id;
    }
    let m = obuntu_abi_objc::runtime::pin_objc_immortal(objc_retain(make(define::<Marker>("_NSStateMarker", "NSObject"), Marker(name))));
    all.push((name, m as usize));
    m
}
extern "C-unwind" fn marker_text(o: Id, _: Sel) -> Id {
    text(&format!("<{}>", with::<Marker, _>(o, |m| m.0)))
}
fn is_marker(v: Id) -> bool {
    MARKERS.iter().any(|m| marker(m) == v)
}
pub extern "C-unwind" fn is_controller_marker(v: Id) -> bool {
    is_marker(v)
}

// ---------------------------------------------------------------- Transformers

fn transformer(name: &str) -> Id {
    send(class("NSValueTransformer"), "valueTransformerForName:", &[key(name)])
}

// ---------------------------------------------------------------- One binding

#[derive(Default)]
struct Binding {
    /// The object that shows the value; it has this binding, not the other way round.
    source: usize,
    name: String,
    target: Held,
    path: String,
    options: Held,
    /// Set while it writes, so that it does not answer itself.
    busy: bool,
    ended: bool,
}
fn b<R>(o: Id, f: impl FnOnce(&mut Binding) -> R) -> R {
    with::<Binding, _>(o, f)
}
fn option(o: Id, name: &str) -> Id {
    let d = b(o, |b| b.options.clone());
    if d.get().is_null() {
        return NIL;
    }
    let v = send(d.get(), "objectForKey:", &[key(name)]);
    if v == send(class("NSNull"), "null", &[]) { NIL } else { v }
}
fn table(o: Id) -> Id {
    let had = props::load(o, "bindings") as Id;
    if !had.is_null() {
        return had;
    }
    let new = send(class("NSMutableDictionary"), "dictionary", &[]);
    props::store(o, "bindings", Kind::Strong, new as u64);
    new
}
fn binding(o: Id, name: &str) -> Id {
    if o.is_null() || props::load(o, "bindings") == 0 { NIL } else { send(table(o), "objectForKey:", &[key(name)]) }
}
fn all_of(o: Id) -> Vec<Id> {
    if o.is_null() || props::load(o, "bindings") == 0 { Vec::new() } else { list(send(table(o), "allValues", &[])) }
}
/// Names that end in a number belong together: `enabled`, `enabled2` and so on.
fn stem(name: &str) -> &str {
    name.trim_end_matches(|c: char| c.is_ascii_digit())
}

extern "C-unwind" fn bind(o: Id, _: Sel, name: Id, to: Id, path: Id, options: Id) {
    let n = string(name).unwrap_or_default();
    unbind(o, std::ptr::null(), name);
    let new = make(class("_ObuntuBinding"), Binding { source: o as usize, name: n.clone(), target: Held::new(to), path: string(path).unwrap_or_default(), options: Held::new(options), busy: false, ended: false });
    send(table(o), "setObject:forKey:", &[new as usize, key(&n)]);
    if ["target", "argument", "doubleClickTarget", "doubleClickArgument"].contains(&stem(&n)) {
        // They are asked when something is done.
        return;
    }
    send(to, "addObserver:forKeyPath:options:context:", &[new as usize, path as usize, 0, 0]);
    if stem(&n) == "value" && is_a(o, "NSTableColumn") {
        return show_column(o, to, &string(path).unwrap_or_default());
    }
    refresh(new);
}
extern "C-unwind" fn unbind(o: Id, _: Sel, name: Id) {
    let old = binding(o, &string(name).unwrap_or_default());
    if old.is_null() {
        return;
    }
    end(old);
    send(table(o), "removeObjectForKey:", &[name as usize]);
}
fn end(old: Id) {
    let (to, path, ended) = b(old, |b| (b.target.clone(), b.path.clone(), std::mem::replace(&mut b.ended, true)));
    if !ended && kvc::is_observed(to.get(), old, &path) {
        send(to.get(), "removeObserver:forKeyPath:", &[old as usize, key(&path)]);
    }
}
extern "C-unwind" fn info(o: Id, _: Sel, name: Id) -> Id {
    let v = binding(o, &string(name).unwrap_or_default());
    if v.is_null() {
        return NIL;
    }
    let (to, path, options) = b(v, |b| (b.target.clone(), b.path.clone(), b.options.clone()));
    let d = send(class("NSMutableDictionary"), "dictionary", &[]);
    let options = if options.get().is_null() { send(class("NSDictionary"), "dictionary", &[]) } else { options.get() };
    for (k, v) in [("NSObservedObject", to.get()), ("NSObservedKeyPath", text(&path)), ("NSOptions", options)] {
        send(d, "setObject:forKey:", &[v as usize, key(k)]);
    }
    d
}
extern "C-unwind" fn changed_there(o: Id, _: Sel, _path: Id, _of: Id, _change: Id, _: usize) {
    if !b(o, |b| b.busy || b.ended) {
        refresh(o);
    }
}

/// The value a binding shows now, as its options have it.
fn current(o: Id) -> Id {
    let (to, path) = b(o, |b| (b.target.clone(), b.path.clone()));
    let mut v = send(to.get(), "valueForKeyPath:", &[key(&path)]);
    if v == send(class("NSNull"), "null", &[]) {
        v = NIL;
    }
    if is_marker(v) {
        return v;
    }
    let t = option(o, "NSValueTransformer");
    let t = if t.is_null() { option(o, "NSValueTransformerName") } else { t };
    let t = if is_a(t, "NSString") { transformer(&string(t).unwrap_or_default()) } else { t };
    if !t.is_null() {
        v = send(t, "transformedValue:", &[v as usize]);
    }
    v
}
fn placeholder(o: Id, v: Id) -> Id {
    let name = if v.is_null() {
        "NSNullPlaceholder"
    } else if v == marker(MARKERS[0]) {
        "NSMultipleValuesPlaceholder"
    } else if v == marker(MARKERS[1]) {
        "NSNoSelectionPlaceholder"
    } else {
        "NSNotApplicablePlaceholder"
    };
    option(o, name)
}
/// Has the object show what is there.
fn refresh(o: Id) {
    pooled(|| {
        let (source, name) = b(o, |b| (b.source as Id, b.name.clone()));
        let v = current(o);
        apply(source, o, &name, v);
        let depends = option(o, "NSConditionallySetsEnabled");
        let may = is_a(source, "NSControl") || is_a(source, "NSTextView");
        if may && is_true(depends) && binding(source, "enabled").is_null() {
            let there = v != marker(MARKERS[1]) && v != marker(MARKERS[2]);
            kvc::set_if_known(source, "enabled", truth(there));
        }
    });
}
fn set(o: Id, name: &str, v: Id) {
    if !kvc::set_if_known(o, name, v) {
        props::store(o, "unboundValue", Kind::Strong, v as u64);
    }
}
fn plain(v: Id) -> Id {
    if is_marker(v) { NIL } else { v }
}
fn shown(o: Id, v: Id) -> Id {
    if v.is_null() || is_marker(v) { placeholder(o, v) } else { v }
}
fn apply(source: Id, o: Id, name: &str, v: Id) {
    match stem(name) {
        // All of them have to be so, or one of them is enough.
        "enabled" | "editable" | "hidden" => {
            let mut values = all_of(source).into_iter().filter(|&x| stem(&b(x, |b| b.name.clone())) == stem(name)).map(|x| is_true(shown(x, current(x))));
            let on = if stem(name) == "hidden" { values.any(|v| v) } else { values.all(|v| v) };
            return set(source, stem(name), truth(on));
        }
        "displayPatternTitle" | "displayPatternValue" => return pattern(source, stem(name)),
        _ => {}
    }
    if is_a(source, "NSController") {
        return set(source, name, plain(v));
    }
    let whole = |v: Id| if responds(v, "integerValue") { send(v, "integerValue", &[]) as usize } else { 0 };
    match name {
        "value" | "attributedString" | "data" => show(source, o, v),
        "selectedIndex" => {
            let i = if plain(v).is_null() { usize::MAX } else { whole(v) };
            choose(source, i);
        }
        "selectedTag" => {
            let sel = if is_a(source, "NSSegmentedControl") { "selectSegmentWithTag:" } else { "selectItemWithTag:" };
            if responds(source, sel) {
                send(source, sel, &[if is_marker(v) { usize::MAX } else { whole(v) }]);
            }
        }
        "selectedObject" => {
            let i = items(source).into_iter().position(|i| same(send(i, "representedObject", &[]), plain(v)));
            choose(source, i.unwrap_or(usize::MAX));
        }
        "selectedValue" => {
            let want = string(send(plain(v), "description", &[]));
            let i = items(source).into_iter().position(|i| string(send(i, "title", &[])) == want);
            choose(source, i.unwrap_or(usize::MAX));
        }
        "selectedLabel" => {
            let want = string(plain(v));
            let n = send(source, "segmentCount", &[]) as usize;
            let i = (0..n).find(|&i| string(send(source, "labelForSegment:", &[i])) == want);
            choose(source, i.unwrap_or(usize::MAX));
        }
        "content" | "contentObjects" | "contentValues" if is_a(source, "NSPopUpButton") => fill(source),
        "content" if is_a(source, "NSTableView") => {
            send(source, "reloadData", &[]);
        }
        "contentValues" | "content" if is_a(source, "NSComboBox") => {
            send(source, "removeAllItems", &[]);
            send(source, "addItemsWithObjectValues:", &[plain(v) as usize]);
        }
        "selectionIndexes" if is_a(source, "NSTableView") => {
            let i = if plain(v).is_null() { send(class("NSIndexSet"), "indexSet", &[]) } else { v };
            if !same(send(source, "selectedRowIndexes", &[]), i) {
                send(source, "selectRowIndexes:byExtendingSelection:", &[i as usize, 0]);
            }
        }
        "animate" => {
            send(source, if is_true(v) { "startAnimation:" } else { "stopAnimation:" }, &[0]);
        }
        "isIndeterminate" => set(source, "indeterminate", truth(is_true(v))),
        "fontName" | "fontSize" | "fontBold" | "fontItalic" | "fontFamilyName" => font(source, name, plain(v)),
        "visible" if is_a(source, "NSWindow") => {
            send(source, if is_true(v) { "orderFront:" } else { "orderOut:" }, &[0]);
        }
        "title" | "label" | "toolTip" | "alternateTitle" | "paletteLabel" | "headerTitle" => {
            let v = shown(o, v);
            let s = if v.is_null() { text("") } else if is_a(v, "NSString") { v } else { send(v, "description", &[]) };
            set(source, name, s);
        }
        _ => {
            let v = shown(o, v);
            set(source, name, plain(v));
        }
    }
}
fn same(a: Id, b: Id) -> bool {
    a == b || !a.is_null() && !b.is_null() && asks(a, "isEqual:", &[b as usize])
}
/// The main value of each kind of control.
fn show(source: Id, o: Id, v: Id) {
    let real = |v: Id| if responds(plain(v), "doubleValue") { asks_real(v, "doubleValue") } else { 0.0 };
    if is_a(source, "NSMenuItem") || is_a(source, "NSButton") && !is_a(source, "NSPopUpButton") || is_a(source, "NSSwitch") {
        const MIXED: usize = usize::MAX;
        let state = if v == marker(MARKERS[0]) { MIXED } else { is_true(shown(o, v)) as usize };
        if state == MIXED && is_a(source, "NSButton") {
            send(source, "setAllowsMixedState:", &[1]);
        }
        send(source, "setState:", &[state]);
    } else if is_a(source, "NSImageView") {
        let v = shown(o, v);
        let picture = match () {
            _ if is_a(v, "NSString") && b(o, |b| b.name == "valuePath") => objc_autorelease(send(send(class("NSImage"), "alloc", &[]), "initWithContentsOfFile:", &[v as usize])),
            _ if is_a(v, "NSString") => send(class("NSImage"), "imageNamed:", &[v as usize]),
            _ if is_a(v, "NSData") => objc_autorelease(send(send(class("NSImage"), "alloc", &[]), "initWithData:", &[v as usize])),
            _ => v,
        };
        send(source, "setImage:", &[picture as usize]);
    } else if ["NSSlider", "NSStepper", "NSProgressIndicator", "NSLevelIndicator"].iter().any(|c| is_a(source, c)) {
        let v = objc_autorelease(obuntu_abi_foundation::collections::nsnumber_double(real(shown(o, v))));
        kvc::set_if_known(source, "doubleValue", v);
    } else if is_a(source, "NSTextView") {
        let v = shown(o, v);
        if is_a(v, "NSAttributedString") {
            send(send(source, "textStorage", &[]), "setAttributedString:", &[v as usize]);
        } else {
            let s = if v.is_null() { text("") } else { send(v, "description", &[]) };
            if string(send(source, "string", &[])) != string(s) {
                send(source, "setString:", &[s as usize]);
            }
        }
    } else if is_a(source, "NSColorWell") {
        send(source, "setColor:", &[plain(v) as usize]);
    } else if is_a(source, "NSDatePicker") {
        send(source, "setDateValue:", &[plain(v) as usize]);
    } else if is_a(source, "NSTextField") && (v.is_null() || is_marker(v)) {
        // What stands for nothing is greyed: it is no value of the field's.
        let p = placeholder(o, v);
        send(source, "setObjectValue:", &[0]);
        if is_a(p, "NSString") {
            send(source, "setPlaceholderString:", &[p as usize]);
        }
    } else if responds(source, "setObjectValue:") {
        send(source, "setObjectValue:", &[plain(v) as usize]);
    } else {
        set(source, "value", plain(v));
    }
}
/// `%{title1}@ of %{title2}@`, each filled in by the binding of its number.
fn pattern(source: Id, stem_: &str) {
    let mut all: Vec<Id> = all_of(source).into_iter().filter(|&x| stem(&b(x, |b| b.name.clone())) == stem_).collect();
    all.sort_by_key(|&x| b(x, |b| b.name[stem_.len()..].parse::<usize>().unwrap_or(1)));
    let form = all.iter().map(|&x| option(x, "NSDisplayPattern")).find(|p| !p.is_null()).and_then(string).unwrap_or_else(|| "%{value1}@".into());
    let mut said = form;
    for x in all {
        let n = b(x, |b| b.name[stem_.len()..].parse::<usize>().unwrap_or(1));
        let v = shown(x, current(x));
        let s = if plain(v).is_null() { String::new() } else { string(send(v, "description", &[])).unwrap_or_default() };
        for word in ["value", "title"] {
            said = said.replace(&format!("%{{{word}{n}}}@"), &s);
        }
    }
    let setter = if stem_ == "displayPatternTitle" { "setTitle:" } else { "setStringValue:" };
    if responds(source, setter) {
        send(source, setter, &[key(&said)]);
    }
}
fn font(source: Id, what: &str, v: Id) {
    let f = send(source, "font", &[]);
    let m = send(class("NSFontManager"), "sharedFontManager", &[]);
    let f = if f.is_null() { crate::font::usual() } else { f };
    let trait_ = |t: usize| send(m, if is_true(v) { "convertFont:toHaveTrait:" } else { "convertFont:toNotHaveTrait:" }, &[f as usize, t]);
    let new = match what {
        "fontBold" => trait_(2),
        "fontItalic" => trait_(1),
        "fontFamilyName" | "fontName" if !v.is_null() => send(m, if what == "fontName" { "convertFont:toFace:" } else { "convertFont:toFamily:" }, &[f as usize, v as usize]),
        _ => f,
    };
    if !new.is_null() {
        send(source, "setFont:", &[new as usize]);
    }
}

// ---------------------------------------------------------------- Lists to choose from

fn items(p: Id) -> Vec<Id> {
    if responds(p, "itemArray") { list(send(p, "itemArray", &[])) } else { Vec::new() }
}
fn choose(source: Id, i: usize) {
    if is_a(source, "NSSegmentedControl") {
        send(source, "setSelectedSegment:", &[i]);
    } else if is_a(source, "NSTabView") {
        if i != usize::MAX {
            send(source, "selectTabViewItemAtIndex:", &[i]);
        }
    } else if responds(source, "selectItemAtIndex:") {
        send(source, "selectItemAtIndex:", &[i]);
    }
}
/// The items of a pop-up menu from what its content bindings say.
fn fill(p: Id) {
    let get = |n: &str| {
        let x = binding(p, n);
        if x.is_null() { None } else { Some(list(plain(current(x)))) }
    };
    let (content, objects, titles) = (get("content"), get("contentObjects"), get("contentValues"));
    let Some(all) = content.clone().or(objects.clone()).or(titles.clone()) else { return };
    send(p, "removeAllItems", &[]);
    let menu = send(p, "menu", &[]);
    let main = ["content", "contentObjects", "contentValues"].iter().map(|n| binding(p, n)).find(|x| !x.is_null()).unwrap_or(NIL);
    let add = |t: Id, o: Id| {
        let i = objc_autorelease(send(send(class("NSMenuItem"), "alloc", &[]), "initWithTitle:action:keyEquivalent:", &[t as usize, 0, key("")]));
        send(i, "setRepresentedObject:", &[o as usize]);
        send(menu, "addItem:", &[i as usize]);
    };
    if is_true(option(main, "NSInsertsNullPlaceholder")) {
        let t = option(main, "NSNullPlaceholder");
        add(if t.is_null() { text("") } else { send(t, "description", &[]) }, NIL);
    }
    for (i, &o) in all.iter().enumerate() {
        let t = titles.as_ref().and_then(|t| t.get(i)).copied().unwrap_or(o);
        let r = objects.as_ref().and_then(|t| t.get(i)).copied().unwrap_or(o);
        add(send(t, "description", &[]), r);
    }
    for n in ["selectedObject", "selectedValue", "selectedTag", "selectedIndex"] {
        let x = binding(p, n);
        if !x.is_null() {
            refresh(x);
        }
    }
}

// ---------------------------------------------------------------- Columns

/// A table whose columns are bound shows the controller's objects without a data source.
fn show_column(column: Id, to: Id, path: &str) {
    let t = send(column, "tableView", &[]);
    if t.is_null() {
        return;
    }
    if binding(t, "content").is_null() && path.starts_with("arrangedObjects") {
        bind(t, std::ptr::null(), text("content"), to, text("arrangedObjects"), NIL);
        bind(t, std::ptr::null(), text("selectionIndexes"), to, text("selectionIndexes"), NIL);
    }
    send(t, "reloadData", &[]);
}
/// The objects of a table that has them from a binding.
pub(crate) fn rows(t: Id) -> Option<Vec<Id>> {
    let x = binding(t, "content");
    (!x.is_null()).then(|| list(plain(current(x))))
}
/// What a bound column shows of a row.
pub(crate) fn cell_value(t: Id, column: Id, row: usize) -> Option<Id> {
    let x = binding(column, "value");
    if x.is_null() {
        return None;
    }
    let path = b(x, |b| b.path.clone());
    let object = *rows(t)?.get(row)?;
    let rest = path.strip_prefix("arrangedObjects.").unwrap_or("self");
    let v = if rest == "self" { object } else { send(object, "valueForKeyPath:", &[key(rest)]) };
    Some(v)
}
// ---------------------------------------------------------------- What a person did

/// Writes a value to where a binding has it from.
fn write(o: Id, v: Id) {
    let (to, path, name) = b(o, |b| (b.target.clone(), b.path.clone(), b.name.clone()));
    let mut v = v;
    let t = option(o, "NSValueTransformer");
    let t = if t.is_null() { option(o, "NSValueTransformerName") } else { t };
    let t = if is_a(t, "NSString") { transformer(&string(t).unwrap_or_default()) } else { t };
    if !t.is_null() {
        if !asks(send(t, "class", &[]), "allowsReverseTransformation", &[]) {
            return;
        }
        v = send(t, "reverseTransformedValue:", &[v as usize]);
    }
    if is_true(option(o, "NSValidatesImmediately")) {
        let mut error = NIL;
        if !asks(to.get(), "validateValue:forKeyPath:error:", &[&raw mut v as usize, key(&path), &raw mut error as usize]) {
            if !error.is_null() {
                send(crate::app::shared_application(), "presentError:", &[error as usize]);
            }
            return refresh(o);
        }
    }
    b(o, |b| b.busy = true);
    send(to.get(), "setValue:forKeyPath:", &[v as usize, key(&path)]);
    b(o, |b| b.busy = false);
    // Others of the same object may show it too; and it may have been taken otherwise.
    if name != "value" || !is_a(b(o, |b| b.source) as Id, "NSTextField") {
        refresh(o);
    }
}
/// The value a control has now, for one of its bindings.
fn now(source: Id, name: &str) -> Option<Id> {
    let real = || Some(objc_autorelease(obuntu_abi_foundation::collections::nsnumber_double(asks_real(source, "doubleValue"))));
    Some(match name {
        "value" if is_a(source, "NSMenuItem") || is_a(source, "NSSwitch") || is_a(source, "NSButton") && !is_a(source, "NSPopUpButton") => truth(send(source, "state", &[]) as isize != 0),
        "value" if ["NSSlider", "NSStepper", "NSLevelIndicator"].iter().any(|c| is_a(source, c)) => return real(),
        "value" | "attributedString" if is_a(source, "NSTextView") => {
            if name == "attributedString" { objc_autorelease(send(send(source, "textStorage", &[]), "copy", &[])) } else { objc_autorelease(send(send(source, "string", &[]), "copy", &[])) }
        }
        "value" if is_a(source, "NSColorWell") => send(source, "color", &[]),
        "value" if is_a(source, "NSDatePicker") => send(source, "dateValue", &[]),
        "value" if is_a(source, "NSImageView") => send(source, "image", &[]),
        "value" if responds(source, "objectValue") => {
            let v = send(source, "objectValue", &[]);
            // Nothing at all is nil.
            if is_a(v, "NSString") && string(v).is_some_and(|s| s.is_empty()) { NIL } else { v }
        }
        "selectedIndex" => {
            let m = ["selectedSegment", "indexOfSelectedItem"].into_iter().find(|m| responds(source, m));
            match m {
                Some(m) => number(send(source, m, &[]) as usize),
                None if is_a(source, "NSTabView") => number(send(source, "indexOfTabViewItem:", &[send(source, "selectedTabViewItem", &[]) as usize]) as usize),
                None => return None,
            }
        }
        "selectedTag" => number(send(source, "selectedTag", &[]) as usize),
        "selectedObject" => send(send(source, "selectedItem", &[]), "representedObject", &[]),
        "selectedValue" => send(source, "titleOfSelectedItem", &[]),
        "selectedLabel" => send(source, "labelForSegment:", &[send(source, "selectedSegment", &[]) as usize]),
        "selectionIndexes" => send(source, "selectedRowIndexes", &[]),
        "sortDescriptors" => send(source, "sortDescriptors", &[]),
        _ => return None,
    })
}
/// A control was changed by a person: what it is bound to changes too.
pub(crate) fn changed(source: Id) {
    for o in all_of(source) {
        let name = b(o, |b| b.name.clone());
        if let Some(v) = now(source, &name) {
            write(o, v);
        }
    }
}
/// The same as text is typed, for a field that is to follow at once.
pub(crate) fn typed(source: Id) {
    for o in all_of(source) {
        if b(o, |b| b.name == "value" || b.name == "attributedString") && (is_true(option(o, "NSContinuouslyUpdatesValue")) || !is_a(source, "NSTextField")) {
            if let Some(v) = now(source, &b(o, |b| b.name.clone())) {
                write(o, v);
            }
        }
    }
}
/// A control was used: its bindings, then its action.
pub(crate) fn act(source: Id, action: usize, target: usize) {
    changed(source);
    perform(source, "target", "argument");
    if action != 0 {
        send(source, "sendAction:to:", &[action, target]);
    }
}
/// A menu item was chosen. Says whether a binding had it do something.
pub(crate) fn chosen(item: Id) -> bool {
    let v = binding(item, "value");
    if !v.is_null() {
        let on = send(item, "state", &[]) as isize != 0;
        write(v, truth(!on));
    }
    perform(item, "target", "argument") || !v.is_null()
}
/// Sends the message a `target` binding names, with what the `argument` ones say.
pub(crate) fn perform(source: Id, target: &str, argument: &str) -> bool {
    let t = binding(source, target);
    let Some(sel) = string(if t.is_null() { NIL } else { option(t, "NSSelectorName") }) else { return false };
    let object = plain(current(t));
    if object.is_null() || !responds(object, &sel) {
        return false;
    }
    let mut arguments: Vec<Id> = all_of(source).into_iter().filter(|&x| stem(&b(x, |b| b.name.clone())) == argument).collect();
    arguments.sort_by_key(|&x| b(x, |b| b.name.clone()));
    let values: Vec<usize> = arguments.into_iter().map(|x| plain(current(x)) as usize).collect();
    send(object, &sel, &values[..values.len().min(4)]);
    true
}

// ---------------------------------------------------------------- Values of controls

/// `objectValue`: what a formatter makes text of and back.
extern "C-unwind" fn set_object(o: Id, _: Sel, v: Id) {
    let f = send(o, "formatter", &[]);
    props::store(o, "objectValue", Kind::Strong, v as u64);
    if is_a(v, "NSAttributedString") {
        send(o, "setAttributedStringValue:", &[v as usize]);
        return;
    }
    let made = if f.is_null() || v.is_null() { NIL } else { send(f, "stringForObjectValue:", &[v as usize]) };
    let s = if !made.is_null() {
        made
    } else if v.is_null() {
        text("")
    } else if is_a(v, "NSString") {
        v
    } else if is_a(v, "NSNumber") {
        send(v, "stringValue", &[])
    } else {
        send(v, "description", &[])
    };
    send(o, "setStringValue:", &[s as usize]);
    props::store(o, "objectText", Kind::Copy, s as u64);
}
extern "C-unwind" fn object(o: Id, _: Sel) -> Id {
    let s = send(o, "stringValue", &[]);
    let had = props::load(o, "objectValue") as Id;
    // Not touched since it was given.
    if !had.is_null() && string(props::load(o, "objectText") as Id) == string(s) {
        return had;
    }
    let f = send(o, "formatter", &[]);
    if !f.is_null() {
        let mut v = NIL;
        if asks(f, "getObjectValue:forString:errorDescription:", &[&raw mut v as usize, s as usize, 0]) {
            return v;
        }
        return NIL;
    }
    s
}
macro_rules! take_from {
    ($($sel:literal $get:literal $set:literal),*) => {&[$(($sel, {
        extern "C-unwind" fn f(o: Id, _: Sel, from: Id) {
            if $get == "doubleValue" || $get == "floatValue" {
                let v = objc_autorelease(obuntu_abi_foundation::collections::nsnumber_double(asks_real(from, "doubleValue")));
                kvc::set_if_known(o, "doubleValue", v);
            } else {
                send(o, $set, &[send(from, $get, &[]) as usize]);
            }
        }
        f as P
    })),*]};
}

// ---------------------------------------------------------------- Controllers

#[derive(Default)]
struct Nothing;
extern "C-unwind" fn yes(_: Id, _: Sel) -> bool {
    true
}
extern "C-unwind" fn did_begin(o: Id, _: Sel, editor: Id) {
    let all = props::load(o, "editors") as Id;
    let all = if all.is_null() { send(class("NSArray"), "array", &[]) } else { all };
    let v = send(all, "arrayByAddingObject:", &[editor as usize]);
    props::store(o, "editors", Kind::Strong, v as u64);
}
extern "C-unwind" fn did_end(o: Id, _: Sel, editor: Id) {
    let left = array(list(props::load(o, "editors") as Id).into_iter().filter(|&e| e != editor).collect());
    props::store(o, "editors", Kind::Strong, left as u64);
}
extern "C-unwind" fn is_editing(o: Id, _: Sel) -> bool {
    !list(props::load(o, "editors") as Id).is_empty()
}
extern "C-unwind" fn commit(o: Id, _: Sel) -> bool {
    list(props::load(o, "editors") as Id).into_iter().all(|e| !responds(e, "commitEditing") || asks(e, "commitEditing", &[]))
}
extern "C-unwind" fn discard(o: Id, _: Sel) {
    for e in list(props::load(o, "editors") as Id) {
        if responds(e, "discardEditing") {
            send(e, "discardEditing", &[]);
        }
    }
}

/// Stands for all the objects that are chosen at once.
#[derive(Default)]
struct Chosen(usize);
fn selection_of(c: Id) -> Id {
    let had = props::load(c, "selectionProxy") as Id;
    if !had.is_null() {
        return had;
    }
    let new = make(class("_NSControllerObjectProxy"), Chosen(c as usize));
    props::store(c, "selectionProxy", Kind::Strong, new as u64);
    new
}
extern "C-unwind" fn chosen_objects(p: Id, _: Sel) -> Id {
    send(with::<Chosen, _>(p, |c| c.0) as Id, "selectedObjects", &[])
}
extern "C-unwind" fn chosen_get(p: Id, _: Sel, k: Id) -> Id {
    let c = with::<Chosen, _>(p, |c| c.0) as Id;
    let all = list(send(c, "selectedObjects", &[]));
    let one = string(k).as_deref() == Some("self");
    let mut values = all.iter().map(|&o| if one { o } else { send(o, "valueForKeyPath:", &[k as usize]) });
    let Some(first) = values.next() else { return marker(MARKERS[1]) };
    if props::load(c, "alwaysUsesMultipleValuesMarker") != 0 && all.len() > 1 {
        return marker(MARKERS[0]);
    }
    if values.all(|v| same(v, first)) { first } else { marker(MARKERS[0]) }
}
extern "C-unwind" fn chosen_set(p: Id, _: Sel, v: Id, k: Id) {
    for o in list(chosen_objects(p, std::ptr::null())) {
        send(o, "setValue:forKeyPath:", &[v as usize, k as usize]);
    }
}

fn change<R>(o: Id, keys: &[&str], f: impl FnOnce() -> R) -> R {
    keys.iter().for_each(|k| kvc::changes(o, k));
    let r = f();
    keys.iter().rev().for_each(|k| kvc::changed(o, k));
    r
}
const SELECTION: [&str; 6] = ["selectionIndexes", "selectionIndex", "selectedObjects", "selection", "canRemove", "canSelectNext"];

extern "C-unwind" fn oc_init(o: Id, _: Sel, content: Id) -> Id {
    let o = send(o, "init", &[]);
    send(o, "setContent:", &[content as usize]);
    o
}
extern "C-unwind" fn oc_decode(o: Id, _: Sel, c: Id) -> Id {
    let o = send(o, "init", &[]);
    let has = |k: &str| asks(c, "containsValueForKey:", &[key(k)]);
    for (k, p) in [
        ("NSEditable", "editable"),
        ("NSAutomaticallyPreparesContent", "automaticallyPreparesContent"),
        ("NSAvoidsEmptySelection", "avoidsEmptySelection"),
        ("NSPreservesSelection", "preservesSelection"),
        ("NSSelectsInsertedObjects", "selectsInsertedObjects"),
        ("NSClearsFilterPredicateOnInsertion", "clearsFilterPredicateOnInsertion"),
        ("NSAlwaysUsesMultipleValuesMarker", "alwaysUsesMultipleValuesMarker"),
        ("NSAutomaticallyRearrangesObjects", "automaticallyRearrangesObjects"),
    ] {
        if has(k) {
            props::store(o, p, Kind::Int, asks(c, "decodeBoolForKey:", &[key(k)]) as u64);
        }
    }
    if has("NSObjectClassName") {
        let n = string(send(c, "decodeObjectForKey:", &[key("NSObjectClassName")])).unwrap_or_default();
        props::store(o, "objectClass", Kind::Int, class(&n) as u64);
    }
    o
}
extern "C-unwind" fn oc_awake(o: Id, _: Sel) {
    if props::load(o, "automaticallyPreparesContent") != 0 {
        send(o, "prepareContent", &[]);
    }
}
extern "C-unwind" fn oc_content(o: Id, _: Sel) -> Id {
    props::load(o, "content") as Id
}
extern "C-unwind" fn oc_set_content(o: Id, _: Sel, v: Id) {
    change(o, &["content", "contentObject", "selectedObjects", "selection"], || props::store(o, "content", Kind::Strong, v as u64));
}
extern "C-unwind" fn oc_selected(o: Id, _: Sel) -> Id {
    let c = oc_content(o, std::ptr::null());
    array(if c.is_null() { Vec::new() } else { vec![c] })
}
extern "C-unwind" fn oc_selection(o: Id, _: Sel) -> Id {
    selection_of(o)
}
extern "C-unwind" fn oc_new(o: Id, _: Sel) -> Id {
    let c = send(o, "objectClass", &[]);
    send(c, "new", &[])
}
extern "C-unwind" fn oc_class(o: Id, _: Sel) -> Id {
    let c = props::load(o, "objectClass") as Id;
    if c.is_null() { class("NSMutableDictionary") } else { c }
}
extern "C-unwind" fn oc_prepare(o: Id, _: Sel) {
    let n = objc_autorelease(send(o, "newObject", &[]));
    send(o, "setContent:", &[n as usize]);
}
extern "C-unwind" fn oc_add(o: Id, _: Sel, _: Id) {
    let n = objc_autorelease(send(o, "newObject", &[]));
    send(o, "addObject:", &[n as usize]);
}
extern "C-unwind" fn oc_remove(o: Id, _: Sel, _: Id) {
    for x in list(send(o, "selectedObjects", &[])) {
        send(o, "removeObject:", &[x as usize]);
    }
}
extern "C-unwind" fn oc_add_object(o: Id, _: Sel, v: Id) {
    send(o, "setContent:", &[v as usize]);
}
extern "C-unwind" fn oc_remove_object(o: Id, _: Sel, v: Id) {
    if oc_content(o, std::ptr::null()) == v {
        send(o, "setContent:", &[0]);
    }
}
extern "C-unwind" fn oc_can_add(o: Id, _: Sel) -> bool {
    props::load_or(o, "editable", 1) != 0
}
extern "C-unwind" fn oc_can_remove(o: Id, _: Sel) -> bool {
    props::load_or(o, "editable", 1) != 0 && !list(send(o, "selectedObjects", &[])).is_empty()
}
extern "C-unwind" fn oc_validate(o: Id, _: Sel, item: Id) -> bool {
    // SAFETY: an action is a string that stays.
    let a = send(item, "action", &[]) as Sel;
    let a = if a.is_null() { String::new() } else { unsafe { std::ffi::CStr::from_ptr(a) }.to_string_lossy().into_owned() };
    let ask = |m: &str| asks(o, m, &[]);
    match a.as_str() {
        "add:" | "insert:" => ask("canAdd"),
        "remove:" => ask("canRemove"),
        "selectNext:" => ask("canSelectNext"),
        "selectPrevious:" => ask("canSelectPrevious"),
        _ => true,
    }
}

// ---------------------------------------------------------------- Lists of objects

fn content(o: Id) -> Vec<Id> {
    list(props::load(o, "content") as Id)
}
fn arranged(o: Id) -> Vec<Id> {
    list(props::load(o, "arranged") as Id)
}
fn indexes(o: Id) -> Vec<usize> {
    let s = props::load(o, "indexes") as Id;
    let mut all = Vec::new();
    let mut i = if s.is_null() { NOT_FOUND } else { send(s, "firstIndex", &[]) as usize };
    while i != NOT_FOUND {
        all.push(i);
        i = send(s, "indexGreaterThanIndex:", &[i]) as usize;
    }
    all
}
fn index_set(all: impl IntoIterator<Item = usize>) -> Id {
    let s = send(class("NSMutableIndexSet"), "indexSet", &[]);
    all.into_iter().for_each(|i| {
        send(s, "addIndex:", &[i]);
    });
    s
}
extern "C-unwind" fn ac_arrange(o: Id, _: Sel, all: Id) -> Id {
    let mut a = all;
    let p = props::load(o, "filterPredicate") as Id;
    if !p.is_null() {
        a = send(a, "filteredArrayUsingPredicate:", &[p as usize]);
    }
    let s = props::load(o, "sortDescriptors") as Id;
    if !list(s).is_empty() {
        a = send(a, "sortedArrayUsingDescriptors:", &[s as usize]);
    }
    a
}
/// Sorts and filters again, and keeps the same objects chosen where it can.
fn arrange(o: Id, choose: Option<Vec<Id>>) {
    let before: Vec<Id> = if props::load_or(o, "preservesSelection", 1) != 0 { selected(o) } else { Vec::new() };
    let want = choose.unwrap_or(before);
    let kept: Vec<Held> = want.iter().map(|&w| Held::new(w)).collect();
    let keys: Vec<&str> = ["arrangedObjects"].into_iter().chain(SELECTION).collect();
    change(o, &keys, || {
        let all = array(content(o));
        let a = send(o, "arrangeObjects:", &[all as usize]);
        props::store(o, "arranged", Kind::Strong, a as u64);
        let now = list(a);
        let mut at: Vec<usize> = kept.iter().filter_map(|w| now.iter().position(|&x| x == w.get())).collect();
        if at.is_empty() && !now.is_empty() && props::load_or(o, "avoidsEmptySelection", 1) != 0 {
            at.push(0);
        }
        props::store(o, "indexes", Kind::Strong, index_set(at) as u64);
    });
    tell_back(o);
}
/// What is chosen here may be kept elsewhere too.
fn tell_back(o: Id) {
    for name in ["selectionIndexes", "sortDescriptors"] {
        let x = binding(o, name);
        if !x.is_null() && !b(x, |b| b.busy) {
            let v = send(o, "valueForKey:", &[key(name)]);
            if !same(v, plain(current(x))) {
                write_quietly(x, v);
            }
        }
    }
}
fn write_quietly(x: Id, v: Id) {
    let (to, path) = b(x, |b| {
        b.busy = true;
        (b.target.clone(), b.path.clone())
    });
    send(to.get(), "setValue:forKeyPath:", &[v as usize, key(&path)]);
    b(x, |b| b.busy = false);
}
fn selected(o: Id) -> Vec<Id> {
    let a = arranged(o);
    indexes(o).into_iter().filter_map(|i| a.get(i).copied()).collect()
}
extern "C-unwind" fn ac_set_content(o: Id, _: Sel, v: Id) {
    let v = if is_a(v, "NSSet") { send(v, "allObjects", &[]) } else if v.is_null() || is_a(v, "NSArray") { v } else { array(vec![v]) };
    change(o, &["content", "contentArray"], || props::store(o, "content", Kind::Strong, v as u64));
    arrange(o, None);
}
extern "C-unwind" fn ac_arranged(o: Id, _: Sel) -> Id {
    array(arranged(o))
}
extern "C-unwind" fn ac_rearrange(o: Id, _: Sel) {
    arrange(o, None);
}
extern "C-unwind" fn ac_selected(o: Id, _: Sel) -> Id {
    array(selected(o))
}
extern "C-unwind" fn ac_indexes(o: Id, _: Sel) -> Id {
    index_set(indexes(o))
}
extern "C-unwind" fn ac_index(o: Id, _: Sel) -> usize {
    indexes(o).first().copied().unwrap_or(NOT_FOUND)
}
fn select(o: Id, at: Vec<usize>) -> bool {
    let n = arranged(o).len();
    let mut at: Vec<usize> = at.into_iter().filter(|&i| i < n).collect();
    at.sort_unstable();
    at.dedup();
    if at.is_empty() && n > 0 && props::load_or(o, "avoidsEmptySelection", 1) != 0 {
        at.push(0);
    }
    if at == indexes(o) {
        return false;
    }
    change(o, &SELECTION, || props::store(o, "indexes", Kind::Strong, index_set(at) as u64));
    tell_back(o);
    true
}
extern "C-unwind" fn ac_set_indexes(o: Id, _: Sel, s: Id) -> bool {
    let mut all = Vec::new();
    let mut i = if s.is_null() { NOT_FOUND } else { send(s, "firstIndex", &[]) as usize };
    while i != NOT_FOUND {
        all.push(i);
        i = send(s, "indexGreaterThanIndex:", &[i]) as usize;
    }
    select(o, all)
}
extern "C-unwind" fn ac_set_index(o: Id, _: Sel, i: usize) -> bool {
    select(o, if i == NOT_FOUND { Vec::new() } else { vec![i] })
}
extern "C-unwind" fn ac_select(o: Id, _: Sel, s: Id) -> bool {
    let mut all = indexes(o);
    let before = all.len();
    let mut i = send(s, "firstIndex", &[]) as usize;
    while i != NOT_FOUND {
        all.push(i);
        i = send(s, "indexGreaterThanIndex:", &[i]) as usize;
    }
    let _ = before;
    select(o, all)
}
extern "C-unwind" fn ac_deselect(o: Id, _: Sel, s: Id) -> bool {
    select(o, indexes(o).into_iter().filter(|&i| !asks(s, "containsIndex:", &[i])).collect())
}
extern "C-unwind" fn ac_set_selected(o: Id, _: Sel, all: Id) -> bool {
    let a = arranged(o);
    select(o, list(all).into_iter().filter_map(|x| a.iter().position(|&y| y == x)).collect())
}
extern "C-unwind" fn ac_can_next(o: Id, _: Sel) -> bool {
    indexes(o).last().is_some_and(|i| i + 1 < arranged(o).len())
}
extern "C-unwind" fn ac_can_previous(o: Id, _: Sel) -> bool {
    indexes(o).first().is_some_and(|&i| i > 0)
}
extern "C-unwind" fn ac_next(o: Id, s: Sel, _: Id) {
    if ac_can_next(o, s) {
        select(o, vec![indexes(o).last().unwrap() + 1]);
    }
}
extern "C-unwind" fn ac_previous(o: Id, s: Sel, _: Id) {
    if ac_can_previous(o, s) {
        select(o, vec![indexes(o)[0] - 1]);
    }
}
/// The list changed: where it is from, if it is bound, or the controller's own.
fn put(o: Id, new: Vec<Id>, choose: Option<Vec<Id>>) {
    let choose: Option<Vec<Held>> = choose.map(|c| c.into_iter().map(Held::new).collect());
    let v = array(new);
    let x = ["contentArray", "content"].iter().map(|n| binding(o, n)).find(|x| !x.is_null()).unwrap_or(NIL);
    if !x.is_null() {
        let v = objc_autorelease(send(v, "mutableCopy", &[]));
        write_quietly(x, v);
    }
    let v = objc_autorelease(send(v, "mutableCopy", &[]));
    change(o, &["content", "contentArray"], || props::store(o, "content", Kind::Strong, v as u64));
    arrange(o, choose.map(|c| c.iter().map(Held::get).collect()));
}
extern "C-unwind" fn ac_add_objects(o: Id, _: Sel, more: Id) {
    let mut all = content(o);
    let more = list(more);
    all.extend(&more);
    let choose = (props::load_or(o, "selectsInsertedObjects", 1) != 0).then_some(more);
    if props::load(o, "clearsFilterPredicateOnInsertion") != 0 {
        props::store(o, "filterPredicate", Kind::Strong, 0);
    }
    put(o, all, choose);
}
extern "C-unwind" fn ac_add_object(o: Id, s: Sel, v: Id) {
    if !v.is_null() {
        ac_add_objects(o, s, array(vec![v]));
    }
}
extern "C-unwind" fn ac_insert(o: Id, _: Sel, v: Id, i: usize) {
    // A place in what is shown is one before the same object in the list.
    let mut all = content(o);
    let at = arranged(o).get(i).and_then(|x| all.iter().position(|y| y == x)).unwrap_or(all.len());
    all.insert(at, v);
    put(o, all, (props::load_or(o, "selectsInsertedObjects", 1) != 0).then(|| vec![v]));
}
extern "C-unwind" fn ac_remove_objects(o: Id, _: Sel, gone: Id) {
    let gone = list(gone);
    put(o, content(o).into_iter().filter(|x| !gone.contains(x)).collect(), None);
}
extern "C-unwind" fn ac_remove_object(o: Id, s: Sel, v: Id) {
    ac_remove_objects(o, s, array(vec![v]));
}
extern "C-unwind" fn ac_remove_at(o: Id, s: Sel, i: usize) {
    if let Some(&v) = arranged(o).get(i) {
        ac_remove_object(o, s, v);
    }
}
extern "C-unwind" fn ac_remove_indexes(o: Id, s: Sel, at: Id) {
    let gone = arranged(o).into_iter().enumerate().filter(|(i, _)| asks(at, "containsIndex:", &[*i])).map(|x| x.1).collect();
    ac_remove_objects(o, s, array(gone));
}
extern "C-unwind" fn ac_remove(o: Id, s: Sel, _: Id) {
    ac_remove_objects(o, s, array(selected(o)));
}
extern "C-unwind" fn ac_prepare(o: Id, _: Sel) {
    send(o, "setContent:", &[send(class("NSMutableArray"), "array", &[]) as usize]);
}
extern "C-unwind" fn ac_filter(o: Id, _: Sel) -> Id {
    props::load(o, "filterPredicate") as Id
}
extern "C-unwind" fn ac_set_filter(o: Id, _: Sel, p: Id) {
    change(o, &["filterPredicate"], || props::store(o, "filterPredicate", Kind::Strong, p as u64));
    arrange(o, None);
}
extern "C-unwind" fn ac_sort(o: Id, _: Sel) -> Id {
    let v = props::load(o, "sortDescriptors") as Id;
    if v.is_null() { array(Vec::new()) } else { v }
}
extern "C-unwind" fn ac_set_sort(o: Id, s: Sel, v: Id) {
    if same(ac_sort(o, s), v) {
        return;
    }
    change(o, &["sortDescriptors"], || props::store(o, "sortDescriptors", Kind::Copy, v as u64));
    arrange(o, None);
}

// ---------------------------------------------------------------- Settings

/// The values of an app's settings, by name.
#[derive(Default)]
struct Values(usize);
extern "C-unwind" fn uc_shared(c: Id, _: Sel) -> Id {
    static ONE: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *ONE.get_or_init(|| obuntu_abi_objc::runtime::pin_objc_immortal(send(send(c, "alloc", &[]), "init", &[])) as usize) as Id
}
extern "C-unwind" fn uc_init(o: Id, _: Sel, defaults: Id, usual: Id) -> Id {
    props::store(o, "defaults", Kind::Strong, defaults as u64);
    props::store(o, "initialValues", Kind::Copy, usual as u64);
    o
}
extern "C-unwind" fn uc_decode(o: Id, _: Sel, c: Id) -> Id {
    if asks(c, "decodeBoolForKey:", &[key("NSSharedInstance")]) { objc_retain(uc_shared(class("NSUserDefaultsController"), std::ptr::null())) } else { send(o, "init", &[]) }
}
extern "C-unwind" fn uc_defaults(o: Id, _: Sel) -> Id {
    let d = props::load(o, "defaults") as Id;
    if d.is_null() { send(class("NSUserDefaults"), "standardUserDefaults", &[]) } else { d }
}
extern "C-unwind" fn uc_values(o: Id, _: Sel) -> Id {
    let had = props::load(o, "values") as Id;
    if !had.is_null() {
        return had;
    }
    let new = make(class("_NSUserDefaultsValuesProxy"), Values(o as usize));
    props::store(o, "values", Kind::Strong, new as u64);
    new
}
fn owner(v: Id) -> Id {
    with::<Values, _>(v, |v| v.0) as Id
}
extern "C-unwind" fn uv_objects(v: Id, s: Sel) -> Id {
    array(vec![uc_defaults(owner(v), s)])
}
extern "C-unwind" fn uv_get(v: Id, s: Sel, k: Id) -> Id {
    let c = owner(v);
    let waiting = props::load(c, "pending") as Id;
    let v = if waiting.is_null() { NIL } else { send(waiting, "objectForKey:", &[k as usize]) };
    let v = if v.is_null() { send(uc_defaults(c, s), "objectForKey:", &[k as usize]) } else { v };
    if !v.is_null() {
        return v;
    }
    let usual = props::load(c, "initialValues") as Id;
    if usual.is_null() { NIL } else { send(usual, "objectForKey:", &[k as usize]) }
}
extern "C-unwind" fn uv_set(v: Id, s: Sel, new: Id, k: Id) {
    let c = owner(v);
    if props::load_or(c, "appliesImmediately", 1) != 0 {
        send(uc_defaults(c, s), "setObject:forKey:", &[new as usize, k as usize]);
        return;
    }
    let mut waiting = props::load(c, "pending") as Id;
    if waiting.is_null() {
        waiting = send(class("NSMutableDictionary"), "dictionary", &[]);
        props::store(c, "pending", Kind::Strong, waiting as u64);
    }
    let name = string(k).unwrap_or_default();
    kvc::changes(v, &name);
    let null = send(class("NSNull"), "null", &[]);
    send(waiting, "setObject:forKey:", &[if new.is_null() { null } else { new } as usize, k as usize]);
    kvc::changed(v, &name);
}
extern "C-unwind" fn uc_save(o: Id, s: Sel, _: Id) {
    let waiting = Held::new(props::load(o, "pending") as Id);
    props::store(o, "pending", Kind::Strong, 0);
    for k in list(send(waiting.get(), "allKeys", &[])) {
        let v = send(waiting.get(), "objectForKey:", &[k as usize]);
        let v = if v == send(class("NSNull"), "null", &[]) { NIL } else { v };
        send(uc_defaults(o, s), "setObject:forKey:", &[v as usize, k as usize]);
    }
}
extern "C-unwind" fn uc_revert(o: Id, _: Sel, _: Id) {
    let waiting = Held::new(props::load(o, "pending") as Id);
    let names: Vec<String> = list(send(waiting.get(), "allKeys", &[])).into_iter().filter_map(string).collect();
    let v = uc_values(o, std::ptr::null());
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    change(v, &names, || props::store(o, "pending", Kind::Strong, 0));
}
extern "C-unwind" fn uc_has_changes(o: Id, _: Sel) -> bool {
    let p = props::load(o, "pending") as Id;
    !p.is_null() && send(p, "count", &[]) as usize > 0
}
extern "C-unwind" fn uc_revert_all(o: Id, s: Sel, _: Id) {
    let usual = props::load(o, "initialValues") as Id;
    for k in list(send(usual, "allKeys", &[])) {
        send(uc_defaults(o, s), "removeObjectForKey:", &[k as usize]);
    }
}

pub fn register() {
    let c = define::<Binding>("_ObuntuBinding", "NSObject");
    methods(c, &[("observeValueForKeyPath:ofObject:change:context:", changed_there as P)]);
    methods(define::<Marker>("_NSStateMarker", "NSObject"), &[("description", marker_text as P)]);
    let o = class("NSObject");
    methods(o, &[("bind:toObject:withKeyPath:options:", bind as P), ("unbind:", unbind as P), ("infoForBinding:", info as P)]);
    let replace = |c: Id, all: &[(&str, P)]| all.iter().for_each(|&(s, f)| obuntu_abi_foundation::payload::override_method(c as *mut _, s, f));
    let control = class("NSControl");
    replace(control, &[("setObjectValue:", set_object as P), ("objectValue", object as P)]);
    methods(control, take_from!("takeIntegerValueFrom:" "integerValue" "setIntegerValue:", "takeIntValueFrom:" "intValue" "setIntValue:", "takeDoubleValueFrom:" "doubleValue" "", "takeFloatValueFrom:" "floatValue" "",
        "takeStringValueFrom:" "stringValue" "setStringValue:", "takeObjectValueFrom:" "objectValue" "setObjectValue:"));

    let c = define::<Nothing>("NSController", "NSObject");
    methods(c, &[
        ("objectDidBeginEditing:", did_begin as P), ("objectDidEndEditing:", did_end as P), ("isEditing", is_editing as P), ("commitEditing", commit as P), ("discardEditing", discard as P),
    ]);
    let c = define::<Nothing>("NSObjectController", "NSController");
    methods(c, &[
        ("initWithContent:", oc_init as P), ("initWithCoder:", oc_decode as P), ("awakeFromNib", oc_awake as P), ("content", oc_content as P), ("contentObject", oc_content as P), ("setContent:", oc_set_content as P),
        ("setContentObject:", oc_set_content as P), ("selectedObjects", oc_selected as P), ("selection", oc_selection as P), ("newObject", oc_new as P), ("objectClass", oc_class as P), ("prepareContent", oc_prepare as P),
        ("add:", oc_add as P), ("remove:", oc_remove as P), ("addObject:", oc_add_object as P), ("removeObject:", oc_remove_object as P), ("canAdd", oc_can_add as P), ("canRemove", oc_can_remove as P),
        ("validateUserInterfaceItem:", oc_validate as P), ("validateMenuItem:", oc_validate as P),
    ]);
    props::bool_is_properties(c as *mut _, &[("editable", true)]);
    props::properties(c as *mut _, Kind::Int, &["automaticallyPreparesContent", "alwaysUsesMultipleValuesMarker"]);
    methods(c, &[("setObjectClass:", {
        extern "C-unwind" fn f(o: Id, _: Sel, c: Id) {
            props::store(o, "objectClass", Kind::Int, c as u64);
        }
        f as P
    })]);
    let c = define::<Nothing>("NSArrayController", "NSObjectController");
    methods(c, &[
        ("setContent:", ac_set_content as P), ("setContentArray:", ac_set_content as P), ("contentArray", oc_content as P), ("setContentSet:", ac_set_content as P), ("arrangedObjects", ac_arranged as P), ("arrangeObjects:", ac_arrange as P),
        ("rearrangeObjects", ac_rearrange as P), ("selectedObjects", ac_selected as P), ("setSelectedObjects:", ac_set_selected as P), ("selectionIndexes", ac_indexes as P), ("setSelectionIndexes:", ac_set_indexes as P),
        ("selectionIndex", ac_index as P), ("setSelectionIndex:", ac_set_index as P), ("addSelectionIndexes:", ac_select as P), ("removeSelectionIndexes:", ac_deselect as P), ("canSelectNext", ac_can_next as P),
        ("canSelectPrevious", ac_can_previous as P), ("selectNext:", ac_next as P), ("selectPrevious:", ac_previous as P), ("addObject:", ac_add_object as P), ("addObjects:", ac_add_objects as P),
        ("insertObject:atArrangedObjectIndex:", ac_insert as P), ("removeObject:", ac_remove_object as P), ("removeObjects:", ac_remove_objects as P), ("removeObjectAtArrangedObjectIndex:", ac_remove_at as P),
        ("removeObjectsAtArrangedObjectIndexes:", ac_remove_indexes as P), ("remove:", ac_remove as P), ("prepareContent", ac_prepare as P), ("filterPredicate", ac_filter as P), ("setFilterPredicate:", ac_set_filter as P),
        ("sortDescriptors", ac_sort as P), ("setSortDescriptors:", ac_set_sort as P),
    ]);
    methods(c, &[("insert:", oc_add as P), ("canInsert", yes as P)]);
    for (k, usual) in [("avoidsEmptySelection", 1), ("preservesSelection", 1), ("selectsInsertedObjects", 1), ("clearsFilterPredicateOnInsertion", 0), ("automaticallyRearrangesObjects", 0)] {
        props::property(c as *mut _, k, Kind::Int, None, usual);
    }
    let p = define::<Chosen>("_NSControllerObjectProxy", "NSObject");
    methods(p, &[("obuntuStandsFor", chosen_objects as P), ("valueForKey:", chosen_get as P), ("valueForKeyPath:", chosen_get as P), ("setValue:forKey:", chosen_set as P), ("setValue:forKeyPath:", chosen_set as P)]);

    let c = define::<Nothing>("NSUserDefaultsController", "NSController");
    class_methods(c, &[("sharedUserDefaultsController", uc_shared as P)]);
    methods(c, &[
        ("initWithDefaults:initialValues:", uc_init as P), ("initWithCoder:", uc_decode as P), ("defaults", uc_defaults as P), ("values", uc_values as P), ("save:", uc_save as P), ("revert:", uc_revert as P),
        ("revertToInitialValues:", uc_revert_all as P), ("hasUnappliedChanges", uc_has_changes as P),
    ]);
    props::property(c as *mut _, "initialValues", Kind::Copy, None, 0);
    props::property(c as *mut _, "appliesImmediately", Kind::Int, None, 1);
    let v = define::<Values>("_NSUserDefaultsValuesProxy", "NSObject");
    methods(v, &[("obuntuStandsFor", uv_objects as P), ("valueForKey:", uv_get as P), ("setValue:forKey:", uv_set as P)]);
}
pub fn symbols(syms: &mut HashMap<&'static str, usize>) {
    for m in ["NSMultipleValuesMarker", "NSNoSelectionMarker", "NSNotApplicableMarker"] {
        let place = Box::leak(Box::new(marker(m) as usize)) as *mut usize as usize;
        syms.insert(match m { "NSMultipleValuesMarker" => "_NSMultipleValuesMarker", "NSNoSelectionMarker" => "_NSNoSelectionMarker", _ => "_NSNotApplicableMarker" }, place);
    }
    syms.insert("_NSIsControllerMarker", is_controller_marker as *const () as usize);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dict(name: &str, n: usize) -> Id {
        let d = send(class("NSMutableDictionary"), "dictionary", &[]);
        send(d, "setObject:forKey:", &[key(name), key("name")]);
        send(d, "setObject:forKey:", &[number(n) as usize, key("n")]);
        objc_retain(d)
    }
    fn options(k: &str, v: &str) -> Id {
        send(class("NSDictionary"), "dictionaryWithObject:forKey:", &[key(v), key(k)])
    }
    fn names(o: Id) -> String {
        string(send(send(o, "valueForKeyPath:", &[key("arrangedObjects.name")]), "componentsJoinedByString:", &[key(" ")])).unwrap()
    }

    #[test]
    fn controls_follow_what_they_are_bound_to_and_change_it() {
        crate::init_appkit_classes();
        let new = |c: &str| send(send(class(c), "alloc", &[]), "init", &[]);
        let bound = |o: Id, n: &str, to: Id, path: &str, how: Id| send(o, "bind:toObject:withKeyPath:options:", &[key(n), to as usize, key(path), how as usize]);
        let get = |o: Id, p: &str| send(o, "valueForKeyPath:", &[key(p)]);
        let list_ = new("NSArrayController");
        let (a, z) = (dict("anna", 1), dict("zoe", 2));
        send(list_, "setContent:", &[array(vec![z, a]) as usize]);
        assert_eq!(names(list_), "zoe anna");
        let field = new("NSTextField");
        bound(field, "value", list_, "selection.name", options("NSNoSelectionPlaceholder", "nobody"));
        let said = || string(send(field, "stringValue", &[])).unwrap();
        assert_eq!(said(), "zoe");
        send(list_, "setSelectionIndex:", &[1]);
        assert_eq!(said(), "anna");
        // The object itself changes, not the choice.
        send(a, "setValue:forKey:", &[key("ann"), key("name")]);
        assert_eq!(said(), "ann");
        send(field, "setStringValue:", &[key("anne")]);
        changed(field);
        assert_eq!(string(get(a, "name")).unwrap(), "anne");
        let by_name = send(class("NSSortDescriptor"), "sortDescriptorWithKey:ascending:", &[key("name"), 1]);
        send(list_, "setSortDescriptors:", &[array(vec![by_name as Id]) as usize]);
        assert_eq!((names(list_).as_str(), said().as_str()), ("anne zoe", "anne"));
        send(list_, "setSelectedObjects:", &[array(vec![a, z]) as usize]);
        assert_eq!(get(list_, "selection.name"), marker(MARKERS[0]));
        send(list_, "addObject:", &[dict("bob", 3) as usize]);
        assert_eq!((names(list_).as_str(), said().as_str()), ("anne bob zoe", "bob"));
        let total = get(list_, "arrangedObjects.@sum.n");
        assert_eq!(send(total, "integerValue", &[]) as usize, 6);

        // A checkbox for a setting, and one that says the opposite.
        let settings = send(class("NSUserDefaultsController"), "sharedUserDefaultsController", &[]);
        let (yes_, no_) = (new("NSButton"), new("NSButton"));
        send(yes_, "setButtonType:", &[3]);
        bound(yes_, "value", settings, "values.obuntuTestBound", NIL);
        bound(no_, "enabled", settings, "values.obuntuTestBound", options("NSValueTransformerName", "NSNegateBoolean"));
        assert!(asks(no_, "isEnabled", &[]));
        let d = send(class("NSUserDefaults"), "standardUserDefaults", &[]);
        send(d, "setBool:forKey:", &[1, key("obuntuTestBound")]);
        assert_eq!((send(yes_, "state", &[]) as usize, asks(no_, "isEnabled", &[])), (1, false));
        send(yes_, "performClick:", &[0]);
        assert!(!asks(d, "boolForKey:", &[key("obuntuTestBound")]));
        assert!(asks(no_, "isEnabled", &[]));
        for o in [yes_, no_, field] {
            for n in ["value", "enabled"] {
                send(o, "unbind:", &[key(n)]);
            }
        }
    }
}
