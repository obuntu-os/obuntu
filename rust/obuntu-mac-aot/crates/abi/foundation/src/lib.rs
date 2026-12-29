#![allow(non_snake_case)]
//! Thin Objective-C Foundation ABI crate (`Foundation.framework`) for Obuntu Mac AOT.

pub mod collections;
pub mod collections_ext;
pub mod charset;
mod cf_api;
mod cf_http;
mod cf_message_port;
mod cf_more;
mod cf_region;
mod cf_strings;
mod connections;
mod text_converter;
mod login_items;
mod collections_more;
mod common_calls;
mod ports;
mod run_loops;
mod archiver;
mod entries;
mod transformers;
pub mod defaults;
pub mod strings_more;
pub mod kvc;
mod cf_socket;
mod encodings;
mod string_search;
pub mod toll_free;
pub mod attributed;
mod process;
mod progress;
pub mod proxies;
mod reach;
pub mod undo;
pub mod file_wrapper;
pub mod plurals;
pub mod apple_descriptor;
mod url_cache;
pub mod extras;
pub mod invocation;
pub mod foundation_ext;
mod calendar;
pub mod containers;
mod equality;
pub mod icu;
pub mod format;
pub mod formatters;
pub mod regex;
pub mod geometry;
pub mod http_client;
pub mod item_provider;
pub mod json;
pub mod locks;
pub mod net_archive;
pub mod notifications;
pub mod nsobject_ext;
pub mod operation;
pub mod payload;
pub mod predicate;
mod property_list;
pub mod props;
pub mod services;
pub mod string_constants;
pub mod streams;
pub mod strings;
pub mod strings_ext;
pub mod system;
pub mod url_components;
pub mod url;
pub mod files;
mod folders;
pub mod volumes;
pub mod cookies;
pub mod decimal;
pub mod data_detector;
pub mod file_coordinator;
pub mod host;
pub mod notification_queue;
pub mod orthography;
pub mod xml;
pub mod credentials;
pub mod url_date;
pub mod url_session;
pub mod user_activity;
mod xpc_connection;
mod apple_store_frameworks;
pub mod uttypes;
mod boxed;
pub mod values;
pub mod support;
mod op_queue;
mod variadics;

use std::collections::HashMap;
use std::sync::OnceLock;

static FOUNDATION_INIT: OnceLock<()> = OnceLock::new();

/// Register all Foundation Objective-C classes into `obuntu-abi-objc`'s class registry.
/// Safe to call multiple times (idempotent).
pub fn init_foundation_classes() {
    FOUNDATION_INIT.get_or_init(|| {
        let (cf_base, cf_ext) = obuntu_abi_darwin::sysctl::cf_isa_addrs();
        obuntu_abi_objc::runtime::register_cf_isa(cf_base, cf_ext);
        obuntu_abi_objc::runtime::register_cf_const_str_isa(
            obuntu_abi_darwin::cf_extra::cf_const_string_isa_addr(),
        );
        obuntu_abi_darwin::sysctl::set_object_counting(obuntu_abi_darwin::sysctl::ObjectCounting {
            is_object: |o| obuntu_abi_objc::runtime::is_objc_object(o),
            retain: obuntu_abi_objc::dispatch::objc_retain,
            release: obuntu_abi_objc::dispatch::objc_release,
        });
        toll_free::register();
        strings::register_string_classes();
        collections::register_collection_classes();
        system::register_system_classes();
        services::register_service_classes();
        json::register_json_classes();
        extras::register_extra_classes();
        calendar::register();
        formatters::register();
        charset::register();
        attributed::register();
        regex::register();
        process::register();
        progress::register();
        undo::register();
        streams::init();
        cf_more::init();
        login_items::register();
        run_loops::register();
        ports::register();
        connections::register();
        url_cache::register();
        locks::register_lock_classes();
        url_components::register_url_components_classes();
        collections_ext::register();
        strings_ext::register();
        string_search::register();
        operation::register();
        nsobject_ext::register();
        user_activity::register();
        foundation_ext::register();
        cookies::register();
        credentials::register();
        url_session::register();
        containers::register();
        variadics::register();
        equality::register();
        property_list::register();
        predicate::register();
        files::register();
        common_calls::register();
        folders::register();
        volumes::register();
        decimal::register();
        data_detector::register();
        file_coordinator::register();
        host::register();
        notification_queue::register();
        orthography::register();
        xml::parser::register();
        xml::document::register();
        file_wrapper::register();
        apple_descriptor::register();
        archiver::register();
        strings_more::register();
        collections_more::register();
        kvc::register();
        obuntu_abi_darwin::oslog::set_describe(|o| support::pooled(|| support::string(support::send(o, "description", &[])).unwrap_or_default()));
        transformers::register();
        uttypes::register();
        notifications::register();
        item_provider::register();
        apple_store_frameworks::register();
    });
}

const CLASS_SYMBOLS: &[(&str, &str, &str)] = &[
    ("NSString", "_OBJC_CLASS_$_NSString", "_OBJC_METACLASS_$_NSString"),
    ("NSMutableString", "_OBJC_CLASS_$_NSMutableString", "_OBJC_METACLASS_$_NSMutableString"),
    ("NSValue", "_OBJC_CLASS_$_NSValue", "_OBJC_METACLASS_$_NSValue"),
    ("NSNumber", "_OBJC_CLASS_$_NSNumber", "_OBJC_METACLASS_$_NSNumber"),
    ("NSArray", "_OBJC_CLASS_$_NSArray", "_OBJC_METACLASS_$_NSArray"),
    ("NSMutableArray", "_OBJC_CLASS_$_NSMutableArray", "_OBJC_METACLASS_$_NSMutableArray"),
    ("NSDictionary", "_OBJC_CLASS_$_NSDictionary", "_OBJC_METACLASS_$_NSDictionary"),
    ("NSMutableDictionary", "_OBJC_CLASS_$_NSMutableDictionary", "_OBJC_METACLASS_$_NSMutableDictionary"),
    ("NSSet", "_OBJC_CLASS_$_NSSet", "_OBJC_METACLASS_$_NSSet"),
    ("NSMutableSet", "_OBJC_CLASS_$_NSMutableSet", "_OBJC_METACLASS_$_NSMutableSet"),
    ("NSData", "_OBJC_CLASS_$_NSData", "_OBJC_METACLASS_$_NSData"),
    ("NSMutableData", "_OBJC_CLASS_$_NSMutableData", "_OBJC_METACLASS_$_NSMutableData"),
    ("NSURL", "_OBJC_CLASS_$_NSURL", "_OBJC_METACLASS_$_NSURL"),
    ("NSURLComponents", "_OBJC_CLASS_$_NSURLComponents", "_OBJC_METACLASS_$_NSURLComponents"),
    ("NSDate", "_OBJC_CLASS_$_NSDate", "_OBJC_METACLASS_$_NSDate"),
    ("NSNotification", "_OBJC_CLASS_$_NSNotification", "_OBJC_METACLASS_$_NSNotification"),
    ("NSNotificationCenter", "_OBJC_CLASS_$_NSNotificationCenter", "_OBJC_METACLASS_$_NSNotificationCenter"),
    ("NSTimer", "_OBJC_CLASS_$_NSTimer", "_OBJC_METACLASS_$_NSTimer"),
    ("NSRunLoop", "_OBJC_CLASS_$_NSRunLoop", "_OBJC_METACLASS_$_NSRunLoop"),
    ("NSThread", "_OBJC_CLASS_$_NSThread", "_OBJC_METACLASS_$_NSThread"),
    ("NSOperationQueue", "_OBJC_CLASS_$_NSOperationQueue", "_OBJC_METACLASS_$_NSOperationQueue"),
    ("NSBundle", "_OBJC_CLASS_$_NSBundle", "_OBJC_METACLASS_$_NSBundle"),
    ("NSFileManager", "_OBJC_CLASS_$_NSFileManager", "_OBJC_METACLASS_$_NSFileManager"),
    ("NSUserDefaults", "_OBJC_CLASS_$_NSUserDefaults", "_OBJC_METACLASS_$_NSUserDefaults"),
    ("NSProcessInfo", "_OBJC_CLASS_$_NSProcessInfo", "_OBJC_METACLASS_$_NSProcessInfo"),
    ("NSURLSession", "_OBJC_CLASS_$_NSURLSession", "_OBJC_METACLASS_$_NSURLSession"),
    ("NSURLSessionTask", "_OBJC_CLASS_$_NSURLSessionTask", "_OBJC_METACLASS_$_NSURLSessionTask"),
    ("NSKeyedUnarchiver", "_OBJC_CLASS_$_NSKeyedUnarchiver", "_OBJC_METACLASS_$_NSKeyedUnarchiver"),
    ("NSLocale", "_OBJC_CLASS_$_NSLocale", "_OBJC_METACLASS_$_NSLocale"),
    ("NSAutoreleasePool", "_OBJC_CLASS_$_NSAutoreleasePool", "_OBJC_METACLASS_$_NSAutoreleasePool"),
    ("NSConstantArray", "_OBJC_CLASS_$_NSConstantArray", "_OBJC_METACLASS_$_NSConstantArray"),
    ("NSConstantDictionary", "_OBJC_CLASS_$_NSConstantDictionary", "_OBJC_METACLASS_$_NSConstantDictionary"),
    ("NSConstantIntegerNumber", "_OBJC_CLASS_$_NSConstantIntegerNumber", "_OBJC_METACLASS_$_NSConstantIntegerNumber"),
    ("NSConstantDoubleNumber", "_OBJC_CLASS_$_NSConstantDoubleNumber", "_OBJC_METACLASS_$_NSConstantDoubleNumber"),
    ("NSUUID", "_OBJC_CLASS_$_NSUUID", "_OBJC_METACLASS_$_NSUUID"),
    ("NSError", "_OBJC_CLASS_$_NSError", "_OBJC_METACLASS_$_NSError"),
    ("NSException", "_OBJC_CLASS_$_NSException", "_OBJC_METACLASS_$_NSException"),
    ("NSAssertionHandler", "_OBJC_CLASS_$_NSAssertionHandler", "_OBJC_METACLASS_$_NSAssertionHandler"),
    ("NSTimeZone", "_OBJC_CLASS_$_NSTimeZone", "_OBJC_METACLASS_$_NSTimeZone"),
    ("NSDateComponents", "_OBJC_CLASS_$_NSDateComponents", "_OBJC_METACLASS_$_NSDateComponents"),
    ("NSCalendar", "_OBJC_CLASS_$_NSCalendar", "_OBJC_METACLASS_$_NSCalendar"),
    ("NSCharacterSet", "_OBJC_CLASS_$_NSCharacterSet", "_OBJC_METACLASS_$_NSCharacterSet"),
    ("NSDateFormatter", "_OBJC_CLASS_$_NSDateFormatter", "_OBJC_METACLASS_$_NSDateFormatter"),
    ("NSNull", "_OBJC_CLASS_$_NSNull", "_OBJC_METACLASS_$_NSNull"),
    ("NSJSONSerialization", "_OBJC_CLASS_$_NSJSONSerialization", "_OBJC_METACLASS_$_NSJSONSerialization"),
    ("NSPropertyListSerialization", "_OBJC_CLASS_$_NSPropertyListSerialization", "_OBJC_METACLASS_$_NSPropertyListSerialization"),
    ("NSKeyedArchiver", "_OBJC_CLASS_$_NSKeyedArchiver", "_OBJC_METACLASS_$_NSKeyedArchiver"),
    ("NSURLResponse", "_OBJC_CLASS_$_NSURLResponse", "_OBJC_METACLASS_$_NSURLResponse"),
    ("NSHTTPURLResponse", "_OBJC_CLASS_$_NSHTTPURLResponse", "_OBJC_METACLASS_$_NSHTTPURLResponse"),
    ("NSMethodSignature", "_OBJC_CLASS_$_NSMethodSignature", "_OBJC_METACLASS_$_NSMethodSignature"),
    ("NSProxy", "_OBJC_CLASS_$_NSProxy", "_OBJC_METACLASS_$_NSProxy"),
    ("NSInvocation", "_OBJC_CLASS_$_NSInvocation", "_OBJC_METACLASS_$_NSInvocation"),
    ("NSAppleEventDescriptor", "_OBJC_CLASS_$_NSAppleEventDescriptor", "_OBJC_METACLASS_$_NSAppleEventDescriptor"),
    ("NSFileWrapper", "_OBJC_CLASS_$_NSFileWrapper", "_OBJC_METACLASS_$_NSFileWrapper"),
    ("NSAppleEventManager", "_OBJC_CLASS_$_NSAppleEventManager", "_OBJC_METACLASS_$_NSAppleEventManager"),
    ("NSURLRequest", "_OBJC_CLASS_$_NSURLRequest", "_OBJC_METACLASS_$_NSURLRequest"),
    ("NSMutableURLRequest", "_OBJC_CLASS_$_NSMutableURLRequest", "_OBJC_METACLASS_$_NSMutableURLRequest"),
    ("NSURLSessionConfiguration", "_OBJC_CLASS_$_NSURLSessionConfiguration", "_OBJC_METACLASS_$_NSURLSessionConfiguration"),
    ("NSCachedURLResponse", "_OBJC_CLASS_$_NSCachedURLResponse", "_OBJC_METACLASS_$_NSCachedURLResponse"),
    ("NSMutableCharacterSet", "_OBJC_CLASS_$_NSMutableCharacterSet", "_OBJC_METACLASS_$_NSMutableCharacterSet"),
    ("NSUndoManager", "_OBJC_CLASS_$_NSUndoManager", "_OBJC_METACLASS_$_NSUndoManager"),
    ("NSURLCache", "_OBJC_CLASS_$_NSURLCache", "_OBJC_METACLASS_$_NSURLCache"),
    ("NSISO8601DateFormatter", "_OBJC_CLASS_$_NSISO8601DateFormatter", "_OBJC_METACLASS_$_NSISO8601DateFormatter"),
    ("NSDateInterval", "_OBJC_CLASS_$_NSDateInterval", "_OBJC_METACLASS_$_NSDateInterval"),
    ("NSFormatter", "_OBJC_CLASS_$_NSFormatter", "_OBJC_METACLASS_$_NSFormatter"),
    ("NSByteCountFormatter", "_OBJC_CLASS_$_NSByteCountFormatter", "_OBJC_METACLASS_$_NSByteCountFormatter"),
    ("NSDateComponentsFormatter", "_OBJC_CLASS_$_NSDateComponentsFormatter", "_OBJC_METACLASS_$_NSDateComponentsFormatter"),
    ("NSRelativeDateTimeFormatter", "_OBJC_CLASS_$_NSRelativeDateTimeFormatter", "_OBJC_METACLASS_$_NSRelativeDateTimeFormatter"),
    ("NSListFormatter", "_OBJC_CLASS_$_NSListFormatter", "_OBJC_METACLASS_$_NSListFormatter"),
    ("NSMeasurementFormatter", "_OBJC_CLASS_$_NSMeasurementFormatter", "_OBJC_METACLASS_$_NSMeasurementFormatter"),
    ("NSMeasurement", "_OBJC_CLASS_$_NSMeasurement", "_OBJC_METACLASS_$_NSMeasurement"),
    ("NSUnit", "_OBJC_CLASS_$_NSUnit", "_OBJC_METACLASS_$_NSUnit"),
    ("NSDimension", "_OBJC_CLASS_$_NSDimension", "_OBJC_METACLASS_$_NSDimension"),
    ("NSUnitTemperature", "_OBJC_CLASS_$_NSUnitTemperature", "_OBJC_METACLASS_$_NSUnitTemperature"),
    ("NSUnitDuration", "_OBJC_CLASS_$_NSUnitDuration", "_OBJC_METACLASS_$_NSUnitDuration"),
    ("NSUnitInformationStorage", "_OBJC_CLASS_$_NSUnitInformationStorage", "_OBJC_METACLASS_$_NSUnitInformationStorage"),
    ("NSDataDetector", "_OBJC_CLASS_$_NSDataDetector", "_OBJC_METACLASS_$_NSDataDetector"),
    ("NSHost", "_OBJC_CLASS_$_NSHost", "_OBJC_METACLASS_$_NSHost"),
    ("NSNotificationQueue", "_OBJC_CLASS_$_NSNotificationQueue", "_OBJC_METACLASS_$_NSNotificationQueue"),
    ("NSNumberFormatter", "_OBJC_CLASS_$_NSNumberFormatter", "_OBJC_METACLASS_$_NSNumberFormatter"),
    ("NSPipe", "_OBJC_CLASS_$_NSPipe", "_OBJC_METACLASS_$_NSPipe"),
    ("NSFileHandle", "_OBJC_CLASS_$_NSFileHandle", "_OBJC_METACLASS_$_NSFileHandle"),
    ("NSProgress", "_OBJC_CLASS_$_NSProgress", "_OBJC_METACLASS_$_NSProgress"),
    ("NSScanner", "_OBJC_CLASS_$_NSScanner", "_OBJC_METACLASS_$_NSScanner"),
    ("NSRegularExpression", "_OBJC_CLASS_$_NSRegularExpression", "_OBJC_METACLASS_$_NSRegularExpression"),
    ("NSPropertyListSerialization", "_OBJC_CLASS_$_NSPropertyListSerialization", "_OBJC_METACLASS_$_NSPropertyListSerialization"),
    ("NSCompoundPredicate", "_OBJC_CLASS_$_NSCompoundPredicate", "_OBJC_METACLASS_$_NSCompoundPredicate"),
    ("NSComparisonPredicate", "_OBJC_CLASS_$_NSComparisonPredicate", "_OBJC_METACLASS_$_NSComparisonPredicate"),
    ("NSExpression", "_OBJC_CLASS_$_NSExpression", "_OBJC_METACLASS_$_NSExpression"),
    ("NSSortDescriptor", "_OBJC_CLASS_$_NSSortDescriptor", "_OBJC_METACLASS_$_NSSortDescriptor"),
    ("NSOrderedSet", "_OBJC_CLASS_$_NSOrderedSet", "_OBJC_METACLASS_$_NSOrderedSet"),
    ("NSMutableOrderedSet", "_OBJC_CLASS_$_NSMutableOrderedSet", "_OBJC_METACLASS_$_NSMutableOrderedSet"),
    ("NSCountedSet", "_OBJC_CLASS_$_NSCountedSet", "_OBJC_METACLASS_$_NSCountedSet"),
    ("NSMapTable", "_OBJC_CLASS_$_NSMapTable", "_OBJC_METACLASS_$_NSMapTable"),
    ("NSHashTable", "_OBJC_CLASS_$_NSHashTable", "_OBJC_METACLASS_$_NSHashTable"),
    ("NSPointerArray", "_OBJC_CLASS_$_NSPointerArray", "_OBJC_METACLASS_$_NSPointerArray"),
    ("NSCache", "_OBJC_CLASS_$_NSCache", "_OBJC_METACLASS_$_NSCache"),
    ("NSIndexSet", "_OBJC_CLASS_$_NSIndexSet", "_OBJC_METACLASS_$_NSIndexSet"),
    ("NSMutableIndexSet", "_OBJC_CLASS_$_NSMutableIndexSet", "_OBJC_METACLASS_$_NSMutableIndexSet"),
    ("NSIndexPath", "_OBJC_CLASS_$_NSIndexPath", "_OBJC_METACLASS_$_NSIndexPath"),
    ("NSPredicate", "_OBJC_CLASS_$_NSPredicate", "_OBJC_METACLASS_$_NSPredicate"),
    ("NSTask", "_OBJC_CLASS_$_NSTask", "_OBJC_METACLASS_$_NSTask"),
    ("NSEnumerator", "_OBJC_CLASS_$_NSEnumerator", "_OBJC_METACLASS_$_NSEnumerator"),
    ("NSDirectoryEnumerator", "_OBJC_CLASS_$_NSDirectoryEnumerator", "_OBJC_METACLASS_$_NSDirectoryEnumerator"),
    ("NSLock", "_OBJC_CLASS_$_NSLock", "_OBJC_METACLASS_$_NSLock"),
    ("NSOperation", "_OBJC_CLASS_$_NSOperation", "_OBJC_METACLASS_$_NSOperation"),
    ("NSUserActivity", "_OBJC_CLASS_$_NSUserActivity", "_OBJC_METACLASS_$_NSUserActivity"),
    ("NSBlockOperation", "_OBJC_CLASS_$_NSBlockOperation", "_OBJC_METACLASS_$_NSBlockOperation"),
    ("NSRecursiveLock", "_OBJC_CLASS_$_NSRecursiveLock", "_OBJC_METACLASS_$_NSRecursiveLock"),
    ("NSCondition", "_OBJC_CLASS_$_NSCondition", "_OBJC_METACLASS_$_NSCondition"),
    ("NSURLComponents", "_OBJC_CLASS_$_NSURLComponents", "_OBJC_METACLASS_$_NSURLComponents"),
    ("NSURLQueryItem", "_OBJC_CLASS_$_NSURLQueryItem", "_OBJC_METACLASS_$_NSURLQueryItem"),
    ("SMAppService", "_OBJC_CLASS_$_SMAppService", "_OBJC_METACLASS_$_SMAppService"),
    ("LAContext", "_OBJC_CLASS_$_LAContext", "_OBJC_METACLASS_$_LAContext"),
    ("CWWiFiClient", "_OBJC_CLASS_$_CWWiFiClient", "_OBJC_METACLASS_$_CWWiFiClient"),
    ("CWInterface", "_OBJC_CLASS_$_CWInterface", "_OBJC_METACLASS_$_CWInterface"),
    ("CWChannel", "_OBJC_CLASS_$_CWChannel", "_OBJC_METACLASS_$_CWChannel"),
    ("CBCentralManager", "_OBJC_CLASS_$_CBCentralManager", "_OBJC_METACLASS_$_CBCentralManager"),
    ("CBPeripheral", "_OBJC_CLASS_$_CBPeripheral", "_OBJC_METACLASS_$_CBPeripheral"),
    ("CBService", "_OBJC_CLASS_$_CBService", "_OBJC_METACLASS_$_CBService"),
    ("CBCharacteristic", "_OBJC_CLASS_$_CBCharacteristic", "_OBJC_METACLASS_$_CBCharacteristic"),
    ("CBUUID", "_OBJC_CLASS_$_CBUUID", "_OBJC_METACLASS_$_CBUUID"),
    ("IOBluetoothDevice", "_OBJC_CLASS_$_IOBluetoothDevice", "_OBJC_METACLASS_$_IOBluetoothDevice"),
    ("CLLocationManager", "_OBJC_CLASS_$_CLLocationManager", "_OBJC_METACLASS_$_CLLocationManager"),
    ("NSBackgroundActivityScheduler", "_OBJC_CLASS_$_NSBackgroundActivityScheduler", "_OBJC_METACLASS_$_NSBackgroundActivityScheduler"),
    ("NSXPCConnection", "_OBJC_CLASS_$_NSXPCConnection", "_OBJC_METACLASS_$_NSXPCConnection"),
    ("NSXPCInterface", "_OBJC_CLASS_$_NSXPCInterface", "_OBJC_METACLASS_$_NSXPCInterface"),
    ("NSXPCListener", "_OBJC_CLASS_$_NSXPCListener", "_OBJC_METACLASS_$_NSXPCListener"),
    ("NSXPCListenerEndpoint", "_OBJC_CLASS_$_NSXPCListenerEndpoint", "_OBJC_METACLASS_$_NSXPCListenerEndpoint"),
];

static UNCAUGHT_EXC_HANDLER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub extern "C" fn ns_get_uncaught_exception_handler() -> *const std::ffi::c_void {
    UNCAUGHT_EXC_HANDLER.load(std::sync::atomic::Ordering::Acquire) as *const std::ffi::c_void
}

pub extern "C" fn ns_set_uncaught_exception_handler(handler: *const std::ffi::c_void) {
    UNCAUGHT_EXC_HANDLER.store(handler as usize, std::sync::atomic::Ordering::Release);
}

/// Foundation's uncaught-exception handler (installed with `objc_setUncaughtExceptionHandler`,
/// as CoreFoundation does): logs the exception like macOS, then calls the app's
/// `NSSetUncaughtExceptionHandler` handler.
extern "C" fn foundation_uncaught_exception(exc: *mut std::ffi::c_void) {
    use obuntu_abi_objc::runtime::objc_msgSend;
    use obuntu_abi_objc::selector::intern_sel;
    let text = |sel: &str| {
        let s = objc_msgSend(exc, intern_sel(sel), 0, 0, 0, 0);
        strings::nsstring_to_string(s as *const std::ffi::c_void).unwrap_or_default()
    };
    eprintln!(
        "*** Terminating app due to uncaught exception '{}', reason: '{}'",
        text("name"),
        text("reason")
    );
    let h = UNCAUGHT_EXC_HANDLER.load(std::sync::atomic::Ordering::Acquire);
    if h != 0 {
        obuntu_abi_darwin::guest_call::call_c(h, &[exc as u64]);
    }
}

/// Apple Foundation `NSGetSizeAndAlignment(const char *typePtr, NSUInteger *sizep, NSUInteger *alignp)`.
/// Parses one Objective-C `@encode` type encoding, stores its 64-bit Darwin LP64 size and
/// alignment into `sizep`/`alignp` (when non-null), and returns a pointer just past it.
pub extern "C" fn ns_get_size_and_alignment(
    type_ptr: *const std::ffi::c_char,
    sizep: *mut usize,
    alignp: *mut usize,
) -> *const std::ffi::c_char {
    if type_ptr.is_null() {
        return type_ptr;
    }
    unsafe fn parse_one(mut p: *const u8) -> (*const u8, usize, usize) {
        unsafe {
            // Skip ObjC method/type qualifiers (`r`, `n`, `N`, `o`, `O`, `R`, `V`, `A`).
            while matches!(*p, b'r' | b'n' | b'N' | b'o' | b'O' | b'R' | b'V' | b'A') {
            p = p.add(1);
        }
        match *p {
            0 => (p, 0, 1),
            b'v' => (p.add(1), 0, 1),
            b'c' | b'C' | b'B' => (p.add(1), 1, 1),
            b's' | b'S' => (p.add(1), 2, 2),
            b'i' | b'I' | b'f' => (p.add(1), 4, 4),
            b'l' | b'L' | b'q' | b'Q' | b'd' | b'*' | b':' | b'#' => (p.add(1), 8, 8),
            b'@' => {
                p = p.add(1);
                if *p == b'?' {
                    p = p.add(1);
                } else if *p == b'"' {
                    p = p.add(1);
                    while *p != 0 && *p != b'"' {
                        p = p.add(1);
                    }
                    if *p == b'"' {
                        p = p.add(1);
                    }
                }
                (p, 8, 8)
            }
            b'^' => {
                let (next, _, _) = parse_one(p.add(1));
                (next, 8, 8)
            }
            b'[' => {
                p = p.add(1);
                let mut count = 0usize;
                while (*p).is_ascii_digit() {
                    count = count.saturating_mul(10).saturating_add((*p - b'0') as usize);
                    p = p.add(1);
                }
                let (mut next, elem_sz, elem_align) = parse_one(p);
                if *next == b']' {
                    next = next.add(1);
                }
                let align = elem_align.max(1);
                let stride = (elem_sz + align - 1) & !(align - 1);
                (next, stride.saturating_mul(count), align)
            }
            b'{' | b'(' => {
                let is_union = *p == b'(';
                let close = if is_union { b')' } else { b'}' };
                p = p.add(1);
                while *p != 0 && *p != b'=' && *p != close {
                    p = p.add(1);
                }
                if *p != b'=' {
                    if *p == close {
                        p = p.add(1);
                    }
                    return (p, 0, 1);
                }
                p = p.add(1);
                let mut size = 0usize;
                let mut max_align = 1usize;
                while *p != 0 && *p != close {
                    if *p == b'"' {
                        p = p.add(1);
                        while *p != 0 && *p != b'"' {
                            p = p.add(1);
                        }
                        if *p == b'"' {
                            p = p.add(1);
                        }
                        continue;
                    }
                    let (next, fsz, falign) = parse_one(p);
                    if next == p {
                        break;
                    }
                    let fa = falign.max(1);
                    max_align = max_align.max(fa);
                    if is_union {
                        size = size.max(fsz);
                    } else {
                        size = ((size + fa - 1) & !(fa - 1)).saturating_add(fsz);
                    }
                    p = next;
                }
                if *p == close {
                    p = p.add(1);
                }
                size = (size + max_align - 1) & !(max_align - 1);
                (p, size, max_align)
            }
            b'b' => {
                p = p.add(1);
                let mut bits = 0usize;
                while (*p).is_ascii_digit() {
                    bits = bits.saturating_mul(10).saturating_add((*p - b'0') as usize);
                    p = p.add(1);
                }
                (p, bits.div_ceil(8).max(1), 1)
            }
            _ => (p.add(1), 8, 8),
        }
        }
    }
    let (next, size, align) = unsafe { parse_one(type_ptr as *const u8) };
    if !sizep.is_null() {
        unsafe { *sizep = size; }
    }
    if !alignp.is_null() {
        unsafe { *alignp = align; }
    }
    next as *const std::ffi::c_char
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    init_foundation_classes();
    cf_api::register(syms);
    text_converter::register(syms);
    cf_more::register(syms);
    volumes::register_symbols(syms);
    decimal::register_symbols(syms);
    cf_strings::symbols(syms);
    login_items::symbols(syms);
    defaults::symbols(syms);
    streams::register(syms);
    obuntu_abi_objc::exceptions::objc_set_uncaught_exception_handler(foundation_uncaught_exception as *const () as usize);
    for &(name, cls_sym, meta_sym) in CLASS_SYMBOLS {
        let cls = payload::get_class(name);
        let meta = payload::get_metaclass(name);
        if !cls.is_null() {
            syms.insert(cls_sym, cls as usize);
        }
        if !meta.is_null() {
            syms.insert(meta_sym, meta as usize);
        }
    }
    syms.insert("___NSArray0__struct", collections::ns_array0_singleton() as usize);
    syms.insert("___NSDictionary0__struct", collections::ns_dict0_singleton() as usize);
    // `NSArray *__NSArray0__` / `NSDictionary *__NSDictionary0__`: pointer variables whose
    // value is the shared empty singleton (Clang loads them through the GOT, then derefs).
    let pointer_var = |obj: usize| Box::leak(Box::new(obj)) as *mut usize as usize;
    syms.insert("___NSArray0__", pointer_var(collections::ns_array0_singleton() as usize));
    syms.insert("___NSDictionary0__", pointer_var(collections::ns_dict0_singleton() as usize));
    variadics::register_symbols(syms);
    syms.insert("_NSUserName", system::ns_user_name as *const () as usize);
    syms.insert("_NSFullUserName", system::ns_full_user_name as *const () as usize);
    syms.insert("_NSTemporaryDirectory", system::ns_temporary_directory as *const () as usize);
    syms.insert("_NSHomeDirectory", system::ns_home_directory as *const () as usize);
    syms.insert("_NSHomeDirectoryForUser", system::ns_home_directory_for_user as *const () as usize);
    syms.insert("_NSOpenStepRootDirectory", system::ns_openstep_root_directory as *const () as usize);
    syms.insert("_NSGetUncaughtExceptionHandler", ns_get_uncaught_exception_handler as *const () as usize);
    syms.insert("_NSSetUncaughtExceptionHandler", ns_set_uncaught_exception_handler as *const () as usize);
    syms.insert("_NSGetSizeAndAlignment", ns_get_size_and_alignment as *const () as usize);
    geometry::register_geometry_and_constants(syms);
    string_constants::register_symbols(syms);
    cf_http::register(syms);
    cf_region::register(syms);
    proxies::register(syms);
    reach::register(syms);
    cf_message_port::register(syms);
    uttypes::register_symbols(syms);
    notifications::register_symbols(syms);
    item_provider::register_symbols(syms);
    apple_store_frameworks::register_symbols(syms);
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_objc::runtime::{
        class_addMethod, objc_alloc_init, objc_allocateClassPair, objc_msgSend,
        objc_registerClassPair, objc_release,
    };
    use obuntu_abi_objc::selector::intern_sel;
    use std::ffi::{c_char, c_void, CStr, CString};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NOTIF_HITS: AtomicUsize = AtomicUsize::new(0);
    static TIMER_HITS: AtomicUsize = AtomicUsize::new(0);

    extern "C-unwind" fn on_notif(_obj: *mut c_void, _sel: *const c_char, notif: *mut c_void) {
        let n = objc_msgSend(notif, intern_sel("name"), 0, 0, 0, 0);
        if strings::nsstring_to_string(n).as_deref() == Some("ObuntuDidBoot") {
            NOTIF_HITS.fetch_add(1, Ordering::SeqCst);
        }
        objc_release(n);
    }

    extern "C-unwind" fn on_timer(_obj: *mut c_void, _sel: *const c_char, _timer: *mut c_void) {
        TIMER_HITS.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn foundation_strings_and_path_manipulation_work() {
        init_foundation_classes();
        let cls = payload::get_class("NSString") as *mut c_void;
        let raw = CString::new("/usr/local").unwrap();
        let s1 = objc_msgSend(cls, intern_sel("stringWithUTF8String:"), raw.as_ptr() as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(s1, intern_sel("length"), 0, 0, 0, 0) as usize, 10);

        let comp = strings::nsstring_from_str("bin/mac-aot");
        let joined = objc_msgSend(s1, intern_sel("stringByAppendingPathComponent:"), comp as usize, 0, 0, 0);
        let utf8 = objc_msgSend(joined, intern_sel("UTF8String"), 0, 0, 0, 0) as *const c_char;
        assert_eq!(unsafe { CStr::from_ptr(utf8).to_str().unwrap() }, "/usr/local/bin/mac-aot");

        let expected = strings::nsstring_from_str("/usr/local/bin/mac-aot");
        assert_eq!(objc_msgSend(joined, intern_sel("isEqualToString:"), expected as usize, 0, 0, 0) as usize & 1, 1);

        let mcls = payload::get_class("NSMutableString") as *mut c_void;
        let ms = objc_msgSend(mcls, intern_sel("stringWithCapacity:"), 16, 0, 0, 0);
        let hi = strings::nsstring_from_str("hello ");
        let world = strings::nsstring_from_str("obuntu");
        objc_msgSend(ms, intern_sel("appendString:"), hi as usize, 0, 0, 0);
        objc_msgSend(ms, intern_sel("appendString:"), world as usize, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(ms).as_deref(), Some("hello obuntu"));

        for p in [s1, comp, joined, expected, ms, hi, world] { objc_release(p); }
    }

    #[test]
    fn foundation_collections_number_and_data_work() {
        init_foundation_classes();
        let ncls = payload::get_class("NSNumber") as *mut c_void;
        let num = objc_msgSend(ncls, intern_sel("numberWithInt:"), 77, 0, 0, 0);
        assert_eq!(objc_msgSend(num, intern_sel("intValue"), 0, 0, 0, 0) as isize, 77);

        let acls = payload::get_class("NSMutableArray") as *mut c_void;
        let arr = objc_msgSend(acls, intern_sel("array"), 0, 0, 0, 0);
        let a = strings::nsstring_from_str("alpha");
        let b = strings::nsstring_from_str("beta");
        objc_msgSend(arr, intern_sel("addObject:"), a as usize, 0, 0, 0);
        objc_msgSend(arr, intern_sel("addObject:"), b as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(arr, intern_sel("count"), 0, 0, 0, 0) as usize, 2);
        let at1 = objc_msgSend(arr, intern_sel("objectAtIndex:"), 1, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(at1).as_deref(), Some("beta"));

        let dcls = payload::get_class("NSMutableDictionary") as *mut c_void;
        let dict = objc_msgSend(dcls, intern_sel("dictionary"), 0, 0, 0, 0);
        let k = strings::nsstring_from_str("answer");
        objc_msgSend(dict, intern_sel("setObject:forKey:"), num as usize, k as usize, 0, 0);
        let k2 = strings::nsstring_from_str("answer");
        let found = objc_msgSend(dict, intern_sel("objectForKey:"), k2 as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(found, intern_sel("intValue"), 0, 0, 0, 0) as isize, 77);

        let mdcls = payload::get_class("NSMutableData") as *mut c_void;
        let data = objc_msgSend(mdcls, intern_sel("data"), 0, 0, 0, 0);
        let chunk = b"obuntu";
        objc_msgSend(data, intern_sel("appendBytes:length:"), chunk.as_ptr() as usize, chunk.len(), 0, 0);
        assert_eq!(objc_msgSend(data, intern_sel("length"), 0, 0, 0, 0) as usize, 6);

        for p in [num, arr, a, b, dict, k, k2, data] { objc_release(p); }
    }

    #[test]
    fn foundation_system_services_and_symbol_export_work() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        assert!(syms.contains_key("_OBJC_CLASS_$_NSString"));
        assert!(syms.contains_key("_OBJC_CLASS_$_NSURLSession"));
        assert!(syms.contains_key("_NSLog"));
        assert!(syms.len() >= 55);

        // NSURL & NSURLComponents
        let ucls = payload::get_class("NSURL") as *mut c_void;
        let ustr = strings::nsstring_from_str("https://obuntu.dev/api?v=2");
        let url = objc_msgSend(ucls, intern_sel("URLWithString:"), ustr as usize, 0, 0, 0);
        let host = objc_msgSend(url, intern_sel("host"), 0, 0, 0, 0);
        let query = objc_msgSend(url, intern_sel("query"), 0, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(host).as_deref(), Some("obuntu.dev"));
        assert_eq!(strings::nsstring_to_string(query).as_deref(), Some("v=2"));

        // NSUserDefaults + NSProcessInfo + NSFileManager
        let defs = objc_msgSend(payload::get_class("NSUserDefaults") as *mut c_void, intern_sel("standardUserDefaults"), 0, 0, 0, 0);
        let dk = strings::nsstring_from_str("theme");
        let dv = strings::nsstring_from_str("tokyo-night");
        objc_msgSend(defs, intern_sel("setObject:forKey:"), dv as usize, dk as usize, 0, 0);
        let got = objc_msgSend(defs, intern_sel("stringForKey:"), dk as usize, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(got).as_deref(), Some("tokyo-night"));

        let pi = objc_msgSend(payload::get_class("NSProcessInfo") as *mut c_void, intern_sel("processInfo"), 0, 0, 0, 0);
        assert!((objc_msgSend(pi, intern_sel("processorCount"), 0, 0, 0, 0) as usize) >= 1);

        let fm = objc_msgSend(payload::get_class("NSFileManager") as *mut c_void, intern_sel("defaultManager"), 0, 0, 0, 0);
        let root = strings::nsstring_from_str("/");
        assert_eq!(objc_msgSend(fm, intern_sel("fileExistsAtPath:"), root as usize, 0, 0, 0) as usize & 1, 1);
        let ask = |sel: &str| objc_msgSend(fm, intern_sel(sel), root as usize, 0, 0, 0) as usize & 1;
        let owner = std::os::unix::fs::MetadataExt::uid(&std::fs::metadata("/proc/self").unwrap()) == 0;
        assert_eq!((ask("isReadableFileAtPath:"), ask("isWritableFileAtPath:")), (1, owner as usize));

        // NSNotificationCenter + NSTimer + NSRunLoop
        let obs_cls_name = CString::new("ObuntuFoundationObserver").unwrap();
        let obs_cls = objc_allocateClassPair(std::ptr::null(), obs_cls_name.as_ptr(), 0);
        class_addMethod(obs_cls, intern_sel("onNotif:"), on_notif as *const c_void, std::ptr::null());
        class_addMethod(obs_cls, intern_sel("onTimer:"), on_timer as *const c_void, std::ptr::null());
        objc_registerClassPair(obs_cls);
        let obs = objc_alloc_init(obs_cls);

        let nc = objc_msgSend(payload::get_class("NSNotificationCenter") as *mut c_void, intern_sel("defaultCenter"), 0, 0, 0, 0);
        let nname = strings::nsstring_from_str("ObuntuDidBoot");
        objc_msgSend(nc, intern_sel("addObserver:selector:name:object:"), obs as usize, intern_sel("onNotif:") as usize, nname as usize, 0);
        objc_msgSend(nc, intern_sel("postNotificationName:object:"), nname as usize, 0, 0, 0);
        assert_eq!(NOTIF_HITS.load(Ordering::SeqCst), 1);
        objc_msgSend(nc, intern_sel("removeObserver:"), obs as usize, 0, 0, 0);

        let tcls = payload::get_class("NSTimer") as *mut c_void;
        let made = intern_sel("scheduledTimerWithTimeInterval:target:selector:userInfo:repeats:");
        let timer = {
            type Made = extern "C-unwind" fn(*mut c_void, *const c_char, f64, usize, usize, usize, bool) -> usize;
            // SAFETY: the method, as it is declared.
            let f: Made = unsafe { std::mem::transmute(obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(tcls), made)) };
            f(tcls, made, 0.01, obs as usize, intern_sel("onTimer:") as usize, 0, false)
        };
        let rl = objc_msgSend(payload::get_class("NSRunLoop") as *mut c_void, intern_sel("currentRunLoop"), 0, 0, 0, 0);
        objc_msgSend(rl, intern_sel("addTimer:forMode:"), timer as usize, 0, 0, 0);
        let soon = url_date::nsdate_from_reference(obuntu_abi_darwin::runloop::cf_absolute_time_now() + 0.05);
        objc_msgSend(rl, intern_sel("runUntilDate:"), soon as usize, 0, 0, 0);
        assert_eq!(TIMER_HITS.load(Ordering::SeqCst), 1);

        // NSKeyedUnarchiver
        let raw_arch = collections::nsdata_from_bytes(b"<plist version='1.0'><dict><key>$objects</key><array><string>$null</string></array><key>$top</key><dict><key>port</key><integer>8080</integer><key>enabled</key><true/></dict></dict></plist>");
        let uarch_inst = objc_alloc_init(payload::get_class("NSKeyedUnarchiver"));
        let uarch = objc_msgSend(uarch_inst, intern_sel("initForReadingFromData:error:"), raw_arch as usize, 0, 0, 0);
        let pk = strings::nsstring_from_str("port");
        let ek = strings::nsstring_from_str("enabled");
        assert_eq!(objc_msgSend(uarch, intern_sel("decodeIntegerForKey:"), pk as usize, 0, 0, 0) as i64, 8080);
        assert_eq!(objc_msgSend(uarch, intern_sel("decodeBoolForKey:"), ek as usize, 0, 0, 0) as usize & 1, 1);

        for p in [ustr, url, host, query, dk, dv, root, obs, nname, raw_arch, uarch_inst, uarch, pk, ek] {
            objc_release(p);
        }
    }

    extern "C-unwind" fn inv_target_mul(_obj: *mut c_void, _sel: *const c_char, x: usize, y: usize) -> *mut c_void {
        (x * y) as *mut c_void
    }

    #[test]
    fn constant_collections_and_zero_singletons_work() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        // ___NSArray0__struct & ___NSDictionary0__struct
        let arr0 = syms["___NSArray0__struct"] as *mut c_void;
        let dict0 = syms["___NSDictionary0__struct"] as *mut c_void;
        assert!(!arr0.is_null() && !dict0.is_null());
        assert_eq!(objc_msgSend(arr0, intern_sel("count"), 0, 0, 0, 0) as usize, 0);
        assert!(objc_msgSend(arr0, intern_sel("firstObject"), 0, 0, 0, 0).is_null());
        assert_eq!(
            objc_msgSend(arr0, intern_sel("isKindOfClass:"), payload::get_class("NSArray") as usize, 0, 0, 0) as usize & 1,
            1
        );
        assert_eq!(objc_msgSend(dict0, intern_sel("count"), 0, 0, 0, 0) as usize, 0);
        assert_eq!(
            objc_msgSend(dict0, intern_sel("isKindOfClass:"), payload::get_class("NSDictionary") as usize, 0, 0, 0) as usize & 1,
            1
        );
        // Immortal release safety
        objc_release(arr0);
        objc_release(dict0);
        assert_eq!(objc_msgSend(arr0, intern_sel("count"), 0, 0, 0, 0) as usize, 0);

        // Compiler-emitted static Mach-O NSConstantArray / NSConstantDictionary / NSConstantIntegerNumber / NSConstantDoubleNumber
        #[repr(C)]
        struct RawConstInt { isa: *const obuntu_abi_objc::runtime::ObjcClass, enc: *const c_char, val: i64 }
        #[repr(C)]
        struct RawConstDbl { isa: *const obuntu_abi_objc::runtime::ObjcClass, val: f64 }
        #[repr(C)]
        struct RawConstArr { isa: *const obuntu_abi_objc::runtime::ObjcClass, count: usize, objs: *const *mut c_void }
        #[repr(C)]
        struct RawConstDict {
            isa: *const obuntu_abi_objc::runtime::ObjcClass,
            opts: usize,
            count: usize,
            keys: *const *mut c_void,
            vals: *const *mut c_void,
        }

        let enc = CString::new("q").unwrap();
        let ci = RawConstInt { isa: payload::get_class("NSConstantIntegerNumber"), enc: enc.as_ptr(), val: 42 };
        let cd = RawConstDbl { isa: payload::get_class("NSConstantDoubleNumber"), val: 3.5 };
        assert_eq!(objc_msgSend(&ci as *const _ as *mut c_void, intern_sel("integerValue"), 0, 0, 0, 0) as i64, 42);
        assert_eq!(
            values::nsnumber_to_val(&cd as *const _ as *mut c_void).map(|v| match v { values::NumberVal::Double(d) => d, _ => 0.0 }),
            Some(3.5)
        );
        assert_eq!(
            objc_msgSend(&ci as *const _ as *mut c_void, intern_sel("isKindOfClass:"), payload::get_class("NSNumber") as usize, 0, 0, 0) as usize & 1,
            1
        );

        let s1 = strings::nsstring_from_str("hello");
        let items = [s1, &ci as *const _ as *mut c_void];
        let ca = RawConstArr { isa: payload::get_class("NSConstantArray"), count: 2, objs: items.as_ptr() };
        assert_eq!(objc_msgSend(&ca as *const _ as *mut c_void, intern_sel("count"), 0, 0, 0, 0) as usize, 2);
        assert_eq!(objc_msgSend(&ca as *const _ as *mut c_void, intern_sel("objectAtIndex:"), 0, 0, 0, 0), s1);

        let k1 = strings::nsstring_from_str("num");
        let keys = [k1];
        let vals = [&ci as *const _ as *mut c_void];
        let cdict = RawConstDict {
            isa: payload::get_class("NSConstantDictionary"),
            opts: 0,
            count: 1,
            keys: keys.as_ptr(),
            vals: vals.as_ptr(),
        };
        assert_eq!(objc_msgSend(&cdict as *const _ as *mut c_void, intern_sel("count"), 0, 0, 0, 0) as usize, 1);
        let found = objc_msgSend(&cdict as *const _ as *mut c_void, intern_sel("objectForKey:"), k1 as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(found, intern_sel("intValue"), 0, 0, 0, 0) as i64, 42);
        objc_release(s1);
        objc_release(k1);
    }

    #[test]
    fn foundation_extras_json_archiver_http_calendar_and_invocation_work() {
        init_foundation_classes();

        // NSError
        let ecls = payload::get_class("NSError") as *mut c_void;
        let dom = strings::nsstring_from_str("TestDomain");
        let err = objc_msgSend(ecls, intern_sel("errorWithDomain:code:userInfo:"), dom as usize, 404, 0, 0);
        let got_dom = objc_msgSend(err, intern_sel("domain"), 0, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(got_dom).as_deref(), Some("TestDomain"));
        assert_eq!(objc_msgSend(err, intern_sel("code"), 0, 0, 0, 0) as isize, 404);
        let ldesc = objc_msgSend(err, intern_sel("localizedDescription"), 0, 0, 0, 0);
        assert!(strings::nsstring_to_string(ldesc).unwrap().contains("404"));

        // NSException & NSAssertionHandler
        let xcls = payload::get_class("NSException") as *mut c_void;
        let xname = strings::nsstring_from_str("TestExc");
        let xreason = strings::nsstring_from_str("boom");
        let exc = objc_msgSend(xcls, intern_sel("exceptionWithName:reason:userInfo:"), xname as usize, xreason as usize, 0, 0);
        objc_msgSend(exc, intern_sel("raise"), 0, 0, 0, 0);
        assert_eq!(obuntu_abi_objc::sync_eh::last_exception(), exc);
        obuntu_abi_objc::sync_eh::objc_end_catch();

        let ah = objc_msgSend(payload::get_class("NSAssertionHandler") as *mut c_void, intern_sel("currentHandler"), 0, 0, 0, 0);
        assert!(!ah.is_null());
        let fn_name = strings::nsstring_from_str("my_func");
        let file_name = strings::nsstring_from_str("test.m");
        let fail_desc = strings::nsstring_from_str("bad state");
        objc_msgSend(
            ah,
            intern_sel("handleFailureInFunction:file:lineNumber:description:"),
            fn_name as usize,
            file_name as usize,
            42,
            fail_desc as usize,
        );
        assert!(!obuntu_abi_objc::sync_eh::last_exception().is_null());
        obuntu_abi_objc::sync_eh::objc_end_catch();

        // NSCalendar & NSDateFormatter
        let cal = objc_msgSend(payload::get_class("NSCalendar") as *mut c_void, intern_sel("currentCalendar"), 0, 0, 0, 0);
        let cal_id = objc_msgSend(cal, intern_sel("calendarIdentifier"), 0, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(cal_id).as_deref(), Some("gregorian"));
        assert!(!objc_msgSend(cal, intern_sel("timeZone"), 0, 0, 0, 0).is_null());
        // 2025-06-15 12:30:45 UTC = 1749990645
        let gmt = strings::nsstring_from_str("GMT");
        let gmt = objc_msgSend(payload::get_class("NSTimeZone") as *mut c_void, intern_sel("timeZoneWithName:"), gmt as usize, 0, 0, 0);
        objc_msgSend(cal, intern_sel("setTimeZone:"), gmt as usize, 0, 0, 0);
        let d = url_date::nsdate_from_unix_secs(1_749_990_645.0);
        let comps = objc_msgSend(cal, intern_sel("components:fromDate:"), 0xFF, d as usize, 0, 0);
        assert_eq!(objc_msgSend(comps, intern_sel("year"), 0, 0, 0, 0) as isize, 2025);
        assert_eq!(objc_msgSend(comps, intern_sel("month"), 0, 0, 0, 0) as isize, 6);
        assert_eq!(objc_msgSend(comps, intern_sel("day"), 0, 0, 0, 0) as isize, 15);
        assert_eq!(objc_msgSend(comps, intern_sel("hour"), 0, 0, 0, 0) as isize, 12);
        assert_eq!(objc_msgSend(comps, intern_sel("minute"), 0, 0, 0, 0) as isize, 30);
        assert_eq!(objc_msgSend(comps, intern_sel("second"), 0, 0, 0, 0) as isize, 45);

        let df = objc_alloc_init(payload::get_class("NSDateFormatter"));
        objc_msgSend(df, intern_sel("setTimeZone:"), gmt as usize, 0, 0, 0);
        let fmt_s = strings::nsstring_from_str("yyyy-MM-dd HH:mm:ss");
        objc_msgSend(df, intern_sel("setDateFormat:"), fmt_s as usize, 0, 0, 0);
        let formatted = objc_msgSend(df, intern_sel("stringFromDate:"), d as usize, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(formatted).as_deref(), Some("2025-06-15 12:30:45"));
        let parsed = objc_msgSend(df, intern_sel("dateFromString:"), formatted as usize, 0, 0, 0);
        assert_eq!(url_date::nsdate_to_unix_secs(parsed).map(|v| v.round() as i64), Some(1_749_990_645));

        // NSCharacterSet
        let cs_cls = payload::get_class("NSCharacterSet") as *mut c_void;
        let digits = objc_msgSend(cs_cls, intern_sel("decimalDigitCharacterSet"), 0, 0, 0, 0);
        assert_eq!(objc_msgSend(digits, intern_sel("characterIsMember:"), b'7' as usize, 0, 0, 0) as usize & 1, 1);
        assert_eq!(objc_msgSend(digits, intern_sel("characterIsMember:"), b'a' as usize, 0, 0, 0) as usize & 1, 0);
        let inv = objc_msgSend(digits, intern_sel("invertedSet"), 0, 0, 0, 0);
        assert_eq!(objc_msgSend(inv, intern_sel("characterIsMember:"), b'a' as usize, 0, 0, 0) as usize & 1, 1);

        // NSJSONSerialization round-trip
        let json_cls = payload::get_class("NSJSONSerialization") as *mut c_void;
        let sample = collections::nsdata_from_bytes(br#"{"app":"obuntu","v":2,"ok":true,"tags":["a","b"]}"#);
        let mut json_err: *mut c_void = std::ptr::null_mut();
        let parsed_obj = objc_msgSend(
            json_cls,
            intern_sel("JSONObjectWithData:options:error:"),
            sample as usize,
            0,
            &mut json_err as *mut *mut c_void as usize,
            0,
        );
        assert!(json_err.is_null() && !parsed_obj.is_null());
        assert_eq!(objc_msgSend(json_cls, intern_sel("isValidJSONObject:"), parsed_obj as usize, 0, 0, 0) as usize & 1, 1);
        let re_encoded = objc_msgSend(
            json_cls,
            intern_sel("dataWithJSONObject:options:error:"),
            parsed_obj as usize,
            0,
            &mut json_err as *mut *mut c_void as usize,
            0,
        );
        let re_str = String::from_utf8(collections::nsdata_to_vec(re_encoded).unwrap()).unwrap();
        assert!(re_str.contains("\"app\":\"obuntu\"") && re_str.contains("\"ok\":true"));

        // NSKeyedArchiver -> NSKeyedUnarchiver round-trip
        let arch_cls = payload::get_class("NSKeyedArchiver") as *mut c_void;
        let archived = objc_msgSend(
            arch_cls,
            intern_sel("archivedDataWithRootObject:requiringSecureCoding:error:"),
            parsed_obj as usize,
            1,
            &mut json_err as *mut *mut c_void as usize,
            0,
        );
        assert!(json_err.is_null() && !archived.is_null());
        let uarch_inst = objc_alloc_init(payload::get_class("NSKeyedUnarchiver"));
        let uarch = objc_msgSend(uarch_inst, intern_sel("initForReadingFromData:error:"), archived as usize, 0, 0, 0);
        let ak = strings::nsstring_from_str("app");
        let root = objc_msgSend(uarch, intern_sel("decodeObjectForKey:"), strings::nsstring_from_str("root") as usize, 0, 0, 0);
        let av = objc_msgSend(root, intern_sel("objectForKey:"), ak as usize, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(av).as_deref(), Some("obuntu"));

        // NSHTTPURLResponse (subclass of NSURLResponse)
        let resp_url = url_date::nsurl_from_string("https://example.com/ok");
        let hdr_k = strings::nsstring_from_str("Content-Type");
        let hdr_v = strings::nsstring_from_str("application/json");
        let hdrs = collections::nsdict_from_pairs(vec![(hdr_k, hdr_v)]);
        let hresp = objc_alloc_init(payload::get_class("NSHTTPURLResponse"));
        objc_msgSend(
            hresp,
            intern_sel("initWithURL:statusCode:HTTPVersion:headerFields:"),
            resp_url as usize,
            201,
            0,
            hdrs as usize,
        );
        assert_eq!(
            objc_msgSend(hresp, intern_sel("isKindOfClass:"), payload::get_class("NSURLResponse") as usize, 0, 0, 0) as usize & 1,
            1
        );
        assert_eq!(objc_msgSend(hresp, intern_sel("statusCode"), 0, 0, 0, 0) as isize, 201);
        assert_eq!(objc_msgSend(hresp, intern_sel("URL"), 0, 0, 0, 0), resp_url);

        // NSInvocation
        let tname = CString::new("ObuntuInvTarget").unwrap();
        let tcls = objc_allocateClassPair(std::ptr::null(), tname.as_ptr(), 0);
        let mul_sel = intern_sel("mul:by:");
        class_addMethod(tcls, mul_sel, inv_target_mul as *const c_void, std::ptr::null());
        objc_registerClassPair(tcls);
        let target = objc_alloc_init(tcls);
        let sig_types = CString::new("Q@:QQ").unwrap();
        let sig = objc_msgSend(
            payload::get_class("NSMethodSignature") as *mut c_void,
            intern_sel("signatureWithObjCTypes:"),
            sig_types.as_ptr() as usize,
            0,
            0,
            0,
        );
        let inv_obj = objc_msgSend(
            payload::get_class("NSInvocation") as *mut c_void,
            intern_sel("invocationWithMethodSignature:"),
            sig as usize,
            0,
            0,
            0,
        );
        objc_msgSend(inv_obj, intern_sel("setSelector:"), mul_sel as usize, 0, 0, 0);
        let a: usize = 6;
        let b: usize = 7;
        objc_msgSend(inv_obj, intern_sel("setArgument:atIndex:"), &a as *const usize as usize, 2, 0, 0);
        objc_msgSend(inv_obj, intern_sel("setArgument:atIndex:"), &b as *const usize as usize, 3, 0, 0);
        objc_msgSend(inv_obj, intern_sel("invokeWithTarget:"), target as usize, 0, 0, 0);
        let mut prod: usize = 0;
        objc_msgSend(inv_obj, intern_sel("getReturnValue:"), &mut prod as *mut usize as usize, 0, 0, 0);
        assert_eq!(prod, 42);

        // NSAppleEventManager
        let aem = objc_msgSend(
            payload::get_class("NSAppleEventManager") as *mut c_void,
            intern_sel("sharedAppleEventManager"),
            0,
            0,
            0,
            0,
        );
        assert!(!aem.is_null());
        objc_msgSend(
            aem,
            intern_sel("setEventHandler:andSelector:forEventClass:andEventID:"),
            target as usize,
            mul_sel as usize,
            0x4755_524c,
            0x4755_524c,
        );

        for p in [
            dom, err, got_dom, ldesc, xname, xreason, exc, fn_name, file_name, fail_desc, cal_id,
            d, comps, df, fmt_s, formatted, parsed, digits, inv, sample, parsed_obj, re_encoded,
            archived, uarch_inst, uarch, ak, av, resp_url, hdr_k, hdr_v, hdrs, hresp, target, sig,
            inv_obj,
        ] {
            objc_release(p);
        }
    }

    #[test]
    fn geometry_functions_and_foundation_constants_work() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        let r1 = geometry::NSRect::new(10.0, 20.0, 100.0, 50.0);
        let r2 = geometry::NSRect::new(20.0, 30.0, 40.0, 20.0);
        assert!(geometry::ns_equal_rects(r1, r1));
        assert!(geometry::ns_contains_rect(r1, r2));
        assert!(!geometry::ns_is_empty_rect(r1));
        assert!(geometry::ns_is_empty_rect(geometry::NSRect::ZERO));
        assert_eq!(geometry::ns_offset_rect(r1, 5.0, -5.0), geometry::NSRect::new(15.0, 15.0, 100.0, 50.0));
        assert_eq!(
            geometry::ns_integral_rect(geometry::NSRect::new(1.4, 2.6, 3.2, 4.1)),
            geometry::NSRect::new(1.0, 2.0, 4.0, 5.0)
        );
        assert_eq!(
            geometry::ns_union_rect(geometry::NSRect::new(0.0, 0.0, 10.0, 10.0), geometry::NSRect::new(5.0, 5.0, 15.0, 15.0)),
            geometry::NSRect::new(0.0, 0.0, 20.0, 20.0)
        );
        assert_eq!(
            geometry::ns_intersection_rect(geometry::NSRect::new(0.0, 0.0, 10.0, 10.0), geometry::NSRect::new(5.0, 5.0, 15.0, 15.0)),
            geometry::NSRect::new(5.0, 5.0, 5.0, 5.0)
        );
        assert!(geometry::ns_point_in_rect(geometry::NSPoint { x: 10.0, y: 20.0 }, r1));
        assert!(!geometry::ns_point_in_rect(geometry::NSPoint { x: 110.0, y: 20.0 }, r1));
        assert!(geometry::ns_edge_insets_equal(geometry::NS_EDGE_INSETS_ZERO, geometry::NSEdgeInsets::default()));

        let rs = geometry::ns_string_from_rect(r1);
        let ss = geometry::ns_string_from_size(r1.size);
        let ps = geometry::ns_string_from_point(r1.origin);
        assert_eq!(strings::nsstring_to_string(rs).as_deref(), Some("{{10, 20}, {100, 50}}"));
        assert_eq!(strings::nsstring_to_string(ss).as_deref(), Some("{100, 50}"));
        assert_eq!(strings::nsstring_to_string(ps).as_deref(), Some("{10, 20}"));
        for p in [rs, ss, ps] { objc_release(p); }

        // Verify every exported geometry & Foundation string constant symbol
        for sym in [
            "___NSArray0__struct",
            "___NSDictionary0__struct",
            "_NSEqualRects",
            "_NSEqualSizes",
            "_NSEqualPoints",
            "_NSContainsRect",
            "_NSIsEmptyRect",
            "_NSOffsetRect",
            "_NSIntegralRect",
            "_NSUnionRect",
            "_NSIntersectionRect",
            "_NSPointInRect",
            "_NSStringFromRect",
            "_NSStringFromSize",
            "_NSStringFromPoint",
            "_NSEdgeInsetsZero",
            "_NSDirectionalEdgeInsetsZero",
            "_NSEdgeInsetsEqual",
            "_NSCalendarIdentifierGregorian",
            "_NSFilePosixPermissions",
            "_NSFileSize",
            "_NSFileModificationDate",
            "_NSFileCreationDate",
            "_NSFileTypeDirectory",
            "_NSFileOwnerAccountID",
            "_NSFileGroupOwnerAccountID",
            "_NSProgressKindFile",
            "_NSProgressFileOperationKindDownloading",
            "_NSCharacterEncodingDocumentOption",
            "_NSDocumentTypeDocumentOption",
            "_NSDeviceSize",
        ] {
            assert!(syms.contains_key(sym), "missing symbol {sym}");
        }

        // Verify string constant slot dereferencing
        let slot = syms["_NSCalendarIdentifierGregorian"] as *const *const c_void;
        let val = unsafe { *slot };
        assert_eq!(strings::nsstring_to_string(val).as_deref(), Some("gregorian"));

        let fsize_slot = syms["_NSFileSize"] as *const *const c_void;
        assert_eq!(strings::nsstring_to_string(unsafe { *fsize_slot }).as_deref(), Some("NSFileSize"));
    }

    #[test]
    fn foundation_nsstring_sketch_methods_work() {
        init_foundation_classes();

        // capitalizedString
        let raw = strings::nsstring_from_str("hello world FOO-bar");
        let cap = objc_msgSend(raw, intern_sel("capitalizedString"), 0, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(cap).as_deref(), Some("Hello World Foo-Bar"));

        // stringByAppendingFormat: & NSMutableString appendFormat:
        let base = strings::nsstring_from_str("Sketch");
        let fmt = strings::nsstring_from_str(" v%ld.%02d (%@)");
        let tag = strings::nsstring_from_str("mac");
        let appended = objc_msgSend(base, intern_sel("stringByAppendingFormat:"), fmt as usize, 99, 5, tag as usize);
        assert_eq!(strings::nsstring_to_string(appended).as_deref(), Some("Sketch v99.05 (mac)"));

        let ms = strings::nsmutablestring_from_str("id=");
        let mfmt = strings::nsstring_from_str("0x%04x");
        objc_msgSend(ms, intern_sel("appendFormat:"), mfmt as usize, 0x2a, 0, 0);
        assert_eq!(strings::nsstring_to_string(ms).as_deref(), Some("id=0x002a"));

        // stringByAppendingPathExtension: (including trailing slash trimming) + path helpers
        let p_slash = strings::nsstring_from_str("/tmp/artboard/");
        let ext = strings::nsstring_from_str("sketch");
        let with_ext = objc_msgSend(p_slash, intern_sel("stringByAppendingPathExtension:"), ext as usize, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(with_ext).as_deref(), Some("/tmp/artboard.sketch"));
        let got_ext = objc_msgSend(with_ext, intern_sel("pathExtension"), 0, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(got_ext).as_deref(), Some("sketch"));
        let del_ext = objc_msgSend(with_ext, intern_sel("stringByDeletingPathExtension"), 0, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(del_ext).as_deref(), Some("/tmp/artboard"));
        let last_comp = objc_msgSend(with_ext, intern_sel("lastPathComponent"), 0, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(last_comp).as_deref(), Some("artboard.sketch"));
        let del_last = objc_msgSend(with_ext, intern_sel("stringByDeletingLastPathComponent"), 0, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(del_last).as_deref(), Some("/tmp"));

        // stringByStandardizingPath & stringByResolvingSymlinksInPath
        let messy = strings::nsstring_from_str("/usr/local/../bin/./app");
        let std_path = objc_msgSend(messy, intern_sel("stringByStandardizingPath"), 0, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(std_path).as_deref(), Some("/usr/bin/app"));
        let tmp_str = strings::nsstring_from_str("/tmp");
        let resolved = objc_msgSend(tmp_str, intern_sel("stringByResolvingSymlinksInPath"), 0, 0, 0, 0);
        assert!(strings::nsstring_to_string(resolved).unwrap().starts_with('/'));

        // componentsSeparatedByCharactersInSet: & stringByTrimmingCharactersInSet:
        let cs_cls = payload::get_class("NSCharacterSet") as *mut c_void;
        let delims_s = strings::nsstring_from_str(",;");
        let delims = objc_msgSend(cs_cls, intern_sel("characterSetWithCharactersInString:"), delims_s as usize, 0, 0, 0);
        let csv = strings::nsstring_from_str("alpha,beta;gamma");
        let parts = objc_msgSend(csv, intern_sel("componentsSeparatedByCharactersInSet:"), delims as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(parts, intern_sel("count"), 0, 0, 0, 0) as usize, 3);
        let p1 = objc_msgSend(parts, intern_sel("objectAtIndex:"), 1, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(p1).as_deref(), Some("beta"));

        let ws = objc_msgSend(cs_cls, intern_sel("whitespaceAndNewlineCharacterSet"), 0, 0, 0, 0);
        let padded = strings::nsstring_from_str(" \t hello \n ");
        let trimmed = objc_msgSend(padded, intern_sel("stringByTrimmingCharactersInSet:"), ws as usize, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(trimmed).as_deref(), Some("hello"));

        // rangeOfString:options: & substringWithRange: & characterAtIndex:
        let hay = strings::nsstring_from_str("Hello Sketch World Sketch");
        let needle = strings::nsstring_from_str("sketch");
        let r_ci = strings::str_range_of_string_opts(hay, intern_sel("rangeOfString:options:"), needle, 1);
        assert_eq!(r_ci, strings::NSRange { location: 6, length: 6 });
        let r_back = strings::str_range_of_string_opts(hay, intern_sel("rangeOfString:options:"), needle, 1 | 4);
        assert_eq!(r_back, strings::NSRange { location: 19, length: 6 });
        let r_miss = strings::str_range_of_string_opts(hay, intern_sel("rangeOfString:options:"), needle, 0);
        assert_eq!(r_miss, strings::NSRange { location: strings::NS_NOT_FOUND, length: 0 });
        assert_eq!(
            objc_msgSend(hay, intern_sel("rangeOfString:options:"), needle as usize, 1, 0, 0) as usize,
            6
        );
        let sub = objc_msgSend(hay, intern_sel("substringWithRange:"), 6, 6, 0, 0);
        assert_eq!(strings::nsstring_to_string(sub).as_deref(), Some("Sketch"));
        assert_eq!(objc_msgSend(sub, intern_sel("characterAtIndex:"), 0, 0, 0, 0) as usize, b'S' as usize);

        for p in [
            raw, cap, base, fmt, tag, appended, ms, mfmt, p_slash, ext, with_ext, got_ext, del_ext,
            last_comp, del_last, messy, std_path, tmp_str, resolved, delims_s, delims, csv, parts,
            ws, padded, trimmed, hay, needle, sub,
        ] {
            objc_release(p);
        }
    }

    #[test]
    fn foundation_nslocale_and_userdefaults_extensions_work() {
        init_foundation_classes();

        // NSLocale class & instance methods
        let lcls = payload::get_class("NSLocale") as *mut c_void;
        let cur = objc_msgSend(lcls, intern_sel("currentLocale"), 0, 0, 0, 0);
        let auto_cur = objc_msgSend(lcls, intern_sel("autoupdatingCurrentLocale"), 0, 0, 0, 0);
        let sys_loc = objc_msgSend(lcls, intern_sel("systemLocale"), 0, 0, 0, 0);
        assert!(!cur.is_null() && cur == auto_cur && !sys_loc.is_null());

        let sys_var = objc_msgSend(sys_loc, intern_sel("variantCode"), 0, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(sys_var).as_deref(), Some("POSIX"));

        let zh_id = strings::nsstring_from_str("zh-Hans-CN");
        let zh = objc_msgSend(lcls, intern_sel("localeWithLocaleIdentifier:"), zh_id as usize, 0, 0, 0);
        assert!(!zh.is_null());
        let zh_lid = objc_msgSend(zh, intern_sel("localeIdentifier"), 0, 0, 0, 0);
        let zh_lang = objc_msgSend(zh, intern_sel("languageCode"), 0, 0, 0, 0);
        let zh_script = objc_msgSend(zh, intern_sel("scriptCode"), 0, 0, 0, 0);
        let zh_country = objc_msgSend(zh, intern_sel("countryCode"), 0, 0, 0, 0);
        let zh_region = objc_msgSend(zh, intern_sel("regionCode"), 0, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(zh_lid).as_deref(), Some("zh-Hans-CN"));
        assert_eq!(strings::nsstring_to_string(zh_lang).as_deref(), Some("zh"));
        assert_eq!(strings::nsstring_to_string(zh_script).as_deref(), Some("Hans"));
        assert_eq!(strings::nsstring_to_string(zh_country).as_deref(), Some("CN"));
        assert_eq!(strings::nsstring_to_string(zh_region).as_deref(), Some("CN"));
        assert!(objc_msgSend(zh, intern_sel("variantCode"), 0, 0, 0, 0).is_null());

        // initWithLocaleIdentifier:
        let de_id = strings::nsstring_from_str("de_DE");
        let de = objc_alloc_init(payload::get_class("NSLocale"));
        objc_msgSend(de, intern_sel("initWithLocaleIdentifier:"), de_id as usize, 0, 0, 0);
        let cur_sym_key = strings::nsstring_from_str("kCFLocaleCurrencySymbolKey");
        let eur = objc_msgSend(de, intern_sel("objectForKey:"), cur_sym_key as usize, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(eur).as_deref(), Some("€"));

        // displayNameForKey:value:
        let lang_key = strings::nsstring_from_str("NSLocaleLanguageCode");
        let fr_code = strings::nsstring_from_str("fr");
        let disp = objc_msgSend(cur, intern_sel("displayNameForKey:value:"), lang_key as usize, fr_code as usize, 0, 0);
        assert_eq!(strings::nsstring_to_string(disp).as_deref(), Some("French"));

        // preferredLanguages & availableLocaleIdentifiers
        let langs = objc_msgSend(lcls, intern_sel("preferredLanguages"), 0, 0, 0, 0);
        assert!((objc_msgSend(langs, intern_sel("count"), 0, 0, 0, 0) as usize) >= 1);
        let avail = objc_msgSend(lcls, intern_sel("availableLocaleIdentifiers"), 0, 0, 0, 0);
        assert!((objc_msgSend(avail, intern_sel("count"), 0, 0, 0, 0) as usize) >= 10);

        // NSUserDefaults doubleForKey: / floatForKey: / URLForKey: / setters
        let defs = objc_msgSend(payload::get_class("NSUserDefaults") as *mut c_void, intern_sel("standardUserDefaults"), 0, 0, 0, 0);
        let dk = strings::nsstring_from_str("teams_scale");
        {
            type Set = extern "C-unwind" fn(*mut c_void, *const c_char, f64, *mut c_void);
            let sel = intern_sel("setDouble:forKey:");
            // SAFETY: the method, as it is declared.
            let f: Set = unsafe { std::mem::transmute(obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(defs), sel)) };
            f(defs, sel, 2.75, dk);
        }
        assert_eq!(defaults::double_for(defs, intern_sel("doubleForKey:"), dk), 2.75);

        let fk = strings::nsstring_from_str("teams_opacity");
        {
            type Set = extern "C-unwind" fn(*mut c_void, *const c_char, f32, *mut c_void);
            let sel = intern_sel("setFloat:forKey:");
            // SAFETY: the method, as it is declared.
            let f: Set = unsafe { std::mem::transmute(obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(defs), sel)) };
            f(defs, sel, 0.5, fk);
        }
        assert!((defaults::float_for(defs, intern_sel("floatForKey:"), fk) - 0.5).abs() < 1e-6);

        let uk = strings::nsstring_from_str("teams_endpoint");
        let uval = url_date::nsurl_from_string("https://teams.microsoft.com/v2");
        objc_msgSend(defs, intern_sel("setURL:forKey:"), uval as usize, uk as usize, 0, 0);
        let got_u = objc_msgSend(defs, intern_sel("URLForKey:"), uk as usize, 0, 0, 0);
        assert!(support::asks(uval, "isEqual:", &[got_u as usize]));

        for p in [
            sys_var, zh_id, zh, zh_lid, zh_lang, zh_script, zh_country, zh_region, de_id, de,
            cur_sym_key, eur, lang_key, fr_code, disp, langs, avail, dk, fk, uk, uval,
        ] {
            objc_release(p);
        }
    }

    #[test]
    fn foundation_fast_enumeration_and_url_resource_values_work() {
        init_foundation_classes();

        // NSMutableDictionary / NSDictionary NSFastEnumeration (multi-batch, stackbuf len=2 over 3 keys)
        let mdict = collections::nsmutabledict_empty();
        let k1 = strings::nsstring_from_str("first");
        let k2 = strings::nsstring_from_str("second");
        let k3 = strings::nsstring_from_str("third");
        let v1 = collections::nsnumber_int(1);
        let v2 = collections::nsnumber_int(2);
        let v3 = collections::nsnumber_int(3);
        objc_msgSend(mdict, intern_sel("setObject:forKey:"), v1 as usize, k1 as usize, 0, 0);
        objc_msgSend(mdict, intern_sel("setObject:forKey:"), v2 as usize, k2 as usize, 0, 0);
        objc_msgSend(mdict, intern_sel("setObject:forKey:"), v3 as usize, k3 as usize, 0, 0);

        let mut state = collections::NSFastEnumerationState {
            state: 0,
            items_ptr: std::ptr::null_mut(),
            mutations_ptr: std::ptr::null(),
            extra: [0; 5],
        };
        let mut stackbuf = [std::ptr::null_mut::<c_void>(); 2];
        let mut collected: Vec<String> = Vec::new();
        let mut initial_mutation: Option<usize> = None;
        loop {
            let n = objc_msgSend(
                mdict,
                intern_sel("countByEnumeratingWithState:objects:count:"),
                &mut state as *mut _ as usize,
                stackbuf.as_mut_ptr() as usize,
                stackbuf.len(),
                0,
            ) as usize;
            if n == 0 {
                break;
            }
            assert!(!state.mutations_ptr.is_null());
            let mut_val = unsafe { *state.mutations_ptr };
            match initial_mutation {
                None => initial_mutation = Some(mut_val),
                Some(prev) => assert_eq!(prev, mut_val),
            }
            for i in 0..n {
                let item = unsafe { *state.items_ptr.add(i) };
                collected.push(strings::nsstring_to_string(item).unwrap());
            }
        }
        assert_eq!(collected, vec!["first", "second", "third"]);

        // NSArray NSFastEnumeration
        let arr = collections::nsarray_from_vec(vec![k1, k2]);
        let mut astate = collections::NSFastEnumerationState {
            state: 0,
            items_ptr: std::ptr::null_mut(),
            mutations_ptr: std::ptr::null(),
            extra: [0; 5],
        };
        let mut abuf = [std::ptr::null_mut::<c_void>(); 4];
        let acount = objc_msgSend(
            arr,
            intern_sel("countByEnumeratingWithState:objects:count:"),
            &mut astate as *mut _ as usize,
            abuf.as_mut_ptr() as usize,
            abuf.len(),
            0,
        ) as usize;
        assert_eq!(acount, 2);
        assert_eq!(
            objc_msgSend(
                arr,
                intern_sel("countByEnumeratingWithState:objects:count:"),
                &mut astate as *mut _ as usize,
                abuf.as_mut_ptr() as usize,
                abuf.len(),
                0,
            ) as usize,
            0
        );

        // NSURL setResourceValue:forKey:error:, getResourceValue:forKey:error:, resourceValuesForKeys:error:
        let tmp_dir = url_date::nsurl_file_path("/tmp");
        let excl_key = strings::nsstring_from_str("NSURLIsExcludedFromBackupKey");
        let dir_key = strings::nsstring_from_str("NSURLIsDirectoryKey");
        let name_key = strings::nsstring_from_str("NSURLNameKey");
        let yes_num = collections::nsnumber_bool(true);
        let mut err: *mut c_void = std::ptr::null_mut();

        let ok = objc_msgSend(
            tmp_dir,
            intern_sel("setResourceValue:forKey:error:"),
            yes_num as usize,
            excl_key as usize,
            &mut err as *mut *mut c_void as usize,
            0,
        ) as usize & 1;
        assert_eq!(ok, 1);
        assert!(err.is_null());

        let mut out_val: *mut c_void = std::ptr::null_mut();
        let got_ok = objc_msgSend(
            tmp_dir,
            intern_sel("getResourceValue:forKey:error:"),
            &mut out_val as *mut *mut c_void as usize,
            excl_key as usize,
            &mut err as *mut *mut c_void as usize,
            0,
        ) as usize & 1;
        assert_eq!(got_ok, 1);
        assert!(!out_val.is_null());
        assert_eq!(objc_msgSend(out_val, intern_sel("boolValue"), 0, 0, 0, 0) as usize & 1, 1);

        let keys_req = collections::nsarray_from_vec(vec![excl_key, dir_key, name_key]);
        let res_dict = objc_msgSend(
            tmp_dir,
            intern_sel("resourceValuesForKeys:error:"),
            keys_req as usize,
            &mut err as *mut *mut c_void as usize,
            0,
            0,
        );
        assert!(!res_dict.is_null() && err.is_null());
        let is_dir = objc_msgSend(res_dict, intern_sel("objectForKey:"), dir_key as usize, 0, 0, 0);
        let name_val = objc_msgSend(res_dict, intern_sel("objectForKey:"), name_key as usize, 0, 0, 0);
        let excl_val = objc_msgSend(res_dict, intern_sel("objectForKey:"), excl_key as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(is_dir, intern_sel("boolValue"), 0, 0, 0, 0) as usize & 1, 1);
        assert_eq!(strings::nsstring_to_string(name_val).as_deref(), Some("tmp"));
        assert_eq!(objc_msgSend(excl_val, intern_sel("boolValue"), 0, 0, 0, 0) as usize & 1, 1);

        for p in [
            mdict, k1, k2, k3, v1, v2, v3, arr, tmp_dir, excl_key, dir_key, name_key, yes_num,
            keys_req, res_dict,
        ] {
            objc_release(p);
        }
    }

    #[test]
    fn foundation_plist_loading_and_bundle_resolution_work() {
        init_foundation_classes();

        let tmp = std::env::temp_dir().join(format!("obuntu-plist-bundle-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);

        // 1) XML plist with <string>, <integer>, <true/>, <array>, and nested <dict>
        let plist_path = tmp.join("sample.plist");
        std::fs::create_dir_all(&tmp).unwrap();
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleShortVersionString</key>
    <string>157.0.4341.57</string>
    <key>BuildNumber</key>
    <integer>4341</integer>
    <key>Enabled</key>
    <true/>
    <key>Tags</key>
    <array>
        <string>webview2</string>
        <integer>2</integer>
    </array>
    <key>Nested</key>
    <dict>
        <key>Channel</key>
        <string>stable</string>
    </dict>
</dict>
</plist>"#;
        std::fs::write(&plist_path, xml).unwrap();

        let dcls = payload::get_class("NSDictionary") as *mut c_void;
        let p_str = strings::nsstring_from_str(plist_path.to_str().unwrap());
        let dict = objc_msgSend(dcls, intern_sel("dictionaryWithContentsOfFile:"), p_str as usize, 0, 0, 0);
        assert!(!dict.is_null());

        let k_ver = strings::nsstring_from_str("CFBundleShortVersionString");
        let k_num = strings::nsstring_from_str("BuildNumber");
        let k_en = strings::nsstring_from_str("Enabled");
        let k_tags = strings::nsstring_from_str("Tags");
        let k_nested = strings::nsstring_from_str("Nested");
        let k_chan = strings::nsstring_from_str("Channel");

        let v_ver = objc_msgSend(dict, intern_sel("objectForKey:"), k_ver as usize, 0, 0, 0);
        let v_num = objc_msgSend(dict, intern_sel("objectForKey:"), k_num as usize, 0, 0, 0);
        let v_en = objc_msgSend(dict, intern_sel("objectForKey:"), k_en as usize, 0, 0, 0);
        let v_tags = objc_msgSend(dict, intern_sel("objectForKey:"), k_tags as usize, 0, 0, 0);
        let v_nested = objc_msgSend(dict, intern_sel("objectForKey:"), k_nested as usize, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(v_ver).as_deref(), Some("157.0.4341.57"));
        assert_eq!(objc_msgSend(v_num, intern_sel("integerValue"), 0, 0, 0, 0) as i64, 4341);
        assert_eq!(objc_msgSend(v_en, intern_sel("boolValue"), 0, 0, 0, 0) as usize & 1, 1);
        assert_eq!(objc_msgSend(v_tags, intern_sel("count"), 0, 0, 0, 0) as usize, 2);
        let tag0 = objc_msgSend(v_tags, intern_sel("objectAtIndex:"), 0, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(tag0).as_deref(), Some("webview2"));
        let v_chan = objc_msgSend(v_nested, intern_sel("objectForKey:"), k_chan as usize, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(v_chan).as_deref(), Some("stable"));

        // Also test dictionaryWithContentsOfURL:error: & initWithContentsOfFile:
        let purl = url_date::nsurl_file_path(plist_path.to_str().unwrap());
        let mut perr: *mut c_void = std::ptr::null_mut();
        let dict_url = objc_msgSend(
            dcls,
            intern_sel("dictionaryWithContentsOfURL:error:"),
            purl as usize,
            &mut perr as *mut *mut c_void as usize,
            0,
            0,
        );
        assert!(!dict_url.is_null() && perr.is_null());
        let dict_init = objc_alloc_init(payload::get_class("NSMutableDictionary"));
        let dict_init = objc_msgSend(dict_init, intern_sel("initWithContentsOfFile:"), p_str as usize, 0, 0, 0);
        assert!(!dict_init.is_null());
        assert_eq!(objc_msgSend(dict_init, intern_sel("count"), 0, 0, 0, 0) as usize, 5);

        // NSArray arrayWithContentsOfFile:
        let arr_plist = tmp.join("arr.plist");
        std::fs::write(&arr_plist, "<plist version=\"1.0\"><array><string>one</string><string>two</string></array></plist>").unwrap();
        let ap_str = strings::nsstring_from_str(arr_plist.to_str().unwrap());
        let loaded_arr = objc_msgSend(
            payload::get_class("NSArray") as *mut c_void,
            intern_sel("arrayWithContentsOfFile:"),
            ap_str as usize,
            0,
            0,
            0,
        );
        assert_eq!(objc_msgSend(loaded_arr, intern_sel("count"), 0, 0, 0, 0) as usize, 2);

        // 2) NSBundle bundleWithPath: for .framework (Versions/A/Resources/Info.plist) and .app (Contents/Info.plist)
        let fw_dir = tmp.join("MSWebView2.framework");
        let fw_res = fw_dir.join("Versions/A/Resources");
        std::fs::create_dir_all(&fw_res).unwrap();
        std::fs::write(
            fw_res.join("Info.plist"),
            r#"<plist version="1.0"><dict>
                <key>CFBundleIdentifier</key><string>com.microsoft.MSWebView2</string>
                <key>CFBundleExecutable</key><string>MSWebView2</string>
                <key>CFBundleShortVersionString</key><string>157.0.4341.57</string>
            </dict></plist>"#,
        ).unwrap();

        let app_dir = tmp.join("HelperWebView.app");
        let app_contents = app_dir.join("Contents");
        std::fs::create_dir_all(&app_contents).unwrap();
        std::fs::write(
            app_contents.join("Info.plist"),
            r#"<plist version="1.0"><dict>
                <key>CFBundleIdentifier</key><string>com.microsoft.teams2.webview</string>
                <key>CFBundleShortVersionString</key><string>157.0.4341.57</string>
            </dict></plist>"#,
        ).unwrap();

        let bcls = payload::get_class("NSBundle") as *mut c_void;
        let fw_path_s = strings::nsstring_from_str(fw_dir.to_str().unwrap());
        let app_path_s = strings::nsstring_from_str(app_dir.to_str().unwrap());
        let missing_s = strings::nsstring_from_str(tmp.join("Missing.framework").to_str().unwrap());

        assert!(objc_msgSend(bcls, intern_sel("bundleWithPath:"), missing_s as usize, 0, 0, 0).is_null());

        let fw_bundle = objc_msgSend(bcls, intern_sel("bundleWithPath:"), fw_path_s as usize, 0, 0, 0);
        let app_bundle = objc_msgSend(bcls, intern_sel("bundleWithPath:"), app_path_s as usize, 0, 0, 0);
        assert!(!fw_bundle.is_null() && !app_bundle.is_null());

        let fw_ver = objc_msgSend(fw_bundle, intern_sel("objectForInfoDictionaryKey:"), k_ver as usize, 0, 0, 0);
        let fw_id = objc_msgSend(fw_bundle, intern_sel("bundleIdentifier"), 0, 0, 0, 0);
        let app_ver = objc_msgSend(app_bundle, intern_sel("objectForInfoDictionaryKey:"), k_ver as usize, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(fw_ver).as_deref(), Some("157.0.4341.57"));
        assert_eq!(strings::nsstring_to_string(fw_id).as_deref(), Some("com.microsoft.MSWebView2"));
        assert_eq!(strings::nsstring_to_string(app_ver).as_deref(), Some("157.0.4341.57"));

        // 3) NSBundle bundleForClass: resolves a class inside a registered .framework image range
        let fw_bin = fw_dir.join("Versions/A/MSWebView2");
        let fake_image_base: usize = 0x7000_1000_0000;
        let fake_image_end: usize = 0x7000_1010_0000;
        system::register_image_range(fake_image_base, fake_image_end, fw_bin.to_str().unwrap());
        let resolved_bundle = objc_msgSend(
            bcls,
            intern_sel("bundleForClass:"),
            fake_image_base + 0x1234,
            0,
            0,
            0,
        );
        let main_bundle = objc_msgSend(bcls, intern_sel("mainBundle"), 0, 0, 0, 0);
        assert_ne!(resolved_bundle, main_bundle);
        let rb_id = objc_msgSend(resolved_bundle, intern_sel("bundleIdentifier"), 0, 0, 0, 0);
        let rb_ver = objc_msgSend(resolved_bundle, intern_sel("objectForInfoDictionaryKey:"), k_ver as usize, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(rb_id).as_deref(), Some("com.microsoft.MSWebView2"));
        assert_eq!(strings::nsstring_to_string(rb_ver).as_deref(), Some("157.0.4341.57"));

        for p in [
            p_str, dict, k_ver, k_num, k_en, k_tags, k_nested, k_chan, purl, dict_url, dict_init,
            ap_str, loaded_arr, fw_path_s, app_path_s, missing_s, fw_bundle, app_bundle, fw_id,
            resolved_bundle, rb_id,
        ] {
            objc_release(p);
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    static BLOCK_NOTIF_HITS: AtomicUsize = AtomicUsize::new(0);
    static BLOCK_NOTIF_DISPOSED: AtomicUsize = AtomicUsize::new(0);

    extern "C" fn on_notif_block(_blk: *mut c_void, notif: *mut c_void) {
        let n = objc_msgSend(notif, intern_sel("name"), 0, 0, 0, 0);
        if strings::nsstring_to_string(n).as_deref() == Some("SpotifyBlockEvent") {
            BLOCK_NOTIF_HITS.fetch_add(1, Ordering::SeqCst);
        }
        objc_release(n);
    }

    extern "C" fn on_notif_block_dispose(_blk: *mut c_void) {
        BLOCK_NOTIF_DISPOSED.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn foundation_filemanager_url_ops_and_block_notification_observer_work() {
        init_foundation_classes();

        // 1) NSFileManager URL-based directory/file methods
        let tmp = std::env::temp_dir().join(format!("obuntu-fm-url-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let nested = tmp.join("a/b/c");
        let nested_url = url_date::nsurl_file_path(nested.to_str().unwrap());
        let fm = objc_msgSend(payload::get_class("NSFileManager") as *mut c_void, intern_sel("defaultManager"), 0, 0, 0, 0);
        let mut err: *mut c_void = std::ptr::null_mut();

        // Without intermediate dirs fails and sets *error
        let fail = objc_msgSend(
            fm,
            intern_sel("createDirectoryAtURL:withIntermediateDirectories:attributes:error:"),
            nested_url as usize,
            0,
            0,
            &mut err as *mut *mut c_void as usize,
        ) as usize & 1;
        assert_eq!(fail, 0);
        assert!(!err.is_null());
        objc_release(err);
        err = std::ptr::null_mut();

        // With intermediate dirs succeeds
        let ok = objc_msgSend(
            fm,
            intern_sel("createDirectoryAtURL:withIntermediateDirectories:attributes:error:"),
            nested_url as usize,
            1,
            0,
            &mut err as *mut *mut c_void as usize,
        ) as usize & 1;
        assert_eq!(ok, 1);
        assert!(err.is_null() && nested.is_dir());

        // Create visible + hidden files, test contentsOfDirectoryAtURL (skip hidden), copy, move, remove
        let src_file = nested.join("hello.txt");
        let hidden_file = nested.join(".hidden");
        std::fs::write(&src_file, b"sketch").unwrap();
        std::fs::write(&hidden_file, b"secret").unwrap();
        let listed = objc_msgSend(
            fm,
            intern_sel("contentsOfDirectoryAtURL:includingPropertiesForKeys:options:error:"),
            nested_url as usize,
            0,
            1 << 2, // NSDirectoryEnumerationSkipsHiddenFiles
            &mut err as *mut *mut c_void as usize,
        );
        assert!(!listed.is_null() && err.is_null());
        assert_eq!(objc_msgSend(listed, intern_sel("count"), 0, 0, 0, 0) as usize, 1);

        let src_url = url_date::nsurl_file_path(src_file.to_str().unwrap());
        let cp_file = nested.join("copy.txt");
        let cp_url = url_date::nsurl_file_path(cp_file.to_str().unwrap());
        let mv_file = nested.join("moved.txt");
        let mv_url = url_date::nsurl_file_path(mv_file.to_str().unwrap());
        assert_eq!(
            objc_msgSend(fm, intern_sel("copyItemAtURL:toURL:error:"), src_url as usize, cp_url as usize, &mut err as *mut *mut c_void as usize, 0) as usize & 1,
            1
        );
        assert!(cp_file.is_file());
        assert_eq!(
            objc_msgSend(fm, intern_sel("moveItemAtURL:toURL:error:"), cp_url as usize, mv_url as usize, &mut err as *mut *mut c_void as usize, 0) as usize & 1,
            1
        );
        assert!(!cp_file.exists() && mv_file.is_file());
        assert_eq!(
            objc_msgSend(fm, intern_sel("removeItemAtURL:error:"), mv_url as usize, &mut err as *mut *mut c_void as usize, 0, 0) as usize & 1,
            1
        );
        assert!(!mv_file.exists());

        // 2) NSNotificationCenter addObserverForName:object:queue:usingBlock:
        static NOTIF_BLK_DESC: obuntu_abi_objc::blocks::BlockDescriptor = obuntu_abi_objc::blocks::BlockDescriptor {
            reserved: 0,
            size: std::mem::size_of::<obuntu_abi_objc::blocks::BlockLiteral>(),
            copy_helper: None,
            dispose_helper: Some(on_notif_block_dispose),
        };
        let stack_blk = obuntu_abi_objc::blocks::BlockLiteral {
            isa: obuntu_abi_objc::blocks::_NSConcreteStackBlock.as_ptr() as *const c_void,
            flags: std::sync::atomic::AtomicI32::new(obuntu_abi_objc::blocks::BLOCK_HAS_COPY_DISPOSE),
            reserved: 0,
            invoke: on_notif_block as *const () as *const c_void,
            descriptor: &NOTIF_BLK_DESC,
        };

        let nc = objc_msgSend(payload::get_class("NSNotificationCenter") as *mut c_void, intern_sel("defaultCenter"), 0, 0, 0, 0);
        let ev_name = strings::nsstring_from_str("SpotifyBlockEvent");

        let hits0 = BLOCK_NOTIF_HITS.load(Ordering::SeqCst);
        let disp0 = BLOCK_NOTIF_DISPOSED.load(Ordering::SeqCst);
        let pool = obuntu_abi_objc::dispatch::objc_autoreleasePoolPush();
        let token = objc_msgSend(
            nc,
            intern_sel("addObserverForName:object:queue:usingBlock:"),
            ev_name as usize,
            0,
            0,
            &stack_blk as *const _ as usize,
        );
        assert!(!token.is_null());

        objc_msgSend(nc, intern_sel("postNotificationName:object:"), ev_name as usize, 0, 0, 0);
        assert_eq!(BLOCK_NOTIF_HITS.load(Ordering::SeqCst), hits0 + 1);

        objc_msgSend(nc, intern_sel("removeObserver:"), token as usize, 0, 0, 0);
        obuntu_abi_objc::dispatch::objc_autoreleasePoolPop(pool);
        // The queue's thread lets go of it once it is done with the operation.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while BLOCK_NOTIF_DISPOSED.load(Ordering::SeqCst) == disp0 && std::time::Instant::now() < until {
            std::thread::yield_now();
        }
        assert_eq!(BLOCK_NOTIF_DISPOSED.load(Ordering::SeqCst), disp0 + 1);

        // Posting again after removal must not fire block
        objc_msgSend(nc, intern_sel("postNotificationName:object:"), ev_name as usize, 0, 0, 0);
        assert_eq!(BLOCK_NOTIF_HITS.load(Ordering::SeqCst), hits0 + 1);

        for p in [nested_url, listed, src_url, cp_url, mv_url, ev_name, token] {
            objc_release(p);
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn foundation_url_initializers_relative_resolution_and_const_int_unsigned_long_work() {
        init_foundation_classes();

        // Bare alloc'd NSURL with no payload must safely return None from nsurl_to_path (never crash in CFURL)
        let bare = obuntu_abi_objc::runtime::objc_alloc(payload::get_class("NSURL"));
        assert!(url_date::nsurl_to_path(bare).is_none());

        // initWithString:relativeToURL: (Spotify BNCPersistence pattern)
        let base_file = url::url_object(url::UrlData::file("/tmp/spotify-base", true, None));
        let rel_s = strings::nsstring_from_str("BranchData/cache.dat");
        let resolved = objc_msgSend(
            bare,
            intern_sel("initWithString:relativeToURL:"),
            rel_s as usize,
            base_file as usize,
            0,
            0,
        );
        assert_eq!(resolved, bare);
        assert_eq!(url_date::nsurl_to_path(resolved).as_deref(), Some("/tmp/spotify-base/BranchData/cache.dat"));

        // +URLWithString:relativeToURL: for HTTP URLs
        let ucls = payload::get_class("NSURL") as *mut c_void;
        let http_base = url_date::nsurl_from_string("https://api.spotify.com/v1/tracks");
        let rel_ep = strings::nsstring_from_str("albums?limit=10");
        let http_rel = objc_msgSend(
            ucls,
            intern_sel("URLWithString:relativeToURL:"),
            rel_ep as usize,
            http_base as usize,
            0,
            0,
        );
        let http_abs = objc_msgSend(http_rel, intern_sel("absoluteString"), 0, 0, 0, 0);
        assert_eq!(
            strings::nsstring_to_string(http_abs).as_deref(),
            Some("https://api.spotify.com/v1/albums?limit=10")
        );

        // initFileURLWithPath:isDirectory: & URLByAppendingPathComponent: with empty/nil
        let f_inst = obuntu_abi_objc::runtime::objc_alloc(payload::get_class("NSURL"));
        let fp = strings::nsstring_from_str("/var/tmp/spot");
        let f_url = objc_msgSend(f_inst, intern_sel("initFileURLWithPath:isDirectory:"), fp as usize, 1, 0, 0);
        assert_eq!(url_date::nsurl_to_path(f_url).as_deref(), Some("/var/tmp/spot"));
        let same_url = objc_msgSend(f_url, intern_sel("URLByAppendingPathComponent:"), 0, 0, 0, 0);
        assert_eq!(url_date::nsurl_to_path(same_url).as_deref(), Some("/var/tmp/spot"));

        // NSConstantIntegerNumber unsignedLongValue
        #[repr(C)]
        struct RawConstInt {
            isa: *const obuntu_abi_objc::runtime::ObjcClass,
            enc: *const c_char,
            val: i64,
        }
        let enc = CString::new("Q").unwrap();
        let ci = RawConstInt {
            isa: payload::get_class("NSConstantIntegerNumber"),
            enc: enc.as_ptr(),
            val: 123_456_789,
        };
        assert_eq!(
            objc_msgSend(&ci as *const _ as *mut c_void, intern_sel("unsignedLongValue"), 0, 0, 0, 0) as u64,
            123_456_789
        );

        for p in [bare, base_file, rel_s, http_base, rel_ep, http_rel, http_abs, f_url, fp, same_url] {
            objc_release(p);
        }
    }

    #[test]
    fn foundation_nsobject_classname_and_userdefaults_typed_getters_work() {
        init_foundation_classes();

        // -[NSObject className] & +[NSObject className] on subclass
        let sub_name = CString::new("_TtC6Sketch11MSLogActionTest").unwrap();
        let sub_cls = objc_allocateClassPair(std::ptr::null(), sub_name.as_ptr(), 0);
        objc_registerClassPair(sub_cls);
        let sub_inst = objc_alloc_init(sub_cls);

        let inst_cname = objc_msgSend(sub_inst, intern_sel("className"), 0, 0, 0, 0);
        let cls_cname = objc_msgSend(sub_cls as *mut c_void, intern_sel("className"), 0, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(inst_cname).as_deref(), Some("_TtC6Sketch11MSLogActionTest"));
        assert_eq!(strings::nsstring_to_string(cls_cname).as_deref(), Some("_TtC6Sketch11MSLogActionTest"));

        // NSUserDefaults dictionaryForKey: / arrayForKey: / stringArrayForKey: / dataForKey:
        let defs = objc_msgSend(payload::get_class("NSUserDefaults") as *mut c_void, intern_sel("standardUserDefaults"), 0, 0, 0, 0);
        let dk = strings::nsstring_from_str("cgpt_dict");
        let ak = strings::nsstring_from_str("cgpt_arr");
        let mak = strings::nsstring_from_str("cgpt_mixed_arr");
        let datak = strings::nsstring_from_str("cgpt_data");
        let ik = strings::nsstring_from_str("k");
        let iv = strings::nsstring_from_str("v");
        let dval = collections::nsdict_from_pairs(vec![(ik, iv)]);
        let sarr = collections::nsarray_from_vec(vec![ik, iv]);
        let num = collections::nsnumber_int(7);
        let marr = collections::nsarray_from_vec(vec![ik, num]);
        let bval = collections::nsdata_from_bytes(b"hello");

        objc_msgSend(defs, intern_sel("setObject:forKey:"), dval as usize, dk as usize, 0, 0);
        objc_msgSend(defs, intern_sel("setObject:forKey:"), sarr as usize, ak as usize, 0, 0);
        objc_msgSend(defs, intern_sel("setObject:forKey:"), marr as usize, mak as usize, 0, 0);
        objc_msgSend(defs, intern_sel("setObject:forKey:"), bval as usize, datak as usize, 0, 0);

        assert!(support::asks(dval, "isEqual:", &[objc_msgSend(defs, intern_sel("dictionaryForKey:"), dk as usize, 0, 0, 0) as usize]));
        assert!(objc_msgSend(defs, intern_sel("dictionaryForKey:"), ak as usize, 0, 0, 0).is_null());
        assert!(support::asks(sarr, "isEqual:", &[objc_msgSend(defs, intern_sel("arrayForKey:"), ak as usize, 0, 0, 0) as usize]));
        assert!(support::asks(sarr, "isEqual:", &[objc_msgSend(defs, intern_sel("stringArrayForKey:"), ak as usize, 0, 0, 0) as usize]));
        assert!(objc_msgSend(defs, intern_sel("stringArrayForKey:"), mak as usize, 0, 0, 0).is_null());
        assert!(support::asks(bval, "isEqual:", &[objc_msgSend(defs, intern_sel("dataForKey:"), datak as usize, 0, 0, 0) as usize]));
        assert!(objc_msgSend(defs, intern_sel("dataForKey:"), dk as usize, 0, 0, 0).is_null());

        for p in [sub_inst, inst_cname, cls_cname, dk, ak, mak, datak, ik, iv, dval, sarr, num, marr, bval] {
            objc_release(p);
        }
    }

    static TIMER_BLOCK_HITS: AtomicUsize = AtomicUsize::new(0);

    extern "C" fn on_timer_block(_blk: *mut c_void, timer: *mut c_void) {
        if !timer.is_null() {
            TIMER_BLOCK_HITS.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn foundation_per_thread_runloop_and_block_timer_work() {
        init_foundation_classes();

        // Worker threads get distinct per-thread NSRunLoop instances separate from mainRunLoop
        let rl_cls = payload::get_class("NSRunLoop") as *mut c_void;
        let main_rl = objc_msgSend(rl_cls, intern_sel("mainRunLoop"), 0, 0, 0, 0) as usize;
        // Both are there at once, as what a thread leaves may be used for the next.
        let both = std::sync::Arc::new(std::sync::Barrier::new(2));
        let [worker1, worker2] = [both.clone(), both]
            .map(|both| {
                std::thread::spawn(move || {
                    let cls = payload::get_class("NSRunLoop") as *mut c_void;
                    let r1 = objc_msgSend(cls, intern_sel("currentRunLoop"), 0, 0, 0, 0) as usize;
                    let r2 = objc_msgSend(cls, intern_sel("currentRunLoop"), 0, 0, 0, 0) as usize;
                    assert_eq!(r1, r2);
                    both.wait();
                    r1
                })
            })
            .map(|t| t.join().unwrap());
        assert_ne!(worker1, 0);
        assert_ne!(worker1, main_rl);
        assert_ne!(worker2, main_rl);
        assert_ne!(worker1, worker2);

        // NSTimer scheduledTimerWithTimeInterval:repeats:block:
        static TIMER_BLK_DESC: obuntu_abi_objc::blocks::BlockDescriptor = obuntu_abi_objc::blocks::BlockDescriptor {
            reserved: 0,
            size: std::mem::size_of::<obuntu_abi_objc::blocks::BlockLiteral>(),
            copy_helper: None,
            dispose_helper: None,
        };
        let stack_blk = obuntu_abi_objc::blocks::BlockLiteral {
            isa: obuntu_abi_objc::blocks::_NSConcreteStackBlock.as_ptr() as *const c_void,
            flags: std::sync::atomic::AtomicI32::new(0),
            reserved: 0,
            invoke: on_timer_block as *const () as *const c_void,
            descriptor: &TIMER_BLK_DESC,
        };

        let tcls = payload::get_class("NSTimer") as *mut c_void;
        let hits0 = TIMER_BLOCK_HITS.load(Ordering::SeqCst);
        type Made = extern "C-unwind" fn(*mut c_void, *const c_char, f64, bool, usize) -> *mut c_void;
        let made = intern_sel("scheduledTimerWithTimeInterval:repeats:block:");
        // SAFETY: the method, as it is declared.
        let f: Made = unsafe { std::mem::transmute(obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(tcls), made)) };
        let timer = f(tcls, made, 0.01, false, &stack_blk as *const _ as usize);
        assert!(!timer.is_null());

        let cur_rl = objc_msgSend(rl_cls, intern_sel("currentRunLoop"), 0, 0, 0, 0);
        let soon = url_date::nsdate_from_reference(obuntu_abi_darwin::runloop::cf_absolute_time_now() + 0.5);
        let ran = objc_msgSend(cur_rl, intern_sel("runMode:beforeDate:"), 0, soon as usize, 0, 0) as usize & 1;
        assert_eq!(ran, 1);
        assert_eq!(TIMER_BLOCK_HITS.load(Ordering::SeqCst), hits0 + 1);

        objc_release(soon);
    }

    #[test]
    fn payload_type_id_guard_prevents_type_confusion_in_nsurl_and_format_nsstring() {
        init_foundation_classes();

        let s = strings::nsstring_from_str("hello");
        let u = url_date::nsurl_file_path("/tmp/sketch.doc");
        let k = strings::nsstring_from_str("a");
        let v = strings::nsstring_from_str("b");
        let d = collections::nsdict_from_pairs(vec![(k, v)]);
        let dom = strings::nsstring_from_str("SketchDomain");
        let err = objc_msgSend(
            payload::get_class("NSError") as *mut c_void,
            intern_sel("errorWithDomain:code:userInfo:"),
            dom as usize,
            7,
            0,
            0,
        );
        let bare_obj = objc_alloc_init(obuntu_abi_objc::runtime::ns_object_class());

        // Cross-type payload_ref / payload_mut MUST return None (never reinterpret memory)
        assert!(unsafe { payload::payload_ref::<url_date::UrlData>(s) }.is_none());
        assert!(unsafe { payload::payload_mut::<url_date::UrlData>(s) }.is_none());
        assert!(unsafe { payload::payload_ref::<url_date::UrlData>(d) }.is_none());
        assert!(unsafe { payload::payload_ref::<url_date::UrlData>(err) }.is_none());
        assert!(unsafe { payload::payload_ref::<url_date::UrlData>(bare_obj) }.is_none());
        assert!(unsafe { payload::payload_ref::<url_date::UrlData>(u) }.is_some());

        // nsurl_to_path on non-NSURL objects must safely return None
        assert!(url_date::nsurl_to_path(s).is_none());
        assert!(url_date::nsurl_to_path(d).is_none());
        assert!(url_date::nsurl_to_path(err).is_none());
        assert!(url_date::nsurl_to_path(bare_obj).is_none());
        assert_eq!(url_date::nsurl_to_path(u).as_deref(), Some("/tmp/sketch.doc"));

        // `%@` writes NSString, NSURL, NSDictionary, and NSError cleanly
        let formatted = format::format(
            "%@ | %@ | %@ | %@",
            &mut obuntu_abi_objc::variadic::VaArgs::in_slots([s as u64, u as u64, d as u64, err as u64].as_ptr()),
            None,
        );
        assert!(formatted.contains("hello"));
        assert!(formatted.contains("/tmp/sketch.doc"));
        assert!(formatted.contains("SketchDomain error 7"));

        for p in [s, u, k, v, d, dom, err, bare_obj] {
            objc_release(p);
        }
    }

    #[test]
    fn nsdata_get_bytes_immortal_singletons_and_nsobject_kvo_work() {
        init_foundation_classes();

        // 1. NSData getBytes:, getBytes:length:, getBytes:range:, subdataWithRange:
        let raw = b"0123456789ABCDEF";
        let data = collections::nsdata_from_bytes(raw);

        let mut full = [0u8; 16];
        objc_msgSend(data, intern_sel("getBytes:"), full.as_mut_ptr() as usize, 0, 0, 0);
        assert_eq!(&full, raw);

        let mut partial = [0xAAu8; 8];
        objc_msgSend(data, intern_sel("getBytes:length:"), partial.as_mut_ptr() as usize, 5, 0, 0);
        assert_eq!(&partial[..5], b"01234");
        assert_eq!(&partial[5..], &[0xAA, 0xAA, 0xAA]);

        // Length larger than data clamps cleanly to data.len()
        let mut big = [0x55u8; 20];
        objc_msgSend(data, intern_sel("getBytes:length:"), big.as_mut_ptr() as usize, 100, 0, 0);
        assert_eq!(&big[..16], raw);
        assert_eq!(&big[16..], &[0x55, 0x55, 0x55, 0x55]);

        // getBytes:range:
        let mut ranged = [0u8; 4];
        objc_msgSend(
            data,
            intern_sel("getBytes:range:"),
            ranged.as_mut_ptr() as usize,
            10,
            4,
            0,
        );
        assert_eq!(&ranged, b"ABCD");

        // Out-of-bounds range and null destination must not panic or write out of bounds
        let mut oob = [0xCCu8; 4];
        objc_msgSend(data, intern_sel("getBytes:range:"), oob.as_mut_ptr() as usize, 99, 4, 0);
        assert_eq!(&oob, &[0xCC; 4]);
        objc_msgSend(data, intern_sel("getBytes:length:"), 0, 10, 0, 0);
        objc_msgSend(data, intern_sel("getBytes:range:"), 0, 0, 4, 0);
        objc_msgSend(data, intern_sel("getBytes:"), 0, 0, 0, 0);

        let sub = objc_msgSend(data, intern_sel("subdataWithRange:"), 4, 6, 0, 0);
        assert_eq!(collections::nsdata_to_vec(sub).as_deref(), Some(b"456789".as_slice()));
        objc_release(sub);
        objc_release(data);

        // 2. Immortal singletons survive repeated objc_release + NSProcessInfo.thermalState
        let pi_cls = payload::get_class("NSProcessInfo") as *mut c_void;
        let pi = objc_msgSend(pi_cls, intern_sel("processInfo"), 0, 0, 0, 0);
        assert!(!pi.is_null());
        for _ in 0..5 {
            objc_release(pi);
        }
        let pi2 = objc_msgSend(pi_cls, intern_sel("processInfo"), 0, 0, 0, 0);
        assert_eq!(pi, pi2);
        let thermal = objc_msgSend(pi, intern_sel("thermalState"), 0, 0, 0, 0) as isize;
        assert!((0..=3).contains(&thermal), "it is as hot as it is: {thermal}");
        let pname = objc_msgSend(pi, intern_sel("processName"), 0, 0, 0, 0);
        assert!(!pname.is_null());

        let singletons = [
            objc_msgSend(payload::get_class("NSFileManager") as *mut c_void, intern_sel("defaultManager"), 0, 0, 0, 0),
            objc_msgSend(payload::get_class("NSUserDefaults") as *mut c_void, intern_sel("standardUserDefaults"), 0, 0, 0, 0),
            objc_msgSend(payload::get_class("NSNotificationCenter") as *mut c_void, intern_sel("defaultCenter"), 0, 0, 0, 0),
            objc_msgSend(payload::get_class("NSBundle") as *mut c_void, intern_sel("mainBundle"), 0, 0, 0, 0),
            objc_msgSend(payload::get_class("NSRunLoop") as *mut c_void, intern_sel("mainRunLoop"), 0, 0, 0, 0),
            objc_msgSend(payload::get_class("NSThread") as *mut c_void, intern_sel("mainThread"), 0, 0, 0, 0),
            objc_msgSend(payload::get_class("NSOperationQueue") as *mut c_void, intern_sel("mainQueue"), 0, 0, 0, 0),
            objc_msgSend(payload::get_class("NSLocale") as *mut c_void, intern_sel("currentLocale"), 0, 0, 0, 0),
            objc_msgSend(payload::get_class("NSLocale") as *mut c_void, intern_sel("systemLocale"), 0, 0, 0, 0),
        ];
        for s in singletons {
            assert!(!s.is_null());
            for _ in 0..4 {
                objc_release(s);
            }
            assert!(!obuntu_abi_objc::runtime::object_getClass(s).is_null());
        }

        // 3. NSObject KVO addObserver/removeObserver
        let target = objc_alloc_init(obuntu_abi_objc::runtime::ns_object_class());
        let observer = objc_alloc_init(obuntu_abi_objc::runtime::ns_object_class());
        let kp1 = strings::nsstring_from_str("effectiveAppearance");
        let kp2 = strings::nsstring_from_str("isRunning");
        let ctx1 = 0x1234usize;
        let ctx2 = 0x5678usize;

        assert_eq!(kvc::observer_count(target), 0);
        objc_msgSend(
            target,
            intern_sel("addObserver:forKeyPath:options:context:"),
            observer as usize,
            kp1 as usize,
            1,
            ctx1,
        );
        objc_msgSend(
            target,
            intern_sel("addObserver:forKeyPath:options:context:"),
            observer as usize,
            kp2 as usize,
            1,
            ctx2,
        );
        assert_eq!(kvc::observer_count(target), 2);

        // Remove only kp1 with ctx1
        objc_msgSend(
            target,
            intern_sel("removeObserver:forKeyPath:context:"),
            observer as usize,
            kp1 as usize,
            ctx1,
            0,
        );
        assert_eq!(kvc::observer_count(target), 1);

        // Remove kp2 without context
        objc_msgSend(
            target,
            intern_sel("removeObserver:forKeyPath:"),
            observer as usize,
            kp2 as usize,
            0,
            0,
        );
        assert_eq!(kvc::observer_count(target), 0);

        for p in [target, observer, kp1, kp2] {
            objc_release(p);
        }
    }

    #[test]
    fn opqueue_blocks_collections_kvc_uuid_url_fm_session_df_and_os_version_work() {
        use obuntu_abi_objc::blocks::{BlockDescriptor, BlockLiteral};
        use obuntu_abi_objc::dispatch::objc_msgSend_stret;
        use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};

        init_foundation_classes();

        // 1. NSOperationQueue: addOperationWithBlock:, suspended, cancel, QoS, name, underlyingQueue, waitUntilAllOperationsAreFinished
        static OP_HITS: AtomicUsize = AtomicUsize::new(0);
        static OP_CANCEL_HITS: AtomicUsize = AtomicUsize::new(0);
        extern "C" fn op_block_fn(_blk: *mut c_void) {
            OP_HITS.fetch_add(1, Ordering::SeqCst);
        }
        extern "C" fn op_cancel_block_fn(_blk: *mut c_void) {
            OP_CANCEL_HITS.fetch_add(1, Ordering::SeqCst);
        }
        static OP_DESC: BlockDescriptor = BlockDescriptor {
            reserved: 0,
            size: std::mem::size_of::<BlockLiteral>(),
            copy_helper: None,
            dispose_helper: None,
        };
        let mut blk = BlockLiteral {
            isa: std::ptr::null_mut(),
            flags: AtomicI32::new(0),
            reserved: 0,
            invoke: op_block_fn as *const c_void,
            descriptor: &OP_DESC,
        };
        let mut cancel_blk = BlockLiteral {
            isa: std::ptr::null_mut(),
            flags: AtomicI32::new(0),
            reserved: 0,
            invoke: op_cancel_block_fn as *const c_void,
            descriptor: &OP_DESC,
        };

        let opq_cls = payload::get_class("NSOperationQueue");
        let bg_q = objc_alloc_init(opq_cls);
        objc_msgSend(bg_q, intern_sel("setQualityOfService:"), 25, 0, 0, 0);
        assert_eq!(objc_msgSend(bg_q, intern_sel("qualityOfService"), 0, 0, 0, 0) as isize, 25);
        let qname = strings::nsstring_from_str("teams.worker");
        objc_msgSend(bg_q, intern_sel("setName:"), qname as usize, 0, 0, 0);
        let got_qname = objc_msgSend(bg_q, intern_sel("name"), 0, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(got_qname).as_deref(), Some("teams.worker"));

        // Suspended queue holds blocks until resumed, and cancelled ones do not run
        objc_msgSend(bg_q, intern_sel("setSuspended:"), 1, 0, 0, 0);
        assert_eq!(objc_msgSend(bg_q, intern_sel("isSuspended"), 0, 0, 0, 0) as usize & 1, 1);
        objc_msgSend(bg_q, intern_sel("addOperationWithBlock:"), (&mut cancel_blk as *mut BlockLiteral) as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(bg_q, intern_sel("operationCount"), 0, 0, 0, 0) as usize, 1);
        objc_msgSend(bg_q, intern_sel("cancelAllOperations"), 0, 0, 0, 0);
        // It goes on its way out like any other, which a suspended queue has none do.
        objc_msgSend(bg_q, intern_sel("setSuspended:"), 0, 0, 0, 0);
        objc_msgSend(bg_q, intern_sel("waitUntilAllOperationsAreFinished"), 0, 0, 0, 0);
        assert_eq!(objc_msgSend(bg_q, intern_sel("operationCount"), 0, 0, 0, 0) as usize, 0);
        assert_eq!(OP_CANCEL_HITS.load(Ordering::SeqCst), 0);

        // Dispatch 5 blocks on background queue and wait
        let hits0 = OP_HITS.load(Ordering::SeqCst);
        for _ in 0..5 {
            objc_msgSend(bg_q, intern_sel("addOperationWithBlock:"), (&mut blk as *mut BlockLiteral) as usize, 0, 0, 0);
        }
        objc_msgSend(bg_q, intern_sel("waitUntilAllOperationsAreFinished"), 0, 0, 0, 0);
        assert_eq!(OP_HITS.load(Ordering::SeqCst), hits0 + 5);
        assert_eq!(objc_msgSend(bg_q, intern_sel("operationCount"), 0, 0, 0, 0) as usize, 0);

        // Underlying GCD queue getter/setter
        let gcd_q = obuntu_abi_darwin::sync::dispatch_get_global_queue(0, 0);
        objc_msgSend(bg_q, intern_sel("setUnderlyingQueue:"), gcd_q as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(bg_q, intern_sel("underlyingQueue"), 0, 0, 0, 0), gcd_q);

        // 2. NSSet setWithObject:, setWithArray:, setWithObjects:
        let set_cls = payload::get_class("NSSet") as *mut c_void;
        let s1 = strings::nsstring_from_str("alpha");
        let s2 = strings::nsstring_from_str("beta");
        let s3 = strings::nsstring_from_str("alpha"); // duplicate value
        let set_one = objc_msgSend(set_cls, intern_sel("setWithObject:"), s1 as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(set_one, intern_sel("count"), 0, 0, 0, 0) as usize, 1);
        let arr_dups = collections::nsarray_from_vec(vec![s1, s2, s3]);
        let set_arr = objc_msgSend(set_cls, intern_sel("setWithArray:"), arr_dups as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(set_arr, intern_sel("count"), 0, 0, 0, 0) as usize, 2);
        let set_var = objc_msgSend(set_cls, intern_sel("setWithObjects:"), s1 as usize, s2 as usize, s3 as usize, 0);
        assert_eq!(objc_msgSend(set_var, intern_sel("count"), 0, 0, 0, 0) as usize, 2);

        // 3. NSDictionary enumerateKeysAndObjectsUsingBlock: & addEntriesFromDictionary:
        static DICT_ENUM_COUNT: AtomicUsize = AtomicUsize::new(0);
        extern "C" fn dict_enum_fn(_blk: *mut c_void, _k: *mut c_void, _v: *mut c_void, stop: *mut u8) {
            let n = DICT_ENUM_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
            if n >= 2 && !stop.is_null() {
                unsafe { *stop = 1; }
            }
        }
        let mut dict_blk = BlockLiteral {
            isa: std::ptr::null_mut(),
            flags: AtomicI32::new(0),
            reserved: 0,
            invoke: dict_enum_fn as *const c_void,
            descriptor: &OP_DESC,
        };
        let md = collections::nsmutabledict_empty();
        let k1 = strings::nsstring_from_str("k1");
        let k2 = strings::nsstring_from_str("k2");
        let k3 = strings::nsstring_from_str("k3");
        let extra_d = collections::nsdict_from_pairs(vec![(k1, s1), (k2, s2), (k3, s1)]);
        objc_msgSend(md, intern_sel("addEntriesFromDictionary:"), extra_d as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(md, intern_sel("count"), 0, 0, 0, 0) as usize, 3);
        DICT_ENUM_COUNT.store(0, Ordering::SeqCst);
        objc_msgSend(md, intern_sel("enumerateKeysAndObjectsUsingBlock:"), (&mut dict_blk as *mut BlockLiteral) as usize, 0, 0, 0);
        assert_eq!(DICT_ENUM_COUNT.load(Ordering::SeqCst), 2);

        // 4. NSArray arrayByAddingObjectsFromArray:
        let a1 = collections::nsarray_from_vec(vec![s1]);
        let a2 = collections::nsarray_from_vec(vec![s2]);
        let combined = objc_msgSend(a1, intern_sel("arrayByAddingObjectsFromArray:"), a2 as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(combined, intern_sel("count"), 0, 0, 0, 0) as usize, 2);

        // 5. NSObject KVC & NSUserDefaults setValue:forKey: / persistentDomainForName:
        let kvc_obj = objc_alloc_init(obuntu_abi_objc::runtime::ns_object_class());
        let kvc_key = strings::nsstring_from_str("customProp");
        objc_msgSend(kvc_obj, intern_sel("setValue:forKey:"), s1 as usize, kvc_key as usize, 0, 0);
        assert_eq!(objc_msgSend(kvc_obj, intern_sel("valueForKey:"), kvc_key as usize, 0, 0, 0), s1);

        let defs = objc_msgSend(payload::get_class("NSUserDefaults") as *mut c_void, intern_sel("standardUserDefaults"), 0, 0, 0, 0);
        let dkey = strings::nsstring_from_str("cgpt_test_kvc");
        objc_msgSend(defs, intern_sel("setValue:forKey:"), s2 as usize, dkey as usize, 0, 0);
        assert_eq!(strings::nsstring_to_string(objc_msgSend(defs, intern_sel("stringForKey:"), dkey as usize, 0, 0, 0)).as_deref(), Some("beta"));
        let dom_name = strings::nsstring_from_str(&defaults::own_name());
        let pdom = objc_msgSend(defs, intern_sel("persistentDomainForName:"), dom_name as usize, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(objc_msgSend(pdom, intern_sel("objectForKey:"), dkey as usize, 0, 0, 0)).as_deref(), Some("beta"));

        // 6. NSUUID initWithUUIDString: / initWithUUIDBytes: / getUUIDBytes:
        let uuid_cls = payload::get_class("NSUUID");
        let valid_str = strings::nsstring_from_str("123e4567-e89b-12d3-a456-426614174000");
        let bad_str = strings::nsstring_from_str("not-a-uuid");
        let u_alloc = obuntu_abi_objc::runtime::class_createInstance(uuid_cls, 0);
        let u_ok = objc_msgSend(u_alloc, intern_sel("initWithUUIDString:"), valid_str as usize, 0, 0, 0);
        assert!(!u_ok.is_null());
        assert_eq!(
            strings::nsstring_to_string(objc_msgSend(u_ok, intern_sel("UUIDString"), 0, 0, 0, 0)).as_deref(),
            Some("123E4567-E89B-12D3-A456-426614174000")
        );
        let u_bad_alloc = obuntu_abi_objc::runtime::class_createInstance(uuid_cls, 0);
        assert!(objc_msgSend(u_bad_alloc, intern_sel("initWithUUIDString:"), bad_str as usize, 0, 0, 0).is_null());

        let raw_bytes: [u8; 16] = [0x12, 0x3e, 0x45, 0x67, 0xe8, 0x9b, 0x12, 0xd3, 0xa4, 0x56, 0x42, 0x66, 0x14, 0x17, 0x40, 0x00];
        let u_bytes_alloc = obuntu_abi_objc::runtime::class_createInstance(uuid_cls, 0);
        let u_bytes = objc_msgSend(u_bytes_alloc, intern_sel("initWithUUIDBytes:"), raw_bytes.as_ptr() as usize, 0, 0, 0);
        let mut out_bytes = [0u8; 16];
        objc_msgSend(u_bytes, intern_sel("getUUIDBytes:"), out_bytes.as_mut_ptr() as usize, 0, 0, 0);
        assert_eq!(out_bytes, raw_bytes);
        assert_eq!(objc_msgSend(u_ok, intern_sel("isEqual:"), u_bytes as usize, 0, 0, 0) as usize & 1, 1);

        // 7. NSURL fileURLWithFileSystemRepresentation:isDirectory:relativeToURL:
        let url_cls = payload::get_class("NSURL") as *mut c_void;
        let base_u = url::url_object(url::UrlData::file("/tmp/obuntu-base", true, None));
        let rel_c = std::ffi::CString::new("sub/file.txt").unwrap();
        let fs_u = objc_msgSend(
            url_cls,
            intern_sel("fileURLWithFileSystemRepresentation:isDirectory:relativeToURL:"),
            rel_c.as_ptr() as usize,
            0,
            base_u as usize,
            0,
        );
        assert_eq!(url_date::nsurl_to_path(fs_u).as_deref(), Some("/tmp/obuntu-base/sub/file.txt"));

        // 8. NSFileManager replaceItemAtURL:withItemAtURL:backupItemName:options:resultingItemURL:error:
        let tmp_dir = std::env::temp_dir().join(format!("obuntu-replace-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let orig_f = tmp_dir.join("orig.txt");
        let new_f = tmp_dir.join("new.txt");
        std::fs::write(&orig_f, b"old").unwrap();
        std::fs::write(&new_f, b"replaced").unwrap();
        let orig_u = url_date::nsurl_file_path(&orig_f.to_string_lossy());
        let new_u = url_date::nsurl_file_path(&new_f.to_string_lossy());
        let fm = objc_msgSend(payload::get_class("NSFileManager") as *mut c_void, intern_sel("defaultManager"), 0, 0, 0, 0);
        let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(
            obuntu_abi_objc::runtime::object_getClass(fm),
            intern_sel("replaceItemAtURL:withItemAtURL:backupItemName:options:resultingItemURL:error:"),
        );
        assert!(!imp.is_null());
        let replace_fn: extern "C-unwind" fn(
            *mut c_void,
            *const c_char,
            *const c_void,
            *const c_void,
            *const c_void,
            usize,
            *mut *mut c_void,
            *mut *mut c_void,
        ) -> bool = unsafe { std::mem::transmute(imp) };
        let mut res_url: *mut c_void = std::ptr::null_mut();
        let mut fm_err: *mut c_void = std::ptr::null_mut();
        let ok = replace_fn(
            fm,
            intern_sel("replaceItemAtURL:withItemAtURL:backupItemName:options:resultingItemURL:error:"),
            orig_u,
            new_u,
            std::ptr::null(),
            0,
            &mut res_url,
            &mut fm_err,
        );
        assert!(ok);
        assert!(fm_err.is_null());
        assert_eq!(std::fs::read(&orig_f).unwrap(), b"replaced");
        assert_eq!(url_date::nsurl_to_path(res_url).as_deref(), Some(orig_f.to_string_lossy().as_ref()));
        let _ = std::fs::remove_dir_all(&tmp_dir);

        // 9. NSURLSession sessionWithConfiguration:
        let scfg = objc_msgSend(
            payload::get_class("NSURLSessionConfiguration") as *mut c_void,
            intern_sel("defaultSessionConfiguration"),
            0,
            0,
            0,
            0,
        );
        let sess = objc_msgSend(
            payload::get_class("NSURLSession") as *mut c_void,
            intern_sel("sessionWithConfiguration:"),
            scfg as usize,
            0,
            0,
            0,
        );
        assert!(!sess.is_null());
        // The session keeps its own copy of the configuration, as NSURLSession does.
        let got_cfg = objc_msgSend(sess, intern_sel("configuration"), 0, 0, 0, 0);
        assert!(!got_cfg.is_null() && got_cfg != scfg);
        assert_eq!(objc_msgSend(got_cfg, intern_sel("HTTPMaximumConnectionsPerHost"), 0, 0, 0, 0) as usize, 6);

        // 10. NSDateFormatter setDateStyle:/dateStyle/setTimeStyle:/timeStyle
        let df = objc_alloc_init(payload::get_class("NSDateFormatter"));
        objc_msgSend(df, intern_sel("setDateStyle:"), 2, 0, 0, 0);
        objc_msgSend(df, intern_sel("setTimeStyle:"), 1, 0, 0, 0);
        assert_eq!(objc_msgSend(df, intern_sel("dateStyle"), 0, 0, 0, 0) as usize, 2);
        assert_eq!(objc_msgSend(df, intern_sel("timeStyle"), 0, 0, 0, 0) as usize, 1);

        // 11. NSProcessInfo operatingSystemVersion via sret (24-byte NSOperatingSystemVersion)
        let pi = objc_msgSend(payload::get_class("NSProcessInfo") as *mut c_void, intern_sel("processInfo"), 0, 0, 0, 0);
        assert_eq!(obuntu_abi_objc::runtime::object_getClass(pi), payload::get_class("NSProcessInfo"));
        let mut os_ver = system::NSOperatingSystemVersion { major: 0, minor: 0, patch: 0 };
        objc_msgSend_stret(
            &mut os_ver as *mut _ as *mut c_void,
            pi,
            intern_sel("operatingSystemVersion"),
            0,
            0,
            0,
        );
        assert_eq!(os_ver, system::NSOperatingSystemVersion { major: 15, minor: 3, patch: 0 });

        for p in [
            bg_q, qname, got_qname, s1, s2, s3, set_one, arr_dups, set_arr, set_var, md, k1, k2, k3,
            extra_d, a1, a2, combined, kvc_obj, kvc_key, dkey, dom_name, pdom, valid_str, bad_str,
            u_ok, u_bad_alloc, u_bytes, base_u, fs_u, orig_u, new_u, res_url, df,
        ] {
            if !p.is_null() {
                objc_release(p);
            }
        }
    }

    #[test]
    fn teams_c_functions_and_spotify_sketch_foundation_selectors_work() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        // 1. Foundation C functions exported & callable
        for name in [
            "_NSUserName",
            "_NSFullUserName",
            "_NSHomeDirectory",
            "_NSHomeDirectoryForUser",
            "_NSTemporaryDirectory",
            "_NSOpenStepRootDirectory",
        ] {
            assert!(syms.contains_key(name), "missing symbol {name}");
        }
        let uname = system::ns_user_name();
        let fname = system::ns_full_user_name();
        let hdir = system::ns_home_directory();
        let hdir_u = system::ns_home_directory_for_user(uname);
        let tdir = system::ns_temporary_directory();
        let rdir = system::ns_openstep_root_directory();
        assert!(!strings::nsstring_to_string(uname).unwrap_or_default().is_empty());
        assert!(!strings::nsstring_to_string(fname).unwrap_or_default().is_empty());
        assert!(!strings::nsstring_to_string(hdir).unwrap_or_default().is_empty());
        assert_eq!(strings::nsstring_to_string(hdir), strings::nsstring_to_string(hdir_u));
        assert!(strings::nsstring_to_string(tdir).unwrap_or_default().ends_with('/'));
        assert_eq!(strings::nsstring_to_string(rdir).as_deref(), Some("/"));

        // 2. NSRunLoop -currentMode
        let rl = objc_msgSend(payload::get_class("NSRunLoop") as *mut c_void, intern_sel("mainRunLoop"), 0, 0, 0, 0);
        let mode = objc_msgSend(rl, intern_sel("currentMode"), 0, 0, 0, 0);
        assert!(mode.is_null(), "it is in none while it does not run");

        // 3. NSString +stringWithCString:, -dataUsingEncoding:, -dataUsingEncoding:allowLossyConversion:, -initWithFormat:arguments:, -rangeOfCharacterFromSet:
        let scls = payload::get_class("NSString") as *mut c_void;
        let raw_c = CString::new("hello123").unwrap();
        let cs = objc_msgSend(scls, intern_sel("stringWithCString:"), raw_c.as_ptr() as usize, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(cs).as_deref(), Some("hello123"));
        let utf8_data = objc_msgSend(cs, intern_sel("dataUsingEncoding:"), 4, 0, 0, 0);
        assert_eq!(collections::nsdata_to_vec(utf8_data).as_deref(), Some(b"hello123".as_slice()));
        let lossy_data = objc_msgSend(cs, intern_sel("dataUsingEncoding:allowLossyConversion:"), 4, 1, 0, 0);
        assert_eq!(collections::nsdata_to_vec(lossy_data).as_deref(), Some(b"hello123".as_slice()));

        let digits = objc_msgSend(
            payload::get_class("NSCharacterSet") as *mut c_void,
            intern_sel("decimalDigitCharacterSet"),
            0,
            0,
            0,
            0,
        );
        let r = strings::str_range_of_char_from_set_opts(cs, intern_sel("rangeOfCharacterFromSet:options:"), digits, 0);
        assert_eq!(r, strings::NSRange { location: 5, length: 1 });
        let fmt_plain = strings::nsstring_from_str("plain-no-va");
        let va_alloc = obuntu_abi_objc::runtime::class_createInstance(payload::get_class("NSString"), 0);
        let va_res = objc_msgSend(va_alloc, intern_sel("initWithFormat:arguments:"), fmt_plain as usize, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(va_res).as_deref(), Some("plain-no-va"));

        // 4. NSData +dataWithContentsOfURL:options:error: & +dataWithContentsOfFile:options:error:
        let tmp_dir = std::env::temp_dir().join(format!("obuntu-extra-sel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(tmp_dir.join("nested")).unwrap();
        let bin_path = tmp_dir.join("sample.bin");
        std::fs::write(&bin_path, b"payload-bytes").unwrap();
        std::fs::write(tmp_dir.join("nested/child.txt"), b"hi").unwrap();

        let dcls = payload::get_class("NSData") as *mut c_void;
        let bin_url = url_date::nsurl_file_path(&bin_path.to_string_lossy());
        let bin_path_ns = strings::nsstring_from_str(&bin_path.to_string_lossy());
        let mut d_err: *mut c_void = std::ptr::null_mut();
        let d_from_url = objc_msgSend(
            dcls,
            intern_sel("dataWithContentsOfURL:options:error:"),
            bin_url as usize,
            0,
            (&mut d_err as *mut *mut c_void) as usize,
            0,
        );
        assert!(d_err.is_null());
        assert_eq!(collections::nsdata_to_vec(d_from_url).as_deref(), Some(b"payload-bytes".as_slice()));
        let d_from_file = objc_msgSend(
            dcls,
            intern_sel("dataWithContentsOfFile:options:error:"),
            bin_path_ns as usize,
            0,
            (&mut d_err as *mut *mut c_void) as usize,
            0,
        );
        assert!(d_err.is_null());
        assert_eq!(collections::nsdata_to_vec(d_from_file).as_deref(), Some(b"payload-bytes".as_slice()));

        // 5. NSDictionary -writeToURL:error: & -valueForKeyPath:
        let inner_k = strings::nsstring_from_str("version");
        let inner_v = strings::nsstring_from_str("2.5");
        let inner_d = collections::nsdict_from_pairs(vec![(inner_k, inner_v)]);
        let outer_k = strings::nsstring_from_str("meta");
        let outer_d = collections::nsdict_from_pairs(vec![(outer_k, inner_d)]);
        let kp = strings::nsstring_from_str("meta.version");
        let kp_val = objc_msgSend(outer_d, intern_sel("valueForKeyPath:"), kp as usize, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(kp_val).as_deref(), Some("2.5"));

        let plist_u = url_date::nsurl_file_path(&tmp_dir.join("out.plist").to_string_lossy());
        let mut w_err: *mut c_void = std::ptr::null_mut();
        let wrote = objc_msgSend(
            outer_d,
            intern_sel("writeToURL:error:"),
            plist_u as usize,
            (&mut w_err as *mut *mut c_void) as usize,
            0,
            0,
        ) as usize & 1;
        assert_eq!(wrote, 1);
        assert!(w_err.is_null());
        let loaded = objc_msgSend(
            payload::get_class("NSDictionary") as *mut c_void,
            intern_sel("dictionaryWithContentsOfURL:"),
            plist_u as usize,
            0,
            0,
            0,
        );
        assert_eq!(
            strings::nsstring_to_string(objc_msgSend(loaded, intern_sel("valueForKeyPath:"), kp as usize, 0, 0, 0)).as_deref(),
            Some("2.5")
        );

        // 6. NSFileManager attributesOfItemAtPath:error:, displayNameAtPath:, enumeratorAtURL:...
        let fm = objc_msgSend(payload::get_class("NSFileManager") as *mut c_void, intern_sel("defaultManager"), 0, 0, 0, 0);
        let mut a_err: *mut c_void = std::ptr::null_mut();
        let attrs = objc_msgSend(
            fm,
            intern_sel("attributesOfItemAtPath:error:"),
            bin_path_ns as usize,
            (&mut a_err as *mut *mut c_void) as usize,
            0,
            0,
        );
        assert!(a_err.is_null());
        assert!(!attrs.is_null());
        let sz_k = strings::nsstring_from_str("NSFileSize");
        let ft_k = strings::nsstring_from_str("NSFileType");
        let sz_obj = objc_msgSend(attrs, intern_sel("objectForKey:"), sz_k as usize, 0, 0, 0);
        let ft_obj = objc_msgSend(attrs, intern_sel("objectForKey:"), ft_k as usize, 0, 0, 0);
        assert_eq!(objc_msgSend(sz_obj, intern_sel("integerValue"), 0, 0, 0, 0) as isize, 13);
        assert_eq!(strings::nsstring_to_string(ft_obj).as_deref(), Some("NSFileTypeRegular"));

        let dname = objc_msgSend(fm, intern_sel("displayNameAtPath:"), bin_path_ns as usize, 0, 0, 0);
        assert_eq!(strings::nsstring_to_string(dname).as_deref(), Some("sample.bin"));

        let tmp_u = url_date::nsurl_file_path(&tmp_dir.to_string_lossy());
        let dir_enum = objc_msgSend(
            fm,
            intern_sel("enumeratorAtURL:includingPropertiesForKeys:options:errorHandler:"),
            tmp_u as usize,
            0,
            0,
            0,
        );
        assert!(!dir_enum.is_null());
        let mut enumerated = Vec::new();
        loop {
            let next = objc_msgSend(dir_enum, intern_sel("nextObject"), 0, 0, 0, 0);
            if next.is_null() {
                break;
            }
            if let Some(p) = url_date::nsurl_to_path(next) {
                enumerated.push(p);
            }
        }
        assert!(enumerated.iter().any(|p| p.ends_with("sample.bin")));
        assert!(enumerated.iter().any(|p| p.ends_with("child.txt")));
        let _ = std::fs::remove_dir_all(&tmp_dir);

        // 7. NSBundle localizedStringForKey:value:table: & isEqualTo:
        let mb = objc_msgSend(payload::get_class("NSBundle") as *mut c_void, intern_sel("mainBundle"), 0, 0, 0, 0);
        let lkey = strings::nsstring_from_str("hello.key");
        let lval = strings::nsstring_from_str("Hello Fallback");
        let lres = objc_msgSend(
            mb,
            intern_sel("localizedStringForKey:value:table:"),
            lkey as usize,
            lval as usize,
            0,
            0,
        );
        assert_eq!(strings::nsstring_to_string(lres).as_deref(), Some("Hello Fallback"));
        assert_eq!(objc_msgSend(mb, intern_sel("isEqualTo:"), mb as usize, 0, 0, 0) as usize & 1, 1);

        // 8. NSProcessInfo globallyUniqueString
        let pi = objc_msgSend(payload::get_class("NSProcessInfo") as *mut c_void, intern_sel("processInfo"), 0, 0, 0, 0);
        let g1 = objc_msgSend(pi, intern_sel("globallyUniqueString"), 0, 0, 0, 0);
        let g2 = objc_msgSend(pi, intern_sel("globallyUniqueString"), 0, 0, 0, 0);
        let gs1 = strings::nsstring_to_string(g1).unwrap();
        let gs2 = strings::nsstring_to_string(g2).unwrap();
        assert_eq!(gs1.len(), 36);
        assert_ne!(gs1, gs2);

        // 9. NSTimeZone abbreviation & timeZoneWithAbbreviation:
        let tz_cls = payload::get_class("NSTimeZone") as *mut c_void;
        let pst_s = strings::nsstring_from_str("PST");
        let tz_pst = objc_msgSend(tz_cls, intern_sel("timeZoneWithAbbreviation:"), pst_s as usize, 0, 0, 0);
        assert!(!tz_pst.is_null());
        let summer = url_date::nsdate_from_unix_secs(1_749_990_645.0);
        assert_eq!(objc_msgSend(tz_pst, intern_sel("secondsFromGMTForDate:"), summer as usize, 0, 0, 0) as isize, -7 * 3600);

        for p in [
            uname, fname, hdir, hdir_u, tdir, rdir, mode, cs, utf8_data, lossy_data, fmt_plain,
            va_alloc, va_res, bin_url, bin_path_ns, d_from_url, d_from_file, inner_k, inner_v,
            inner_d, outer_k, outer_d, kp, plist_u, loaded, attrs, sz_k, ft_k, dname, tmp_u,
            dir_enum, lkey, lval, lres, g1, g2, pst_s,
        ] {
            if !p.is_null() {
                objc_release(p);
            }
        }
    }

    #[test]
    fn kvo_initial_and_change_notifications_and_constants_work() {
        use std::sync::Mutex;

        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        // 1. Verify all 5 Foundation KVO change-dictionary key constants
        let expected_kvo_consts = [
            ("_NSKeyValueChangeKindKey", "kind"),
            ("_NSKeyValueChangeNewKey", "new"),
            ("_NSKeyValueChangeOldKey", "old"),
            ("_NSKeyValueChangeIndexesKey", "indexes"),
            ("_NSKeyValueChangeNotificationIsPriorKey", "notificationIsPrior"),
        ];
        for (sym, val) in expected_kvo_consts {
            let slot_addr = *syms.get(sym).unwrap_or_else(|| panic!("missing {sym}"));
            let nsstr_ptr = unsafe { *(slot_addr as *const *const c_void) };
            assert_eq!(strings::nsstring_to_string(nsstr_ptr).as_deref(), Some(val), "mismatch for {sym}");
        }

        let kind_key = unsafe { *(syms["_NSKeyValueChangeKindKey"] as *const *const c_void) };
        let new_key = unsafe { *(syms["_NSKeyValueChangeNewKey"] as *const *const c_void) };
        let null_obj = objc_msgSend(payload::get_class("NSNull") as *mut c_void, intern_sel("null"), 0, 0, 0, 0);
        assert_eq!(null_obj, json::nsnull_singleton());

        // 2. Define a test observer recording (key_path, kind, is_null, new_double_or_str, ctx)
        #[derive(Debug, Clone)]
        struct KvoEvent {
            key_path: String,
            kind: i64,
            is_null: bool,
            num_val: Option<f64>,
            str_val: Option<String>,
            ctx: usize,
        }
        static KVO_LOG: OnceLock<Mutex<Vec<KvoEvent>>> = OnceLock::new();
        static KIND_KEY_PTR: AtomicUsize = AtomicUsize::new(0);
        static NEW_KEY_PTR: AtomicUsize = AtomicUsize::new(0);
        KIND_KEY_PTR.store(kind_key as usize, Ordering::SeqCst);
        NEW_KEY_PTR.store(new_key as usize, Ordering::SeqCst);

        extern "C-unwind" fn test_kvo_observe(
            _self: *mut c_void,
            _sel: *const c_char,
            key_path: *const c_void,
            _object: *mut c_void,
            change: *const c_void,
            context: usize,
        ) {
            let kp = strings::nsstring_to_string(key_path).unwrap_or_default();
            let kk = KIND_KEY_PTR.load(Ordering::SeqCst);
            let nk = NEW_KEY_PTR.load(Ordering::SeqCst);
            let kind_obj = objc_msgSend(change as *mut c_void, intern_sel("objectForKey:"), kk, 0, 0, 0);
            let kind = collections::nsnumber_to_val(kind_obj).map(|v| v.as_i64()).unwrap_or(0);
            let new_obj = objc_msgSend(change as *mut c_void, intern_sel("objectForKey:"), nk, 0, 0, 0);
            let is_null = new_obj == json::nsnull_singleton();
            let num_val = collections::nsnumber_to_val(new_obj).map(|v| v.as_f64());
            let str_val = strings::nsstring_to_string(new_obj);
            KVO_LOG
                .get_or_init(|| Mutex::new(Vec::new()))
                .lock()
                .unwrap()
                .push(KvoEvent { key_path: kp, kind, is_null, num_val, str_val, ctx: context });
        }

        let obs_cls_name = CString::new("ObuntuCursorSizeObserverTest").unwrap();
        let obs_cls = objc_allocateClassPair(std::ptr::null(), obs_cls_name.as_ptr(), 0);
        class_addMethod(
            obs_cls,
            intern_sel("observeValueForKeyPath:ofObject:change:context:"),
            test_kvo_observe as *const c_void,
            std::ptr::null(),
        );
        objc_registerClassPair(obs_cls);

        let obs = objc_alloc_init(obs_cls);
        let suite = strings::nsstring_from_str("com.apple.universalaccess");
        let defs_alloc = obuntu_abi_objc::runtime::class_createInstance(payload::get_class("NSUserDefaults"), 0);
        let defs = objc_msgSend(defs_alloc, intern_sel("initWithSuiteName:"), suite as usize, 0, 0, 0);
        let cursor_kp = strings::nsstring_from_str("mouseDriverCursorSize");

        // Ensure key starts unset
        objc_msgSend(defs, intern_sel("removeObjectForKey:"), cursor_kp as usize, 0, 0, 0);
        if let Some(m) = KVO_LOG.get() {
            m.lock().unwrap().clear();
        }

        // 3. addObserver with NSKeyValueObservingOptionNew | NSKeyValueObservingOptionInitial (0x5)
        //    MUST synchronously deliver NSNull when key is absent!
        objc_msgSend(
            defs,
            intern_sel("addObserver:forKeyPath:options:context:"),
            obs as usize,
            cursor_kp as usize,
            0x5,
            0xCAFE,
        );
        {
            let log = KVO_LOG.get().unwrap().lock().unwrap();
            assert_eq!(log.len(), 1);
            assert_eq!(log[0].key_path, "mouseDriverCursorSize");
            assert_eq!(log[0].kind, 1);
            assert!(log[0].is_null, "missing initial KVO value must be [NSNull null]");
            assert_eq!(log[0].ctx, 0xCAFE);
        }

        // 4. Updating NSUserDefaults via setObject:forKey: delivers the new NSNumber value!
        let scale_num = collections::nsnumber_double(2.25);
        objc_msgSend(defs, intern_sel("setObject:forKey:"), scale_num as usize, cursor_kp as usize, 0, 0);
        {
            let log = KVO_LOG.get().unwrap().lock().unwrap();
            assert_eq!(log.len(), 2);
            assert_eq!(log[1].kind, 1);
            assert!(!log[1].is_null);
            assert_eq!(log[1].num_val, Some(2.25));
        }

        // 5. Adding a second observer with New|Initial when value ALREADY exists delivers 2.25!
        let obs2 = objc_alloc_init(obs_cls);
        objc_msgSend(
            defs,
            intern_sel("addObserver:forKeyPath:options:context:"),
            obs2 as usize,
            cursor_kp as usize,
            0x5,
            0xBEEF,
        );
        {
            let log = KVO_LOG.get().unwrap().lock().unwrap();
            assert_eq!(log.len(), 3);
            assert_eq!(log[2].kind, 1);
            assert!(!log[2].is_null);
            assert_eq!(log[2].num_val, Some(2.25));
            assert_eq!(log[2].ctx, 0xBEEF);
        }

        // 6. Plain NSObject didChangeValueForKey: delivers current KVC value to observers!
        let plain = objc_alloc_init(obuntu_abi_objc::runtime::ns_object_class());
        let prop_k = strings::nsstring_from_str("statusText");
        let prop_v = strings::nsstring_from_str("ready");
        objc_msgSend(plain, intern_sel("setValue:forKey:"), prop_v as usize, prop_k as usize, 0, 0);
        objc_msgSend(
            plain,
            intern_sel("addObserver:forKeyPath:options:context:"),
            obs as usize,
            prop_k as usize,
            0x1, // New only (no Initial)
            0x77,
        );
        assert_eq!(KVO_LOG.get().unwrap().lock().unwrap().len(), 3);
        objc_msgSend(plain, intern_sel("didChangeValueForKey:"), prop_k as usize, 0, 0, 0);
        {
            let log = KVO_LOG.get().unwrap().lock().unwrap();
            assert_eq!(log.len(), 4);
            assert_eq!(log[3].key_path, "statusText");
            assert_eq!(log[3].kind, 1);
            assert_eq!(log[3].str_val.as_deref(), Some("ready"));
            assert_eq!(log[3].ctx, 0x77);
        }

        // Clean up observers so global KVO table stays clean
        objc_msgSend(defs, intern_sel("removeObserver:forKeyPath:context:"), obs as usize, cursor_kp as usize, 0xCAFE, 0);
        objc_msgSend(defs, intern_sel("removeObserver:forKeyPath:context:"), obs2 as usize, cursor_kp as usize, 0xBEEF, 0);
        objc_msgSend(plain, intern_sel("removeObserver:forKeyPath:context:"), obs as usize, prop_k as usize, 0x77, 0);

        for p in [obs, obs2, suite, defs_alloc, cursor_kp, scale_num, plain, prop_k, prop_v] {
            objc_release(p);
        }
    }

    #[test]
    fn ns_get_size_and_alignment_parses_objc_type_encodings() {
        let mut sz = 0usize;
        let mut al = 0usize;
        let enc_rect = c"{CGRect={CGPoint=dd}{CGSize=dd}}";
        let end = ns_get_size_and_alignment(enc_rect.as_ptr(), &mut sz, &mut al);
        assert_eq!((sz, al), (32, 8));
        assert_eq!(unsafe { *end }, 0);

        let enc_obj = c"@\"NSString\"";
        let end = ns_get_size_and_alignment(enc_obj.as_ptr(), &mut sz, &mut al);
        assert_eq!((sz, al), (8, 8));
        assert_eq!(unsafe { *end }, 0);

        let enc_arr = c"[4i]";
        let end = ns_get_size_and_alignment(enc_arr.as_ptr(), &mut sz, &mut al);
        assert_eq!((sz, al), (16, 4));
        assert_eq!(unsafe { *end }, 0);
    }
}
