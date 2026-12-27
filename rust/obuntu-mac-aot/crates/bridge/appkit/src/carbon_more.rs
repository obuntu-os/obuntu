//! Older calls that apps built on Carbon's names still make: file types of four letters, icons
//! by such a type, comparing text as a language does, and what accessibility calls things.

use obuntu_abi_foundation::icu;
use obuntu_abi_foundation::support::*;
use obuntu_bridge_cg::CGRect;
use std::ffi::{c_char, c_void, CStr};
use std::sync::OnceLock;

const NO_ERR: i32 = 0;
const PARAM_ERR: i32 = -50;

// ---------------------------------------------------------------- File types

/// Four letters in Mac OS Roman.
fn letters(code: u32) -> Vec<u8> {
    code.to_be_bytes().to_vec()
}
extern "C" fn file_type_for_code(code: u32) -> Id {
    const MAC_ROMAN: usize = 30;
    let mut b = vec![b'\''];
    b.extend(letters(code));
    b.push(b'\'');
    let s = send(class("NSString"), "alloc", &[]);
    objc_autorelease(send(s, "initWithBytes:length:encoding:", &[b.as_ptr() as usize, b.len(), MAC_ROMAN]))
}
extern "C" fn code_from_file_type(t: Id) -> u32 {
    const MAC_ROMAN: usize = 30;
    let data = send(t, "dataUsingEncoding:", &[MAC_ROMAN]);
    let n = send(data, "length", &[]) as usize;
    // SAFETY: the data's own bytes.
    let b = if n == 6 { unsafe { std::slice::from_raw_parts(send(data, "bytes", &[]) as *const u8, 6) } } else { return 0 };
    if b[0] == b'\'' && b[5] == b'\'' { u32::from_be_bytes([b[1], b[2], b[3], b[4]]) } else { 0 }
}
/// Files keep such a type in their Finder information.
extern "C" fn type_of_file(path: Id) -> Id {
    let info = string(path).and_then(|p| finder_info(&p));
    info.map_or(NIL, |i| file_type_for_code(u32::from_be_bytes([i[0], i[1], i[2], i[3]])))
}
fn finder_info(path: &str) -> Option<[u8; 32]> {
    let path = std::ffi::CString::new(path).ok()?;
    let mut info = [0u8; 32];
    let n = obuntu_abi_darwin::posix::darwin_getxattr(path.as_ptr(), c"com.apple.FinderInfo".as_ptr(), info.as_mut_ptr().cast(), info.len(), 0, 0);
    (n == 32).then_some(info)
}

// ---------------------------------------------------------------- Accessibility's words

/// What a role is called for a person, the part that says which kind first.
const ROLES: &[(&str, &str)] = &[
    ("AXCloseButton", "close button"), ("AXZoomButton", "zoom button"), ("AXMinimizeButton", "minimize button"), ("AXToolbarButton", "toolbar button"),
    ("AXFullScreenButton", "full screen button"), ("AXSecureTextField", "secure text field"), ("AXSearchField", "search text field"), ("AXTableRow", "table row"),
    ("AXOutlineRow", "outline row"), ("AXDialog", "dialog"), ("AXSystemDialog", "system dialog"), ("AXFloatingWindow", "floating window"), ("AXSystemFloatingWindow", "system floating window"),
    ("AXStandardWindow", "standard window"), ("AXIncrementArrow", "increment arrow button"), ("AXDecrementArrow", "decrement arrow button"), ("AXIncrementPage", "increment page button"),
    ("AXDecrementPage", "decrement page button"), ("AXSortButton", "sort button"), ("AXTimeline", "timeline"), ("AXRatingIndicator", "rating indicator"), ("AXContentList", "content list"),
    ("AXDefinitionList", "definition list"), ("AXDescriptionList", "description list"), ("AXToggle", "toggle button"), ("AXSwitch", "switch"), ("AXTabButton", "tab"),
    ("AXApplication", "application"), ("AXSystemWide", "system wide"), ("AXWindow", "window"), ("AXSheet", "sheet"), ("AXDrawer", "drawer"), ("AXGrowArea", "grow area"), ("AXImage", "image"),
    ("AXButton", "button"), ("AXRadioButton", "radio button"), ("AXCheckBox", "checkbox"), ("AXPopUpButton", "pop up button"), ("AXMenuButton", "menu button"), ("AXTabGroup", "tab group"),
    ("AXTable", "table"), ("AXColumn", "column"), ("AXRow", "row"), ("AXOutline", "outline"), ("AXBrowser", "browser"), ("AXScrollArea", "scroll area"), ("AXScrollBar", "scroll bar"),
    ("AXRadioGroup", "radio group"), ("AXList", "list"), ("AXGroup", "group"), ("AXValueIndicator", "value indicator"), ("AXComboBox", "combo box"), ("AXSlider", "slider"),
    ("AXIncrementor", "stepper"), ("AXBusyIndicator", "busy indicator"), ("AXProgressIndicator", "progress indicator"), ("AXRelevanceIndicator", "relevance indicator"), ("AXToolbar", "toolbar"),
    ("AXDisclosureTriangle", "disclosure triangle"), ("AXTextField", "text field"), ("AXTextArea", "text entry area"), ("AXStaticText", "text"), ("AXMenuBar", "menu bar"), ("AXMenuBarItem", "menu bar item"),
    ("AXMenu", "menu"), ("AXMenuItem", "menu item"), ("AXSplitGroup", "split group"), ("AXSplitter", "splitter"), ("AXColorWell", "color well"), ("AXGrid", "grid"), ("AXHelpTag", "help tag"),
    ("AXMatte", "matte"), ("AXRuler", "ruler"), ("AXRulerMarker", "ruler marker"), ("AXLink", "link"), ("AXLevelIndicator", "level indicator"), ("AXCell", "cell"), ("AXPopover", "popover"),
    ("AXPage", "page"), ("AXLayoutArea", "layout area"), ("AXLayoutItem", "layout item"), ("AXHandle", "handle"), ("AXDateTimeArea", "date/time area"), ("AXUnknown", "unknown"),
];
const ACTIONS: &[(&str, &str)] = &[
    ("AXPress", "press"), ("AXIncrement", "increment"), ("AXDecrement", "decrement"), ("AXConfirm", "confirm"), ("AXPick", "pick"), ("AXCancel", "cancel"),
    ("AXRaise", "raise"), ("AXShowMenu", "show menu"), ("AXDelete", "delete"), ("AXShowAlternateUI", "show alternate UI"), ("AXShowDefaultUI", "show default UI"),
];
fn called(list: &[(&str, &str)], name: Id) -> Id {
    let name = string(name);
    list.iter().find(|(n, _)| name.as_deref() == Some(n)).map_or(NIL, |(_, v)| text(v))
}
pub(crate) extern "C" fn role_description(role: Id, subrole: Id) -> Id {
    let narrow = called(ROLES, subrole);
    if narrow.is_null() { called(ROLES, role) } else { narrow }
}
extern "C" fn element_description(element: Id) -> Id {
    let ask = |m: &str, old: &str| {
        if responds(element, m) {
            send(element, m, &[])
        } else if responds(element, "accessibilityAttributeValue:") {
            send(element, "accessibilityAttributeValue:", &[text(old) as usize])
        } else {
            NIL
        }
    };
    role_description(ask("accessibilityRole", "AXRole"), ask("accessibilitySubrole", "AXSubrole"))
}
extern "C" fn action_description(action: Id) -> Id {
    called(ACTIONS, action)
}
/// The child itself, or its own children if it is to be passed over.
extern "C" fn unignored_for_child(child: Id) -> Id {
    if child.is_null() {
        return array(Vec::new());
    }
    let ignored = responds(child, "accessibilityIsIgnored") && asks(child, "accessibilityIsIgnored", &[]);
    if !ignored {
        return array(vec![child]);
    }
    let below = if responds(child, "accessibilityChildren") { send(child, "accessibilityChildren", &[]) } else { NIL };
    array(list(below).into_iter().flat_map(|c| list(unignored_for_child(c))).collect())
}

// ---------------------------------------------------------------- Icons

/// The desktop's names for what the system's icons of four letters show.
fn icon_names(code: &[u8]) -> Option<&'static [&'static str]> {
    Some(match code {
        b"docu" | b"edtf" => &["text-x-generic"],
        b"APPL" | b"dfil" => &["application-x-executable"],
        b"fldr" | b"ofld" => &["folder"],
        b"macs" => &["folder"],
        b"desk" => &["user-desktop"],
        b"docs" => &["folder-documents"],
        b"trsh" => &["user-trash"],
        b"trfl" => &["user-trash-full"],
        b"hdsk" | b"gnet" => &["drive-harddisk"],
        b"flpy" => &["media-floppy"],
        b"cddr" => &["media-optical"],
        b"srvr" => &["network-server"],
        b"ntwk" => &["network-workgroup"],
        b"root" => &["computer"],
        b"rmov" => &["drive-removable-media"],
        b"note" => &["dialog-information"],
        b"caut" => &["dialog-warning"],
        b"stop" => &["dialog-error"],
        b"help" => &["help-browser", "help-contents"],
        b"user" => &["avatar-default", "user-info"],
        b"grup" => &["system-users"],
        b"lock" => &["changes-prevent"],
        b"ulck" => &["changes-allow"],
        b"font" => &["font-x-generic"],
        b"clip" => &["edit-paste"],
        b"rcnt" => &["document-open-recent"],
        b"favr" => &["user-bookmarks"],
        _ => return None,
    })
}
extern "C" fn get_icon(_volume: i16, _creator: u32, code: u32, icon: *mut Id) -> i32 {
    const NO_SUCH_ICON: i32 = -2580;
    let letters = letters(code);
    let Some(icon) = (unsafe { icon.as_mut() }) else { return PARAM_ERR };
    let made = match icon_names(&letters) {
        Some(names) => crate::workspace::themed_icon(names),
        // The type of some file.
        None => send(send(class("NSWorkspace"), "sharedWorkspace", &[]), "iconForFileType:", &[file_type_for_code(code) as usize]),
    };
    *icon = objc_retain(made);
    if made.is_null() { NO_SUCH_ICON } else { NO_ERR }
}
extern "C" fn release_icon(icon: Id) -> i32 {
    obuntu_abi_objc::dispatch::objc_release(icon);
    NO_ERR
}
extern "C" fn retain_icon(icon: Id) -> i32 {
    objc_retain(icon);
    NO_ERR
}
extern "C" fn plot_icon(c: *mut c_void, r: *const CGRect, _align: i16, _transform: i16, _label: *const c_void, _flags: u32, icon: Id) -> i32 {
    // SAFETY: the caller's rectangle.
    let Some(r) = (unsafe { r.as_ref() }).filter(|_| !c.is_null() && !icon.is_null()) else { return PARAM_ERR };
    let image = send(icon, "CGImageForProposedRect:context:hints:", &[std::ptr::from_ref(r) as usize, 0, 0]);
    obuntu_bridge_cg::cg_context_draw_image(c, *r, image);
    NO_ERR
}

// ---------------------------------------------------------------- Comparing text

/// `UCCollateOptions`.
const WITHOUT_CASE: u32 = 1 << 3;
const WITHOUT_MARKS: u32 = 1 << 4;
const WITH_PUNCTUATION: u32 = 1 << 15;
const DIGITS_AS_NUMBER: u32 = 1 << 17;

struct Icu {
    open: unsafe extern "C" fn(*const c_char, *mut i32) -> *mut c_void,
    close: unsafe extern "C" fn(*mut c_void),
    set: unsafe extern "C" fn(*mut c_void, i32, i32, *mut i32),
    compare: unsafe extern "C" fn(*const c_void, *const u16, i32, *const u16, i32) -> i32,
    key: unsafe extern "C" fn(*const c_void, *const u16, i32, *mut u8, i32) -> i32,
}
fn icu() -> Option<&'static Icu> {
    static API: OnceLock<Option<Icu>> = OnceLock::new();
    API.get_or_init(|| {
        // SAFETY: ICU's own functions, with the arguments it documents.
        unsafe {
            Some(Icu {
                open: std::mem::transmute::<usize, unsafe extern "C" fn(*const c_char, *mut i32) -> *mut c_void>(icu::symbol("ucol_open")?),
                close: std::mem::transmute::<usize, unsafe extern "C" fn(*mut c_void)>(icu::symbol("ucol_close")?),
                set: std::mem::transmute::<usize, unsafe extern "C" fn(*mut c_void, i32, i32, *mut i32)>(icu::symbol("ucol_setAttribute")?),
                compare: std::mem::transmute::<usize, unsafe extern "C" fn(*const c_void, *const u16, i32, *const u16, i32) -> i32>(icu::symbol("ucol_strcoll")?),
                key: std::mem::transmute::<usize, unsafe extern "C" fn(*const c_void, *const u16, i32, *mut u8, i32) -> i32>(icu::symbol("ucol_getSortKey")?),
            })
        }
    })
    .as_ref()
}
/// A collator for a language, the person's own when none is named.
fn collator(language: *const c_char, options: u32) -> *mut c_void {
    let Some(icu) = icu() else { return NIL };
    let (alternate, case_level, strength, numeric) = (1, 3, 5, 7);
    let (on, shifted, non_ignorable) = (17, 20, 21);
    let marks = options & WITHOUT_MARKS == 0;
    let case = options & WITHOUT_CASE == 0;
    let mut e = 0;
    // SAFETY: a language's name or null, and one collator that is ours.
    unsafe {
        let c = (icu.open)(language, &mut e);
        if e > 0 || c.is_null() {
            return NIL;
        }
        let mut set = |what, to| (icu.set)(c, what, to, &mut e);
        set(strength, if !marks { 0 } else if case { 2 } else { 1 });
        if !marks && case {
            set(case_level, on);
        }
        if options & DIGITS_AS_NUMBER != 0 {
            set(numeric, on);
        }
        set(alternate, if options & WITH_PUNCTUATION != 0 { non_ignorable } else { shifted });
        c
    }
}
extern "C" fn create_collator(language: *const c_char, _variant: isize, options: u32, out: *mut *mut c_void) -> i32 {
    // SAFETY: a place of the caller's.
    let Some(out) = (unsafe { out.as_mut() }) else { return PARAM_ERR };
    *out = collator(language, options);
    if out.is_null() { PARAM_ERR } else { NO_ERR }
}
extern "C" fn dispose_collator(c: *mut *mut c_void) -> i32 {
    let (Some(c), Some(icu)) = (unsafe { c.as_mut() }, icu()) else { return PARAM_ERR };
    // SAFETY: made above, and gone from the caller's place after.
    if !c.is_null() {
        unsafe { (icu.close)(std::mem::replace(c, NIL)) };
    }
    NO_ERR
}
fn tell(order: i32, same: *mut u8, out: *mut i32) -> i32 {
    // SAFETY: places of the caller's, or null.
    unsafe {
        if let Some(s) = same.as_mut() {
            *s = (order == 0) as u8;
        }
        if let Some(o) = out.as_mut() {
            *o = order;
        }
    }
    NO_ERR
}
extern "C" fn compare(c: *const c_void, a: *const u16, an: usize, b: *const u16, bn: usize, same: *mut u8, order: *mut i32) -> i32 {
    let Some(icu) = icu().filter(|_| !c.is_null()) else { return PARAM_ERR };
    // SAFETY: the caller's texts, as long as it says.
    tell(unsafe { (icu.compare)(c, a, an as i32, b, bn as i32) }, same, order)
}
extern "C" fn compare_default(options: u32, a: *const u16, an: usize, b: *const u16, bn: usize, same: *mut u8, order: *mut i32) -> i32 {
    let mut c = collator(std::ptr::null(), options);
    let r = compare(c, a, an, b, bn, same, order);
    dispose_collator(&mut c);
    r
}
/// A key is ICU's, four bytes to a value so that values compare as the bytes do.
extern "C" fn sort_key(c: *const c_void, t: *const u16, n: usize, room: usize, used: *mut usize, key: *mut u32) -> i32 {
    const TOO_SMALL: i32 = -25001;
    let Some(icu) = icu().filter(|_| !c.is_null()) else { return PARAM_ERR };
    // SAFETY: the caller's text; ICU says how long the key is and then fills as much.
    let mut bytes = vec![0u8; unsafe { (icu.key)(c, t, n as i32, std::ptr::null_mut(), 0) }.max(0) as usize];
    unsafe { (icu.key)(c, t, n as i32, bytes.as_mut_ptr(), bytes.len() as i32) };
    let values: Vec<u32> = bytes.chunks(4).map(|b| b.iter().chain(&[0; 3]).take(4).fold(0, |v, &b| v << 8 | b as u32)).collect();
    if let Some(u) = unsafe { used.as_mut() } {
        *u = values.len();
    }
    if values.len() > room || key.is_null() {
        return TOO_SMALL;
    }
    unsafe { std::ptr::copy_nonoverlapping(values.as_ptr(), key, values.len()) };
    NO_ERR
}
extern "C" fn compare_keys(a: *const u32, an: usize, b: *const u32, bn: usize, same: *mut u8, order: *mut i32) -> i32 {
    // SAFETY: the caller's keys, as long as it says.
    let of = |p: *const u32, n: usize| if n == 0 || p.is_null() { &[][..] } else { unsafe { std::slice::from_raw_parts(p, n) } };
    tell(of(a, an).cmp(of(b, bn)) as i32, same, order)
}
/// A language as these calls take it: its name, kept for good and the same one each time.
extern "C" fn language_ref(name: *const c_char, out: *mut *const c_char) -> i32 {
    static KNOWN: std::sync::Mutex<Vec<&'static CStr>> = std::sync::Mutex::new(Vec::new());
    let (false, Some(out)) = (name.is_null(), unsafe { out.as_mut() }) else { return PARAM_ERR };
    // SAFETY: the caller's text.
    let name = unsafe { CStr::from_ptr(name) };
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    let kept = known.iter().find(|k| **k == name).copied().unwrap_or_else(|| {
        let kept: &'static CStr = Box::leak(name.to_owned().into_boxed_c_str());
        known.push(kept);
        kept
    });
    *out = kept.as_ptr();
    NO_ERR
}

// ---------------------------------------------------------------- Others

extern "C" fn fill_with_colours(rects: *const CGRect, colours: *const Id, n: isize) {
    for i in 0..n.max(0) as usize {
        // SAFETY: two lists of the caller's, as long as it says.
        let (r, c) = unsafe { (*rects.add(i), *colours.add(i)) };
        send(c, "set", &[]);
        crate::drawing::rect_fill(r);
    }
}
extern "C" fn application_load() -> bool {
    !send(class("NSApplication"), "sharedApplication", &[]).is_null()
}
extern "C" fn applications_for(id: Id, error: *mut Id) -> Id {
    const NOT_FOUND: isize = -10814;
    let all = send(send(class("NSWorkspace"), "sharedWorkspace", &[]), "URLsForApplicationsWithBundleIdentifier:", &[id as usize]);
    if !list(all).is_empty() {
        return objc_retain(all);
    }
    if let Some(e) = unsafe { error.as_mut() } {
        *e = obuntu_abi_foundation::extras::nserror_new("NSOSStatusErrorDomain", NOT_FOUND, "No such app is installed.");
    }
    NIL
}
/// Input methods here type on the layout that is chosen, never on one of their own.
extern "C" fn no_layout_override() -> Id {
    NIL
}

pub fn symbols(syms: &mut std::collections::HashMap<&'static str, usize>) {
    let all: [(&'static str, P); 24] = [
        ("_NSFileTypeForHFSTypeCode", file_type_for_code as P),
        ("_NSHFSTypeCodeFromFileType", code_from_file_type as P),
        ("_NSHFSTypeOfFile", type_of_file as P),
        ("_NSAccessibilityRoleDescription", role_description as P),
        ("_NSAccessibilityRoleDescriptionForUIElement", element_description as P),
        ("_NSAccessibilityActionDescription", action_description as P),
        ("_NSAccessibilityUnignoredChildrenForOnlyChild", unignored_for_child as P),
        ("_GetIconRef", get_icon as P),
        ("_AcquireIconRef", retain_icon as P),
        ("_ReleaseIconRef", release_icon as P),
        ("_PlotIconRefInContext", plot_icon as P),
        ("_UCCreateCollator", create_collator as P),
        ("_UCDisposeCollator", dispose_collator as P),
        ("_UCCompareText", compare as P),
        ("_UCCompareTextDefault", compare_default as P),
        ("_UCGetCollationKey", sort_key as P),
        ("_UCCompareCollationKeys", compare_keys as P),
        ("_LocaleRefFromLocaleString", language_ref as P),
        ("_NSRectFillListWithColors", fill_with_colours as P),
        ("_NSApplicationLoad", application_load as P),
        ("_LSCopyApplicationURLsForBundleIdentifier", applications_for as P),
        ("_TISCopyInputMethodKeyboardLayoutOverride", no_layout_override as P),
        ("_TISCopyInputSourceForLanguage", crate::keyboard_layout::source_for_language as P),
        ("_IsValidIconRef", is_icon as P),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
}
extern "C" fn is_icon(icon: Id) -> bool {
    is_a(icon, "NSImage")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_type_is_four_letters_in_quotes() {
        crate::init_appkit_classes();
        let t = file_type_for_code(u32::from_be_bytes(*b"APPL"));
        assert_eq!(string(t).as_deref(), Some("'APPL'"));
        assert_eq!(code_from_file_type(t), u32::from_be_bytes(*b"APPL"));
        assert_eq!(code_from_file_type(text("txt")), 0);
    }

    #[test]
    fn roles_have_words() {
        crate::init_appkit_classes();
        assert_eq!(string(role_description(text("AXTextField"), text("AXSecureTextField"))).as_deref(), Some("secure text field"));
        assert_eq!(string(role_description(text("AXButton"), NIL)).as_deref(), Some("button"));
        assert_eq!(string(action_description(text("AXPress"))).as_deref(), Some("press"));
    }

    #[test]
    fn text_compares_as_a_language_does() {
        let wide = |s: &str| s.encode_utf16().collect::<Vec<_>>();
        let order = |options, a: &str, b: &str| {
            let mut c = NIL;
            assert_eq!(create_collator(c"en_GB".as_ptr(), 0, options, &mut c), NO_ERR);
            let (a, b, mut o) = (wide(a), wide(b), 9);
            compare(c, a.as_ptr(), a.len(), b.as_ptr(), b.len(), std::ptr::null_mut(), &mut o);
            // Keys say the same.
            let key = |t: &[u16]| {
                let (mut k, mut n) = ([0u32; 64], 0);
                assert_eq!(sort_key(c, t.as_ptr(), t.len(), 64, &mut n, k.as_mut_ptr()), NO_ERR);
                k[..n].to_vec()
            };
            let (ka, kb, mut ko, mut same) = (key(&a), key(&b), 9, 9);
            compare_keys(ka.as_ptr(), ka.len(), kb.as_ptr(), kb.len(), &mut same, &mut ko);
            assert_eq!((ko, same), (o, (o == 0) as u8));
            dispose_collator(&mut c);
            o
        };
        assert_eq!(order(WITHOUT_CASE, "Straße", "straße"), 0);
        assert_eq!(order(0, "a", "A"), -1);
        assert_eq!(order(WITHOUT_CASE | WITHOUT_MARKS, "Résumé", "resume"), 0);
        assert_eq!(order(DIGITS_AS_NUMBER | WITH_PUNCTUATION, "file 10", "file 9"), 1);
        assert_eq!(order(WITH_PUNCTUATION, "file 10", "file 9"), -1);
    }
}
