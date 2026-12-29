//! `NSSharingService` and `NSSharingServicePicker`: a mail with what is shared in it, by the
//! desktop's own mail program, copying it, and what an app adds itself.
//!
//! Not provided: the services of Apple and of others that a Mac has.

use crate::bus::{Bus, Value};
use crate::portal::{self, Refused};
use obuntu_abi_darwin::queues;
use obuntu_abi_foundation::extras::nserror_new;
use obuntu_abi_foundation::props::{define_class, load, properties, store, Kind};
use obuntu_abi_foundation::support::*;
use std::collections::HashMap;
use std::os::fd::AsRawFd;

const MAIL: &str = "com.apple.share.Mail.compose";
const COPY: &str = "org.obuntu.share.copy";
const PORTAL: &str = "org.freedesktop.portal.Email";

fn get(o: Id, k: &'static str) -> Id {
    load(o, k) as Id
}
fn service(name: &str, title: &str) -> Id {
    let s = objc_autorelease(send(class("NSSharingService"), "new", &[]));
    store(s, "name", Kind::Copy, text(name) as u64);
    store(s, "title", Kind::Copy, text(title) as u64);
    s
}
extern "C-unwind" fn named(_: Id, _: Sel, name: Id) -> Id {
    match string(name).as_deref() {
        Some(MAIL) => service(MAIL, "Mail"),
        // What is not here is nil, as on a Mac without it.
        _ => NIL,
    }
}
extern "C-unwind" fn for_items(_: Id, _: Sel, items: Id) -> Id {
    let all = [service(MAIL, "Mail"), service(COPY, "Copy")];
    array(all.into_iter().filter(|&s| can(s, std::ptr::null(), items)).collect())
}
extern "C-unwind" fn init_own(this: Id, _: Sel, title: Id, image: Id, other: Id, block: Id) -> Id {
    store(this, "title", Kind::Copy, title as u64);
    store(this, "image", Kind::Strong, image as u64);
    store(this, "alternateImage", Kind::Strong, other as u64);
    store(this, "handler", Kind::Copy, block as u64);
    this
}
/// What there is to share, as words, links and files.
#[derive(Default, Debug, PartialEq)]
struct Shared {
    words: Vec<String>,
    files: Vec<std::path::PathBuf>,
}
fn shared(items: Id) -> Shared {
    let mut s = Shared::default();
    for i in list(items) {
        if is_a(i, "NSURL") {
            if asks(i, "isFileURL", &[]) {
                s.files.extend(string(send(i, "path", &[])).map(Into::into));
            } else {
                s.words.extend(string(send(i, "absoluteString", &[])));
            }
        } else if is_a(i, "NSAttributedString") {
            s.words.extend(string(send(i, "string", &[])));
        } else if is_a(i, "NSString") {
            s.words.extend(string(i));
        }
    }
    s
}
extern "C-unwind" fn can(this: Id, _: Sel, items: Id) -> bool {
    let s = shared(items);
    match string(get(this, "name")).as_deref() {
        // A mail may be empty.
        Some(MAIL) => items.is_null() || s != Shared::default(),
        Some(COPY) => !list(items).is_empty(),
        _ => !get(this, "handler").is_null(),
    }
}
fn mail(to: Vec<String>, subject: String, s: &Shared) -> Result<(), Refused> {
    let bus = Bus::session().ok_or_else(|| Refused::Failed("there is no desktop bus".into()))?;
    let failed = |e: std::io::Error| Refused::Failed(e.to_string());
    let files: Vec<std::fs::File> = s.files.iter().map(std::fs::File::open).collect::<Result<_, _>>().map_err(failed)?;
    let to: Vec<&str> = to.iter().map(String::as_str).collect();
    let mut options = vec![("addresses", Value::strings(&to)), ("subject", subject.as_str().into()), ("body", s.words.join("\n").as_str().into())];
    if !files.is_empty() {
        options.push(("attachment_fds", Value::Array("h".into(), files.iter().map(|f| Value::File(f.as_raw_fd())).collect())));
    }
    portal::ask(&bus, PORTAL, "ComposeEmail", vec!["".into()], options, None).map(|_| ())
}
/// Tells the delegate, if it listens.
fn tell(this: Id, message: &str, items: Id, e: Id) {
    let d = get(this, "delegate");
    if responds(d, message) {
        send(d, message, &[this as usize, items as usize, e as usize]);
    }
}
extern "C-unwind" fn perform(this: Id, _: Sel, items: Id) {
    tell(this, "sharingService:willShareItems:", items, NIL);
    let (me, items) = (Held::new(this), Held::new(items));
    let done = |me: Held, items: Held, r: Result<(), Refused>| match r {
        Ok(()) => tell(me.get(), "sharingService:didShareItems:", items.get(), NIL),
        Err(why) => {
            const CANCELLED: isize = 3072;
            const FAILED: isize = 67072;
            let (code, what) = match why {
                Refused::ByPerson => (CANCELLED, "It was cancelled.".to_owned()),
                Refused::Failed(e) => (FAILED, e),
            };
            tell(me.get(), "sharingService:didFailToShareItems:error:", items.get(), objc_autorelease(nserror_new("NSCocoaErrorDomain", code, &what)));
        }
    };
    match string(get(this, "name")).as_deref() {
        Some(MAIL) => {
            let to = list(get(this, "recipients")).into_iter().filter_map(string).collect();
            let (subject, s) = (string(get(this, "subject")).unwrap_or_default(), shared(items.get()));
            let work = move || {
                let r = mail(to, subject, &s);
                queues::on_main_queue(move || pooled(|| done(me, items, r)));
            };
            let _ = obuntu_abi_darwin::gs_tls::spawn_named("share", work);
        }
        Some(COPY) => {
            let board = send(class("NSPasteboard"), "generalPasteboard", &[]);
            send(board, "clearContents", &[]);
            let fine = asks(board, "writeObjects:", &[items.get() as usize]);
            done(me, items, if fine { Ok(()) } else { Err(Refused::Failed("It cannot be copied.".into())) });
        }
        _ => {
            call(get(this, "handler"), &[]);
            done(me, items, Ok(()));
        }
    }
}

// ---------------------------------------------------------------- The menu

extern "C-unwind" fn picker_init(this: Id, _: Sel, items: Id) -> Id {
    store(this, "items", Kind::Copy, items as u64);
    this
}
/// What a picker offers: ours, or what its delegate makes of that.
fn offered(this: Id) -> Vec<Id> {
    let (items, d) = (get(this, "items"), get(this, "delegate"));
    let ours = for_items(NIL, std::ptr::null(), items);
    const ASK: &str = "sharingServicePicker:sharingServicesForItems:proposedSharingServices:";
    list(if responds(d, ASK) { send(d, ASK, &[this as usize, items as usize, ours as usize]) } else { ours })
}
fn choose(this: Id, s: Id) {
    let d = get(this, "delegate");
    if responds(d, "sharingServicePicker:didChooseSharingService:") {
        send(d, "sharingServicePicker:didChooseSharingService:", &[this as usize, s as usize]);
    }
    if s.is_null() {
        return;
    }
    if responds(d, "sharingServicePicker:delegateForSharingService:") {
        let to = send(d, "sharingServicePicker:delegateForSharingService:", &[this as usize, s as usize]);
        store(s, "delegate", Kind::Assign, to as u64);
    }
    perform(s, std::ptr::null(), get(this, "items"));
}
extern "C-unwind" fn item_chosen(this: Id, _: Sel, item: Id) {
    store(this, "chosen", Kind::Int, 1);
    choose(this, send(item, "representedObject", &[]));
}
fn menu(this: Id) -> Id {
    let m = objc_autorelease(send(send(class("NSMenu"), "alloc", &[]), "initWithTitle:", &[text("Share") as usize]));
    for s in offered(this) {
        let sel = obuntu_abi_objc::selector::intern_sel("obuntuShareWith:") as usize;
        let i = send(m, "addItemWithTitle:action:keyEquivalent:", &[get(s, "title") as usize, sel, text("") as usize]);
        send(i, "setTarget:", &[this as usize]);
        send(i, "setRepresentedObject:", &[s as usize]);
        send(i, "setImage:", &[get(s, "image") as usize]);
    }
    m
}
extern "C-unwind" fn picker_show(this: Id, _: Sel, r: obuntu_bridge_cg::CGRect, view: Id, _edge: usize) {
    let me = Held::new(this);
    // The menu stays until something is chosen, and whoever asked goes on.
    let at = (r.origin.x, r.origin.y);
    let view = Held::new(view);
    queues::on_main_queue(move || {
        pooled(|| {
            let (this, m) = (me.get(), menu(me.get()));
            store(this, "chosen", Kind::Int, 0);
            let sel = obuntu_abi_objc::selector::intern_sel("popUpMenuPositioningItem:atLocation:inView:");
            let f = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(m), sel) as usize;
            obuntu_abi_darwin::guest_call::call_c_fp(f, &[m as u64, sel as u64, 0, view.get() as u64], &[at.0, at.1]);
            if load(this, "chosen") == 0 {
                choose(this, NIL);
            }
        })
    });
}
extern "C-unwind" fn picker_item(this: Id, _: Sel) -> Id {
    let i = objc_autorelease(send(send(class("NSMenuItem"), "alloc", &[]), "initWithTitle:action:keyEquivalent:", &[text("Share") as usize, 0, text("") as usize]));
    send(i, "setSubmenu:", &[menu(this) as usize]);
    i
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let c = define_class("NSSharingService", class("NSObject") as _);
    class_methods(c as Id, &[("sharingServiceNamed:", named as P), ("sharingServicesForItems:", for_items as P)]);
    properties(c, Kind::Copy, &["name", "title", "menuItemTitle", "subject", "recipients", "handler", "messageBody", "permanentLink", "accountName"]);
    properties(c, Kind::Strong, &["image", "alternateImage", "attachmentFileURLs"]);
    properties(c, Kind::Assign, &["delegate"]);
    methods(c as Id, &[("initWithTitle:image:alternateImage:handler:", init_own as P), ("canPerformWithItems:", can as P), ("performWithItems:", perform as P)]);
    let c = define_class("NSSharingServicePicker", class("NSObject") as _);
    properties(c, Kind::Assign, &["delegate"]);
    methods(c as Id, &[
        ("initWithItems:", picker_init as P),
        ("showRelativeToRect:ofView:preferredEdge:", picker_show as P),
        ("standardShareMenuItem", picker_item as P),
        ("obuntuShareWith:", item_chosen as P),
    ]);
    crate::publish(syms, &["NSSharingService", "NSSharingServicePicker"]);
    crate::constants(syms, &[
        ("_NSSharingServiceNameComposeEmail", MAIL),
        ("_NSSharingServiceNameComposeMessage", "com.apple.messages.ShareExtension"),
        ("_NSSharingServiceNameSendViaAirDrop", "com.apple.share.AirDrop.send"),
        ("_NSSharingServiceNameAddToSafariReadingList", "com.apple.share.System.add-to-safari-reading-list"),
        ("_NSSharingServiceNameAddToIPhoto", "com.apple.share.System.add-to-iphoto"),
        ("_NSSharingServiceNameUseAsDesktopPicture", "com.apple.share.System.set-desktop-image"),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_can_be_shared_is_told_apart() {
        obuntu_abi_foundation::init_foundation_classes();
        obuntu_bridge_appkit::init_appkit_classes();
        register(&mut HashMap::new());
        let url = |s: &str| send(class("NSURL"), "URLWithString:", &[text(s) as usize]);
        let items = array(vec![text("Look:"), url("https://example.org/"), url("file:///tmp/a%20b.png")]);
        assert_eq!(shared(items), Shared { words: vec!["Look:".into(), "https://example.org/".into()], files: vec!["/tmp/a b.png".into()] });
        let titles = |a: Id| list(a).into_iter().filter_map(|s| string(get(s, "title"))).collect::<Vec<_>>();
        assert_eq!(titles(for_items(NIL, std::ptr::null(), items)), ["Mail", "Copy"]);
        assert!(titles(for_items(NIL, std::ptr::null(), array(vec![]))).is_empty());
        assert!(named(NIL, std::ptr::null(), text("com.apple.share.AirDrop.send")).is_null());
        let p = send(send(class("NSSharingServicePicker"), "alloc", &[]), "initWithItems:", &[items as usize]);
        assert_eq!(send(send(send(p, "standardShareMenuItem", &[]), "submenu", &[]), "numberOfItems", &[]) as usize, 2);
    }
}
