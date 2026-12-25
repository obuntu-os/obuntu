//! StoreKit 2 & `_StoreKit_SwiftUI` Swift ABI metadata and entrypoints.
//!
//! Provides canonical nominal type descriptors, metadata accessors, and enum case tags for
//! `StoreKit.Product`, `StoreKit.Product.SubscriptionInfo`, `StoreKit.Transaction`,
//! `StoreKit.AppStore`, `StoreKit.AppTransaction`, `StoreKit.VerificationResult`,
//! `StoreKit.Product.TaskState`, and `StoreKit.Product.CollectionTaskState`.

use crate::metadata::{
    alloc_nominal_descriptor, intern_mangled_type, register_nominal_metadata, MetadataResponse,
    KIND_ENUM, KIND_STRUCT,
};
use crate::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

struct StoreKitTypes {
    product: (usize, usize),
    sub_info: (usize, usize),
    transaction: (usize, usize),
    app_store: (usize, usize),
    app_tx: (usize, usize),
    task_state: (usize, usize),
    collection_task_state: (usize, usize),
}

fn make_type(mangled: &'static str, name: &'static str, kind: usize, flags: u32, size: usize) -> (usize, usize) {
    let desc = alloc_nominal_descriptor(flags, name) as *const c_void;
    let (meta, _) = intern_mangled_type(mangled, kind, size, 8.min(size.max(1)), desc);
    register_nominal_metadata(mangled, desc, meta);
    (meta as usize, desc as usize)
}

fn types() -> &'static StoreKitTypes {
    static T: OnceLock<StoreKitTypes> = OnceLock::new();
    T.get_or_init(|| StoreKitTypes {
        product: make_type("8StoreKit7ProductV", "Product", KIND_STRUCT, 0x51, 32),
        sub_info: make_type("8StoreKit7ProductV16SubscriptionInfoV", "SubscriptionInfo", KIND_STRUCT, 0x51, 24),
        transaction: make_type("8StoreKit11TransactionV", "Transaction", KIND_STRUCT, 0x51, 32),
        app_store: make_type("8StoreKit8AppStoreO", "AppStore", KIND_ENUM, 0x52, 0),
        app_tx: make_type("8StoreKit14AppTransactionV", "AppTransaction", KIND_STRUCT, 0x51, 24),
        task_state: make_type("8StoreKit7ProductV01_aB8_SwiftUIE9TaskStateO", "TaskState", KIND_ENUM, 0x52, 32),
        collection_task_state: make_type(
            "8StoreKit7ProductV01_aB8_SwiftUIE19CollectionTaskStateO",
            "CollectionTaskState",
            KIND_ENUM,
            0x52,
            32,
        ),
    })
}

macro_rules! ma_fn {
    ($fn_name:ident, $field:ident) => {
        extern "C" fn $fn_name(_req: usize) -> MetadataResponse {
            MetadataResponse {
                value: types().$field.0 as *const c_void,
                state: 0,
            }
        }
    };
}

ma_fn!(ma_product, product);
ma_fn!(ma_sub_info, sub_info);
ma_fn!(ma_transaction, transaction);
ma_fn!(ma_app_store, app_store);
ma_fn!(ma_app_tx, app_tx);
ma_fn!(ma_task_state, task_state);
ma_fn!(ma_collection_task_state, collection_task_state);

// `StoreKit.AppStore.canMakePayments: Bool` -> false on Linux
extern "C" fn body_app_store_can_make_payments(f: &mut SwiftFrame) {
    f.ret1(0);
}
crate::swift_entry!(obuntu_aot_sk_can_make_payments, body_app_store_can_make_payments);

// Enum tag constants (`FWC` = enum case tag, 4-byte global)
static TAG_LOADING: u32 = 0;
static TAG_SUCCESS: u32 = 1;
static TAG_FAILURE: u32 = 2;

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let t = types();
    let pairs: &[(&str, &str, &str, (usize, usize), extern "C" fn(usize) -> MetadataResponse)] = &[
        ("_$s8StoreKit7ProductVMa", "_$s8StoreKit7ProductVMn", "_$s8StoreKit7ProductVN", t.product, ma_product),
        (
            "_$s8StoreKit7ProductV16SubscriptionInfoVMa",
            "_$s8StoreKit7ProductV16SubscriptionInfoVMn",
            "_$s8StoreKit7ProductV16SubscriptionInfoVN",
            t.sub_info,
            ma_sub_info,
        ),
        ("_$s8StoreKit11TransactionVMa", "_$s8StoreKit11TransactionVMn", "_$s8StoreKit11TransactionVN", t.transaction, ma_transaction),
        ("_$s8StoreKit8AppStoreOMa", "_$s8StoreKit8AppStoreOMn", "_$s8StoreKit8AppStoreON", t.app_store, ma_app_store),
        ("_$s8StoreKit14AppTransactionVMa", "_$s8StoreKit14AppTransactionVMn", "_$s8StoreKit14AppTransactionVN", t.app_tx, ma_app_tx),
        (
            "_$s8StoreKit7ProductV01_aB8_SwiftUIE9TaskStateOMa",
            "_$s8StoreKit7ProductV01_aB8_SwiftUIE9TaskStateOMn",
            "_$s8StoreKit7ProductV01_aB8_SwiftUIE9TaskStateON",
            t.task_state,
            ma_task_state,
        ),
        (
            "_$s8StoreKit7ProductV01_aB8_SwiftUIE19CollectionTaskStateOMa",
            "_$s8StoreKit7ProductV01_aB8_SwiftUIE19CollectionTaskStateOMn",
            "_$s8StoreKit7ProductV01_aB8_SwiftUIE19CollectionTaskStateON",
            t.collection_task_state,
            ma_collection_task_state,
        ),
    ];
    for &(ma_sym, mn_sym, n_sym, (meta, desc), ma_ptr) in pairs {
        syms.insert(ma_sym, ma_ptr as *const () as usize);
        syms.insert(mn_sym, desc);
        syms.insert(n_sym, meta);
    }

    syms.insert(
        "_$s8StoreKit8AppStoreO15canMakePaymentsSbvgZ",
        crate::swift_entry_addr!(obuntu_aot_sk_can_make_payments),
    );
    syms.insert(
        "_$s8StoreKit7ProductV01_aB8_SwiftUIE9TaskStateO7loadingyA2FmFWC",
        (&TAG_LOADING as *const u32) as usize,
    );
    syms.insert(
        "_$s8StoreKit7ProductV01_aB8_SwiftUIE9TaskStateO7successyAfCcAFmFWC",
        (&TAG_SUCCESS as *const u32) as usize,
    );
    syms.insert(
        "_$s8StoreKit7ProductV01_aB8_SwiftUIE9TaskStateO7failureyAFs5Error_pcAFmFWC",
        (&TAG_FAILURE as *const u32) as usize,
    );
    syms.insert(
        "_$s8StoreKit7ProductV01_aB8_SwiftUIE19CollectionTaskStateO7loadingyA2FmFWC",
        (&TAG_LOADING as *const u32) as usize,
    );
    syms.insert(
        "_$s8StoreKit7ProductV01_aB8_SwiftUIE19CollectionTaskStateO7successyAFSayACG_SaySSGtcAFmFWC",
        (&TAG_SUCCESS as *const u32) as usize,
    );
    syms.insert(
        "_$s8StoreKit7ProductV01_aB8_SwiftUIE19CollectionTaskStateO7failureyAFs5Error_pcAFmFWC",
        (&TAG_FAILURE as *const u32) as usize,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storekit2_metadata_and_enum_tags_resolve() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        assert!(syms.contains_key("_$s8StoreKit7ProductVMa"));
        assert!(syms.contains_key("_$s8StoreKit7ProductV01_aB8_SwiftUIE19CollectionTaskStateOMa"));
        assert!(syms.contains_key("_$s8StoreKit8AppStoreO15canMakePaymentsSbvgZ"));
        let r = ma_product(0);
        assert!(!r.value.is_null());
        assert_eq!(r.state, 0);
    }
}
