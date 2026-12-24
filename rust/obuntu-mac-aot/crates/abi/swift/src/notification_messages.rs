//! Modern Foundation `NotificationCenter` typed messages (`ObservationToken`,
//! `MainActorMessage`, `AsyncMessage`, `BaseMessageIdentifier`, `Notifications`
//! `AsyncSequence`) plus common resilient Foundation error/value metadata
//! (`POSIXError`, `URLError`, `AffineTransform`, `LocalizedStringResource`).

use crate::conformance;
use crate::gtype;
use crate::metadata::{
    alloc_nominal_descriptor, alloc_protocol_with_requirements, intern_mangled_type,
    MetadataResponse, KIND_CLASS, KIND_ENUM, KIND_STRUCT, REQ_ASSOCIATED_TYPE, REQ_GETTER,
    REQ_METHOD,
};
use crate::rt::*;
use crate::stdlib::SwiftString;
use crate::stdlib_collections::slot;
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::strings::nsstring_from_str;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

static NEXT_TOKEN_ID: AtomicU64 = AtomicU64::new(1);

struct NotifMsgTypes {
    token_desc: u64,
    token_meta: u64,
    token_sq_mc: u64,
    token_sh_mc: u64,
    main_actor_msg_mp: u64,
    main_actor_msg_subject_tl: u64,
    main_actor_msg_name_tq: u64,
    main_actor_msg_make_notif_tq: u64,
    main_actor_msg_make_msg_tq: u64,
    base_msg_id_desc: u64,
    base_msg_id_mc: u64,
    ubiquity_desc: u64,
    ubiquity_meta: u64,
    ubiquity_wp: u64,
    defaults_desc: u64,
    defaults_meta: u64,
    defaults_wp: u64,
    metadata_query_desc: u64,
    metadata_query_meta: u64,
    metadata_query_wp: u64,
    notifications_desc: u64,
    notifications_meta: u64,
    notifications_seq_mc: u64,
    notifications_iter_desc: u64,
    notifications_iter_meta: u64,
    notifications_iter_mc: u64,
    posix_err_desc: u64,
    posix_err_meta: u64,
    url_err_desc: u64,
    url_err_meta: u64,
    url_err_code_desc: u64,
    url_err_code_meta: u64,
    affine_desc: u64,
    affine_meta: u64,
    loc_str_res_desc: u64,
    loc_str_res_meta: u64,
    loc_str_bundle_desc: u64,
    loc_str_bundle_meta: u64,
}

static TYPES: OnceLock<NotifMsgTypes> = OnceLock::new();

extern "C" fn body_token_eq(f: &mut SwiftFrame) {
    f.ret1(u64::from(rd64(f.arg(0)) == rd64(f.arg(1))));
}
crate::swift_entry!(obuntu_aot_notif_token_eq, body_token_eq);

extern "C" fn body_token_hash_val(f: &mut SwiftFrame) {
    let mut h = crate::hasher::SwiftHasher::new(0);
    h.u64(rd64(f.self_));
    f.ret1(h.finish());
}
crate::swift_entry!(obuntu_aot_notif_token_hash_val, body_token_hash_val);

extern "C" fn body_token_hash_into(f: &mut SwiftFrame) {
    let hp = f.arg(0) as *mut crate::hasher::SwiftHasher;
    if !hp.is_null() {
        unsafe { (*hp).u64(rd64(f.self_)) };
    }
}
crate::swift_entry!(obuntu_aot_notif_token_hash_into, body_token_hash_into);

extern "C" fn body_token_raw_hash(f: &mut SwiftFrame) {
    let mut h = crate::hasher::SwiftHasher::new(f.arg(0));
    h.u64(rd64(f.self_));
    f.ret1(h.finish());
}
crate::swift_entry!(obuntu_aot_notif_token_raw_hash, body_token_raw_hash);

fn build_base_msg_id(desc: *const c_void, key: &[usize]) -> *const c_void {
    crate::tuple_meta::host_struct_metadata(desc, key, &[known_type("Si") as usize])
}

extern "C" fn notif_iter_store_none(out: u64) {
    if out >= 0x1000 {
        let notif = crate::foundation_overlay::foundation_types().t_notification.meta as u64;
        store_nil(notif, out, true);
    }
}

/// Builds a Darwin `AsyncFunctionPointer` (`{ rel32 fn_offset, u32 context_size }`) paired
/// with a `swiftasynccc` entry that writes `Optional<Notification>.none` to `%rdi`, clears
/// the error register `%r12`, and tail-jumps to `child_ctx->ResumeParent` (`8(%r14)`).
fn notifications_iter_next_afp() -> u64 {
    static AFP: OnceLock<u64> = OnceLock::new();
    *AFP.get_or_init(|| {
        #[cfg(target_arch = "x86_64")]
        {
            let mem = crate::arena::alloc_exec(48, 16);
            let fn_addr = mem + 16;
            let helper = notif_iter_store_none as *const () as usize as u64;
            let mut code = [0u8; 26];
            // pushq %rbp                   (1)
            code[0] = 0x55;
            // movq %rsp, %rbp              (3)
            code[1..4].copy_from_slice(&[0x48, 0x89, 0xe5]);
            // movabs $helper, %rax         (10)
            code[4..6].copy_from_slice(&[0x48, 0xb8]);
            code[6..14].copy_from_slice(&helper.to_le_bytes());
            // callq *%rax                  (2)
            code[14..16].copy_from_slice(&[0xff, 0xd0]);
            // popq %rbp                    (1)
            code[16] = 0x5d;
            // xorl %r12d, %r12d            (3)
            code[17..20].copy_from_slice(&[0x45, 0x31, 0xe4]);
            // movq 8(%r14), %rax           (4)
            code[20..24].copy_from_slice(&[0x49, 0x8b, 0x46, 0x08]);
            // jmpq *%rax                   (2)
            code[24..26].copy_from_slice(&[0xff, 0xe0]);
            unsafe {
                std::ptr::copy_nonoverlapping(code.as_ptr(), fn_addr as *mut u8, code.len());
                *(mem as *mut i32) = 16; // relative offset from &afp to fn_addr
                *((mem + 4) as *mut u32) = 32; // expected async context size
            }
            mem
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            0
        }
    })
}

fn types() -> &'static NotifMsgTypes {
    TYPES.get_or_init(|| {
        let fnd = gtype::module_descriptor("Foundation");

        // NotificationCenter.ObservationToken (8-byte token id)
        let token_desc = alloc_nominal_descriptor(0x0000_0051, "ObservationToken") as u64;
        let (token_meta, _) = intern_mangled_type(
            "So20NSNotificationCenterC10FoundationE16ObservationTokenV",
            KIND_STRUCT,
            8,
            8,
            token_desc as *const c_void,
        );
        let token_meta = token_meta as u64;
        let token_sq_mc = conformance::define(token_desc, known_protocol("SQ"), None, |_| {
            vec![(slot("_$sSQ2eeoiySbx_xtFZTq"), crate::swift_entry_addr!(obuntu_aot_notif_token_eq) as u64)]
        });
        let token_sh_mc = conformance::define(token_desc, known_protocol("SH"), None, |ty| {
            vec![
                (slot("_$sSHSQTb"), conforms(ty, known_protocol("SQ"))),
                (slot("_$sSH9hashValueSivgTq"), crate::swift_entry_addr!(obuntu_aot_notif_token_hash_val) as u64),
                (slot("_$sSH4hash4intoys6HasherVz_tFTq"), crate::swift_entry_addr!(obuntu_aot_notif_token_hash_into) as u64),
                (slot("_$sSH13_rawHashValue4seedS2i_tFTq"), crate::swift_entry_addr!(obuntu_aot_notif_token_raw_hash) as u64),
            ]
        });

        // MainActorMessage & AsyncMessage & MessageIdentifier protocols
        let (main_actor_msg_mp, main_reqs) = alloc_protocol_with_requirements(
            "MainActorMessage",
            &[
                (REQ_ASSOCIATED_TYPE, 0),
                (REQ_GETTER, crate::swift_entry_addr!(obuntu_aot_msg_default_name)),
                (REQ_METHOD, crate::swift_entry_addr!(obuntu_aot_msg_default_make_notif)),
                (REQ_METHOD, crate::swift_entry_addr!(obuntu_aot_msg_default_make_msg)),
            ],
            &["Subject"],
        );
        let (async_msg_mp, _) = alloc_protocol_with_requirements("AsyncMessage", &[], &["Subject"]);
        let (msg_id_mp, _) = alloc_protocol_with_requirements("MessageIdentifier", &[], &["MessageType"]);

        let base_msg_id_desc = gtype::struct_descriptor(
            fnd,
            "BaseMessageIdentifier",
            1,
            &[],
            1,
            build_base_msg_id,
        );
        let base_msg_id_mc = conformance::define(base_msg_id_desc, msg_id_mp as u64, None, |_| Vec::new());

        let make_msg = |mangled: &str, name: &'static str, proto: u64| -> (u64, u64, u64) {
            let d = alloc_nominal_descriptor(0x0000_0051, name) as u64;
            let (m, _) = intern_mangled_type(mangled, KIND_STRUCT, 8, 8, d as *const c_void);
            let m = m as u64;
            let _mc = conformance::define(d, proto, None, |_| Vec::new());
            let wp = conforms(m, proto);
            (d, m, wp)
        };

        let (ubiquity_desc, ubiquity_meta, ubiquity_wp) = make_msg(
            "So13NSFileManagerC10FoundationE32UbiquityIdentityDidChangeMessageV",
            "UbiquityIdentityDidChangeMessage",
            main_actor_msg_mp as u64,
        );
        let (defaults_desc, defaults_meta, defaults_wp) = make_msg(
            "So14NSUserDefaultsC10FoundationE16DidChangeMessageV",
            "DidChangeMessage",
            async_msg_mp as u64,
        );
        let (metadata_query_desc, metadata_query_meta, metadata_query_wp) = make_msg(
            "So15NSMetadataQueryC10FoundationE25DidFinishGatheringMessageV",
            "DidFinishGatheringMessage",
            async_msg_mp as u64,
        );

        // NotificationCenter.Notifications & Iterator
        let notifications_desc = alloc_nominal_descriptor(0x0000_0050, "Notifications") as u64;
        let (notifications_meta, _) = intern_mangled_type(
            "So20NSNotificationCenterC10FoundationE13NotificationsC",
            KIND_CLASS,
            8,
            8,
            notifications_desc as *const c_void,
        );
        let notifications_meta = notifications_meta as u64;
        let async_seq_mp = match crate::metadata::lookup_known_protocol("Sci") {
            Some(p) => p as u64,
            None => {
                let (p, _) = alloc_protocol_with_requirements(
                    "AsyncSequence",
                    &[(0, 0), (0, 0), (0, 0), (0, 0), (0, 0)],
                    &[],
                );
                crate::metadata::register_known_protocol("Sci", p);
                p as u64
            }
        };
        let async_iter_mp = match crate::metadata::lookup_known_protocol("ScI") {
            Some(p) => p as u64,
            None => {
                let (p, _) = alloc_protocol_with_requirements(
                    "AsyncIteratorProtocol",
                    &[(0, 0), (0, 0), (0, 0), (0, 0), (0, 0)],
                    &[],
                );
                crate::metadata::register_known_protocol("ScI", p);
                p as u64
            }
        };

        let notifications_iter_desc = alloc_nominal_descriptor(0x0000_0051, "Iterator") as u64;
        let (notifications_iter_meta, _) = intern_mangled_type(
            "So20NSNotificationCenterC10FoundationE13NotificationsC8IteratorV",
            KIND_STRUCT,
            8,
            8,
            notifications_iter_desc as *const c_void,
        );
        let notifications_iter_meta = notifications_iter_meta as u64;
        let notifications_iter_mc = conformance::define(notifications_iter_desc, async_iter_mp, None, |_| {
            let notif = crate::foundation_overlay::foundation_types().t_notification.meta as u64;
            let never = known_type("s5NeverO");
            let never_err = conforms(never, known_protocol("s5ErrorP"));
            let next_afp = notifications_iter_next_afp();
            vec![(1, never_err), (2, notif), (3, never), (4, next_afp), (5, next_afp)]
        });
        let notifications_seq_mc = conformance::define(notifications_desc, async_seq_mp, None, |_| {
            let iter_meta = crate::metadata::lookup_known_mangled_type(
                "So20NSNotificationCenterC10FoundationE13NotificationsC8IteratorV",
            )
            .map(|m| m as u64)
            .unwrap_or(0);
            let iter_wt = conforms(iter_meta, known_protocol("ScI"));
            let notif = crate::foundation_overlay::foundation_types().t_notification.meta as u64;
            let never = known_type("s5NeverO");
            vec![
                (1, iter_wt),
                (2, iter_meta),
                (3, notif),
                (4, never),
                (5, crate::swift_entry_addr!(obuntu_aot_notifications_make_iter) as u64),
            ]
        });

        // Common Foundation resilient value types
        let make_val = |mangled: &str, name: &'static str, kind: usize, size: usize, align: usize| -> (u64, u64) {
            let flags = if kind == KIND_ENUM { 0x0000_0052 } else { 0x0000_0051 };
            let d = alloc_nominal_descriptor(flags, name) as u64;
            let (m, _) = intern_mangled_type(mangled, kind, size, align, d as *const c_void);
            (d, m as u64)
        };
        let (posix_err_desc, posix_err_meta) = make_val("10Foundation10POSIXErrorV", "POSIXError", KIND_STRUCT, 8, 8);
        let (url_err_desc, url_err_meta) = make_val("10Foundation8URLErrorV", "URLError", KIND_STRUCT, 8, 8);
        let (url_err_code_desc, url_err_code_meta) = make_val("10Foundation8URLErrorV4CodeV", "Code", KIND_STRUCT, 8, 8);
        let (affine_desc, affine_meta) = make_val("10Foundation15AffineTransformV", "AffineTransform", KIND_STRUCT, 48, 8);
        let (loc_str_res_desc, loc_str_res_meta) = make_val("10Foundation23LocalizedStringResourceV", "LocalizedStringResource", KIND_STRUCT, 16, 8);
        let (loc_str_bundle_desc, loc_str_bundle_meta) = make_val("10Foundation23LocalizedStringResourceV17BundleDescriptionO", "BundleDescription", KIND_ENUM, 16, 8);

        NotifMsgTypes {
            token_desc,
            token_meta,
            token_sq_mc,
            token_sh_mc,
            main_actor_msg_mp: main_actor_msg_mp as u64,
            main_actor_msg_subject_tl: main_reqs[0] as u64,
            main_actor_msg_name_tq: main_reqs[1] as u64,
            main_actor_msg_make_notif_tq: main_reqs[2] as u64,
            main_actor_msg_make_msg_tq: main_reqs[3] as u64,
            base_msg_id_desc,
            base_msg_id_mc,
            ubiquity_desc,
            ubiquity_meta,
            ubiquity_wp,
            defaults_desc,
            defaults_meta,
            defaults_wp,
            metadata_query_desc,
            metadata_query_meta,
            metadata_query_wp,
            notifications_desc,
            notifications_meta,
            notifications_seq_mc,
            notifications_iter_desc,
            notifications_iter_meta,
            notifications_iter_mc,
            posix_err_desc,
            posix_err_meta,
            url_err_desc,
            url_err_meta,
            url_err_code_desc,
            url_err_code_meta,
            affine_desc,
            affine_meta,
            loc_str_res_desc,
            loc_str_res_meta,
            loc_str_bundle_desc,
            loc_str_bundle_meta,
        }
    })
}

macro_rules! def_ma {
    ($fn_name:ident, $field:ident) => {
        extern "C" fn $fn_name(_req: usize) -> MetadataResponse {
            MetadataResponse { value: types().$field as *const c_void, state: 0 }
        }
    };
}

def_ma!(ma_token, token_meta);
def_ma!(ma_ubiquity, ubiquity_meta);
def_ma!(ma_defaults, defaults_meta);
def_ma!(ma_metadata_query, metadata_query_meta);
def_ma!(ma_notifications, notifications_meta);
def_ma!(ma_notifications_iter, notifications_iter_meta);
def_ma!(ma_posix_err, posix_err_meta);
def_ma!(ma_url_err, url_err_meta);
def_ma!(ma_url_err_code, url_err_code_meta);
def_ma!(ma_affine, affine_meta);
def_ma!(ma_loc_str_res, loc_str_res_meta);
def_ma!(ma_loc_str_bundle, loc_str_bundle_meta);

// --- Entry points ---

extern "C" fn body_add_observer_token(f: &mut SwiftFrame) {
    let id = NEXT_TOKEN_ID.fetch_add(1, Ordering::Relaxed);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, id);
    } else {
        f.ret1(id);
    }
}
crate::swift_entry!(obuntu_aot_notif_add_observer_token, body_add_observer_token);

extern "C" fn body_remove_observer_token(_f: &mut SwiftFrame) {}
crate::swift_entry!(obuntu_aot_notif_remove_observer_token, body_remove_observer_token);

extern "C" fn body_post_message(_f: &mut SwiftFrame) {}
crate::swift_entry!(obuntu_aot_notif_post_message, body_post_message);

extern "C" fn body_base_msg_id_init(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        wr64(f.indirect, 0);
    }
}
crate::swift_entry!(obuntu_aot_base_msg_id_init, body_base_msg_id_init);

extern "C" fn body_msg_default_name(f: &mut SwiftFrame) {
    let s = nsstring_from_str("NotificationCenter.Message") as u64;
    f.ret1(s);
}
crate::swift_entry!(obuntu_aot_msg_default_name, body_msg_default_name);

extern "C" fn body_msg_default_make_notif(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        wr64(f.indirect, 0);
    }
}
crate::swift_entry!(obuntu_aot_msg_default_make_notif, body_msg_default_make_notif);

extern "C" fn body_msg_default_make_msg(f: &mut SwiftFrame) {
    let ty = f.self_;
    if f.indirect >= 0x1000 && ty >= 0x1000 {
        store_nil(ty, f.indirect, true);
    }
}
crate::swift_entry!(obuntu_aot_msg_default_make_msg, body_msg_default_make_msg);

extern "C" fn body_notifications_for_name(f: &mut SwiftFrame) {
    let obj = alloc_object(types().notifications_meta, 32);
    wr64(obj + 16, f.arg(0));
    f.ret1(obj);
}
crate::swift_entry!(obuntu_aot_notifications_for_name, body_notifications_for_name);

extern "C" fn body_notifications_make_iter(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        wr64(f.indirect, retain(f.self_));
    } else {
        f.ret1(retain(f.self_));
    }
}
crate::swift_entry!(obuntu_aot_notifications_make_iter, body_notifications_make_iter);

// LocalizedStringResource.init(stringLiteral:) -> LocalizedStringResource (indirect 16B SwiftString)
extern "C" fn body_loc_str_init(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        let s = SwiftString { count_and_flags: f.arg(0), object: f.arg(1) };
        let copy = SwiftString::from_bytes(s.to_utf8_string().as_bytes());
        wr64(f.indirect, copy.count_and_flags);
        wr64(f.indirect + 8, copy.object);
    }
}
crate::swift_entry!(obuntu_aot_loc_str_init, body_loc_str_init);

// LocalizedStringResource.init(_ keyAndValue: String.LocalizationValue, table:locale:bundle:comment:)
extern "C" fn body_loc_str_init_lv(f: &mut SwiftFrame) {
    let lv_ptr = f.arg(0) as usize;
    let text = if lv_ptr >= 0x1000 {
        let s = SwiftString { count_and_flags: rd64(lv_ptr as u64), object: rd64(lv_ptr as u64 + 8) };
        s.to_utf8_string()
    } else {
        String::new()
    };
    if f.indirect >= 0x1000 {
        let copy = SwiftString::from_bytes(text.as_bytes());
        wr64(f.indirect, copy.count_and_flags);
        wr64(f.indirect + 8, copy.object);
    }
}
crate::swift_entry!(obuntu_aot_loc_str_init_lv, body_loc_str_init_lv);

// LocalizedStringResource.init(_ key: StaticString, defaultValue: String.LocalizationValue, table:locale:bundle:comment:)
extern "C" fn body_loc_str_init_key_dv(f: &mut SwiftFrame) {
    let dv_ptr = f.arg(3) as usize;
    let text = if dv_ptr >= 0x1000 {
        let s = SwiftString { count_and_flags: rd64(dv_ptr as u64), object: rd64(dv_ptr as u64 + 8) };
        s.to_utf8_string()
    } else {
        let ptr = f.arg(0) as usize;
        let len = f.arg(1) as usize;
        if ptr >= 0x1000 && len < 65536 {
            let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len) };
            String::from_utf8_lossy(bytes).into_owned()
        } else {
            String::new()
        }
    };
    if f.indirect >= 0x1000 {
        let copy = SwiftString::from_bytes(text.as_bytes());
        wr64(f.indirect, copy.count_and_flags);
        wr64(f.indirect + 8, copy.object);
    }
}
crate::swift_entry!(obuntu_aot_loc_str_init_key_dv, body_loc_str_init_key_dv);

extern "C" fn body_loc_str_set_locale(_f: &mut SwiftFrame) {}
crate::swift_entry!(obuntu_aot_loc_str_set_locale, body_loc_str_set_locale);

// String.init(localized resource: LocalizedStringResource) -> String (2 words)
extern "C" fn body_string_init_loc_res(f: &mut SwiftFrame) {
    let p = f.arg(0) as usize;
    let text = if p >= 0x1000 {
        let s = SwiftString { count_and_flags: rd64(p as u64), object: rd64(p as u64 + 8) };
        s.to_utf8_string()
    } else {
        String::new()
    };
    let copy = SwiftString::from_bytes(text.as_bytes());
    f.ret2(copy.count_and_flags, copy.object);
}
crate::swift_entry!(obuntu_aot_string_init_loc_res, body_string_init_loc_res);

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let t = types();

    // ObservationToken
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE16ObservationTokenVMa", ma_token as *const () as usize);
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE16ObservationTokenVMn", t.token_desc as usize);
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE16ObservationTokenVN", t.token_meta as usize);
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE16ObservationTokenVSQACMc", t.token_sq_mc as usize);
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE16ObservationTokenVSHACMc", t.token_sh_mc as usize);

    // MainActorMessage protocol & defaults
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE16MainActorMessageMp", t.main_actor_msg_mp as usize);
    syms.insert("_$s7SubjectSo20NSNotificationCenterC10FoundationE16MainActorMessagePTl", t.main_actor_msg_subject_tl as usize);
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE16MainActorMessageP4nameSo0A4NameavgZTq", t.main_actor_msg_name_tq as usize);
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE16MainActorMessageP16makeNotificationyAC0H0VxFZTq", t.main_actor_msg_make_notif_tq as usize);
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE16MainActorMessageP04makeF0yxSgAC12NotificationVFZTq", t.main_actor_msg_make_msg_tq as usize);
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE16MainActorMessagePACE4nameSo0A4NameavgZ", crate::swift_entry_addr!(obuntu_aot_msg_default_name));
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE16MainActorMessagePACE16makeNotificationyAC0H0VxFZ", crate::swift_entry_addr!(obuntu_aot_msg_default_make_notif));
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE16MainActorMessagePACE04makeF0yxSgAC12NotificationVFZ", crate::swift_entry_addr!(obuntu_aot_msg_default_make_msg));

    // BaseMessageIdentifier
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE21BaseMessageIdentifierVMn", t.base_msg_id_desc as usize);
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE21BaseMessageIdentifierVy_xGAbCE0eF0ACMc", t.base_msg_id_mc as usize);
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE21BaseMessageIdentifierVAEy_xGycAbCE05AsyncE0RzlufC", crate::swift_entry_addr!(obuntu_aot_base_msg_id_init));
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE21BaseMessageIdentifierVAEy_xGycAbCE09MainActorE0RzlufC", crate::swift_entry_addr!(obuntu_aot_base_msg_id_init));

    // Built-in message structs
    syms.insert("_$sSo13NSFileManagerC10FoundationE32UbiquityIdentityDidChangeMessageVMa", ma_ubiquity as *const () as usize);
    syms.insert("_$sSo13NSFileManagerC10FoundationE32UbiquityIdentityDidChangeMessageVMn", t.ubiquity_desc as usize);
    syms.insert("_$sSo13NSFileManagerC10FoundationE32UbiquityIdentityDidChangeMessageVSo20NSNotificationCenterCACE09MainActorH0ACWP", t.ubiquity_wp as usize);

    syms.insert("_$sSo14NSUserDefaultsC10FoundationE16DidChangeMessageVMa", ma_defaults as *const () as usize);
    syms.insert("_$sSo14NSUserDefaultsC10FoundationE16DidChangeMessageVMn", t.defaults_desc as usize);
    syms.insert("_$sSo14NSUserDefaultsC10FoundationE16DidChangeMessageVSo20NSNotificationCenterCACE05AsyncF0ACWP", t.defaults_wp as usize);

    syms.insert("_$sSo15NSMetadataQueryC10FoundationE25DidFinishGatheringMessageVMa", ma_metadata_query as *const () as usize);
    syms.insert("_$sSo15NSMetadataQueryC10FoundationE25DidFinishGatheringMessageVMn", t.metadata_query_desc as usize);
    syms.insert("_$sSo15NSMetadataQueryC10FoundationE25DidFinishGatheringMessageVSo20NSNotificationCenterCACE05AsyncG0ACWP", t.metadata_query_wp as usize);

    // addObserver / removeObserver / post
    for sym in [
        "_$sSo20NSNotificationCenterC10FoundationE11addObserver2of3for5usingAbCE16ObservationTokenV7SubjectQy__xyq_ScMYcctAbCE17MessageIdentifierRzAbCE09MainActorL0R_0L4TypeQzRs_AKRLCr0_lF",
        "_$sSo20NSNotificationCenterC10FoundationE11addObserver2of3for5usingAbCE16ObservationTokenV7SubjectQy__xyq_YaYbctAbCE17MessageIdentifierRzAbCE05AsyncL0R_0L4TypeQzRs_AKRLCr0_lF",
        "_$sSo20NSNotificationCenterC10FoundationE11addObserver2of3for5usingAbCE16ObservationTokenV7SubjectQy_m_xyq_ScMYcctAbCE17MessageIdentifierRzAbCE09MainActorL0R_0L4TypeQzRs_r0_lF",
        "_$sSo20NSNotificationCenterC10FoundationE11addObserver2of3for5usingAbCE16ObservationTokenV7SubjectQzSg_xmyxScMYcctAbCE16MainActorMessageRzAKRLClF",
    ] {
        syms.insert(sym, crate::swift_entry_addr!(obuntu_aot_notif_add_observer_token));
    }
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE14removeObserveryyAbCE16ObservationTokenVF", crate::swift_entry_addr!(obuntu_aot_notif_remove_observer_token));
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE4post_7subjectyx_7SubjectQztAbCE16MainActorMessageRzAGRLClF", crate::swift_entry_addr!(obuntu_aot_notif_post_message));

    // Notifications AsyncSequence
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE13NotificationsCMa", ma_notifications as *const () as usize);
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE13NotificationsCMn", t.notifications_desc as usize);
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE13NotificationsCSciACMc", t.notifications_seq_mc as usize);
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE13NotificationsC8IteratorVMa", ma_notifications_iter as *const () as usize);
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE13NotificationsC8IteratorVMn", t.notifications_iter_desc as usize);
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE13NotificationsC8IteratorVScIACMc", t.notifications_iter_mc as usize);
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE13notifications5named6objectAbCE13NotificationsCSo0A4Namea_yXlSgtF", crate::swift_entry_addr!(obuntu_aot_notifications_for_name));
    syms.insert("_$sSo20NSNotificationCenterC10FoundationE13NotificationsC17makeAsyncIteratorAE0G0VyF", crate::swift_entry_addr!(obuntu_aot_notifications_make_iter));

    // Common Foundation resilient types
    syms.insert("_$s10Foundation10POSIXErrorVMa", ma_posix_err as *const () as usize);
    syms.insert("_$s10Foundation10POSIXErrorVMn", t.posix_err_desc as usize);
    syms.insert("_$s10Foundation10POSIXErrorVN", t.posix_err_meta as usize);
    syms.insert("_$s10Foundation8URLErrorVMa", ma_url_err as *const () as usize);
    syms.insert("_$s10Foundation8URLErrorVMn", t.url_err_desc as usize);
    syms.insert("_$s10Foundation8URLErrorVN", t.url_err_meta as usize);
    syms.insert("_$s10Foundation8URLErrorV4CodeVMa", ma_url_err_code as *const () as usize);
    syms.insert("_$s10Foundation8URLErrorV4CodeVMn", t.url_err_code_desc as usize);
    syms.insert("_$s10Foundation8URLErrorV4CodeVN", t.url_err_code_meta as usize);
    syms.insert("_$s10Foundation15AffineTransformVMa", ma_affine as *const () as usize);
    syms.insert("_$s10Foundation15AffineTransformVMn", t.affine_desc as usize);
    syms.insert("_$s10Foundation15AffineTransformVN", t.affine_meta as usize);
    syms.insert("_$s10Foundation23LocalizedStringResourceVMa", ma_loc_str_res as *const () as usize);
    syms.insert("_$s10Foundation23LocalizedStringResourceVMn", t.loc_str_res_desc as usize);
    syms.insert("_$s10Foundation23LocalizedStringResourceVN", t.loc_str_res_meta as usize);
    syms.insert("_$s10Foundation23LocalizedStringResourceV17BundleDescriptionOMa", ma_loc_str_bundle as *const () as usize);
    syms.insert("_$s10Foundation23LocalizedStringResourceV17BundleDescriptionOMn", t.loc_str_bundle_desc as usize);
    syms.insert("_$s10Foundation23LocalizedStringResourceV13stringLiteralACSS_tcfC", crate::swift_entry_addr!(obuntu_aot_loc_str_init));
    syms.insert("_$s10Foundation23LocalizedStringResourceV_5table6locale6bundle7commentACSSAAE17LocalizationValueV_SSSgAA6LocaleVAC17BundleDescriptionOs06StaticC0VSgtcfC", crate::swift_entry_addr!(obuntu_aot_loc_str_init_lv));
    syms.insert("_$s10Foundation23LocalizedStringResourceV_12defaultValue5table6locale6bundle7commentACs06StaticC0V_SSAAE012LocalizationF0VSSSgAA6LocaleVAC17BundleDescriptionOAJSgtcfC", crate::swift_entry_addr!(obuntu_aot_loc_str_init_key_dv));
    syms.insert("_$s10Foundation23LocalizedStringResourceV6localeAA6LocaleVvs", crate::swift_entry_addr!(obuntu_aot_loc_str_set_locale));
    syms.insert("_$sSS10FoundationE9localizedSSAA23LocalizedStringResourceV_tcfC", crate::swift_entry_addr!(obuntu_aot_string_init_loc_res));

    for &(sym, tag) in &[
        ("_$s10Foundation23LocalizedStringResourceV17BundleDescriptionO4mainyA2EmFWC", 0u32),
        ("_$s10Foundation23LocalizedStringResourceV17BundleDescriptionO5atURLyAeA0H0VcAEmFWC", 1),
        ("_$s10Foundation23LocalizedStringResourceV17BundleDescriptionO8forClassyAEyXlXpcAEmFWC", 2),
        ("_$s10Foundation8CalendarV10IdentifierO9gregorianyA2EmFWC", 0),
        ("_$s10Foundation20ByteCountFormatStyleV0E0O4fileyA2EmFWC", 0),
        ("_$s10Foundation20ByteCountFormatStyleV0E0O6binaryyA2EmFWC", 1),
        ("_$s10Foundation16AttributedStringV22MarkdownParsingOptionsV13FailurePolicyO10throwErroryA2GmFWC", 0),
        ("_$s10Foundation16AttributedStringV22MarkdownParsingOptionsV17InterpretedSyntaxO4fullyA2GmFWC", 0),
        ("_$s10Foundation4DateV18ISO8601FormatStyleV0B13TimeSeparatorO8standardyA2GmFWC", 0),
        ("_$s10Foundation4DateV18ISO8601FormatStyleV0B13TimeSeparatorO5spaceyA2GmFWC", 1),
        ("_$s10Foundation4DateV18ISO8601FormatStyleV0B9SeparatorO4dashyA2GmFWC", 0),
        ("_$s10Foundation4DateV18ISO8601FormatStyleV13TimeSeparatorO5colonyA2GmFWC", 0),
        ("_$s10Foundation4DateV18ISO8601FormatStyleV17TimeZoneSeparatorO7omittedyA2GmFWC", 0),
        ("_$s10Foundation15ListFormatStyleV0B4TypeO3andyAEyxq__GAGmAA0cD0RzSTR_7ElementQy_0C5InputRtzSS0C6OutputRtzr0_lFWC", 0),
        ("_$s10Foundation15ListFormatStyleV5WidthO8standardyAEyxq__GAGmAA0cD0RzSTR_7ElementQy_0C5InputRtzSS0C6OutputRtzr0_lFWC", 0),
        ("_$s10Foundation15ListFormatStyleV5WidthO5shortyAEyxq__GAGmAA0cD0RzSTR_7ElementQy_0C5InputRtzSS0C6OutputRtzr0_lFWC", 1),
        ("_$s10Foundation15ListFormatStyleV5WidthO6narrowyAEyxq__GAGmAA0cD0RzSTR_7ElementQy_0C5InputRtzSS0C6OutputRtzr0_lFWC", 2),
        ("_$s12CoreGraphics14CGPathFillRuleO7windingyA2CmFWC", 0),
    ] {
        syms.insert(sym, Box::leak(Box::new(tag)) as *const u32 as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observation_tokens_are_unique_and_equatable() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        let add = syms["_$sSo20NSNotificationCenterC10FoundationE11addObserver2of3for5usingAbCE16ObservationTokenV7SubjectQzSg_xmyxScMYcctAbCE16MainActorMessageRzAKRLClF"] as u64;
        let (mut t1, mut t2) = (0u64, 0u64);
        call(add, 0, &raw mut t1 as u64, &[]);
        call(add, 0, &raw mut t2 as u64, &[]);
        assert_ne!(t1, 0);
        assert_ne!(t1, t2);
        let eq = syms["_$sSo20NSNotificationCenterC10FoundationE16ObservationTokenVSQACMc"];
        assert_ne!(eq, 0);
    }
}
