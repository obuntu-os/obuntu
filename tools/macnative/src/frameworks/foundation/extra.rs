//! More Foundation types imported by real apps: formatters, streams, tasks, progress, URLs.

use super::super::corefoundation::cf::bridge;
use super::super::objc;
use super::support::*;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

pub fn register() {
    let nso = objc::nsobject();
    objc::add_method(nso, "valueForKey:", value_for_key as u64, "@@:@", false);
    objc::add_method(nso, "setValue:forKey:", set_value_for_key as u64, "v@:@@", false);
    objc::add_method(nso, "valueForKeyPath:", value_for_key_path as u64, "@@:@", false);
    objc::add_method(nso, "setValue:forKeyPath:", set_value_for_key_path as u64, "v@:@@", false);
    objc::add_method(nso, "valueForUndefinedKey:", value_for_undefined_key as u64, "@@:@", false);
    objc::add_method(nso, "setValue:forUndefinedKey:", set_value_for_undefined_key as u64, "v@:@@", false);
    objc::add_method(nso, "setNilValueForKey:", set_nil_value_for_key as u64, "v@:@", false);
    objc::add_method(nso, "addObserver:forKeyPath:options:context:", kvo_add_observer as u64, "v@:@@Q^v", false);
    objc::add_method(nso, "removeObserver:forKeyPath:", kvo_remove_observer as u64, "v@:@@", false);
    objc::add_method(nso, "removeObserver:forKeyPath:context:", kvo_remove_observer_ctx as u64, "v@:@@^v", false);
    objc::add_method(nso, "willChangeValueForKey:", kvo_will_change as u64, "v@:@", false);
    objc::add_method(nso, "didChangeValueForKey:", kvo_did_change as u64, "v@:@", false);
    objc::add_method(nso, "observeValueForKeyPath:ofObject:change:context:", kvo_observe_default as u64, "v@:@@@^v", false);
    objc::add_method(nso, "automaticallyNotifiesObserversForKey:", kvo_auto_notify as u64, "B@:@", true);
    objc::add_method(nso, "classForCoder", obj_class_for_coder as u64, "#@:", false);
    objc::add_method(nso, "classForCoder", cls_class_for_coder as u64, "#@:", true);
    objc::add_method(nso, "classForKeyedArchiver", obj_class_for_coder as u64, "#@:", false);
    objc::add_method(nso, "classForKeyedArchiver", cls_class_for_coder as u64, "#@:", true);
    objc::add_method(nso, "classForArchiver", obj_class_for_coder as u64, "#@:", false);
    objc::add_method(nso, "classForArchiver", cls_class_for_coder as u64, "#@:", true);
    objc::add_method(nso, "classForKeyedUnarchiver", cls_class_for_coder as u64, "#@:", true);
    objc::add_method(nso, "replacementObjectForCoder:", obj_self_arg as u64, "@@:@", false);
    objc::add_method(nso, "replacementObjectForKeyedArchiver:", obj_self_arg as u64, "@@:@", false);
    objc::add_method(nso, "awakeAfterUsingCoder:", obj_self_arg as u64, "@@:@", false);
    let _ = Class::new("NSNetServiceBrowser", "NSObject")
        .inst("init", nsb_init as *const (), "@@:")
        .inst("setDelegate:", nsb_set_del as *const (), "v@:@")
        .inst("delegate", nsb_del as *const (), "@@:")
        .inst("includesPeerToPeer", nsb_get_p2p as *const (), "B@:")
        .inst("setIncludesPeerToPeer:", nsb_set_p2p as *const (), "v@:B")
        .inst("searchForBrowsableDomains", nsb_search_domains as *const (), "v@:")
        .inst("searchForRegistrationDomains", nsb_search_domains as *const (), "v@:")
        .inst("searchForServicesOfType:inDomain:", nsb_search as *const (), "v@:@@")
        .inst("stop", nsb_stop as *const (), "v@:")
        .inst("scheduleInRunLoop:forMode:", conn_nop2 as *const (), "v@:@@")
        .inst("removeFromRunLoop:forMode:", conn_nop2 as *const (), "v@:@@");
    let _ = Class::new("NSNetService", "NSObject")
        .meta("dictionaryFromTXTRecordData:", ns_txt_dict as *const (), "@@:@")
        .meta("dataFromTXTRecordDictionary:", ns_txt_data as *const (), "@@:@")
        .inst("initWithDomain:type:name:port:", ns_init_port as *const (), "@@:@@@i")
        .inst("initWithDomain:type:name:", ns_init as *const (), "@@:@@@")
        .inst("setDelegate:", ns_set_del as *const (), "v@:@")
        .inst("delegate", ns_del as *const (), "@@:")
        .inst("includesPeerToPeer", ns_get_p2p as *const (), "B@:")
        .inst("setIncludesPeerToPeer:", ns_set_p2p as *const (), "v@:B")
        .inst("name", ns_name as *const (), "@@:")
        .inst("type", ns_type as *const (), "@@:")
        .inst("domain", ns_domain as *const (), "@@:")
        .inst("hostName", ns_host as *const (), "@@:")
        .inst("port", ns_port as *const (), "q@:")
        .inst("addresses", ns_addrs as *const (), "@@:")
        .inst("TXTRecordData", ns_get_txt as *const (), "@@:")
        .inst("setTXTRecordData:", ns_set_txt as *const (), "B@:@")
        .inst("publish", ns_publish as *const (), "v@:")
        .inst("publishWithOptions:", ns_publish_opts as *const (), "v@:Q")
        .inst("resolve", ns_resolve as *const (), "v@:")
        .inst("resolveWithTimeout:", ns_resolve_to as *const (), "v@:d")
        .inst("stop", ns_stop as *const (), "v@:")
        .inst("startMonitoring", conn_nop0 as *const (), "v@:")
        .inst("stopMonitoring", conn_nop0 as *const (), "v@:")
        .inst("scheduleInRunLoop:forMode:", conn_nop2 as *const (), "v@:@@")
        .inst("removeFromRunLoop:forMode:", conn_nop2 as *const (), "v@:@@")
        .inst("getInputStream:outputStream:", ns_get_streams as *const (), "B@:^@^@");
    let _ = Class::new("NSConnection", "NSObject")
        .meta("defaultConnection", conn_default as *const (), "@@:")
        .meta("serviceConnectionWithName:rootObject:", conn_service as *const (), "@@:@@")
        .meta("connectionWithReceivePort:sendPort:", conn_ports as *const (), "@@:@@")
        .meta("rootProxyForConnectionWithRegisteredName:host:", conn_nil2 as *const (), "@@:@@")
        .meta("connectionWithRegisteredName:host:", conn_nil2 as *const (), "@@:@@")
        .inst("init", conn_init as *const (), "@@:")
        .inst("initWithReceivePort:sendPort:", conn_init2 as *const (), "@@:@@")
        .inst("setRootObject:", conn_set_root as *const (), "v@:@")
        .inst("rootObject", conn_root as *const (), "@@:")
        .inst("registerName:", conn_reg_name as *const (), "B@:@")
        .inst("setIndependentConversationQueueing:", conn_nop1 as *const (), "v@:B")
        .inst("independentConversationQueueing", conn_no as *const (), "B@:")
        .inst("setDelegate:", conn_nop1 as *const (), "v@:@")
        .inst("delegate", conn_nil0 as *const (), "@@:")
        .inst("setRequestTimeout:", conn_nop_f64 as *const (), "v@:d")
        .inst("requestTimeout", conn_zero_f64 as *const (), "d@:")
        .inst("setReplyTimeout:", conn_nop_f64 as *const (), "v@:d")
        .inst("replyTimeout", conn_zero_f64 as *const (), "d@:")
        .inst("addRunLoop:", conn_nop1 as *const (), "v@:@")
        .inst("removeRunLoop:", conn_nop1 as *const (), "v@:@")
        .inst("runInNewThread", conn_nop0 as *const (), "v@:")
        .inst("invalidate", conn_nop0 as *const (), "v@:")
        .inst("isValid", conn_yes as *const (), "B@:")
        .inst("rootProxy", conn_nil0 as *const (), "@@:")
        .inst("receivePort", conn_nil0 as *const (), "@@:")
        .inst("sendPort", conn_nil0 as *const (), "@@:");
    let _ = Class::new("NSDecimalNumber", "NSNumber")
        .meta("decimalNumberWithString:", dec_str as *const (), "@@:@")
        .meta("decimalNumberWithString:locale:", dec_str_loc as *const (), "@@:@@")
        .meta("decimalNumberWithMantissa:exponent:isNegative:", dec_man as *const (), "@@:QqB")
        .meta("zero", dec_zero as *const (), "@@:")
        .meta("one", dec_one as *const (), "@@:")
        .meta("notANumber", dec_nan as *const (), "@@:")
        .meta("minimumDecimalNumber", dec_min as *const (), "@@:")
        .meta("maximumDecimalNumber", dec_max as *const (), "@@:")
        .inst("stringValue", dec_string as *const (), "@@:")
        .inst("doubleValue", dec_double as *const (), "d@:")
        .inst("decimalNumberByAdding:", dec_add as *const (), "@@:@")
        .inst("decimalNumberBySubtracting:", dec_sub as *const (), "@@:@")
        .inst("decimalNumberByMultiplyingBy:", dec_mul as *const (), "@@:@")
        .inst("decimalNumberByDividingBy:", dec_div as *const (), "@@:@")
        .inst("decimalNumberByRaisingToPower:", dec_pow as *const (), "@@:Q");
    let _ = Class::new("NSNumberFormatter", "NSObject")
        .inst("init", fmt_init as *const (), "@@:")
        .inst("setNumberStyle:", fmt_style as *const (), "v@:q")
        .inst("numberStyle", fmt_style_get as *const (), "q@:")
        .inst("setFormat:", fmt_set as *const (), "v@:@")
        .inst("stringFromNumber:", fmt_from_num as *const (), "@@:@")
        .inst("numberFromString:", fmt_from_str as *const (), "@@:@");
    let _ = Class::new("NSSortDescriptor", "NSObject")
        .meta("sortDescriptorWithKey:ascending:", sort_make as *const (), "@@:@B")
        .meta("sortDescriptorWithKey:ascending:selector:", sort_make_sel as *const (), "@@:@B:")
        .meta("sortDescriptorWithKey:ascending:comparator:", sort_make_cmp as *const (), "@@:@B@?")
        .inst("initWithKey:ascending:", sort_init as *const (), "@@:@B")
        .inst("initWithKey:ascending:selector:", sort_init_sel as *const (), "@@:@B:")
        .inst("initWithKey:ascending:comparator:", sort_init_cmp as *const (), "@@:@B@?")
        .inst("key", sort_key as *const (), "@@:")
        .inst("ascending", sort_asc as *const (), "B@:")
        .inst("selector", sort_sel as *const (), ":@:")
        .inst("comparator", sort_comparator as *const (), "@?@:")
        .inst("reversedSortDescriptor", sort_reversed as *const (), "@@:")
        .inst("compareObject:toObject:", sort_cmp as *const (), "q@:@@");
    let _ = Class::new("NSURLQueryItem", "NSObject")
        .meta("queryItemWithName:value:", qi_make as *const (), "@@:@@")
        .inst("name", qi_name as *const (), "@@:")
        .inst("value", qi_value as *const (), "@@:");
    let _ = Class::new("NSValueTransformer", "NSObject")
        .meta("setValueTransformer:forName:", vt_set as *const (), "v@:@@")
        .meta("valueTransformerForName:", vt_get as *const (), "@@:@")
        .meta("valueTransformerNames", vt_names as *const (), "@@:")
        .meta("transformedValueClass", vt_cls as *const (), "#@:")
        .meta("allowsReverseTransformation", vt_rev_ok as *const (), "B@:")
        .inst("transformedValue:", vt_transform as *const (), "@@:@")
        .inst("reverseTransformedValue:", vt_transform as *const (), "@@:@");
    let _ = Class::new("NSAppleEventDescriptor", "NSObject")
        .meta("nullDescriptor", aed_null as *const (), "@@:")
        .meta("descriptorWithString:", aed_with_str as *const (), "@@:@")
        .meta("descriptorWithInt32:", aed_with_i32 as *const (), "@@:i")
        .meta("descriptorWithBoolean:", aed_with_bool as *const (), "@@:B")
        .meta("listDescriptor", aed_list as *const (), "@@:")
        .inst("stringValue", aed_str as *const (), "@@:")
        .inst("int32Value", aed_i32 as *const (), "i@:")
        .inst("booleanValue", aed_bool as *const (), "B@:")
        .inst("paramDescriptorForKeyword:", aed_param as *const (), "@@:I")
        .inst("setParamDescriptor:forKeyword:", aed_set_param as *const (), "v@:@I")
        .inst("numberOfItems", aed_count as *const (), "q@:")
        .inst("descriptorAtIndex:", aed_at as *const (), "@@:q")
        .inst("insertDescriptor:atIndex:", aed_insert as *const (), "v@:@q");
    let _ = Class::new("NSAppleEventManager", "NSObject")
        .meta("sharedAppleEventManager", aem_shared as *const (), "@@:")
        .inst("setEventHandler:andSelector:forEventClass:andEventID:", aem_set_handler as *const (), "v@:@:II")
        .inst("removeEventHandlerForEventClass:andEventID:", aem_rm_handler as *const (), "v@:II")
        .inst("currentAppleEvent", aem_cur as *const (), "@@:")
        .inst("currentReplyAppleEvent", aem_cur as *const (), "@@:");
    let _ = Class::new("NSFileHandle", "NSObject")
        .meta("fileHandleForReadingAtPath:", fh_read as *const (), "@@:@")
        .meta("fileHandleWithStandardOutput", fh_stdout as *const (), "@@:")
        .meta("fileHandleWithStandardError", fh_stderr as *const (), "@@:")
        .meta("fileHandleWithStandardInput", fh_stdin as *const (), "@@:")
        .inst("readDataToEndOfFile", fh_read_all as *const (), "@@:")
        .inst("readDataOfLength:", fh_read_n as *const (), "@@:Q")
        .inst("writeData:", fh_write as *const (), "v@:@")
        .inst("closeFile", fh_close as *const (), "v@:")
        .inst("fileDescriptor", fh_fd as *const (), "i@:");
    let _ = Class::new("NSPipe", "NSObject")
        .meta("pipe", pipe_new as *const (), "@@:")
        .inst("fileHandleForReading", pipe_read as *const (), "@@:")
        .inst("fileHandleForWriting", pipe_write as *const (), "@@:");
    let _ = Class::new("NSTask", "NSObject")
        .meta("launchedTaskWithLaunchPath:arguments:", task_launch as *const (), "@@:@@")
        .inst("init", task_init as *const (), "@@:")
        .inst("setLaunchPath:", task_set_path as *const (), "v@:@")
        .inst("launchPath", task_get_path as *const (), "@@:")
        .inst("setExecutableURL:", task_set_exe_url as *const (), "v@:@")
        .inst("executableURL", task_get_exe_url as *const (), "@@:")
        .inst("setArguments:", task_set_args as *const (), "v@:@")
        .inst("arguments", task_get_args as *const (), "@@:")
        .inst("setCurrentDirectoryPath:", task_set_cwd as *const (), "v@:@")
        .inst("currentDirectoryPath", task_get_cwd as *const (), "@@:")
        .inst("setCurrentDirectoryURL:", task_set_cwd_url as *const (), "v@:@")
        .inst("currentDirectoryURL", task_get_cwd_url as *const (), "@@:")
        .inst("setEnvironment:", task_set_env as *const (), "v@:@")
        .inst("environment", task_get_env as *const (), "@@:")
        .inst("setStandardOutput:", act_nop1 as *const (), "v@:@")
        .inst("setStandardError:", act_nop1 as *const (), "v@:@")
        .inst("setStandardInput:", act_nop1 as *const (), "v@:@")
        .inst("launch", task_go as *const (), "v@:")
        .inst("launchAndReturnError:", task_launch_err as *const (), "B@:^@")
        .inst("waitUntilExit", task_wait as *const (), "v@:")
        .inst("terminate", task_terminate as *const (), "v@:")
        .inst("interrupt", task_terminate as *const (), "v@:")
        .inst("processIdentifier", task_pid as *const (), "i@:")
        .inst("terminationStatus", task_status as *const (), "i@:")
        .inst("isRunning", task_running as *const (), "B@:");
    let _ = Class::new("NSProgress", "NSObject")
        .meta("progressWithTotalUnitCount:", prog_new as *const (), "@@:q")
        .meta("currentProgress", prog_current as *const (), "@@:")
        .inst("totalUnitCount", prog_total as *const (), "q@:")
        .inst("setTotalUnitCount:", prog_set_total as *const (), "v@:q")
        .inst("completedUnitCount", prog_done as *const (), "q@:")
        .inst("setCompletedUnitCount:", prog_set_done as *const (), "v@:q")
        .inst("fractionCompleted", prog_frac as *const (), "d@:")
        .inst("isFinished", prog_fin as *const (), "B@:")
        .inst("localizedDescription", prog_desc as *const (), "@@:");
    let _ = Class::new("NSAttributedString", "NSObject")
        .meta("attributedStringWithString:", attr_with as *const (), "@@:@")
        .inst("initWithString:", attr_init as *const (), "@@:@")
        .inst("initWithString:attributes:", attr_init2 as *const (), "@@:@@")
        .inst("string", attr_string as *const (), "@@:")
        .inst("length", attr_len as *const (), "Q@:")
        .inst("attributesAtIndex:effectiveRange:", attr_attrs as *const (), "@@:Q^@");
    let _ = Class::new("NSMutableAttributedString", "NSAttributedString")
        .inst("initWithString:", attr_init as *const (), "@@:@")
        .inst("mutableString", attr_string as *const (), "@@:")
        .inst("replaceCharactersInRange:withString:", attr_replace as *const (), "v@:{_NSRange=QQ}@")
        .inst("setAttributes:range:", attr_set as *const (), "v@:@{_NSRange=QQ}")
        .inst("addAttribute:value:range:", attr_add as *const (), "v@:@@{_NSRange=QQ}");
    let _ = Class::new("NSURLCache", "NSObject")
        .meta("sharedURLCache", cache_shared as *const (), "@@:")
        .meta("setSharedURLCache:", cache_set_shared as *const (), "v@:@")
        .inst("initWithMemoryCapacity:diskCapacity:diskPath:", cache_init_cap as *const (), "@@:QQ@")
        .inst("initWithMemoryCapacity:diskCapacity:directoryURL:", cache_init_cap as *const (), "@@:QQ@")
        .inst("memoryCapacity", cache_mem_cap as *const (), "Q@:")
        .inst("setMemoryCapacity:", cache_set_mem_cap as *const (), "v@:Q")
        .inst("diskCapacity", cache_disk_cap as *const (), "Q@:")
        .inst("setDiskCapacity:", cache_set_disk_cap as *const (), "v@:Q")
        .inst("currentMemoryUsage", cache_zero as *const (), "Q@:")
        .inst("currentDiskUsage", cache_zero as *const (), "Q@:")
        .inst("cachedResponseForRequest:", cache_get as *const (), "@@:@")
        .inst("storeCachedResponse:forRequest:", cache_store as *const (), "v@:@@")
        .inst("removeCachedResponseForRequest:", cache_remove as *const (), "v@:@")
        .inst("removeAllCachedResponses", cache_clear as *const (), "v@:");
    let _ = Class::new("NSURLConnection", "NSObject")
        .meta("sendSynchronousRequest:returningResponse:error:", conn_send as *const (), "@@:@^@^@");
    let _ = Class::new("NSInputStream", "NSObject")
        .meta("inputStreamWithData:", in_data as *const (), "@@:@")
        .meta("inputStreamWithFileAtPath:", in_file as *const (), "@@:@")
        .inst("open", stream_open as *const (), "v@:")
        .inst("close", stream_close as *const (), "v@:")
        .inst("read:maxLength:", stream_read as *const (), "q@:^cQ")
        .inst("hasBytesAvailable", stream_has as *const (), "B@:")
        .inst("streamStatus", stream_status as *const (), "q@:");
    let _ = Class::new("NSOutputStream", "NSObject")
        .meta("outputStreamToMemory", out_mem as *const (), "@@:")
        .inst("open", stream_open as *const (), "v@:")
        .inst("close", stream_close as *const (), "v@:")
        .inst("write:maxLength:", stream_write as *const (), "q@:^cQ")
        .inst("hasSpaceAvailable", stream_yes as *const (), "B@:");
    let _ = Class::new("NSAssertionHandler", "NSObject")
        .meta("currentHandler", assert_current as *const (), "@@:")
        .inst("handleFailureInMethod:object:file:lineNumber:description:", assert_fail as *const (), "v@::@@Q@")
        .inst("handleFailureInFunction:file:lineNumber:description:", assert_fail_fn as *const (), "v@:@@Q@");
    let _ = Class::new("NSDistributedNotificationCenter", "NSNotificationCenter")
        .meta("defaultCenter", dist_center as *const (), "@@:")
        .inst("postNotificationName:object:userInfo:deliverImmediately:", dist_post as *const (), "v@:@@@B");
    let _ = Class::new("NSUserActivity", "NSObject")
        .inst("initWithActivityType:", act_init as *const (), "@@:@")
        .inst("activityType", act_type as *const (), "@@:")
        .inst("setTitle:", act_set_title as *const (), "v@:@")
        .inst("title", act_title as *const (), "@@:")
        .inst("setUserInfo:", act_set_info as *const (), "v@:@")
        .inst("userInfo", act_info as *const (), "@@:")
        .inst("addUserInfoEntriesFromDictionary:", act_add_info as *const (), "v@:@")
        .inst("setWebpageURL:", act_set_url as *const (), "v@:@")
        .inst("webpageURL", act_url as *const (), "@@:")
        .inst("setReferrerURL:", act_set_ref_url as *const (), "v@:@")
        .inst("referrerURL", act_ref_url as *const (), "@@:")
        .inst("setNeedsSave:", act_set_needs_save as *const (), "v@:B")
        .inst("needsSave", act_needs_save as *const (), "B@:")
        .inst("setEligibleForHandoff:", act_set_handoff as *const (), "v@:B")
        .inst("isEligibleForHandoff", act_handoff as *const (), "B@:")
        .inst("setEligibleForSearch:", act_set_search as *const (), "v@:B")
        .inst("isEligibleForSearch", act_search as *const (), "B@:")
        .inst("setEligibleForPublicIndexing:", act_set_public as *const (), "v@:B")
        .inst("isEligibleForPublicIndexing", act_public as *const (), "B@:")
        .inst("setSupportsContinuationStreams:", act_nop1 as *const (), "v@:B")
        .inst("supportsContinuationStreams", act_no as *const (), "B@:")
        .inst("setKeywords:", act_nop1 as *const (), "v@:@")
        .inst("keywords", act_nil as *const (), "@@:")
        .inst("setExpirationDate:", act_nop1 as *const (), "v@:@")
        .inst("expirationDate", act_nil as *const (), "@@:")
        .inst("setRequiredUserInfoKeys:", act_nop1 as *const (), "v@:@")
        .inst("requiredUserInfoKeys", act_nil as *const (), "@@:")
        .inst("setDelegate:", act_set_delegate as *const (), "v@:@")
        .inst("delegate", act_delegate as *const (), "@@:")
        .inst("setPersistentIdentifier:", act_nop1 as *const (), "v@:@")
        .inst("persistentIdentifier", act_nil as *const (), "@@:")
        .inst("becomeCurrent", act_become as *const (), "v@:")
        .inst("resignCurrent", act_resign as *const (), "v@:")
        .inst("invalidate", act_invalidate as *const (), "v@:")
        .inst("dealloc", act_dealloc as *const (), "v@:");
    reg_xml();
    let _ = Class::new("NSURLCredential", "NSObject")
        .meta("credentialWithUser:password:persistence:", cred_make as *const (), "@@:@@q")
        .inst("user", cred_user as *const (), "@@:")
        .inst("password", cred_pass as *const (), "@@:")
        .inst("hasPassword", cred_has as *const (), "B@:");
    let _ = Class::new("NSConstantIntegerNumber", "NSNumber")
        .inst("retain", const_retain as *const (), "@@:")
        .inst("release", const_nop as *const (), "v@:")
        .inst("autorelease", const_retain as *const (), "@@:")
        .inst("dealloc", const_nop as *const (), "v@:")
        .inst("copy", const_retain as *const (), "@@:")
        .inst("copyWithZone:", const_copy_z as *const (), "@@:^v")
        .inst("retainCount", const_rc as *const (), "Q@:")
        .inst("integerValue", const_int_val as *const (), "q@:")
        .inst("longLongValue", const_int_val as *const (), "q@:")
        .inst("unsignedLongLongValue", const_int_val as *const (), "Q@:")
        .inst("intValue", const_int_val as *const (), "i@:")
        .inst("boolValue", const_int_bool as *const (), "B@:")
        .inst("doubleValue", const_int_dbl as *const (), "d@:");
    let _ = Class::new("NSConstantDoubleNumber", "NSNumber")
        .inst("retain", const_retain as *const (), "@@:")
        .inst("release", const_nop as *const (), "v@:")
        .inst("autorelease", const_retain as *const (), "@@:")
        .inst("dealloc", const_nop as *const (), "v@:")
        .inst("copy", const_retain as *const (), "@@:")
        .inst("copyWithZone:", const_copy_z as *const (), "@@:^v")
        .inst("retainCount", const_rc as *const (), "Q@:")
        .inst("doubleValue", const_dbl_val as *const (), "d@:")
        .inst("floatValue", const_dbl_flt as *const (), "f@:")
        .inst("integerValue", const_dbl_int as *const (), "q@:")
        .inst("boolValue", const_dbl_bool as *const (), "B@:");
    let _ = Class::new("NSConstantArray", "NSArray")
        .inst("retain", const_retain as *const (), "@@:")
        .inst("release", const_nop as *const (), "v@:")
        .inst("autorelease", const_retain as *const (), "@@:")
        .inst("dealloc", const_nop as *const (), "v@:")
        .inst("copy", const_retain as *const (), "@@:")
        .inst("copyWithZone:", const_copy_z as *const (), "@@:^v")
        .inst("retainCount", const_rc as *const (), "Q@:")
        .inst("count", const_arr_count as *const (), "Q@:")
        .inst("objectAtIndex:", const_arr_at as *const (), "@@:Q")
        .inst("objectAtIndexedSubscript:", const_arr_at as *const (), "@@:Q")
        .inst("firstObject", const_arr_first as *const (), "@@:")
        .inst("lastObject", const_arr_last as *const (), "@@:");
    let _ = Class::new("NSConstantDictionary", "NSDictionary")
        .inst("retain", const_retain as *const (), "@@:")
        .inst("release", const_nop as *const (), "v@:")
        .inst("autorelease", const_retain as *const (), "@@:")
        .inst("dealloc", const_nop as *const (), "v@:")
        .inst("copy", const_retain as *const (), "@@:")
        .inst("copyWithZone:", const_copy_z as *const (), "@@:^v")
        .inst("retainCount", const_rc as *const (), "Q@:")
        .inst("count", const_dict_count as *const (), "Q@:")
        .inst("objectForKey:", const_dict_get as *const (), "@@:@")
        .inst("objectForKeyedSubscript:", const_dict_get as *const (), "@@:@")
        .inst("allKeys", const_dict_keys as *const (), "@@:")
        .inst("allValues", const_dict_vals as *const (), "@@:")
        .inst("enumerateKeysAndObjectsUsingBlock:", const_dict_enum as *const (), "v@:@?");
    let _ = Class::new("NSConstantData", "NSData")
        .inst("retain", const_retain as *const (), "@@:")
        .inst("release", const_nop as *const (), "v@:")
        .inst("autorelease", const_retain as *const (), "@@:")
        .inst("dealloc", const_nop as *const (), "v@:")
        .inst("copy", const_retain as *const (), "@@:")
        .inst("copyWithZone:", const_copy_z as *const (), "@@:^v")
        .inst("retainCount", const_rc as *const (), "Q@:");
}

struct Boxy { a: u64, b: u64, c: u64, n: i64, flag: bool, bytes: Vec<u8>, text: String }
static MAP: LazyLock<Mutex<HashMap<u64, Boxy>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
fn slot(obj: u64) -> Boxy {
    MAP.lock().unwrap_or_else(|e| e.into_inner()).get(&obj).cloned().unwrap_or(empty())
}
fn put(obj: u64, s: Boxy) { MAP.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, s); }
fn empty() -> Boxy { Boxy { a: 0, b: 0, c: 0, n: 0, flag: false, bytes: Vec::new(), text: String::new() } }
impl Clone for Boxy {
    fn clone(&self) -> Self { Boxy { a: self.a, b: self.b, c: self.c, n: self.n, flag: self.flag, bytes: self.bytes.clone(), text: self.text.clone() } }
}

unsafe extern "C" fn dec_str(_c: u64, _: u64, s: u64) -> u64 {
    let raw = text(s);
    let v = raw.trim().parse::<f64>().unwrap_or(f64::NAN);
    let n = bridge::num_f64(v) as u64;
    stamp(n, class("NSDecimalNumber"));
    autorelease(n)
}
unsafe extern "C" fn dec_str_loc(c: u64, cmd: u64, s: u64, _loc: u64) -> u64 {
    dec_str(c, cmd, s)
}
unsafe extern "C" fn dec_man(_c: u64, _: u64, man: u64, exp: i64, neg: u64) -> u64 {
    let mut v = man as f64;
    if exp < 0 { v /= 10f64.powi((-exp) as i32); } else { v *= 10f64.powi(exp as i32); }
    if neg != 0 { v = -v; }
    let n = bridge::num_f64(v) as u64;
    stamp(n, class("NSDecimalNumber"));
    autorelease(n)
}
unsafe extern "C" fn dec_zero(_c: u64, _: u64) -> u64 { autorelease(stamp(bridge::num_i64(0) as u64, class("NSDecimalNumber"))) }
unsafe extern "C" fn dec_one(_c: u64, _: u64) -> u64 { autorelease(stamp(bridge::num_i64(1) as u64, class("NSDecimalNumber"))) }
unsafe extern "C" fn dec_nan(_c: u64, _: u64) -> u64 { autorelease(stamp(bridge::num_f64(f64::NAN) as u64, class("NSDecimalNumber"))) }
unsafe extern "C" fn dec_min(_c: u64, _: u64) -> u64 { autorelease(stamp(bridge::num_f64(-1e127) as u64, class("NSDecimalNumber"))) }
unsafe extern "C" fn dec_max(_c: u64, _: u64) -> u64 { autorelease(stamp(bridge::num_f64(1e127) as u64, class("NSDecimalNumber"))) }
unsafe extern "C" fn dec_string(this: u64, _: u64) -> u64 { ns(&bridge::describe(this as _)) }
unsafe extern "C" fn dec_double(this: u64, _: u64) -> f64 { bridge::num_as_f64(this as _).unwrap_or(0.0) }
unsafe extern "C" fn dec_add(this: u64, _: u64, other: u64) -> u64 {
    let v = dec_double(this, 0) + dec_double(other, 0);
    autorelease(stamp(bridge::num_f64(v) as u64, class("NSDecimalNumber")))
}
unsafe extern "C" fn dec_sub(this: u64, _: u64, other: u64) -> u64 {
    let v = dec_double(this, 0) - dec_double(other, 0);
    autorelease(stamp(bridge::num_f64(v) as u64, class("NSDecimalNumber")))
}
unsafe extern "C" fn dec_mul(this: u64, _: u64, other: u64) -> u64 {
    let v = dec_double(this, 0) * dec_double(other, 0);
    autorelease(stamp(bridge::num_f64(v) as u64, class("NSDecimalNumber")))
}
unsafe extern "C" fn dec_div(this: u64, _: u64, other: u64) -> u64 {
    let d = dec_double(other, 0);
    let v = if d == 0.0 { f64::NAN } else { dec_double(this, 0) / d };
    autorelease(stamp(bridge::num_f64(v) as u64, class("NSDecimalNumber")))
}
unsafe extern "C" fn dec_pow(this: u64, _: u64, p: u64) -> u64 {
    let v = dec_double(this, 0).powi(p as i32);
    autorelease(stamp(bridge::num_f64(v) as u64, class("NSDecimalNumber")))
}

static STYLES: LazyLock<Mutex<HashMap<u64, i64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
unsafe extern "C" fn fmt_init(this: u64, _: u64) -> u64 { STYLES.lock().unwrap_or_else(|e| e.into_inner()).insert(this, 0); this }
unsafe extern "C" fn fmt_style(this: u64, _: u64, s: i64) { STYLES.lock().unwrap_or_else(|e| e.into_inner()).insert(this, s); }
unsafe extern "C" fn fmt_style_get(this: u64, _: u64) -> u64 { STYLES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).copied().unwrap_or(0) as u64 }
unsafe extern "C" fn fmt_set(_t: u64, _: u64, _f: u64) {}
unsafe extern "C" fn fmt_from_num(_t: u64, _: u64, n: u64) -> u64 { ns(&bridge::describe(n as _)) }
unsafe extern "C" fn fmt_from_str(_t: u64, _: u64, s: u64) -> u64 {
    let v = text(s).trim().parse::<f64>().unwrap_or(0.0);
    autorelease(if v.fract() == 0.0 { bridge::num_i64(v as i64) } else { bridge::num_f64(v) } as u64)
}

unsafe extern "C" fn sort_init(this: u64, _: u64, key: u64, asc: u64) -> u64 {
    put(this, Boxy { a: key, b: 0, c: 0, flag: asc != 0, ..empty() });
    if key != 0 { bridge::retain(key as _); }
    this
}
unsafe extern "C" fn sort_init_sel(this: u64, _: u64, key: u64, asc: u64, sel: u64) -> u64 {
    put(this, Boxy { a: key, b: sel, c: 0, flag: asc != 0, ..empty() });
    if key != 0 { bridge::retain(key as _); }
    this
}
unsafe extern "C" fn sort_init_cmp(this: u64, _: u64, key: u64, asc: u64, blk: u64) -> u64 {
    let copied = if blk != 0 { crate::frameworks::blocks::copy(blk as *const u8) as u64 } else { 0 };
    put(this, Boxy { a: key, b: 0, c: copied, flag: asc != 0, ..empty() });
    if key != 0 { bridge::retain(key as _); }
    this
}
unsafe extern "C" fn sort_make(_c: u64, _: u64, key: u64, asc: u64) -> u64 {
    let obj = objc::msg_send(class("NSSortDescriptor"), "alloc", &[]);
    autorelease(sort_init(obj, 0, key, asc))
}
unsafe extern "C" fn sort_make_sel(_c: u64, _: u64, key: u64, asc: u64, sel: u64) -> u64 {
    let obj = objc::msg_send(class("NSSortDescriptor"), "alloc", &[]);
    autorelease(sort_init_sel(obj, 0, key, asc, sel))
}
unsafe extern "C" fn sort_make_cmp(_c: u64, _: u64, key: u64, asc: u64, blk: u64) -> u64 {
    let obj = objc::msg_send(class("NSSortDescriptor"), "alloc", &[]);
    autorelease(sort_init_cmp(obj, 0, key, asc, blk))
}
unsafe extern "C" fn sort_key(this: u64, _: u64) -> u64 { slot(this).a }
unsafe extern "C" fn sort_asc(this: u64, _: u64) -> u64 { yes(slot(this).flag) }
unsafe extern "C" fn sort_sel(this: u64, _: u64) -> u64 { slot(this).b }
unsafe extern "C" fn sort_comparator(this: u64, _: u64) -> u64 { slot(this).c }
unsafe extern "C" fn sort_reversed(this: u64, _: u64) -> u64 {
    let s = slot(this);
    let obj = objc::msg_send(class("NSSortDescriptor"), "alloc", &[]);
    let copied = if s.c != 0 { crate::frameworks::blocks::copy(s.c as *const u8) as u64 } else { 0 };
    if s.a != 0 { bridge::retain(s.a as _); }
    put(obj, Boxy { a: s.a, b: s.b, c: copied, flag: !s.flag, ..empty() });
    autorelease(obj)
}
unsafe extern "C" fn sort_cmp(this: u64, _: u64, a: u64, b: u64) -> u64 {
    let s = slot(this);
    let key = text(s.a);
    let ka = ns_kept(&key);
    let va = if key.is_empty() { a } else { objc::msg_send(a, "valueForKey:", &[ka]) };
    let vb = if key.is_empty() { b } else { objc::msg_send(b, "valueForKey:", &[ka]) };
    release_msg(ka);
    let cmp = if s.c != 0 {
        let invoke = *((s.c as *const u64).add(2));
        if invoke != 0 {
            let invoke = crate::rosetta::bridge::ensure_host_callable(invoke);
            let f: unsafe extern "C" fn(u64, u64, u64) -> i64 = std::mem::transmute(invoke);
            f(s.c, va, vb)
        } else {
            0
        }
    } else if s.b != 0 {
        objc::msg_send_sel(va, s.b, &[vb]) as i64
    } else {
        objc::msg_send(va, "compare:", &[vb]) as i64
    };
    let cmp = if s.flag { cmp } else { -cmp };
    cmp as u64
}

unsafe extern "C" fn qi_make(_c: u64, _: u64, name: u64, value: u64) -> u64 {
    let obj = objc::msg_send(class("NSURLQueryItem"), "new", &[]);
    put(obj, Boxy { a: name, b: value, ..empty() });
    autorelease(obj)
}
unsafe extern "C" fn qi_name(this: u64, _: u64) -> u64 { slot(this).a }
unsafe extern "C" fn qi_value(this: u64, _: u64) -> u64 { slot(this).b }

fn handle(fd: i32) -> u64 {
    let obj = unsafe { objc::msg_send(class("NSFileHandle"), "new", &[]) };
    put(obj, Boxy { n: fd as i64, ..empty() });
    obj
}
unsafe extern "C" fn fh_read(_c: u64, _: u64, path: u64) -> u64 {
    match std::fs::File::open(rewrite_mac_path(&text(path))) {
        Ok(f) => {
            use std::os::unix::io::IntoRawFd;
            autorelease(handle(f.into_raw_fd()))
        }
        Err(_) => 0,
    }
}
unsafe extern "C" fn fh_stdout(_c: u64, _: u64) -> u64 { handle(1) }
unsafe extern "C" fn fh_stderr(_c: u64, _: u64) -> u64 { handle(2) }
unsafe extern "C" fn fh_stdin(_c: u64, _: u64) -> u64 { handle(0) }
unsafe extern "C" fn fh_fd(this: u64, _: u64) -> u64 { slot(this).n as u64 }
unsafe extern "C" fn fh_read_all(this: u64, _: u64) -> u64 {
    let fd = slot(this).n as i32;
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    loop {
        let n = unsafe { libc_read(fd, tmp.as_mut_ptr(), tmp.len()) };
        if n <= 0 { break; }
        buf.extend_from_slice(&tmp[..n as usize]);
    }
    autorelease(bridge::data_new(&buf, false) as u64)
}
unsafe extern "C" fn fh_read_n(this: u64, _: u64, n: u64) -> u64 {
    let fd = slot(this).n as i32;
    let mut buf = vec![0u8; n as usize];
    let got = unsafe { libc_read(fd, buf.as_mut_ptr(), buf.len()) };
    let got = got.max(0) as usize;
    buf.truncate(got);
    autorelease(bridge::data_new(&buf, false) as u64)
}
unsafe extern "C" fn fh_write(this: u64, _: u64, data: u64) {
    let fd = slot(this).n as i32;
    let b = bridge::data_bytes(data as _).unwrap_or_default();
    if !b.is_empty() {
        unsafe { libc_write(fd, b.as_ptr(), b.len()) };
    }
}
unsafe extern "C" fn fh_close(this: u64, _: u64) {
    let fd = slot(this).n as i32;
    if fd > 2 { unsafe { libc_close(fd) }; }
}
extern "C" {
    fn read(fd: i32, buf: *mut u8, n: usize) -> isize;
    fn write(fd: i32, buf: *const u8, n: usize) -> isize;
    fn close(fd: i32) -> i32;
}
unsafe fn libc_read(fd: i32, buf: *mut u8, n: usize) -> isize { read(fd, buf, n) }
unsafe fn libc_write(fd: i32, buf: *const u8, n: usize) -> isize { write(fd, buf, n) }
unsafe fn libc_close(fd: i32) { let _ = close(fd); }

unsafe extern "C" fn pipe_new(_c: u64, _: u64) -> u64 {
    let mut fds = [0i32; 2];
    extern "C" { fn pipe(fds: *mut i32) -> i32; }
    if unsafe { pipe(fds.as_mut_ptr()) } != 0 { return 0; }
    let obj = objc::msg_send(class("NSPipe"), "new", &[]);
    let r = handle(fds[0]);
    let w = handle(fds[1]);
    put(obj, Boxy { a: r, b: w, ..empty() });
    autorelease(obj)
}
unsafe extern "C" fn pipe_read(this: u64, _: u64) -> u64 { slot(this).a }
unsafe extern "C" fn pipe_write(this: u64, _: u64) -> u64 { slot(this).b }

unsafe extern "C" fn task_launch(_c: u64, _: u64, path: u64, args: u64) -> u64 {
    let obj = task_init(objc::msg_send(class("NSTask"), "new", &[]), 0);
    task_set_path(obj, 0, path);
    task_set_args(obj, 0, args);
    task_go(obj, 0);
    autorelease(obj)
}
unsafe extern "C" fn task_init(this: u64, _: u64) -> u64 { put(this, empty()); this }
unsafe extern "C" fn task_set_path(this: u64, _: u64, path: u64) {
    let mut s = slot(this); s.text = text(path); put(this, s);
}
unsafe extern "C" fn task_get_path(this: u64, _: u64) -> u64 {
    let p = slot(this).text;
    if p.is_empty() { 0 } else { ns(&p) }
}
unsafe extern "C" fn task_set_exe_url(this: u64, _: u64, url: u64) {
    let p = if url != 0 { bridge::url_fs_path(url as _).unwrap_or_else(|| text(url)) } else { String::new() };
    let mut s = slot(this); s.text = p; put(this, s);
}
unsafe extern "C" fn task_get_exe_url(this: u64, _: u64) -> u64 {
    let p = slot(this).text;
    if p.is_empty() { 0 } else { objc::msg_send(class("NSURL"), "fileURLWithPath:", &[ns(&p)]) }
}
unsafe extern "C" fn task_set_args(this: u64, _: u64, args: u64) {
    let mut s = slot(this); s.a = args; put(this, s);
}
unsafe extern "C" fn task_get_args(this: u64, _: u64) -> u64 { slot(this).a }
unsafe extern "C" fn task_set_cwd(this: u64, _: u64, cwd: u64) {
    act_retain(cwd);
    let mut s = slot(this);
    let old = s.b;
    s.b = cwd;
    put(this, s);
    act_release(old);
}
unsafe extern "C" fn task_get_cwd(this: u64, _: u64) -> u64 { slot(this).b }
unsafe extern "C" fn task_set_cwd_url(this: u64, _: u64, url: u64) {
    let p = if url != 0 { bridge::url_fs_path(url as _).unwrap_or_else(|| text(url)) } else { String::new() };
    let s_obj = if p.is_empty() { 0 } else { ns(&p) };
    task_set_cwd(this, 0, s_obj);
}
unsafe extern "C" fn task_get_cwd_url(this: u64, _: u64) -> u64 {
    let b = slot(this).b;
    if b == 0 { 0 } else { objc::msg_send(class("NSURL"), "fileURLWithPath:", &[b]) }
}
unsafe extern "C" fn task_set_env(this: u64, _: u64, env: u64) {
    act_retain(env);
    let mut s = slot(this);
    let old = s.c;
    s.c = env;
    put(this, s);
    act_release(old);
}
unsafe extern "C" fn task_get_env(this: u64, _: u64) -> u64 { slot(this).c }
static TASK_PROCS: std::sync::LazyLock<Mutex<HashMap<u64, (i32, Option<std::process::Child>)>>> =
    std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

fn is_macho_file(path: &str) -> bool {
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    let mut magic = [0u8; 4];
    use std::io::Read;
    if f.read_exact(&mut magic).is_err() {
        return false;
    }
    matches!(
        u32::from_be_bytes(magic),
        0xfeedfacf | 0xcffaedfe | 0xfeedface | 0xcefaedfe | 0xcafebabe | 0xbebafeca
    )
}

unsafe extern "C" fn task_go(this: u64, _: u64) {
    let s = slot(this);
    let target = s.text.clone();
    let mut cmd = if target.ends_with(".app") && std::path::Path::new(&target).is_dir() {
        let exe = std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("obuntu-mac"));
        let mut c = std::process::Command::new(exe);
        c.arg("open").arg(&target);
        c
    } else if is_macho_file(&target) {
        let exe = std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("obuntu-mac"));
        let mut c = std::process::Command::new(exe);
        c.arg("run").arg(&target);
        c
    } else {
        std::process::Command::new(&target)
    };
    if s.b != 0 {
        let cwd = text(s.b);
        if !cwd.is_empty() {
            cmd.current_dir(cwd);
        }
    }
    if s.c != 0 {
        for (k, v) in bridge::dict_pairs(s.c as _) {
            cmd.env(text(k as u64), text(v as u64));
        }
    }
    let n = bridge::arr_count(s.a as _);
    for i in 0..n { cmd.arg(text(bridge::arr_get(s.a as _, i) as u64)); }
    match cmd.spawn() {
        Ok(child) => {
            let pid = child.id() as i32;
            TASK_PROCS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, (pid, Some(child)));
            let mut s = slot(this);
            s.n = 0;
            s.flag = true;
            put(this, s);
        }
        Err(_) => {
            let mut s = slot(this);
            s.n = 127;
            s.flag = false;
            put(this, s);
        }
    }
}
unsafe extern "C" fn task_launch_err(this: u64, _: u64, err_out: *mut u64) -> u64 {
    if !err_out.is_null() { *err_out = 0; }
    task_go(this, 0);
    yes(slot(this).n != 127)
}
unsafe extern "C" fn task_wait(this: u64, _: u64) {
    let child = TASK_PROCS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_mut(&this)
        .and_then(|(_, c)| c.take());
    if let Some(mut c) = child {
        let code = c.wait().ok().and_then(|st| st.code()).unwrap_or(1) as i64;
        let mut s = slot(this);
        s.n = code;
        s.flag = false;
        put(this, s);
    }
}
unsafe extern "C" fn task_terminate(this: u64, _: u64) {
    let child = TASK_PROCS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_mut(&this)
        .and_then(|(_, c)| c.take());
    if let Some(mut c) = child {
        let _ = c.kill();
        let code = c.wait().ok().and_then(|st| st.code()).unwrap_or(15) as i64;
        let mut s = slot(this);
        s.n = code;
        s.flag = false;
        put(this, s);
    }
}
unsafe extern "C" fn task_pid(this: u64, _: u64) -> i32 {
    TASK_PROCS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|(p, _)| *p).unwrap_or(0)
}
unsafe extern "C" fn task_status(this: u64, _: u64) -> u64 {
    let _ = task_running(this, 0);
    slot(this).n as u64
}
unsafe extern "C" fn task_running(this: u64, _: u64) -> u64 {
    let mut g = TASK_PROCS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, opt)) = g.get_mut(&this) {
        if let Some(c) = opt.as_mut() {
            match c.try_wait() {
                Ok(Some(st)) => {
                    *opt = None;
                    drop(g);
                    let mut s = slot(this);
                    s.n = st.code().unwrap_or(1) as i64;
                    s.flag = false;
                    put(this, s);
                    return 0;
                }
                Ok(None) => return 1,
                Err(_) => {
                    *opt = None;
                }
            }
        }
    }
    0
}

unsafe extern "C" fn prog_new(_c: u64, _: u64, total: i64) -> u64 {
    let obj = objc::msg_send(class("NSProgress"), "new", &[]);
    put(obj, Boxy { n: total, ..empty() });
    autorelease(obj)
}
unsafe extern "C" fn prog_current(_c: u64, _: u64) -> u64 { prog_new(0, 0, 0) }
unsafe extern "C" fn prog_total(this: u64, _: u64) -> u64 { slot(this).n as u64 }
unsafe extern "C" fn prog_set_total(this: u64, _: u64, n: i64) { let mut s = slot(this); s.n = n; put(this, s); }
unsafe extern "C" fn prog_done(this: u64, _: u64) -> u64 { slot(this).a }
unsafe extern "C" fn prog_set_done(this: u64, _: u64, n: i64) { let mut s = slot(this); s.a = n as u64; put(this, s); }
unsafe extern "C" fn prog_frac(this: u64, _: u64) -> f64 {
    let s = slot(this);
    if s.n <= 0 { 0.0 } else { s.a as f64 / s.n as f64 }
}
unsafe extern "C" fn prog_fin(this: u64, _: u64) -> u64 { yes(slot(this).n > 0 && slot(this).a as i64 >= slot(this).n) }
unsafe extern "C" fn prog_desc(this: u64, _: u64) -> u64 { ns(&format!("{} of {}", slot(this).a, slot(this).n)) }

unsafe extern "C" fn attr_with(_c: u64, _: u64, s: u64) -> u64 {
    let obj = objc::msg_send(class("NSAttributedString"), "new", &[]);
    if s != 0 { bridge::retain(s as _); }
    put(obj, Boxy { a: s, ..empty() });
    autorelease(obj)
}
unsafe extern "C" fn attr_init(this: u64, _: u64, s: u64) -> u64 {
    if s != 0 { bridge::retain(s as _); }
    put(this, Boxy { a: s, ..empty() });
    this
}
unsafe extern "C" fn attr_init2(this: u64, cmd: u64, s: u64, attrs: u64) -> u64 {
    let o = attr_init(this, cmd, s);
    let mut b = slot(o); b.b = attrs; put(o, b);
    o
}
unsafe extern "C" fn attr_string(this: u64, _: u64) -> u64 { slot(this).a }
unsafe extern "C" fn attr_len(this: u64, _: u64) -> u64 { objc::msg_send(slot(this).a, "length", &[]) }
unsafe extern "C" fn attr_attrs(this: u64, _: u64, _i: u64, range: *mut u64) -> u64 {
    if !range.is_null() {
        unsafe { *range = 0; *range.add(1) = attr_len(this, 0); }
    }
    let d = slot(this).b;
    if d == 0 { autorelease(bridge::dict_new(false) as u64) } else { d }
}
unsafe extern "C" fn attr_replace(this: u64, _: u64, _loc: u64, _len: u64, s: u64) {
    let mut b = slot(this);
    if b.a != 0 { release_msg(b.a); }
    if s != 0 { bridge::retain(s as _); }
    b.a = s;
    put(this, b);
}
unsafe extern "C" fn attr_set(this: u64, _: u64, attrs: u64, _loc: u64, _len: u64) {
    let mut b = slot(this); b.b = attrs; put(this, b);
}
unsafe extern "C" fn attr_add(this: u64, _: u64, key: u64, val: u64, _loc: u64, _len: u64) {
    let mut b = slot(this);
    if b.b == 0 { b.b = bridge::dict_new(true) as u64; }
    bridge::dict_set(b.b as _, key as _, val as _);
    put(this, b);
}

struct UrlCacheState {
    mem_cap: u64,
    disk_cap: u64,
    entries: HashMap<String, u64>,
}
static URL_CACHES: LazyLock<Mutex<HashMap<u64, UrlCacheState>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static SHARED_URL_CACHE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn req_cache_key(req: u64) -> Option<String> {
    if req == 0 { return None; }
    let u = unsafe { objc::msg_send(req, "URL", &[]) };
    if u == 0 { return None; }
    let s = unsafe { objc::msg_send(u, "absoluteString", &[]) };
    let t = text(s);
    if t.is_empty() { None } else { Some(t) }
}
unsafe extern "C" fn cache_shared(_c: u64, _: u64) -> u64 {
    let cur = SHARED_URL_CACHE.load(std::sync::atomic::Ordering::Acquire);
    if cur != 0 { return cur; }
    let obj = objc::msg_send(class("NSURLCache"), "new", &[]);
    let _ = SHARED_URL_CACHE.compare_exchange(0, obj, std::sync::atomic::Ordering::AcqRel, std::sync::atomic::Ordering::Acquire);
    SHARED_URL_CACHE.load(std::sync::atomic::Ordering::Acquire)
}
unsafe extern "C" fn cache_set_shared(_c: u64, _: u64, c: u64) {
    if c != 0 { objc::retain_object(c); }
    SHARED_URL_CACHE.store(c, std::sync::atomic::Ordering::Release);
}
unsafe extern "C" fn cache_init_cap(this: u64, _: u64, mem: u64, disk: u64, _path: u64) -> u64 {
    URL_CACHES.lock().unwrap_or_else(|e| e.into_inner()).insert(this, UrlCacheState { mem_cap: mem, disk_cap: disk, entries: HashMap::new() });
    this
}
unsafe extern "C" fn cache_mem_cap(this: u64, _: u64) -> u64 {
    URL_CACHES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.mem_cap).unwrap_or(4 * 1024 * 1024)
}
unsafe extern "C" fn cache_set_mem_cap(this: u64, _: u64, cap: u64) {
    URL_CACHES.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_insert_with(|| UrlCacheState { mem_cap: cap, disk_cap: 0, entries: HashMap::new() }).mem_cap = cap;
}
unsafe extern "C" fn cache_disk_cap(this: u64, _: u64) -> u64 {
    URL_CACHES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.disk_cap).unwrap_or(20 * 1024 * 1024)
}
unsafe extern "C" fn cache_set_disk_cap(this: u64, _: u64, cap: u64) {
    URL_CACHES.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_insert_with(|| UrlCacheState { mem_cap: 0, disk_cap: cap, entries: HashMap::new() }).disk_cap = cap;
}
unsafe extern "C" fn cache_zero(_t: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn cache_get(this: u64, _: u64, req: u64) -> u64 {
    let Some(k) = req_cache_key(req) else { return 0 };
    URL_CACHES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).and_then(|s| s.entries.get(&k).copied()).unwrap_or(0)
}
unsafe extern "C" fn cache_store(this: u64, _: u64, resp: u64, req: u64) {
    let Some(k) = req_cache_key(req) else { return };
    if resp != 0 { objc::retain_object(resp); }
    let mut g = URL_CACHES.lock().unwrap_or_else(|e| e.into_inner());
    let st = g.entry(this).or_insert_with(|| UrlCacheState { mem_cap: 4 * 1024 * 1024, disk_cap: 20 * 1024 * 1024, entries: HashMap::new() });
    if st.mem_cap == 0 && st.disk_cap == 0 { return; }
    if let Some(old) = st.entries.insert(k, resp) {
        if old != 0 { objc::release_object(old); }
    }
}
unsafe extern "C" fn cache_remove(this: u64, _: u64, req: u64) {
    let Some(k) = req_cache_key(req) else { return };
    if let Some(st) = URL_CACHES.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) {
        if let Some(old) = st.entries.remove(&k) {
            if old != 0 { objc::release_object(old); }
        }
    }
}
unsafe extern "C" fn cache_clear(this: u64, _: u64) {
    if let Some(st) = URL_CACHES.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) {
        for (_, v) in st.entries.drain() {
            if v != 0 { objc::release_object(v); }
        }
    }
}

unsafe extern "C" fn conn_send(_c: u64, _: u64, req: u64, resp_out: *mut u64, err_out: *mut u64) -> u64 {
    let url_obj = objc::msg_send(req, "URL", &[]);
    let abs = text(objc::msg_send(url_obj, "absoluteString", &[]));
    if abs.is_empty() {
        write_ns_error(err_out, bridge::err_cocoa() as u64, -1000, "nil URL");
        return 0;
    }
    let method = text(objc::msg_send(req, "HTTPMethod", &[]));
    let body = objc::msg_send(req, "HTTPBody", &[]);
    let headers = objc::msg_send(req, "allHTTPHeaderFields", &[]);
    let hdrs = bridge::dict_pairs(headers as _).into_iter().map(|(k, v)| (text(k as u64), text(v as u64))).collect();
    let bytes = bridge::data_bytes(body as _).unwrap_or_default();
    match super::url::fetch_sync(&abs, if method.is_empty() { "GET" } else { &method }, hdrs, bytes) {
        Ok((data, status, _mime)) => {
            let s = bridge::str_new(&abs, false);
            let u = bridge::url_from_string(s, std::ptr::null());
            bridge::release(s);
            let resp = objc::msg_send(class("NSHTTPURLResponse"), "alloc", &[]);
            let resp = objc::msg_send(resp, "initWithURL:statusCode:HTTPVersion:headerFields:", &[u as u64, status as u64, 0, 0]);
            if !resp_out.is_null() {
                *resp_out = resp;
            }
            data
        }
        Err(e) => {
            write_ns_error(err_out, bridge::err_cocoa() as u64, -1004, &e);
            0
        }
    }
}

struct Stream { data: Vec<u8>, pos: usize, open: bool }
static STREAMS: LazyLock<Mutex<HashMap<u64, Stream>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
unsafe extern "C" fn in_data(_c: u64, _: u64, data: u64) -> u64 {
    let obj = objc::msg_send(class("NSInputStream"), "new", &[]);
    STREAMS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, Stream { data: bridge::data_bytes(data as _).unwrap_or_default(), pos: 0, open: false });
    autorelease(obj)
}
unsafe extern "C" fn in_file(_c: u64, _: u64, path: u64) -> u64 {
    let obj = objc::msg_send(class("NSInputStream"), "new", &[]);
    let data = std::fs::read(rewrite_mac_path(&text(path))).unwrap_or_default();
    STREAMS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, Stream { data, pos: 0, open: false });
    autorelease(obj)
}
unsafe extern "C" fn out_mem(_c: u64, _: u64) -> u64 {
    let obj = objc::msg_send(class("NSOutputStream"), "new", &[]);
    STREAMS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, Stream { data: Vec::new(), pos: 0, open: false });
    autorelease(obj)
}
unsafe extern "C" fn stream_open(this: u64, _: u64) {
    if let Some(s) = STREAMS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { s.open = true; }
}
unsafe extern "C" fn stream_close(this: u64, _: u64) {
    if let Some(s) = STREAMS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { s.open = false; }
}
unsafe extern "C" fn stream_read(this: u64, _: u64, buf: *mut u8, max: u64) -> u64 {
    let mut g = STREAMS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = g.get_mut(&this) else { return 0 };
    if buf.is_null() || max == 0 || s.pos >= s.data.len() { return 0; }
    let n = (s.data.len() - s.pos).min(max as usize);
    std::ptr::copy_nonoverlapping(s.data[s.pos..].as_ptr(), buf, n);
    s.pos += n;
    n as u64
}
unsafe extern "C" fn stream_write(this: u64, _: u64, buf: *const u8, max: u64) -> u64 {
    if buf.is_null() { return 0; }
    let mut g = STREAMS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = g.get_mut(&this) else { return 0 };
    s.data.extend_from_slice(std::slice::from_raw_parts(buf, max as usize));
    max
}
unsafe extern "C" fn stream_has(this: u64, _: u64) -> u64 {
    let g = STREAMS.lock().unwrap_or_else(|e| e.into_inner());
    yes(g.get(&this).map(|s| s.pos < s.data.len()).unwrap_or(false))
}
unsafe extern "C" fn stream_status(this: u64, _: u64) -> u64 {
    let g = STREAMS.lock().unwrap_or_else(|e| e.into_inner());
    match g.get(&this) {
        Some(s) if s.open => 2,
        Some(_) => 1,
        None => 0,
    }
}
unsafe extern "C" fn stream_yes(_t: u64, _: u64) -> u64 { 1 }

unsafe extern "C" fn assert_current(_c: u64, _: u64) -> u64 {
    static H: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *H.get_or_init(|| objc::msg_send(class("NSAssertionHandler"), "new", &[]))
}
unsafe extern "C" fn assert_fail(_t: u64, _: u64, _sel: u64, _obj: u64, file: u64, line: u64, desc: u64) {
    eprintln!("obuntu-mac: assertion {}:{line}: {}", text(file), text(desc));
}
unsafe extern "C" fn assert_fail_fn(_t: u64, _: u64, func: u64, file: u64, line: u64, desc: u64) {
    eprintln!("obuntu-mac: assertion {} {}:{line}: {}", text(func), text(file), text(desc));
}

unsafe extern "C" fn dist_center(_c: u64, _: u64) -> u64 {
    objc::msg_send(class("NSNotificationCenter"), "defaultCenter", &[])
}
unsafe extern "C" fn dist_post(this: u64, _: u64, name: u64, obj: u64, info: u64, _imm: u64) {
    objc::msg_send(this, "postNotificationName:object:userInfo:", &[name, obj, info]);
}

#[derive(Clone, Default)]
struct UserActivityState {
    activity_type: u64,
    title: u64,
    user_info: u64,
    webpage_url: u64,
    referrer_url: u64,
    delegate: u64,
    needs_save: bool,
    eligible_handoff: bool,
    eligible_search: bool,
    eligible_public: bool,
    current: bool,
    invalidated: bool,
}
static USER_ACTIVITIES: LazyLock<Mutex<HashMap<u64, UserActivityState>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
fn with_act<R>(this: u64, f: impl FnOnce(&mut UserActivityState) -> R) -> R {
    let mut g = USER_ACTIVITIES.lock().unwrap_or_else(|e| e.into_inner());
    f(g.entry(this).or_insert_with(|| UserActivityState { eligible_handoff: true, ..Default::default() }))
}
fn act_retain(p: u64) {
    if p != 0 {
        unsafe { objc::msg_send(p, "retain", &[]) };
    }
}
fn act_release(p: u64) {
    if p != 0 {
        unsafe { objc::msg_send(p, "release", &[]) };
    }
}
unsafe extern "C" fn act_init(this: u64, _: u64, ty: u64) -> u64 {
    act_retain(ty);
    let old = with_act(this, |s| std::mem::replace(&mut s.activity_type, ty));
    act_release(old);
    this
}
unsafe extern "C" fn act_type(this: u64, _: u64) -> u64 { with_act(this, |s| s.activity_type) }
unsafe extern "C" fn act_set_title(this: u64, _: u64, t: u64) {
    act_retain(t);
    let old = with_act(this, |s| std::mem::replace(&mut s.title, t));
    act_release(old);
}
unsafe extern "C" fn act_title(this: u64, _: u64) -> u64 { with_act(this, |s| s.title) }
unsafe extern "C" fn act_set_info(this: u64, _: u64, t: u64) {
    act_retain(t);
    let old = with_act(this, |s| std::mem::replace(&mut s.user_info, t));
    act_release(old);
}
unsafe extern "C" fn act_info(this: u64, _: u64) -> u64 { with_act(this, |s| s.user_info) }
unsafe extern "C" fn act_add_info(this: u64, _: u64, dict: u64) {
    if dict == 0 { return; }
    let cur = with_act(this, |s| s.user_info);
    let m = if cur != 0 {
        objc::msg_send(cur, "mutableCopy", &[])
    } else {
        objc::msg_send(class("NSMutableDictionary"), "new", &[])
    };
    if m != 0 {
        objc::msg_send(m, "addEntriesFromDictionary:", &[dict]);
        let old = with_act(this, |s| std::mem::replace(&mut s.user_info, m));
        act_release(old);
    }
}
unsafe extern "C" fn act_set_url(this: u64, _: u64, t: u64) {
    act_retain(t);
    let old = with_act(this, |s| std::mem::replace(&mut s.webpage_url, t));
    act_release(old);
}
unsafe extern "C" fn act_url(this: u64, _: u64) -> u64 { with_act(this, |s| s.webpage_url) }
unsafe extern "C" fn act_set_ref_url(this: u64, _: u64, t: u64) {
    act_retain(t);
    let old = with_act(this, |s| std::mem::replace(&mut s.referrer_url, t));
    act_release(old);
}
unsafe extern "C" fn act_ref_url(this: u64, _: u64) -> u64 { with_act(this, |s| s.referrer_url) }
unsafe extern "C" fn act_set_needs_save(this: u64, _: u64, v: u8) { with_act(this, |s| s.needs_save = v != 0); }
unsafe extern "C" fn act_needs_save(this: u64, _: u64) -> u64 { yes(with_act(this, |s| s.needs_save)) }
unsafe extern "C" fn act_set_handoff(this: u64, _: u64, v: u8) { with_act(this, |s| s.eligible_handoff = v != 0); }
unsafe extern "C" fn act_handoff(this: u64, _: u64) -> u64 { yes(with_act(this, |s| s.eligible_handoff)) }
unsafe extern "C" fn act_set_search(this: u64, _: u64, v: u8) { with_act(this, |s| s.eligible_search = v != 0); }
unsafe extern "C" fn act_search(this: u64, _: u64) -> u64 { yes(with_act(this, |s| s.eligible_search)) }
unsafe extern "C" fn act_set_public(this: u64, _: u64, v: u8) { with_act(this, |s| s.eligible_public = v != 0); }
unsafe extern "C" fn act_public(this: u64, _: u64) -> u64 { yes(with_act(this, |s| s.eligible_public)) }
unsafe extern "C" fn act_set_delegate(this: u64, _: u64, d: u64) { with_act(this, |s| s.delegate = d); }
unsafe extern "C" fn act_delegate(this: u64, _: u64) -> u64 { with_act(this, |s| s.delegate) }
unsafe extern "C" fn act_become(this: u64, _: u64) { with_act(this, |s| if !s.invalidated { s.current = true; }); }
unsafe extern "C" fn act_resign(this: u64, _: u64) { with_act(this, |s| s.current = false); }
unsafe extern "C" fn act_invalidate(this: u64, _: u64) {
    with_act(this, |s| { s.current = false; s.invalidated = true; s.needs_save = false; });
}
unsafe extern "C" fn act_dealloc(this: u64, _sel: u64) {
    if let Some(s) = USER_ACTIVITIES.lock().unwrap_or_else(|e| e.into_inner()).remove(&this) {
        for p in [s.activity_type, s.title, s.user_info, s.webpage_url, s.referrer_url] {
            act_release(p);
        }
    }
    objc::destruct_and_free_object(this);
}
unsafe extern "C" fn act_nop1(_t: u64, _: u64, _: u64) {}
unsafe extern "C" fn act_no(_t: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn act_nil(_t: u64, _: u64) -> u64 { 0 }

unsafe extern "C" fn cred_make(_c: u64, _: u64, user: u64, pass: u64, _pers: i64) -> u64 {
    let obj = objc::msg_send(class("NSURLCredential"), "new", &[]);
    put(obj, Boxy { a: user, b: pass, ..empty() });
    autorelease(obj)
}
unsafe extern "C" fn cred_user(this: u64, _: u64) -> u64 { slot(this).a }
unsafe extern "C" fn cred_pass(this: u64, _: u64) -> u64 { slot(this).b }
unsafe extern "C" fn cred_has(this: u64, _: u64) -> u64 { yes(slot(this).b != 0) }

// ---- Immortal compiler-emitted NSConstant* literals (__DATA_CONST) ----
unsafe extern "C" fn const_retain(this: u64, _: u64) -> u64 { this }
unsafe extern "C" fn const_copy_z(this: u64, _: u64, _z: u64) -> u64 { this }
unsafe extern "C" fn const_nop(_this: u64, _: u64) {}
unsafe extern "C" fn const_rc(_this: u64, _: u64) -> u64 { u64::MAX }
// NSConstantIntegerNumber: { isa(0), const char *encoding(8), int64_t value(16) }
unsafe extern "C" fn const_int_val(this: u64, _: u64) -> u64 { *((this as *const u64).add(2)) }
unsafe extern "C" fn const_int_bool(this: u64, _: u64) -> u64 { yes(const_int_val(this, 0) != 0) }
unsafe extern "C" fn const_int_dbl(this: u64, _: u64) -> f64 { const_int_val(this, 0) as i64 as f64 }
// NSConstantDoubleNumber: { isa(0), double value(8) }
unsafe extern "C" fn const_dbl_val(this: u64, _: u64) -> f64 { *((this as *const f64).add(1)) }
unsafe extern "C" fn const_dbl_flt(this: u64, _: u64) -> f32 { const_dbl_val(this, 0) as f32 }
unsafe extern "C" fn const_dbl_int(this: u64, _: u64) -> u64 { const_dbl_val(this, 0) as i64 as u64 }
unsafe extern "C" fn const_dbl_bool(this: u64, _: u64) -> u64 { yes(const_dbl_val(this, 0) != 0.0) }
// NSConstantArray: { isa(0), NSUInteger count(8), const id *objects(16) }
unsafe extern "C" fn const_arr_count(this: u64, _: u64) -> u64 { *((this as *const u64).add(1)) }
unsafe extern "C" fn const_arr_at(this: u64, _: u64, i: u64) -> u64 {
    let n = const_arr_count(this, 0);
    let ptr = *((this as *const *const u64).add(2));
    if i < n && !ptr.is_null() { *ptr.add(i as usize) } else { 0 }
}
unsafe extern "C" fn const_arr_first(this: u64, _: u64) -> u64 { const_arr_at(this, 0, 0) }
unsafe extern "C" fn const_arr_last(this: u64, _: u64) -> u64 {
    let n = const_arr_count(this, 0);
    if n > 0 { const_arr_at(this, 0, n - 1) } else { 0 }
}
// NSConstantDictionary: { isa(0), uint64_t options(8), NSUInteger count(16), const id *keys(24), const id *objects(32) }
unsafe extern "C" fn const_dict_count(this: u64, _: u64) -> u64 { *((this as *const u64).add(2)) }
unsafe extern "C" fn const_dict_get(this: u64, _: u64, key: u64) -> u64 {
    let n = const_dict_count(this, 0) as usize;
    let keys = *((this as *const *const u64).add(3));
    let vals = *((this as *const *const u64).add(4));
    if keys.is_null() || vals.is_null() { return 0; }
    for i in 0..n {
        let k = *keys.add(i);
        if k == key || (k != 0 && key != 0 && objc::msg_send(k, "isEqual:", &[key]) != 0) {
            return *vals.add(i);
        }
    }
    0
}
unsafe extern "C" fn const_dict_keys(this: u64, _: u64) -> u64 {
    let n = const_dict_count(this, 0) as usize;
    let keys = *((this as *const *const u64).add(3));
    if keys.is_null() || n == 0 { return autorelease(bridge::arr_new(&[], false) as u64); }
    let mut items = Vec::with_capacity(n);
    for i in 0..n { items.push(*keys.add(i) as _); }
    autorelease(bridge::arr_new(&items, false) as u64)
}
unsafe extern "C" fn const_dict_vals(this: u64, _: u64) -> u64 {
    let n = const_dict_count(this, 0) as usize;
    let vals = *((this as *const *const u64).add(4));
    if vals.is_null() || n == 0 { return autorelease(bridge::arr_new(&[], false) as u64); }
    let mut items = Vec::with_capacity(n);
    for i in 0..n { items.push(*vals.add(i) as _); }
    autorelease(bridge::arr_new(&items, false) as u64)
}
unsafe extern "C" fn const_dict_enum(this: u64, _: u64, block: u64) {
    if block == 0 { return; }
    let invoke = *((block as *const u64).add(2));
    if invoke == 0 { return; }
    let invoke = crate::rosetta::bridge::ensure_host_callable(invoke);
    let f: unsafe extern "C" fn(u64, u64, u64, *mut u8) = std::mem::transmute(invoke);
    let n = const_dict_count(this, 0) as usize;
    let keys = *((this as *const *const u64).add(3));
    let vals = *((this as *const *const u64).add(4));
    if keys.is_null() || vals.is_null() { return; }
    let mut stop: u8 = 0;
    for i in 0..n {
        f(block, *keys.add(i), *vals.add(i), &mut stop);
        if stop != 0 { break; }
    }
}

// ---- Key-Value Coding (KVC) and Key-Value Observing (KVO) on NSObject ----

#[derive(Clone)]
struct KvoObserver {
    target: u64,
    key_path: String,
    observer: u64,
    options: u64,
    context: u64,
}

static KVO_OBSERVERS: LazyLock<Mutex<Vec<KvoObserver>>> = LazyLock::new(|| Mutex::new(Vec::new()));
/// Pending `old` values captured during `willChangeValueForKey:` for delivery in `didChangeValueForKey:`.
static KVO_PENDING: LazyLock<Mutex<HashMap<(u64, String), Vec<(usize, u64)>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
/// KVC backing store for dynamic keys set via `setValue:forKey:` when no setter exists.
static KVC_STORE: LazyLock<Mutex<HashMap<(u64, String), u64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

unsafe fn call_kvc_getter(this: u64, sel_name: &str) -> Option<u64> {
    let sel = objc::selector(sel_name);
    let (imp, types) = objc::find_method_info(this, sel)?;
    if imp == 0 {
        return None;
    }
    let ret = types.trim_start_matches(|c: char| matches!(c, 'r' | 'n' | 'N' | 'o' | 'O' | 'R' | 'V'));
    match ret.as_bytes().first().copied() {
        None | Some(b'@') | Some(b'#') => Some(objc::msg_send_sel(this, sel, &[])),
        Some(b'B') | Some(b'c') => {
            let v = objc::msg_send_sel(this, sel, &[]) as i8 as i64;
            Some(autorelease(bridge::num_i64(v) as u64))
        }
        Some(b'C') => {
            let v = objc::msg_send_sel(this, sel, &[]) as u8 as i64;
            Some(autorelease(bridge::num_i64(v) as u64))
        }
        Some(b's') => {
            let v = objc::msg_send_sel(this, sel, &[]) as i16 as i64;
            Some(autorelease(bridge::num_i64(v) as u64))
        }
        Some(b'S') => {
            let v = objc::msg_send_sel(this, sel, &[]) as u16 as i64;
            Some(autorelease(bridge::num_i64(v) as u64))
        }
        Some(b'i') => {
            let v = objc::msg_send_sel(this, sel, &[]) as i32 as i64;
            Some(autorelease(bridge::num_i64(v) as u64))
        }
        Some(b'I') => {
            let v = objc::msg_send_sel(this, sel, &[]) as u32 as i64;
            Some(autorelease(bridge::num_i64(v) as u64))
        }
        Some(b'q') | Some(b'l') | Some(b'Q') | Some(b'L') => {
            let v = objc::msg_send_sel(this, sel, &[]) as i64;
            Some(autorelease(bridge::num_i64(v) as u64))
        }
        Some(b'd') => {
            let f: unsafe extern "C" fn(u64, u64) -> f64 = std::mem::transmute(imp);
            Some(autorelease(bridge::num_f64(f(this, sel)) as u64))
        }
        Some(b'f') => {
            let f: unsafe extern "C" fn(u64, u64) -> f32 = std::mem::transmute(imp);
            Some(autorelease(bridge::num_f64(f(this, sel) as f64) as u64))
        }
        _ => None,
    }
}

unsafe extern "C" fn value_for_key(this: u64, _: u64, key: u64) -> u64 {
    if this == 0 || key == 0 {
        return 0;
    }
    let name = text(key);
    if name.is_empty() {
        return 0;
    }
    if name == "self" {
        return this;
    }
    if bridge::dict_count(this as _) > 0 || objc::class_name_of_object(this).contains("Dictionary") {
        return objc::msg_send(this, "objectForKey:", &[key]);
    }
    if let Some(v) = call_kvc_getter(this, &name) {
        return v;
    }
    let cap = capitalize_first(&name);
    if let Some(v) = call_kvc_getter(this, &format!("is{cap}")) {
        return v;
    }
    if let Some(v) = call_kvc_getter(this, &format!("get{cap}")) {
        return v;
    }
    if let Some(&v) = KVC_STORE.lock().unwrap_or_else(|e| e.into_inner()).get(&(this, name)) {
        return v;
    }
    0
}

unsafe extern "C" fn set_value_for_key(this: u64, _: u64, value: u64, key: u64) {
    if this == 0 || key == 0 {
        return;
    }
    let name = text(key);
    if name.is_empty() {
        return;
    }
    objc::msg_send(this, "willChangeValueForKey:", &[key]);
    if bridge::is_mutable(this as _) || objc::class_name_of_object(this).contains("MutableDictionary") {
        if value != 0 {
            objc::msg_send(this, "setObject:forKey:", &[value, key]);
        } else {
            objc::msg_send(this, "removeObjectForKey:", &[key]);
        }
    } else {
        let setter = format!("set{}:", capitalize_first(&name));
        let sel = objc::selector(&setter);
        if let Some((imp, _)) = objc::find_method_info(this, sel) {
            if imp != 0 {
                objc::msg_send_sel(this, sel, &[value]);
                objc::msg_send(this, "didChangeValueForKey:", &[key]);
                return;
            }
        }
        let mut store = KVC_STORE.lock().unwrap_or_else(|e| e.into_inner());
        if value != 0 {
            bridge::retain(value as _);
            if let Some(old) = store.insert((this, name), value) {
                if old != 0 {
                    bridge::release(old as _);
                }
            }
        } else if let Some(old) = store.remove(&(this, name)) {
            if old != 0 {
                bridge::release(old as _);
            }
        }
    }
    objc::msg_send(this, "didChangeValueForKey:", &[key]);
}

unsafe extern "C" fn value_for_key_path(this: u64, _: u64, path: u64) -> u64 {
    if this == 0 || path == 0 {
        return 0;
    }
    let kp = text(path);
    if !kp.contains('.') {
        return objc::msg_send(this, "valueForKey:", &[path]);
    }
    let mut cur = this;
    for seg in kp.split('.') {
        if cur == 0 {
            return 0;
        }
        let k = ns_kept(seg);
        cur = objc::msg_send(cur, "valueForKey:", &[k]);
        release_msg(k);
    }
    cur
}

unsafe extern "C" fn set_value_for_key_path(this: u64, _: u64, value: u64, path: u64) {
    if this == 0 || path == 0 {
        return;
    }
    let kp = text(path);
    match kp.rsplit_once('.') {
        None => {
            objc::msg_send(this, "setValue:forKey:", &[value, path]);
        }
        Some((prefix, last)) => {
            let pk = ns_kept(prefix);
            let target = objc::msg_send(this, "valueForKeyPath:", &[pk]);
            release_msg(pk);
            if target != 0 {
                let lk = ns_kept(last);
                objc::msg_send(target, "setValue:forKey:", &[value, lk]);
                release_msg(lk);
            }
        }
    }
}

unsafe extern "C" fn value_for_undefined_key(_this: u64, _: u64, _key: u64) -> u64 { 0 }
unsafe extern "C" fn set_value_for_undefined_key(_this: u64, _: u64, _value: u64, _key: u64) {}
unsafe extern "C" fn set_nil_value_for_key(_this: u64, _: u64, _key: u64) {}

unsafe fn kvo_val_or_null(v: u64) -> u64 {
    if v != 0 {
        v
    } else {
        objc::msg_send(class("NSNull"), "null", &[])
    }
}

unsafe fn build_change_dict(old_val: Option<u64>, new_val: Option<u64>, is_prior: bool) -> u64 {
    let dict = bridge::dict_new(true) as u64;
    let kind_k = ns_kept("kind");
    let kind_v = bridge::num_i64(1) as u64; // NSKeyValueChangeSetting
    bridge::dict_set(dict as _, kind_k as _, kind_v as _);
    release_msg(kind_k);
    bridge::release(kind_v as _);
    if let Some(ov) = old_val {
        let k = ns_kept("old");
        bridge::dict_set(dict as _, k as _, kvo_val_or_null(ov) as _);
        release_msg(k);
    }
    if let Some(nv) = new_val {
        let k = ns_kept("new");
        bridge::dict_set(dict as _, k as _, kvo_val_or_null(nv) as _);
        release_msg(k);
    }
    if is_prior {
        let k = ns_kept("notificationIsPrior");
        let v = objc::msg_send(class("NSNumber"), "numberWithBool:", &[1]);
        bridge::dict_set(dict as _, k as _, v as _);
        release_msg(k);
    }
    autorelease(dict)
}

unsafe extern "C" fn kvo_add_observer(this: u64, _: u64, observer: u64, key_path: u64, options: u64, context: u64) {
    if this == 0 || observer == 0 || key_path == 0 {
        return;
    }
    let kp = text(key_path);
    KVO_OBSERVERS.lock().unwrap_or_else(|e| e.into_inner()).push(KvoObserver {
        target: this,
        key_path: kp.clone(),
        observer,
        options,
        context,
    });
    // NSKeyValueObservingOptionInitial = 1 << 2 (0x4)
    if (options & 4) != 0 {
        let new_val = if (options & 1) != 0 {
            Some(objc::msg_send(this, "valueForKeyPath:", &[key_path]))
        } else {
            None
        };
        let change = build_change_dict(None, new_val, false);
        objc::msg_send(
            observer,
            "observeValueForKeyPath:ofObject:change:context:",
            &[key_path, this, change, context],
        );
    }
}

unsafe extern "C" fn kvo_remove_observer(this: u64, _: u64, observer: u64, key_path: u64) {
    let kp = text(key_path);
    let mut g = KVO_OBSERVERS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pos) = g.iter().rposition(|o| o.target == this && o.observer == observer && o.key_path == kp) {
        g.remove(pos);
    }
}

unsafe extern "C" fn kvo_remove_observer_ctx(this: u64, _: u64, observer: u64, key_path: u64, context: u64) {
    let kp = text(key_path);
    let mut g = KVO_OBSERVERS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pos) = g
        .iter()
        .rposition(|o| o.target == this && o.observer == observer && o.key_path == kp && o.context == context)
    {
        g.remove(pos);
    }
}

fn key_matches(key_path: &str, key: &str) -> bool {
    key_path == key || key_path.starts_with(&format!("{key}."))
}

unsafe extern "C" fn kvo_will_change(this: u64, _: u64, key: u64) {
    if this == 0 || key == 0 {
        return;
    }
    let k = text(key);
    let matching: Vec<(usize, KvoObserver)> = KVO_OBSERVERS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .enumerate()
        .filter(|(_, o)| o.target == this && key_matches(&o.key_path, &k))
        .map(|(i, o)| (i, o.clone()))
        .collect();
    if matching.is_empty() {
        return;
    }
    let mut saved = Vec::new();
    for (idx, obs) in &matching {
        let old_val = if (obs.options & 2) != 0 {
            let kp_ns = ns_kept(&obs.key_path);
            let v = objc::msg_send(this, "valueForKeyPath:", &[kp_ns]);
            release_msg(kp_ns);
            saved.push((*idx, v));
            Some(v)
        } else {
            None
        };
        // NSKeyValueObservingOptionPrior = 1 << 3 (0x8)
        if (obs.options & 8) != 0 {
            let kp_ns = ns_kept(&obs.key_path);
            let change = build_change_dict(old_val, None, true);
            objc::msg_send(
                obs.observer,
                "observeValueForKeyPath:ofObject:change:context:",
                &[kp_ns, this, change, obs.context],
            );
            release_msg(kp_ns);
        }
    }
    if !saved.is_empty() {
        KVO_PENDING.lock().unwrap_or_else(|e| e.into_inner()).insert((this, k), saved);
    }
}

unsafe extern "C" fn kvo_did_change(this: u64, _: u64, key: u64) {
    if this == 0 || key == 0 {
        return;
    }
    let k = text(key);
    let saved = KVO_PENDING.lock().unwrap_or_else(|e| e.into_inner()).remove(&(this, k.clone())).unwrap_or_default();
    let matching: Vec<(usize, KvoObserver)> = KVO_OBSERVERS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .enumerate()
        .filter(|(_, o)| o.target == this && key_matches(&o.key_path, &k))
        .map(|(i, o)| (i, o.clone()))
        .collect();
    for (idx, obs) in matching {
        let old_val = if (obs.options & 2) != 0 {
            Some(saved.iter().find(|(i, _)| *i == idx).map(|(_, v)| *v).unwrap_or(0))
        } else {
            None
        };
        let kp_ns = ns_kept(&obs.key_path);
        let new_val = if (obs.options & 1) != 0 {
            Some(objc::msg_send(this, "valueForKeyPath:", &[kp_ns]))
        } else {
            None
        };
        let change = build_change_dict(old_val, new_val, false);
        objc::msg_send(
            obs.observer,
            "observeValueForKeyPath:ofObject:change:context:",
            &[kp_ns, this, change, obs.context],
        );
        release_msg(kp_ns);
    }
}

unsafe extern "C" fn kvo_observe_default(_this: u64, _: u64, _kp: u64, _obj: u64, _change: u64, _ctx: u64) {}
unsafe extern "C" fn kvo_auto_notify(_cls: u64, _: u64, _key: u64) -> u64 { 1 }
unsafe extern "C" fn obj_class_for_coder(this: u64, _: u64) -> u64 { objc::object_get_class(this) }
unsafe extern "C" fn cls_class_for_coder(cls: u64, _: u64) -> u64 { cls }
unsafe extern "C" fn obj_self_arg(this: u64, _: u64, _arg: u64) -> u64 { this }

// ----- NSAppleEventManager / NSAppleEventDescriptor -----

#[derive(Default, Clone)]
struct AeDesc {
    str_val: String,
    int_val: i32,
    bool_val: bool,
    params: std::collections::HashMap<u32, u64>,
    items: Vec<u64>,
}

static AE_DESCS: LazyLock<Mutex<std::collections::HashMap<u64, AeDesc>>> = LazyLock::new(Default::default);
static AE_HANDLERS: LazyLock<Mutex<std::collections::HashMap<(u32, u32), (u64, u64)>>> = LazyLock::new(Default::default);
static AEM_INST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

unsafe extern "C" fn aed_null(cls: u64, _: u64) -> u64 {
    let o = objc::msg_send(cls, "alloc", &[]);
    let o = objc::msg_send(o, "init", &[]);
    AE_DESCS.lock().unwrap_or_else(|e| e.into_inner()).insert(o, AeDesc::default());
    autorelease(o)
}
unsafe extern "C" fn aed_with_str(cls: u64, _: u64, s: u64) -> u64 {
    let o = aed_null(cls, 0);
    AE_DESCS.lock().unwrap_or_else(|e| e.into_inner()).entry(o).or_default().str_val = text(s);
    o
}
unsafe extern "C" fn aed_with_i32(cls: u64, _: u64, v: i32) -> u64 {
    let o = aed_null(cls, 0);
    AE_DESCS.lock().unwrap_or_else(|e| e.into_inner()).entry(o).or_default().int_val = v;
    o
}
unsafe extern "C" fn aed_with_bool(cls: u64, _: u64, v: u8) -> u64 {
    let o = aed_null(cls, 0);
    AE_DESCS.lock().unwrap_or_else(|e| e.into_inner()).entry(o).or_default().bool_val = v != 0;
    o
}
unsafe extern "C" fn aed_list(cls: u64, _: u64) -> u64 { aed_null(cls, 0) }
unsafe extern "C" fn aed_str(this: u64, _: u64) -> u64 {
    let s = AE_DESCS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|d| d.str_val.clone()).unwrap_or_default();
    ns(&s)
}
unsafe extern "C" fn aed_i32(this: u64, _: u64) -> i32 {
    AE_DESCS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|d| d.int_val).unwrap_or(0)
}
unsafe extern "C" fn aed_bool(this: u64, _: u64) -> u8 {
    u8::from(AE_DESCS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|d| d.bool_val).unwrap_or(false))
}
unsafe extern "C" fn aed_param(this: u64, _: u64, kw: u32) -> u64 {
    AE_DESCS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).and_then(|d| d.params.get(&kw).copied()).unwrap_or(0)
}
unsafe extern "C" fn aed_set_param(this: u64, _: u64, desc: u64, kw: u32) {
    if desc != 0 { objc::msg_send(desc, "retain", &[]); }
    AE_DESCS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().params.insert(kw, desc);
}
unsafe extern "C" fn aed_count(this: u64, _: u64) -> i64 {
    AE_DESCS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|d| d.items.len() as i64).unwrap_or(0)
}
unsafe extern "C" fn aed_at(this: u64, _: u64, idx: i64) -> u64 {
    if idx <= 0 { return 0; }
    AE_DESCS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).and_then(|d| d.items.get((idx - 1) as usize).copied()).unwrap_or(0)
}
unsafe extern "C" fn aed_insert(this: u64, _: u64, desc: u64, idx: i64) {
    if desc != 0 { objc::msg_send(desc, "retain", &[]); }
    let mut g = AE_DESCS.lock().unwrap_or_else(|e| e.into_inner());
    let items = &mut g.entry(this).or_default().items;
    if idx <= 0 || (idx as usize) > items.len() {
        items.push(desc);
    } else {
        items.insert((idx - 1) as usize, desc);
    }
}
unsafe extern "C" fn aem_shared(cls: u64, _: u64) -> u64 {
    let cur = AEM_INST.load(std::sync::atomic::Ordering::Acquire);
    if cur != 0 { return cur; }
    let o = objc::msg_send(cls, "alloc", &[]);
    let o = objc::msg_send(o, "init", &[]);
    AEM_INST.store(o, std::sync::atomic::Ordering::Release);
    o
}
unsafe extern "C" fn aem_set_handler(_: u64, _: u64, handler: u64, sel: u64, ev_cls: u32, ev_id: u32) {
    AE_HANDLERS.lock().unwrap_or_else(|e| e.into_inner()).insert((ev_cls, ev_id), (handler, sel));
}
unsafe extern "C" fn aem_rm_handler(_: u64, _: u64, ev_cls: u32, ev_id: u32) {
    AE_HANDLERS.lock().unwrap_or_else(|e| e.into_inner()).remove(&(ev_cls, ev_id));
}
unsafe extern "C" fn aem_cur(_: u64, _: u64) -> u64 { 0 }

static VT_MAP: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
unsafe extern "C" fn vt_set(_c: u64, _: u64, tr: u64, name: u64) {
    let k = text(name);
    if !k.is_empty() {
        let mut g = VT_MAP.lock().unwrap_or_else(|e| e.into_inner());
        if tr == 0 { g.remove(&k); } else { objc::msg_send(tr, "retain", &[]); g.insert(k, tr); }
    }
}
unsafe extern "C" fn vt_get(_c: u64, _: u64, name: u64) -> u64 {
    let k = text(name);
    if let Some(&tr) = VT_MAP.lock().unwrap_or_else(|e| e.into_inner()).get(&k) {
        return tr;
    }
    let obj = objc::msg_send(class("NSValueTransformer"), "new", &[]);
    autorelease(obj)
}
unsafe extern "C" fn vt_names(_c: u64, _: u64) -> u64 {
    let keys: Vec<u64> = VT_MAP.lock().unwrap_or_else(|e| e.into_inner()).keys().map(|k| ns_kept(k)).collect();
    let ptrs: Vec<bridge::Obj> = keys.iter().map(|&k| k as bridge::Obj).collect();
    let arr = bridge::arr_new(&ptrs, false);
    for k in keys { release_msg(k); }
    autorelease(arr as u64)
}
unsafe extern "C" fn vt_cls(_c: u64, _: u64) -> u64 { objc::nsobject() }
unsafe extern "C" fn vt_rev_ok(_c: u64, _: u64) -> u8 { 1 }
unsafe extern "C" fn vt_transform(_t: u64, _: u64, val: u64) -> u64 { val }

static CONN_ROOTS: LazyLock<Mutex<HashMap<u64, u64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static DEFAULT_CONN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
unsafe extern "C" fn conn_default(cls: u64, _: u64) -> u64 {
    let cur = DEFAULT_CONN.load(std::sync::atomic::Ordering::Acquire);
    if cur != 0 { return cur; }
    let c = objc::msg_send(cls, "new", &[]);
    let _ = DEFAULT_CONN.compare_exchange(0, c, std::sync::atomic::Ordering::AcqRel, std::sync::atomic::Ordering::Acquire);
    DEFAULT_CONN.load(std::sync::atomic::Ordering::Acquire)
}
unsafe extern "C" fn conn_service(cls: u64, _: u64, _name: u64, root: u64) -> u64 {
    let c = objc::msg_send(cls, "new", &[]);
    if root != 0 {
        objc::msg_send(root, "retain", &[]);
        CONN_ROOTS.lock().unwrap_or_else(|e| e.into_inner()).insert(c, root);
    }
    autorelease(c)
}
unsafe extern "C" fn conn_ports(cls: u64, _: u64, _r: u64, _s: u64) -> u64 {
    autorelease(objc::msg_send(cls, "new", &[]))
}
unsafe extern "C" fn conn_init(this: u64, _: u64) -> u64 { this }
unsafe extern "C" fn conn_init2(this: u64, _: u64, _r: u64, _s: u64) -> u64 { this }
unsafe extern "C" fn conn_set_root(this: u64, _: u64, root: u64) {
    if root != 0 { objc::msg_send(root, "retain", &[]); }
    CONN_ROOTS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, root);
}
unsafe extern "C" fn conn_root(this: u64, _: u64) -> u64 {
    CONN_ROOTS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).copied().unwrap_or(0)
}
unsafe extern "C" fn conn_reg_name(_this: u64, _: u64, _name: u64) -> u8 { 1 }
unsafe extern "C" fn conn_nop0(_this: u64, _: u64) {}
unsafe extern "C" fn conn_nop1(_this: u64, _: u64, _a: u64) {}
unsafe extern "C" fn conn_nop2(_this: u64, _: u64, _a: u64, _b: u64) {}
unsafe extern "C" fn conn_nop_f64(_this: u64, _: u64, _a: f64) {}
unsafe extern "C" fn conn_zero_f64(_this: u64, _: u64) -> f64 { 0.0 }
unsafe extern "C" fn conn_nil0(_this: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn conn_nil2(_c: u64, _: u64, _a: u64, _b: u64) -> u64 { 0 }
unsafe extern "C" fn conn_yes(_this: u64, _: u64) -> u8 { 1 }
unsafe extern "C" fn conn_no(_this: u64, _: u64) -> u8 { 0 }

// ---------------------------------------------------------------- NSNetServiceBrowser & NSNetService (mDNS / Avahi)

#[derive(Clone, Default)]
struct NetBrowser {
    delegate: u64,
    p2p: bool,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
static NET_BROWSERS: LazyLock<Mutex<HashMap<u64, NetBrowser>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Clone, Default)]
struct NetSvc {
    delegate: u64,
    p2p: bool,
    domain: String,
    stype: String,
    name: String,
    host: String,
    port: i32,
    addrs: Vec<Vec<u8>>,
    txt: Vec<u8>,
}
static NET_SVCS: LazyLock<Mutex<HashMap<u64, NetSvc>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

unsafe extern "C" fn nsb_init(this: u64, _: u64) -> u64 {
    NET_BROWSERS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default();
    this
}
unsafe extern "C" fn nsb_set_del(this: u64, _: u64, d: u64) {
    NET_BROWSERS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().delegate = d;
}
unsafe extern "C" fn nsb_del(this: u64, _: u64) -> u64 {
    NET_BROWSERS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|b| b.delegate).unwrap_or(0)
}
unsafe extern "C" fn nsb_get_p2p(this: u64, _: u64) -> u8 {
    u8::from(NET_BROWSERS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|b| b.p2p).unwrap_or(false))
}
unsafe extern "C" fn nsb_set_p2p(this: u64, _: u64, v: u8) {
    NET_BROWSERS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().p2p = v != 0;
}
unsafe extern "C" fn nsb_search_domains(this: u64, _: u64) {
    let del = nsb_del(this, 0);
    if del != 0 {
        let sel = objc::selector("netServiceBrowserWillSearch:");
        if objc::msg_send(del, "respondsToSelector:", &[sel]) != 0 {
            objc::msg_send(del, "netServiceBrowserWillSearch:", &[this]);
        }
        let sel2 = objc::selector("netServiceBrowser:didFindDomain:moreComing:");
        if objc::msg_send(del, "respondsToSelector:", &[sel2]) != 0 {
            objc::msg_send(del, "netServiceBrowser:didFindDomain:moreComing:", &[this, ns("local."), 0]);
        }
    }
}
unsafe extern "C" fn nsb_search(this: u64, _: u64, stype: u64, domain: u64) {
    let st = text(stype);
    let dom = {
        let d = text(domain);
        if d.is_empty() { "local.".to_string() } else { d }
    };
    let (del, stop_flag) = {
        let mut g = NET_BROWSERS.lock().unwrap_or_else(|e| e.into_inner());
        let b = g.entry(this).or_default();
        b.stop.store(false, std::sync::atomic::Ordering::Release);
        (b.delegate, b.stop.clone())
    };
    if del != 0 {
        let sel = objc::selector("netServiceBrowserWillSearch:");
        if objc::msg_send(del, "respondsToSelector:", &[sel]) != 0 {
            objc::msg_send(del, "netServiceBrowserWillSearch:", &[this]);
        }
    }
    // Browse LAN services via avahi-browse if available (non-blocking background thread)
    let svc_type = st.trim_end_matches('.').to_string();
    let browser_id = this;
    std::thread::spawn(move || {
        crate::frameworks::tsd::ensure();
        let Ok(out) = std::process::Command::new("avahi-browse")
            .args(["-p", "-r", "-t", &svc_type])
            .output() else { return };
        if stop_flag.load(std::sync::atomic::Ordering::Acquire) || !out.status.success() {
            return;
        }
        let text_out = String::from_utf8_lossy(&out.stdout);
        let mut found: Vec<NetSvc> = Vec::new();
        for line in text_out.lines() {
            if !line.starts_with("=;") { continue; }
            let parts: Vec<&str> = line.split(';').collect();
            if parts.len() < 10 { continue; }
            let name = parts[3].replace("\\032", " ");
            let stype_f = format!("{}.", parts[4].trim_end_matches('.'));
            let dom_f = format!("{}.", parts[5].trim_end_matches('.'));
            let host = parts[6].to_string();
            let ip = parts[7];
            let port: i32 = parts[8].parse().unwrap_or(0);
            let txt_raw = parts[9];
            let mut txt = Vec::new();
            for piece in txt_raw.split("\" \"") {
                let clean = piece.trim_matches('"');
                if !clean.is_empty() && clean.len() < 255 {
                    txt.push(clean.len() as u8);
                    txt.extend_from_slice(clean.as_bytes());
                }
            }
            let mut addrs = Vec::new();
            if let Ok(v4) = ip.parse::<std::net::Ipv4Addr>() {
                // macOS struct sockaddr_in: len=16, family=AF_INET(2), port(be), addr(be), zero[8]
                let mut sa = [0u8; 16];
                sa[0] = 16;
                sa[1] = 2;
                let pb = (port as u16).to_be_bytes();
                sa[2] = pb[0];
                sa[3] = pb[1];
                sa[4..8].copy_from_slice(&v4.octets());
                addrs.push(sa.to_vec());
            }
            if !found.iter().any(|x| x.name == name && x.port == port) {
                found.push(NetSvc { delegate: 0, p2p: false, domain: dom_f, stype: stype_f, name, host, port, addrs, txt });
            }
        }
        if found.is_empty() || stop_flag.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        let total = found.len();
        for (idx, svc_data) in found.into_iter().enumerate() {
            let more = u64::from(idx + 1 < total);
            let sf = stop_flag.clone();
            crate::frameworks::dispatch::run_on_main(move || {
                if sf.load(std::sync::atomic::Ordering::Acquire) { return; }
                let cur_del = unsafe { nsb_del(browser_id, 0) };
                if cur_del == 0 { return; }
                let sel = objc::selector("netServiceBrowser:didFindService:moreComing:");
                if unsafe { objc::msg_send(cur_del, "respondsToSelector:", &[sel]) } == 0 { return; }
                let obj = unsafe { objc::msg_send(class("NSNetService"), "new", &[]) };
                NET_SVCS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, svc_data);
                unsafe { objc::msg_send(cur_del, "netServiceBrowser:didFindService:moreComing:", &[browser_id, obj, more]) };
                release_msg(obj);
            });
        }
        let _ = dom;
    });
}
unsafe extern "C" fn nsb_stop(this: u64, _: u64) {
    let del = {
        let mut g = NET_BROWSERS.lock().unwrap_or_else(|e| e.into_inner());
        let b = g.entry(this).or_default();
        b.stop.store(true, std::sync::atomic::Ordering::Release);
        b.delegate
    };
    if del != 0 {
        let sel = objc::selector("netServiceBrowserDidStopSearch:");
        if objc::msg_send(del, "respondsToSelector:", &[sel]) != 0 {
            objc::msg_send(del, "netServiceBrowserDidStopSearch:", &[this]);
        }
    }
}

unsafe extern "C" fn ns_init_port(this: u64, _: u64, domain: u64, stype: u64, name: u64, port: i32) -> u64 {
    NET_SVCS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, NetSvc {
        delegate: 0,
        p2p: false,
        domain: text(domain),
        stype: text(stype),
        name: text(name),
        host: String::new(),
        port,
        addrs: Vec::new(),
        txt: Vec::new(),
    });
    this
}
unsafe extern "C" fn ns_init(this: u64, cmd: u64, domain: u64, stype: u64, name: u64) -> u64 {
    ns_init_port(this, cmd, domain, stype, name, -1)
}
unsafe extern "C" fn ns_set_del(this: u64, _: u64, d: u64) {
    NET_SVCS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().delegate = d;
}
unsafe extern "C" fn ns_del(this: u64, _: u64) -> u64 {
    NET_SVCS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.delegate).unwrap_or(0)
}
unsafe extern "C" fn ns_get_p2p(this: u64, _: u64) -> u8 {
    u8::from(NET_SVCS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.p2p).unwrap_or(false))
}
unsafe extern "C" fn ns_set_p2p(this: u64, _: u64, v: u8) {
    NET_SVCS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().p2p = v != 0;
}
unsafe extern "C" fn ns_name(this: u64, _: u64) -> u64 {
    ns(&NET_SVCS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.name.clone()).unwrap_or_default())
}
unsafe extern "C" fn ns_type(this: u64, _: u64) -> u64 {
    ns(&NET_SVCS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.stype.clone()).unwrap_or_default())
}
unsafe extern "C" fn ns_domain(this: u64, _: u64) -> u64 {
    ns(&NET_SVCS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.domain.clone()).unwrap_or_default())
}
unsafe extern "C" fn ns_host(this: u64, _: u64) -> u64 {
    let h = NET_SVCS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.host.clone()).unwrap_or_default();
    if h.is_empty() { 0 } else { ns(&h) }
}
unsafe extern "C" fn ns_port(this: u64, _: u64) -> i64 {
    NET_SVCS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.port as i64).unwrap_or(-1)
}
unsafe extern "C" fn ns_addrs(this: u64, _: u64) -> u64 {
    let addrs = NET_SVCS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.addrs.clone()).unwrap_or_default();
    let objs: Vec<bridge::Obj> = addrs.iter().map(|b| bridge::data_new(b, false)).collect();
    let arr = bridge::arr_new(&objs, false);
    for o in objs { bridge::release(o); }
    autorelease(arr as u64)
}
unsafe extern "C" fn ns_get_txt(this: u64, _: u64) -> u64 {
    let txt = NET_SVCS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.txt.clone()).unwrap_or_default();
    if txt.is_empty() { 0 } else { autorelease(bridge::data_new(&txt, false) as u64) }
}
unsafe extern "C" fn ns_set_txt(this: u64, _: u64, data: u64) -> u8 {
    let bytes = bridge::data_bytes(data as _).unwrap_or_default();
    NET_SVCS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().txt = bytes;
    1
}
unsafe extern "C" fn ns_publish(this: u64, _: u64) {
    let del = ns_del(this, 0);
    if del != 0 {
        let sel1 = objc::selector("netServiceWillPublish:");
        if objc::msg_send(del, "respondsToSelector:", &[sel1]) != 0 {
            objc::msg_send(del, "netServiceWillPublish:", &[this]);
        }
        let sel2 = objc::selector("netServiceDidPublish:");
        if objc::msg_send(del, "respondsToSelector:", &[sel2]) != 0 {
            objc::msg_send(del, "netServiceDidPublish:", &[this]);
        }
    }
}
unsafe extern "C" fn ns_publish_opts(this: u64, cmd: u64, _opts: u64) { ns_publish(this, cmd); }
unsafe extern "C" fn ns_resolve(this: u64, _: u64) {
    let del = ns_del(this, 0);
    if del != 0 {
        let sel1 = objc::selector("netServiceWillResolve:");
        if objc::msg_send(del, "respondsToSelector:", &[sel1]) != 0 {
            objc::msg_send(del, "netServiceWillResolve:", &[this]);
        }
        let has_addr = NET_SVCS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| !s.addrs.is_empty()).unwrap_or(false);
        if has_addr {
            let sel2 = objc::selector("netServiceDidResolveAddress:");
            if objc::msg_send(del, "respondsToSelector:", &[sel2]) != 0 {
                objc::msg_send(del, "netServiceDidResolveAddress:", &[this]);
            }
        }
    }
}
unsafe extern "C" fn ns_resolve_to(this: u64, cmd: u64, _to: f64) { ns_resolve(this, cmd); }
unsafe extern "C" fn ns_stop(this: u64, _: u64) {
    let del = ns_del(this, 0);
    if del != 0 {
        let sel = objc::selector("netServiceDidStop:");
        if objc::msg_send(del, "respondsToSelector:", &[sel]) != 0 {
            objc::msg_send(del, "netServiceDidStop:", &[this]);
        }
    }
}
unsafe extern "C" fn ns_get_streams(_this: u64, _: u64, i: *mut u64, o: *mut u64) -> u8 {
    if !i.is_null() { *i = 0; }
    if !o.is_null() { *o = 0; }
    0
}
unsafe extern "C" fn ns_txt_dict(_cls: u64, _: u64, data: u64) -> u64 {
    let bytes = bridge::data_bytes(data as _).unwrap_or_default();
    let mut keys = Vec::new();
    let mut vals = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let len = bytes[i] as usize;
        i += 1;
        if i + len > bytes.len() { break; }
        let entry = &bytes[i..i + len];
        i += len;
        if let Some(eq) = entry.iter().position(|&b| b == b'=') {
            let k = String::from_utf8_lossy(&entry[..eq]);
            keys.push(bridge::str_new(&k, false));
            vals.push(bridge::data_new(&entry[eq + 1..], false));
        } else if !entry.is_empty() {
            let k = String::from_utf8_lossy(entry);
            keys.push(bridge::str_new(&k, false));
            vals.push(bridge::data_new(&[], false));
        }
    }
    let d = bridge::dict_from(&keys, &vals, false);
    for p in keys.into_iter().chain(vals) { bridge::release(p); }
    autorelease(d as u64)
}
unsafe extern "C" fn ns_txt_data(_cls: u64, _: u64, dict: u64) -> u64 {
    let mut out = Vec::new();
    for (k, v) in bridge::dict_pairs(dict as _) {
        let ks = text(k as u64);
        let vb = bridge::data_bytes(v as _).unwrap_or_else(|| text(v as u64).into_bytes());
        let mut entry = ks.into_bytes();
        entry.push(b'=');
        entry.extend_from_slice(&vb);
        if entry.len() < 256 {
            out.push(entry.len() as u8);
            out.extend_from_slice(&entry);
        }
    }
    autorelease(bridge::data_new(&out, false) as u64)
}

// ---- NSXMLNode / NSXMLElement / NSXMLDocument (real XML DOM + XPath) ----

#[derive(Clone, Default)]
struct XmlNode {
    kind: u64, // 1=Doc, 2=Element, 3=Attribute, 7=Text
    name: String,
    uri: String,
    text: String,
    attrs: Vec<u64>,
    children: Vec<u64>,
    parent: u64,
}
static XML_NODES: LazyLock<Mutex<HashMap<u64, XmlNode>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn reg_xml() {
    let _ = Class::new("NSXMLNode", "NSObject")
        .inst("kind", xml_kind as *const (), "Q@:")
        .inst("name", xml_name as *const (), "@@:")
        .inst("localName", xml_local_name as *const (), "@@:")
        .inst("prefix", xml_prefix as *const (), "@@:")
        .inst("URI", xml_uri as *const (), "@@:")
        .inst("stringValue", xml_string_val as *const (), "@@:")
        .inst("objectValue", xml_string_val as *const (), "@@:")
        .inst("parent", xml_parent as *const (), "@@:")
        .inst("rootDocument", xml_root_doc as *const (), "@@:")
        .inst("index", xml_index as *const (), "Q@:")
        .inst("level", xml_level as *const (), "Q@:")
        .inst("nextSibling", xml_next_sibling as *const (), "@@:")
        .inst("previousSibling", xml_prev_sibling as *const (), "@@:")
        .inst("children", xml_children as *const (), "@@:")
        .inst("childCount", xml_child_count as *const (), "Q@:")
        .inst("childAtIndex:", xml_child_at as *const (), "@@:Q")
        .inst("nodesForXPath:error:", xml_xpath as *const (), "@@:@^@")
        .inst("XMLString", xml_to_string as *const (), "@@:")
        .inst("description", xml_to_string as *const (), "@@:");
    let _ = Class::new("NSXMLElement", "NSXMLNode")
        .inst("initWithName:", xml_elem_init as *const (), "@@:@")
        .inst("initWithName:stringValue:", xml_elem_init_val as *const (), "@@:@@")
        .inst("elementsForName:", xml_elems_for_name as *const (), "@@:@")
        .inst("elementsForLocalName:URI:", xml_elems_for_local_uri as *const (), "@@:@@")
        .inst("attributeForName:", xml_attr_for_name as *const (), "@@:@")
        .inst("attributeForLocalName:URI:", xml_attr_for_local_uri as *const (), "@@:@@")
        .inst("attributes", xml_attributes as *const (), "@@:");
    let _ = Class::new("NSXMLDocument", "NSXMLNode")
        .inst("initWithData:options:error:", xml_doc_init_data as *const (), "@@:@Q^@")
        .inst("initWithXMLString:options:error:", xml_doc_init_str as *const (), "@@:@Q^@")
        .inst("initWithContentsOfURL:options:error:", xml_doc_init_url as *const (), "@@:@Q^@")
        .inst("rootElement", xml_doc_root as *const (), "@@:")
        .inst("XMLData", xml_doc_data as *const (), "@@:")
        .inst("XMLDataWithOptions:", xml_doc_data_opts as *const (), "@@:Q");
}

fn xml_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'&' {
            if let Some(semi) = s[i..].find(';') {
                let ent = &s[i + 1..i + semi];
                match ent {
                    "amp" => out.push('&'),
                    "lt" => out.push('<'),
                    "gt" => out.push('>'),
                    "quot" => out.push('"'),
                    "apos" => out.push('\''),
                    _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                        if let Some(c) = u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32) {
                            out.push(c);
                        }
                    }
                    _ if ent.starts_with('#') => {
                        if let Some(c) = ent[1..].parse::<u32>().ok().and_then(char::from_u32) {
                            out.push(c);
                        }
                    }
                    _ => {
                        out.push('&');
                        out.push_str(ent);
                        out.push(';');
                    }
                }
                i += semi + 1;
                continue;
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn xml_alloc_node(cls_name: &str, node: XmlNode) -> u64 {
    let obj = unsafe { objc::msg_send(class(cls_name), "alloc", &[]) };
    let obj = unsafe { objc::msg_send(obj, "init", &[]) };
    XML_NODES.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, node);
    obj
}

fn xml_parse_into(doc_obj: u64, src: &str) -> Result<(), String> {
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let mut stack: Vec<(u64, HashMap<String, String>)> = vec![(doc_obj, HashMap::new())];
    while i < bytes.len() {
        if let Some(rel) = src[i..].find('<') {
            if rel > 0 {
                let txt = xml_unescape(&src[i..i + rel]);
                if !txt.is_empty() && stack.len() > 1 {
                    let parent = stack.last().unwrap().0;
                    let tn = xml_alloc_node("NSXMLNode", XmlNode { kind: 7, text: txt, parent, ..Default::default() });
                    if let Some(p) = XML_NODES.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&parent) {
                        p.children.push(tn);
                    }
                }
                i += rel;
            }
            if src[i..].starts_with("<!--") {
                if let Some(end) = src[i + 4..].find("-->") {
                    i += 4 + end + 3;
                    continue;
                } else {
                    break;
                }
            }
            if src[i..].starts_with("<![CDATA[") {
                if let Some(end) = src[i + 9..].find("]]>") {
                    let cdata = src[i + 9..i + 9 + end].to_string();
                    if stack.len() > 1 {
                        let parent = stack.last().unwrap().0;
                        let tn = xml_alloc_node("NSXMLNode", XmlNode { kind: 7, text: cdata, parent, ..Default::default() });
                        if let Some(p) = XML_NODES.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&parent) {
                            p.children.push(tn);
                        }
                    }
                    i += 9 + end + 3;
                    continue;
                } else {
                    break;
                }
            }
            if src[i..].starts_with("<?") {
                if let Some(end) = src[i + 2..].find("?>") {
                    i += 2 + end + 2;
                    continue;
                } else {
                    break;
                }
            }
            if src[i..].starts_with("<!") {
                if let Some(end) = src[i + 2..].find('>') {
                    i += 2 + end + 1;
                    continue;
                } else {
                    break;
                }
            }
            if src[i..].starts_with("</") {
                if let Some(end) = src[i + 2..].find('>') {
                    if stack.len() > 1 {
                        stack.pop();
                    }
                    i += 2 + end + 1;
                    continue;
                } else {
                    break;
                }
            }
            // Start tag
            i += 1;
            let name_start = i;
            while i < bytes.len() && !matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'/') {
                i += 1;
            }
            let tag_name = src[name_start..i].to_string();
            let mut ns_map = stack.last().unwrap().1.clone();
            let mut raw_attrs: Vec<(String, String)> = Vec::new();
            let mut self_closing = false;
            loop {
                while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                if i >= bytes.len() { break; }
                if bytes[i] == b'>' {
                    i += 1;
                    break;
                }
                if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'>' {
                    self_closing = true;
                    i += 2;
                    break;
                }
                let as_ = i;
                while i < bytes.len() && !matches!(bytes[i], b'=' | b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'/') {
                    i += 1;
                }
                let aname = src[as_..i].to_string();
                while i < bytes.len() && bytes[i].is_ascii_whitespace() { i += 1; }
                let mut aval = String::new();
                if i < bytes.len() && bytes[i] == b'=' {
                    i += 1;
                    while i < bytes.len() && bytes[i].is_ascii_whitespace() { i += 1; }
                    if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                        let q = bytes[i];
                        i += 1;
                        let vs = i;
                        while i < bytes.len() && bytes[i] != q { i += 1; }
                        aval = xml_unescape(&src[vs..i]);
                        if i < bytes.len() { i += 1; }
                    }
                }
                if aname == "xmlns" {
                    ns_map.insert(String::new(), aval.clone());
                } else if let Some(pfx) = aname.strip_prefix("xmlns:") {
                    ns_map.insert(pfx.to_string(), aval.clone());
                }
                if !aname.is_empty() {
                    raw_attrs.push((aname, aval));
                }
            }
            let parent = stack.last().unwrap().0;
            let elem_uri = if let Some((pfx, _)) = tag_name.split_once(':') {
                ns_map.get(pfx).cloned().unwrap_or_default()
            } else {
                ns_map.get("").cloned().unwrap_or_default()
            };
            let elem_obj = xml_alloc_node("NSXMLElement", XmlNode { kind: 2, name: tag_name, uri: elem_uri, parent, ..Default::default() });
            let mut attr_objs = Vec::new();
            for (an, av) in raw_attrs {
                let auri = if let Some((pfx, _)) = an.split_once(':') {
                    ns_map.get(pfx).cloned().unwrap_or_default()
                } else {
                    String::new()
                };
                let ao = xml_alloc_node("NSXMLNode", XmlNode { kind: 3, name: an, uri: auri, text: av, parent: elem_obj, ..Default::default() });
                attr_objs.push(ao);
            }
            {
                let mut map = XML_NODES.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(el) = map.get_mut(&elem_obj) {
                    el.attrs = attr_objs;
                }
                if let Some(p) = map.get_mut(&parent) {
                    p.children.push(elem_obj);
                }
            }
            if !self_closing {
                stack.push((elem_obj, ns_map));
            }
        } else {
            break;
        }
    }
    Ok(())
}

fn xml_collect_text(id: u64, out: &mut String, map: &HashMap<u64, XmlNode>) {
    let Some(n) = map.get(&id) else { return };
    if !n.text.is_empty() {
        out.push_str(&n.text);
    }
    for &c in &n.children {
        xml_collect_text(c, out, map);
    }
}

fn xml_serialize(id: u64, out: &mut String, map: &HashMap<u64, XmlNode>) {
    let Some(n) = map.get(&id) else { return };
    match n.kind {
        1 => {
            for &c in &n.children { xml_serialize(c, out, map); }
        }
        2 => {
            out.push('<');
            out.push_str(&n.name);
            for &a in &n.attrs {
                if let Some(an) = map.get(&a) {
                    out.push(' ');
                    out.push_str(&an.name);
                    out.push_str("=\"");
                    out.push_str(&an.text);
                    out.push('"');
                }
            }
            if n.children.is_empty() {
                out.push_str("/>");
            } else {
                out.push('>');
                for &c in &n.children { xml_serialize(c, out, map); }
                out.push_str("</");
                out.push_str(&n.name);
                out.push('>');
            }
        }
        7 => out.push_str(&n.text),
        _ => {}
    }
}

fn xml_local(name: &str) -> &str {
    name.split_once(':').map(|(_, l)| l).unwrap_or(name)
}
fn xml_pfx(name: &str) -> &str {
    name.split_once(':').map(|(p, _)| p).unwrap_or("")
}

unsafe extern "C" fn xml_kind(this: u64, _: u64) -> u64 { XML_NODES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|n| n.kind).unwrap_or(0) }
unsafe extern "C" fn xml_name(this: u64, _: u64) -> u64 {
    let s = XML_NODES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|n| n.name.clone()).unwrap_or_default();
    if s.is_empty() { 0 } else { ns(&s) }
}
unsafe extern "C" fn xml_local_name(this: u64, _: u64) -> u64 {
    let s = XML_NODES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|n| xml_local(&n.name).to_string()).unwrap_or_default();
    if s.is_empty() { 0 } else { ns(&s) }
}
unsafe extern "C" fn xml_prefix(this: u64, _: u64) -> u64 {
    let s = XML_NODES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|n| xml_pfx(&n.name).to_string()).unwrap_or_default();
    if s.is_empty() { 0 } else { ns(&s) }
}
unsafe extern "C" fn xml_uri(this: u64, _: u64) -> u64 {
    let s = XML_NODES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|n| n.uri.clone()).unwrap_or_default();
    if s.is_empty() { 0 } else { ns(&s) }
}
unsafe extern "C" fn xml_string_val(this: u64, _: u64) -> u64 {
    let map = XML_NODES.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = String::new();
    xml_collect_text(this, &mut out, &map);
    ns(&out)
}
unsafe extern "C" fn xml_parent(this: u64, _: u64) -> u64 { XML_NODES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|n| n.parent).unwrap_or(0) }
unsafe extern "C" fn xml_root_doc(this: u64, _: u64) -> u64 {
    let map = XML_NODES.lock().unwrap_or_else(|e| e.into_inner());
    let mut cur = this;
    for _ in 0..256 {
        let Some(n) = map.get(&cur) else { return 0 };
        if n.kind == 1 { return cur; }
        if n.parent == 0 { return 0; }
        cur = n.parent;
    }
    0
}
unsafe extern "C" fn xml_index(this: u64, _: u64) -> u64 {
    let map = XML_NODES.lock().unwrap_or_else(|e| e.into_inner());
    let parent = map.get(&this).map(|n| n.parent).unwrap_or(0);
    if parent == 0 { return 0; }
    map.get(&parent).and_then(|p| p.children.iter().position(|&c| c == this)).unwrap_or(0) as u64
}
unsafe extern "C" fn xml_level(this: u64, _: u64) -> u64 {
    let map = XML_NODES.lock().unwrap_or_else(|e| e.into_inner());
    let mut cur = this;
    let mut lvl = 0u64;
    for _ in 0..256 {
        let Some(n) = map.get(&cur) else { break };
        if n.parent == 0 { break };
        cur = n.parent;
        lvl += 1;
    }
    lvl
}
unsafe extern "C" fn xml_next_sibling(this: u64, _: u64) -> u64 {
    let map = XML_NODES.lock().unwrap_or_else(|e| e.into_inner());
    let parent = map.get(&this).map(|n| n.parent).unwrap_or(0);
    if parent == 0 { return 0; }
    map.get(&parent).and_then(|p| {
        let idx = p.children.iter().position(|&c| c == this)?;
        p.children.get(idx + 1).copied()
    }).unwrap_or(0)
}
unsafe extern "C" fn xml_prev_sibling(this: u64, _: u64) -> u64 {
    let map = XML_NODES.lock().unwrap_or_else(|e| e.into_inner());
    let parent = map.get(&this).map(|n| n.parent).unwrap_or(0);
    if parent == 0 { return 0; }
    map.get(&parent).and_then(|p| {
        let idx = p.children.iter().position(|&c| c == this)?;
        if idx > 0 { p.children.get(idx - 1).copied() } else { None }
    }).unwrap_or(0)
}
unsafe extern "C" fn xml_children(this: u64, _: u64) -> u64 {
    let items: Vec<*const std::ffi::c_void> = XML_NODES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|n| n.children.iter().map(|&c| c as _).collect()).unwrap_or_default();
    autorelease(bridge::arr_new(&items, false) as u64)
}
unsafe extern "C" fn xml_child_count(this: u64, _: u64) -> u64 { XML_NODES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|n| n.children.len() as u64).unwrap_or(0) }
unsafe extern "C" fn xml_child_at(this: u64, _: u64, idx: u64) -> u64 {
    XML_NODES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).and_then(|n| n.children.get(idx as usize).copied()).unwrap_or(0)
}
unsafe extern "C" fn xml_to_string(this: u64, _: u64) -> u64 {
    let map = XML_NODES.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = String::new();
    xml_serialize(this, &mut out, &map);
    ns(&out)
}
unsafe extern "C" fn xml_elem_init(this: u64, _: u64, name: u64) -> u64 {
    XML_NODES.lock().unwrap_or_else(|e| e.into_inner()).insert(this, XmlNode { kind: 2, name: text(name), ..Default::default() });
    this
}
unsafe extern "C" fn xml_elem_init_val(this: u64, _: u64, name: u64, val: u64) -> u64 {
    XML_NODES.lock().unwrap_or_else(|e| e.into_inner()).insert(this, XmlNode { kind: 2, name: text(name), text: text(val), ..Default::default() });
    this
}
unsafe extern "C" fn xml_elems_for_name(this: u64, _: u64, name: u64) -> u64 {
    let want = text(name);
    let map = XML_NODES.lock().unwrap_or_else(|e| e.into_inner());
    let items: Vec<*const std::ffi::c_void> = map.get(&this).map(|n| {
        n.children.iter().copied().filter(|c| map.get(c).map(|cn| cn.kind == 2 && (cn.name == want || xml_local(&cn.name) == want)).unwrap_or(false)).map(|c| c as _).collect()
    }).unwrap_or_default();
    autorelease(bridge::arr_new(&items, false) as u64)
}
unsafe extern "C" fn xml_elems_for_local_uri(this: u64, _: u64, local: u64, uri: u64) -> u64 {
    let wl = text(local);
    let wu = text(uri);
    let map = XML_NODES.lock().unwrap_or_else(|e| e.into_inner());
    let items: Vec<*const std::ffi::c_void> = map.get(&this).map(|n| {
        n.children.iter().copied().filter(|c| {
            map.get(c).map(|cn| cn.kind == 2 && xml_local(&cn.name) == wl && (wu.is_empty() || cn.uri == wu)).unwrap_or(false)
        }).map(|c| c as _).collect()
    }).unwrap_or_default();
    autorelease(bridge::arr_new(&items, false) as u64)
}
unsafe extern "C" fn xml_attr_for_name(this: u64, _: u64, name: u64) -> u64 {
    let want = text(name);
    let map = XML_NODES.lock().unwrap_or_else(|e| e.into_inner());
    map.get(&this).and_then(|n| {
        n.attrs.iter().copied().find(|a| map.get(a).map(|an| an.name == want || xml_local(&an.name) == want).unwrap_or(false))
    }).unwrap_or(0)
}
unsafe extern "C" fn xml_attr_for_local_uri(this: u64, _: u64, local: u64, uri: u64) -> u64 {
    let wl = text(local);
    let wu = text(uri);
    let map = XML_NODES.lock().unwrap_or_else(|e| e.into_inner());
    map.get(&this).and_then(|n| {
        n.attrs.iter().copied().find(|a| map.get(a).map(|an| xml_local(&an.name) == wl && (wu.is_empty() || an.uri == wu)).unwrap_or(false))
    }).unwrap_or(0)
}
unsafe extern "C" fn xml_attributes(this: u64, _: u64) -> u64 {
    let items: Vec<*const std::ffi::c_void> = XML_NODES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|n| n.attrs.iter().map(|&a| a as _).collect()).unwrap_or_default();
    autorelease(bridge::arr_new(&items, false) as u64)
}
fn xml_descendants(id: u64, out: &mut Vec<u64>, map: &HashMap<u64, XmlNode>) {
    if let Some(n) = map.get(&id) {
        for &c in &n.children {
            out.push(c);
            xml_descendants(c, out, map);
        }
    }
}
unsafe extern "C" fn xml_xpath(this: u64, _: u64, xpath: u64, err_out: *mut u64) -> u64 {
    if !err_out.is_null() { *err_out = 0; }
    let xp = text(xpath);
    let map = XML_NODES.lock().unwrap_or_else(|e| e.into_inner());
    let mut cur = vec![this];
    let mut rest = xp.trim();
    if let Some(r) = rest.strip_prefix("//") {
        let mut all = Vec::new();
        xml_descendants(this, &mut all, &map);
        let segs: Vec<&str> = r.split('/').filter(|s| !s.is_empty()).collect();
        if let Some((&first, tail)) = segs.split_first() {
            cur = all.into_iter().filter(|id| {
                map.get(id).map(|n| n.kind == 2 && (first == "*" || n.name == first || xml_local(&n.name) == first)).unwrap_or(false)
            }).collect();
            for &seg in tail {
                let mut next = Vec::new();
                for id in cur {
                    if let Some(n) = map.get(&id) {
                        for &c in &n.children {
                            if map.get(&c).map(|cn| cn.kind == 2 && (seg == "*" || cn.name == seg || xml_local(&cn.name) == seg)).unwrap_or(false) {
                                next.push(c);
                            }
                        }
                    }
                }
                cur = next;
            }
        }
    } else {
        rest = rest.trim_start_matches('/');
        for seg in rest.split('/').filter(|s| !s.is_empty()) {
            if seg == "." { continue; }
            let mut next = Vec::new();
            if let Some(attr) = seg.strip_prefix('@') {
                for id in cur {
                    if let Some(n) = map.get(&id) {
                        for &a in &n.attrs {
                            if map.get(&a).map(|an| attr == "*" || an.name == attr || xml_local(&an.name) == attr).unwrap_or(false) {
                                next.push(a);
                            }
                        }
                    }
                }
            } else {
                for id in cur {
                    if let Some(n) = map.get(&id) {
                        for &c in &n.children {
                            if map.get(&c).map(|cn| cn.kind == 2 && (seg == "*" || cn.name == seg || xml_local(&cn.name) == seg)).unwrap_or(false) {
                                next.push(c);
                            }
                        }
                    }
                }
            }
            cur = next;
        }
    }
    let items: Vec<*const std::ffi::c_void> = cur.into_iter().map(|c| c as _).collect();
    autorelease(bridge::arr_new(&items, false) as u64)
}
unsafe extern "C" fn xml_doc_init_str(this: u64, _: u64, s: u64, _opts: u64, err_out: *mut u64) -> u64 {
    if !err_out.is_null() { *err_out = 0; }
    XML_NODES.lock().unwrap_or_else(|e| e.into_inner()).insert(this, XmlNode { kind: 1, ..Default::default() });
    let src = text(s);
    let _ = xml_parse_into(this, &src);
    this
}
unsafe extern "C" fn xml_doc_init_data(this: u64, _: u64, data: u64, _opts: u64, err_out: *mut u64) -> u64 {
    if !err_out.is_null() { *err_out = 0; }
    XML_NODES.lock().unwrap_or_else(|e| e.into_inner()).insert(this, XmlNode { kind: 1, ..Default::default() });
    let bytes = bridge::data_bytes(data as _).unwrap_or_default();
    let src = String::from_utf8_lossy(&bytes).into_owned();
    let _ = xml_parse_into(this, &src);
    this
}
unsafe extern "C" fn xml_doc_init_url(this: u64, _: u64, url: u64, opts: u64, err_out: *mut u64) -> u64 {
    let data = objc::msg_send(class("NSData"), "dataWithContentsOfURL:", &[url]);
    xml_doc_init_data(this, 0, data, opts, err_out)
}
unsafe extern "C" fn xml_doc_root(this: u64, _: u64) -> u64 {
    let map = XML_NODES.lock().unwrap_or_else(|e| e.into_inner());
    map.get(&this).and_then(|n| n.children.iter().copied().find(|c| map.get(c).map(|cn| cn.kind == 2).unwrap_or(false))).unwrap_or(0)
}
unsafe extern "C" fn xml_doc_data(this: u64, _: u64) -> u64 {
    let map = XML_NODES.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = String::new();
    xml_serialize(this, &mut out, &map);
    autorelease(bridge::data_new(out.as_bytes(), false) as u64)
}
unsafe extern "C" fn xml_doc_data_opts(this: u64, cmd: u64, _opts: u64) -> u64 {
    xml_doc_data(this, cmd)
}
