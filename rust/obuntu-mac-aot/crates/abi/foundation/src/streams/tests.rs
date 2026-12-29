use super::*;
use std::net::TcpListener;
use std::time::{Duration, Instant};

fn setup() {
    crate::init_foundation_classes();
}
fn status(o: Id) -> usize {
    s_status(o, std::ptr::null())
}
fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let from = Instant::now();
    while !f() {
        runloop::cf_runloop_pump_once(runloop::cf_runloop_get_current());
        assert!(from.elapsed() < Duration::from_secs(10), "still waits for {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}
/// A delegate that notes what it is told, and reads what there is.
fn listener(name: &str) -> Held {
    extern "C-unwind" fn hear(o: Id, _: Sel, s: Id, event: u64) {
        let mut b = [0u8; 4];
        let n = if event == HAS_BYTES { read(s, &mut b).max(0) as usize } else { 0 };
        with::<(Vec<u64>, Vec<u8>), _>(o, |h| {
            h.0.push(event);
            h.1.extend(&b[..n]);
        });
    }
    let c = define::<(Vec<u64>, Vec<u8>)>(name, "NSObject");
    methods(c, &[("stream:handleEvent:", hear as P)]);
    Held::new(make(c, (Vec::<u64>::new(), Vec::<u8>::new())))
}
fn heard(l: &Held) -> (Vec<u64>, Vec<u8>) {
    with::<(Vec<u64>, Vec<u8>), _>(l.get(), |h| h.clone())
}
fn listen(s: Id, l: &Held) {
    send(s, "setDelegate:", &[l.get() as usize]);
    let run_loop = send(class("NSRunLoop"), "currentRunLoop", &[]);
    send(s, "scheduleInRunLoop:forMode:", &[run_loop as usize, text("kCFRunLoopDefaultMode") as usize]);
}

#[test]
fn memory_and_files_are_written_and_read() {
    setup();
    let out = send(class("NSOutputStream"), "outputStreamToMemory", &[]);
    assert_eq!(write(out, b"early"), -1, "it is not open");
    send(out, "open", &[]);
    assert_eq!((write(out, b"some "), write(out, b"bytes")), (5, 5));
    let data = send(out, "propertyForKey:", &[text(DATA_WRITTEN) as usize]);
    assert_eq!(nsdata_to_vec(data).unwrap(), b"some bytes");

    let mut room = [0u8; 4];
    let out = send(class("NSOutputStream"), "outputStreamToBuffer:capacity:", &[room.as_mut_ptr() as usize, 4]);
    send(out, "open", &[]);
    assert_eq!((write(out, b"abcdef"), write(out, b"g")), (4, -1));
    assert_eq!((&room, status(out)), (b"abcd", FAILED));

    let p = std::env::temp_dir().join(format!("obuntu-stream-{}", std::process::id()));
    let name = text(p.to_str().unwrap()) as usize;
    for (add, all) in [(0, "one"), (1, "oneone"), (0, "one")] {
        let out = send(class("NSOutputStream"), "outputStreamToFileAtPath:append:", &[name, add]);
        send(out, "open", &[]);
        assert_eq!(write(out, b"one"), 3);
        send(out, "close", &[]);
        assert_eq!(status(out), CLOSED);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), all);
    }
    let i = send(class("NSInputStream"), "inputStreamWithFileAtPath:", &[name]);
    send(i, "open", &[]);
    let mut b = [0u8; 2];
    assert_eq!((read(i, &mut b), &b), (2, b"on"));
    assert!(asks(i, "hasBytesAvailable", &[]));
    assert_eq!((read(i, &mut b), read(i, &mut b), status(i)), (1, 0, AT_END));
    std::fs::remove_file(&p).unwrap();
    let i = send(class("NSInputStream"), "inputStreamWithFileAtPath:", &[name]);
    send(i, "open", &[]);
    assert_eq!(status(i), FAILED);
    let e = send(i, "streamError", &[]);
    assert_eq!((string(send(e, "domain", &[])).as_deref(), send(e, "code", &[]) as isize), (Some("NSPOSIXErrorDomain"), 2));
}

#[test]
fn a_client_is_told_what_happens() {
    setup();
    let l = listener("StreamTestListener");
    let i = send(class("NSInputStream"), "inputStreamWithData:", &[objc_autorelease(nsdata_from_bytes(b"0123456789")) as usize]);
    listen(i, &l);
    send(i, "open", &[]);
    wait_for("the end", || heard(&l).0.contains(&ENDED));
    assert_eq!(heard(&l), (vec![OPENED, HAS_BYTES, HAS_BYTES, HAS_BYTES, ENDED], b"0123456789".to_vec()));

    // From one stream to another, with little room between.
    let (r, w) = bound(3);
    let l = listener("StreamTestListener");
    listen(r, &l);
    send(r, "open", &[]);
    send(w, "open", &[]);
    let from = Held::new(w);
    let t = std::thread::spawn(move || {
        let mut rest: &[u8] = b"through a narrow pipe";
        while !rest.is_empty() {
            let n = write(from.get(), rest);
            assert!((1..=3).contains(&n));
            rest = &rest[n as usize..];
        }
        send(from.get(), "close", &[]);
    });
    wait_for("the end", || heard(&l).0.contains(&ENDED));
    t.join().unwrap();
    assert_eq!(heard(&l).1, b"through a narrow pipe");
}

#[test]
fn streams_reach_a_host() {
    setup();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let t = std::thread::spawn(move || {
        let (mut s, _) = server.accept().unwrap();
        let mut b = [0u8; 5];
        s.read_exact(&mut b).unwrap();
        b.reverse();
        s.write_all(&b).unwrap();
    });
    let (mut r, mut w) = (NIL, NIL);
    let host = text("127.0.0.1");
    cf_host(NIL, host, port as u32, &mut r, &mut w);
    static TOLD: Mutex<Vec<u64>> = Mutex::new(Vec::new());
    extern "C" fn told(_: Id, event: u64, info: usize) {
        assert_eq!(info, 7);
        TOLD.lock().unwrap().push(event);
    }
    assert!(cf_client(r, 31, told as *const () as usize, &[0, 7, 0, 0, 0]));
    cf_queue(r, sync::dispatch_get_global_queue(0, 0));
    assert!(cf_open(r) && cf_open(w));
    assert_eq!(cf_write(w, b"hello".as_ptr(), 5), 5);
    wait_for("an answer", || TOLD.lock().unwrap().contains(&HAS_BYTES));
    let mut b = [0u8; 9];
    assert_eq!((cf_read(r, b.as_mut_ptr(), 9), &b[..5]), (5, &b"olleh"[..]));
    wait_for("the end", || TOLD.lock().unwrap().contains(&ENDED));
    assert_eq!(cf_status(r) as usize, AT_END);
    t.join().unwrap();
    cf_close(r);
    cf_close(w);
    assert_eq!(cf_write(w, b"x".as_ptr(), 1), -1);
    for o in [r, w] {
        obuntu_abi_objc::dispatch::objc_release(o);
    }

    // Nobody listens here. It is an address of its own: another test may have been given a port
    // of the usual one meanwhile.
    const ALONE: &str = "127.0.0.77";
    let free = std::net::TcpListener::bind((ALONE, 0)).unwrap().local_addr().unwrap().port();
    let (r, _w) = connected(Where::Host(ALONE.into(), free));
    send(r, "open", &[]);
    assert_eq!(read(r, &mut b), -1);
    let e = send(r, "streamError", &[]);
    const REFUSED: isize = 61;
    assert_eq!(send(e, "code", &[]) as isize, REFUSED);
}

#[test]
fn a_secure_stream_checks_who_it_talks_to() {
    setup();
    let dir = std::env::temp_dir().join(format!("obuntu-stream-tls-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let openssl = || {
        let mut c = std::process::Command::new("openssl");
        c.current_dir(&dir).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        c
    };
    let made = openssl().args(["req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes", "-keyout", "k", "-out", "c", "-days", "2", "-subj", "/CN=localhost"]).status().unwrap();
    assert!(made.success());
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    // It says each line back, the other way round.
    let mut server = openssl().args(["s_server", "-key", "k", "-cert", "c", "-accept", &format!("127.0.0.1:{port}"), "-rev"]).spawn().unwrap();
    wait_for("the server", || std::net::TcpStream::connect(("127.0.0.1", port)).is_ok());
    let talk = |checks: bool| {
        let (r, w) = connected(Where::Host("127.0.0.1".into(), port));
        let settings = send(class("NSDictionary"), "dictionaryWithObject:forKey:", &[objc_autorelease(crate::values::nsnumber_bool(checks)) as usize, text(CHECKS) as usize]);
        assert!(s_set_property(r, std::ptr::null(), settings, text(TLS)));
        send(r, "open", &[]);
        send(w, "open", &[]);
        let mut b = [0u8; 16];
        let sent = write(w, b"secret\n");
        let n = read(r, &mut b);
        let code = send(send(r, "streamError", &[]), "code", &[]) as isize;
        send(r, "close", &[]);
        send(w, "close", &[]);
        (sent, n, b[..6].to_vec(), code)
    };
    let (unchecked, checked) = (talk(false), talk(true));
    let _ = (server.kill(), server.wait(), std::fs::remove_dir_all(&dir));
    assert_eq!((unchecked.0, unchecked.1, unchecked.2.as_slice()), (7, 7, &b"terces"[..]));
    const BAD_CHAIN: isize = -9807;
    assert_eq!((checked.0, checked.1, checked.3), (-1, -1, BAD_CHAIN));
}
