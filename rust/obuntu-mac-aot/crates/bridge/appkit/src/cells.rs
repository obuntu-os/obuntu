//! What interface files keep in cells: the title, font, colours, style and state of a
//! control. A view gets it all before its class's `initWithCoder:` goes on, so what an app
//! changes there stays.

use crate::nib::NibArchive;
use crate::state::store;
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::runtime::{class_getMethodImplementation, object_getClass};
use obuntu_abi_objc::selector::intern_sel;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;

type Known = HashMap<usize, Id>;
#[derive(Clone, Copy)]
struct Pending {
    archive: *const NibArchive<'static>,
    index: usize,
    known: *const Known,
    folder: *const Option<&'static Path>,
}
thread_local!(static PENDING: RefCell<Vec<Pending>> = const { RefCell::new(Vec::new()) });

/// Makes a view of a file with `make`, whose `initWithCoder:` may call [`decode`].
pub(crate) fn decoding<R>(archive: &NibArchive<'_>, index: usize, known: &Known, folder: Option<&Path>, make: impl FnOnce() -> R) -> R {
    let folder = &folder;
    // They outlive the call, and are gone from the list when it is over.
    let p = Pending { archive: archive as *const NibArchive<'_> as *const NibArchive<'static>, index, known, folder: folder as *const Option<&Path> as *const Option<&'static Path> };
    PENDING.with_borrow_mut(|v| v.push(p));
    let n = PENDING.with_borrow(Vec::len);
    let r = make();
    PENDING.with_borrow_mut(|v| v.truncate(n - 1));
    r
}
/// `-[NSView initWithCoder:]`: the view being made takes what the file has for it.
pub(crate) fn decode(this: Id) {
    let Some(p) = PENDING.with_borrow_mut(|v| v.last_mut().filter(|p| !p.archive.is_null()).map(|p| {
        let all = *p;
        p.archive = std::ptr::null();
        all
    })) else {
        return;
    };
    let (archive, known, folder) = unsafe { (&*p.archive, &*p.known, *p.folder) };
    configure(this, &Reader { archive, known, folder }, p.index);
}

struct Reader<'a> {
    archive: &'a NibArchive<'a>,
    known: &'a Known,
    folder: Option<&'a Path>,
}
impl Reader<'_> {
    fn whole(&self, i: usize, key: &str) -> Option<i64> {
        self.archive.resolve_int_field(i, key)
    }
    fn flag(&self, i: usize, key: &str) -> Option<bool> {
        self.archive.resolve_bool_field(i, key)
    }
    fn real(&self, i: usize, key: &str) -> Option<f64> {
        self.archive.resolve_real_field(i, key)
    }
    fn object(&self, i: usize, key: &str) -> Option<usize> {
        self.archive.resolve_obj_field(i, key)
    }
    fn class(&self, i: usize) -> &str {
        self.archive.objects[i].class_name
    }
    /// Text, also of an attributed string.
    fn words(&self, i: usize, key: &str) -> Option<String> {
        self.archive.resolve_string_field(i, key).or_else(|| self.object(i, key).and_then(|o| self.archive.resolve_string_field(o, "NSString")))
    }
    fn font(&self, i: usize, key: &str) -> Id {
        let Some(o) = self.object(i, key).filter(|&o| self.class(o) == "NSFont") else { return NIL };
        let (name, size) = (self.archive.resolve_string_field(o, "NSName").unwrap_or_default(), self.real(o, "NSSize").unwrap_or(13.0));
        font(&name, size)
    }
    fn color(&self, i: usize, key: &str) -> Id {
        self.object(i, key).map_or(NIL, |o| self.color_of(o))
    }
    fn color_of(&self, o: usize) -> Id {
        const RGB: [i64; 2] = [1, 2];
        const WHITE: [i64; 2] = [3, 4];
        const CATALOG: i64 = 6;
        let space = self.whole(o, "NSColorSpace").unwrap_or(0);
        if space == CATALOG {
            let name = self.archive.resolve_string_field(o, "NSColorName").unwrap_or_default();
            let c = class("NSColor");
            let named = if self.archive.resolve_string_field(o, "NSCatalogName").as_deref() == Some("System") {
                let sel = intern_sel(&name);
                let known = !name.is_empty() && !class_getMethodImplementation(object_getClass(c), sel).is_null() && asks(c, "respondsToSelector:", &[sel as usize]);
                if known { send(c, &name, &[]) } else { NIL }
            } else {
                send(c, "colorNamed:", &[text(&name) as usize])
            };
            return if named.is_null() { self.color(o, "NSColor") } else { named };
        }
        let numbers = |key: &str| -> Vec<f32> { self.archive.resolve_string_field(o, key).unwrap_or_default().trim_end_matches('\0').split_whitespace().filter_map(|n| n.parse().ok()).collect() };
        let key = if RGB.contains(&space) { "NSRGB" } else if WHITE.contains(&space) { "NSWhite" } else { "NSComponents" };
        let (r, g, b, a) = match numbers(key)[..] {
            [w] => (w, w, w, 1.0),
            [w, a] => (w, w, w, a),
            [r, g, b] => (r, g, b, 1.0),
            [r, g, b, a, ..] => (r, g, b, a),
            [] => return NIL,
        };
        objc_autorelease(crate::color::make_color(r, g, b, a))
    }
    fn image(&self, i: usize, key: &str) -> Id {
        self.object(i, key).map_or(NIL, |o| self.picture(o))
    }
    fn picture(&self, o: usize) -> Id {
        let (name, system) = match self.class(o) {
            "NSCustomResource" => (self.archive.resolve_string_field(o, "NSResourceName"), self.archive.resolve_string_field(o, "NSCatalogName").as_deref() == Some("system")),
            "NSButtonImageSource" => (self.archive.resolve_string_field(o, "NSImageName"), false),
            _ => (None, false),
        };
        let Some(name) = name.filter(|n| !n.is_empty()) else { return NIL };
        // A checkbox draws its own mark.
        if matches!(name.as_str(), "NSSwitch" | "NSRadioButton") {
            return NIL;
        }
        if system {
            return send(class("NSImage"), "imageWithSystemSymbolName:accessibilityDescription:", &[text(&name) as usize, 0]);
        }
        let found = send(class("NSImage"), "imageNamed:", &[text(&name) as usize]);
        if !found.is_null() {
            return found;
        }
        // The file may be a framework's, with its pictures beside it.
        let Some(resources) = self.folder.and_then(|f| f.ancestors().find(|a| a.file_name().is_some_and(|n| n == "Resources"))) else { return NIL };
        let bundle = send(class("NSBundle"), "bundleWithPath:", &[text(&resources.parent().unwrap_or(resources).to_string_lossy()) as usize]);
        if bundle.is_null() { NIL } else { send(bundle, "imageForResource:", &[text(&name) as usize]) }
    }
}
/// A picture an object of a file has under a key.
pub(crate) fn image_in(archive: &NibArchive<'_>, known: &Known, i: usize, key: &str) -> Id {
    Reader { archive, known, folder: None }.image(i, key)
}
/// A font of a file, by its place.
pub(crate) fn font_in(archive: &NibArchive<'_>, i: usize) -> Id {
    font(&archive.resolve_string_field(i, "NSName").unwrap_or_default(), archive.resolve_real_field(i, "NSSize").unwrap_or(13.0))
}
/// A picture of a file, by its own place.
pub(crate) fn picture_in(archive: &NibArchive<'_>, known: &Known, folder: Option<&Path>, i: usize) -> Id {
    Reader { archive, known, folder }.picture(i)
}
/// A colour of a file, by its place.
pub(crate) fn color_in(archive: &NibArchive<'_>, known: &Known, o: usize) -> Id {
    Reader { archive, known, folder: None }.color_of(o)
}
fn font(name: &str, size: f64) -> Id {
    let f = class("NSFont");
    let weight = match name {
        ".AppleSystemUIFontUltraLight" => -0.8,
        ".AppleSystemUIFontThin" => -0.6,
        ".AppleSystemUIFontLight" => -0.4,
        ".AppleSystemUIFontMedium" => 0.23,
        ".AppleSystemUIFontDemi" => 0.3,
        ".AppleSystemUIFontBold" | ".AppleSystemUIFontEmphasized" => 0.4,
        ".AppleSystemUIFontHeavy" => 0.56,
        ".AppleSystemUIFontBlack" => 0.62,
        n if n.is_empty() || n.starts_with(".AppleSystemUI") || n.starts_with(".SF") || n.starts_with(".Apple") => 0.0,
        _ => {
            let sel = intern_sel("fontWithName:size:");
            let imp = class_getMethodImplementation(object_getClass(f), sel) as usize;
            let made = obuntu_abi_darwin::guest_call::call_c_fp(imp, &[f as u64, sel as u64, text(name) as u64], &[size]) as Id;
            if !made.is_null() {
                return made;
            }
            0.0
        }
    };
    let sel = intern_sel("systemFontOfSize:weight:");
    let imp = class_getMethodImplementation(object_getClass(f), sel) as usize;
    obuntu_abi_darwin::guest_call::call_c_fp(imp, &[f as u64, sel as u64], &[size, weight]) as Id
}
fn set(o: Id, key: &'static str, v: i64) {
    props::store(o, key, Kind::Int, v as u64);
}
fn keep(o: Id, key: &'static str, v: Id) {
    if !v.is_null() {
        props::store(o, key, Kind::Strong, v as u64);
    }
}

fn configure(this: Id, r: &Reader<'_>, i: usize) {
    const HIDDEN: i64 = 1 << 31;
    const MASK: i64 = 0x3f;
    let flags = r.whole(i, "NSvFlags").unwrap_or(0);
    let hidden = flags & HIDDEN != 0;
    if let Some(v) = store().lock().unwrap().views.get_mut(&(this as usize)) {
        v.hidden = hidden;
        v.autoresizing_mask = (flags & MASK) as usize;
        v.enabled = r.flag(i, "NSEnabled").unwrap_or(true);
    }
    if let Some(name) = r.archive.resolve_string_field(i, "NSReuseIdentifierKey") {
        send(this, "setIdentifier:", &[text(&name) as usize]);
    }
    if let Some(tag) = r.whole(i, "NSTag") {
        set(this, "tag", tag);
    }
    if is_a(this, "NSControl") {
        let size = if r.flag(i, "NSControlSizeExtraLarge") == Some(true) { 4 } else { r.whole(i, "NSControlSize2").or(r.whole(i, "NSControlSize")).unwrap_or(0) };
        for (key, v) in [
            ("controlSize", size),
            ("alignment", r.whole(i, "NSControlTextAlignment").unwrap_or(4)),
            ("lineBreakMode", r.whole(i, "NSControlLineBreakMode").unwrap_or(0)),
            ("usesSingleLineMode", r.flag(i, "NSControlUsesSingleLineMode").unwrap_or(false) as i64),
            ("refusesFirstResponder", r.flag(i, "NSControlRefusesFirstResponder").unwrap_or(false) as i64),
            ("continuous", r.flag(i, "NSControlContinuous").unwrap_or(false) as i64),
        ] {
            set(this, key, v);
        }
    }
    if let Some(cell) = r.object(i, "NSCell") {
        from_cell(this, r, i, cell);
    }
    if is_a(this, "NSProgressIndicator") {
        let f = r.whole(i, "NSpiFlags").unwrap_or(0);
        for (key, v) in [("indeterminate", f >> 1 & 1), ("controlSize", f >> 8 & 1), ("style", f >> 12 & 1), ("displayedWhenStopped", (f >> 13 & 1) ^ 1)] {
            set(this, key, v);
        }
        for (key, name, usual) in [("minValue", "NSMinValue", 0.0), ("maxValue", "NSMaxValue", 100.0), ("doubleValue", "NSProgressIndicatorDoubleValue", 0.0)] {
            props::store(this, key, Kind::Real, r.real(i, name).unwrap_or(usual).to_bits());
        }
    }
    if is_a(this, "NSBox") {
        for (key, name, usual) in [("boxType", "NSBoxType", 0), ("borderType", "NSBorderType", 3), ("titlePosition", "NSTitlePosition", 2)] {
            set(this, key, r.whole(i, name).unwrap_or(usual));
        }
        set(this, "transparent", r.flag(i, "NSFullyTransparent").or(r.flag(i, "NSTransparent")).unwrap_or(false) as i64);
        for (key, name, usual) in [("borderWidth", "NSBorderWidth2", 1.0), ("cornerRadius", "NSCornerRadius2", 0.0)] {
            props::store(this, key, Kind::Real, r.real(i, name).unwrap_or(usual).to_bits());
        }
        keep(this, "borderColor", r.color(i, "NSBorderColor2"));
        let fill = r.color(i, "NSFillColor2");
        if !fill.is_null() {
            send(this, "setFillColor:", &[fill as usize]);
        }
        if let Some(t) = r.object(i, "NSTitleCell").and_then(|c| r.words(c, "NSContents")) {
            send(this, "setTitle:", &[text(&t) as usize]);
        }
    }
}

fn from_cell(this: Id, r: &Reader<'_>, i: usize, cell: usize) {
    if let Some(&f) = r.object(cell, "NSFormatter").and_then(|f| r.known.get(&f)) {
        send(this, "setFormatter:", &[f as usize]);
    }
    let (one, two) = (r.whole(cell, "NSCellFlags").unwrap_or(0), r.whole(cell, "NSCellFlags2").unwrap_or(0));
    let bit = |n: u32| one >> n & 1;
    let f = r.font(cell, "NSSupport");
    if !f.is_null() {
        send(this, "setFont:", &[f as usize]);
    }
    if is_a(this, "NSButton") {
        let buttons = r.whole(cell, "NSButtonFlags").unwrap_or(0);
        let more = r.whole(cell, "NSButtonFlags2").unwrap_or(0);
        let has = |n: u32| buttons >> n & 1 != 0;
        if let Some(kind) = r.whole(cell, "NSAuxButtonType") {
            send(this, "setButtonType:", &[kind as usize]);
        }
        send(this, "setBezelStyle:", &[r.whole(cell, "NSBezelStyle").unwrap_or(1) as usize]);
        set(this, "bordered", has(23) as i64);
        set(this, "transparent", has(15) as i64);
        // Bits 19 to 22: there is a title too, the picture is before or below it, they are
        // side by side, one over the other.
        let position = match (has(22), has(19), has(21), has(20)) {
            (true, false, ..) => 1,
            (true, true, ..) => 6,
            (false, false, ..) => 0,
            (_, _, true, true) => 2,
            (_, _, true, false) => 3,
            (_, _, false, true) => 4,
            _ => 5,
        };
        set(this, "imagePosition", position);
        set(this, "keyEquivalentModifierMask", (more >> 8 & 0xff_ffff) & 0xff_0000);
        set(this, "allowsMixedState", two >> 24 & 1);
        for (key, name) in [("keyEquivalent", "NSKeyEquivalent"), ("alternateTitle", "NSAlternateContents")] {
            if let Some(t) = r.words(cell, name).filter(|t| !t.is_empty()) {
                props::store(this, key, Kind::Copy, text(&t) as u64);
            }
        }
        for (key, name) in [("image", "NSNormalImage"), ("alternateImage", "NSAlternateImage")] {
            keep(this, key, r.image(cell, name));
        }
        keep(this, "contentTintColor", r.color(cell, "NSContentTintColor"));
        keep(this, "bezelColor", r.color(cell, "NSBezelTintColor"));
        if is_a(this, "NSPopUpButton") {
            return pop_up(this, r, cell);
        }
        send(this, "setTitle:", &[text(&r.words(cell, "NSContents").unwrap_or_default()) as usize]);
        if let Some(v) = store().lock().unwrap().views.get_mut(&(this as usize)) {
            v.control_state = bit(31) as isize;
        }
        return;
    }
    if is_a(this, "NSTextField") {
        for (key, v) in [("editable", bit(28)), ("selectable", bit(21) | bit(28)), ("bezeled", bit(22)), ("bordered", bit(23))] {
            set(this, key, v);
        }
        set(this, "bezelStyle", r.whole(cell, "NSTextBezelStyle").unwrap_or(0));
        send(this, "setStringValue:", &[text(&r.words(cell, "NSContents").unwrap_or_default()) as usize]);
        if let Some(t) = r.words(cell, "NSPlaceholderString") {
            props::store(this, "placeholderString", Kind::Copy, text(&t) as u64);
        }
        let (ink, back) = (r.color(cell, "NSTextColor"), r.color(cell, "NSBackgroundColor"));
        if !ink.is_null() {
            send(this, "setTextColor:", &[ink as usize]);
        }
        let draws = r.flag(cell, "NSDrawsBackground").unwrap_or(false);
        if !back.is_null() && draws {
            send(this, "setBackgroundColor:", &[back as usize]);
        }
        send(this, "setDrawsBackground:", &[draws as usize]);
        if let Some(w) = r.real(i, "NSPreferredMaxLayoutWidth") {
            props::store(this, "preferredMaxLayoutWidth", Kind::Real, w.to_bits());
        }
        return;
    }
    if is_a(this, "NSImageView") {
        let image = r.image(cell, "NSContents");
        if !image.is_null() {
            send(this, "setImage:", &[image as usize]);
        }
        send(this, "setImageScaling:", &[r.whole(cell, "NSScale").unwrap_or(0) as usize]);
        send(this, "setImageAlignment:", &[r.whole(cell, "NSAlign").unwrap_or(0) as usize]);
        return keep(this, "contentTintColor", r.color(cell, "NSContentTintColor"));
    }
    if is_a(this, "NSSegmentedControl") {
        return segments(this, r, cell);
    }
    if is_a(this, "NSSlider") {
        for (key, name, usual) in [("minValue", "NSMinValue", 0.0), ("maxValue", "NSMaxValue", 1.0), ("doubleValue", "NSValue", 0.0)] {
            props::store(this, key, Kind::Real, r.real(cell, name).unwrap_or(usual).to_bits());
        }
        set(this, "numberOfTickMarks", r.whole(cell, "NSNumberOfTickMarks").unwrap_or(0));
        set(this, "allowsTickMarkValuesOnly", r.flag(cell, "NSAllowsTickMarkValuesOnly").unwrap_or(false) as i64);
        return set(this, "vertical", r.flag(cell, "NSVertical").unwrap_or(false) as i64);
    }
    if is_a(this, "NSStepper") {
        for (key, name, usual) in [("minValue", "NSMinValue", 0.0), ("maxValue", "NSMaxValue", 59.0), ("doubleValue", "NSContents", 0.0), ("increment", "NSIncrement", 1.0)] {
            props::store(this, key, Kind::Real, r.real(cell, name).unwrap_or(usual).to_bits());
        }
    }
}
/// The menu is filled in later, when all of the file's items are known.
fn pop_up(this: Id, r: &Reader<'_>, cell: usize) {
    set(this, "pullsDown", r.flag(cell, "NSPullDown").unwrap_or(false) as i64);
    set(this, "altersStateOfSelectedItem", r.flag(cell, "NSAltersState").unwrap_or(false) as i64);
    set(this, "arrowPosition", r.whole(cell, "NSArrowPosition").unwrap_or(0));
    if let Some(&m) = r.object(cell, "NSMenu").and_then(|m| r.known.get(&m)) {
        props::store(this, "menu", Kind::Strong, m as u64);
    }
    let chosen = r.object(cell, "NSMenuItem").and_then(|m| r.known.get(&m)).copied().unwrap_or(NIL);
    props::store(this, "selectedItem", Kind::Strong, chosen as u64);
}
fn segments(this: Id, r: &Reader<'_>, cell: usize) {
    let all = r.object(cell, "NSSegmentImages").map(|a| r.archive.resolve_array_objs(a)).unwrap_or_default();
    send(this, "setSegmentCount:", &[all.len()]);
    send(this, "setTrackingMode:", &[r.whole(cell, "NSTrackingMode").unwrap_or(0) as usize]);
    send(this, "setSegmentStyle:", &[r.whole(cell, "NSSegmentStyle").unwrap_or(0) as usize]);
    for (n, &s) in all.iter().enumerate() {
        send(this, "setLabel:forSegment:", &[text(&r.words(s, "NSSegmentItemLabel").unwrap_or_default()) as usize, n]);
        let image = r.image(s, "NSSegmentItemImage");
        if !image.is_null() {
            send(this, "setImage:forSegment:", &[image as usize, n]);
        }
        crate::choices::set_width(this, r.real(s, "NSSegmentItemWidth").unwrap_or(0.0), n as isize);
        send(this, "setTag:forSegment:", &[r.whole(s, "NSSegmentItemTag").unwrap_or(0) as usize, n]);
        if r.flag(s, "NSSegmentItemDisabled") == Some(true) {
            send(this, "setEnabled:forSegment:", &[0, n]);
        }
        if r.flag(s, "NSSegmentItemSelected") == Some(true) {
            send(this, "setSelected:forSegment:", &[1, n]);
        }
    }
}
/// The parts of a file's views that are views themselves, once they are all there.
pub(crate) fn join(archive: &NibArchive<'_>, known: &Known) {
    for (&i, &v) in known.iter().filter(|(_, v)| is_a(**v, "NSBox")) {
        if let Some(&c) = archive.resolve_obj_field(i, "NSContentView").and_then(|c| known.get(&c)) {
            props::store(v, "contentView", Kind::Strong, c as u64);
        }
    }
}
