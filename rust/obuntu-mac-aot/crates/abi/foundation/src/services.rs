//! Foundation runtime services: `NSOperationQueue`, and what
//! `net_archive` has.

pub fn register_service_classes() {
    crate::net_archive::register_net_archive_classes();
    crate::op_queue::register();
    crate::xpc_connection::register();
}
