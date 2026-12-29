//! AppKit `NSStoryboard`, `.storyboardc` bundle loading, general-purpose scene `NIBArchive`
//! instantiation (`NSWindowTemplate`, `NSWindowController`, `NSViewController`, views, outlets,
//! runtime attributes, `NSCoder` / `creator` blocks), and supporting controller/toolbar classes.

use crate::extra_classes::{add_class_method, add_method, reg_class};
use crate::nib::{read, resolve_nib_file_path, NibArchive};
use crate::nib_load::{load, Loaded, Request};
use crate::state::extract_string;
use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_objc::runtime::{objc_getClass, objc_msgSend, pin_objc_immortal, class_createInstance};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::CGRect;
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

// --- Geometry & Class Helpers ---

pub(crate) fn parse_ns_rect(s: &str) -> Option<CGRect> {
    let cleaned = s.replace(['{', '}'], " ");
    let nums: Vec<f64> = cleaned
        .split(',')
        .filter_map(|part| part.trim().parse::<f64>().ok())
        .collect();
    if nums.len() >= 4 {
        Some(CGRect::new(nums[0], nums[1], nums[2], nums[3]))
    } else if nums.len() == 2 {
        Some(CGRect::new(0.0, 0.0, nums[0], nums[1]))
    } else {
        None
    }
}

#[repr(C)]
struct CreatorBlock {
    _isa: *const c_void,
    _flags: i32,
    _reserved: i32,
    invoke: *const c_void,
}

pub(crate) fn invoke_creator_block(creator_block: *mut c_void, coder: *mut c_void) -> *mut c_void {
    if (creator_block as usize) < 0x1000 {
        return std::ptr::null_mut();
    }
    let invoke = unsafe { (*(creator_block as *const CreatorBlock)).invoke };
    if (invoke as usize) < 0x1000 {
        return std::ptr::null_mut();
    }
    let f: extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void = unsafe { std::mem::transmute(invoke) };
    f(creator_block, coder)
}

/// Makes what is in a scene of a storyboard, or in a file of its own.
pub fn instantiate_scene_nib_archive(archive: &NibArchive<'_>, owner: *mut c_void, storyboard: *mut c_void, folder: Option<&Path>, creator: *mut c_void) -> Loaded {
    load(archive, Request { owner, storyboard, folder, creator })
}

/// Load and instantiate a scene `.nib` file from disk.
pub fn load_scene_nib_from_path(
    path: &Path,
    owner: *mut c_void,
    storyboard: *mut c_void,
    nib_dir: Option<&Path>,
    creator_block: *mut c_void,
) -> Option<Loaded> {
    let file = resolve_nib_file_path(path)?;
    let bytes = std::fs::read(&file).ok()?;
    let archive = read(&bytes, Some(&file))?;
    Some(instantiate_scene_nib_archive(
        &archive,
        owner,
        storyboard,
        nib_dir.or_else(|| file.parent()),
        creator_block,
    ))
}

// --- NSStoryboard ---

#[derive(Clone)]
struct StoryboardState {
    dir: PathBuf,
    initial_identifier: Option<String>,
    id_to_nib: HashMap<String, String>,
}

static STORYBOARDS: OnceLock<Mutex<HashMap<usize, StoryboardState>>> = OnceLock::new();
fn storyboards() -> &'static Mutex<HashMap<usize, StoryboardState>> {
    STORYBOARDS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn find_storyboardc_dir(bundle: *mut c_void, name: &str) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    let clean = name
        .strip_suffix(".storyboardc")
        .or_else(|| name.strip_suffix(".storyboard"))
        .unwrap_or(name);

    let effective_bundle = if !bundle.is_null() {
        bundle
    } else {
        init_foundation_classes();
        let bcls = objc_getClass(b"NSBundle\0".as_ptr() as *const c_char);
        if bcls.is_null() {
            return None;
        }
        objc_msgSend(bcls as *mut c_void, intern_sel("mainBundle"), 0, 0, 0, 0)
    };
    if effective_bundle.is_null() {
        return None;
    }

    // 1. Try [bundle pathForResource:clean ofType:@"storyboardc"]
    let ns_name = nsstring_from_str(clean);
    let ns_ext = nsstring_from_str("storyboardc");
    let found = objc_msgSend(
        effective_bundle,
        intern_sel("pathForResource:ofType:"),
        ns_name as usize,
        ns_ext as usize,
        0,
        0,
    );
    if !found.is_null() {
        let p = PathBuf::from(extract_string(found));
        if p.is_dir() {
            return Some(p);
        }
    }

    // 2. Search <resourcePath> / <bundlePath>/Contents/Resources in the languages' folders, then root
    let mut res_dirs: Vec<PathBuf> = Vec::new();
    let rp_obj = objc_msgSend(effective_bundle, intern_sel("resourcePath"), 0, 0, 0, 0);
    if !rp_obj.is_null() {
        let rp = extract_string(rp_obj);
        if !rp.is_empty() {
            res_dirs.push(PathBuf::from(rp));
        }
    }
    let bp_obj = objc_msgSend(effective_bundle, intern_sel("bundlePath"), 0, 0, 0, 0);
    if !bp_obj.is_null() {
        let bp = extract_string(bp_obj);
        if !bp.is_empty() {
            let p = PathBuf::from(&bp).join("Contents").join("Resources");
            if !res_dirs.contains(&p) {
                res_dirs.push(p);
            }
        }
    }
    let dir_name = format!("{clean}.storyboardc");
    for res_dir in res_dirs {
        for sub in obuntu_abi_foundation::system::folders_for_languages(&res_dir.to_string_lossy(), None).into_iter().chain([String::new()]) {
            let cand = res_dir.join(sub).join(&dir_name);
            if cand.is_dir() {
                return Some(cand);
            }
        }
    }
    None
}

fn parse_storyboard_info_plist(dir: &Path) -> (Option<String>, HashMap<String, String>) {
    let info_path = dir.join("Info.plist");
    if !info_path.is_file() {
        return (None, HashMap::new());
    }
    init_foundation_classes();
    let dict_cls = objc_getClass(b"NSDictionary\0".as_ptr() as *const c_char);
    if dict_cls.is_null() {
        return (None, HashMap::new());
    }
    let ns_path = nsstring_from_str(&info_path.to_string_lossy());
    let dict = objc_msgSend(
        dict_cls as *mut c_void,
        intern_sel("dictionaryWithContentsOfFile:"),
        ns_path as usize,
        0,
        0,
        0,
    );
    if dict.is_null() {
        return (None, HashMap::new());
    }
    let obj_for_key = intern_sel("objectForKey:");
    let init_key = nsstring_from_str("NSStoryboardDesignatedEntryPointIdentifier");
    let init_val = objc_msgSend(dict, obj_for_key, init_key as usize, 0, 0, 0);
    let initial_id = if !init_val.is_null() {
        let s = extract_string(init_val);
        if s.is_empty() { None } else { Some(s) }
    } else {
        None
    };

    let mut id_to_nib = HashMap::new();
    let map_key = nsstring_from_str("NSViewControllerIdentifiersToNibNames");
    let map_dict = objc_msgSend(dict, obj_for_key, map_key as usize, 0, 0, 0);
    if !map_dict.is_null() {
        let all_keys = objc_msgSend(map_dict, intern_sel("allKeys"), 0, 0, 0, 0);
        if !all_keys.is_null() {
            let count = objc_msgSend(all_keys, intern_sel("count"), 0, 0, 0, 0) as usize;
            let obj_at = intern_sel("objectAtIndex:");
            for i in 0..count {
                let k_obj = objc_msgSend(all_keys, obj_at, i, 0, 0, 0);
                let v_obj = objc_msgSend(map_dict, obj_for_key, k_obj as usize, 0, 0, 0);
                let ks = extract_string(k_obj);
                let vs = extract_string(v_obj);
                if !ks.is_empty() && !vs.is_empty() {
                    id_to_nib.insert(ks, vs);
                }
            }
        }
    }
    (initial_id, id_to_nib)
}

/// Create an `NSStoryboard` directly from a `.storyboardc` directory on disk.
pub fn storyboard_from_dir(dir: &Path) -> *mut c_void {
    crate::init_appkit_classes();
    if !dir.is_dir() {
        return std::ptr::null_mut();
    }
    let cls = objc_getClass(b"NSStoryboard\0".as_ptr() as *const c_char);
    if cls.is_null() {
        return std::ptr::null_mut();
    }
    let (initial_identifier, id_to_nib) = parse_storyboard_info_plist(dir);
    let inst = pin_objc_immortal(class_createInstance(cls, 0));
    storyboards().lock().unwrap().insert(inst as usize, StoryboardState {
        dir: dir.to_path_buf(),
        initial_identifier,
        id_to_nib,
    });
    inst
}

fn instantiate_storyboard_scene(sb: *mut c_void, ident: &str, creator_block: *mut c_void) -> *mut c_void {
    let state = storyboards().lock().unwrap().get(&(sb as usize)).cloned();
    let Some(st) = state else {
        return std::ptr::null_mut();
    };
    let nib_name = st
        .id_to_nib
        .get(ident)
        .map(String::as_str)
        .unwrap_or(ident);
    let clean = nib_name.strip_suffix(".nib").unwrap_or(nib_name);
    let nib_path = st.dir.join(format!("{clean}.nib"));
    let Some(loaded) = load_scene_nib_from_path(
        &nib_path,
        std::ptr::null_mut(),
        sb,
        Some(&st.dir),
        creator_block,
    ) else {
        return std::ptr::null_mut();
    };
    loaded.scene_controller
}

extern "C-unwind" fn sb_with_name_bundle(
    _cls: *mut c_void,
    _: *const c_char,
    name: usize,
    bundle: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let name_str = extract_string(name as *const c_void);
    let Some(dir) = find_storyboardc_dir(bundle as *mut c_void, &name_str) else {
        return std::ptr::null_mut();
    };
    storyboard_from_dir(&dir)
}

/// What `NSApplicationMain` does for an app with a main storyboard: its menu bar, with the app's
/// delegate, and the first window.
pub(crate) fn load_main_menu_scene() {
    let sb = sb_main_storyboard(std::ptr::null_mut(), std::ptr::null(), 0, 0, 0, 0);
    let Some(dir) = storyboards().lock().unwrap().get(&(sb as usize)).map(|s| s.dir.clone()) else { return };
    let info = std::fs::read(dir.join("Info.plist")).ok().and_then(|b| obuntu_macho::plist::parse_plist(&b).ok());
    let name = |k: &str| info.as_ref().and_then(|i| i.get_str(k)).map(str::to_owned);
    if let Some(menu) = name("NSStoryboardMainMenu") {
        let app = crate::app::shared_application();
        let _ = load_scene_nib_from_path(&dir.join(format!("{}.nib", menu.trim_end_matches(".nib"))), app, sb, Some(&dir), std::ptr::null_mut());
    }
    if name("NSStoryboardDesignatedEntryPointIdentifier").is_some() {
        let first = objc_msgSend(sb, intern_sel("instantiateInitialController"), 0, 0, 0, 0);
        if !first.is_null() {
            pin_objc_immortal(first);
            if obuntu_abi_foundation::support::is_a(first, "NSWindowController") {
                objc_msgSend(first, intern_sel("showWindow:"), 0, 0, 0, 0);
            }
        }
    }
}

extern "C-unwind" fn sb_main_storyboard(
    cls: *mut c_void,
    sel: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    init_foundation_classes();
    let bcls = objc_getClass(b"NSBundle\0".as_ptr() as *const c_char);
    if bcls.is_null() {
        return std::ptr::null_mut();
    }
    let main_b = objc_msgSend(bcls as *mut c_void, intern_sel("mainBundle"), 0, 0, 0, 0);
    if main_b.is_null() {
        return std::ptr::null_mut();
    }
    let key = nsstring_from_str("NSMainStoryboardFile");
    let val = objc_msgSend(main_b, intern_sel("objectForInfoDictionaryKey:"), key as usize, 0, 0, 0);
    if val.is_null() {
        return std::ptr::null_mut();
    }
    sb_with_name_bundle(cls, sel, val as usize, main_b as usize, 0, 0)
}

extern "C-unwind" fn sb_instantiate_initial(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let ident = storyboards()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .and_then(|s| s.initial_identifier.clone());
    match ident {
        Some(id) => instantiate_storyboard_scene(obj, &id, std::ptr::null_mut()),
        None => std::ptr::null_mut(),
    }
}

extern "C-unwind" fn sb_instantiate_initial_creator(
    obj: *mut c_void,
    _: *const c_char,
    creator: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let ident = storyboards()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .and_then(|s| s.initial_identifier.clone());
    match ident {
        Some(id) => instantiate_storyboard_scene(obj, &id, creator as *mut c_void),
        None => std::ptr::null_mut(),
    }
}

extern "C-unwind" fn sb_instantiate_with_id(
    obj: *mut c_void,
    _: *const c_char,
    ident: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let id = extract_string(ident as *const c_void);
    if id.is_empty() {
        return std::ptr::null_mut();
    }
    instantiate_storyboard_scene(obj, &id, std::ptr::null_mut())
}

extern "C-unwind" fn sb_instantiate_with_id_creator(
    obj: *mut c_void,
    _: *const c_char,
    ident: usize,
    creator: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let id = extract_string(ident as *const c_void);
    if id.is_empty() {
        return std::ptr::null_mut();
    }
    instantiate_storyboard_scene(obj, &id, creator as *mut c_void)
}

// --- Supporting Storyboard Classes (NSStoryboardSegue, NSSplitViewController, NSSplitViewItem, NSTabViewController, NSToolbar) ---

#[derive(Default)]
struct SupportState {
    segue_info: HashMap<usize, (String, usize, usize)>,
}

static SUPPORT: OnceLock<Mutex<SupportState>> = OnceLock::new();
fn support() -> &'static Mutex<SupportState> {
    SUPPORT.get_or_init(|| Mutex::new(SupportState::default()))
}

extern "C-unwind" fn segue_init(
    obj: *mut c_void,
    _: *const c_char,
    ident: usize,
    src: usize,
    dst: usize,
    _: usize,
) -> *mut c_void {
    let id = extract_string(ident as *const c_void);
    support().lock().unwrap().segue_info.insert(obj as usize, (id, src, dst));
    obj
}
extern "C-unwind" fn segue_ident(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let id = support().lock().unwrap().segue_info.get(&(obj as usize)).map(|(s, _, _)| s.clone()).unwrap_or_default();
    init_foundation_classes();
    nsstring_from_str(&id)
}
extern "C-unwind" fn segue_src(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    support().lock().unwrap().segue_info.get(&(obj as usize)).map(|(_, s, _)| *s).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn segue_dst(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    support().lock().unwrap().segue_info.get(&(obj as usize)).map(|(_, _, d)| *d).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn segue_perform(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    std::ptr::null_mut()
}

/// Register `NSCoder` (if absent), `_ObuntuNibCoder`, `NSStoryboard`, `NSStoryboardSegue`,
/// `NSSplitViewController`, `NSSplitViewItem`, `NSTabViewController`, `NSToolbar`, `NSToolbarItem`.
pub fn register_storyboard_classes() {
    let ns_obj = objc_getClass(b"NSObject\0".as_ptr() as *const c_char);

    crate::nib_load::register();

    if objc_getClass(b"NSStoryboard\0".as_ptr() as *const c_char).is_null() {
        let sb = reg_class("NSStoryboard", ns_obj);
        add_class_method(sb, "storyboardWithName:bundle:", sb_with_name_bundle as *const c_void);
        add_class_method(sb, "mainStoryboard", sb_main_storyboard as *const c_void);
        add_method(sb, "instantiateInitialController", sb_instantiate_initial as *const c_void);
        add_method(sb, "instantiateInitialControllerWithCreator:", sb_instantiate_initial_creator as *const c_void);
        add_method(sb, "instantiateControllerWithIdentifier:", sb_instantiate_with_id as *const c_void);
        add_method(sb, "instantiateControllerWithIdentifier:creator:", sb_instantiate_with_id_creator as *const c_void);
    }

    if objc_getClass(b"NSStoryboardSegue\0".as_ptr() as *const c_char).is_null() {
        let seg = reg_class("NSStoryboardSegue", ns_obj);
        add_method(seg, "initWithIdentifier:source:destination:", segue_init as *const c_void);
        add_method(seg, "identifier", segue_ident as *const c_void);
        add_method(seg, "sourceController", segue_src as *const c_void);
        add_method(seg, "destinationController", segue_dst as *const c_void);
        add_method(seg, "perform", segue_perform as *const c_void);
    }

    let vc_cls = objc_getClass(b"NSViewController\0".as_ptr() as *const c_char);
    if !vc_cls.is_null() {
        if objc_getClass(b"NSSplitViewController\0".as_ptr() as *const c_char).is_null() {
            reg_class("NSSplitViewController", vc_cls);
        }
        if objc_getClass(b"NSTabViewController\0".as_ptr() as *const c_char).is_null() {
            let _ = reg_class("NSTabViewController", vc_cls);
        }
    }

    if objc_getClass(b"NSSplitViewItem\0".as_ptr() as *const c_char).is_null() {
        reg_class("NSSplitViewItem", ns_obj);
    }

    if objc_getClass(b"NSToolbar\0".as_ptr() as *const c_char).is_null() {
        reg_class("NSToolbar", ns_obj);
    }

    if objc_getClass(b"NSToolbarItem\0".as_ptr() as *const c_char).is_null() {
        let _ = reg_class("NSToolbarItem", ns_obj);
    }
}
