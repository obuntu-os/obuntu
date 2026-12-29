//! `NSXMLParser`.

use super::{decode, line_of, read, Event, Fault, Spaces, STOPPED};
use crate::props::{define_class, load, properties, property, store, Kind};
use crate::support::*;

const NAME: &str = "NSXMLParser";

/// Tells the delegate, if it wants to hear that.
fn tell(this: Id, m: &str, args: &[Id]) -> bool {
    let d = load(this, "delegate") as Id;
    if d.is_null() || !responds(d, m) {
        return false;
    }
    let sel = obuntu_abi_objc::selector::intern_sel(m);
    let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(d), sel);
    let all: Vec<u64> = [d as u64, sel as u64, this as u64].into_iter().chain(args.iter().map(|a| *a as u64)).collect();
    obuntu_abi_darwin::guest_call::call_c(imp as usize, &all);
    true
}
fn dictionary(all: &[(&str, String)]) -> Id {
    let d = send(class("NSMutableDictionary"), "dictionary", &[]);
    for (k, v) in all {
        send(d, "setObject:forKey:", &[text(v) as usize, text(k) as usize]);
    }
    d
}
fn local(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |n| n.1)
}
extern "C-unwind" fn init_data(this: Id, _: Sel, data: Id) -> Id {
    store(this, "_data", Kind::Copy, data as u64);
    this
}
extern "C-unwind" fn init_url(this: Id, s: Sel, url: Id) -> Id {
    let d = pooled(|| Held::new(send(class("NSData"), "dataWithContentsOfURL:", &[url as usize])));
    init_data(this, s, d.get())
}
extern "C-unwind" fn init_stream(this: Id, s: Sel, stream: Id) -> Id {
    let d = objc_autorelease(crate::values::nsdata_from_bytes(&crate::streams::read_all(stream)));
    init_data(this, s, d)
}
extern "C-unwind" fn parse(this: Id, _: Sel) -> bool {
    let own = Held::new(this);
    let all = decode(&crate::values::nsdata_to_vec(load(this, "_data") as *const _).unwrap_or_default());
    store(this, "_stops", Kind::Int, 0);
    store(this, "parserError", Kind::Strong, 0);
    let (spaces, prefixes) = (load(this, "shouldProcessNamespaces") != 0, load(this, "shouldReportNamespacePrefixes") != 0);
    let mut known = Spaces::default();
    let whole = all.as_str();
    pooled(|| tell(this, "parserDidStartDocument:", &[]));
    let done = read(whole, |e, at| {
        store(this, "_at", Kind::Int, at as u64);
        if at < 1 << 16 || at % 64 == 0 {
            // Counting lines from the start each time would be slow in a long text.
            let (l, c) = line_of(whole, at);
            store(this, "lineNumber", Kind::Int, l as u64);
            store(this, "columnNumber", Kind::Int, c as u64);
        }
        pooled(|| match e {
            Event::Start { name, attributes } => {
                let new = known.enter(&attributes);
                if spaces && prefixes {
                    for (p, u) in &new {
                        tell(this, "parser:didStartMappingPrefix:toURI:", &[text(p), text(u)]);
                    }
                }
                let kept: Vec<_> = attributes.into_iter().filter(|a| !spaces || a.0 != "xmlns" && !a.0.starts_with("xmlns:")).collect();
                let (n, u, q) = if spaces { (text(local(name)), text(known.of(name).unwrap_or_default()), text(name)) } else { (text(name), NIL, NIL) };
                tell(this, "parser:didStartElement:namespaceURI:qualifiedName:attributes:", &[n, u, q, dictionary(&kept)]);
            }
            Event::End(name) => {
                let (n, u, q) = if spaces { (text(local(name)), text(known.of(name).unwrap_or_default()), text(name)) } else { (text(name), NIL, NIL) };
                tell(this, "parser:didEndElement:namespaceURI:qualifiedName:", &[n, u, q]);
                let gone = known.leave();
                if spaces && prefixes {
                    for (p, _) in &gone {
                        tell(this, "parser:didEndMappingPrefix:", &[text(p)]);
                    }
                }
            }
            Event::Text(t) => {
                tell(this, "parser:foundCharacters:", &[text(t)]);
            }
            Event::Data(d) => {
                let b = objc_autorelease(crate::values::nsdata_from_bytes(d.as_bytes()));
                if !tell(this, "parser:foundCDATA:", &[b]) {
                    tell(this, "parser:foundCharacters:", &[text(d)]);
                }
            }
            Event::Comment(c) => {
                tell(this, "parser:foundComment:", &[text(c)]);
            }
            Event::Instruction(n, d) => {
                tell(this, "parser:foundProcessingInstructionWithTarget:data:", &[text(n), text(d)]);
            }
            Event::Declaration { .. } => {}
        });
        load(this, "_stops") == 0
    });
    pooled(|| match done {
        Ok(()) => {
            tell(own.get(), "parserDidEndDocument:", &[]);
        }
        Err(f) => {
            let e = error(whole, &f);
            store(this, "parserError", Kind::Strong, e as u64);
            let (l, c) = line_of(whole, f.at);
            store(this, "lineNumber", Kind::Int, l as u64);
            store(this, "columnNumber", Kind::Int, c as u64);
            if f.code != STOPPED {
                tell(this, "parser:parseErrorOccurred:", &[e]);
            }
        }
    });
    load(this, "parserError") == 0
}
pub fn error(all: &str, f: &Fault) -> Id {
    let (l, c) = line_of(all, f.at);
    let info = send(class("NSMutableDictionary"), "dictionary", &[]);
    for (k, n) in [("NSXMLParserErrorLineNumber", l), ("NSXMLParserErrorColumn", c)] {
        send(info, "setObject:forKey:", &[send(class("NSNumber"), "numberWithInteger:", &[n]) as usize, text(k) as usize]);
    }
    send(info, "setObject:forKey:", &[text(&format!("Line {l}: the XML is not well-formed (error {}).", f.code)) as usize, text("NSLocalizedDescription") as usize]);
    send(class("NSError"), "errorWithDomain:code:userInfo:", &[text("NSXMLParserErrorDomain") as usize, f.code, info as usize])
}
extern "C-unwind" fn stop(this: Id, _: Sel) {
    store(this, "_stops", Kind::Int, 1);
}

pub fn register() {
    let c = define_class(NAME, class("NSObject") as *const _);
    property(c, "delegate", Kind::Assign, None, 0);
    properties(c, Kind::Strong, &["parserError"]);
    properties(c, Kind::Int, &["shouldProcessNamespaces", "shouldReportNamespacePrefixes", "shouldResolveExternalEntities", "externalEntityResolvingPolicy", "lineNumber", "columnNumber"]);
    methods(c as Id, &[("initWithData:", init_data as P), ("initWithContentsOfURL:", init_url as P), ("initWithStream:", init_stream as P), ("parse", parse as P), ("abortParsing", stop as P)]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static HEARD: Mutex<String> = Mutex::new(String::new());
    fn say(s: String) {
        *HEARD.lock().unwrap() += &s;
    }
    extern "C-unwind" fn begins(_: Id, _: Sel, _p: Id, n: Id, u: Id, q: Id, a: Id) {
        let id = string(send(a, "objectForKey:", &[text("id") as usize])).unwrap_or_default();
        say(format!("<{} {} {} {id}>", string(n).unwrap(), string(u).unwrap_or_default(), string(q).unwrap_or_default()));
    }
    extern "C-unwind" fn ends(_: Id, _: Sel, p: Id, n: Id, _u: Id, _q: Id) {
        say(format!("</{}>", string(n).unwrap()));
        if string(n).as_deref() == Some("stop") {
            send(p, "abortParsing", &[]);
        }
    }
    extern "C-unwind" fn letters(_: Id, _: Sel, _p: Id, t: Id) {
        say(string(t).unwrap());
    }
    #[test]
    fn a_delegate_hears_what_is_read() {
        crate::init_foundation_classes();
        let c = crate::payload::subclass("TestXMLDelegate", "NSObject") as Id;
        methods(c, &[("parser:didStartElement:namespaceURI:qualifiedName:attributes:", begins as P), ("parser:didEndElement:namespaceURI:qualifiedName:", ends as P), ("parser:foundCharacters:", letters as P)]);
        pooled(|| {
            let run = |s: &str, spaces: bool| {
                HEARD.lock().unwrap().clear();
                let d = objc_autorelease(crate::values::nsdata_from_bytes(s.as_bytes()));
                let p = objc_autorelease(send(send(class(NAME), "alloc", &[]), "initWithData:", &[d as usize]));
                send(p, "setDelegate:", &[objc_autorelease(send(c, "new", &[])) as usize]);
                send(p, "setShouldProcessNamespaces:", &[spaces as usize]);
                let ok = asks(p, "parse", &[]);
                (ok, HEARD.lock().unwrap().clone(), send(send(p, "parserError", &[]), "code", &[]) as usize)
            };
            let s = "<r xmlns='u:r' xmlns:s='u:s'><s:i id='7'>a<![CDATA[<b>]]></s:i></r>";
            assert_eq!(run(s, true), (true, "<r u:r r ><i u:s s:i 7>a<b></i></r>".into(), 0));
            assert_eq!(run(s, false).1, "<r   ><s:i   7>a<b></s:i></r>");
            assert_eq!(run("<a><stop/><b/></a>", false), (false, "<a   ><stop   ></stop>".into(), STOPPED));
            assert_eq!(run("<a>\n<b></a>", false), (false, "<a   >\n<b   >".into(), 76));
        });
    }
}
