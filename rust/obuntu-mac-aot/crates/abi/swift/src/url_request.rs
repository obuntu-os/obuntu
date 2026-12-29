//! Foundation's `URLRequest`, a value around `NSMutableURLRequest`, and the async methods of
//! `URLSession`.

use crate::combine::core::Val;
use crate::concurrency::{async_symbol, finish_with_error, on_cancel, park, remove_cancellation_handler};
use crate::metadata::{self, MetadataResponse};
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use crate::{conformance, from_objc, gtype};
use obuntu_abi_objc::runtime::{objc_msgSend, objc_retain};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

fn request_type() -> u64 {
    static T: OnceLock<u64> = OnceLock::new();
    *T.get_or_init(|| {
        let d = gtype::plain_descriptor(gtype::module_descriptor("Foundation"), "URLRequest", false);
        let md = crate::tuple_meta::host_struct_metadata(d as *const c_void, &[], &[crate::combine::types::l_object() as usize]);
        metadata::register_mangled_type("10Foundation10URLRequestV", md);
        md as u64
    })
}
extern "C" fn accessor(_request: usize) -> MetadataResponse {
    MetadataResponse { value: request_type() as *const c_void, state: 0 }
}

fn send(object: u64, message: &str, args: &[u64]) -> u64 {
    let a = |i: usize| args.get(i).copied().unwrap_or(0) as usize;
    objc_msgSend(object as *mut c_void, intern_sel(message), a(0), a(1), a(2), a(3)) as u64
}
fn url() -> u64 {
    known_type("10Foundation3URLV")
}
fn string() -> u64 {
    known_type("SS")
}
fn data() -> u64 {
    known_type("10Foundation4DataV")
}
/// The Objective-C object (+1) for the value of type `ty` at `p`.
fn to_objc(ty: u64, p: u64) -> u64 {
    crate::bridge_values::bridge_value_at(p as *const c_void, ty as *const c_void) as u64
}

/// The request in the value at `p`, for reading.
fn shared(p: u64) -> u64 {
    rd64(p)
}
/// The request in the value at `p`, for changing: a copy when other values have it too.
fn own(p: u64) -> u64 {
    let r = rd64(p);
    if obuntu_abi_objc::runtime::objc_retain_count(r as *const c_void) > 1 {
        wr64(p, send(r, "mutableCopy", &[]));
        release(r);
    }
    rd64(p)
}
/// Stores `object` (borrowed, or null) as a `ty?` in up to two words, for a direct result.
fn give_optional(f: &mut SwiftFrame, ty: u64, object: u64) {
    let mut words = [0u64; 3];
    let p = words.as_mut_ptr() as u64;
    let found = object != 0 && from_objc::bridge(object, ty, p);
    store_nil(ty, p, !found);
    f.ret2(words[0], words[1]);
}
/// Sets a property from the direct optional argument of type `ty` in words `at` and after (+1).
fn set_optional(f: &SwiftFrame, message: &str, ty: u64, at: usize) {
    let words = [f.arg(at), f.arg(at + 1), 0];
    let value = Val::take(optional_of(ty), words.as_ptr() as u64);
    set_from(f.self_, message, ty, value.p());
}
fn set_from(request: u64, message: &str, ty: u64, optional: u64) {
    let object = if is_nil(ty, optional) { 0 } else { to_objc(ty, optional) };
    send(own(request), message, &[object]);
    release(object);
}
/// The object for the string argument at word `at`, borrowed; 0 for nil.
fn string_argument(f: &SwiftFrame, at: usize) -> u64 {
    let words = [f.arg(at), f.arg(at + 1), 0];
    let p = words.as_ptr() as u64;
    if is_nil(string(), p) { 0 } else { to_objc(string(), p) }
}
fn set_real(object: u64, message: &str, v: f64) {
    let sel = intern_sel(message);
    let class = obuntu_abi_objc::runtime::object_getClass(object as *const c_void);
    let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(class, sel);
    let imp: extern "C-unwind" fn(*mut c_void, *const std::ffi::c_char, f64) = unsafe { std::mem::transmute(imp) };
    imp(object as *mut c_void, sel, v);
}
fn new_request(url_at: u64) -> u64 {
    let object = to_objc(url(), url_at);
    let class = obuntu_abi_objc::runtime::objc_getClass(c"NSMutableURLRequest".as_ptr()) as u64;
    let r = send(send(class, "alloc", &[]), "initWithURL:", &[object]);
    release(object);
    r
}

macro_rules! methods {
    ($($entry:ident, $body:ident, $symbol:literal, |$f:ident| $e:expr;)*) => {
        $(
            extern "C" fn $body($f: &mut SwiftFrame) {
                $e
            }
            crate::swift_entry!($entry, $body);
        )*
        fn method_symbols() -> Vec<(&'static str, usize)> {
            vec![$((concat!("_$s10Foundation10URLRequestV", $symbol), crate::swift_entry_addr!($entry))),*]
        }
    };
}
// self = &request, except for initializers and conversions
methods! {
    obuntu_aot_req_init, b_init, "3url11cachePolicy15timeoutIntervalAcA3URLV_So017NSURLRequestCacheE0VSdtcfC", |f| {
        let r = new_request(f.arg(0));
        destroy(url(), f.arg(0));
        send(r, "setCachePolicy:", &[f.arg(1)]);
        set_real(r, "setTimeoutInterval:", f.f64_arg(0));
        wr64(f.indirect, r);
    };
    obuntu_aot_req_url, b_url, "3urlAA3URLVSgvg", |f| {
        let object = send(shared(f.self_), "URL", &[]);
        let found = object != 0 && from_objc::bridge(object, url(), f.indirect);
        store_nil(url(), f.indirect, !found);
    };
    obuntu_aot_req_set_url, b_set_url, "3urlAA3URLVSgvs", |f| {
        let value = Val::take(optional_of(url()), f.arg(0));
        set_from(f.self_, "setURL:", url(), value.p());
    };
    obuntu_aot_req_method, b_method, "10httpMethodSSSgvg", |f| {
        let v = send(shared(f.self_), "HTTPMethod", &[]);
        give_optional(f, string(), v);
    };
    obuntu_aot_req_set_method, b_set_method, "10httpMethodSSSgvs", |f| set_optional(f, "setHTTPMethod:", string(), 0);
    obuntu_aot_req_body, b_body, "8httpBodyAA4DataVSgvg", |f| {
        let v = send(shared(f.self_), "HTTPBody", &[]);
        give_optional(f, data(), v);
    };
    obuntu_aot_req_set_body, b_set_body, "8httpBodyAA4DataVSgvs", |f| set_optional(f, "setHTTPBody:", data(), 0);
    // _modify: arg0 = the coroutine's buffer; yields a copy that is put back afterwards
    obuntu_aot_req_modify_body, b_modify_body, "8httpBodyAA4DataVSgvM", |f| {
        let copy = alloc(size_of(optional_of(data())), 7);
        let v = send(shared(f.self_), "HTTPBody", &[]);
        let found = v != 0 && from_objc::bridge(v, data(), copy);
        store_nil(data(), copy, !found);
        wr64(f.arg(0), copy);
        wr64(f.arg(0) + 8, f.self_);
        f.ret2(crate::swift_entry_addr!(obuntu_aot_req_modified_body) as u64, copy);
    };
    obuntu_aot_req_set_body_stream, b_set_stream, "14httpBodyStreamSo07NSInputE0CSgvs", |f| {
        send(own(f.self_), "setHTTPBodyStream:", &[f.arg(0)]);
        release(f.arg(0));
    };
    obuntu_aot_req_set_policy, b_set_policy, "11cachePolicySo017NSURLRequestCacheD0Vvs", |f| {
        send(own(f.self_), "setCachePolicy:", &[f.arg(0)]);
    };
    obuntu_aot_req_set_timeout, b_set_timeout, "15timeoutIntervalSdvs", |f| set_real(own(f.self_), "setTimeoutInterval:", f.f64_arg(0));
    obuntu_aot_req_set_cookies, b_set_cookies, "23httpShouldHandleCookiesSbvs", |f| {
        send(own(f.self_), "setHTTPShouldHandleCookies:", &[f.arg(0) & 1]);
    };
    obuntu_aot_req_set_pipelining, b_set_pipelining, "23httpShouldUsePipeliningSbvs", |f| {
        send(own(f.self_), "setHTTPShouldUsePipelining:", &[f.arg(0) & 1]);
    };
    obuntu_aot_req_set_constrained, b_set_constrained, "30allowsConstrainedNetworkAccessSbvs", |f| {
        send(own(f.self_), "setAllowsConstrainedNetworkAccess:", &[f.arg(0) & 1]);
    };
    obuntu_aot_req_headers, b_headers, "19allHTTPHeaderFieldsSDyS2SGSgvg", |f| {
        let name = "SDyS2SG";
        let dictionary = crate::type_names::resolve_type_name(name.as_ptr(), name.len(), 0, std::ptr::null()).unwrap_or_else(|| fatal("no dictionary type")) as u64;
        let v = send(shared(f.self_), "allHTTPHeaderFields", &[]);
        give_optional(f, dictionary, v);
    };
    // value(forHTTPHeaderField:): arg0-1 = the field
    obuntu_aot_req_value, b_value, "5value18forHTTPHeaderFieldSSSgSS_tF", |f| {
        let field = string_argument(f, 0);
        let v = send(shared(f.self_), "valueForHTTPHeaderField:", &[field]);
        give_optional(f, string(), v);
        release(field);
    };
    // arg0-1 = the value, arg2-3 = the field
    obuntu_aot_req_set_value, b_set_value, "8setValue_18forHTTPHeaderFieldySSSg_SStF", |f| header(f, "setValue:forHTTPHeaderField:");
    obuntu_aot_req_add_value, b_add_value, "8addValue_18forHTTPHeaderFieldySS_SStF", |f| header(f, "addValue:forHTTPHeaderField:");
    obuntu_aot_req_to_objc, b_to_objc, "19_bridgeToObjectiveCSo12NSURLRequestCyF", |f| f.ret1(send(shared(f.self_), "copy", &[]));
    obuntu_aot_req_from_objc, b_from_objc, "36_unconditionallyBridgeFromObjectiveCyACSo12NSURLRequestCSgFZ", |f| {
        if f.arg(0) == 0 {
            fatal("a URL request was expected and there is none");
        }
        wr64(f.indirect, send(f.arg(0), "mutableCopy", &[]));
    };
    obuntu_aot_req_description, b_description, "11descriptionSSvg", |f| {
        let address = send(send(shared(f.self_), "URL", &[]), "absoluteString", &[]);
        let mut words = [0u64; 2];
        if address == 0 || !from_objc::bridge(address, string(), words.as_mut_ptr() as u64) {
            let s = crate::stdlib::SwiftString::from_bytes(b"url: nil");
            words = [s.count_and_flags, s.object];
        }
        f.ret2(words[0], words[1]);
    };
}
fn header(f: &SwiftFrame, message: &str) {
    let (value, field) = (string_argument(f, 0), string_argument(f, 2));
    send(own(f.self_), message, &[value, field]);
    release(value);
    release(field);
}
// arg0 = the buffer; the change stands however the caller ended
extern "C" fn body_modified(f: &mut SwiftFrame) {
    let (copy, request) = (rd64(f.arg(0)), rd64(f.arg(0) + 8));
    set_from(request, "setHTTPBody:", data(), copy);
    destroy(optional_of(data()), copy);
    dealloc(copy);
}
crate::swift_entry!(obuntu_aot_req_modified_body, body_modified);

// ---------------------------------------------------------------- URLSession, async

/// A heap-allocated, reference-counted block that invokes `body` at most once and stays
/// valid until every owner calls `_Block_release` (never self-freeing inside `invoke`).
fn once_block(body: impl FnOnce([u64; 3]) + Send + 'static) -> *mut c_void {
    let body = std::sync::Mutex::new(Some(body));
    obuntu_abi_objc::blocks::host_block(3, move |a| {
        if let Some(f) = body.lock().unwrap().take() {
            f([a[0], a[1], a[2]]);
        }
    })
}

/// What a transfer ended with: its data or file, the response and the error, each +1 or 0.
type Ended = [u64; 3];

/// Starts the session task `message` makes for `first` (and `second`), waits for it and calls
/// `after`. Cancelling the Swift task cancels the transfer, which then ends with an error.
fn transfer(session: u64, message: &str, objects: [u64; 2], delegate: u64, after: impl FnOnce(Ended) + 'static) {
    static NEXT: std::sync::Mutex<Vec<(u64, State)>> = std::sync::Mutex::new(Vec::new());
    static IDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    /// Whichever comes first: the task waiting, or the transfer ending.
    enum State {
        Waiting(crate::concurrency::Parked),
        Over,
    }
    let id = IDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let result: std::sync::Arc<std::sync::Mutex<Ended>> = Default::default();
    let theirs = result.clone();
    let block = once_block(move |r| {
        *theirs.lock().unwrap() = r.map(|o| objc_retain(o as *mut c_void) as u64);
        let mut all = NEXT.lock().unwrap();
        match all.iter().position(|e| e.0 == id) {
            Some(at) => {
                let State::Waiting(p) = all.remove(at).1 else { return };
                drop(all);
                p.wake();
            }
            None => all.push((id, State::Over)),
        }
    });
    let args = if objects[1] != 0 { vec![objects[0], objects[1], block as u64] } else { vec![objects[0], block as u64] };
    let transfer = retain(send(session, message, &args));
    obuntu_abi_objc::blocks::block_release(block);
    objects.into_iter().for_each(release);
    if delegate != 0 {
        send(transfer, "setDelegate:", &[delegate]);
    }
    let record = on_cancel(move || {
        send(transfer, "cancel", &[]);
    });
    send(transfer, "resume", &[]);
    let finish = move || {
        remove_cancellation_handler(record);
        release(transfer);
        let ended = std::mem::take(&mut *result.lock().unwrap());
        after(ended);
    };
    let mut all = NEXT.lock().unwrap();
    if let Some(at) = all.iter().position(|e| e.0 == id) {
        all.remove(at);
        drop(all);
        return finish();
    }
    all.push((id, State::Waiting(park(finish))));
}

/// Finishes with `(Data, URLResponse)`.
fn finish_data(ctx: u64, [found, response, error]: Ended) {
    if error != 0 {
        release(found);
        release(response);
        return finish_with_error(ctx, &[], error);
    }
    let mut d = [0u64; 2];
    if found == 0 || !from_objc::bridge(found, data(), d.as_mut_ptr() as u64) {
        let empty = crate::data_overlay::swift_data_init_empty();
        d = [empty.w0, empty.w1];
    }
    release(found);
    finish_with_error(ctx, &[d[0], d[1], response], 0);
}
/// Finishes with `(URL, URLResponse)`, the file's address by address.
fn finish_file(ctx: u64, to: u64, [file, response, error]: Ended) {
    if error != 0 {
        release(file);
        release(response);
        return finish_with_error(ctx, &[], error);
    }
    if file == 0 || !from_objc::bridge(file, url(), to) {
        fatal("a download ended without a file");
    }
    release(file);
    finish_with_error(ctx, &[response], 0);
}
fn request_object(p: u64) -> u64 {
    retain(rd64(p))
}
macro_rules! transfers {
    ($($entry:ident, $body:ident, $symbol:literal, |$f:ident, $ctx:ident| $e:expr;)*) => {
        $(
            extern "C" fn $body($f: &mut SwiftFrame) {
                let $ctx = $f.async_ctx;
                $e
            }
            crate::swift_async_entry!($entry, $body);
        )*
        fn register_transfers(syms: &mut HashMap<&'static str, usize>) {
            $(async_symbol(syms, concat!("_$sSo12NSURLSessionC10FoundationE", $symbol), crate::swift_entry_addr!($entry));)*
        }
    };
}
// self = the session
transfers! {
    // arg0 = &request, arg1 = delegate
    obuntu_aot_session_data, t_data, "4data3for8delegateAC4DataV_So13NSURLResponseCtAC10URLRequestV_So0A12TaskDelegate_pSgtYaKF", |f, ctx|
        transfer(f.self_, "dataTaskWithRequest:completionHandler:", [request_object(f.arg(0)), 0], f.arg(1), move |r| finish_data(ctx, r));
    obuntu_aot_session_data_url, t_data_url, "4data4from8delegateAC4DataV_So13NSURLResponseCtAC3URLV_So0A12TaskDelegate_pSgtYaKF", |f, ctx|
        transfer(f.self_, "dataTaskWithURL:completionHandler:", [to_objc(url(), f.arg(0)), 0], f.arg(1), move |r| finish_data(ctx, r));
    // arg0 = &request, arg1-2 = data, arg3 = delegate
    obuntu_aot_session_upload, t_upload, "6upload3for4from8delegateAC4DataV_So13NSURLResponseCtAC10URLRequestV_AISo0A12TaskDelegate_pSgtYaKF", |f, ctx| {
        let words = [f.arg(1), f.arg(2)];
        let body = to_objc(data(), words.as_ptr() as u64);
        transfer(f.self_, "uploadTaskWithRequest:fromData:completionHandler:", [request_object(f.arg(0)), body], f.arg(3), move |r| finish_data(ctx, r));
    };
    // arg0 = &request, arg1 = &file, arg2 = delegate
    obuntu_aot_session_upload_file, t_upload_file, "6upload3for8fromFile8delegateAC4DataV_So13NSURLResponseCtAC10URLRequestV_AC3URLVSo0A12TaskDelegate_pSgtYaKF", |f, ctx|
        transfer(f.self_, "uploadTaskWithRequest:fromFile:completionHandler:", [request_object(f.arg(0)), to_objc(url(), f.arg(1))], f.arg(2), move |r| finish_data(ctx, r));
    // arg0 = &result URL, arg1 = &request, arg2 = delegate
    obuntu_aot_session_download, t_download, "8download3for8delegateAC3URLV_So13NSURLResponseCtAC10URLRequestV_So0A12TaskDelegate_pSgtYaKF", |f, ctx| {
        let to = f.arg(0);
        transfer(f.self_, "downloadTaskWithRequest:completionHandler:", [request_object(f.arg(1)), 0], f.arg(2), move |r| finish_file(ctx, to, r));
    };
    obuntu_aot_session_download_url, t_download_url, "8download4from8delegateAC3URLV_So13NSURLResponseCtAH_So0A12TaskDelegate_pSgtYaKF", |f, ctx| {
        let to = f.arg(0);
        transfer(f.self_, "downloadTaskWithURL:completionHandler:", [to_objc(url(), f.arg(1)), 0], f.arg(2), move |r| finish_file(ctx, to, r));
    };
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let described = conformance::define(descriptor_of(request_type()), known_protocol("s23CustomStringConvertibleP"), None, |_| {
        vec![(1, crate::swift_entry_addr!(obuntu_aot_req_description) as u64)]
    });
    syms.extend(method_symbols());
    syms.extend([
        ("_$s10Foundation10URLRequestVMa", accessor as *const () as usize),
        ("_$s10Foundation10URLRequestVMn", descriptor_of(request_type()) as usize),
        ("_$s10Foundation10URLRequestVN", request_type() as usize),
        ("_$s10Foundation10URLRequestVs23CustomStringConvertibleAAMc", described as usize),
    ]);
    register_transfers(syms);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn symbols() -> &'static HashMap<&'static str, usize> {
        static S: OnceLock<HashMap<&'static str, usize>> = OnceLock::new();
        S.get_or_init(|| {
            let mut s = HashMap::new();
            crate::register_symbols(&mut s);
            s
        })
    }
    fn method(name: &str) -> u64 {
        symbols()[format!("_$s10Foundation10URLRequestV{name}").as_str()] as u64
    }
    fn swift(s: &str) -> crate::stdlib::SwiftString {
        crate::stdlib::SwiftString::from_bytes(s.as_bytes())
    }
    /// A request for `address`, made the way apps do.
    fn request(address: &str) -> [u64; 1] {
        let text = obuntu_abi_foundation::strings::nsstring_from_str(address) as u64;
        let class = obuntu_abi_objc::runtime::objc_getClass(c"NSURL".as_ptr()) as u64;
        let mut location = [0u64; 1];
        assert!(from_objc::bridge(send(class, "URLWithString:", &[text]), url(), location.as_mut_ptr() as u64));
        let mut r = [0u64; 1];
        let init = method("3url11cachePolicy15timeoutIntervalAcA3URLV_So017NSURLRequestCacheE0VSdtcfC");
        call_fp(init, 0, r.as_mut_ptr() as u64, &[location.as_ptr() as u64, 0], &[30.0]);
        r
    }

    #[test]
    fn requests_are_values() {
        symbols();
        let first = request("http://127.0.0.1/a");
        let second = [retain(first[0])];
        let (v, k) = (swift("token"), swift("Authorization"));
        let set = method("8setValue_18forHTTPHeaderFieldySSSg_SStF");
        call(set, second.as_ptr() as u64, 0, &[v.count_and_flags, v.object, k.count_and_flags, k.object]);
        let get = |r: &[u64; 1]| {
            let s = call(method("5value18forHTTPHeaderFieldSSSgSS_tF"), r.as_ptr() as u64, 0, &[k.count_and_flags, k.object]).ints;
            (s[1] != 0).then(|| crate::stdlib::SwiftString { count_and_flags: s[0], object: s[1] }.to_utf8_string())
        };
        assert_eq!((get(&first), get(&second)), (None, Some("token".to_owned())));
    }

    #[test]
    fn a_task_waits_for_the_answer_of_a_server() {
        symbols();
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/hello", server.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut c, _) = server.accept().unwrap();
            let _ = c.read(&mut [0u8; 2048]);
            c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello").unwrap();
        });
        let r = request(&address);
        let (tell, answer) = std::sync::mpsc::channel();
        let tell = std::sync::Mutex::new(tell);
        crate::concurrency::spawn_host(move |ctx| {
            let r = r;
            let class = obuntu_abi_objc::runtime::objc_getClass(c"NSURLSession".as_ptr()) as u64;
            let session = send(class, "sharedSession", &[]);
            let tell = tell.lock().unwrap().clone();
            let name = "_$sSo12NSURLSessionC10FoundationE4data3for8delegateAC4DataV_So13NSURLResponseCtAC10URLRequestV_So0A12TaskDelegate_pSgtYaKFTu";
            crate::concurrency::call_async(symbols()[name] as u64, ctx, session, &[r.as_ptr() as u64, 0], Box::new(move |o| {
                let words = [o.ints[0], o.ints[1]];
                tell.send((o.error, crate::data_overlay::bytes_at(words.as_ptr() as u64), send(o.ints[2], "statusCode", &[]))).unwrap();
                crate::concurrency::finish_with(ctx, &[]);
            }));
        });
        let (error, body, status) = answer.recv_timeout(std::time::Duration::from_secs(20)).unwrap();
        assert_eq!((error, body.as_slice(), status), (0, &b"hello"[..], 200));
    }

    #[test]
    fn once_block_stays_valid_until_released() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        let seen = Arc::new(AtomicUsize::new(0));
        let seen_in = Arc::clone(&seen);
        let blk = once_block(move |args| {
            seen_in.fetch_add((args[0] + args[1] + args[2]) as usize, Ordering::SeqCst);
        });
        let retained = obuntu_abi_objc::blocks::block_copy(blk);
        assert_eq!(retained, blk);
        // Caller releases its creation ref; `retained` still owns the block.
        obuntu_abi_objc::blocks::block_release(blk);
        let invoke: extern "C" fn(*mut c_void, u64, u64, u64) =
            unsafe { std::mem::transmute(*((retained as *const usize).add(2))) };
        invoke(retained, 10, 20, 30);
        // Invoking must NOT have freed the block: a second call is a no-op and `block_release`
        // still sees a valid refcounted malloc block (`BLOCK_NEEDS_FREE | rc=2`).
        invoke(retained, 1, 2, 3);
        let flags = unsafe { *((retained as *const u8).add(8) as *const i32) };
        assert_ne!(flags & obuntu_abi_objc::blocks::BLOCK_NEEDS_FREE, 0);
        assert_eq!(flags & obuntu_abi_objc::blocks::BLOCK_IS_GLOBAL, 0);
        assert_eq!(flags & obuntu_abi_objc::blocks::BLOCK_REFCOUNT_MASK, 2);
        obuntu_abi_objc::blocks::block_release(retained);
        assert_eq!(seen.load(Ordering::SeqCst), 60);
    }
}
