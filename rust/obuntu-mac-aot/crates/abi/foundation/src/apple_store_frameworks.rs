//! Linux-native Objective-C ABI implementations for Apple Store, Commerce, Account, Auth,
//! Media Services, CloudKit, and Safari/Authentication Services frameworks:
//!
//! - **StoreKit** (`SKPaymentQueue`, `SKProductsRequest`, `SKProductsResponse`, `SKProduct`,
//!   `SKPayment`, `SKMutablePayment`, `SKPaymentTransaction`, `SKReceiptRefreshRequest`,
//!   `SKStoreReviewController`, `SKStorefront`, `SKRequest`)
//! - **Accounts** (`ACAccountStore`, `ACAccount`, `ACAccountType`, `ACAccountCredential`)
//! - **AuthKit** (`AKAccountManager`, `AKDevice`, `AKAppleIDSession`,
//!   `AKAppleIDAuthenticationContext`, `AKAppleIDAuthenticationController`,
//!   `AKAuthorizationController`, `AKAnisetteProvisioningController`)
//! - **AppleMediaServices** (`AMSBag`, `AMSBagKeySet`, `AMSBagValue`, `AMSProcessInfo`,
//!   `AMSURLSession`, `AMSURLRequestEncoder`, `AMSMediaTask`, `AMSMediaTokenService`,
//!   `AMSPurchase`, `AMSPurchaseTask`, `AMSDialogRequest`, `AMSUserAgent`, `AMSDevice`,
//!   `AMSPromise`, `AMSLazyPromise`, `AMSMutablePromise`)
//! - **CommerceKit** (`CKAccountStore`, `CKStoreAccount`, `CKStoreClient`, `CKSoftwareMap`,
//!   `CKSoftwareProduct`, `CKPurchaseController`, `CKDownloadQueue`, `CKUpdateController`)
//! - **CloudKit** (`CKContainer`, `CKDatabase`, `CKRecord`, `CKRecordID`, `CKRecordZone`,
//!   `CKRecordZoneID`, `CKQuery`, `CKOperation`, `CKFetchRecordsOperation`,
//!   `CKModifyRecordsOperation`, `CKQueryOperation`, `CKSubscription`)
//! - **SafariServices & AuthenticationServices** (`SFSafariApplication`,
//!   `SFSafariExtensionManager`, `SFContentBlockerManager`, `ASWebAuthenticationSession`)

use crate::collections::{nsarray_from_vec, nsarray_to_vec, nsdict_from_pairs};
use crate::payload::{self, alloc_with_payload, payload_init_if_null, payload_mut, payload_ref};
use crate::strings::{nsstring_from_str, nsstring_to_string};
use crate::support::{call, class, send, Held, Id, Sel};
use obuntu_abi_objc::runtime::{objc_release, objc_retain, ObjcClass};
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

fn define<T: 'static>(name: &str, parent: &str) -> Id {
    payload::define_class::<T>(name, payload::get_class(parent)) as Id
}

unsafe fn payload_mut_or_init<'a, T: Default + 'static>(obj: Id) -> Option<&'a mut T> {
    unsafe {
        if payload_ref::<T>(obj).is_none() {
            let _ = payload_init_if_null::<T>(obj);
        }
        payload_mut::<T>(obj)
    }
}

fn make_instance<T: 'static>(cls: *const ObjcClass, val: T) -> Id {
    alloc_with_payload(cls, val)
}

fn add(cls: Id, sel: &str, imp: *const c_void) {
    payload::add_method(cls as *mut ObjcClass, sel, imp);
}

fn add_class(cls: Id, sel: &str, imp: *const c_void) {
    payload::add_class_method(cls as *mut ObjcClass, sel, imp);
}

fn invoke_block_1(blk: Id, a: usize) {
    call(blk, &[a as u64]);
}

fn invoke_block_2(blk: Id, a: usize, b: usize) {
    call(blk, &[a as u64, b as u64]);
}

fn arr_from_slice(items: &[Id]) -> Id {
    nsarray_from_vec(items.to_vec())
}

fn arr_to_vec(arr: Id) -> Vec<Id> {
    nsarray_to_vec(arr).unwrap_or_default()
}

fn make_nserror(domain: &str, code: isize, desc: &str) -> Id {
    let dom = nsstring_from_str(domain);
    let key = nsstring_from_str("NSLocalizedDescription");
    let val = nsstring_from_str(desc);
    let info = nsdict_from_pairs(vec![(key, val)]);
    let err = send(
        class("NSError"),
        "errorWithDomain:code:userInfo:",
        &[dom as usize, code as usize, info as usize],
    );
    objc_release(dom);
    objc_release(key);
    objc_release(val);
    objc_release(info);
    err
}

fn host_country_code() -> String {
    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(v) = std::env::var(var) {
            let trimmed = v.split('.').next().unwrap_or(&v);
            if let Some((_, country)) = trimmed.split_once('_') {
                let c = country.trim();
                if c.len() == 2 {
                    return match c.to_ascii_uppercase().as_str() {
                        "GB" | "UK" => "GBR".to_owned(),
                        "US" => "USA".to_owned(),
                        "CA" => "CAN".to_owned(),
                        "DE" => "DEU".to_owned(),
                        "FR" => "FRA".to_owned(),
                        "JP" => "JPN".to_owned(),
                        "AU" => "AUS".to_owned(),
                        other => other.to_owned(),
                    };
                }
            }
        }
    }
    "USA".to_owned()
}

extern "C-unwind" fn ret_self(obj: Id, _sel: Sel) -> Id {
    obj
}
extern "C-unwind" fn ret_nil(_obj: Id, _sel: Sel) -> Id {
    std::ptr::null_mut()
}
extern "C-unwind" fn ret_zero(_obj: Id, _sel: Sel) -> usize {
    0
}
extern "C-unwind" fn ret_one(_obj: Id, _sel: Sel) -> usize {
    1
}
extern "C-unwind" fn ret_empty_array(_obj: Id, _sel: Sel) -> Id {
    arr_from_slice(&[])
}
extern "C-unwind" fn ret_empty_dict(_obj: Id, _sel: Sel) -> Id {
    nsdict_from_pairs(Vec::new())
}
extern "C-unwind" fn noop_1(_obj: Id, _sel: Sel, _a: usize) {}

// ============================================================================
// StoreKit (v1)
// ============================================================================

struct SkPaymentQueueData {
    observers: Vec<usize>,
    transactions: Vec<Held>,
    storefront: Held,
}

impl Default for SkPaymentQueueData {
    fn default() -> Self {
        Self {
            observers: Vec::new(),
            transactions: Vec::new(),
            storefront: Held::none(),
        }
    }
}

struct SkStorefrontData {
    country_code: String,
    identifier: String,
}

impl Default for SkStorefrontData {
    fn default() -> Self {
        Self {
            country_code: host_country_code(),
            identifier: "143441".to_owned(),
        }
    }
}

struct SkProductsRequestData {
    product_ids: Vec<String>,
    delegate: usize,
}

impl Default for SkProductsRequestData {
    fn default() -> Self {
        Self {
            product_ids: Vec::new(),
            delegate: 0,
        }
    }
}

struct SkProductsResponseData {
    products: Vec<Held>,
    invalid_ids: Vec<String>,
}

impl Default for SkProductsResponseData {
    fn default() -> Self {
        Self {
            products: Vec::new(),
            invalid_ids: Vec::new(),
        }
    }
}

struct SkPaymentData {
    product_id: String,
    quantity: isize,
    app_username: Option<String>,
}

impl Default for SkPaymentData {
    fn default() -> Self {
        Self {
            product_id: String::new(),
            quantity: 1,
            app_username: None,
        }
    }
}

extern "C-unwind" fn sk_default_queue(_cls: Id, _sel: Sel) -> Id {
    static Q: OnceLock<usize> = OnceLock::new();
    *Q.get_or_init(|| {
        let sf = make_instance::<SkStorefrontData>(payload::get_class("SKStorefront"), SkStorefrontData::default());
        let q = make_instance::<SkPaymentQueueData>(
            payload::get_class("SKPaymentQueue"),
            SkPaymentQueueData {
                observers: Vec::new(),
                transactions: Vec::new(),
                storefront: Held::new(sf),
            },
        );
        objc_release(sf);
        q as usize
    }) as Id
}

extern "C-unwind" fn sk_queue_add_observer(obj: Id, _sel: Sel, obs: Id) {
    if obs.is_null() {
        return;
    }
    if let Some(d) = unsafe { payload_mut_or_init::<SkPaymentQueueData>(obj) } {
        if !d.observers.contains(&(obs as usize)) {
            d.observers.push(obs as usize);
        }
    }
}

extern "C-unwind" fn sk_queue_remove_observer(obj: Id, _sel: Sel, obs: Id) {
    if let Some(d) = unsafe { payload_mut_or_init::<SkPaymentQueueData>(obj) } {
        d.observers.retain(|&x| x != obs as usize);
    }
}

extern "C-unwind" fn sk_queue_transactions(obj: Id, _sel: Sel) -> Id {
    if let Some(d) = unsafe { payload_ref::<SkPaymentQueueData>(obj) } {
        let raw: Vec<Id> = d.transactions.iter().map(|h| h.get()).collect();
        return arr_from_slice(&raw);
    }
    arr_from_slice(&[])
}

extern "C-unwind" fn sk_queue_storefront(obj: Id, _sel: Sel) -> Id {
    unsafe { payload_ref::<SkPaymentQueueData>(obj) }
        .map(|d| d.storefront.get())
        .unwrap_or(std::ptr::null_mut())
}

extern "C-unwind" fn sk_queue_restore(obj: Id, _sel: Sel) {
    let observers = unsafe { payload_ref::<SkPaymentQueueData>(obj) }
        .map(|d| d.observers.clone())
        .unwrap_or_default();
    for obs in observers {
        let o = obs as Id;
        let sel = obuntu_abi_objc::selector::intern_sel("paymentQueueRestoreCompletedTransactionsFinished:");
        if (send(o, "respondsToSelector:", &[sel as usize]) as usize & 1) != 0 {
            send(o, "paymentQueueRestoreCompletedTransactionsFinished:", &[obj as usize]);
        }
    }
}

extern "C-unwind" fn sk_storefront_country(obj: Id, _sel: Sel) -> Id {
    let code = unsafe { payload_ref::<SkStorefrontData>(obj) }
        .map(|d| d.country_code.as_str())
        .unwrap_or("USA");
    nsstring_from_str(code)
}

extern "C-unwind" fn sk_storefront_id(obj: Id, _sel: Sel) -> Id {
    let id = unsafe { payload_ref::<SkStorefrontData>(obj) }
        .map(|d| d.identifier.as_str())
        .unwrap_or("143441");
    nsstring_from_str(id)
}

extern "C-unwind" fn sk_prod_req_init(obj: Id, _sel: Sel, ids_set: Id) -> Id {
    let mut ids = Vec::new();
    if !ids_set.is_null() {
        let arr = send(ids_set, "allObjects", &[]);
        for item in arr_to_vec(arr) {
            if let Some(s) = nsstring_to_string(item) {
                ids.push(s);
            }
        }
    }
    if let Some(d) = unsafe { payload_mut_or_init::<SkProductsRequestData>(obj) } {
        d.product_ids = ids;
    }
    obj
}

extern "C-unwind" fn sk_prod_req_set_delegate(obj: Id, _sel: Sel, del: Id) {
    if let Some(d) = unsafe { payload_mut_or_init::<SkProductsRequestData>(obj) } {
        d.delegate = del as usize;
    }
}

extern "C-unwind" fn sk_prod_req_delegate(obj: Id, _sel: Sel) -> Id {
    unsafe { payload_ref::<SkProductsRequestData>(obj) }
        .map(|d| d.delegate as Id)
        .unwrap_or(std::ptr::null_mut())
}

extern "C-unwind" fn sk_prod_req_start(obj: Id, _sel: Sel) {
    let (delegate, ids) = match unsafe { payload_ref::<SkProductsRequestData>(obj) } {
        Some(d) => (d.delegate as Id, d.product_ids.clone()),
        None => return,
    };
    if delegate.is_null() {
        return;
    }
    let resp = make_instance::<SkProductsResponseData>(
        payload::get_class("SKProductsResponse"),
        SkProductsResponseData {
            products: Vec::new(),
            invalid_ids: ids,
        },
    );
    let sel_resp = obuntu_abi_objc::selector::intern_sel("productsRequest:didReceiveResponse:");
    if (send(delegate, "respondsToSelector:", &[sel_resp as usize]) as usize & 1) != 0 {
        send(delegate, "productsRequest:didReceiveResponse:", &[obj as usize, resp as usize]);
    }
    let sel_fin = obuntu_abi_objc::selector::intern_sel("requestDidFinish:");
    if (send(delegate, "respondsToSelector:", &[sel_fin as usize]) as usize & 1) != 0 {
        send(delegate, "requestDidFinish:", &[obj as usize]);
    }
    objc_release(resp);
}

extern "C-unwind" fn sk_prod_resp_products(obj: Id, _sel: Sel) -> Id {
    if let Some(d) = unsafe { payload_ref::<SkProductsResponseData>(obj) } {
        let raw: Vec<Id> = d.products.iter().map(|h| h.get()).collect();
        return arr_from_slice(&raw);
    }
    arr_from_slice(&[])
}

extern "C-unwind" fn sk_prod_resp_invalid(obj: Id, _sel: Sel) -> Id {
    if let Some(d) = unsafe { payload_ref::<SkProductsResponseData>(obj) } {
        let strs: Vec<Id> = d.invalid_ids.iter().map(|s| nsstring_from_str(s)).collect();
        let arr = arr_from_slice(&strs);
        for s in strs {
            objc_release(s);
        }
        return arr;
    }
    arr_from_slice(&[])
}

extern "C-unwind" fn sk_payment_with_product(cls: Id, _sel: Sel, product: Id) -> Id {
    let pid = if !product.is_null() {
        nsstring_to_string(send(product, "productIdentifier", &[])).unwrap_or_default()
    } else {
        String::new()
    };
    make_instance::<SkPaymentData>(
        cls as *const _,
        SkPaymentData {
            product_id: pid,
            quantity: 1,
            app_username: None,
        },
    )
}

extern "C-unwind" fn sk_payment_pid(obj: Id, _sel: Sel) -> Id {
    let s = unsafe { payload_ref::<SkPaymentData>(obj) }
        .map(|d| d.product_id.as_str())
        .unwrap_or("");
    nsstring_from_str(s)
}

extern "C-unwind" fn sk_payment_qty(obj: Id, _sel: Sel) -> isize {
    unsafe { payload_ref::<SkPaymentData>(obj) }.map(|d| d.quantity).unwrap_or(1)
}

extern "C-unwind" fn sk_payment_set_qty(obj: Id, _sel: Sel, qty: isize) {
    if let Some(d) = unsafe { payload_mut_or_init::<SkPaymentData>(obj) } {
        d.quantity = qty;
    }
}

extern "C-unwind" fn sk_payment_username(obj: Id, _sel: Sel) -> Id {
    unsafe { payload_ref::<SkPaymentData>(obj) }
        .and_then(|d| d.app_username.as_deref())
        .map(nsstring_from_str)
        .unwrap_or(std::ptr::null_mut())
}

extern "C-unwind" fn sk_payment_set_username(obj: Id, _sel: Sel, name: Id) {
    if let Some(d) = unsafe { payload_mut_or_init::<SkPaymentData>(obj) } {
        d.app_username = nsstring_to_string(name);
    }
}

// ============================================================================
// Accounts.framework (ACAccountStore / ACAccount / ACAccountType)
// ============================================================================

struct AcAccountTypeData {
    identifier: String,
    description: String,
}

impl Default for AcAccountTypeData {
    fn default() -> Self {
        Self {
            identifier: "com.apple.account.AppleAccount".to_owned(),
            description: "Apple Account".to_owned(),
        }
    }
}

struct AcAccountData {
    identifier: String,
    username: String,
    account_type: Held,
    properties: HashMap<String, Held>,
}

impl Default for AcAccountData {
    fn default() -> Self {
        Self {
            identifier: String::new(),
            username: String::new(),
            account_type: Held::none(),
            properties: HashMap::new(),
        }
    }
}

struct AcAccountStoreData {
    accounts: Mutex<Vec<Held>>,
}

impl Default for AcAccountStoreData {
    fn default() -> Self {
        Self {
            accounts: Mutex::new(Vec::new()),
        }
    }
}

extern "C-unwind" fn ac_store_default(_cls: Id, _sel: Sel) -> Id {
    static STORE: OnceLock<usize> = OnceLock::new();
    *STORE.get_or_init(|| {
        make_instance::<AcAccountStoreData>(payload::get_class("ACAccountStore"), AcAccountStoreData::default()) as usize
    }) as Id
}

extern "C-unwind" fn ac_store_accounts(obj: Id, _sel: Sel) -> Id {
    if let Some(d) = unsafe { payload_ref::<AcAccountStoreData>(obj) } {
        let guard = d.accounts.lock().unwrap();
        let raw: Vec<Id> = guard.iter().map(|h| h.get()).collect();
        return arr_from_slice(&raw);
    }
    arr_from_slice(&[])
}

extern "C-unwind" fn ac_store_type_with_id(_obj: Id, _sel: Sel, ident: Id) -> Id {
    let id_str = nsstring_to_string(ident).unwrap_or_else(|| "com.apple.account.AppleAccount".to_owned());
    let desc = match id_str.as_str() {
        "com.apple.account.AppleAccount" => "Apple Account".to_owned(),
        "com.apple.account.iTunesStore" => "Media & Purchases".to_owned(),
        "com.apple.account.IdentityServices" => "Identity Services".to_owned(),
        other => other.to_owned(),
    };
    make_instance::<AcAccountTypeData>(
        payload::get_class("ACAccountType"),
        AcAccountTypeData {
            identifier: id_str,
            description: desc,
        },
    )
}

extern "C-unwind" fn ac_store_accounts_for_type(obj: Id, _sel: Sel, acct_type: Id) -> Id {
    let wanted = if !acct_type.is_null() {
        nsstring_to_string(send(acct_type, "identifier", &[])).unwrap_or_default()
    } else {
        String::new()
    };
    if let Some(d) = unsafe { payload_ref::<AcAccountStoreData>(obj) } {
        let guard = d.accounts.lock().unwrap();
        let raw: Vec<Id> = guard
            .iter()
            .filter(|h| {
                if wanted.is_empty() {
                    return true;
                }
                let t = send(h.get(), "accountType", &[]);
                nsstring_to_string(send(t, "identifier", &[])).as_deref() == Some(wanted.as_str())
            })
            .map(|h| h.get())
            .collect();
        return arr_from_slice(&raw);
    }
    arr_from_slice(&[])
}

extern "C-unwind" fn ac_store_save(obj: Id, _sel: Sel, account: Id, completion: Id) {
    if !account.is_null() {
        if let Some(d) = unsafe { payload_ref::<AcAccountStoreData>(obj) } {
            d.accounts.lock().unwrap().push(Held::new(account));
        }
    }
    if !completion.is_null() {
        invoke_block_2(completion, 1, 0);
    }
}

extern "C-unwind" fn ac_store_remove(obj: Id, _sel: Sel, account: Id, completion: Id) {
    if !account.is_null() {
        if let Some(d) = unsafe { payload_ref::<AcAccountStoreData>(obj) } {
            d.accounts.lock().unwrap().retain(|h| h.get() != account);
        }
    }
    if !completion.is_null() {
        invoke_block_2(completion, 1, 0);
    }
}

extern "C-unwind" fn ac_type_id(obj: Id, _sel: Sel) -> Id {
    let s = unsafe { payload_ref::<AcAccountTypeData>(obj) }
        .map(|d| d.identifier.as_str())
        .unwrap_or("");
    nsstring_from_str(s)
}

extern "C-unwind" fn ac_type_desc(obj: Id, _sel: Sel) -> Id {
    let s = unsafe { payload_ref::<AcAccountTypeData>(obj) }
        .map(|d| d.description.as_str())
        .unwrap_or("");
    nsstring_from_str(s)
}

extern "C-unwind" fn ac_account_init_with_type(obj: Id, _sel: Sel, acct_type: Id) -> Id {
    if let Some(d) = unsafe { payload_mut_or_init::<AcAccountData>(obj) } {
        d.account_type = Held::new(acct_type);
        d.identifier = format!("obuntu-ac-{:x}", obj as usize);
    }
    obj
}

extern "C-unwind" fn ac_account_type(obj: Id, _sel: Sel) -> Id {
    unsafe { payload_ref::<AcAccountData>(obj) }
        .map(|d| d.account_type.get())
        .unwrap_or(std::ptr::null_mut())
}

extern "C-unwind" fn ac_account_username(obj: Id, _sel: Sel) -> Id {
    let s = unsafe { payload_ref::<AcAccountData>(obj) }
        .map(|d| d.username.as_str())
        .unwrap_or("");
    nsstring_from_str(s)
}

extern "C-unwind" fn ac_account_set_username(obj: Id, _sel: Sel, u: Id) {
    if let Some(d) = unsafe { payload_mut_or_init::<AcAccountData>(obj) } {
        d.username = nsstring_to_string(u).unwrap_or_default();
    }
}

extern "C-unwind" fn ac_account_id(obj: Id, _sel: Sel) -> Id {
    let s = unsafe { payload_ref::<AcAccountData>(obj) }
        .map(|d| d.identifier.as_str())
        .unwrap_or("");
    nsstring_from_str(s)
}

extern "C-unwind" fn ac_account_prop_for_key(obj: Id, _sel: Sel, key: Id) -> Id {
    let Some(k) = nsstring_to_string(key) else {
        return std::ptr::null_mut();
    };
    unsafe { payload_ref::<AcAccountData>(obj) }
        .and_then(|d| d.properties.get(&k))
        .map(|h| h.get())
        .unwrap_or(std::ptr::null_mut())
}

extern "C-unwind" fn ac_account_set_prop(obj: Id, _sel: Sel, val: Id, key: Id) {
    let Some(k) = nsstring_to_string(key) else {
        return;
    };
    if let Some(d) = unsafe { payload_mut_or_init::<AcAccountData>(obj) } {
        if val.is_null() {
            d.properties.remove(&k);
        } else {
            d.properties.insert(k, Held::new(val));
        }
    }
}

// ============================================================================
// AppleMediaServices (AMSPromise / AMSBag / AMSProcessInfo / AMSUserAgent / AMSDevice)
// ============================================================================

struct AmsPromiseData {
    state: Mutex<(bool, Held, Held)>, // (finished, result, error)
}

impl Default for AmsPromiseData {
    fn default() -> Self {
        Self {
            state: Mutex::new((false, Held::none(), Held::none())),
        }
    }
}

extern "C-unwind" fn ams_promise_with_result(cls: Id, _sel: Sel, result: Id) -> Id {
    make_instance::<AmsPromiseData>(
        cls as *const _,
        AmsPromiseData {
            state: Mutex::new((true, Held::new(result), Held::none())),
        },
    )
}

extern "C-unwind" fn ams_promise_with_error(cls: Id, _sel: Sel, err: Id) -> Id {
    make_instance::<AmsPromiseData>(
        cls as *const _,
        AmsPromiseData {
            state: Mutex::new((true, Held::none(), Held::new(err))),
        },
    )
}

extern "C-unwind" fn ams_promise_finish_result(obj: Id, _sel: Sel, result: Id) -> usize {
    if let Some(d) = unsafe { payload_ref::<AmsPromiseData>(obj) } {
        let mut st = d.state.lock().unwrap();
        if st.0 {
            return 0;
        }
        st.0 = true;
        st.1 = Held::new(result);
        return 1;
    }
    0
}

extern "C-unwind" fn ams_promise_finish_error(obj: Id, _sel: Sel, err: Id) -> usize {
    if let Some(d) = unsafe { payload_ref::<AmsPromiseData>(obj) } {
        let mut st = d.state.lock().unwrap();
        if st.0 {
            return 0;
        }
        st.0 = true;
        st.2 = Held::new(err);
        return 1;
    }
    0
}

extern "C-unwind" fn ams_promise_is_finished(obj: Id, _sel: Sel) -> usize {
    unsafe { payload_ref::<AmsPromiseData>(obj) }
        .map(|d| usize::from(d.state.lock().unwrap().0))
        .unwrap_or(0)
}

extern "C-unwind" fn ams_promise_result_with_error(obj: Id, _sel: Sel, out_err: *mut Id) -> Id {
    if let Some(d) = unsafe { payload_ref::<AmsPromiseData>(obj) } {
        let st = d.state.lock().unwrap();
        if !out_err.is_null() && !st.2.get().is_null() {
            unsafe { *out_err = objc_retain(st.2.get()) };
        }
        return if st.1.get().is_null() {
            std::ptr::null_mut()
        } else {
            objc_retain(st.1.get())
        };
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn ams_promise_add_finish_block(obj: Id, _sel: Sel, block: Id) {
    if block.is_null() {
        return;
    }
    if let Some(d) = unsafe { payload_ref::<AmsPromiseData>(obj) } {
        let (done, res, err) = {
            let st = d.state.lock().unwrap();
            (st.0, st.1.get(), st.2.get())
        };
        if done {
            invoke_block_2(block, res as usize, err as usize);
        }
    }
}

extern "C-unwind" fn ams_promise_add_success_block(obj: Id, _sel: Sel, block: Id) {
    if block.is_null() {
        return;
    }
    if let Some(d) = unsafe { payload_ref::<AmsPromiseData>(obj) } {
        let (done, res) = {
            let st = d.state.lock().unwrap();
            (st.0, st.1.get())
        };
        if done && !res.is_null() {
            invoke_block_1(block, res as usize);
        }
    }
}

extern "C-unwind" fn ams_promise_add_error_block(obj: Id, _sel: Sel, block: Id) {
    if block.is_null() {
        return;
    }
    if let Some(d) = unsafe { payload_ref::<AmsPromiseData>(obj) } {
        let (done, err) = {
            let st = d.state.lock().unwrap();
            (st.0, st.2.get())
        };
        if done && !err.is_null() {
            invoke_block_1(block, err as usize);
        }
    }
}

struct AmsProcessInfoData {
    bundle_id: String,
    bundle_version: String,
    executable_name: String,
}

impl Default for AmsProcessInfoData {
    fn default() -> Self {
        let main = send(class("NSBundle"), "mainBundle", &[]);
        let bid = nsstring_to_string(send(main, "bundleIdentifier", &[]))
            .unwrap_or_else(|| "com.apple.AppStore".to_owned());
        let exec = std::env::current_exe()
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "AppStore".to_owned());
        Self {
            bundle_id: bid,
            bundle_version: "3.0".to_owned(),
            executable_name: exec,
        }
    }
}

extern "C-unwind" fn ams_current_process(_cls: Id, _sel: Sel) -> Id {
    static PROC: OnceLock<usize> = OnceLock::new();
    *PROC.get_or_init(|| {
        make_instance::<AmsProcessInfoData>(payload::get_class("AMSProcessInfo"), AmsProcessInfoData::default()) as usize
    }) as Id
}

extern "C-unwind" fn ams_proc_bundle_id(obj: Id, _sel: Sel) -> Id {
    let s = unsafe { payload_ref::<AmsProcessInfoData>(obj) }
        .map(|d| d.bundle_id.as_str())
        .unwrap_or("com.apple.AppStore");
    nsstring_from_str(s)
}

extern "C-unwind" fn ams_proc_bundle_ver(obj: Id, _sel: Sel) -> Id {
    let s = unsafe { payload_ref::<AmsProcessInfoData>(obj) }
        .map(|d| d.bundle_version.as_str())
        .unwrap_or("3.0");
    nsstring_from_str(s)
}

extern "C-unwind" fn ams_proc_exec_name(obj: Id, _sel: Sel) -> Id {
    let s = unsafe { payload_ref::<AmsProcessInfoData>(obj) }
        .map(|d| d.executable_name.as_str())
        .unwrap_or("AppStore");
    nsstring_from_str(s)
}

struct AmsBagData {
    profile: String,
    profile_version: String,
    values: HashMap<String, String>,
}

impl Default for AmsBagData {
    fn default() -> Self {
        let mut values = HashMap::new();
        values.insert("countryCode".into(), host_country_code());
        values.insert("language-tag".into(), "en-US".into());
        Self {
            profile: "AppStore".into(),
            profile_version: "1".into(),
            values,
        }
    }
}

struct AmsBagValueData {
    value: Held,
}

impl Default for AmsBagValueData {
    fn default() -> Self {
        Self { value: Held::none() }
    }
}

extern "C-unwind" fn ams_bag_for_profile(_cls: Id, _sel: Sel, profile: Id, version: Id) -> Id {
    let mut data = AmsBagData::default();
    if let Some(p) = nsstring_to_string(profile) {
        data.profile = p;
    }
    if let Some(v) = nsstring_to_string(version) {
        data.profile_version = v;
    }
    make_instance::<AmsBagData>(payload::get_class("AMSBag"), data)
}

extern "C-unwind" fn ams_bag_profile(obj: Id, _sel: Sel) -> Id {
    let s = unsafe { payload_ref::<AmsBagData>(obj) }
        .map(|d| d.profile.as_str())
        .unwrap_or("AppStore");
    nsstring_from_str(s)
}

extern "C-unwind" fn ams_bag_version(obj: Id, _sel: Sel) -> Id {
    let s = unsafe { payload_ref::<AmsBagData>(obj) }
        .map(|d| d.profile_version.as_str())
        .unwrap_or("1");
    nsstring_from_str(s)
}

extern "C-unwind" fn ams_bag_lookup(obj: Id, _sel: Sel, key: Id) -> Id {
    let val = nsstring_to_string(key)
        .and_then(|k| unsafe { payload_ref::<AmsBagData>(obj) }.and_then(|d| d.values.get(&k).cloned()))
        .map(|s| nsstring_from_str(&s))
        .unwrap_or(std::ptr::null_mut());
    let bv = make_instance::<AmsBagValueData>(
        payload::get_class("AMSBagValue"),
        AmsBagValueData { value: Held::new(val) },
    );
    if !val.is_null() {
        objc_release(val);
    }
    bv
}

extern "C-unwind" fn ams_bag_value_promise(obj: Id, _sel: Sel) -> Id {
    let v = unsafe { payload_ref::<AmsBagValueData>(obj) }
        .map(|d| d.value.get())
        .unwrap_or(std::ptr::null_mut());
    if !v.is_null() {
        ams_promise_with_result(class("AMSPromise"), obuntu_abi_objc::selector::intern_sel("promiseWithResult:"), v)
    } else {
        let err = make_nserror("AMSErrorDomain", 204, "Bag key not present");
        let p = ams_promise_with_error(class("AMSPromise"), obuntu_abi_objc::selector::intern_sel("promiseWithError:"), err);
        objc_release(err);
        p
    }
}

extern "C-unwind" fn ams_bag_value_sync(obj: Id, _sel: Sel, out_err: *mut Id) -> Id {
    let v = unsafe { payload_ref::<AmsBagValueData>(obj) }
        .map(|d| d.value.get())
        .unwrap_or(std::ptr::null_mut());
    if !v.is_null() {
        return objc_retain(v);
    }
    if !out_err.is_null() {
        unsafe { *out_err = make_nserror("AMSErrorDomain", 204, "Bag key not present") };
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn ams_user_agent(_cls: Id, _sel: Sel, proc_info: Id) -> Id {
    let bid = if !proc_info.is_null() {
        nsstring_to_string(send(proc_info, "bundleIdentifier", &[])).unwrap_or_else(|| "AppStore".into())
    } else {
        "AppStore".into()
    };
    nsstring_from_str(&format!("{bid}/3.0 (Macintosh; OS X 15.0) Obuntu-Mac-AOT/1.0"))
}

extern "C-unwind" fn ams_device_guid(_cls: Id, _sel: Sel) -> Id {
    nsstring_from_str("00000000-0000-4000-8000-0B000000A070")
}

extern "C-unwind" fn ams_device_os(_cls: Id, _sel: Sel) -> Id {
    nsstring_from_str("macOS")
}

extern "C-unwind" fn ams_device_product_type(_cls: Id, _sel: Sel) -> Id {
    nsstring_from_str("MacBookPro18,2")
}

extern "C-unwind" fn ams_url_session_default(_cls: Id, _sel: Sel) -> Id {
    static SESS: OnceLock<usize> = OnceLock::new();
    *SESS.get_or_init(|| make_instance::<()>(payload::get_class("AMSURLSession"), ()) as usize) as Id
}

// ============================================================================
// AuthKit (AKAccountManager / AKDevice / AKAppleIDAuthenticationController)
// ============================================================================

extern "C-unwind" fn ak_shared_instance(cls: Id, _sel: Sel) -> Id {
    static AK: OnceLock<usize> = OnceLock::new();
    *AK.get_or_init(|| make_instance::<()>(cls as *const _, ()) as usize) as Id
}

extern "C-unwind" fn ak_current_device(cls: Id, _sel: Sel) -> Id {
    static DEV: OnceLock<usize> = OnceLock::new();
    *DEV.get_or_init(|| make_instance::<()>(cls as *const _, ()) as usize) as Id
}

extern "C-unwind" fn ak_auth_authenticate(_obj: Id, _sel: Sel, _ctx: Id, completion: Id) {
    if !completion.is_null() {
        let err = make_nserror("AKAuthenticationError", -7005, "Apple ID authentication requires macOS hardware attestation");
        invoke_block_2(completion, 0, err as usize);
        objc_release(err);
    }
}

// ============================================================================
// CommerceKit (CKSoftwareMap / CKSoftwareProduct / CKAccountStore / CKStoreClient)
// ============================================================================

struct CkSoftwareProductData {
    bundle_id: String,
    bundle_version: String,
    bundle_path: String,
    app_name: String,
}

impl Default for CkSoftwareProductData {
    fn default() -> Self {
        Self {
            bundle_id: String::new(),
            bundle_version: "1.0".into(),
            bundle_path: String::new(),
            app_name: String::new(),
        }
    }
}

fn scan_installed_mac_products() -> Vec<CkSoftwareProductData> {
    let mut dirs = Vec::<PathBuf>::new();
    if let Ok(home) = std::env::var("HOME") {
        dirs.push(PathBuf::from(&home).join("Applications").join("Mac"));
        dirs.push(PathBuf::from(&home).join("Applications"));
    }
    let mut out = Vec::new();
    for dir in dirs {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().and_then(|s| s.to_str()) != Some("app") || !p.is_dir() {
                continue;
            }
            let plist_path = p.join("Contents").join("Info.plist");
            let mut bundle_id = String::new();
            let mut bundle_version = "1.0".to_owned();
            let mut app_name = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_owned();
            if let Ok(bytes) = std::fs::read(&plist_path) {
                if let Ok(obuntu_macho::PlistValue::Dict(map)) = obuntu_macho::plist::parse_plist(&bytes) {
                    if let Some(obuntu_macho::PlistValue::String(s)) = map.get("CFBundleIdentifier") {
                        bundle_id = s.clone();
                    }
                    if let Some(obuntu_macho::PlistValue::String(s)) = map
                        .get("CFBundleShortVersionString")
                        .or_else(|| map.get("CFBundleVersion"))
                    {
                        bundle_version = s.clone();
                    }
                    if let Some(obuntu_macho::PlistValue::String(s)) = map
                        .get("CFBundleDisplayName")
                        .or_else(|| map.get("CFBundleName"))
                    {
                        app_name = s.clone();
                    }
                }
            }
            if !bundle_id.is_empty() {
                out.push(CkSoftwareProductData {
                    bundle_id,
                    bundle_version,
                    bundle_path: p.display().to_string(),
                    app_name,
                });
            }
        }
    }
    out
}

extern "C-unwind" fn ck_shared_singleton(cls: Id, _sel: Sel) -> Id {
    static SINGLETONS: OnceLock<Mutex<HashMap<usize, usize>>> = OnceLock::new();
    let mut map = SINGLETONS.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    *map.entry(cls as usize)
        .or_insert_with(|| make_instance::<()>(cls as *const _, ()) as usize) as Id
}

extern "C-unwind" fn ck_sw_map_all_products(_obj: Id, _sel: Sel) -> Id {
    let cls = payload::get_class("CKSoftwareProduct");
    let items: Vec<Id> = scan_installed_mac_products()
        .into_iter()
        .map(|d| make_instance::<CkSoftwareProductData>(cls, d))
        .collect();
    let arr = arr_from_slice(&items);
    for it in items {
        objc_release(it);
    }
    arr
}

extern "C-unwind" fn ck_sw_map_product_for_bid(_obj: Id, _sel: Sel, bid: Id) -> Id {
    let Some(target) = nsstring_to_string(bid) else {
        return std::ptr::null_mut();
    };
    let cls = payload::get_class("CKSoftwareProduct");
    for d in scan_installed_mac_products() {
        if d.bundle_id == target {
            return make_instance::<CkSoftwareProductData>(cls, d);
        }
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn ck_sw_prod_bid(obj: Id, _sel: Sel) -> Id {
    let s = unsafe { payload_ref::<CkSoftwareProductData>(obj) }
        .map(|d| d.bundle_id.as_str())
        .unwrap_or("");
    nsstring_from_str(s)
}

extern "C-unwind" fn ck_sw_prod_ver(obj: Id, _sel: Sel) -> Id {
    let s = unsafe { payload_ref::<CkSoftwareProductData>(obj) }
        .map(|d| d.bundle_version.as_str())
        .unwrap_or("1.0");
    nsstring_from_str(s)
}

extern "C-unwind" fn ck_sw_prod_path(obj: Id, _sel: Sel) -> Id {
    let s = unsafe { payload_ref::<CkSoftwareProductData>(obj) }
        .map(|d| d.bundle_path.as_str())
        .unwrap_or("");
    nsstring_from_str(s)
}

extern "C-unwind" fn ck_sw_prod_name(obj: Id, _sel: Sel) -> Id {
    let s = unsafe { payload_ref::<CkSoftwareProductData>(obj) }
        .map(|d| d.app_name.as_str())
        .unwrap_or("");
    nsstring_from_str(s)
}

// ============================================================================
// CloudKit (CKContainer / CKDatabase / CKRecord / CKRecordID / CKRecordZone / CKQuery)
// ============================================================================

struct CkContainerData {
    identifier: String,
    private_db: Held,
    public_db: Held,
    shared_db: Held,
}

impl Default for CkContainerData {
    fn default() -> Self {
        Self {
            identifier: "iCloud.default".into(),
            private_db: Held::none(),
            public_db: Held::none(),
            shared_db: Held::none(),
        }
    }
}

struct CkRecordIdData {
    record_name: String,
    zone_id: Held,
}

impl Default for CkRecordIdData {
    fn default() -> Self {
        Self {
            record_name: String::new(),
            zone_id: Held::none(),
        }
    }
}

struct CkRecordData {
    record_type: String,
    record_id: Held,
    fields: HashMap<String, Held>,
}

impl Default for CkRecordData {
    fn default() -> Self {
        Self {
            record_type: String::new(),
            record_id: Held::none(),
            fields: HashMap::new(),
        }
    }
}

struct CkQueryData {
    record_type: String,
    predicate: Held,
    sort_descriptors: Held,
}

impl Default for CkQueryData {
    fn default() -> Self {
        Self {
            record_type: String::new(),
            predicate: Held::none(),
            sort_descriptors: Held::none(),
        }
    }
}

fn make_ck_container(ident: String) -> Id {
    let db_cls = payload::get_class("CKDatabase");
    let p_db = make_instance::<()>(db_cls, ());
    let pub_db = make_instance::<()>(db_cls, ());
    let sh_db = make_instance::<()>(db_cls, ());
    let c = make_instance::<CkContainerData>(
        payload::get_class("CKContainer"),
        CkContainerData {
            identifier: ident,
            private_db: Held::new(p_db),
            public_db: Held::new(pub_db),
            shared_db: Held::new(sh_db),
        },
    );
    objc_release(p_db);
    objc_release(pub_db);
    objc_release(sh_db);
    c
}

extern "C-unwind" fn ck_container_default(_cls: Id, _sel: Sel) -> Id {
    static DEF: OnceLock<usize> = OnceLock::new();
    *DEF.get_or_init(|| make_ck_container("iCloud.default".into()) as usize) as Id
}

extern "C-unwind" fn ck_container_with_id(_cls: Id, _sel: Sel, ident: Id) -> Id {
    let s = nsstring_to_string(ident).unwrap_or_else(|| "iCloud.default".into());
    make_ck_container(s)
}

extern "C-unwind" fn ck_container_id(obj: Id, _sel: Sel) -> Id {
    let s = unsafe { payload_ref::<CkContainerData>(obj) }
        .map(|d| d.identifier.as_str())
        .unwrap_or("iCloud.default");
    nsstring_from_str(s)
}

extern "C-unwind" fn ck_container_private_db(obj: Id, _sel: Sel) -> Id {
    unsafe { payload_ref::<CkContainerData>(obj) }
        .map(|d| d.private_db.get())
        .unwrap_or(std::ptr::null_mut())
}

extern "C-unwind" fn ck_container_public_db(obj: Id, _sel: Sel) -> Id {
    unsafe { payload_ref::<CkContainerData>(obj) }
        .map(|d| d.public_db.get())
        .unwrap_or(std::ptr::null_mut())
}

extern "C-unwind" fn ck_container_shared_db(obj: Id, _sel: Sel) -> Id {
    unsafe { payload_ref::<CkContainerData>(obj) }
        .map(|d| d.shared_db.get())
        .unwrap_or(std::ptr::null_mut())
}

extern "C-unwind" fn ck_container_account_status(_obj: Id, _sel: Sel, completion: Id) {
    if !completion.is_null() {
        // CKAccountStatusNoAccount = 3, error = nil
        invoke_block_2(completion, 3, 0);
    }
}

extern "C-unwind" fn ck_db_fetch_record(_obj: Id, _sel: Sel, _rid: Id, completion: Id) {
    if !completion.is_null() {
        let err = make_nserror("CKErrorDomain", 9, "No iCloud account configured");
        invoke_block_2(completion, 0, err as usize);
        objc_release(err);
    }
}

extern "C-unwind" fn ck_db_perform_query(_obj: Id, _sel: Sel, _q: Id, _zone: Id, completion: Id) {
    if !completion.is_null() {
        let arr = arr_from_slice(&[]);
        invoke_block_2(completion, arr as usize, 0);
        objc_release(arr);
    }
}

extern "C-unwind" fn ck_record_id_init(obj: Id, _sel: Sel, name: Id) -> Id {
    if let Some(d) = unsafe { payload_mut_or_init::<CkRecordIdData>(obj) } {
        d.record_name = nsstring_to_string(name).unwrap_or_default();
    }
    obj
}

extern "C-unwind" fn ck_record_id_init_zone(obj: Id, _sel: Sel, name: Id, zone_id: Id) -> Id {
    if let Some(d) = unsafe { payload_mut_or_init::<CkRecordIdData>(obj) } {
        d.record_name = nsstring_to_string(name).unwrap_or_default();
        d.zone_id = Held::new(zone_id);
    }
    obj
}

extern "C-unwind" fn ck_record_id_name(obj: Id, _sel: Sel) -> Id {
    let s = unsafe { payload_ref::<CkRecordIdData>(obj) }
        .map(|d| d.record_name.as_str())
        .unwrap_or("");
    nsstring_from_str(s)
}

extern "C-unwind" fn ck_record_init_type(obj: Id, _sel: Sel, rtype: Id) -> Id {
    let rid = make_instance::<CkRecordIdData>(
        payload::get_class("CKRecordID"),
        CkRecordIdData {
            record_name: format!("rec-{:x}", obj as usize),
            zone_id: Held::none(),
        },
    );
    if let Some(d) = unsafe { payload_mut_or_init::<CkRecordData>(obj) } {
        d.record_type = nsstring_to_string(rtype).unwrap_or_default();
        d.record_id = Held::new(rid);
    }
    objc_release(rid);
    obj
}

extern "C-unwind" fn ck_record_init_type_id(obj: Id, _sel: Sel, rtype: Id, rid: Id) -> Id {
    if let Some(d) = unsafe { payload_mut_or_init::<CkRecordData>(obj) } {
        d.record_type = nsstring_to_string(rtype).unwrap_or_default();
        d.record_id = Held::new(rid);
    }
    obj
}

extern "C-unwind" fn ck_record_type(obj: Id, _sel: Sel) -> Id {
    let s = unsafe { payload_ref::<CkRecordData>(obj) }
        .map(|d| d.record_type.as_str())
        .unwrap_or("");
    nsstring_from_str(s)
}

extern "C-unwind" fn ck_record_id(obj: Id, _sel: Sel) -> Id {
    unsafe { payload_ref::<CkRecordData>(obj) }
        .map(|d| d.record_id.get())
        .unwrap_or(std::ptr::null_mut())
}

extern "C-unwind" fn ck_record_obj_for_key(obj: Id, _sel: Sel, key: Id) -> Id {
    let Some(k) = nsstring_to_string(key) else {
        return std::ptr::null_mut();
    };
    unsafe { payload_ref::<CkRecordData>(obj) }
        .and_then(|d| d.fields.get(&k))
        .map(|h| h.get())
        .unwrap_or(std::ptr::null_mut())
}

extern "C-unwind" fn ck_record_set_obj_for_key(obj: Id, _sel: Sel, val: Id, key: Id) {
    let Some(k) = nsstring_to_string(key) else {
        return;
    };
    if let Some(d) = unsafe { payload_mut_or_init::<CkRecordData>(obj) } {
        if val.is_null() {
            d.fields.remove(&k);
        } else {
            d.fields.insert(k, Held::new(val));
        }
    }
}

extern "C-unwind" fn ck_record_all_keys(obj: Id, _sel: Sel) -> Id {
    if let Some(d) = unsafe { payload_ref::<CkRecordData>(obj) } {
        let keys: Vec<Id> = d.fields.keys().map(|k| nsstring_from_str(k)).collect();
        let arr = arr_from_slice(&keys);
        for k in keys {
            objc_release(k);
        }
        return arr;
    }
    arr_from_slice(&[])
}

extern "C-unwind" fn ck_query_init(obj: Id, _sel: Sel, rtype: Id, pred: Id) -> Id {
    if let Some(d) = unsafe { payload_mut_or_init::<CkQueryData>(obj) } {
        d.record_type = nsstring_to_string(rtype).unwrap_or_default();
        d.predicate = Held::new(pred);
    }
    obj
}

extern "C-unwind" fn ck_query_type(obj: Id, _sel: Sel) -> Id {
    let s = unsafe { payload_ref::<CkQueryData>(obj) }
        .map(|d| d.record_type.as_str())
        .unwrap_or("");
    nsstring_from_str(s)
}

extern "C-unwind" fn ck_query_set_sort(obj: Id, _sel: Sel, sorts: Id) {
    if let Some(d) = unsafe { payload_mut_or_init::<CkQueryData>(obj) } {
        d.sort_descriptors = Held::new(sorts);
    }
}

// ============================================================================
// Registration
// ============================================================================

const FRAMEWORK_CLASSES: &[(&str, &str, &str)] = &[
    // StoreKit
    ("SKPaymentQueue", "_OBJC_CLASS_$_SKPaymentQueue", "_OBJC_METACLASS_$_SKPaymentQueue"),
    ("SKRequest", "_OBJC_CLASS_$_SKRequest", "_OBJC_METACLASS_$_SKRequest"),
    ("SKProductsRequest", "_OBJC_CLASS_$_SKProductsRequest", "_OBJC_METACLASS_$_SKProductsRequest"),
    ("SKProductsResponse", "_OBJC_CLASS_$_SKProductsResponse", "_OBJC_METACLASS_$_SKProductsResponse"),
    ("SKProduct", "_OBJC_CLASS_$_SKProduct", "_OBJC_METACLASS_$_SKProduct"),
    ("SKPayment", "_OBJC_CLASS_$_SKPayment", "_OBJC_METACLASS_$_SKPayment"),
    ("SKMutablePayment", "_OBJC_CLASS_$_SKMutablePayment", "_OBJC_METACLASS_$_SKMutablePayment"),
    ("SKPaymentTransaction", "_OBJC_CLASS_$_SKPaymentTransaction", "_OBJC_METACLASS_$_SKPaymentTransaction"),
    ("SKReceiptRefreshRequest", "_OBJC_CLASS_$_SKReceiptRefreshRequest", "_OBJC_METACLASS_$_SKReceiptRefreshRequest"),
    ("SKStoreReviewController", "_OBJC_CLASS_$_SKStoreReviewController", "_OBJC_METACLASS_$_SKStoreReviewController"),
    ("SKStorefront", "_OBJC_CLASS_$_SKStorefront", "_OBJC_METACLASS_$_SKStorefront"),
    // Accounts
    ("ACAccountStore", "_OBJC_CLASS_$_ACAccountStore", "_OBJC_METACLASS_$_ACAccountStore"),
    ("ACAccount", "_OBJC_CLASS_$_ACAccount", "_OBJC_METACLASS_$_ACAccount"),
    ("ACAccountType", "_OBJC_CLASS_$_ACAccountType", "_OBJC_METACLASS_$_ACAccountType"),
    ("ACAccountCredential", "_OBJC_CLASS_$_ACAccountCredential", "_OBJC_METACLASS_$_ACAccountCredential"),
    // AuthKit
    ("AKAccountManager", "_OBJC_CLASS_$_AKAccountManager", "_OBJC_METACLASS_$_AKAccountManager"),
    ("AKDevice", "_OBJC_CLASS_$_AKDevice", "_OBJC_METACLASS_$_AKDevice"),
    ("AKAppleIDSession", "_OBJC_CLASS_$_AKAppleIDSession", "_OBJC_METACLASS_$_AKAppleIDSession"),
    ("AKAppleIDAuthenticationContext", "_OBJC_CLASS_$_AKAppleIDAuthenticationContext", "_OBJC_METACLASS_$_AKAppleIDAuthenticationContext"),
    ("AKAppleIDAuthenticationController", "_OBJC_CLASS_$_AKAppleIDAuthenticationController", "_OBJC_METACLASS_$_AKAppleIDAuthenticationController"),
    ("AKAuthorizationController", "_OBJC_CLASS_$_AKAuthorizationController", "_OBJC_METACLASS_$_AKAuthorizationController"),
    ("AKAnisetteProvisioningController", "_OBJC_CLASS_$_AKAnisetteProvisioningController", "_OBJC_METACLASS_$_AKAnisetteProvisioningController"),
    // AppleMediaServices
    ("AMSPromise", "_OBJC_CLASS_$_AMSPromise", "_OBJC_METACLASS_$_AMSPromise"),
    ("AMSMutablePromise", "_OBJC_CLASS_$_AMSMutablePromise", "_OBJC_METACLASS_$_AMSMutablePromise"),
    ("AMSLazyPromise", "_OBJC_CLASS_$_AMSLazyPromise", "_OBJC_METACLASS_$_AMSLazyPromise"),
    ("AMSProcessInfo", "_OBJC_CLASS_$_AMSProcessInfo", "_OBJC_METACLASS_$_AMSProcessInfo"),
    ("AMSBag", "_OBJC_CLASS_$_AMSBag", "_OBJC_METACLASS_$_AMSBag"),
    ("AMSBagKeySet", "_OBJC_CLASS_$_AMSBagKeySet", "_OBJC_METACLASS_$_AMSBagKeySet"),
    ("AMSBagValue", "_OBJC_CLASS_$_AMSBagValue", "_OBJC_METACLASS_$_AMSBagValue"),
    ("AMSURLSession", "_OBJC_CLASS_$_AMSURLSession", "_OBJC_METACLASS_$_AMSURLSession"),
    ("AMSURLRequestEncoder", "_OBJC_CLASS_$_AMSURLRequestEncoder", "_OBJC_METACLASS_$_AMSURLRequestEncoder"),
    ("AMSMediaTask", "_OBJC_CLASS_$_AMSMediaTask", "_OBJC_METACLASS_$_AMSMediaTask"),
    ("AMSMediaTokenService", "_OBJC_CLASS_$_AMSMediaTokenService", "_OBJC_METACLASS_$_AMSMediaTokenService"),
    ("AMSPurchase", "_OBJC_CLASS_$_AMSPurchase", "_OBJC_METACLASS_$_AMSPurchase"),
    ("AMSPurchaseTask", "_OBJC_CLASS_$_AMSPurchaseTask", "_OBJC_METACLASS_$_AMSPurchaseTask"),
    ("AMSDialogRequest", "_OBJC_CLASS_$_AMSDialogRequest", "_OBJC_METACLASS_$_AMSDialogRequest"),
    ("AMSUserAgent", "_OBJC_CLASS_$_AMSUserAgent", "_OBJC_METACLASS_$_AMSUserAgent"),
    ("AMSDevice", "_OBJC_CLASS_$_AMSDevice", "_OBJC_METACLASS_$_AMSDevice"),
    // CommerceKit
    ("CKAccountStore", "_OBJC_CLASS_$_CKAccountStore", "_OBJC_METACLASS_$_CKAccountStore"),
    ("CKStoreAccount", "_OBJC_CLASS_$_CKStoreAccount", "_OBJC_METACLASS_$_CKStoreAccount"),
    ("CKStoreClient", "_OBJC_CLASS_$_CKStoreClient", "_OBJC_METACLASS_$_CKStoreClient"),
    ("CKSoftwareMap", "_OBJC_CLASS_$_CKSoftwareMap", "_OBJC_METACLASS_$_CKSoftwareMap"),
    ("CKSoftwareProduct", "_OBJC_CLASS_$_CKSoftwareProduct", "_OBJC_METACLASS_$_CKSoftwareProduct"),
    ("CKPurchaseController", "_OBJC_CLASS_$_CKPurchaseController", "_OBJC_METACLASS_$_CKPurchaseController"),
    ("CKDownloadQueue", "_OBJC_CLASS_$_CKDownloadQueue", "_OBJC_METACLASS_$_CKDownloadQueue"),
    ("CKUpdateController", "_OBJC_CLASS_$_CKUpdateController", "_OBJC_METACLASS_$_CKUpdateController"),
    // CloudKit
    ("CKContainer", "_OBJC_CLASS_$_CKContainer", "_OBJC_METACLASS_$_CKContainer"),
    ("CKDatabase", "_OBJC_CLASS_$_CKDatabase", "_OBJC_METACLASS_$_CKDatabase"),
    ("CKRecord", "_OBJC_CLASS_$_CKRecord", "_OBJC_METACLASS_$_CKRecord"),
    ("CKRecordID", "_OBJC_CLASS_$_CKRecordID", "_OBJC_METACLASS_$_CKRecordID"),
    ("CKRecordZone", "_OBJC_CLASS_$_CKRecordZone", "_OBJC_METACLASS_$_CKRecordZone"),
    ("CKRecordZoneID", "_OBJC_CLASS_$_CKRecordZoneID", "_OBJC_METACLASS_$_CKRecordZoneID"),
    ("CKQuery", "_OBJC_CLASS_$_CKQuery", "_OBJC_METACLASS_$_CKQuery"),
    ("CKOperation", "_OBJC_CLASS_$_CKOperation", "_OBJC_METACLASS_$_CKOperation"),
    ("CKFetchRecordsOperation", "_OBJC_CLASS_$_CKFetchRecordsOperation", "_OBJC_METACLASS_$_CKFetchRecordsOperation"),
    ("CKModifyRecordsOperation", "_OBJC_CLASS_$_CKModifyRecordsOperation", "_OBJC_METACLASS_$_CKModifyRecordsOperation"),
    ("CKQueryOperation", "_OBJC_CLASS_$_CKQueryOperation", "_OBJC_METACLASS_$_CKQueryOperation"),
    ("CKSubscription", "_OBJC_CLASS_$_CKSubscription", "_OBJC_METACLASS_$_CKSubscription"),
    // SafariServices / AuthenticationServices / WebAuthn Passkeys
    ("SFSafariApplication", "_OBJC_CLASS_$_SFSafariApplication", "_OBJC_METACLASS_$_SFSafariApplication"),
    ("SFSafariExtensionManager", "_OBJC_CLASS_$_SFSafariExtensionManager", "_OBJC_METACLASS_$_SFSafariExtensionManager"),
    ("SFContentBlockerManager", "_OBJC_CLASS_$_SFContentBlockerManager", "_OBJC_METACLASS_$_SFContentBlockerManager"),
    ("ASWebAuthenticationSession", "_OBJC_CLASS_$_ASWebAuthenticationSession", "_OBJC_METACLASS_$_ASWebAuthenticationSession"),
    ("ASAuthorizationController", "_OBJC_CLASS_$_ASAuthorizationController", "_OBJC_METACLASS_$_ASAuthorizationController"),
    ("ASAuthorizationWebBrowserPublicKeyCredentialManager", "_OBJC_CLASS_$_ASAuthorizationWebBrowserPublicKeyCredentialManager", "_OBJC_METACLASS_$_ASAuthorizationWebBrowserPublicKeyCredentialManager"),
    ("ASAuthorizationPlatformPublicKeyCredentialProvider", "_OBJC_CLASS_$_ASAuthorizationPlatformPublicKeyCredentialProvider", "_OBJC_METACLASS_$_ASAuthorizationPlatformPublicKeyCredentialProvider"),
    ("ASAuthorizationPlatformPublicKeyCredentialDescriptor", "_OBJC_CLASS_$_ASAuthorizationPlatformPublicKeyCredentialDescriptor", "_OBJC_METACLASS_$_ASAuthorizationPlatformPublicKeyCredentialDescriptor"),
    ("ASAuthorizationPlatformPublicKeyCredentialRegistration", "_OBJC_CLASS_$_ASAuthorizationPlatformPublicKeyCredentialRegistration", "_OBJC_METACLASS_$_ASAuthorizationPlatformPublicKeyCredentialRegistration"),
    ("ASAuthorizationPlatformPublicKeyCredentialAssertion", "_OBJC_CLASS_$_ASAuthorizationPlatformPublicKeyCredentialAssertion", "_OBJC_METACLASS_$_ASAuthorizationPlatformPublicKeyCredentialAssertion"),
    ("ASAuthorizationPublicKeyCredentialLargeBlobRegistrationInput", "_OBJC_CLASS_$_ASAuthorizationPublicKeyCredentialLargeBlobRegistrationInput", "_OBJC_METACLASS_$_ASAuthorizationPublicKeyCredentialLargeBlobRegistrationInput"),
    ("ASAuthorizationPublicKeyCredentialLargeBlobAssertionInput", "_OBJC_CLASS_$_ASAuthorizationPublicKeyCredentialLargeBlobAssertionInput", "_OBJC_METACLASS_$_ASAuthorizationPublicKeyCredentialLargeBlobAssertionInput"),
    ("ASAuthorizationPublicKeyCredentialPRFRegistrationInput", "_OBJC_CLASS_$_ASAuthorizationPublicKeyCredentialPRFRegistrationInput", "_OBJC_METACLASS_$_ASAuthorizationPublicKeyCredentialPRFRegistrationInput"),
    ("ASAuthorizationPublicKeyCredentialPRFAssertionInput", "_OBJC_CLASS_$_ASAuthorizationPublicKeyCredentialPRFAssertionInput", "_OBJC_METACLASS_$_ASAuthorizationPublicKeyCredentialPRFAssertionInput"),
    ("ASAuthorizationPublicKeyCredentialPRFAssertionInputValues", "_OBJC_CLASS_$_ASAuthorizationPublicKeyCredentialPRFAssertionInputValues", "_OBJC_METACLASS_$_ASAuthorizationPublicKeyCredentialPRFAssertionInputValues"),
    // CoreML
    ("MLModel", "_OBJC_CLASS_$_MLModel", "_OBJC_METACLASS_$_MLModel"),
    ("MLModelConfiguration", "_OBJC_CLASS_$_MLModelConfiguration", "_OBJC_METACLASS_$_MLModelConfiguration"),
    ("MLComputePlan", "_OBJC_CLASS_$_MLComputePlan", "_OBJC_METACLASS_$_MLComputePlan"),
    ("MLCPUComputeDevice", "_OBJC_CLASS_$_MLCPUComputeDevice", "_OBJC_METACLASS_$_MLCPUComputeDevice"),
    ("MLGPUComputeDevice", "_OBJC_CLASS_$_MLGPUComputeDevice", "_OBJC_METACLASS_$_MLGPUComputeDevice"),
    ("MLNeuralEngineComputeDevice", "_OBJC_CLASS_$_MLNeuralEngineComputeDevice", "_OBJC_METACLASS_$_MLNeuralEngineComputeDevice"),
    ("MLMultiArray", "_OBJC_CLASS_$_MLMultiArray", "_OBJC_METACLASS_$_MLMultiArray"),
    ("MLFeatureValue", "_OBJC_CLASS_$_MLFeatureValue", "_OBJC_METACLASS_$_MLFeatureValue"),
    ("MLPredictionOptions", "_OBJC_CLASS_$_MLPredictionOptions", "_OBJC_METACLASS_$_MLPredictionOptions"),
    // CoreHaptics
    ("CHHapticEngine", "_OBJC_CLASS_$_CHHapticEngine", "_OBJC_METACLASS_$_CHHapticEngine"),
    ("CHHapticDynamicParameter", "_OBJC_CLASS_$_CHHapticDynamicParameter", "_OBJC_METACLASS_$_CHHapticDynamicParameter"),
    ("CHHapticEventParameter", "_OBJC_CLASS_$_CHHapticEventParameter", "_OBJC_METACLASS_$_CHHapticEventParameter"),
    ("CHHapticEvent", "_OBJC_CLASS_$_CHHapticEvent", "_OBJC_METACLASS_$_CHHapticEvent"),
    ("CHHapticPattern", "_OBJC_CLASS_$_CHHapticPattern", "_OBJC_METACLASS_$_CHHapticPattern"),
];

#[derive(Default)]
struct MlMultiArrayData {
    data_type: isize,
    shape: Vec<isize>,
    strides: Vec<isize>,
    bytes: Vec<u8>,
}

fn ml_elem_size(dtype: isize) -> usize {
    match dtype {
        0x10010 => 2, // Float16
        0x10020 | 0x20000 => 4, // Float32 / Int32
        0x10040 => 8, // Double
        _ => 4,
    }
}

extern "C-unwind" fn ml_array_init(obj: Id, _sel: Sel, shape_arr: Id, dtype: isize, _err: *mut Id) -> Id {
    let mut dims = Vec::new();
    for item in arr_to_vec(shape_arr) {
        dims.push((send(item, "integerValue", &[]) as isize).max(1));
    }
    let mut strides = vec![1isize; dims.len()];
    let mut acc = 1isize;
    for i in (0..dims.len()).rev() {
        strides[i] = acc;
        acc = acc.saturating_mul(dims[i]);
    }
    let byte_len = (acc.max(0) as usize).saturating_mul(ml_elem_size(dtype));
    if let Some(d) = unsafe { payload_mut_or_init::<MlMultiArrayData>(obj) } {
        d.data_type = dtype;
        d.shape = dims;
        d.strides = strides;
        d.bytes = vec![0u8; byte_len];
    }
    obj
}

extern "C-unwind" fn ml_array_data_ptr(obj: Id, _sel: Sel) -> *mut c_void {
    unsafe { payload_mut_or_init::<MlMultiArrayData>(obj) }
        .map(|d| d.bytes.as_mut_ptr() as *mut c_void)
        .unwrap_or(std::ptr::null_mut())
}

extern "C-unwind" fn ml_array_count(obj: Id, _sel: Sel) -> isize {
    unsafe { payload_ref::<MlMultiArrayData>(obj) }
        .map(|d| d.shape.iter().copied().product::<isize>())
        .unwrap_or(0)
}

extern "C-unwind" fn ml_array_dtype(obj: Id, _sel: Sel) -> isize {
    unsafe { payload_ref::<MlMultiArrayData>(obj) }.map(|d| d.data_type).unwrap_or(0x10020)
}

extern "C-unwind" fn ml_array_shape(obj: Id, _sel: Sel) -> Id {
    let vals: Vec<Id> = unsafe { payload_ref::<MlMultiArrayData>(obj) }
        .map(|d| d.shape.iter().map(|&n| send(class("NSNumber"), "numberWithInteger:", &[n as usize])).collect())
        .unwrap_or_default();
    arr_from_slice(&vals)
}

extern "C-unwind" fn ml_array_strides(obj: Id, _sel: Sel) -> Id {
    let vals: Vec<Id> = unsafe { payload_ref::<MlMultiArrayData>(obj) }
        .map(|d| d.strides.iter().map(|&n| send(class("NSNumber"), "numberWithInteger:", &[n as usize])).collect())
        .unwrap_or_default();
    arr_from_slice(&vals)
}

extern "C-unwind" fn ml_all_compute_devices(_cls: Id, _sel: Sel) -> Id {
    let cpu = make_instance::<()>(payload::get_class("MLCPUComputeDevice"), ());
    let arr = arr_from_slice(&[cpu]);
    objc_release(cpu);
    arr
}

pub fn register() {
    // StoreKit
    let sk_sf = define::<SkStorefrontData>("SKStorefront", "NSObject");
    add(sk_sf, "countryCode", sk_storefront_country as *const c_void);
    add(sk_sf, "identifier", sk_storefront_id as *const c_void);

    let sk_q = define::<SkPaymentQueueData>("SKPaymentQueue", "NSObject");
    add_class(sk_q, "defaultQueue", sk_default_queue as *const c_void);
    add_class(sk_q, "canMakePayments", ret_zero as *const c_void);
    add(sk_q, "addTransactionObserver:", sk_queue_add_observer as *const c_void);
    add(sk_q, "removeTransactionObserver:", sk_queue_remove_observer as *const c_void);
    add(sk_q, "transactions", sk_queue_transactions as *const c_void);
    add(sk_q, "storefront", sk_queue_storefront as *const c_void);
    add(sk_q, "addPayment:", noop_1 as *const c_void);
    add(sk_q, "finishTransaction:", noop_1 as *const c_void);
    add(sk_q, "restoreCompletedTransactions", sk_queue_restore as *const c_void);
    add(sk_q, "restoreCompletedTransactionsWithApplicationUsername:", sk_queue_restore as *const c_void);
    add(sk_q, "setDelegate:", noop_1 as *const c_void);

    let sk_req = define::<()>("SKRequest", "NSObject");
    add(sk_req, "start", noop_1 as *const c_void);
    add(sk_req, "cancel", noop_1 as *const c_void);
    add(sk_req, "setDelegate:", noop_1 as *const c_void);

    let sk_pr = define::<SkProductsRequestData>("SKProductsRequest", "SKRequest");
    add(sk_pr, "initWithProductIdentifiers:", sk_prod_req_init as *const c_void);
    add(sk_pr, "setDelegate:", sk_prod_req_set_delegate as *const c_void);
    add(sk_pr, "delegate", sk_prod_req_delegate as *const c_void);
    add(sk_pr, "start", sk_prod_req_start as *const c_void);

    let sk_resp = define::<SkProductsResponseData>("SKProductsResponse", "NSObject");
    add(sk_resp, "products", sk_prod_resp_products as *const c_void);
    add(sk_resp, "invalidProductIdentifiers", sk_prod_resp_invalid as *const c_void);

    let sk_prod = define::<()>("SKProduct", "NSObject");
    add(sk_prod, "productIdentifier", ret_nil as *const c_void);
    add(sk_prod, "localizedTitle", ret_nil as *const c_void);
    add(sk_prod, "localizedDescription", ret_nil as *const c_void);
    add(sk_prod, "price", ret_nil as *const c_void);
    add(sk_prod, "priceLocale", ret_nil as *const c_void);

    let sk_pay = define::<SkPaymentData>("SKPayment", "NSObject");
    add_class(sk_pay, "paymentWithProduct:", sk_payment_with_product as *const c_void);
    add(sk_pay, "productIdentifier", sk_payment_pid as *const c_void);
    add(sk_pay, "quantity", sk_payment_qty as *const c_void);
    add(sk_pay, "applicationUsername", sk_payment_username as *const c_void);

    let sk_mpay = define::<SkPaymentData>("SKMutablePayment", "SKPayment");
    add(sk_mpay, "setQuantity:", sk_payment_set_qty as *const c_void);
    add(sk_mpay, "setApplicationUsername:", sk_payment_set_username as *const c_void);

    let sk_tx = define::<()>("SKPaymentTransaction", "NSObject");
    add(sk_tx, "transactionState", ret_zero as *const c_void);
    add(sk_tx, "error", ret_nil as *const c_void);
    add(sk_tx, "payment", ret_nil as *const c_void);
    add(sk_tx, "transactionIdentifier", ret_nil as *const c_void);

    let sk_rcpt = define::<()>("SKReceiptRefreshRequest", "SKRequest");
    add(sk_rcpt, "initWithReceiptProperties:", ret_self as *const c_void);

    let sk_rev = define::<()>("SKStoreReviewController", "NSObject");
    add_class(sk_rev, "requestReview", noop_1 as *const c_void);

    // Accounts
    let ac_type = define::<AcAccountTypeData>("ACAccountType", "NSObject");
    add(ac_type, "identifier", ac_type_id as *const c_void);
    add(ac_type, "accountTypeDescription", ac_type_desc as *const c_void);
    add(ac_type, "accessGranted", ret_one as *const c_void);

    let ac_acct = define::<AcAccountData>("ACAccount", "NSObject");
    add(ac_acct, "initWithAccountType:", ac_account_init_with_type as *const c_void);
    add(ac_acct, "accountType", ac_account_type as *const c_void);
    add(ac_acct, "username", ac_account_username as *const c_void);
    add(ac_acct, "setUsername:", ac_account_set_username as *const c_void);
    add(ac_acct, "identifier", ac_account_id as *const c_void);
    add(ac_acct, "accountPropertyForKey:", ac_account_prop_for_key as *const c_void);
    add(ac_acct, "setAccountProperty:forKey:", ac_account_set_prop as *const c_void);

    let _ac_cred = define::<()>("ACAccountCredential", "NSObject");

    let ac_store = define::<AcAccountStoreData>("ACAccountStore", "NSObject");
    add_class(ac_store, "defaultStore", ac_store_default as *const c_void);
    add(ac_store, "accounts", ac_store_accounts as *const c_void);
    add(ac_store, "accountTypeWithAccountTypeIdentifier:", ac_store_type_with_id as *const c_void);
    add(ac_store, "accountsWithAccountType:", ac_store_accounts_for_type as *const c_void);
    add(ac_store, "saveAccount:withCompletionHandler:", ac_store_save as *const c_void);
    add(ac_store, "removeAccount:withCompletionHandler:", ac_store_remove as *const c_void);
    add(ac_store, "aa_primaryAppleAccount", ret_nil as *const c_void);
    add(ac_store, "ams_activeiTunesAccount", ret_nil as *const c_void);
    add(ac_store, "ams_localiTunesAccount", ret_nil as *const c_void);

    // AuthKit
    let ak_mgr = define::<()>("AKAccountManager", "NSObject");
    add_class(ak_mgr, "sharedInstance", ak_shared_instance as *const c_void);
    add(ak_mgr, "primaryAuthKitAccount", ret_nil as *const c_void);
    add(ak_mgr, "allAuthKitAccounts", ret_empty_array as *const c_void);

    let ak_dev = define::<()>("AKDevice", "NSObject");
    add_class(ak_dev, "currentDevice", ak_current_device as *const c_void);
    add(ak_dev, "uniqueDeviceIdentifier", ams_device_guid as *const c_void);
    add(ak_dev, "OSName", ams_device_os as *const c_void);
    add(ak_dev, "modelNumber", ams_device_product_type as *const c_void);

    let ak_sess = define::<()>("AKAppleIDSession", "NSObject");
    add(ak_sess, "initWithIdentifier:", ret_self as *const c_void);
    add(ak_sess, "appleIDHeadersForRequest:", ret_empty_dict as *const c_void);

    let ak_ctx = define::<()>("AKAppleIDAuthenticationContext", "NSObject");
    add(ak_ctx, "setUsername:", noop_1 as *const c_void);
    add(ak_ctx, "setServiceType:", noop_1 as *const c_void);

    let ak_ctrl = define::<()>("AKAppleIDAuthenticationController", "NSObject");
    add(ak_ctrl, "authenticateWithContext:completion:", ak_auth_authenticate as *const c_void);

    let _ak_authz = define::<()>("AKAuthorizationController", "NSObject");
    let _ak_anis = define::<()>("AKAnisetteProvisioningController", "NSObject");

    // AppleMediaServices
    let ams_p = define::<AmsPromiseData>("AMSPromise", "NSObject");
    add_class(ams_p, "promiseWithResult:", ams_promise_with_result as *const c_void);
    add_class(ams_p, "promiseWithError:", ams_promise_with_error as *const c_void);
    add(ams_p, "isFinished", ams_promise_is_finished as *const c_void);
    add(ams_p, "resultWithError:", ams_promise_result_with_error as *const c_void);
    add(ams_p, "addFinishBlock:", ams_promise_add_finish_block as *const c_void);
    add(ams_p, "addSuccessBlock:", ams_promise_add_success_block as *const c_void);
    add(ams_p, "addErrorBlock:", ams_promise_add_error_block as *const c_void);
    add(ams_p, "finishWithResult:", ams_promise_finish_result as *const c_void);
    add(ams_p, "finishWithError:", ams_promise_finish_error as *const c_void);

    let _ams_mp = define::<AmsPromiseData>("AMSMutablePromise", "AMSPromise");
    let _ams_lp = define::<AmsPromiseData>("AMSLazyPromise", "AMSPromise");

    let ams_proc = define::<AmsProcessInfoData>("AMSProcessInfo", "NSObject");
    add_class(ams_proc, "currentProcess", ams_current_process as *const c_void);
    add(ams_proc, "bundleIdentifier", ams_proc_bundle_id as *const c_void);
    add(ams_proc, "bundleVersion", ams_proc_bundle_ver as *const c_void);
    add(ams_proc, "executableName", ams_proc_exec_name as *const c_void);

    let ams_bv = define::<AmsBagValueData>("AMSBagValue", "NSObject");
    add(ams_bv, "valuePromise", ams_bag_value_promise as *const c_void);
    add(ams_bv, "valueWithError:", ams_bag_value_sync as *const c_void);

    let ams_bag = define::<AmsBagData>("AMSBag", "NSObject");
    add_class(ams_bag, "bagForProfile:profileVersion:", ams_bag_for_profile as *const c_void);
    add_class(ams_bag, "bagForProfile:profileVersion:processInfo:", ams_bag_for_profile as *const c_void);
    add(ams_bag, "profile", ams_bag_profile as *const c_void);
    add(ams_bag, "profileVersion", ams_bag_version as *const c_void);
    add(ams_bag, "stringForKey:", ams_bag_lookup as *const c_void);
    add(ams_bag, "URLForKey:", ams_bag_lookup as *const c_void);
    add(ams_bag, "boolForKey:", ams_bag_lookup as *const c_void);
    add(ams_bag, "integerForKey:", ams_bag_lookup as *const c_void);
    add(ams_bag, "dictionaryForKey:", ams_bag_lookup as *const c_void);
    add(ams_bag, "arrayForKey:", ams_bag_lookup as *const c_void);

    let ams_ks = define::<()>("AMSBagKeySet", "NSObject");
    add_class(ams_ks, "registerBagKeySet:forProfile:profileVersion:", noop_1 as *const c_void);

    let ams_sess = define::<()>("AMSURLSession", "NSObject");
    add_class(ams_sess, "defaultSession", ams_url_session_default as *const c_void);
    add(ams_sess, "initWithConfiguration:", ret_self as *const c_void);
    add(ams_sess, "initWithConfiguration:delegate:delegateQueue:", ret_self as *const c_void);

    let ams_enc = define::<()>("AMSURLRequestEncoder", "NSObject");
    add(ams_enc, "initWithBag:", ret_self as *const c_void);
    add(ams_enc, "setAccount:", noop_1 as *const c_void);
    add(ams_enc, "setClientInfo:", noop_1 as *const c_void);

    let _ams_mt = define::<()>("AMSMediaTask", "NSObject");
    let _ams_tok = define::<()>("AMSMediaTokenService", "NSObject");
    let _ams_pur = define::<()>("AMSPurchase", "NSObject");
    let _ams_pt = define::<()>("AMSPurchaseTask", "NSObject");
    let _ams_dlg = define::<()>("AMSDialogRequest", "NSObject");

    let ams_ua = define::<()>("AMSUserAgent", "NSObject");
    add_class(ams_ua, "userAgentForProcessInfo:", ams_user_agent as *const c_void);

    let ams_dev = define::<()>("AMSDevice", "NSObject");
    add_class(ams_dev, "deviceGUID", ams_device_guid as *const c_void);
    add_class(ams_dev, "operatingSystem", ams_device_os as *const c_void);
    add_class(ams_dev, "productType", ams_device_product_type as *const c_void);

    // CommerceKit
    let ck_sw_prod = define::<CkSoftwareProductData>("CKSoftwareProduct", "NSObject");
    add(ck_sw_prod, "bundleIdentifier", ck_sw_prod_bid as *const c_void);
    add(ck_sw_prod, "bundleVersion", ck_sw_prod_ver as *const c_void);
    add(ck_sw_prod, "bundlePath", ck_sw_prod_path as *const c_void);
    add(ck_sw_prod, "appName", ck_sw_prod_name as *const c_void);

    let ck_sw_map = define::<()>("CKSoftwareMap", "NSObject");
    add_class(ck_sw_map, "sharedSoftwareMap", ck_shared_singleton as *const c_void);
    add(ck_sw_map, "allProducts", ck_sw_map_all_products as *const c_void);
    add(ck_sw_map, "productForBundleIdentifier:", ck_sw_map_product_for_bid as *const c_void);

    let ck_as = define::<()>("CKAccountStore", "NSObject");
    add_class(ck_as, "sharedAccountStore", ck_shared_singleton as *const c_void);
    add(ck_as, "primaryAccount", ret_nil as *const c_void);
    add(ck_as, "knownAccounts", ret_empty_array as *const c_void);

    let _ck_sa = define::<()>("CKStoreAccount", "NSObject");
    let ck_sc = define::<()>("CKStoreClient", "NSObject");
    add_class(ck_sc, "sharedStoreClient", ck_shared_singleton as *const c_void);
    let ck_pc = define::<()>("CKPurchaseController", "NSObject");
    add_class(ck_pc, "sharedPurchaseController", ck_shared_singleton as *const c_void);
    let ck_dq = define::<()>("CKDownloadQueue", "NSObject");
    add_class(ck_dq, "sharedDownloadQueue", ck_shared_singleton as *const c_void);
    add(ck_dq, "downloads", ret_empty_array as *const c_void);
    let ck_uc = define::<()>("CKUpdateController", "NSObject");
    add_class(ck_uc, "sharedUpdateController", ck_shared_singleton as *const c_void);

    // CloudKit
    let ck_db = define::<()>("CKDatabase", "NSObject");
    add(ck_db, "fetchRecordWithID:completionHandler:", ck_db_fetch_record as *const c_void);
    add(ck_db, "performQuery:inZoneWithID:completionHandler:", ck_db_perform_query as *const c_void);
    add(ck_db, "addOperation:", noop_1 as *const c_void);

    let ck_cont = define::<CkContainerData>("CKContainer", "NSObject");
    add_class(ck_cont, "defaultContainer", ck_container_default as *const c_void);
    add_class(ck_cont, "containerWithIdentifier:", ck_container_with_id as *const c_void);
    add(ck_cont, "containerIdentifier", ck_container_id as *const c_void);
    add(ck_cont, "privateCloudDatabase", ck_container_private_db as *const c_void);
    add(ck_cont, "publicCloudDatabase", ck_container_public_db as *const c_void);
    add(ck_cont, "sharedCloudDatabase", ck_container_shared_db as *const c_void);
    add(ck_cont, "accountStatusWithCompletionHandler:", ck_container_account_status as *const c_void);

    let ck_rid = define::<CkRecordIdData>("CKRecordID", "NSObject");
    add(ck_rid, "initWithRecordName:", ck_record_id_init as *const c_void);
    add(ck_rid, "initWithRecordName:zoneID:", ck_record_id_init_zone as *const c_void);
    add(ck_rid, "recordName", ck_record_id_name as *const c_void);

    let ck_rec = define::<CkRecordData>("CKRecord", "NSObject");
    add(ck_rec, "initWithRecordType:", ck_record_init_type as *const c_void);
    add(ck_rec, "initWithRecordType:recordID:", ck_record_init_type_id as *const c_void);
    add(ck_rec, "recordType", ck_record_type as *const c_void);
    add(ck_rec, "recordID", ck_record_id as *const c_void);
    add(ck_rec, "objectForKey:", ck_record_obj_for_key as *const c_void);
    add(ck_rec, "objectForKeyedSubscript:", ck_record_obj_for_key as *const c_void);
    add(ck_rec, "setObject:forKey:", ck_record_set_obj_for_key as *const c_void);
    add(ck_rec, "setObject:forKeyedSubscript:", ck_record_set_obj_for_key as *const c_void);
    add(ck_rec, "allKeys", ck_record_all_keys as *const c_void);

    let ck_zone = define::<()>("CKRecordZone", "NSObject");
    add_class(ck_zone, "defaultRecordZone", ck_shared_singleton as *const c_void);
    let _ck_zid = define::<()>("CKRecordZoneID", "NSObject");

    let ck_q = define::<CkQueryData>("CKQuery", "NSObject");
    add(ck_q, "initWithRecordType:predicate:", ck_query_init as *const c_void);
    add(ck_q, "recordType", ck_query_type as *const c_void);
    add(ck_q, "setSortDescriptors:", ck_query_set_sort as *const c_void);

    let _ck_op = define::<()>("CKOperation", "NSOperation");
    let _ck_fop = define::<()>("CKFetchRecordsOperation", "CKOperation");
    let _ck_mop = define::<()>("CKModifyRecordsOperation", "CKOperation");
    let _ck_qop = define::<()>("CKQueryOperation", "CKOperation");
    let _ck_sub = define::<()>("CKSubscription", "NSObject");

    // SafariServices & AuthenticationServices / Passkeys
    let _sf_app = define::<()>("SFSafariApplication", "NSObject");
    let _sf_ext = define::<()>("SFSafariExtensionManager", "NSObject");
    let _sf_cb = define::<()>("SFContentBlockerManager", "NSObject");
    let as_web = define::<()>("ASWebAuthenticationSession", "NSObject");
    add(as_web, "initWithURL:callbackURLScheme:completionHandler:", ret_self as *const c_void);
    add(as_web, "setPresentationContextProvider:", noop_1 as *const c_void);
    add(as_web, "start", ret_zero as *const c_void);
    add(as_web, "cancel", noop_1 as *const c_void);

    let as_ctrl = define::<()>("ASAuthorizationController", "NSObject");
    add(as_ctrl, "initWithAuthorizationRequests:", ret_self as *const c_void);
    add(as_ctrl, "setDelegate:", noop_1 as *const c_void);
    add(as_ctrl, "setPresentationContextProvider:", noop_1 as *const c_void);
    add(as_ctrl, "performRequests", noop_1 as *const c_void);
    add(as_ctrl, "cancel", noop_1 as *const c_void);
    for name in [
        "ASAuthorizationWebBrowserPublicKeyCredentialManager",
        "ASAuthorizationPlatformPublicKeyCredentialProvider",
        "ASAuthorizationPlatformPublicKeyCredentialDescriptor",
        "ASAuthorizationPlatformPublicKeyCredentialRegistration",
        "ASAuthorizationPlatformPublicKeyCredentialAssertion",
        "ASAuthorizationPublicKeyCredentialLargeBlobRegistrationInput",
        "ASAuthorizationPublicKeyCredentialLargeBlobAssertionInput",
        "ASAuthorizationPublicKeyCredentialPRFRegistrationInput",
        "ASAuthorizationPublicKeyCredentialPRFAssertionInput",
        "ASAuthorizationPublicKeyCredentialPRFAssertionInputValues",
    ] {
        let _ = define::<()>(name, "NSObject");
    }

    // CoreML
    let ml_model = define::<()>("MLModel", "NSObject");
    add_class(ml_model, "availableComputeDevices", ml_all_compute_devices as *const c_void);
    let _ml_cfg = define::<()>("MLModelConfiguration", "NSObject");
    let _ml_plan = define::<()>("MLComputePlan", "NSObject");
    let _ml_cpu = define::<()>("MLCPUComputeDevice", "NSObject");
    let _ml_gpu = define::<()>("MLGPUComputeDevice", "NSObject");
    let _ml_ane = define::<()>("MLNeuralEngineComputeDevice", "NSObject");
    let ml_arr = define::<MlMultiArrayData>("MLMultiArray", "NSObject");
    add(ml_arr, "initWithShape:dataType:error:", ml_array_init as *const c_void);
    add(ml_arr, "dataPointer", ml_array_data_ptr as *const c_void);
    add(ml_arr, "count", ml_array_count as *const c_void);
    add(ml_arr, "dataType", ml_array_dtype as *const c_void);
    add(ml_arr, "shape", ml_array_shape as *const c_void);
    add(ml_arr, "strides", ml_array_strides as *const c_void);
    let _ml_fv = define::<()>("MLFeatureValue", "NSObject");
    let _ml_po = define::<()>("MLPredictionOptions", "NSObject");

    // CoreHaptics
    for name in [
        "CHHapticEngine",
        "CHHapticDynamicParameter",
        "CHHapticEventParameter",
        "CHHapticEvent",
        "CHHapticPattern",
    ] {
        let _ = define::<()>(name, "NSObject");
    }
}

fn leaked_str_var(s: &str) -> usize {
    let ns = nsstring_from_str(s) as usize;
    Box::leak(Box::new(ns)) as *mut usize as usize
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    for &(name, cls_sym, meta_sym) in FRAMEWORK_CLASSES {
        let cls = payload::get_class(name);
        let meta = payload::get_metaclass(name);
        if !cls.is_null() {
            syms.insert(cls_sym, cls as usize);
        }
        if !meta.is_null() {
            syms.insert(meta_sym, meta as usize);
        }
    }
    syms.insert("_SKErrorDomain", leaked_str_var("SKErrorDomain"));
    syms.insert("_SKReceiptPropertyIsExpired", leaked_str_var("expired"));
    syms.insert("_SKReceiptPropertyIsRevoked", leaked_str_var("revoked"));
    syms.insert("_SKReceiptPropertyIsVolumePurchase", leaked_str_var("vpp"));
    syms.insert("_ACAccountTypeIdentifierAppleAccount", leaked_str_var("com.apple.account.AppleAccount"));
    syms.insert("_ACAccountStoreDidChangeNotification", leaked_str_var("ACAccountStoreDidChangeNotification"));
    syms.insert("_AMSErrorDomain", leaked_str_var("AMSErrorDomain"));
    syms.insert("_CKErrorDomain", leaked_str_var("CKErrorDomain"));
    syms.insert("_AKAuthenticationErrorDomain", leaked_str_var("AKAuthenticationError"));
    syms.insert("_ASAuthorizationErrorDomain", leaked_str_var("com.apple.AuthenticationServices.AuthorizationError"));
    syms.insert("_ASAuthorizationPublicKeyCredentialAttestationKindNone", leaked_str_var("none"));
    syms.insert("_ASAuthorizationPublicKeyCredentialUserVerificationPreferenceDiscouraged", leaked_str_var("discouraged"));
    syms.insert("_ASAuthorizationPublicKeyCredentialUserVerificationPreferencePreferred", leaked_str_var("preferred"));
    syms.insert("_ASAuthorizationPublicKeyCredentialUserVerificationPreferenceRequired", leaked_str_var("required"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::init_foundation_classes;

    #[test]
    fn storekit_ams_accounts_and_cloudkit_work_end_to_end() {
        init_foundation_classes();

        // StoreKit queue + storefront
        let q = send(class("SKPaymentQueue"), "defaultQueue", &[]);
        assert!(!q.is_null());
        let sf = send(q, "storefront", &[]);
        let cc = nsstring_to_string(send(sf, "countryCode", &[])).unwrap();
        assert_eq!(cc.len(), 3);

        // AMSPromise result round-trip
        let val = nsstring_from_str("bag-ok");
        let p = send(class("AMSPromise"), "promiseWithResult:", &[val as usize]);
        assert_eq!(send(p, "isFinished", &[]) as usize, 1);
        let mut err: Id = std::ptr::null_mut();
        let got = send(p, "resultWithError:", &[&raw mut err as usize]);
        assert!(err.is_null());
        assert_eq!(nsstring_to_string(got).as_deref(), Some("bag-ok"));
        objc_release(got);
        objc_release(p);
        objc_release(val);

        // AMSBag lookup
        let prof = nsstring_from_str("AppStore");
        let ver = nsstring_from_str("1");
        let bag = send(class("AMSBag"), "bagForProfile:profileVersion:", &[prof as usize, ver as usize]);
        let key = nsstring_from_str("countryCode");
        let bv = send(bag, "stringForKey:", &[key as usize]);
        let got_cc = send(bv, "valueWithError:", &[0]);
        assert_eq!(nsstring_to_string(got_cc).as_deref(), Some(cc.as_str()));
        objc_release(got_cc);
        objc_release(bv);
        objc_release(bag);
        objc_release(key);
        objc_release(prof);
        objc_release(ver);

        // CloudKit CKRecord key/value storage
        let rtype = nsstring_from_str("Note");
        let rec = send(send(class("CKRecord"), "alloc", &[]), "initWithRecordType:", &[rtype as usize]);
        let k = nsstring_from_str("title");
        let v = nsstring_from_str("Hello CloudKit");
        send(rec, "setObject:forKey:", &[v as usize, k as usize]);
        assert_eq!(nsstring_to_string(send(rec, "objectForKey:", &[k as usize])).as_deref(), Some("Hello CloudKit"));
        objc_release(rec);
        objc_release(rtype);
        objc_release(k);
        objc_release(v);

        // Accounts store save & query
        let store = send(class("ACAccountStore"), "defaultStore", &[]);
        let tid = nsstring_from_str("com.apple.account.AppleAccount");
        let atype = send(store, "accountTypeWithAccountTypeIdentifier:", &[tid as usize]);
        let acct = send(send(class("ACAccount"), "alloc", &[]), "initWithAccountType:", &[atype as usize]);
        let uname = nsstring_from_str("user@example.com");
        send(acct, "setUsername:", &[uname as usize]);
        send(store, "saveAccount:withCompletionHandler:", &[acct as usize, 0]);
        let found = arr_to_vec(send(store, "accountsWithAccountType:", &[atype as usize]));
        assert!(!found.is_empty());
        send(store, "removeAccount:withCompletionHandler:", &[acct as usize, 0]);
        objc_release(uname);
        objc_release(acct);
        objc_release(atype);
        objc_release(tid);

        // CoreML MLMultiArray typed storage + strides
        let d2 = crate::values::nsnumber_int(2);
        let d3 = crate::values::nsnumber_int(3);
        let shape = arr_from_slice(&[d2, d3]);
        let mut ml_err: Id = std::ptr::null_mut();
        let arr = send(
            send(class("MLMultiArray"), "alloc", &[]),
            "initWithShape:dataType:error:",
            &[shape as usize, 65568usize /* Float32 */, &raw mut ml_err as usize],
        );
        assert!(!arr.is_null());
        assert!(ml_err.is_null());
        assert_eq!(send(arr, "count", &[]) as isize, 6);
        assert_eq!(send(arr, "dataType", &[]) as isize, 65568);
        assert!(!send(arr, "dataPointer", &[]).is_null());
        objc_release(arr);
        objc_release(shape);
        objc_release(d2);
        objc_release(d3);

        // CoreHaptics + AuthenticationServices Passkey classes exist
        assert!(!class("CHHapticEngine").is_null());
        assert!(!class("ASAuthorizationPlatformPublicKeyCredentialProvider").is_null());
    }
}
