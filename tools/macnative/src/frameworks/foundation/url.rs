//! NSURL, NSURLComponents, URL loading and NSURLSession over libcurl.

use super::super::corefoundation::cf::bridge;
use super::super::objc;
use super::support::*;
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::sync::{LazyLock, Mutex, OnceLock};

pub fn register() {
    reg_url();
    reg_req();
    reg_session();
}

#[derive(Clone, Default)]
struct Parts {
    scheme: String,
    user: String,
    password: String,
    host: String,
    port: i64,
    path: String,
    query: String,
    fragment: String,
}
static PARTS: LazyLock<Mutex<HashMap<u64, Parts>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn reg_url() {
    let _ = Class::new("NSURL", "NSObject")
        .toll()
        .meta("URLWithString:", url_str as *const (), "@@:@")
        .meta("URLWithString:relativeToURL:", url_rel as *const (), "@@:@@")
        .meta("fileURLWithPath:", url_file as *const (), "@@:@")
        .meta("fileURLWithPath:isDirectory:", url_file_dir as *const (), "@@:@B")
        .meta("fileURLWithPath:relativeToURL:", url_file_rel as *const (), "@@:@@")
        .meta("fileURLWithPath:isDirectory:relativeToURL:", url_file_dir_rel as *const (), "@@:@B@")
        .meta("fileURLWithFileSystemRepresentation:isDirectory:relativeToURL:", url_fsrep_dir_rel as *const (), "@@:^cB@")
        .inst("initWithString:", url_init_str as *const (), "@@:@")
        .inst("initWithString:relativeToURL:", url_init_str_rel as *const (), "@@:@@")
        .inst("initFileURLWithPath:", url_init_file as *const (), "@@:@")
        .inst("initFileURLWithPath:isDirectory:", url_init_file_dir as *const (), "@@:@B")
        .inst("initFileURLWithPath:relativeToURL:", url_init_file_rel as *const (), "@@:@@")
        .inst("initFileURLWithPath:isDirectory:relativeToURL:", url_init_file_dir_rel as *const (), "@@:@B@")
        .inst("initFileURLWithFileSystemRepresentation:isDirectory:relativeToURL:", url_init_fsrep_dir_rel as *const (), "@@:^cB@")
        .inst("absoluteString", url_abs as *const (), "@@:")
        .inst("absoluteURL", url_self as *const (), "@@:")
        .inst("baseURL", url_base as *const (), "@@:")
        .inst("relativeString", url_abs as *const (), "@@:")
        .inst("relativePath", url_path as *const (), "@@:")
        .inst("path", url_path as *const (), "@@:")
        .inst("scheme", url_scheme as *const (), "@@:")
        .inst("user", url_user as *const (), "@@:")
        .inst("password", url_password as *const (), "@@:")
        .inst("host", url_host as *const (), "@@:")
        .inst("port", url_port as *const (), "@@:")
        .inst("query", url_query as *const (), "@@:")
        .inst("fragment", url_frag as *const (), "@@:")
        .inst("lastPathComponent", url_last as *const (), "@@:")
        .inst("pathExtension", url_ext as *const (), "@@:")
        .inst("URLByAppendingPathComponent:", url_append as *const (), "@@:@")
        .inst("URLByAppendingPathComponent:isDirectory:", url_append_dir as *const (), "@@:@B")
        .inst("URLByDeletingLastPathComponent", url_del as *const (), "@@:")
        .inst("URLByAppendingPathExtension:", url_add_ext as *const (), "@@:@")
        .inst("URLByDeletingPathExtension", url_del_ext as *const (), "@@:")
        .inst("isFileURL", url_is_file as *const (), "B@:")
        .inst("hasDirectoryPath", url_has_dir as *const (), "B@:")
        .inst("fileSystemRepresentation", url_fs_rep as *const (), "^c@:")
        .inst("getFileSystemRepresentation:maxLength:", url_fs as *const (), "B@:^cQ")
        .inst("getResourceValue:forKey:error:", url_get_res_val as *const (), "B@:^@@^@")
        .inst("setResourceValue:forKey:error:", url_set_res_val as *const (), "B@:@@^@")
        .inst("setResourceValues:error:", url_set_res_vals as *const (), "B@:@^@")
        .inst("resourceValuesForKeys:error:", url_res_vals as *const (), "@@:@^@")
        .inst("checkResourceIsReachableAndReturnError:", url_reachable as *const (), "B@:^@")
        .inst("URLByStandardizingPath", url_std_path as *const (), "@@:")
        .inst("URLByResolvingSymlinksInPath", url_resolve_symlinks as *const (), "@@:")
        .inst("startAccessingSecurityScopedResource", url_yes as *const (), "B@:")
        .inst("stopAccessingSecurityScopedResource", url_void as *const (), "v@:")
        .inst("copy", url_copy as *const (), "@@:")
        .inst("copyWithZone:", url_copy_zone as *const (), "@@:^v");
    let _ = Class::new("NSURLComponents", "NSObject")
        .meta("componentsWithString:", comp_str as *const (), "@@:@")
        .meta("componentsWithURL:resolvingAgainstBaseURL:", comp_with_url as *const (), "@@:@B")
        .inst("initWithString:", comp_init as *const (), "@@:@")
        .inst("initWithURL:resolvingAgainstBaseURL:", comp_init_url as *const (), "@@:@B")
        .inst("string", comp_string as *const (), "@@:")
        .inst("URL", comp_url as *const (), "@@:")
        .inst("scheme", comp_scheme as *const (), "@@:")
        .inst("user", comp_user as *const (), "@@:")
        .inst("password", comp_password as *const (), "@@:")
        .inst("host", comp_host as *const (), "@@:")
        .inst("path", comp_path as *const (), "@@:")
        .inst("query", comp_query as *const (), "@@:")
        .inst("fragment", comp_frag as *const (), "@@:")
        .inst("port", comp_port as *const (), "@@:")
        .inst("setScheme:", comp_set_scheme as *const (), "v@:@")
        .inst("setHost:", comp_set_host as *const (), "v@:@")
        .inst("setPort:", comp_set_port as *const (), "v@:@")
        .inst("setUser:", comp_set_user as *const (), "v@:@")
        .inst("setPassword:", comp_set_password as *const (), "v@:@")
        .inst("percentEncodedUser", comp_user as *const (), "@@:")
        .inst("setPercentEncodedUser:", comp_set_user as *const (), "v@:@")
        .inst("percentEncodedPassword", comp_password as *const (), "@@:")
        .inst("setPercentEncodedPassword:", comp_set_password as *const (), "v@:@")
        .inst("setPath:", comp_set_path as *const (), "v@:@")
        .inst("setQuery:", comp_set_query as *const (), "v@:@")
        .inst("setFragment:", comp_set_frag as *const (), "v@:@")
        .inst("percentEncodedPath", comp_path as *const (), "@@:")
        .inst("setPercentEncodedPath:", comp_set_path as *const (), "v@:@")
        .inst("percentEncodedHost", comp_host as *const (), "@@:")
        .inst("setPercentEncodedHost:", comp_set_host as *const (), "v@:@")
        .inst("percentEncodedFragment", comp_frag as *const (), "@@:")
        .inst("setPercentEncodedFragment:", comp_set_frag as *const (), "v@:@")
        .inst("percentEncodedQuery", comp_query as *const (), "@@:")
        .inst("setPercentEncodedQuery:", comp_set_query as *const (), "v@:@")
        .inst("URLRelativeToURL:", comp_url_rel as *const (), "@@:@")
        .inst("queryItems", comp_query_items as *const (), "@@:")
        .inst("setQueryItems:", comp_set_query_items as *const (), "v@:@")
        .inst("percentEncodedQueryItems", comp_query_items as *const (), "@@:")
        .inst("setPercentEncodedQueryItems:", comp_set_query_items as *const (), "v@:@")
        .inst("copy", comp_copy as *const (), "@@:")
        .inst("copyWithZone:", comp_copy_zone as *const (), "@@:^v");
}

fn reg_req() {
    let _ = Class::new("NSURLRequest", "NSObject")
        .meta("requestWithURL:", req_url as *const (), "@@:@")
        .meta("requestWithURL:cachePolicy:timeoutInterval:", req_url_cp_to as *const (), "@@:@Qd")
        .inst("init", req_init as *const (), "@@:")
        .inst("initWithURL:", req_init_url as *const (), "@@:@")
        .inst("initWithURL:cachePolicy:timeoutInterval:", req_init_url_cp_to as *const (), "@@:@Qd")
        .inst("URL", req_get_url as *const (), "@@:")
        .inst("HTTPMethod", req_method as *const (), "@@:")
        .inst("allHTTPHeaderFields", req_headers as *const (), "@@:")
        .inst("valueForHTTPHeaderField:", req_val_hdr as *const (), "@@:@")
        .inst("HTTPBody", req_body as *const (), "@@:")
        .inst("cachePolicy", req_cache_policy as *const (), "Q@:")
        .inst("timeoutInterval", req_timeout as *const (), "d@:")
        .inst("networkServiceType", req_net_svc_type as *const (), "Q@:")
        .inst("mainDocumentURL", req_main_doc_url as *const (), "@@:")
        .inst("allowsCellularAccess", req_allows_cell as *const (), "B@:")
        .inst("allowsExpensiveNetworkAccess", req_allows_exp as *const (), "B@:")
        .inst("allowsConstrainedNetworkAccess", req_allows_con as *const (), "B@:")
        .inst("HTTPShouldHandleCookies", req_cookies as *const (), "B@:")
        .inst("HTTPShouldUsePipelining", req_pipelining as *const (), "B@:")
        .inst("assumesHTTP3Capable", req_http3 as *const (), "B@:")
        .inst("attribution", req_attribution as *const (), "Q@:")
        .inst("HTTPBodyStream", req_body_stream as *const (), "@@:")
        .inst("copy", req_copy as *const (), "@@:")
        .inst("copyWithZone:", req_copy_zone as *const (), "@@:^v")
        .inst("mutableCopyWithZone:", req_mut_copy_zone as *const (), "@@:^v");
    let _ = Class::new("NSMutableURLRequest", "NSURLRequest")
        .meta("requestWithURL:", req_url as *const (), "@@:@")
        .meta("requestWithURL:cachePolicy:timeoutInterval:", req_url_cp_to as *const (), "@@:@Qd")
        .inst("setURL:", req_set_url as *const (), "v@:@")
        .inst("setHTTPMethod:", req_set_method as *const (), "v@:@")
        .inst("setAllHTTPHeaderFields:", req_set_headers as *const (), "v@:@")
        .inst("setValue:forHTTPHeaderField:", req_set_hdr as *const (), "v@:@@")
        .inst("addValue:forHTTPHeaderField:", req_add_hdr as *const (), "v@:@@")
        .inst("setHTTPBody:", req_set_body as *const (), "v@:@")
        .inst("setHTTPBodyStream:", req_set_body_stream as *const (), "v@:@")
        .inst("setCachePolicy:", req_set_cache_policy as *const (), "v@:Q")
        .inst("setTimeoutInterval:", req_set_timeout as *const (), "v@:d")
        .inst("setNetworkServiceType:", req_set_net_svc_type as *const (), "v@:Q")
        .inst("setMainDocumentURL:", req_set_main_doc_url as *const (), "v@:@")
        .inst("setAllowsCellularAccess:", req_set_allows_cell as *const (), "v@:B")
        .inst("setAllowsExpensiveNetworkAccess:", req_set_allows_exp as *const (), "v@:B")
        .inst("setAllowsConstrainedNetworkAccess:", req_set_allows_con as *const (), "v@:B")
        .inst("setHTTPShouldHandleCookies:", req_set_cookies as *const (), "v@:B")
        .inst("setHTTPShouldUsePipelining:", req_set_pipelining as *const (), "v@:B")
        .inst("setAssumesHTTP3Capable:", req_set_http3 as *const (), "v@:B")
        .inst("setAttribution:", req_set_attribution as *const (), "v@:Q");
    let _ = Class::new("NSURLResponse", "NSObject")
        .inst("URL", resp_url as *const (), "@@:")
        .inst("MIMEType", resp_mime as *const (), "@@:")
        .inst("expectedContentLength", resp_len as *const (), "q@:")
        .inst("textEncodingName", resp_enc as *const (), "@@:");
    let _ = Class::new("NSHTTPURLResponse", "NSURLResponse")
        .meta("initWithURL:statusCode:HTTPVersion:headerFields:", resp_init as *const (), "@@:@q@@")
        .inst("initWithURL:statusCode:HTTPVersion:headerFields:", resp_init as *const (), "@@:@q@@")
        .inst("statusCode", resp_status as *const (), "q@:")
        .inst("allHeaderFields", resp_headers as *const (), "@@:")
        .inst("valueForHTTPHeaderField:", resp_val_hdr as *const (), "@@:@");
}

struct Req {
    url: u64,
    method: String,
    headers: u64,
    body: u64,
    body_stream: u64,
    timeout: f64,
    cache_policy: u64,
    network_service_type: u64,
    main_doc_url: u64,
    allows_cellular: bool,
    allows_expensive: bool,
    allows_constrained: bool,
    http_cookies: bool,
    http_pipelining: bool,
    assumes_http3: bool,
    attribution: u64,
}
struct Resp { url: u64, mime: String, len: i64, status: i64, headers: u64, enc: String }
static REQS: LazyLock<Mutex<HashMap<u64, Req>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static RESPS: LazyLock<Mutex<HashMap<u64, Resp>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn reg_session() {
    let _ = Class::new("NSURLSession", "NSObject")
        .meta("sharedSession", sess_shared as *const (), "@@:")
        .meta("sessionWithConfiguration:", sess_with_cfg as *const (), "@@:@")
        .meta("sessionWithConfiguration:delegate:delegateQueue:", sess_with_cfg_del as *const (), "@@:@@@")
        .inst("configuration", sess_cfg as *const (), "@@:")
        .inst("delegate", sess_del as *const (), "@@:")
        .inst("delegateQueue", sess_dq as *const (), "@@:")
        .inst("configuration", sess_cfg as *const (), "@@:")
        .inst("sessionDescription", sess_desc as *const (), "@@:")
        .inst("setSessionDescription:", sess_set_desc as *const (), "v@:@")
        .inst("invalidateAndCancel", sess_invalidate_cancel as *const (), "v@:")
        .inst("finishTasksAndInvalidate", sess_nop as *const (), "v@:")
        .inst("getAllTasksWithCompletionHandler:", sess_get_all_tasks as *const (), "v@:@?")
        .inst("getTasksWithCompletionHandler:", sess_get_tasks as *const (), "v@:@?")
        .inst("resetWithCompletionHandler:", sess_reset_flush as *const (), "v@:@?")
        .inst("flushWithCompletionHandler:", sess_reset_flush as *const (), "v@:@?")
        .inst("dataTaskWithRequest:completionHandler:", sess_req as *const (), "@@:@@")
        .inst("dataTaskWithRequest:", sess_req_only as *const (), "@@:@")
        .inst("dataTaskWithURL:completionHandler:", sess_url as *const (), "@@:@@")
        .inst("dataTaskWithURL:", sess_url_only as *const (), "@@:@")
        .inst("uploadTaskWithRequest:fromData:completionHandler:", sess_upload as *const (), "@@:@@@")
        .inst("uploadTaskWithRequest:fromData:", sess_upload_data_only as *const (), "@@:@@")
        .inst("uploadTaskWithRequest:fromFile:completionHandler:", sess_upload_file as *const (), "@@:@@@")
        .inst("uploadTaskWithRequest:fromFile:", sess_upload_file_only as *const (), "@@:@@")
        .inst("uploadTaskWithStreamedRequest:", sess_upload_streamed as *const (), "@@:@")
        .inst("downloadTaskWithURL:completionHandler:", sess_dl_url as *const (), "@@:@@")
        .inst("downloadTaskWithURL:", sess_dl_url_only as *const (), "@@:@")
        .inst("downloadTaskWithRequest:completionHandler:", sess_dl_req as *const (), "@@:@@")
        .inst("downloadTaskWithRequest:", sess_dl_req_only as *const (), "@@:@")
        .inst("webSocketTaskWithURL:", sess_ws_url as *const (), "@@:@")
        .inst("webSocketTaskWithURL:protocols:", sess_ws_url_protos as *const (), "@@:@@")
        .inst("webSocketTaskWithRequest:", sess_ws_req as *const (), "@@:@");
    let _ = Class::new("NSURLSessionTask", "NSObject")
        .inst("resume", task_resume as *const (), "v@:")
        .inst("suspend", task_nop as *const (), "v@:")
        .inst("cancel", task_cancel as *const (), "v@:")
        .inst("state", task_state as *const (), "q@:")
        .inst("error", task_error as *const (), "@@:")
        .inst("taskIdentifier", task_id as *const (), "Q@:")
        .inst("taskDescription", task_desc as *const (), "@@:")
        .inst("setTaskDescription:", task_set_desc as *const (), "v@:@")
        .inst("priority", task_prio as *const (), "f@:")
        .inst("setPriority:", task_set_prio as *const (), "v@:f")
        .inst("originalRequest", task_req as *const (), "@@:")
        .inst("currentRequest", task_req as *const (), "@@:")
        .inst("response", task_resp as *const (), "@@:");
    let _ = Class::new("NSURLSessionDataTask", "NSURLSessionTask");
    let _ = Class::new("NSURLSessionUploadTask", "NSURLSessionDataTask");
    let _ = Class::new("NSURLSessionDownloadTask", "NSURLSessionTask");
    let _ = Class::new("NSURLSessionWebSocketMessage", "NSObject")
        .inst("initWithData:", ws_msg_init_data as *const (), "@@:@")
        .inst("initWithString:", ws_msg_init_str as *const (), "@@:@")
        .inst("type", ws_msg_type as *const (), "q@:")
        .inst("data", ws_msg_data as *const (), "@@:")
        .inst("string", ws_msg_str as *const (), "@@:");
    let _ = Class::new("NSURLSessionWebSocketTask", "NSURLSessionTask")
        .inst("resume", ws_task_resume as *const (), "v@:")
        .inst("cancel", ws_task_cancel as *const (), "v@:")
        .inst("cancelWithCloseCode:reason:", ws_task_cancel_code as *const (), "v@:q@")
        .inst("sendMessage:completionHandler:", ws_task_send as *const (), "v@:@@")
        .inst("receiveMessageWithCompletionHandler:", ws_task_recv as *const (), "v@:@")
        .inst("sendPingWithPongReceiveHandler:", ws_task_ping as *const (), "v@:@")
        .inst("maximumMessageSize", ws_task_get_max as *const (), "q@:")
        .inst("setMaximumMessageSize:", ws_task_set_max as *const (), "v@:q")
        .inst("closeCode", ws_task_close_code as *const (), "q@:")
        .inst("closeReason", ws_task_close_reason as *const (), "@@:");
    let _ = Class::new("NSURLSessionConfiguration", "NSObject")
        .meta("defaultSessionConfiguration", cfg_default as *const (), "@@:")
        .meta("ephemeralSessionConfiguration", cfg_default as *const (), "@@:")
        .meta("backgroundSessionConfigurationWithIdentifier:", cfg_bg as *const (), "@@:@")
        .inst("copy", cfg_copy as *const (), "@@:")
        .inst("copyWithZone:", cfg_copy_z as *const (), "@@:^v")
        .inst("HTTPAdditionalHeaders", cfg_get_hdrs as *const (), "@@:")
        .inst("setHTTPAdditionalHeaders:", cfg_set_hdrs as *const (), "v@:@")
        .inst("timeoutIntervalForRequest", cfg_get_treq as *const (), "d@:")
        .inst("setTimeoutIntervalForRequest:", cfg_set_treq as *const (), "v@:d")
        .inst("timeoutIntervalForResource", cfg_get_tres as *const (), "d@:")
        .inst("setTimeoutIntervalForResource:", cfg_set_tres as *const (), "v@:d")
        .inst("requestCachePolicy", cfg_get_u64 as *const (), "Q@:")
        .inst("setRequestCachePolicy:", cfg_set_u64 as *const (), "v@:Q")
        .inst("URLCache", cfg_get_url_cache as *const (), "@@:")
        .inst("setURLCache:", cfg_set_url_cache as *const (), "v@:@")
        .inst("HTTPCookieStorage", cfg_get_cookie_storage as *const (), "@@:")
        .inst("setHTTPCookieStorage:", cfg_set_cookie_storage as *const (), "v@:@")
        .inst("HTTPCookieAcceptPolicy", cfg_get_u64 as *const (), "Q@:")
        .inst("setHTTPCookieAcceptPolicy:", cfg_set_u64 as *const (), "v@:Q")
        .inst("allowsCellularAccess", cfg_yes as *const (), "B@:")
        .inst("setAllowsCellularAccess:", cfg_set_bool as *const (), "v@:B")
        .inst("waitsForConnectivity", cfg_no as *const (), "B@:")
        .inst("setWaitsForConnectivity:", cfg_set_bool as *const (), "v@:B")
        .inst("protocolClasses", cfg_get_protos as *const (), "@@:")
        .inst("setProtocolClasses:", cfg_set_protos as *const (), "v@:@")
        .inst("HTTPMaximumConnectionsPerHost", cfg_max_conns as *const (), "q@:")
        .inst("setHTTPMaximumConnectionsPerHost:", cfg_set_u64 as *const (), "v@:q")
        .inst("allowsExpensiveNetworkAccess", cfg_yes as *const (), "B@:")
        .inst("setAllowsExpensiveNetworkAccess:", cfg_set_bool as *const (), "v@:B")
        .inst("allowsConstrainedNetworkAccess", cfg_yes as *const (), "B@:")
        .inst("setAllowsConstrainedNetworkAccess:", cfg_set_bool as *const (), "v@:B")
        .inst("HTTPShouldSetCookies", cfg_yes as *const (), "B@:")
        .inst("setHTTPShouldSetCookies:", cfg_set_bool as *const (), "v@:B")
        .inst("HTTPShouldUsePipelining", cfg_no as *const (), "B@:")
        .inst("setHTTPShouldUsePipelining:", cfg_set_bool as *const (), "v@:B")
        .inst("TLSMinimumSupportedProtocolVersion", cfg_tls_min as *const (), "S@:")
        .inst("setTLSMinimumSupportedProtocolVersion:", cfg_set_u64 as *const (), "v@:S")
        .inst("TLSMaximumSupportedProtocolVersion", cfg_tls_max as *const (), "S@:")
        .inst("setTLSMaximumSupportedProtocolVersion:", cfg_set_u64 as *const (), "v@:S")
        .inst("connectionProxyDictionary", cfg_get_proxy as *const (), "@@:")
        .inst("setConnectionProxyDictionary:", cfg_set_proxy as *const (), "v@:@")
        .inst("sharedContainerIdentifier", cfg_get_shared_id as *const (), "@@:")
        .inst("setSharedContainerIdentifier:", cfg_set_shared_id as *const (), "v@:@")
        .inst("isDiscretionary", cfg_no as *const (), "B@:")
        .inst("setDiscretionary:", cfg_set_bool as *const (), "v@:B")
        .inst("networkServiceType", cfg_get_u64 as *const (), "Q@:")
        .inst("setNetworkServiceType:", cfg_set_u64 as *const (), "v@:Q")
        .inst("shouldUseExtendedBackgroundIdleMode", cfg_no as *const (), "B@:")
        .inst("setShouldUseExtendedBackgroundIdleMode:", cfg_set_bool as *const (), "v@:B")
        .inst("sessionSendsLaunchEvents", cfg_no as *const (), "B@:")
        .inst("setSessionSendsLaunchEvents:", cfg_set_bool as *const (), "v@:B")
        .inst("multipathServiceType", cfg_get_u64 as *const (), "Q@:")
        .inst("setMultipathServiceType:", cfg_set_u64 as *const (), "v@:Q");
    let _ = Class::new("NSURLProtocol", "NSObject")
        .meta("registerClass:", proto_reg as *const (), "B@:#")
        .meta("unregisterClass:", proto_unreg as *const (), "v@:#")
        .meta("canInitWithRequest:", proto_no1 as *const (), "B@:@")
        .meta("canInitWithTask:", proto_no1 as *const (), "B@:@")
        .meta("canonicalRequestForRequest:", proto_echo as *const (), "@@:@")
        .meta("requestIsCacheEquivalent:toRequest:", proto_no2 as *const (), "B@:@@")
        .meta("propertyForKey:inRequest:", proto_get_prop as *const (), "@@:@@")
        .meta("setProperty:forKey:inRequest:", proto_set_prop as *const (), "v@:@@@")
        .meta("removePropertyForKey:inRequest:", proto_rm_prop as *const (), "v@:@@")
        .inst("initWithRequest:cachedResponse:client:", proto_init as *const (), "@@:@@@")
        .inst("request", proto_req as *const (), "@@:")
        .inst("cachedResponse", proto_cached as *const (), "@@:")
        .inst("client", proto_client as *const (), "@@:")
        .inst("startLoading", proto_nop0 as *const (), "v@:")
        .inst("stopLoading", proto_nop0 as *const (), "v@:");
    let _ = Class::new("NSHTTPCookie", "NSObject")
        .meta("cookieWithProperties:", cookie_with_props as *const (), "@@:@")
        .meta("cookiesWithResponseHeaderFields:forURL:", cookies_from_headers as *const (), "@@:@@")
        .meta("requestHeaderFieldsWithCookies:", headers_from_cookies as *const (), "@@:@")
        .inst("initWithProperties:", cookie_init_props as *const (), "@@:@")
        .inst("properties", cookie_props as *const (), "@@:")
        .inst("name", cookie_name as *const (), "@@:")
        .inst("value", cookie_value as *const (), "@@:")
        .inst("domain", cookie_domain as *const (), "@@:")
        .inst("path", cookie_path as *const (), "@@:")
        .inst("expiresDate", cookie_expires as *const (), "@@:")
        .inst("isSecure", cookie_is_secure as *const (), "B@:")
        .inst("isHTTPOnly", cookie_is_httponly as *const (), "B@:")
        .inst("isSessionOnly", cookie_is_session as *const (), "B@:")
        .inst("version", cookie_version as *const (), "Q@:");
    let _ = Class::new("NSHTTPCookieStorage", "NSObject")
        .meta("sharedHTTPCookieStorage", cstore_shared as *const (), "@@:")
        .meta("sharedCookieStorageForGroupContainerIdentifier:", cstore_for_group as *const (), "@@:@")
        .inst("cookies", cstore_cookies as *const (), "@@:")
        .inst("cookiesForURL:", cstore_cookies_for_url as *const (), "@@:@")
        .inst("setCookie:", cstore_set_cookie as *const (), "v@:@")
        .inst("setCookies:forURL:mainDocumentURL:", cstore_set_cookies as *const (), "v@:@@@")
        .inst("deleteCookie:", cstore_delete_cookie as *const (), "v@:@")
        .inst("removeCookiesSinceDate:", cstore_remove_since as *const (), "v@:@")
        .inst("cookieAcceptPolicy", cstore_accept_policy as *const (), "Q@:")
        .inst("setCookieAcceptPolicy:", cstore_set_accept_policy as *const (), "v@:Q")
        .inst("storeCookies:forTask:", cstore_store_for_task as *const (), "v@:@@")
        .inst("getCookiesForTask:completionHandler:", cstore_get_for_task as *const (), "v@:@@?");
}

#[derive(Clone)]
struct Task {
    session: u64,
    url: String,
    method: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    block: u64,
    state: i64,
    error: u64,
    req: u64,
    resp: u64,
    desc: u64,
    prio: f32,
    is_download: bool,
    is_upload: bool,
}
static SESS_DESC: LazyLock<Mutex<HashMap<u64, u64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static CFG_PROTOS: LazyLock<Mutex<HashMap<u64, u64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
unsafe extern "C" fn cfg_get_protos(this: u64, _: u64) -> u64 {
    if let Some(&a) = CFG_PROTOS.lock().unwrap_or_else(|e| e.into_inner()).get(&this) {
        if a != 0 { return a; }
    }
    autorelease(bridge::arr_new(&[], false) as u64)
}
unsafe extern "C" fn cfg_set_protos(this: u64, _: u64, arr: u64) {
    CFG_PROTOS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, arr);
}
unsafe extern "C" fn cfg_max_conns(_: u64, _: u64) -> i64 { 6 }
unsafe extern "C" fn cfg_tls_min(_: u64, _: u64) -> u16 { 0x0303 } // TLS 1.2
unsafe extern "C" fn cfg_tls_max(_: u64, _: u64) -> u16 { 0x0304 } // TLS 1.3

static PROTO_CLASSES: LazyLock<Mutex<Vec<u64>>> = LazyLock::new(|| Mutex::new(Vec::new()));
static PROTO_PROPS: LazyLock<Mutex<HashMap<(u64, String), u64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static PROTO_INST: LazyLock<Mutex<HashMap<u64, (u64, u64, u64)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

unsafe extern "C" fn proto_reg(_c: u64, _: u64, cls: u64) -> u8 {
    if cls == 0 { return 0; }
    let mut g = PROTO_CLASSES.lock().unwrap_or_else(|e| e.into_inner());
    if !g.contains(&cls) { g.push(cls); }
    1
}
unsafe extern "C" fn proto_unreg(_c: u64, _: u64, cls: u64) {
    PROTO_CLASSES.lock().unwrap_or_else(|e| e.into_inner()).retain(|&x| x != cls);
}
unsafe extern "C" fn proto_no1(_c: u64, _: u64, _: u64) -> u8 { 0 }
unsafe extern "C" fn proto_no2(_c: u64, _: u64, _: u64, _: u64) -> u8 { 0 }
unsafe extern "C" fn proto_echo(_c: u64, _: u64, x: u64) -> u64 { x }
unsafe extern "C" fn proto_nop0(_t: u64, _: u64) {}
unsafe extern "C" fn proto_get_prop(_c: u64, _: u64, key: u64, req: u64) -> u64 {
    PROTO_PROPS.lock().unwrap_or_else(|e| e.into_inner()).get(&(req, text(key))).copied().unwrap_or(0)
}
unsafe extern "C" fn proto_set_prop(_c: u64, _: u64, val: u64, key: u64, req: u64) {
    PROTO_PROPS.lock().unwrap_or_else(|e| e.into_inner()).insert((req, text(key)), val);
}
unsafe extern "C" fn proto_rm_prop(_c: u64, _: u64, key: u64, req: u64) {
    PROTO_PROPS.lock().unwrap_or_else(|e| e.into_inner()).remove(&(req, text(key)));
}
unsafe extern "C" fn proto_init(this: u64, _: u64, req: u64, cached: u64, client: u64) -> u64 {
    PROTO_INST.lock().unwrap_or_else(|e| e.into_inner()).insert(this, (req, cached, client));
    this
}
unsafe extern "C" fn proto_req(this: u64, _: u64) -> u64 {
    PROTO_INST.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.0).unwrap_or(0)
}
unsafe extern "C" fn proto_cached(this: u64, _: u64) -> u64 {
    PROTO_INST.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.1).unwrap_or(0)
}
unsafe extern "C" fn proto_client(this: u64, _: u64) -> u64 {
    PROTO_INST.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.2).unwrap_or(0)
}
static TASKS: LazyLock<Mutex<HashMap<u64, Task>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn owned_copy(p: bridge::Obj) -> u64 {
    if p.is_null() { 0 } else { autorelease(p as u64) }
}

unsafe extern "C" fn url_str(_c: u64, _: u64, s: u64) -> u64 {
    let u = bridge::url_from_string(s as _, std::ptr::null());
    if u.is_null() { 0 } else { autorelease(u as u64) }
}
unsafe extern "C" fn url_rel(_c: u64, _: u64, s: u64, base: u64) -> u64 {
    let u = bridge::url_from_string(s as _, base as _);
    if u.is_null() { 0 } else { autorelease(u as u64) }
}
fn resolve_file_path_rel(raw: &str, base: u64) -> String {
    let p = rewrite_mac_path(raw);
    if !p.starts_with('/') && base != 0 {
        if let Some(mut bp) = bridge::url_fs_path(base as _) {
            if !bp.ends_with('/') {
                if let Some(idx) = bp.rfind('/') {
                    bp.truncate(idx + 1);
                } else {
                    bp.push('/');
                }
            }
            bp.push_str(&p);
            return bp;
        }
    }
    p
}
unsafe extern "C" fn url_file(_c: u64, _: u64, path: u64) -> u64 {
    url_file_dir(0, 0, path, 0)
}
unsafe extern "C" fn url_file_dir(_c: u64, _: u64, path: u64, dir: u64) -> u64 {
    url_file_dir_rel(0, 0, path, dir, 0)
}
unsafe extern "C" fn url_file_rel(_c: u64, _: u64, path: u64, base: u64) -> u64 {
    url_file_dir_rel(0, 0, path, 0, base)
}
unsafe extern "C" fn url_file_dir_rel(_c: u64, _: u64, path: u64, dir: u64, base: u64) -> u64 {
    let p = resolve_file_path_rel(&text(path), base);
    let s = bridge::str_new(&p, false);
    let u = bridge::url_from_path(s, dir != 0 || p.ends_with('/'));
    bridge::release(s);
    if u.is_null() { 0 } else { autorelease(u as u64) }
}
unsafe extern "C" fn url_fsrep_dir_rel(_c: u64, _: u64, fsrep: *const std::ffi::c_char, dir: u64, base: u64) -> u64 {
    if fsrep.is_null() { return 0; }
    let raw = CStr::from_ptr(fsrep).to_string_lossy();
    let p = resolve_file_path_rel(&raw, base);
    let s = bridge::str_new(&p, false);
    let u = bridge::url_from_path(s, dir != 0 || p.ends_with('/'));
    bridge::release(s);
    if u.is_null() { 0 } else { autorelease(u as u64) }
}
unsafe extern "C" fn url_init_str(this: u64, _: u64, s: u64) -> u64 {
    url_init_str_rel(this, 0, s, 0)
}
unsafe extern "C" fn url_init_str_rel(this: u64, _: u64, s: u64, base: u64) -> u64 {
    let made = bridge::url_from_string(s as _, base as _) as u64;
    if made == 0 { release_msg(this); return 0; }
    if this != made { release_msg(this); }
    made
}
unsafe extern "C" fn url_init_file(this: u64, _: u64, path: u64) -> u64 {
    url_init_file_dir_rel(this, 0, path, 0, 0)
}
unsafe extern "C" fn url_init_file_dir(this: u64, _: u64, path: u64, dir: u64) -> u64 {
    url_init_file_dir_rel(this, 0, path, dir, 0)
}
unsafe extern "C" fn url_init_file_rel(this: u64, _: u64, path: u64, base: u64) -> u64 {
    url_init_file_dir_rel(this, 0, path, 0, base)
}
unsafe extern "C" fn url_init_file_dir_rel(this: u64, _: u64, path: u64, dir: u64, base: u64) -> u64 {
    let p = resolve_file_path_rel(&text(path), base);
    let s = bridge::str_new(&p, false);
    let made = bridge::url_from_path(s, dir != 0 || p.ends_with('/')) as u64;
    bridge::release(s);
    if this != made { release_msg(this); }
    made
}
unsafe extern "C" fn url_init_fsrep_dir_rel(this: u64, _: u64, fsrep: *const std::ffi::c_char, dir: u64, base: u64) -> u64 {
    if fsrep.is_null() { release_msg(this); return 0; }
    let raw = CStr::from_ptr(fsrep).to_string_lossy();
    let p = resolve_file_path_rel(&raw, base);
    let s = bridge::str_new(&p, false);
    let made = bridge::url_from_path(s, dir != 0 || p.ends_with('/')) as u64;
    bridge::release(s);
    if this != made { release_msg(this); }
    made
}
unsafe extern "C" fn url_base(_this: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn url_abs(this: u64, _: u64) -> u64 {
    let s = bridge::url_string(this as _);
    if s.is_null() { 0 } else { bridge::retain(s) as u64 }
}
unsafe extern "C" fn url_self(this: u64, _: u64) -> u64 { this }
unsafe extern "C" fn url_path(this: u64, _: u64) -> u64 {
    let mut p = bridge::url_fs_path(this as _).unwrap_or_default();
    while p.len() > 1 && p.ends_with('/') {
        p.pop();
    }
    ns(&p)
}
unsafe extern "C" fn url_scheme(this: u64, _: u64) -> u64 { owned_copy(bridge::url_copy_scheme(this as _)) }
unsafe extern "C" fn url_user(this: u64, _: u64) -> u64 { owned_copy(bridge::url_copy_user(this as _)) }
unsafe extern "C" fn url_password(this: u64, _: u64) -> u64 { owned_copy(bridge::url_copy_password(this as _)) }
unsafe extern "C" fn url_host(this: u64, _: u64) -> u64 { owned_copy(bridge::url_copy_host(this as _)) }
unsafe extern "C" fn url_port(this: u64, _: u64) -> u64 {
    let p = bridge::url_port(this as _);
    if p < 0 { 0 } else { autorelease(bridge::num_i64(p as i64) as u64) }
}
unsafe extern "C" fn url_query(this: u64, _: u64) -> u64 { owned_copy(bridge::url_copy_query(this as _)) }
unsafe extern "C" fn url_frag(this: u64, _: u64) -> u64 { owned_copy(bridge::url_copy_fragment(this as _)) }
unsafe extern "C" fn url_last(this: u64, _: u64) -> u64 { owned_copy(bridge::url_copy_last(this as _)) }
unsafe extern "C" fn url_ext(this: u64, _: u64) -> u64 { owned_copy(bridge::url_copy_ext(this as _)) }
unsafe extern "C" fn url_append(this: u64, _: u64, c: u64) -> u64 { owned_copy(bridge::url_append(this as _, c as _, false)) }
unsafe extern "C" fn url_append_dir(this: u64, _: u64, c: u64, dir: u64) -> u64 { owned_copy(bridge::url_append(this as _, c as _, dir != 0)) }
unsafe extern "C" fn url_del(this: u64, _: u64) -> u64 { owned_copy(bridge::url_delete_last(this as _)) }
unsafe extern "C" fn url_add_ext(this: u64, _: u64, e: u64) -> u64 { owned_copy(bridge::url_append_ext(this as _, e as _)) }
unsafe extern "C" fn url_del_ext(this: u64, _: u64) -> u64 { owned_copy(bridge::url_delete_ext(this as _)) }
unsafe extern "C" fn url_is_file(this: u64, _: u64) -> u64 {
    yes(text(url_scheme(this, 0)) == "file")
}
unsafe extern "C" fn url_has_dir(this: u64, _: u64) -> u64 {
    let p = bridge::url_fs_path(this as _).unwrap_or_default();
    yes(p.ends_with('/') || std::fs::metadata(&p).map(|m| m.is_dir()).unwrap_or(false))
}
unsafe extern "C" fn url_fs_rep(this: u64, _: u64) -> u64 {
    let p = bridge::url_fs_path(this as _).unwrap_or_default();
    let s = ns(&p);
    objc::msg_send(s, "UTF8String", &[])
}
unsafe extern "C" fn url_set_res_val(this: u64, _: u64, val: u64, key: u64, err_out: *mut u64) -> u64 {
    if !err_out.is_null() {
        *err_out = 0;
    }
    let p = bridge::url_fs_path(this as _).unwrap_or_default();
    if p.is_empty() || !std::path::Path::new(&p).exists() {
        if !err_out.is_null() {
            *err_out = objc::msg_send(
                class("NSError"),
                "errorWithDomain:code:userInfo:",
                &[ns("NSCocoaErrorDomain"), 4, 0],
            );
        }
        return 0;
    }
    let k = text(key);
    extern "C" {
        fn setxattr(path: *const std::ffi::c_char, name: *const std::ffi::c_char, value: *const u8, size: usize, flags: i32) -> i32;
    }
    if let Ok(cp) = std::ffi::CString::new(p.as_str()) {
        let attr = match k.as_str() {
            "NSURLIsExcludedFromBackupKey" | "kCFURLIsExcludedFromBackupKey" => "user.xdg.backup.exclude".to_string(),
            other => format!("user.obuntu.nsurl.{other}"),
        };
        if let Ok(cn) = std::ffi::CString::new(attr) {
            let vbytes: Vec<u8> = if val != 0 {
                let b = objc::msg_send(val, "boolValue", &[]);
                if b != 0 { b"1".to_vec() } else { b"0".to_vec() }
            } else {
                b"0".to_vec()
            };
            let _ = setxattr(cp.as_ptr(), cn.as_ptr(), vbytes.as_ptr(), vbytes.len(), 0);
        }
    }
    1
}
unsafe extern "C" fn url_set_res_vals(this: u64, _: u64, dict: u64, err_out: *mut u64) -> u64 {
    if !err_out.is_null() {
        *err_out = 0;
    }
    if dict != 0 {
        let keys = objc::msg_send(dict, "allKeys", &[]);
        let n = objc::msg_send(keys, "count", &[]);
        for i in 0..n {
            let k = objc::msg_send(keys, "objectAtIndex:", &[i]);
            let v = objc::msg_send(dict, "objectForKey:", &[k]);
            let _ = url_set_res_val(this, 0, v, k, err_out);
        }
    }
    1
}

unsafe extern "C" fn url_get_res_val(this: u64, _: u64, out: *mut u64, key: u64, err_out: *mut u64) -> u64 {
    let p = bridge::url_fs_path(this as _).unwrap_or_default();
    let k = text(key);
    let md = match std::fs::metadata(&p) {
        Ok(m) => m,
        Err(e) => {
            if !out.is_null() { *out = 0; }
            if !err_out.is_null() {
                *err_out = objc::msg_send(
                    class("NSError"),
                    "errorWithDomain:code:userInfo:",
                    &[ns("NSCocoaErrorDomain"), e.raw_os_error().unwrap_or(260) as u64, 0],
                );
            }
            return 0;
        }
    };
    let val: u64 = match k.as_str() {
        "NSURLIsDirectoryKey" | "kCFURLIsDirectoryKey" => autorelease(bridge::num_bool(md.is_dir()) as u64),
        "NSURLIsRegularFileKey" | "kCFURLIsRegularFileKey" => autorelease(bridge::num_bool(md.is_file()) as u64),
        "NSURLIsSymbolicLinkKey" | "kCFURLIsSymbolicLinkKey" => {
            let is_sym = std::fs::symlink_metadata(&p).map(|m| m.file_type().is_symlink()).unwrap_or(false);
            autorelease(bridge::num_bool(is_sym) as u64)
        }
        "NSURLIsPackageKey" | "kCFURLIsPackageKey" => {
            let pkg = md.is_dir() && (p.ends_with(".app") || p.ends_with(".bundle") || p.ends_with(".framework") || p.ends_with(".sketch"));
            autorelease(bridge::num_bool(pkg) as u64)
        }
        "NSURLIsHiddenKey" | "kCFURLIsHiddenKey" => {
            let name = std::path::Path::new(&p).file_name().and_then(|s| s.to_str()).unwrap_or("");
            autorelease(bridge::num_bool(name.starts_with('.')) as u64)
        }
        "NSURLIsAliasFileKey" | "kCFURLIsAliasFileKey" => {
            let is_sym = std::fs::symlink_metadata(&p).map(|m| m.file_type().is_symlink()).unwrap_or(false);
            autorelease(bridge::num_bool(is_sym) as u64)
        }
        "NSURLIsReadableKey" | "kCFURLIsReadableKey" => {
            let ok = CString::new(p.as_str()).map(|c| {
                extern "C" { fn access(p: *const std::ffi::c_char, m: i32) -> i32; }
                access(c.as_ptr(), 4) == 0 // R_OK
            }).unwrap_or(false);
            autorelease(bridge::num_bool(ok) as u64)
        }
        "NSURLIsWritableKey" | "kCFURLIsWritableKey" => {
            let ok = CString::new(p.as_str()).map(|c| {
                extern "C" { fn access(p: *const std::ffi::c_char, m: i32) -> i32; }
                access(c.as_ptr(), 2) == 0 // W_OK
            }).unwrap_or(false);
            autorelease(bridge::num_bool(ok) as u64)
        }
        "NSURLIsExecutableKey" | "kCFURLIsExecutableKey" => {
            let ok = CString::new(p.as_str()).map(|c| {
                extern "C" { fn access(p: *const std::ffi::c_char, m: i32) -> i32; }
                access(c.as_ptr(), 1) == 0 // X_OK
            }).unwrap_or(false);
            autorelease(bridge::num_bool(ok) as u64)
        }
        "NSURLCanonicalPathKey" | "kCFURLCanonicalPathKey" => {
            let canon = std::fs::canonicalize(&p).ok().and_then(|c| c.to_str().map(str::to_string)).unwrap_or_else(|| p.clone());
            ns(&canon)
        }
        "NSURLFileSizeKey" | "kCFURLFileSizeKey" => autorelease(bridge::num_i64(md.len() as i64) as u64),
        "NSURLNameKey" | "NSURLLocalizedNameKey" | "kCFURLNameKey" | "kCFURLLocalizedNameKey" => {
            let name = std::path::Path::new(&p).file_name().and_then(|s| s.to_str()).unwrap_or("");
            ns(name)
        }
        "NSURLContentModificationDateKey" | "kCFURLContentModificationDateKey" => {
            let secs = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs_f64()).unwrap_or(0.0);
            autorelease(bridge::date_new(secs - 978307200.0) as u64)
        }
        "NSURLCreationDateKey" | "kCFURLCreationDateKey" => {
            let secs = md.created().or_else(|_| md.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs_f64()).unwrap_or(0.0);
            autorelease(bridge::date_new(secs - 978307200.0) as u64)
        }
        "NSURLIsExcludedFromBackupKey" | "kCFURLIsExcludedFromBackupKey" => {
            autorelease(bridge::num_bool(false) as u64)
        }
        _ => 0,
    };
    if !out.is_null() {
        *out = val;
    }
    if !err_out.is_null() {
        *err_out = 0;
    }
    1
}
unsafe extern "C" fn url_res_vals(this: u64, _: u64, keys: u64, err_out: *mut u64) -> u64 {
    let d = bridge::dict_new(true);
    let n = bridge::arr_count(keys as _);
    for i in 0..n {
        let k = bridge::arr_get(keys as _, i);
        let mut v: u64 = 0;
        if url_get_res_val(this, 0, &mut v, k as u64, err_out) == 0 {
            bridge::release(d);
            return 0;
        }
        if v != 0 {
            bridge::dict_set(d, k, v as _);
        }
    }
    autorelease(d as u64)
}
unsafe extern "C" fn url_reachable(this: u64, _: u64, err_out: *mut u64) -> u64 {
    let p = bridge::url_fs_path(this as _).unwrap_or_default();
    if std::path::Path::new(&p).exists() {
        if !err_out.is_null() { *err_out = 0; }
        1
    } else {
        if !err_out.is_null() {
            *err_out = objc::msg_send(class("NSError"), "errorWithDomain:code:userInfo:", &[ns("NSCocoaErrorDomain"), 260, 0]);
        }
        0
    }
}
unsafe extern "C" fn url_std_path(this: u64, _: u64) -> u64 {
    let p = bridge::url_fs_path(this as _).unwrap_or_default();
    let canon = std::fs::canonicalize(&p).map(|pb| pb.to_string_lossy().into_owned()).unwrap_or(p);
    objc::msg_send(class("NSURL"), "fileURLWithPath:", &[ns(&canon)])
}
unsafe extern "C" fn url_resolve_symlinks(this: u64, _: u64) -> u64 {
    url_std_path(this, 0)
}
unsafe extern "C" fn url_fs(this: u64, _: u64, buf: *mut i8, cap: u64) -> u64 {
    if buf.is_null() || cap == 0 { return 0; }
    let p = bridge::url_fs_path(this as _).unwrap_or_default();
    let b = p.as_bytes();
    if b.len() + 1 > cap as usize { return 0; }
    unsafe {
        std::ptr::copy_nonoverlapping(b.as_ptr(), buf as *mut u8, b.len());
        *buf.add(b.len()) = 0;
    }
    1
}
unsafe extern "C" fn url_yes(_t: u64, _: u64) -> u64 { 1 }
unsafe extern "C" fn url_void(_t: u64, _: u64) {}
unsafe extern "C" fn url_copy(this: u64, _: u64) -> u64 { bridge::retain(this as _) as u64 }
unsafe extern "C" fn url_copy_zone(this: u64, _: u64, _z: u64) -> u64 { bridge::retain(this as _) as u64 }

fn parse_parts(s: &str) -> Parts {
    let mut rest = s;
    let mut scheme = String::new();
    if let Some(i) = rest.find("://") {
        scheme = rest[..i].to_string();
        rest = &rest[i + 3..];
    }
    let (mut hostport, pathq) = if let Some(i) = rest.find(['/', '?', '#']) {
        (rest[..i].to_string(), rest[i..].to_string())
    } else {
        (rest.to_string(), String::new())
    };
    if scheme == "file" { hostport.clear(); }
    let (user, password, hostport) = if let Some((userinfo, hp)) = hostport.rsplit_once('@') {
        if let Some((u, p)) = userinfo.split_once(':') {
            (u.to_string(), p.to_string(), hp.to_string())
        } else {
            (userinfo.to_string(), String::new(), hp.to_string())
        }
    } else {
        (String::new(), String::new(), hostport)
    };
    let (host, port) = if let Some((h, p)) = hostport.rsplit_once(':') {
        (h.to_string(), p.parse().unwrap_or(-1))
    } else {
        (hostport, -1)
    };
    let (path, qf) = if let Some(i) = pathq.find('?') { (pathq[..i].to_string(), pathq[i + 1..].to_string()) } else { (pathq, String::new()) };
    let (query, fragment) = if let Some(i) = qf.find('#') { (qf[..i].to_string(), qf[i + 1..].to_string()) } else { (qf, String::new()) };
    Parts { scheme, user, password, host, port, path, query, fragment }
}
fn join_parts(p: &Parts) -> String {
    let mut s = String::new();
    if !p.scheme.is_empty() {
        s.push_str(&p.scheme);
        s.push_str("://");
    }
    if !p.host.is_empty() {
        if !p.user.is_empty() {
            s.push_str(&p.user);
            if !p.password.is_empty() {
                s.push(':');
                s.push_str(&p.password);
            }
            s.push('@');
        }
        s.push_str(&p.host);
        if p.port >= 0 { s.push(':'); s.push_str(&p.port.to_string()); }
        if !p.path.is_empty() && !p.path.starts_with('/') {
            s.push('/');
        }
    }
    s.push_str(&p.path);
    if !p.query.is_empty() { s.push('?'); s.push_str(&p.query); }
    if !p.fragment.is_empty() { s.push('#'); s.push_str(&p.fragment); }
    s
}
unsafe extern "C" fn comp_str(_c: u64, _: u64, s: u64) -> u64 {
    let obj = objc::msg_send(class("NSURLComponents"), "new", &[]);
    PARTS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, parse_parts(&text(s)));
    autorelease(obj)
}
unsafe extern "C" fn comp_with_url(_c: u64, _: u64, url: u64, _resolve: u8) -> u64 {
    let s = if url != 0 { objc::msg_send(url, "absoluteString", &[]) } else { 0 };
    let obj = objc::msg_send(class("NSURLComponents"), "new", &[]);
    PARTS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, parse_parts(&text(s)));
    autorelease(obj)
}
unsafe extern "C" fn comp_init(this: u64, _: u64, s: u64) -> u64 {
    PARTS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, parse_parts(&text(s)));
    this
}
unsafe extern "C" fn comp_init_url(this: u64, _: u64, url: u64, _resolve: u8) -> u64 {
    let s = if url != 0 { objc::msg_send(url, "absoluteString", &[]) } else { 0 };
    PARTS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, parse_parts(&text(s)));
    this
}
unsafe extern "C" fn comp_copy(this: u64, _: u64) -> u64 {
    let obj = objc::msg_send(class("NSURLComponents"), "new", &[]);
    let p = parts_of(this);
    PARTS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, p);
    obj
}
unsafe extern "C" fn comp_copy_zone(this: u64, s: u64, _z: u64) -> u64 {
    comp_copy(this, s)
}
fn parts_of(this: u64) -> Parts {
    PARTS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).cloned().unwrap_or(Parts { port: -1, ..Default::default() })
}
unsafe extern "C" fn comp_string(this: u64, _: u64) -> u64 { ns(&join_parts(&parts_of(this))) }
unsafe extern "C" fn comp_url(this: u64, _: u64) -> u64 {
    let s = bridge::str_new(&join_parts(&parts_of(this)), false);
    let u = bridge::url_from_string(s, std::ptr::null());
    bridge::release(s);
    autorelease(u as u64)
}
unsafe extern "C" fn comp_url_rel(this: u64, _: u64, base: u64) -> u64 {
    let s = bridge::str_new(&join_parts(&parts_of(this)), false);
    let u = bridge::url_from_string(s, base as _);
    bridge::release(s);
    autorelease(u as u64)
}
unsafe extern "C" fn comp_scheme(this: u64, _: u64) -> u64 { let p = parts_of(this); if p.scheme.is_empty() { 0 } else { ns(&p.scheme) } }
unsafe extern "C" fn comp_user(this: u64, _: u64) -> u64 { let p = parts_of(this); if p.user.is_empty() { 0 } else { ns(&p.user) } }
unsafe extern "C" fn comp_password(this: u64, _: u64) -> u64 { let p = parts_of(this); if p.password.is_empty() { 0 } else { ns(&p.password) } }
unsafe extern "C" fn comp_host(this: u64, _: u64) -> u64 { let p = parts_of(this); if p.host.is_empty() { 0 } else { ns(&p.host) } }
unsafe extern "C" fn comp_path(this: u64, _: u64) -> u64 { ns(&parts_of(this).path) }
unsafe extern "C" fn comp_query(this: u64, _: u64) -> u64 { let p = parts_of(this); if p.query.is_empty() { 0 } else { ns(&p.query) } }
unsafe extern "C" fn comp_frag(this: u64, _: u64) -> u64 { let p = parts_of(this); if p.fragment.is_empty() { 0 } else { ns(&p.fragment) } }
unsafe extern "C" fn comp_port(this: u64, _: u64) -> u64 {
    let p = parts_of(this);
    if p.port < 0 { 0 } else { autorelease(bridge::num_i64(p.port) as u64) }
}
fn edit(this: u64, f: impl FnOnce(&mut Parts)) {
    let mut g = PARTS.lock().unwrap_or_else(|e| e.into_inner());
    let e = g.entry(this).or_insert(Parts { port: -1, ..Default::default() });
    f(e);
}
unsafe extern "C" fn comp_set_scheme(this: u64, _: u64, v: u64) { edit(this, |p| p.scheme = text(v)); }
unsafe extern "C" fn comp_set_user(this: u64, _: u64, v: u64) { edit(this, |p| p.user = text(v)); }
unsafe extern "C" fn comp_set_password(this: u64, _: u64, v: u64) { edit(this, |p| p.password = text(v)); }
unsafe extern "C" fn comp_set_host(this: u64, _: u64, v: u64) { edit(this, |p| p.host = text(v)); }
unsafe extern "C" fn comp_set_path(this: u64, _: u64, v: u64) { edit(this, |p| p.path = text(v)); }
unsafe extern "C" fn comp_set_query(this: u64, _: u64, v: u64) { edit(this, |p| p.query = text(v)); }
unsafe extern "C" fn comp_set_frag(this: u64, _: u64, v: u64) { edit(this, |p| p.fragment = text(v)); }
unsafe extern "C" fn comp_set_port(this: u64, _: u64, v: u64) {
    let port = if v == 0 {
        -1
    } else {
        unsafe { objc::msg_send(v, "integerValue", &[]) as i64 }
    };
    edit(this, |p| p.port = port);
}
unsafe extern "C" fn comp_set_noop(_this: u64, _: u64, _v: u64) {}
unsafe extern "C" fn comp_query_items(this: u64, _: u64) -> u64 {
    let q = parts_of(this).query;
    if q.is_empty() {
        return 0;
    }
    let qi_cls = class("NSURLQueryItem");
    let mut items = Vec::new();
    for pair in q.split('&') {
        if pair.is_empty() { continue; }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (ns(k), ns(v)),
            None => (ns(pair), 0),
        };
        let it = unsafe { objc::msg_send(qi_cls, "queryItemWithName:value:", &[k, v]) };
        if it != 0 { items.push(it as bridge::Obj); }
    }
    autorelease(bridge::arr_new(&items, false) as u64)
}
unsafe extern "C" fn comp_set_query_items(this: u64, _: u64, arr: u64) {
    if arr == 0 {
        edit(this, |p| p.query.clear());
        return;
    }
    let n = unsafe { objc::msg_send(arr, "count", &[]) };
    let mut parts = Vec::new();
    for i in 0..n {
        let it = unsafe { objc::msg_send(arr, "objectAtIndex:", &[i]) };
        if it == 0 { continue; }
        let name = text(unsafe { objc::msg_send(it, "name", &[]) });
        let val_obj = unsafe { objc::msg_send(it, "value", &[]) };
        let esc = |s: &str| -> String {
            s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~!$'()*,;:@/?".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
        };
        if val_obj != 0 {
            parts.push(format!("{}={}", esc(&name), esc(&text(val_obj))));
        } else {
            parts.push(esc(&name));
        }
    }
    let joined = parts.join("&");
    edit(this, |p| p.query = joined);
}

fn init_req_entry(obj: u64, url: u64, cache_policy: u64, timeout: f64) -> u64 {
    if url != 0 { bridge::retain(url as _); }
    REQS.lock().unwrap_or_else(|e| e.into_inner()).insert(
        obj,
        Req {
            url,
            method: "GET".into(),
            headers: bridge::dict_new(true) as u64,
            body: 0,
            body_stream: 0,
            timeout,
            cache_policy,
            network_service_type: 0,
            main_doc_url: 0,
            allows_cellular: true,
            allows_expensive: true,
            allows_constrained: true,
            http_cookies: true,
            http_pipelining: false,
            assumes_http3: false,
            attribution: 0,
        },
    );
    obj
}
fn new_req(url: u64) -> u64 {
    let obj = unsafe { objc::msg_send(class("NSMutableURLRequest"), "alloc", &[]) };
    init_req_entry(obj, url, 0, 60.0)
}
unsafe extern "C" fn req_init(this: u64, _: u64) -> u64 {
    if !REQS.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&this) {
        init_req_entry(this, 0, 0, 60.0);
    }
    this
}
unsafe extern "C" fn req_init_url(this: u64, _: u64, url: u64) -> u64 {
    init_req_entry(this, url, 0, 60.0)
}
unsafe extern "C" fn req_init_url_cp_to(this: u64, _: u64, url: u64, cp: u64, to: f64) -> u64 {
    init_req_entry(this, url, cp, to)
}
unsafe extern "C" fn req_url(_c: u64, _: u64, url: u64) -> u64 { autorelease(new_req(url)) }
unsafe extern "C" fn req_url_cp_to(c: u64, _: u64, url: u64, cp: u64, to: f64) -> u64 {
    let obj = objc::msg_send(c, "alloc", &[]);
    autorelease(init_req_entry(obj, url, cp, to))
}
unsafe extern "C" fn req_get_url(this: u64, _: u64) -> u64 { REQS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.url).unwrap_or(0) }
unsafe extern "C" fn req_method(this: u64, _: u64) -> u64 { ns(&REQS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.method.clone()).unwrap_or_else(|| "GET".into())) }
unsafe extern "C" fn req_headers(this: u64, _: u64) -> u64 { REQS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.headers).unwrap_or(0) }
unsafe extern "C" fn req_val_hdr(this: u64, _: u64, field: u64) -> u64 {
    let h = REQS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.headers).unwrap_or(0);
    if h != 0 { objc::msg_send(h, "objectForKey:", &[field]) } else { 0 }
}
unsafe extern "C" fn req_body(this: u64, _: u64) -> u64 { REQS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.body).unwrap_or(0) }
unsafe extern "C" fn req_cache_policy(this: u64, _: u64) -> u64 { REQS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.cache_policy).unwrap_or(0) }
unsafe extern "C" fn req_timeout(this: u64, _: u64) -> f64 { REQS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.timeout).unwrap_or(60.0) }
unsafe extern "C" fn req_net_svc_type(this: u64, _: u64) -> u64 { REQS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.network_service_type).unwrap_or(0) }
unsafe extern "C" fn req_set_net_svc_type(this: u64, _: u64, v: u64) { if let Some(r) = REQS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { r.network_service_type = v; } }
unsafe extern "C" fn req_main_doc_url(this: u64, _: u64) -> u64 { REQS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.main_doc_url).unwrap_or(0) }
unsafe extern "C" fn req_set_main_doc_url(this: u64, _: u64, u: u64) {
    if let Some(r) = REQS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) {
        if u != 0 { bridge::retain(u as _); }
        if r.main_doc_url != 0 { bridge::release(r.main_doc_url as _); }
        r.main_doc_url = u;
    }
}
unsafe extern "C" fn req_allows_cell(this: u64, _: u64) -> u64 { yes(REQS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.allows_cellular).unwrap_or(true)) }
unsafe extern "C" fn req_set_allows_cell(this: u64, _: u64, v: u8) { if let Some(r) = REQS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { r.allows_cellular = v != 0; } }
unsafe extern "C" fn req_allows_exp(this: u64, _: u64) -> u64 { yes(REQS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.allows_expensive).unwrap_or(true)) }
unsafe extern "C" fn req_set_allows_exp(this: u64, _: u64, v: u8) { if let Some(r) = REQS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { r.allows_expensive = v != 0; } }
unsafe extern "C" fn req_allows_con(this: u64, _: u64) -> u64 { yes(REQS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.allows_constrained).unwrap_or(true)) }
unsafe extern "C" fn req_set_allows_con(this: u64, _: u64, v: u8) { if let Some(r) = REQS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { r.allows_constrained = v != 0; } }
unsafe extern "C" fn req_cookies(this: u64, _: u64) -> u64 { yes(REQS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.http_cookies).unwrap_or(true)) }
unsafe extern "C" fn req_set_cookies(this: u64, _: u64, v: u8) { if let Some(r) = REQS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { r.http_cookies = v != 0; } }
unsafe extern "C" fn req_pipelining(this: u64, _: u64) -> u64 { yes(REQS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.http_pipelining).unwrap_or(false)) }
unsafe extern "C" fn req_set_pipelining(this: u64, _: u64, v: u8) { if let Some(r) = REQS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { r.http_pipelining = v != 0; } }
unsafe extern "C" fn req_http3(this: u64, _: u64) -> u64 { yes(REQS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.assumes_http3).unwrap_or(false)) }
unsafe extern "C" fn req_set_http3(this: u64, _: u64, v: u8) { if let Some(r) = REQS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { r.assumes_http3 = v != 0; } }
unsafe extern "C" fn req_attribution(this: u64, _: u64) -> u64 { REQS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.attribution).unwrap_or(0) }
unsafe extern "C" fn req_set_attribution(this: u64, _: u64, v: u64) { if let Some(r) = REQS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { r.attribution = v; } }
unsafe extern "C" fn req_body_stream(this: u64, _: u64) -> u64 { REQS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.body_stream).unwrap_or(0) }
unsafe extern "C" fn req_set_body_stream(this: u64, _: u64, st: u64) {
    if let Some(r) = REQS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) {
        if st != 0 { bridge::retain(st as _); }
        if r.body_stream != 0 { bridge::release(r.body_stream as _); }
        r.body_stream = st;
    }
}
unsafe extern "C" fn req_set_cache_policy(this: u64, _: u64, cp: u64) {
    if let Some(r) = REQS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { r.cache_policy = cp; }
}
unsafe extern "C" fn req_copy(this: u64, _: u64) -> u64 {
    objc::msg_send(this, "retain", &[])
}
unsafe extern "C" fn req_copy_zone(this: u64, _: u64, _: u64) -> u64 {
    objc::msg_send(this, "retain", &[])
}
unsafe extern "C" fn req_mut_copy_zone(this: u64, _: u64, _: u64) -> u64 {
    let snap = REQS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| {
        (
            r.url,
            r.method.clone(),
            r.headers,
            r.body,
            r.body_stream,
            r.timeout,
            r.cache_policy,
            r.network_service_type,
            r.main_doc_url,
            r.allows_cellular,
            r.allows_expensive,
            r.allows_constrained,
            r.http_cookies,
            r.http_pipelining,
            r.assumes_http3,
            r.attribution,
        )
    });
    let obj = objc::msg_send(class("NSMutableURLRequest"), "alloc", &[]);
    if let Some((url, method, headers, body, body_stream, timeout, cp, nst, mdu, ac, ae, acon, ck, pp, h3, attr)) = snap {
        if url != 0 { bridge::retain(url as _); }
        if body != 0 { bridge::retain(body as _); }
        if body_stream != 0 { bridge::retain(body_stream as _); }
        if mdu != 0 { bridge::retain(mdu as _); }
        let h2 = if headers != 0 { bridge::dict_mut_copy(headers as _) as u64 } else { bridge::dict_new(true) as u64 };
        REQS.lock().unwrap_or_else(|e| e.into_inner()).insert(
            obj,
            Req {
                url,
                method,
                headers: h2,
                body,
                body_stream,
                timeout,
                cache_policy: cp,
                network_service_type: nst,
                main_doc_url: mdu,
                allows_cellular: ac,
                allows_expensive: ae,
                allows_constrained: acon,
                http_cookies: ck,
                http_pipelining: pp,
                assumes_http3: h3,
                attribution: attr,
            },
        );
    } else {
        init_req_entry(obj, 0, 0, 60.0);
    }
    obj
}
unsafe extern "C" fn req_add_hdr(this: u64, _: u64, val: u64, field: u64) {
    let h = REQS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.headers).unwrap_or(0);
    if h != 0 {
        let prev = objc::msg_send(h, "objectForKey:", &[field]);
        if prev != 0 {
            let combined = format!("{},{}", text(prev), text(val));
            let s = bridge::str_new(&combined, false);
            bridge::dict_set(h as _, field as _, s);
            bridge::release(s);
        } else {
            bridge::dict_set(h as _, field as _, val as _);
        }
    }
}
unsafe extern "C" fn req_set_url(this: u64, _: u64, url: u64) {
    if let Some(r) = REQS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) {
        if url != 0 { bridge::retain(url as _); }
        if r.url != 0 { bridge::release(r.url as _); }
        r.url = url;
    }
}
unsafe extern "C" fn req_set_method(this: u64, _: u64, m: u64) {
    if let Some(r) = REQS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { r.method = text(m); }
}
unsafe extern "C" fn req_set_headers(this: u64, _: u64, h: u64) {
    if let Some(r) = REQS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) {
        bridge::release(r.headers as _);
        r.headers = bridge::dict_mut_copy(h as _) as u64;
    }
}
unsafe extern "C" fn req_set_hdr(this: u64, _: u64, val: u64, field: u64) {
    if field == 0 {
        return;
    }
    if let Some(r) = REQS.lock().unwrap_or_else(|e| e.into_inner()).get(&this) {
        if val == 0 {
            bridge::dict_remove(r.headers as _, field as _);
        } else {
            bridge::dict_set(r.headers as _, field as _, val as _);
        }
    }
}
unsafe extern "C" fn req_set_body(this: u64, _: u64, body: u64) {
    if let Some(r) = REQS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) {
        if body != 0 { bridge::retain(body as _); }
        if r.body != 0 { bridge::release(r.body as _); }
        r.body = body;
    }
}
unsafe extern "C" fn req_set_timeout(this: u64, _: u64, t: f64) {
    if let Some(r) = REQS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { r.timeout = t; }
}

fn store_resp(url: u64, mime: String, len: i64, status: i64, headers: u64) -> u64 {
    let obj = unsafe { objc::msg_send(class("NSHTTPURLResponse"), "new", &[]) };
    RESPS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, Resp { url, mime, len, status, headers, enc: "utf-8".into() });
    obj
}
unsafe extern "C" fn resp_init(this: u64, _: u64, url: u64, status: i64, _ver: u64, headers: u64) -> u64 {
    if headers != 0 { bridge::retain(headers as _); }
    if url != 0 { bridge::retain(url as _); }
    RESPS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, Resp { url, mime: String::new(), len: -1, status, headers, enc: String::new() });
    this
}
unsafe extern "C" fn resp_url(this: u64, _: u64) -> u64 { RESPS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.url).unwrap_or(0) }
unsafe extern "C" fn resp_mime(this: u64, _: u64) -> u64 { ns(&RESPS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.mime.clone()).unwrap_or_default()) }
unsafe extern "C" fn resp_len(this: u64, _: u64) -> u64 { RESPS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.len as u64).unwrap_or(-1i64 as u64) }
unsafe extern "C" fn resp_enc(this: u64, _: u64) -> u64 { ns(&RESPS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.enc.clone()).unwrap_or_default()) }
unsafe extern "C" fn resp_status(this: u64, _: u64) -> u64 { RESPS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.status as u64).unwrap_or(0) }
unsafe extern "C" fn resp_headers(this: u64, _: u64) -> u64 { RESPS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.headers).unwrap_or(0) }
unsafe extern "C" fn resp_val_hdr(this: u64, _: u64, field: u64) -> u64 {
    let want = text(field).to_ascii_lowercase();
    if want.is_empty() {
        return 0;
    }
    let hdrs = RESPS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.headers).unwrap_or(0);
    if hdrs == 0 {
        return 0;
    }
    let exact = objc::msg_send(hdrs, "objectForKey:", &[field]);
    if exact != 0 {
        return exact;
    }
    let keys = objc::msg_send(hdrs, "allKeys", &[]);
    if keys != 0 {
        let n = objc::msg_send(keys, "count", &[]);
        for i in 0..n {
            let k = objc::msg_send(keys, "objectAtIndex:", &[i]);
            if text(k).to_ascii_lowercase() == want {
                return objc::msg_send(hdrs, "objectForKey:", &[k]);
            }
        }
    }
    0
}

#[derive(Clone, Default)]
struct SessState { cfg: u64, delegate: u64, queue: u64 }
static SESSIONS: LazyLock<Mutex<HashMap<u64, SessState>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
#[derive(Clone)]
struct CfgState {
    hdrs: u64,
    treq: f64,
    tres: f64,
    u64_val: u64,
    url_cache: Option<u64>,
    cookie_storage: Option<u64>,
    proxy_dict: u64,
    shared_id: u64,
}
impl Default for CfgState {
    fn default() -> Self {
        Self {
            hdrs: 0,
            treq: 60.0,
            tres: 604800.0,
            u64_val: 0,
            url_cache: None,
            cookie_storage: None,
            proxy_dict: 0,
            shared_id: 0,
        }
    }
}
static CFGS: LazyLock<Mutex<HashMap<u64, CfgState>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn session() -> u64 {
    static S: OnceLock<u64> = OnceLock::new();
    *S.get_or_init(|| unsafe { objc::msg_send(class("NSURLSession"), "new", &[]) })
}
unsafe extern "C" fn sess_shared(_c: u64, _: u64) -> u64 { session() }
unsafe extern "C" fn sess_with_cfg(c: u64, cmd: u64, cfg: u64) -> u64 { sess_with_cfg_del(c, cmd, cfg, 0, 0) }
unsafe extern "C" fn sess_with_cfg_del(_c: u64, _: u64, cfg: u64, del: u64, dq: u64) -> u64 {
    let obj = objc::msg_send(class("NSURLSession"), "new", &[]);
    // Apple NSURLSession strongly retains its delegate until invalidateAndCancel / finishTasksAndInvalidate.
    if cfg != 0 { objc::retain_object(cfg); }
    if del != 0 { objc::retain_object(del); }
    if dq != 0 { objc::retain_object(dq); }
    SESSIONS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, SessState { cfg, delegate: del, queue: dq });
    autorelease(obj)
}
fn retain_session_delegate(sess: u64) -> u64 {
    let g = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
    let del = g.get(&sess).map(|s| s.delegate).unwrap_or(0);
    if del != 0 {
        objc::retain_object(del);
    }
    del
}
unsafe extern "C" fn sess_cfg(this: u64, _: u64) -> u64 {
    SESSIONS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.cfg).filter(|&v| v != 0).unwrap_or_else(|| cfg_default(0, 0))
}
unsafe extern "C" fn sess_del(this: u64, _: u64) -> u64 {
    SESSIONS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.delegate).unwrap_or(0)
}
unsafe extern "C" fn sess_dq(this: u64, _: u64) -> u64 {
    SESSIONS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.queue).unwrap_or(0)
}
unsafe extern "C" fn sess_nop(_this: u64, _: u64) {}
unsafe extern "C" fn sess_invalidate_cancel(this: u64, _: u64) {
    {
        let mut g = TASKS.lock().unwrap_or_else(|e| e.into_inner());
        for t in g.values_mut() {
            if t.session == this && t.state != 3 {
                t.state = 3;
            }
        }
    }
    {
        let ws_list: Vec<_> = WS_TASKS.lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect();
        for st in ws_list {
            let mut g = st.lock().unwrap_or_else(|e| e.into_inner());
            if g.session == this {
                g.closed = true;
            }
        }
    }
    let old_del = {
        let mut g = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
        g.get_mut(&this).map(|s| std::mem::replace(&mut s.delegate, 0)).unwrap_or(0)
    };
    if old_del != 0 {
        let sel = objc::selector("URLSession:didBecomeInvalidWithError:");
        if (objc::msg_send(old_del, "respondsToSelector:", &[sel]) & 0xff) != 0 {
            objc::msg_send(old_del, "URLSession:didBecomeInvalidWithError:", &[this, 0]);
        }
        objc::release_object(old_del);
    }
}
unsafe fn call_block0(block: u64) {
    if block == 0 { return; }
    let invoke = *((block + 16) as *const u64);
    if invoke == 0 { return; }
    let invoke = crate::rosetta::bridge::ensure_host_callable(invoke);
    let f: extern "C" fn(u64) = std::mem::transmute(invoke);
    f(block);
}
unsafe fn call_block1(block: u64, a: u64) {
    if block == 0 { return; }
    let invoke = *((block + 16) as *const u64);
    if invoke == 0 { return; }
    let invoke = crate::rosetta::bridge::ensure_host_callable(invoke);
    let f: extern "C" fn(u64, u64) = std::mem::transmute(invoke);
    f(block, a);
}
unsafe extern "C" fn sess_get_all_tasks(this: u64, _: u64, block: u64) {
    if block == 0 { return; }
    let items: Vec<*const std::ffi::c_void> = {
        let g = TASKS.lock().unwrap_or_else(|e| e.into_inner());
        g.iter()
            .filter(|(_, t)| t.session == this && t.state != 3)
            .map(|(&id, _)| id as *const std::ffi::c_void)
            .collect()
    };
    let arr = bridge::arr_new(&items, false) as u64;
    call_block1(block, arr);
    release_msg(arr);
}
unsafe extern "C" fn sess_get_tasks(this: u64, _: u64, block: u64) {
    if block == 0 { return; }
    let (mut data_t, mut up_t, mut dl_t) = (Vec::new(), Vec::new(), Vec::new());
    {
        let g = TASKS.lock().unwrap_or_else(|e| e.into_inner());
        for (&id, t) in g.iter() {
            if t.session == this && t.state != 3 {
                let p = id as *const std::ffi::c_void;
                if t.is_download { dl_t.push(p); }
                else if t.is_upload { up_t.push(p); }
                else { data_t.push(p); }
            }
        }
    }
    let a_data = bridge::arr_new(&data_t, false) as u64;
    let a_up = bridge::arr_new(&up_t, false) as u64;
    let a_dl = bridge::arr_new(&dl_t, false) as u64;
    call_block3(block, a_data, a_up, a_dl);
    release_msg(a_data);
    release_msg(a_up);
    release_msg(a_dl);
}
unsafe extern "C" fn sess_reset_flush(_this: u64, _: u64, block: u64) {
    if block != 0 {
        call_block0(block);
    }
}
unsafe extern "C" fn sess_req_only(this: u64, cmd: u64, req: u64) -> u64 { sess_req(this, cmd, req, 0) }
unsafe extern "C" fn sess_upload(this: u64, _: u64, req: u64, data: u64, block: u64) -> u64 {
    let task = task_from_req_kind(this, req, block, false, true);
    if data != 0 {
        let bytes = bridge::data_bytes(data as _).unwrap_or_default();
        if let Some(t) = TASKS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&task) {
            t.body = bytes;
        }
    }
    autorelease(task)
}
unsafe extern "C" fn sess_upload_data_only(this: u64, cmd: u64, req: u64, data: u64) -> u64 {
    sess_upload(this, cmd, req, data, 0)
}
unsafe extern "C" fn sess_upload_file(this: u64, _: u64, req: u64, file_url: u64, block: u64) -> u64 {
    let task = task_from_req_kind(this, req, block, false, true);
    if file_url != 0 {
        let path = bridge::url_fs_path(file_url as _).unwrap_or_else(|| {
            let s = text(file_url);
            s.strip_prefix("file://").unwrap_or(&s).to_string()
        });
        if let Ok(bytes) = std::fs::read(&path) {
            if let Some(t) = TASKS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&task) {
                t.body = bytes;
            }
        }
    }
    autorelease(task)
}
unsafe extern "C" fn sess_upload_file_only(this: u64, cmd: u64, req: u64, file_url: u64) -> u64 {
    sess_upload_file(this, cmd, req, file_url, 0)
}
unsafe extern "C" fn sess_upload_streamed(this: u64, _: u64, req: u64) -> u64 {
    autorelease(task_from_req_kind(this, req, 0, false, true))
}
unsafe extern "C" fn cfg_default(_c: u64, _: u64) -> u64 {
    let obj = objc::msg_send(class("NSURLSessionConfiguration"), "new", &[]);
    CFGS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, CfgState::default());
    autorelease(obj)
}
unsafe extern "C" fn cfg_bg(c: u64, cmd: u64, _id: u64) -> u64 { cfg_default(c, cmd) }
unsafe extern "C" fn cfg_copy(this: u64, _: u64) -> u64 {
    let st = CFGS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).cloned().unwrap_or_default();
    retain_obj(st.hdrs);
    if let Some(c) = st.url_cache { retain_obj(c); }
    if let Some(c) = st.cookie_storage { retain_obj(c); }
    retain_obj(st.proxy_dict);
    retain_obj(st.shared_id);
    let obj = objc::msg_send(class("NSURLSessionConfiguration"), "new", &[]);
    CFGS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, st);
    obj
}
unsafe extern "C" fn cfg_copy_z(this: u64, cmd: u64, _z: u64) -> u64 { cfg_copy(this, cmd) }
unsafe extern "C" fn cfg_get_hdrs(this: u64, _: u64) -> u64 {
    CFGS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|c| c.hdrs).unwrap_or(0)
}
unsafe extern "C" fn cfg_set_hdrs(this: u64, _: u64, h: u64) {
    CFGS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().hdrs = h;
}
unsafe extern "C" fn cfg_get_treq(this: u64, _: u64) -> f64 {
    CFGS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|c| c.treq).unwrap_or(60.0)
}
unsafe extern "C" fn cfg_set_treq(this: u64, _: u64, v: f64) {
    CFGS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().treq = v;
}
unsafe extern "C" fn cfg_get_tres(this: u64, _: u64) -> f64 {
    CFGS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|c| c.tres).unwrap_or(604800.0)
}
unsafe extern "C" fn cfg_set_tres(this: u64, _: u64, v: f64) {
    CFGS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().tres = v;
}
unsafe extern "C" fn cfg_get_u64(this: u64, _: u64) -> u64 {
    CFGS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|c| c.u64_val).unwrap_or(0)
}
unsafe extern "C" fn cfg_set_u64(this: u64, _: u64, v: u64) {
    CFGS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().u64_val = v;
}
#[inline]
unsafe fn retain_obj(o: u64) {
    if o != 0 { let _ = objc::msg_send(o, "retain", &[]); }
}
#[inline]
unsafe fn release_obj(o: u64) {
    if o != 0 { let _ = objc::msg_send(o, "release", &[]); }
}

unsafe extern "C" fn cfg_get_url_cache(this: u64, _: u64) -> u64 {
    let explicit = CFGS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).and_then(|c| c.url_cache);
    explicit.unwrap_or_else(|| objc::msg_send(class("NSURLCache"), "sharedURLCache", &[]))
}
unsafe extern "C" fn cfg_set_url_cache(this: u64, _: u64, v: u64) {
    retain_obj(v);
    let old = CFGS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().url_cache.replace(v);
    if let Some(o) = old { release_obj(o); }
}
unsafe extern "C" fn cfg_get_cookie_storage(this: u64, _: u64) -> u64 {
    let explicit = CFGS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).and_then(|c| c.cookie_storage);
    explicit.unwrap_or_else(|| cstore_shared(0, 0))
}
unsafe extern "C" fn cfg_set_cookie_storage(this: u64, _: u64, v: u64) {
    retain_obj(v);
    let old = CFGS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().cookie_storage.replace(v);
    if let Some(o) = old { release_obj(o); }
}
unsafe extern "C" fn cfg_get_proxy(this: u64, _: u64) -> u64 {
    CFGS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|c| c.proxy_dict).unwrap_or(0)
}
unsafe extern "C" fn cfg_set_proxy(this: u64, _: u64, v: u64) {
    retain_obj(v);
    let old = std::mem::replace(&mut CFGS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().proxy_dict, v);
    release_obj(old);
}
unsafe extern "C" fn cfg_get_shared_id(this: u64, _: u64) -> u64 {
    CFGS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|c| c.shared_id).unwrap_or(0)
}
unsafe extern "C" fn cfg_set_shared_id(this: u64, _: u64, v: u64) {
    retain_obj(v);
    let old = std::mem::replace(&mut CFGS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().shared_id, v);
    release_obj(old);
}

// ---------------------------------------------------------------- NSHTTPCookie / NSHTTPCookieStorage

#[derive(Clone, Default)]
struct CookieState {
    name: String,
    value: String,
    domain: String,
    path: String,
    secure: bool,
    http_only: bool,
    props: u64,
}
static COOKIES: LazyLock<Mutex<HashMap<u64, CookieState>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static CSTORES: LazyLock<Mutex<HashMap<u64, (u64, Vec<u64>)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

unsafe extern "C" fn cookie_init_props(this: u64, _: u64, props: u64) -> u64 {
    if this == 0 || props == 0 { return 0; }
    let mut st = CookieState::default();
    st.path = "/".into();
    for (k, v) in bridge::dict_pairs(props as _) {
        let ks = text(k as u64);
        let vs = text(v as u64);
        match ks.as_str() {
            "Name" => st.name = vs,
            "Value" => st.value = vs,
            "Domain" => st.domain = vs,
            "Path" => st.path = vs,
            "Secure" => st.secure = !vs.is_empty() && vs != "0" && vs.to_ascii_lowercase() != "false",
            "HttpOnly" => st.http_only = !vs.is_empty() && vs != "0" && vs.to_ascii_lowercase() != "false",
            _ => {}
        }
    }
    if st.name.is_empty() { return 0; }
    retain_obj(props);
    st.props = props;
    COOKIES.lock().unwrap_or_else(|e| e.into_inner()).insert(this, st);
    this
}
unsafe extern "C" fn cookie_with_props(_c: u64, _: u64, props: u64) -> u64 {
    let o = objc::msg_send(class("NSHTTPCookie"), "alloc", &[]);
    let r = cookie_init_props(o, 0, props);
    if r == 0 { 0 } else { autorelease(r) }
}
unsafe extern "C" fn cookies_from_headers(_c: u64, _: u64, hdrs: u64, url: u64) -> u64 {
    let mut out: Vec<u64> = Vec::new();
    let default_host = if url != 0 {
        let u = text(bridge::url_string(url as _) as u64);
        u.split("://").nth(1).unwrap_or("").split('/').next().unwrap_or("").split(':').next().unwrap_or("").to_string()
    } else { String::new() };
    if hdrs != 0 {
        for (k, v) in bridge::dict_pairs(hdrs as _) {
            if !text(k as u64).eq_ignore_ascii_case("set-cookie") { continue; }
            let raw = text(v as u64);
            let mut parts = raw.split(';');
            let Some(nv) = parts.next() else { continue };
            let Some((name, val)) = nv.split_once('=') else { continue };
            let mut st = CookieState {
                name: name.trim().into(),
                value: val.trim().into(),
                domain: default_host.clone(),
                path: "/".into(),
                secure: false,
                http_only: false,
                props: 0,
            };
            for attr in parts {
                let a = attr.trim();
                let lower = a.to_ascii_lowercase();
                if lower == "secure" { st.secure = true; }
                else if lower == "httponly" { st.http_only = true; }
                else if let Some((ak, av)) = a.split_once('=') {
                    match ak.trim().to_ascii_lowercase().as_str() {
                        "domain" => st.domain = av.trim().into(),
                        "path" => st.path = av.trim().into(),
                        _ => {}
                    }
                }
            }
            let obj = objc::msg_send(class("NSHTTPCookie"), "new", &[]);
            COOKIES.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, st);
            out.push(obj);
        }
    }
    let arr = bridge::arr_new(&out.iter().map(|&p| p as _).collect::<Vec<_>>(), false) as u64;
    autorelease(arr)
}
unsafe extern "C" fn headers_from_cookies(_c: u64, _: u64, cookies: u64) -> u64 {
    let mut pairs = Vec::new();
    if cookies != 0 {
        let n = objc::msg_send(cookies, "count", &[]);
        let g = COOKIES.lock().unwrap_or_else(|e| e.into_inner());
        for i in 0..n {
            let c = objc::msg_send(cookies, "objectAtIndex:", &[i]);
            if let Some(st) = g.get(&c) {
                pairs.push(format!("{}={}", st.name, st.value));
            }
        }
    }
    if pairs.is_empty() {
        return autorelease(bridge::dict_new(false) as u64);
    }
    let k = ns("Cookie");
    let v = ns(&pairs.join("; "));
    autorelease(bridge::dict_from(&[k as _], &[v as _], false) as u64)
}
unsafe extern "C" fn cookie_props(this: u64, _: u64) -> u64 {
    COOKIES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|c| c.props).unwrap_or(0)
}
unsafe extern "C" fn cookie_name(this: u64, _: u64) -> u64 {
    ns(&COOKIES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|c| c.name.clone()).unwrap_or_default())
}
unsafe extern "C" fn cookie_value(this: u64, _: u64) -> u64 {
    ns(&COOKIES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|c| c.value.clone()).unwrap_or_default())
}
unsafe extern "C" fn cookie_domain(this: u64, _: u64) -> u64 {
    ns(&COOKIES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|c| c.domain.clone()).unwrap_or_default())
}
unsafe extern "C" fn cookie_path(this: u64, _: u64) -> u64 {
    ns(&COOKIES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|c| c.path.clone()).unwrap_or_else(|| "/".into()))
}
unsafe extern "C" fn cookie_expires(_t: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn cookie_is_secure(this: u64, _: u64) -> u64 {
    u64::from(COOKIES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|c| c.secure).unwrap_or(false))
}
unsafe extern "C" fn cookie_is_httponly(this: u64, _: u64) -> u64 {
    u64::from(COOKIES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|c| c.http_only).unwrap_or(false))
}
unsafe extern "C" fn cookie_is_session(_t: u64, _: u64) -> u64 { 1 }
unsafe extern "C" fn cookie_version(_t: u64, _: u64) -> u64 { 0 }

unsafe extern "C" fn cstore_shared(_c: u64, _: u64) -> u64 {
    static S: OnceLock<u64> = OnceLock::new();
    *S.get_or_init(|| objc::msg_send(class("NSHTTPCookieStorage"), "new", &[]))
}
unsafe extern "C" fn cstore_for_group(_c: u64, _: u64, group_id: u64) -> u64 {
    static GROUPS: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
    let key = text(group_id);
    let mut g = GROUPS.lock().unwrap_or_else(|e| e.into_inner());
    *g.entry(key).or_insert_with(|| objc::msg_send(class("NSHTTPCookieStorage"), "new", &[]))
}
unsafe extern "C" fn cstore_cookies(this: u64, _: u64) -> u64 {
    let list: Vec<_> = CSTORES.lock().unwrap_or_else(|e| e.into_inner())
        .get(&this).map(|(_, v)| v.iter().map(|&p| p as _).collect()).unwrap_or_default();
    autorelease(bridge::arr_new(&list, false) as u64)
}
fn cookie_matches_url(c: &CookieState, url_str: &str) -> bool {
    let rest = url_str.split("://").nth(1).unwrap_or(url_str);
    let host_port = rest.split('/').next().unwrap_or("");
    let host = host_port.split(':').next().unwrap_or("").to_ascii_lowercase();
    let path = rest.find('/').map(|i| &rest[i..]).unwrap_or("/");
    let dom = c.domain.trim_start_matches('.').to_ascii_lowercase();
    let dom_ok = dom.is_empty() || host == dom || host.ends_with(&format!(".{dom}"));
    let path_ok = c.path.is_empty() || path.starts_with(&c.path);
    dom_ok && path_ok
}
unsafe extern "C" fn cstore_cookies_for_url(this: u64, _: u64, url: u64) -> u64 {
    let url_str = if url != 0 { text(bridge::url_string(url as _) as u64) } else { String::new() };
    let ids = CSTORES.lock().unwrap_or_else(|e| e.into_inner())
        .get(&this).map(|(_, v)| v.clone()).unwrap_or_default();
    let cg = COOKIES.lock().unwrap_or_else(|e| e.into_inner());
    let matched: Vec<_> = ids.into_iter()
        .filter(|id| cg.get(id).map(|c| url_str.is_empty() || cookie_matches_url(c, &url_str)).unwrap_or(false))
        .map(|p| p as _)
        .collect();
    autorelease(bridge::arr_new(&matched, false) as u64)
}
unsafe extern "C" fn cstore_set_cookie(this: u64, _: u64, cookie: u64) {
    if cookie == 0 { return; }
    let key = COOKIES.lock().unwrap_or_else(|e| e.into_inner())
        .get(&cookie).map(|c| (c.name.clone(), c.domain.clone(), c.path.clone()));
    retain_obj(cookie);
    let mut g = CSTORES.lock().unwrap_or_else(|e| e.into_inner());
    let (_, list) = g.entry(this).or_insert((0, Vec::new()));
    if let Some((n, d, p)) = key {
        let cg = COOKIES.lock().unwrap_or_else(|e| e.into_inner());
        list.retain(|&old| {
            let same = cg.get(&old).map(|c| c.name == n && c.domain == d && c.path == p).unwrap_or(false);
            if same { release_obj(old); }
            !same
        });
    }
    list.push(cookie);
}
unsafe extern "C" fn cstore_set_cookies(this: u64, _: u64, cookies: u64, _url: u64, _main: u64) {
    if cookies == 0 { return; }
    let n = objc::msg_send(cookies, "count", &[]);
    for i in 0..n {
        let c = objc::msg_send(cookies, "objectAtIndex:", &[i]);
        cstore_set_cookie(this, 0, c);
    }
}
unsafe extern "C" fn cstore_delete_cookie(this: u64, _: u64, cookie: u64) {
    let mut g = CSTORES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, list)) = g.get_mut(&this) {
        list.retain(|&c| {
            if c == cookie { release_obj(c); false } else { true }
        });
    }
}
unsafe extern "C" fn cstore_remove_since(this: u64, _: u64, _date: u64) {
    let mut g = CSTORES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, list)) = g.get_mut(&this) {
        for c in list.drain(..) { release_obj(c); }
    }
}
unsafe extern "C" fn cstore_accept_policy(this: u64, _: u64) -> u64 {
    CSTORES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|(p, _)| *p).unwrap_or(0)
}
unsafe extern "C" fn cstore_set_accept_policy(this: u64, _: u64, p: u64) {
    CSTORES.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_insert((0, Vec::new())).0 = p;
}
unsafe extern "C" fn cstore_store_for_task(this: u64, _: u64, cookies: u64, _task: u64) {
    cstore_set_cookies(this, 0, cookies, 0, 0);
}
unsafe extern "C" fn cstore_get_for_task(this: u64, _: u64, _task: u64, block: u64) {
    let arr = cstore_cookies(this, 0);
    if block != 0 {
        crate::frameworks::blocks::invoke_args(block as *mut u8, &[arr]);
    }
}
unsafe extern "C" fn cfg_yes(_t: u64, _: u64) -> u64 { 1 }
unsafe extern "C" fn cfg_no(_t: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn cfg_set_bool(_t: u64, _: u64, _v: u64) {}
fn headers_of(dict: u64) -> Vec<(String, String)> {
    bridge::dict_pairs(dict as _).into_iter().map(|(k, v)| (text(k as u64), text(v as u64))).collect()
}
fn task_from_req(sess: u64, req: u64, block: u64) -> u64 {
    task_from_req_kind(sess, req, block, false, false)
}
fn task_from_req_kind(sess: u64, req: u64, block: u64, is_download: bool, is_upload: bool) -> u64 {
    let (url, method, mut headers, body) = {
        let g = REQS.lock().unwrap_or_else(|e| e.into_inner());
        match g.get(&req) {
            Some(r) => {
                let abs = if r.url == 0 { String::new() } else { text(bridge::url_string(r.url as _) as u64) };
                (abs, r.method.clone(), headers_of(r.headers), bridge::data_bytes(r.body as _).unwrap_or_default())
            }
            None => (text(req), "GET".into(), Vec::new(), Vec::new()),
        }
    };
    // Merge session.configuration.HTTPAdditionalHeaders without overriding per-request headers.
    let cfg_id = SESSIONS.lock().unwrap_or_else(|e| e.into_inner()).get(&sess).map(|s| s.cfg).unwrap_or(0);
    if cfg_id != 0 {
        let extra_dict = CFGS.lock().unwrap_or_else(|e| e.into_inner()).get(&cfg_id).map(|c| c.hdrs).unwrap_or(0);
        if extra_dict != 0 {
            for (k, v) in headers_of(extra_dict) {
                if !headers.iter().any(|(ek, _)| ek.eq_ignore_ascii_case(&k)) {
                    headers.push((k, v));
                }
            }
        }
    }
    let blk = if block != 0 { crate::frameworks::blocks::copy(block as *const u8) as u64 } else { 0 };
    if req != 0 { objc::retain_object(req); }
    let cls_name = if is_download {
        "NSURLSessionDownloadTask"
    } else if is_upload {
        "NSURLSessionUploadTask"
    } else {
        "NSURLSessionDataTask"
    };
    let obj = unsafe { objc::msg_send(class(cls_name), "new", &[]) };
    TASKS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, Task { session: sess, url, method, headers, body, block: blk, state: 0, error: 0, req, resp: 0, desc: 0, prio: 0.5, is_download, is_upload });
    obj
}
unsafe extern "C" fn sess_desc(this: u64, _: u64) -> u64 {
    SESS_DESC.lock().unwrap_or_else(|e| e.into_inner()).get(&this).copied().unwrap_or(0)
}
unsafe extern "C" fn sess_set_desc(this: u64, _: u64, d: u64) {
    if d != 0 { bridge::retain(d as _); }
    let mut g = SESS_DESC.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(old) = g.insert(this, d) {
        if old != 0 { bridge::release(old as _); }
    }
}
unsafe extern "C" fn sess_req(this: u64, _: u64, req: u64, block: u64) -> u64 { autorelease(task_from_req(this, req, block)) }
unsafe extern "C" fn sess_url(this: u64, _: u64, url: u64, block: u64) -> u64 {
    let req = new_req(url);
    let task = task_from_req(this, req, block);
    release_msg(req);
    autorelease(task)
}
unsafe extern "C" fn sess_url_only(this: u64, cmd: u64, url: u64) -> u64 { sess_url(this, cmd, url, 0) }
unsafe extern "C" fn sess_dl_req(this: u64, _: u64, req: u64, block: u64) -> u64 {
    autorelease(task_from_req_kind(this, req, block, true, false))
}
unsafe extern "C" fn sess_dl_req_only(this: u64, cmd: u64, req: u64) -> u64 {
    sess_dl_req(this, cmd, req, 0)
}
unsafe extern "C" fn sess_dl_url(this: u64, _: u64, url: u64, block: u64) -> u64 {
    let req = new_req(url);
    let task = task_from_req_kind(this, req, block, true, false);
    release_msg(req);
    autorelease(task)
}
unsafe extern "C" fn sess_dl_url_only(this: u64, cmd: u64, url: u64) -> u64 {
    sess_dl_url(this, cmd, url, 0)
}
unsafe extern "C" fn task_nop(_t: u64, _: u64) {}
unsafe extern "C" fn task_cancel(this: u64, _: u64) {
    if let Some(t) = TASKS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { t.state = 3; }
}
unsafe extern "C" fn task_state(this: u64, _: u64) -> u64 {
    TASKS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.state as u64).unwrap_or(0)
}
unsafe extern "C" fn task_error(this: u64, _: u64) -> u64 {
    let e = TASKS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.error).unwrap_or(0);
    if e != 0 { autorelease(objc::retain_object(e)) } else { 0 }
}
unsafe extern "C" fn task_id(this: u64, _: u64) -> u64 { this & 0xffff_ffff }
unsafe extern "C" fn task_desc(this: u64, _: u64) -> u64 {
    let d = TASKS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.desc).unwrap_or(0);
    if d != 0 { autorelease(bridge::retain(d as _) as u64) } else { 0 }
}
unsafe extern "C" fn task_set_desc(this: u64, _: u64, d: u64) {
    if d != 0 { bridge::retain(d as _); }
    if let Some(t) = TASKS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) {
        if t.desc != 0 { bridge::release(t.desc as _); }
        t.desc = d;
    }
}
unsafe extern "C" fn task_prio(this: u64, _: u64) -> f32 {
    TASKS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.prio).unwrap_or(0.5)
}
unsafe extern "C" fn task_set_prio(this: u64, _: u64, p: f32) {
    if let Some(t) = TASKS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { t.prio = p; }
}
unsafe extern "C" fn task_req(this: u64, _: u64) -> u64 {
    let r = TASKS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.req).unwrap_or(0);
    if r != 0 { autorelease(objc::retain_object(r)) } else { 0 }
}
unsafe extern "C" fn task_resp(this: u64, _: u64) -> u64 {
    let r = TASKS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|t| t.resp).unwrap_or(0);
    if r != 0 { autorelease(objc::retain_object(r)) } else { 0 }
}
unsafe extern "C" fn task_resume(this: u64, _: u64) {
    let task = TASKS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).cloned();
    let Some(task) = task else { return };
    if let Some(t) = TASKS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { t.state = 1; }
    let id = this;
    objc::retain_object(id);
    std::thread::spawn(move || {
        crate::frameworks::tsd::ensure();
        let pool = crate::frameworks::objc::pool_push_token();
        let (data, resp, err) = perform(&task);
        let (old_err, old_resp) = {
            let mut g = TASKS.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(t) = g.get_mut(&id) {
                t.state = 3;
                if err != 0 { objc::retain_object(err); }
                if resp != 0 { objc::retain_object(resp); }
                let oe = std::mem::replace(&mut t.error, err);
                let or = std::mem::replace(&mut t.resp, resp);
                (oe, or)
            } else {
                (0, 0)
            }
        };
        if old_err != 0 { release_msg(old_err); }
        if old_resp != 0 { release_msg(old_resp); }
        if task.block != 0 {
            if task.is_download {
                let loc = if data != 0 && err == 0 {
                    let bytes = bridge::data_bytes(data as _).unwrap_or_default();
                    let dir = std::env::temp_dir().join("obuntu-mac-downloads");
                    let _ = std::fs::create_dir_all(&dir);
                    static DL_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
                    let seq = DL_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let path = dir.join(format!("dl-{}-{seq}.tmp", std::process::id()));
                    if std::fs::write(&path, &bytes).is_ok() {
                        let ps = ns(&path.to_string_lossy());
                        unsafe { objc::msg_send(class("NSURL"), "fileURLWithPath:", &[ps]) }
                    } else {
                        0
                    }
                } else {
                    0
                };
                unsafe { call_block3(task.block, loc, resp, err) };
            } else {
                unsafe { call_block3(task.block, data, resp, err) };
            }
            crate::frameworks::blocks::release(task.block as *mut u8);
        } else if task.session != 0 {
            let del = retain_session_delegate(task.session);
            if del != 0 {
                if resp != 0 && (unsafe { objc::msg_send(del, "respondsToSelector:", &[objc::selector("URLSession:dataTask:didReceiveResponse:completionHandler:")]) } & 0xff) != 0 {
                    #[repr(C)]
                    struct GlobalBlockDesc { reserved: u64, size: u64 }
                    #[repr(C)]
                    struct GlobalBlock { isa: usize, flags: i32, reserved: i32, invoke: usize, desc: *const GlobalBlockDesc }
                    unsafe impl Sync for GlobalBlock {}
                    extern "C" fn allow_noop(_blk: *mut u8, _disp: i64) {}
                    static DESC: GlobalBlockDesc = GlobalBlockDesc { reserved: 0, size: 32 };
                    let blk = GlobalBlock {
                        isa: &crate::frameworks::blocks::NS_GLOBAL as *const u8 as usize,
                        flags: 1 << 28,
                        reserved: 0,
                        invoke: allow_noop as *const () as usize,
                        desc: &DESC,
                    };
                    unsafe { objc::msg_send(del, "URLSession:dataTask:didReceiveResponse:completionHandler:", &[task.session, id, resp, &blk as *const GlobalBlock as u64]) };
                }
                if data != 0 && (unsafe { objc::msg_send(del, "respondsToSelector:", &[objc::selector("URLSession:dataTask:didReceiveData:")]) } & 0xff) != 0 {
                    unsafe { objc::msg_send(del, "URLSession:dataTask:didReceiveData:", &[task.session, id, data]) };
                }
                if (unsafe { objc::msg_send(del, "respondsToSelector:", &[objc::selector("URLSession:task:didCompleteWithError:")]) } & 0xff) != 0 {
                    unsafe { objc::msg_send(del, "URLSession:task:didCompleteWithError:", &[task.session, id, err]) };
                }
                objc::release_object(del);
            }
        }
        if data != 0 { release_msg(data); }
        if resp != 0 { release_msg(resp); }
        if err != 0 { release_msg(err); }
        crate::frameworks::objc::pool_pop_token(pool);
        objc::release_object(id);
    });
}

pub fn fetch_sync(url: &str, method: &str, headers: Vec<(String, String)>, body: Vec<u8>) -> Result<(u64, i64, String), String> {
    let task = Task { session: 0, url: url.to_string(), method: method.to_string(), headers, body, block: 0, state: 0, error: 0, req: 0, resp: 0, desc: 0, prio: 0.5, is_download: false, is_upload: false };
    let (data, resp, err) = perform(&task);
    if err != 0 {
        let msg = crate::frameworks::corefoundation::cf::describe(err as _);
        if resp != 0 {
            release_msg(resp);
        }
        release_msg(err);
        return Err(msg);
    }
    let (status, mime) = RESPS.lock().unwrap_or_else(|e| e.into_inner()).get(&resp).map(|r| (r.status, r.mime.clone())).unwrap_or((0, String::new()));
    Ok((data, status, mime))
}

fn perform(task: &Task) -> (u64, u64, u64) {
    if task.url.starts_with("file://") || task.url.starts_with('/') {
        let path = if let Some(rest) = task.url.strip_prefix("file://") {
            rest.split('?').next().unwrap_or(rest).to_string()
        } else { task.url.clone() };
        return match std::fs::read(&path) {
            Ok(b) => {
                let data = bridge::data_new(&b, false) as u64;
                let s = bridge::str_new(&task.url, false);
                let url = bridge::url_from_string(s, std::ptr::null());
                bridge::release(s);
                let resp = store_resp(url as u64, "application/octet-stream".into(), b.len() as i64, 200, bridge::dict_new(false) as u64);
                (data, resp, 0)
            }
            Err(e) => {
                let err = bridge::err_new(bridge::err_posix(), e.raw_os_error().unwrap_or(1) as i64, std::ptr::null()) as u64;
                (0, 0, err)
            }
        };
    }
    match curl_get(task) {
        Ok((body, status, mime, hdrs, final_url)) => {
            let data = bridge::data_new(&body, false) as u64;
            let eff = if final_url.is_empty() { &task.url } else { &final_url };
            let s = bridge::str_new(eff, false);
            let url = bridge::url_from_string(s, std::ptr::null());
            bridge::release(s);
            let mut keys = Vec::new();
            let mut vals = Vec::new();
            for (k, v) in &hdrs {
                keys.push(bridge::str_new(k, false));
                vals.push(bridge::str_new(v, false));
            }
            let dict = bridge::dict_from(&keys, &vals, false);
            for p in keys.into_iter().chain(vals) { bridge::release(p); }
            let resp = store_resp(url as u64, mime, body.len() as i64, status, dict as u64);
            (data, resp, 0)
        }
        Err(msg) => {
            let info_s = bridge::str_new(&msg, false);
            let info = bridge::dict_from(&[bridge::err_key_desc()], &[info_s], false);
            bridge::release(info_s);
            let err = bridge::err_new(bridge::err_cocoa(), -1, info) as u64;
            bridge::release(info);
            (0, 0, err)
        }
    }
}

#[repr(C)]
struct CurlWsFrame {
    age: i32,
    flags: i32,
    offset: i64,
    bytesleft: i64,
    len: usize,
}

#[link(name = "libcurl.so.4", kind = "dylib", modifiers = "+verbatim")]
extern "C" {
    fn curl_global_init(flags: i64) -> i32;
    fn curl_easy_init() -> *mut u8;
    fn curl_easy_setopt(h: *mut u8, opt: i32, ...) -> i32;
    fn curl_easy_perform(h: *mut u8) -> i32;
    fn curl_easy_cleanup(h: *mut u8);
    fn curl_easy_getinfo(h: *mut u8, info: i32, ...) -> i32;
    fn curl_slist_append(list: *mut u8, s: *const i8) -> *mut u8;
    fn curl_slist_free_all(list: *mut u8);
    fn curl_ws_send(h: *mut u8, buf: *const u8, buflen: usize, sent: *mut usize, fragsize: i64, flags: u32) -> i32;
    fn curl_ws_recv(h: *mut u8, buf: *mut u8, buflen: usize, recv: *mut usize, meta: *mut *const CurlWsFrame) -> i32;
}

const CURLOPT_URL: i32 = 10002;
const CURLOPT_CONNECT_ONLY: i32 = 141;
const CURLINFO_ACTIVESOCKET: i32 = 0x500000 + 44;
const CURLE_AGAIN: i32 = 81;
const CURLWS_TEXT: u32 = 1 << 0;
const CURLWS_BINARY: u32 = 1 << 1;
const CURLWS_CONT: u32 = 1 << 2;
const CURLWS_CLOSE: u32 = 1 << 3;
const CURLWS_PING: u32 = 1 << 4;
const CURLWS_PONG: u32 = 1 << 6;
const CURLOPT_WRITEFUNCTION: i32 = 20011;
const CURLOPT_WRITEDATA: i32 = 10001;
const CURLOPT_HEADERFUNCTION: i32 = 20079;
const CURLOPT_HEADERDATA: i32 = 10029;
const CURLOPT_HTTPHEADER: i32 = 10023;
const CURLOPT_CUSTOMREQUEST: i32 = 10036;
const CURLOPT_POST: i32 = 47;
const CURLOPT_NOBODY: i32 = 44;
const CURLOPT_POSTFIELDS: i32 = 10015;
const CURLOPT_POSTFIELDSIZE: i32 = 60;
const CURLOPT_FOLLOWLOCATION: i32 = 52;
const CURLOPT_USERAGENT: i32 = 10018;
const CURLOPT_ACCEPT_ENCODING: i32 = 10102;
const CURLOPT_SSL_VERIFYPEER: i32 = 64;
const CURLOPT_SSL_VERIFYHOST: i32 = 81;
const CURLOPT_TIMEOUT: i32 = 13;
const CURLOPT_NOSIGNAL: i32 = 99;
const CURLOPT_CA_CACHE_TIMEOUT: i32 = 327;
const CURL_GLOBAL_DEFAULT: i64 = 3;

fn ensure_curl_global_init() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| unsafe {
        let _ = curl_global_init(CURL_GLOBAL_DEFAULT);
    });
}
static CURL_TLS_INIT_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));
const CURLINFO_EFFECTIVE_URL: i32 = 0x100000 + 1;
const CURLINFO_RESPONSE_CODE: i32 = 0x200000 + 2;
const CURLINFO_CONTENT_TYPE: i32 = 0x100000 + 18;

extern "C" fn curl_write(ptr: *mut u8, size: usize, nmemb: usize, ud: *mut Vec<u8>) -> usize {
    let n = size.saturating_mul(nmemb);
    if ptr.is_null() || ud.is_null() || n == 0 { return n; }
    unsafe { (*ud).extend_from_slice(std::slice::from_raw_parts(ptr, n)); }
    n
}

fn parse_header_line(hdrs: &mut Vec<(String, String)>, line: &str) {
    let trimmed = line.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() {
        return;
    }
    // New HTTP response block (e.g. after a 3xx redirect): discard prior hop's headers.
    if trimmed.starts_with("HTTP/") {
        hdrs.clear();
        return;
    }
    if let Some((k, v)) = trimmed.split_once(':') {
        let name = k.trim();
        let val = v.trim();
        if name.is_empty() {
            return;
        }
        if let Some((_, existing)) = hdrs.iter_mut().find(|(ek, _)| ek.eq_ignore_ascii_case(name)) {
            if !existing.is_empty() {
                existing.push_str(", ");
            }
            existing.push_str(val);
        } else {
            hdrs.push((name.to_string(), val.to_string()));
        }
    }
}

extern "C" fn curl_header(ptr: *mut u8, size: usize, nmemb: usize, ud: *mut Vec<(String, String)>) -> usize {
    let n = size.saturating_mul(nmemb);
    if ptr.is_null() || ud.is_null() || n == 0 { return n; }
    let bytes = unsafe { std::slice::from_raw_parts(ptr, n) };
    let line = String::from_utf8_lossy(bytes);
    unsafe { parse_header_line(&mut *ud, &line); }
    n
}

fn curl_get(task: &Task) -> Result<(Vec<u8>, i64, String, Vec<(String, String)>, String), String> {
    ensure_curl_global_init();
    let url = CString::new(task.url.clone()).map_err(|_| "url")?;
    let method_upper = if task.method.is_empty() { "GET".to_string() } else { task.method.to_ascii_uppercase() };
    let method = CString::new(method_upper.clone()).unwrap_or_else(|_| CString::new("GET").unwrap());
    let ua = CString::new("obuntu-mac/0.1").unwrap();
    let empty_enc = CString::new("").unwrap();
    unsafe {
        let h = curl_easy_init();
        if h.is_null() { return Err("curl_easy_init failed".into()); }
        curl_easy_setopt(h, CURLOPT_NOSIGNAL, 1i64);
        curl_easy_setopt(h, CURLOPT_CA_CACHE_TIMEOUT, 0i64);
        curl_easy_setopt(h, CURLOPT_URL, url.as_ptr());
        match method_upper.as_str() {
            "GET" => {}
            "HEAD" => {
                curl_easy_setopt(h, CURLOPT_NOBODY, 1i64);
            }
            "POST" => {
                // Use CURLOPT_POST (not CUSTOMREQUEST) so HTTP 301/302/303 redirects
                // follow RFC semantics and switch to GET instead of re-POSTing.
                curl_easy_setopt(h, CURLOPT_POST, 1i64);
                if task.body.is_empty() {
                    curl_easy_setopt(h, CURLOPT_POSTFIELDSIZE, 0i64);
                }
            }
            _ => {
                curl_easy_setopt(h, CURLOPT_CUSTOMREQUEST, method.as_ptr());
            }
        }
        curl_easy_setopt(h, CURLOPT_FOLLOWLOCATION, 1i64);
        curl_easy_setopt(h, CURLOPT_ACCEPT_ENCODING, empty_enc.as_ptr());
        if !task.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("user-agent")) {
            curl_easy_setopt(h, CURLOPT_USERAGENT, ua.as_ptr());
        }
        curl_easy_setopt(h, CURLOPT_SSL_VERIFYPEER, 1i64);
        curl_easy_setopt(h, CURLOPT_SSL_VERIFYHOST, 2i64);
        curl_easy_setopt(h, CURLOPT_TIMEOUT, 30i64);
        let mut buf = Vec::<u8>::new();
        let mut resp_hdrs = Vec::<(String, String)>::new();
        curl_easy_setopt(h, CURLOPT_WRITEFUNCTION, curl_write as usize);
        curl_easy_setopt(h, CURLOPT_WRITEDATA, &mut buf as *mut Vec<u8>);
        curl_easy_setopt(h, CURLOPT_HEADERFUNCTION, curl_header as usize);
        curl_easy_setopt(h, CURLOPT_HEADERDATA, &mut resp_hdrs as *mut Vec<(String, String)>);
        if !task.body.is_empty() {
            curl_easy_setopt(h, CURLOPT_POSTFIELDS, task.body.as_ptr());
            curl_easy_setopt(h, CURLOPT_POSTFIELDSIZE, task.body.len() as i64);
        }
        let mut list: *mut u8 = std::ptr::null_mut();
        let mut owned = Vec::new();
        for (k, v) in &task.headers {
            if let Ok(line) = CString::new(format!("{k}: {v}")) {
                list = curl_slist_append(list, line.as_ptr());
                owned.push(line);
            }
        }
        if !list.is_null() { curl_easy_setopt(h, CURLOPT_HTTPHEADER, list); }
        let rc = {
            // Serialize concurrent OpenSSL 3 CA-store/handshake setup across worker threads
            // (prevents libcurl + libssl.so.3 OPENSSL_sk_value race on bursts of HTTPS requests).
            let _tls_guard = CURL_TLS_INIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            curl_easy_perform(h)
        };
        if !list.is_null() { curl_slist_free_all(list); }
        if rc != 0 {
            curl_easy_cleanup(h);
            return Err(format!("curl error {rc}"));
        }
        let mut code: i64 = 0;
        curl_easy_getinfo(h, CURLINFO_RESPONSE_CODE, &mut code as *mut i64);
        let mut ctype: *mut i8 = std::ptr::null_mut();
        curl_easy_getinfo(h, CURLINFO_CONTENT_TYPE, &mut ctype as *mut *mut i8);
        let mut eff_ptr: *mut i8 = std::ptr::null_mut();
        curl_easy_getinfo(h, CURLINFO_EFFECTIVE_URL, &mut eff_ptr as *mut *mut i8);
        let final_url = if eff_ptr.is_null() { String::new() } else { CStr::from_ptr(eff_ptr).to_string_lossy().into_owned() };
        let raw_ctype = if ctype.is_null() {
            resp_hdrs
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
                .map(|(_, v)| v.clone())
                .unwrap_or_else(|| "application/octet-stream".into())
        } else {
            CStr::from_ptr(ctype).to_string_lossy().into_owned()
        };
        let mime = raw_ctype.split(';').next().unwrap_or("application/octet-stream").trim().to_string();
        if !resp_hdrs.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) && !raw_ctype.is_empty() {
            resp_hdrs.push(("Content-Type".into(), raw_ctype));
        }
        curl_easy_cleanup(h);
        if std::env::var_os("OBUNTU_MAC_TRACE_HTTP").is_some() {
            eprintln!("obuntu-mac[http]: {} {} -> {} ({} bytes, final={})", method_upper, task.url, code, buf.len(), final_url);
        }
        Ok((buf, code, mime, resp_hdrs, final_url))
    }
}

// ---------------------------------------------------------------- NSURLSessionWebSocketTask over libcurl.so.4

#[derive(Clone)]
struct WsMsg {
    is_string: bool,
    bytes: Vec<u8>,
}
static WS_MSGS: LazyLock<Mutex<HashMap<u64, WsMsg>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

unsafe extern "C" fn ws_msg_init_data(this: u64, _: u64, data: u64) -> u64 {
    let bytes = bridge::data_bytes(data as _).unwrap_or_default();
    WS_MSGS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, WsMsg { is_string: false, bytes });
    this
}
unsafe extern "C" fn ws_msg_init_str(this: u64, _: u64, s: u64) -> u64 {
    let bytes = text(s).into_bytes();
    WS_MSGS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, WsMsg { is_string: true, bytes });
    this
}
unsafe extern "C" fn ws_msg_type(this: u64, _: u64) -> i64 {
    // NSURLSessionWebSocketMessageTypeData = 0, NSURLSessionWebSocketMessageTypeString = 1
    WS_MSGS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|m| if m.is_string { 1 } else { 0 }).unwrap_or(0)
}
unsafe extern "C" fn ws_msg_data(this: u64, _: u64) -> u64 {
    let g = WS_MSGS.lock().unwrap_or_else(|e| e.into_inner());
    match g.get(&this) {
        Some(m) if !m.is_string => autorelease(bridge::data_new(&m.bytes, false) as u64),
        _ => 0,
    }
}
unsafe extern "C" fn ws_msg_str(this: u64, _: u64) -> u64 {
    let g = WS_MSGS.lock().unwrap_or_else(|e| e.into_inner());
    match g.get(&this) {
        Some(m) if m.is_string => ns(&String::from_utf8_lossy(&m.bytes)),
        _ => 0,
    }
}

enum WsOut {
    Send { is_string: bool, bytes: Vec<u8>, block: u64 },
    Ping { block: u64 },
    Close { code: u16, reason: Vec<u8> },
}

struct WsTaskState {
    session: u64,
    url: String,
    headers: Vec<(String, String)>,
    max_msg_size: i64,
    close_code: i64,
    close_reason: Vec<u8>,
    started: bool,
    closed: bool,
    out_q: std::collections::VecDeque<WsOut>,
    recv_q: std::collections::VecDeque<u64>,
    in_msgs: std::collections::VecDeque<(bool, Vec<u8>)>,
    pong_q: std::collections::VecDeque<u64>,
}
static WS_TASKS: LazyLock<Mutex<HashMap<u64, std::sync::Arc<Mutex<WsTaskState>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn ws_url_normalize(u: &str) -> String {
    if let Some(rest) = u.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = u.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        u.to_string()
    }
}

fn ws_create_task(sess: u64, req: u64, url_str: String, mut headers: Vec<(String, String)>, protos: u64) -> u64 {
    if protos != 0 {
        let n = bridge::arr_count(protos as _);
        let mut plist = Vec::new();
        for i in 0..n {
            let s = text(bridge::arr_get(protos as _, i) as u64);
            if !s.is_empty() { plist.push(s); }
        }
        if !plist.is_empty() {
            headers.push(("Sec-WebSocket-Protocol".into(), plist.join(", ")));
        }
    }
    if req != 0 { objc::retain_object(req); }
    let obj = unsafe { objc::msg_send(class("NSURLSessionWebSocketTask"), "new", &[]) };
    let norm = ws_url_normalize(&url_str);
    TASKS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, Task {
        session: sess, url: norm.clone(), method: "GET".into(), headers: headers.clone(), body: Vec::new(),
        block: 0, state: 0, error: 0, req, resp: 0, desc: 0, prio: 0.5, is_download: false, is_upload: false,
    });
    let st = std::sync::Arc::new(Mutex::new(WsTaskState {
        session: sess,
        url: norm,
        headers,
        max_msg_size: 1024 * 1024,
        close_code: 0,
        close_reason: Vec::new(),
        started: false,
        closed: false,
        out_q: std::collections::VecDeque::new(),
        recv_q: std::collections::VecDeque::new(),
        in_msgs: std::collections::VecDeque::new(),
        pong_q: std::collections::VecDeque::new(),
    }));
    WS_TASKS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, st);
    autorelease(obj)
}

unsafe extern "C" fn sess_ws_url(this: u64, _: u64, url: u64) -> u64 {
    let req = new_req(url);
    let abs = if url == 0 { String::new() } else { text(bridge::url_string(url as _) as u64) };
    let t = ws_create_task(this, req, abs, Vec::new(), 0);
    release_msg(req);
    t
}
unsafe extern "C" fn sess_ws_url_protos(this: u64, _: u64, url: u64, protos: u64) -> u64 {
    let req = new_req(url);
    let abs = if url == 0 { String::new() } else { text(bridge::url_string(url as _) as u64) };
    let t = ws_create_task(this, req, abs, Vec::new(), protos);
    release_msg(req);
    t
}
unsafe extern "C" fn sess_ws_req(this: u64, _: u64, req: u64) -> u64 {
    let (url, headers) = {
        let g = REQS.lock().unwrap_or_else(|e| e.into_inner());
        match g.get(&req) {
            Some(r) => {
                let abs = if r.url == 0 { String::new() } else { text(bridge::url_string(r.url as _) as u64) };
                (abs, headers_of(r.headers))
            }
            None => (text(req), Vec::new()),
        }
    };
    ws_create_task(this, req, url, headers, 0)
}

fn ws_make_err(code: i64, msg: &str) -> u64 {
    let info_s = bridge::str_new(msg, false);
    let info = bridge::dict_from(&[bridge::err_key_desc()], &[info_s], false);
    bridge::release(info_s);
    let err = bridge::err_new(bridge::err_cocoa(), code, info) as u64;
    bridge::release(info);
    err
}

fn ws_deliver_msg(blk: u64, is_string: bool, bytes: Vec<u8>) {
    if blk == 0 { return; }
    let msg = unsafe { objc::msg_send(class("NSURLSessionWebSocketMessage"), "new", &[]) };
    WS_MSGS.lock().unwrap_or_else(|e| e.into_inner()).insert(msg, WsMsg { is_string, bytes });
    crate::frameworks::blocks::invoke_args(blk as *mut u8, &[msg, 0]);
    crate::frameworks::blocks::release(blk as *mut u8);
    release_msg(msg);
}

unsafe extern "C" fn ws_task_send(this: u64, _: u64, msg: u64, block: u64) {
    let copied = if block != 0 { crate::frameworks::blocks::copy(block as *const u8) as u64 } else { 0 };
    let m = WS_MSGS.lock().unwrap_or_else(|e| e.into_inner()).get(&msg).cloned();
    let Some(st) = WS_TASKS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).cloned() else {
        if copied != 0 {
            let e = ws_make_err(-1005, "WebSocket task invalid");
            crate::frameworks::blocks::invoke_args(copied as *mut u8, &[e]);
            crate::frameworks::blocks::release(copied as *mut u8);
            release_msg(e);
        }
        return;
    };
    let (is_string, bytes) = m.map(|x| (x.is_string, x.bytes)).unwrap_or((false, Vec::new()));
    let mut g = st.lock().unwrap_or_else(|e| e.into_inner());
    if g.closed {
        drop(g);
        if copied != 0 {
            let e = ws_make_err(-1005, "WebSocket closed");
            crate::frameworks::blocks::invoke_args(copied as *mut u8, &[e]);
            crate::frameworks::blocks::release(copied as *mut u8);
            release_msg(e);
        }
        return;
    }
    g.out_q.push_back(WsOut::Send { is_string, bytes, block: copied });
}

unsafe extern "C" fn ws_task_recv(this: u64, _: u64, block: u64) {
    if block == 0 { return; }
    let copied = crate::frameworks::blocks::copy(block as *const u8) as u64;
    let Some(st) = WS_TASKS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).cloned() else {
        let e = ws_make_err(-1005, "WebSocket task invalid");
        crate::frameworks::blocks::invoke_args(copied as *mut u8, &[0, e]);
        crate::frameworks::blocks::release(copied as *mut u8);
        release_msg(e);
        return;
    };
    let mut g = st.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((is_string, bytes)) = g.in_msgs.pop_front() {
        drop(g);
        ws_deliver_msg(copied, is_string, bytes);
        return;
    }
    if g.closed {
        drop(g);
        let e = ws_make_err(-1005, "WebSocket closed");
        crate::frameworks::blocks::invoke_args(copied as *mut u8, &[0, e]);
        crate::frameworks::blocks::release(copied as *mut u8);
        release_msg(e);
        return;
    }
    g.recv_q.push_back(copied);
}

unsafe extern "C" fn ws_task_ping(this: u64, _: u64, block: u64) {
    let copied = if block != 0 { crate::frameworks::blocks::copy(block as *const u8) as u64 } else { 0 };
    if let Some(st) = WS_TASKS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).cloned() {
        let mut g = st.lock().unwrap_or_else(|e| e.into_inner());
        if !g.closed {
            g.out_q.push_back(WsOut::Ping { block: copied });
            return;
        }
    }
    if copied != 0 {
        let e = ws_make_err(-1005, "WebSocket closed");
        crate::frameworks::blocks::invoke_args(copied as *mut u8, &[e]);
        crate::frameworks::blocks::release(copied as *mut u8);
        release_msg(e);
    }
}

unsafe extern "C" fn ws_task_cancel(this: u64, _: u64) {
    ws_task_cancel_code(this, 0, 1000, 0);
}
unsafe extern "C" fn ws_task_cancel_code(this: u64, _: u64, code: i64, reason: u64) {
    if let Some(t) = TASKS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { t.state = 2; }
    if let Some(st) = WS_TASKS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).cloned() {
        let rb = if reason != 0 { bridge::data_bytes(reason as _).unwrap_or_default() } else { Vec::new() };
        let mut g = st.lock().unwrap_or_else(|e| e.into_inner());
        g.close_code = code;
        g.close_reason = rb.clone();
        g.out_q.push_back(WsOut::Close { code: code.clamp(1000, 4999) as u16, reason: rb });
        g.closed = true;
    }
}
unsafe extern "C" fn ws_task_get_max(this: u64, _: u64) -> i64 {
    WS_TASKS.lock().unwrap_or_else(|e| e.into_inner()).get(&this)
        .map(|s| s.lock().unwrap_or_else(|e| e.into_inner()).max_msg_size)
        .unwrap_or(1024 * 1024)
}
unsafe extern "C" fn ws_task_set_max(this: u64, _: u64, n: i64) {
    if let Some(st) = WS_TASKS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).cloned() {
        st.lock().unwrap_or_else(|e| e.into_inner()).max_msg_size = n.max(0);
    }
}
unsafe extern "C" fn ws_task_close_code(this: u64, _: u64) -> i64 {
    WS_TASKS.lock().unwrap_or_else(|e| e.into_inner()).get(&this)
        .map(|s| s.lock().unwrap_or_else(|e| e.into_inner()).close_code)
        .unwrap_or(0)
}
unsafe extern "C" fn ws_task_close_reason(this: u64, _: u64) -> u64 {
    let rb = WS_TASKS.lock().unwrap_or_else(|e| e.into_inner()).get(&this)
        .map(|s| s.lock().unwrap_or_else(|e| e.into_inner()).close_reason.clone())
        .unwrap_or_default();
    if rb.is_empty() { 0 } else { autorelease(bridge::data_new(&rb, false) as u64) }
}

unsafe extern "C" fn ws_task_resume(this: u64, _: u64) {
    let Some(st) = WS_TASKS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).cloned() else { return };
    {
        let mut g = st.lock().unwrap_or_else(|e| e.into_inner());
        if g.started { return; }
        g.started = true;
    }
    if let Some(t) = TASKS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { t.state = 0; }
    let task_id = this;
    objc::retain_object(task_id);
    std::thread::spawn(move || {
        crate::frameworks::tsd::ensure();
        let pool = crate::frameworks::objc::pool_push_token();
        ws_worker(task_id, st);
        crate::frameworks::objc::pool_pop_token(pool);
        objc::release_object(task_id);
    });
}

fn ws_worker(task_id: u64, st: std::sync::Arc<Mutex<WsTaskState>>) {
    let (sess, url_str, headers) = {
        let g = st.lock().unwrap_or_else(|e| e.into_inner());
        (g.session, g.url.clone(), g.headers.clone())
    };
    if sess != 0 {
        objc::retain_object(sess);
    }
    ws_worker_inner(task_id, sess, url_str, headers, st);
    if sess != 0 {
        objc::release_object(sess);
    }
}

fn ws_worker_inner(task_id: u64, sess: u64, url_str: String, headers: Vec<(String, String)>, st: std::sync::Arc<Mutex<WsTaskState>>) {
    ensure_curl_global_init();
    let h = unsafe { curl_easy_init() };
    if h.is_null() {
        ws_fail_all(task_id, sess, &st, -1001, "curl_easy_init failed");
        return;
    }
    unsafe {
        curl_easy_setopt(h, CURLOPT_NOSIGNAL, 1i64);
        curl_easy_setopt(h, CURLOPT_CA_CACHE_TIMEOUT, 0i64);
    }
    let Ok(c_url) = CString::new(url_str.clone()) else {
        unsafe { curl_easy_cleanup(h) };
        ws_fail_all(task_id, sess, &st, -1000, "invalid websocket URL");
        return;
    };
    let ua = CString::new("obuntu-mac/0.1").unwrap();
    unsafe {
        curl_easy_setopt(h, CURLOPT_URL, c_url.as_ptr());
        curl_easy_setopt(h, CURLOPT_CONNECT_ONLY, 2i64);
        curl_easy_setopt(h, CURLOPT_USERAGENT, ua.as_ptr());
        curl_easy_setopt(h, CURLOPT_SSL_VERIFYPEER, 1i64);
        curl_easy_setopt(h, CURLOPT_SSL_VERIFYHOST, 2i64);
        curl_easy_setopt(h, CURLOPT_TIMEOUT, 30i64);
    }
    let mut list: *mut u8 = std::ptr::null_mut();
    let mut owned = Vec::new();
    for (k, v) in &headers {
        if let Ok(line) = CString::new(format!("{k}: {v}")) {
            list = unsafe { curl_slist_append(list, line.as_ptr()) };
            owned.push(line);
        }
    }
    if !list.is_null() {
        unsafe { curl_easy_setopt(h, CURLOPT_HTTPHEADER, list) };
    }
    let rc = {
        let _tls_guard = CURL_TLS_INIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        unsafe { curl_easy_perform(h) }
    };
    if !list.is_null() {
        unsafe { curl_slist_free_all(list) };
    }
    if rc != 0 {
        unsafe { curl_easy_cleanup(h) };
        ws_fail_all(task_id, sess, &st, -1004, &format!("WebSocket connect failed (curl {rc})"));
        return;
    }
    // Remove connection timeout once connected
    unsafe { curl_easy_setopt(h, CURLOPT_TIMEOUT, 0i64) };

    // Notify delegate: URLSession:webSocketTask:didOpenWithProtocol:
    let delegate = retain_session_delegate(sess);
    if delegate != 0 {
        let sel = objc::selector("URLSession:webSocketTask:didOpenWithProtocol:");
        if (unsafe { objc::msg_send(delegate, "respondsToSelector:", &[sel]) } & 0xff) != 0 {
            unsafe { objc::msg_send(delegate, "URLSession:webSocketTask:didOpenWithProtocol:", &[sess, task_id, 0]) };
        }
        objc::release_object(delegate);
    }

    let mut sock: i32 = -1;
    unsafe { curl_easy_getinfo(h, CURLINFO_ACTIVESOCKET, &mut sock as *mut i32) };

    let mut frag_buf = Vec::<u8>::new();
    let mut frag_is_text = false;
    let mut chunk = vec![0u8; 65536];

    loop {
        // 1) Drain outgoing queue
        let outs: Vec<WsOut> = {
            let mut g = st.lock().unwrap_or_else(|e| e.into_inner());
            g.out_q.drain(..).collect()
        };
        let mut should_exit = false;
        for out in outs {
            match out {
                WsOut::Send { is_string, bytes, block } => {
                    let flags = if is_string { CURLWS_TEXT } else { CURLWS_BINARY };
                    let mut total = 0usize;
                    let mut send_err: i32 = 0;
                    while total < bytes.len() || (bytes.is_empty() && total == 0) {
                        let mut sent = 0usize;
                        let r = unsafe {
                            curl_ws_send(h, bytes.as_ptr().add(total), bytes.len() - total, &mut sent, 0, flags)
                        };
                        if r == CURLE_AGAIN {
                            std::thread::sleep(std::time::Duration::from_millis(5));
                            continue;
                        }
                        if r != 0 {
                            send_err = r;
                            break;
                        }
                        total += sent;
                        if bytes.is_empty() { break; }
                    }
                    if block != 0 {
                        if send_err == 0 {
                            crate::frameworks::blocks::invoke_args(block as *mut u8, &[0]);
                        } else {
                            let e = ws_make_err(-1005, &format!("WebSocket send error {send_err}"));
                            crate::frameworks::blocks::invoke_args(block as *mut u8, &[e]);
                            release_msg(e);
                        }
                        crate::frameworks::blocks::release(block as *mut u8);
                    }
                    if send_err != 0 {
                        should_exit = true;
                        break;
                    }
                }
                WsOut::Ping { block } => {
                    let mut sent = 0usize;
                    let r = unsafe { curl_ws_send(h, std::ptr::null(), 0, &mut sent, 0, CURLWS_PING) };
                    if r == 0 {
                        if block != 0 {
                            st.lock().unwrap_or_else(|e| e.into_inner()).pong_q.push_back(block);
                        }
                    } else if block != 0 {
                        let e = ws_make_err(-1005, &format!("WebSocket ping error {r}"));
                        crate::frameworks::blocks::invoke_args(block as *mut u8, &[e]);
                        crate::frameworks::blocks::release(block as *mut u8);
                        release_msg(e);
                    }
                }
                WsOut::Close { code, reason } => {
                    let mut payload = Vec::with_capacity(2 + reason.len());
                    payload.extend_from_slice(&code.to_be_bytes());
                    payload.extend_from_slice(&reason);
                    let mut sent = 0usize;
                    let _ = unsafe { curl_ws_send(h, payload.as_ptr(), payload.len(), &mut sent, 0, CURLWS_CLOSE) };
                    should_exit = true;
                    break;
                }
            }
        }
        if should_exit || st.lock().unwrap_or_else(|e| e.into_inner()).closed {
            break;
        }

        // 2) Try receiving frames
        let mut got_any = false;
        loop {
            let mut nread = 0usize;
            let mut meta: *const CurlWsFrame = std::ptr::null();
            let r = unsafe { curl_ws_recv(h, chunk.as_mut_ptr(), chunk.len(), &mut nread, &mut meta) };
            if r == CURLE_AGAIN {
                break;
            }
            if r != 0 {
                should_exit = true;
                break;
            }
            got_any = true;
            let (flags, bytesleft) = if !meta.is_null() {
                unsafe { ((*meta).flags as u32, (*meta).bytesleft) }
            } else {
                (CURLWS_BINARY, 0)
            };
            if flags & CURLWS_PING != 0 {
                let mut sent = 0usize;
                let _ = unsafe { curl_ws_send(h, chunk.as_ptr(), nread, &mut sent, 0, CURLWS_PONG) };
                continue;
            }
            if flags & CURLWS_PONG != 0 {
                let pblk = st.lock().unwrap_or_else(|e| e.into_inner()).pong_q.pop_front();
                if let Some(b) = pblk {
                    crate::frameworks::blocks::invoke_args(b as *mut u8, &[0]);
                    crate::frameworks::blocks::release(b as *mut u8);
                }
                continue;
            }
            if flags & CURLWS_CLOSE != 0 {
                let (code, reason) = if nread >= 2 {
                    (u16::from_be_bytes([chunk[0], chunk[1]]) as i64, chunk[2..nread].to_vec())
                } else {
                    (1000, Vec::new())
                };
                {
                    let mut g = st.lock().unwrap_or_else(|e| e.into_inner());
                    g.close_code = code;
                    g.close_reason = reason.clone();
                    g.closed = true;
                }
                let delegate = retain_session_delegate(sess);
                if delegate != 0 {
                    let sel = objc::selector("URLSession:webSocketTask:didCloseWithCode:reason:");
                    if (unsafe { objc::msg_send(delegate, "respondsToSelector:", &[sel]) } & 0xff) != 0 {
                        let rdata = if reason.is_empty() { 0 } else { bridge::data_new(&reason, false) as u64 };
                        unsafe { objc::msg_send(delegate, "URLSession:webSocketTask:didCloseWithCode:reason:", &[sess, task_id, code as u64, rdata]) };
                        if rdata != 0 { release_msg(rdata); }
                    }
                    objc::release_object(delegate);
                }
                should_exit = true;
                break;
            }
            if flags & CURLWS_TEXT != 0 {
                frag_is_text = true;
            } else if flags & CURLWS_BINARY != 0 {
                frag_is_text = false;
            }
            frag_buf.extend_from_slice(&chunk[..nread]);
            if bytesleft == 0 && (flags & CURLWS_CONT == 0) {
                let payload = std::mem::take(&mut frag_buf);
                let is_str = frag_is_text;
                let waiter = {
                    let mut g = st.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(b) = g.recv_q.pop_front() {
                        Some(b)
                    } else {
                        g.in_msgs.push_back((is_str, payload.clone()));
                        None
                    }
                };
                if let Some(b) = waiter {
                    ws_deliver_msg(b, is_str, payload);
                }
            }
        }
        if should_exit {
            break;
        }
        if !got_any {
            if sock >= 0 {
                #[repr(C)]
                struct PollFd { fd: i32, events: i16, revents: i16 }
                extern "C" { fn poll(fds: *mut PollFd, nfds: usize, timeout: i32) -> i32; }
                let mut pfd = PollFd { fd: sock, events: 1 /* POLLIN */, revents: 0 };
                let _ = unsafe { poll(&mut pfd, 1, 25) };
            } else {
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
        }
    }

    unsafe { curl_easy_cleanup(h) };
    ws_fail_all(task_id, sess, &st, -1005, "WebSocket closed");
}

fn ws_fail_all(task_id: u64, sess: u64, st: &std::sync::Arc<Mutex<WsTaskState>>, code: i64, msg: &str) {
    let (recvs, pongs, outs) = {
        let mut g = st.lock().unwrap_or_else(|e| e.into_inner());
        g.closed = true;
        (
            g.recv_q.drain(..).collect::<Vec<_>>(),
            g.pong_q.drain(..).collect::<Vec<_>>(),
            g.out_q.drain(..).collect::<Vec<_>>(),
        )
    };
    let err = ws_make_err(code, msg);
    if let Some(t) = TASKS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&task_id) {
        t.state = 3;
        t.error = err;
    }
    for b in recvs {
        crate::frameworks::blocks::invoke_args(b as *mut u8, &[0, err]);
        crate::frameworks::blocks::release(b as *mut u8);
    }
    for b in pongs {
        crate::frameworks::blocks::invoke_args(b as *mut u8, &[err]);
        crate::frameworks::blocks::release(b as *mut u8);
    }
    for o in outs {
        let b = match o { WsOut::Send { block, .. } | WsOut::Ping { block } => block, WsOut::Close { .. } => 0 };
        if b != 0 {
            crate::frameworks::blocks::invoke_args(b as *mut u8, &[err]);
            crate::frameworks::blocks::release(b as *mut u8);
        }
    }
    let delegate = retain_session_delegate(sess);
    if delegate != 0 {
        let sel = objc::selector("URLSession:task:didCompleteWithError:");
        if (unsafe { objc::msg_send(delegate, "respondsToSelector:", &[sel]) } & 0xff) != 0 {
            unsafe { objc::msg_send(delegate, "URLSession:task:didCompleteWithError:", &[sess, task_id, err]) };
        }
        objc::release_object(delegate);
    }
}

#[cfg(test)]
mod url_header_tests {
    use super::*;

    #[test]
    fn curl_response_headers_reset_across_redirects_and_capture_content_type() {
        let mut hdrs = Vec::new();
        parse_header_line(&mut hdrs, "HTTP/1.1 302 Found\r\n");
        parse_header_line(&mut hdrs, "Location: https://login.microsoftonline.com/token\r\n");
        parse_header_line(&mut hdrs, "Content-Type: text/html\r\n");
        parse_header_line(&mut hdrs, "\r\n");
        parse_header_line(&mut hdrs, "HTTP/2 200 \r\n");
        parse_header_line(&mut hdrs, "content-type: application/json; charset=utf-8\r\n");
        parse_header_line(&mut hdrs, "x-ms-request-id: abc-123\r\n");
        parse_header_line(&mut hdrs, "Set-Cookie: a=1\r\n");
        parse_header_line(&mut hdrs, "Set-Cookie: b=2\r\n");
        assert_eq!(hdrs.len(), 3);
        assert_eq!(hdrs[0], ("content-type".into(), "application/json; charset=utf-8".into()));
        assert_eq!(hdrs[1], ("x-ms-request-id".into(), "abc-123".into()));
        assert_eq!(hdrs[2], ("Set-Cookie".into(), "a=1, b=2".into()));
    }

    #[test]
    fn url_session_strongly_retains_delegate_until_invalidate() {
        crate::frameworks::foundation::ensure();
        unsafe {
            let del = objc::msg_send(class("NSObject"), "new", &[]);
            assert_ne!(del, 0);
            let cfg = objc::msg_send(class("NSURLSessionConfiguration"), "defaultSessionConfiguration", &[]);
            let sess = objc::msg_send(
                class("NSURLSession"),
                "sessionWithConfiguration:delegate:delegateQueue:",
                &[cfg, del, 0],
            );
            assert_ne!(sess, 0);
            // Caller releases its own reference; session must keep delegate alive (preventing CrZombie crash).
            objc::release_object(del);
            let live_del = retain_session_delegate(sess);
            assert_eq!(live_del, del);
            assert_eq!(objc::msg_send(live_del, "class", &[]), class("NSObject"));
            assert!(objc::msg_send(live_del, "retainCount", &[]) >= 2);
            objc::release_object(live_del);
            // invalidateAndCancel clears and releases the session's strong reference.
            objc::msg_send(sess, "invalidateAndCancel", &[]);
            assert_eq!(retain_session_delegate(sess), 0);
        }
    }
}

