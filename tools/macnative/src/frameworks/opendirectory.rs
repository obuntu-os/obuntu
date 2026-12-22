//! OpenDirectory (`ODSession`, `ODNode`, `ODRecord`, `ODQuery`) backed by Linux `/etc/passwd`
//! and `/etc/group` (NSS user/group database).

#![allow(non_snake_case, dead_code)]

use crate::frameworks::corefoundation::cf::bridge;
use crate::frameworks::objc;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, Once};

#[derive(Clone)]
struct RecordData {
    record_type: String,
    name: String,
    attrs: HashMap<String, Vec<String>>,
}

static RECORDS: LazyLock<Mutex<HashMap<u64, RecordData>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static NODES: LazyLock<Mutex<HashMap<u64, String>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static QUERIES: LazyLock<Mutex<HashMap<u64, Vec<RecordData>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static DEFAULT_SESSION: LazyLock<Mutex<u64>> = LazyLock::new(|| Mutex::new(0));

fn all_passwd_records() -> Vec<RecordData> {
    let mut out = Vec::new();
    if let Ok(data) = std::fs::read_to_string("/etc/passwd") {
        for line in data.lines() {
            let f: Vec<&str> = line.split(':').collect();
            if f.len() < 7 { continue; }
            let mut attrs = HashMap::new();
            let real = f[4].split(',').next().unwrap_or(f[0]).to_string();
            let real = if real.is_empty() { f[0].to_string() } else { real };
            attrs.insert("dsAttrTypeStandard:RecordName".into(), vec![f[0].into()]);
            attrs.insert("dsAttrTypeStandard:RealName".into(), vec![real]);
            attrs.insert("dsAttrTypeStandard:UniqueID".into(), vec![f[2].into()]);
            attrs.insert("dsAttrTypeStandard:PrimaryGroupID".into(), vec![f[3].into()]);
            attrs.insert("dsAttrTypeStandard:NFSHomeDirectory".into(), vec![f[5].into()]);
            attrs.insert("dsAttrTypeStandard:UserShell".into(), vec![f[6].into()]);
            out.push(RecordData { record_type: "dsRecTypeStandard:Users".into(), name: f[0].into(), attrs });
        }
    }
    out
}

fn all_group_records() -> Vec<RecordData> {
    let mut out = Vec::new();
    if let Ok(data) = std::fs::read_to_string("/etc/group") {
        for line in data.lines() {
            let f: Vec<&str> = line.split(':').collect();
            if f.len() < 4 { continue; }
            let mut attrs = HashMap::new();
            attrs.insert("dsAttrTypeStandard:RecordName".into(), vec![f[0].into()]);
            attrs.insert("dsAttrTypeStandard:PrimaryGroupID".into(), vec![f[2].into()]);
            let members: Vec<String> = f[3].split(',').filter(|s| !s.is_empty()).map(String::from).collect();
            attrs.insert("dsAttrTypeStandard:GroupMembership".into(), members);
            out.push(RecordData { record_type: "dsRecTypeStandard:Groups".into(), name: f[0].into(), attrs });
        }
    }
    out
}

fn strings_of(o: u64) -> Vec<String> {
    if o == 0 { return Vec::new(); }
    let s = text(o);
    if !s.is_empty() {
        return vec![s];
    }
    bridge::arr_values(o as _).into_iter().map(|p| text(p as u64)).filter(|s| !s.is_empty()).collect()
}

fn run_query(rec_types: u64, attr: u64, _match_type: u32, values: u64, max_res: i64) -> Vec<RecordData> {
    let rts = strings_of(rec_types);
    let want_attr = text(attr);
    let want_vals = strings_of(values);
    let mut pool = Vec::new();
    if rts.is_empty() || rts.iter().any(|t| t.contains("Users")) {
        pool.extend(all_passwd_records());
    }
    if rts.iter().any(|t| t.contains("Groups")) {
        pool.extend(all_group_records());
    }
    let mut matched: Vec<RecordData> = pool
        .into_iter()
        .filter(|r| {
            if want_attr.is_empty() || want_vals.is_empty() {
                return true;
            }
            match r.attrs.get(&want_attr) {
                Some(vs) => want_vals.iter().any(|w| vs.iter().any(|v| v == w || v.eq_ignore_ascii_case(w))),
                None => false,
            }
        })
        .collect();
    if max_res > 0 && matched.len() > max_res as usize {
        matched.truncate(max_res as usize);
    }
    matched
}

fn ns(s: &str) -> u64 {
    objc::push_autorelease(bridge::str_new(s, false) as u64)
}
fn text(o: u64) -> String {
    if o == 0 {
        String::new()
    } else {
        bridge::str_text(o as _).unwrap_or_default()
    }
}
fn ns_arr(items: &[String]) -> u64 {
    let raw: Vec<_> = items.iter().map(|s| bridge::str_new(s, false)).collect();
    let arr = bridge::arr_new(&raw, false);
    for p in raw {
        bridge::release(p);
    }
    objc::push_autorelease(arr as u64)
}

fn passwd_record(want_name: &str) -> Option<RecordData> {
    let data = std::fs::read_to_string("/etc/passwd").ok()?;
    for line in data.lines() {
        let f: Vec<&str> = line.split(':').collect();
        if f.len() < 7 {
            continue;
        }
        if f[0] == want_name || want_name.is_empty() {
            let mut attrs = HashMap::new();
            let real = f[4].split(',').next().unwrap_or(f[0]).to_string();
            let real = if real.is_empty() { f[0].to_string() } else { real };
            attrs.insert("dsAttrTypeStandard:RecordName".into(), vec![f[0].into()]);
            attrs.insert("dsAttrTypeStandard:RealName".into(), vec![real]);
            attrs.insert("dsAttrTypeStandard:UniqueID".into(), vec![f[2].into()]);
            attrs.insert("dsAttrTypeStandard:PrimaryGroupID".into(), vec![f[3].into()]);
            attrs.insert("dsAttrTypeStandard:NFSHomeDirectory".into(), vec![f[5].into()]);
            attrs.insert("dsAttrTypeStandard:UserShell".into(), vec![f[6].into()]);
            return Some(RecordData {
                record_type: "dsRecTypeStandard:Users".into(),
                name: f[0].into(),
                attrs,
            });
        }
    }
    None
}

fn group_record(want_name: &str) -> Option<RecordData> {
    let data = std::fs::read_to_string("/etc/group").ok()?;
    for line in data.lines() {
        let f: Vec<&str> = line.split(':').collect();
        if f.len() < 4 {
            continue;
        }
        if f[0] == want_name || want_name.is_empty() {
            let mut attrs = HashMap::new();
            attrs.insert("dsAttrTypeStandard:RecordName".into(), vec![f[0].into()]);
            attrs.insert("dsAttrTypeStandard:PrimaryGroupID".into(), vec![f[2].into()]);
            let members: Vec<String> = f[3].split(',').filter(|s| !s.is_empty()).map(String::from).collect();
            attrs.insert("dsAttrTypeStandard:GroupMembership".into(), members);
            return Some(RecordData {
                record_type: "dsRecTypeStandard:Groups".into(),
                name: f[0].into(),
                attrs,
            });
        }
    }
    None
}

fn make_record(rec: RecordData) -> u64 {
    let cls = objc::class_by_name("ODRecord");
    let obj = unsafe { objc::msg_send(objc::msg_send(cls, "alloc", &[]), "init", &[]) };
    RECORDS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, rec);
    objc::push_autorelease(obj)
}

unsafe extern "C" fn session_default(_cls: u64, _: u64) -> u64 {
    let mut g = DEFAULT_SESSION.lock().unwrap_or_else(|e| e.into_inner());
    if *g == 0 {
        let cls = objc::class_by_name("ODSession");
        *g = objc::msg_send(objc::msg_send(cls, "alloc", &[]), "init", &[]);
    }
    *g
}
unsafe extern "C" fn session_with_opts(cls: u64, _: u64, _opts: u64, err: *mut u64) -> u64 {
    if !err.is_null() { *err = 0; }
    objc::push_autorelease(objc::msg_send(objc::msg_send(cls, "alloc", &[]), "init", &[]))
}
unsafe extern "C" fn session_node_names(_this: u64, _: u64, err: *mut u64) -> u64 {
    if !err.is_null() { *err = 0; }
    ns_arr(&["/Local/Default".into()])
}

unsafe extern "C" fn node_with_type(cls: u64, _: u64, _sess: u64, _ty: u64, err: *mut u64) -> u64 {
    if !err.is_null() { *err = 0; }
    let o = objc::msg_send(objc::msg_send(cls, "alloc", &[]), "init", &[]);
    NODES.lock().unwrap_or_else(|e| e.into_inner()).insert(o, "/Local/Default".into());
    objc::push_autorelease(o)
}
unsafe extern "C" fn node_with_name(cls: u64, _: u64, _sess: u64, name: u64, err: *mut u64) -> u64 {
    if !err.is_null() { *err = 0; }
    let o = objc::msg_send(objc::msg_send(cls, "alloc", &[]), "init", &[]);
    let s = text(name);
    NODES.lock().unwrap_or_else(|e| e.into_inner()).insert(o, if s.is_empty() { "/Local/Default".into() } else { s });
    objc::push_autorelease(o)
}
unsafe extern "C" fn node_init_type(this: u64, _: u64, _sess: u64, _ty: u64, err: *mut u64) -> u64 {
    if !err.is_null() { *err = 0; }
    NODES.lock().unwrap_or_else(|e| e.into_inner()).insert(this, "/Local/Default".into());
    this
}
unsafe extern "C" fn node_init_name(this: u64, _: u64, _sess: u64, name: u64, err: *mut u64) -> u64 {
    if !err.is_null() { *err = 0; }
    NODES.lock().unwrap_or_else(|e| e.into_inner()).insert(this, text(name));
    this
}
unsafe extern "C" fn node_name(this: u64, _: u64) -> u64 {
    let s = NODES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).cloned().unwrap_or_else(|| "/Local/Default".into());
    ns(&s)
}
unsafe extern "C" fn node_record(_this: u64, _: u64, rec_type: u64, name: u64, _attrs: u64, err: *mut u64) -> u64 {
    if !err.is_null() { *err = 0; }
    let rt = text(rec_type);
    let nm = text(name);
    let found = if rt.contains("Groups") {
        group_record(&nm)
    } else {
        passwd_record(&nm)
    };
    match found {
        Some(r) => make_record(r),
        None => 0,
    }
}
unsafe extern "C" fn node_subnodes(_this: u64, _: u64, err: *mut u64) -> u64 {
    if !err.is_null() { *err = 0; }
    ns_arr(&["/Local/Default".into()])
}

unsafe extern "C" fn rec_type(this: u64, _: u64) -> u64 {
    let s = RECORDS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.record_type.clone()).unwrap_or_default();
    ns(&s)
}
unsafe extern "C" fn rec_name(this: u64, _: u64) -> u64 {
    let s = RECORDS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.name.clone()).unwrap_or_default();
    ns(&s)
}
unsafe extern "C" fn rec_values(this: u64, _: u64, attr: u64, err: *mut u64) -> u64 {
    if !err.is_null() { *err = 0; }
    let k = text(attr);
    let vals = RECORDS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).and_then(|r| r.attrs.get(&k).cloned());
    match vals {
        Some(v) => ns_arr(&v),
        None => 0,
    }
}
unsafe extern "C" fn rec_details(this: u64, _: u64, _attrs: u64, err: *mut u64) -> u64 {
    if !err.is_null() { *err = 0; }
    let map = RECORDS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.attrs.clone()).unwrap_or_default();
    let mut ks = Vec::new();
    let mut vs = Vec::new();
    for (k, v) in map {
        ks.push(bridge::str_new(&k, false));
        let raw: Vec<_> = v.iter().map(|s| bridge::str_new(s, false)).collect();
        let arr = bridge::arr_new(&raw, false);
        for p in raw { bridge::release(p); }
        vs.push(arr);
    }
    let d = bridge::dict_from(&ks, &vs, false);
    for p in ks.into_iter().chain(vs) { bridge::release(p); }
    objc::push_autorelease(d as u64)
}
unsafe extern "C" fn rec_dealloc(this: u64, _: u64) {
    RECORDS.lock().unwrap_or_else(|e| e.into_inner()).remove(&this);
    objc::call_super_dealloc(this, rec_dealloc as *const ());
}

unsafe extern "C" fn query_make(
    cls: u64, _: u64, node: u64, rts: u64, attr: u64, mtype: u32, vals: u64, ret_attrs: u64, max_res: i64, err: *mut u64,
) -> u64 {
    let o = objc::msg_send(cls, "alloc", &[]);
    let f: extern "C" fn(u64, u64, u64, u64, u64, u32, u64, u64, i64, *mut u64) -> u64 =
        std::mem::transmute(query_init as *const ());
    let o = f(o, 0, node, rts, attr, mtype, vals, ret_attrs, max_res, err);
    objc::push_autorelease(o)
}
unsafe extern "C" fn query_init(
    this: u64, _: u64, _node: u64, rts: u64, attr: u64, mtype: u32, vals: u64, _ret_attrs: u64, max_res: i64, err: *mut u64,
) -> u64 {
    if !err.is_null() { *err = 0; }
    let results = run_query(rts, attr, mtype, vals, max_res);
    QUERIES.lock().unwrap_or_else(|e| e.into_inner()).insert(this, results);
    this
}
unsafe extern "C" fn query_results(this: u64, _: u64, _partial: u8, err: *mut u64) -> u64 {
    if !err.is_null() { *err = 0; }
    let recs = QUERIES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).cloned().unwrap_or_default();
    let objs: Vec<_> = recs.into_iter().map(|r| make_record(r) as _).collect();
    objc::push_autorelease(bridge::arr_new(&objs, false) as u64)
}
unsafe extern "C" fn query_nop(_this: u64, _: u64) {}
unsafe extern "C" fn query_nop2(_this: u64, _: u64, _: u64, _: u64) {}
unsafe extern "C" fn query_dealloc(this: u64, _: u64) {
    QUERIES.lock().unwrap_or_else(|e| e.into_inner()).remove(&this);
    objc::call_super_dealloc(this, query_dealloc as *const ());
}

pub fn ensure() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let nso = objc::class_by_name("NSObject");
        let sess = objc::define_class("ODSession", nso, 0);
        objc::add_method(sess, "defaultSession", session_default as usize as u64, "@@:", true);
        objc::add_method(sess, "sessionWithOptions:error:", session_with_opts as usize as u64, "@@:@^@", true);
        objc::add_method(sess, "nodeNamesAndReturnError:", session_node_names as usize as u64, "@@:^@", false);

        let node = objc::define_class("ODNode", nso, 0);
        objc::add_method(node, "nodeWithSession:type:error:", node_with_type as usize as u64, "@@:@I^@", true);
        objc::add_method(node, "nodeWithSession:name:error:", node_with_name as usize as u64, "@@:@@^@", true);
        objc::add_method(node, "initWithSession:type:error:", node_init_type as usize as u64, "@@:@I^@", false);
        objc::add_method(node, "initWithSession:name:error:", node_init_name as usize as u64, "@@:@@^@", false);
        objc::add_method(node, "nodeName", node_name as usize as u64, "@@:", false);
        objc::add_method(node, "recordWithRecordType:name:attributes:error:", node_record as usize as u64, "@@:@@@^@", false);
        objc::add_method(node, "subnodeNamesAndReturnError:", node_subnodes as usize as u64, "@@:^@", false);

        let rec = objc::define_class("ODRecord", nso, 0);
        objc::add_method(rec, "recordType", rec_type as usize as u64, "@@:", false);
        objc::add_method(rec, "recordName", rec_name as usize as u64, "@@:", false);
        objc::add_method(rec, "valuesForAttribute:error:", rec_values as usize as u64, "@@:@^@", false);
        objc::add_method(rec, "recordDetailsForAttributes:error:", rec_details as usize as u64, "@@:@^@", false);
        objc::add_method(rec, "dealloc", rec_dealloc as usize as u64, "v@:", false);

        let q = objc::define_class("ODQuery", nso, 0);
        objc::add_method(q, "queryWithNode:forRecordTypes:attribute:matchType:queryValues:returnAttributes:maximumResults:error:", query_make as usize as u64, "@@:@@@I@@q^@", true);
        objc::add_method(q, "initWithNode:forRecordTypes:attribute:matchType:queryValues:returnAttributes:maximumResults:error:", query_init as usize as u64, "@@:@@@I@@q^@", false);
        objc::add_method(q, "resultsAllowingPartial:error:", query_results as usize as u64, "@@:B^@", false);
        objc::add_method(q, "synchronize", query_nop as usize as u64, "v@:", false);
        objc::add_method(q, "scheduleInRunLoop:forMode:", query_nop2 as usize as u64, "v@:@@", false);
        objc::add_method(q, "removeFromRunLoop:forMode:", query_nop2 as usize as u64, "v@:@@", false);
        objc::add_method(q, "dealloc", query_dealloc as usize as u64, "v@:", false);
    });
}

pub fn resolve(_name: &str) -> Option<u64> {
    ensure();
    None
}
