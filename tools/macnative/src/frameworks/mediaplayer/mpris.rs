//! MPRIS2 service (org.mpris.MediaPlayer2 + .Player) on the session bus, so Quickshell's media
//! controls (and playerctl, KDE Connect, ...) see what a Mac app has put in MPNowPlayingInfoCenter
//! and can drive its MPRemoteCommandCenter.

#![allow(dead_code)]

use super::dbus::{Conn, Msg, R, V};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub const ROOT: &str = "org.mpris.MediaPlayer2";
pub const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
pub const OBJECT: &str = "/org/mpris/MediaPlayer2";

#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    Play,
    Pause,
    PlayPause,
    Stop,
    Next,
    Previous,
    /// relative seek in microseconds
    Seek(i64),
    SetPosition(i64),
    SetVolume(f64),
    SetLoop(String),
    SetShuffle(bool),
    SetRate(f64),
    Raise,
    Quit,
    OpenUri(String),
}

#[derive(Clone, Debug)]
pub struct State {
    pub identity: String,
    pub desktop_entry: Option<String>,
    pub status: String,
    pub metadata: Vec<(String, V)>,
    /// Position at `anchor`, in microseconds, and the playback rate that advances it.
    pub position_us: i64,
    pub anchor: std::time::Instant,
    pub rate: f64,
    pub volume: f64,
    pub loop_status: String,
    pub shuffle: bool,
    pub can_go_next: bool,
    pub can_go_previous: bool,
    pub can_play: bool,
    pub can_pause: bool,
    pub can_seek: bool,
    pub can_control: bool,
    pub can_raise: bool,
    pub can_quit: bool,
    pub can_set_loop: bool,
    pub can_set_shuffle: bool,
}

impl State {
    pub fn new(identity: &str) -> State {
        State {
            identity: identity.to_string(),
            desktop_entry: None,
            status: "Stopped".into(),
            metadata: vec![("mpris:trackid".into(), V::Obj("/org/mpris/MediaPlayer2/TrackList/NoTrack".into()))],
            position_us: 0,
            anchor: std::time::Instant::now(),
            rate: 1.0,
            volume: 1.0,
            loop_status: "None".into(),
            shuffle: false,
            can_go_next: false,
            can_go_previous: false,
            can_play: false,
            can_pause: false,
            can_seek: false,
            can_control: false,
            can_raise: false,
            can_quit: false,
            can_set_loop: false,
            can_set_shuffle: false,
        }
    }
    pub fn position_now(&self) -> i64 {
        if self.status == "Playing" {
            self.position_us + (self.anchor.elapsed().as_micros() as f64 * self.rate) as i64
        } else {
            self.position_us
        }
    }
    fn player_props(&self) -> Vec<(String, V)> {
        vec![
            ("PlaybackStatus".into(), V::Str(self.status.clone())),
            ("LoopStatus".into(), V::Str(self.loop_status.clone())),
            ("Rate".into(), V::F64(self.rate)),
            ("Shuffle".into(), V::Bool(self.shuffle)),
            ("Metadata".into(), V::Dict(self.metadata.clone())),
            ("Volume".into(), V::F64(self.volume)),
            ("Position".into(), V::I64(self.position_now())),
            ("MinimumRate".into(), V::F64(1.0)),
            ("MaximumRate".into(), V::F64(1.0)),
            ("CanGoNext".into(), V::Bool(self.can_go_next)),
            ("CanGoPrevious".into(), V::Bool(self.can_go_previous)),
            ("CanPlay".into(), V::Bool(self.can_play)),
            ("CanPause".into(), V::Bool(self.can_pause)),
            ("CanSeek".into(), V::Bool(self.can_seek)),
            ("CanControl".into(), V::Bool(self.can_control)),
        ]
    }
    fn root_props(&self) -> Vec<(String, V)> {
        let mut v = vec![
            ("CanQuit".into(), V::Bool(self.can_quit)),
            ("CanRaise".into(), V::Bool(self.can_raise)),
            ("HasTrackList".into(), V::Bool(false)),
            ("Identity".into(), V::Str(self.identity.clone())),
            ("SupportedUriSchemes".into(), V::StrArray(vec![])),
            ("SupportedMimeTypes".into(), V::StrArray(vec![])),
        ];
        if let Some(d) = &self.desktop_entry {
            v.push(("DesktopEntry".into(), V::Str(d.clone())));
        }
        v
    }
}

const PLAYER_XML: &str = r#"<interface name="org.mpris.MediaPlayer2.Player">
<method name="Next"/><method name="Previous"/><method name="Pause"/><method name="PlayPause"/><method name="Stop"/><method name="Play"/>
<method name="Seek"><arg direction="in" name="Offset" type="x"/></method>
<method name="SetPosition"><arg direction="in" name="TrackId" type="o"/><arg direction="in" name="Position" type="x"/></method>
<method name="OpenUri"><arg direction="in" name="Uri" type="s"/></method>
<signal name="Seeked"><arg name="Position" type="x"/></signal>
<property name="PlaybackStatus" type="s" access="read"/><property name="LoopStatus" type="s" access="readwrite"/>
<property name="Rate" type="d" access="readwrite"/><property name="Shuffle" type="b" access="readwrite"/>
<property name="Metadata" type="a{sv}" access="read"/><property name="Volume" type="d" access="readwrite"/>
<property name="Position" type="x" access="read"/><property name="MinimumRate" type="d" access="read"/><property name="MaximumRate" type="d" access="read"/>
<property name="CanGoNext" type="b" access="read"/><property name="CanGoPrevious" type="b" access="read"/><property name="CanPlay" type="b" access="read"/>
<property name="CanPause" type="b" access="read"/><property name="CanSeek" type="b" access="read"/><property name="CanControl" type="b" access="read"/>
</interface>"#;
const ROOT_XML: &str = r#"<interface name="org.mpris.MediaPlayer2">
<method name="Raise"/><method name="Quit"/>
<property name="CanQuit" type="b" access="read"/><property name="CanRaise" type="b" access="read"/><property name="HasTrackList" type="b" access="read"/>
<property name="Identity" type="s" access="read"/><property name="DesktopEntry" type="s" access="read"/>
<property name="SupportedUriSchemes" type="as" access="read"/><property name="SupportedMimeTypes" type="as" access="read"/>
</interface>"#;

pub struct Server {
    pub conn: Arc<Conn>,
    pub state: Arc<Mutex<State>>,
    pub name: String,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn same(a: &V, b: &V) -> bool {
    a == b
}

impl Server {
    /// Connect (to `address`, or the session bus), take `name` and serve until dropped.
    pub fn start(address: Option<&str>, name: &str, state: State, on_command: Arc<dyn Fn(Cmd) + Send + Sync>) -> Result<Server, String> {
        let conn: Arc<Conn> = Arc::from(Conn::open(address)?);
        let state = Arc::new(Mutex::new(state));
        let st2 = state.clone();
        let cb = on_command.clone();
        conn.set_handler(Box::new(move |c, m| handle(c, m, &st2, &cb)));
        if !conn.request_name(name)? {
            return Err(format!("{name} is already owned"));
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (s2, c2) = (stop.clone(), conn.clone());
        let thread = std::thread::Builder::new()
            .name("obuntu-mpris".into())
            .spawn(move || {
                crate::frameworks::tsd::ensure();
                while !s2.load(Ordering::SeqCst) {
                    if !c2.pump(50) {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Server { conn, state, name: name.to_string(), stop, thread: Some(thread) })
    }

    /// Change the state; the properties that differ are announced with PropertiesChanged.
    pub fn update(&self, f: impl FnOnce(&mut State)) {
        let (old, new) = {
            let mut g = lock(&self.state);
            let old = g.clone();
            f(&mut g);
            (old, g.clone())
        };
        let mut player = Vec::new();
        let (op, np) = (old.player_props(), new.player_props());
        for ((k, ov), (_, nv)) in op.iter().zip(np.iter()) {
            if k == "Position" {
                continue;
            }
            if !same(ov, nv) {
                player.push((k.clone(), nv.clone()));
            }
        }
        let mut root = Vec::new();
        for ((k, ov), (_, nv)) in old.root_props().iter().zip(new.root_props().iter()) {
            if !same(ov, nv) {
                root.push((k.clone(), nv.clone()));
            }
        }
        // a jump of the position beyond what the clock explains is a seek
        let expected = old.position_now();
        let seeked = new.position_now();
        let jumped = (seeked - expected).abs() > 1_500_000 && old.metadata == new.metadata;
        if !player.is_empty() {
            self.conn.signal(OBJECT, "org.freedesktop.DBus.Properties", "PropertiesChanged", &[V::Str(PLAYER.into()), V::Dict(player), V::StrArray(vec![])]);
        }
        if !root.is_empty() {
            self.conn.signal(OBJECT, "org.freedesktop.DBus.Properties", "PropertiesChanged", &[V::Str(ROOT.into()), V::Dict(root), V::StrArray(vec![])]);
        }
        if jumped {
            self.conn.signal(OBJECT, PLAYER, "Seeked", &[V::I64(seeked)]);
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn props_for(iface: &str, st: &State) -> Option<Vec<(String, V)>> {
    match iface {
        ROOT => Some(st.root_props()),
        PLAYER => Some(st.player_props()),
        _ => None,
    }
}

fn handle(c: &Conn, m: &Msg, st: &Arc<Mutex<State>>, cb: &Arc<dyn Fn(Cmd) + Send + Sync>) -> bool {
    if m.kind() != super::dbus::TYPE_METHOD_CALL || m.path() != OBJECT {
        return false;
    }
    let (iface, member) = (m.interface(), m.member());
    let args = m.args();
    match (iface.as_str(), member.as_str()) {
        ("org.freedesktop.DBus.Introspectable", "Introspect") => {
            let xml = format!("<!DOCTYPE node PUBLIC \"-//freedesktop//DTD D-BUS Object Introspection 1.0//EN\" \"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd\"><node>{ROOT_XML}{PLAYER_XML}<interface name=\"org.freedesktop.DBus.Properties\"><method name=\"Get\"><arg direction=\"in\" type=\"s\"/><arg direction=\"in\" type=\"s\"/><arg direction=\"out\" type=\"v\"/></method><method name=\"GetAll\"><arg direction=\"in\" type=\"s\"/><arg direction=\"out\" type=\"a{{sv}}\"/></method><method name=\"Set\"><arg direction=\"in\" type=\"s\"/><arg direction=\"in\" type=\"s\"/><arg direction=\"in\" type=\"v\"/></method><signal name=\"PropertiesChanged\"><arg type=\"s\"/><arg type=\"a{{sv}}\"/><arg type=\"as\"/></signal></interface></node>");
            c.reply(m, &[V::Str(xml)]);
            true
        }
        ("org.freedesktop.DBus.Properties", "Get") => {
            let (Some(R::Str(i)), Some(R::Str(p))) = (args.first(), args.get(1)) else {
                c.error(m, "org.freedesktop.DBus.Error.InvalidArgs", "Get(ss)");
                return true;
            };
            let g = lock(st);
            match props_for(i, &g).and_then(|l| l.into_iter().find(|(k, _)| k == p)) {
                Some((_, v)) => c.reply(m, &[V::Variant(Box::new(v))]),
                None => c.error(m, "org.freedesktop.DBus.Error.UnknownProperty", &format!("{i}.{p}")),
            }
            true
        }
        ("org.freedesktop.DBus.Properties", "GetAll") => {
            let Some(R::Str(i)) = args.first() else {
                c.error(m, "org.freedesktop.DBus.Error.InvalidArgs", "GetAll(s)");
                return true;
            };
            let g = lock(st);
            match props_for(i, &g) {
                Some(l) => c.reply(m, &[V::Dict(l)]),
                None => c.error(m, "org.freedesktop.DBus.Error.UnknownInterface", i),
            }
            true
        }
        ("org.freedesktop.DBus.Properties", "Set") => {
            let (Some(R::Str(i)), Some(R::Str(p)), Some(R::Variant(v))) = (args.first(), args.get(1), args.get(2)) else {
                c.error(m, "org.freedesktop.DBus.Error.InvalidArgs", "Set(ssv)");
                return true;
            };
            if i != PLAYER {
                c.error(m, "org.freedesktop.DBus.Error.PropertyReadOnly", p);
                return true;
            }
            let g = lock(st);
            let cmd = match (p.as_str(), v.as_ref()) {
                ("Volume", R::F64(x)) if g.can_control => Some(Cmd::SetVolume(*x)),
                ("LoopStatus", R::Str(s)) if g.can_set_loop => Some(Cmd::SetLoop(s.clone())),
                ("Shuffle", R::Bool(b)) if g.can_set_shuffle => Some(Cmd::SetShuffle(*b)),
                ("Rate", R::F64(x)) if g.can_control => Some(Cmd::SetRate(*x)),
                _ => None,
            };
            drop(g);
            match cmd {
                Some(cmd) => {
                    cb(cmd);
                    c.reply(m, &[]);
                }
                None => c.error(m, "org.freedesktop.DBus.Error.PropertyReadOnly", p),
            }
            true
        }
        (ROOT, "Raise") | (ROOT, "Quit") => {
            let g = lock(st);
            let ok = if member == "Raise" { g.can_raise } else { g.can_quit };
            drop(g);
            if ok {
                cb(if member == "Raise" { Cmd::Raise } else { Cmd::Quit });
            }
            c.reply(m, &[]);
            true
        }
        (PLAYER, name) => {
            let g = lock(st);
            if !g.can_control {
                drop(g);
                c.error(m, "org.freedesktop.DBus.Error.NotSupported", "this player does not accept control");
                return true;
            }
            let pos = g.position_now();
            drop(g);
            let cmd = match name {
                "Play" => Some(Cmd::Play),
                "Pause" => Some(Cmd::Pause),
                "PlayPause" => Some(Cmd::PlayPause),
                "Stop" => Some(Cmd::Stop),
                "Next" => Some(Cmd::Next),
                "Previous" => Some(Cmd::Previous),
                "Seek" => match args.first() {
                    Some(R::I64(o)) => Some(Cmd::Seek(*o)),
                    _ => None,
                },
                "SetPosition" => match (args.first(), args.get(1)) {
                    (Some(R::Obj(_)), Some(R::I64(p))) => Some(Cmd::SetPosition(*p)),
                    _ => None,
                },
                "OpenUri" => match args.first() {
                    Some(R::Str(u)) => Some(Cmd::OpenUri(u.clone())),
                    _ => None,
                },
                _ => None,
            };
            let _ = pos;
            match cmd {
                Some(cmd) => {
                    cb(cmd);
                    c.reply(m, &[]);
                }
                None => c.error(m, "org.freedesktop.DBus.Error.UnknownMethod", name),
            }
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Command, Stdio};

    struct Daemon {
        child: Child,
        pub address: String,
    }
    impl Drop for Daemon {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    /// A private bus in TMPDIR (never the user's session bus).
    fn private_bus() -> Option<Daemon> {
        let dir = std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".into());
        let conf = format!("{dir}/obuntu-bus-{}.conf", std::process::id());
        std::fs::write(&conf, format!("<!DOCTYPE busconfig PUBLIC \"-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN\" \"http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd\"><busconfig><type>session</type><listen>unix:tmpdir={dir}</listen><auth>EXTERNAL</auth><policy context=\"default\"><allow send_destination=\"*\" eavesdrop=\"true\"/><allow eavesdrop=\"true\"/><allow own=\"*\"/></policy></busconfig>")).ok()?;
        let mut child = Command::new("dbus-daemon").args([&format!("--config-file={conf}"), "--print-address", "--nofork"]).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
        let mut line = String::new();
        BufReader::new(child.stdout.take()?).read_line(&mut line).ok()?;
        let _ = std::fs::remove_file(&conf);
        let address = line.trim().to_string();
        if address.is_empty() {
            let _ = child.kill();
            return None;
        }
        Some(Daemon { child, address })
    }

    #[test]
    fn mpris_player_serves_properties_and_commands_on_a_private_bus() {
        if super::super::dbus::api().is_none() {
            eprintln!("SKIP mpris: libdbus-1 not installed");
            return;
        }
        let Some(bus) = private_bus() else {
            eprintln!("SKIP mpris: dbus-daemon not available");
            return;
        };
        let commands: Arc<Mutex<Vec<Cmd>>> = Arc::new(Mutex::new(Vec::new()));
        let c2 = commands.clone();
        let mut st = State::new("Test Player");
        st.can_control = true;
        st.can_play = true;
        st.can_pause = true;
        st.can_go_next = true;
        let server = Server::start(Some(&bus.address), "org.mpris.MediaPlayer2.obuntu_test", st, Arc::new(move |c| c2.lock().unwrap().push(c))).expect("start");
        // a second client on the same bus
        let client = Conn::open(Some(&bus.address)).expect("client");
        client.add_match("type='signal',interface='org.freedesktop.DBus.Properties',path='/org/mpris/MediaPlayer2'");
        let dest = "org.mpris.MediaPlayer2.obuntu_test";
        let get = |iface: &str, prop: &str| client.call(dest, OBJECT, "org.freedesktop.DBus.Properties", "Get", &[V::Str(iface.into()), V::Str(prop.into())], 2000);
        // root + player properties
        assert_eq!(get(ROOT, "Identity").unwrap(), vec![R::Variant(Box::new(R::Str("Test Player".into())))]);
        assert_eq!(get(PLAYER, "PlaybackStatus").unwrap(), vec![R::Variant(Box::new(R::Str("Stopped".into())))]);
        // the app publishes a track and starts playing
        server.update(|s| {
            s.status = "Playing".into();
            s.position_us = 5_000_000;
            s.anchor = std::time::Instant::now();
            s.metadata = vec![
                ("mpris:trackid".into(), V::Obj("/org/obuntu/mac/track/1".into())),
                ("mpris:length".into(), V::I64(200_000_000)),
                ("xesam:title".into(), V::Str("Song".into())),
                ("xesam:artist".into(), V::StrArray(vec!["Artist".into()])),
            ];
        });
        let md = get(PLAYER, "Metadata").unwrap();
        let R::Variant(inner) = &md[0] else { panic!("variant") };
        let R::Dict(entries) = inner.as_ref() else { panic!("dict {inner:?}") };
        let title = entries.iter().find(|(k, _)| k == "xesam:title").map(|(_, v)| v.clone());
        assert_eq!(title, Some(R::Variant(Box::new(R::Str("Song".into())))));
        assert_eq!(entries.iter().find(|(k, _)| k == "mpris:length").map(|(_, v)| v.clone()), Some(R::Variant(Box::new(R::I64(200_000_000)))));
        // Position advances while playing
        std::thread::sleep(std::time::Duration::from_millis(200));
        let R::Variant(p) = &get(PLAYER, "Position").unwrap()[0] else { panic!() };
        let R::I64(pos) = **p else { panic!("{p:?}") };
        assert!(pos >= 5_100_000 && pos < 6_500_000, "position {pos}");
        // the PropertiesChanged signal reaches a client
        let seen: Arc<Mutex<Vec<Vec<R>>>> = Arc::new(Mutex::new(Vec::new()));
        let s2 = seen.clone();
        client.set_handler(Box::new(move |_, m| {
            if m.kind() == crate::frameworks::mediaplayer::dbus::TYPE_SIGNAL && m.member() == "PropertiesChanged" {
                s2.lock().unwrap().push(m.args());
            }
            false
        }));
        server.update(|s| s.status = "Paused".into());
        let paused = R::Variant(Box::new(R::Str("Paused".into())));
        let mut found = false;
        for _ in 0..20 {
            client.pump(50);
            found = seen.lock().unwrap().iter().any(|sig| sig[0] == R::Str(PLAYER.into()) && matches!(&sig[1], R::Dict(d) if d.iter().any(|(k, v)| k == "PlaybackStatus" && *v == paused)));
            if found {
                break;
            }
        }
        assert!(found, "PropertiesChanged(PlaybackStatus=Paused) not seen: {:?}", seen.lock().unwrap());
        // GetAll
        let all = client.call(dest, OBJECT, "org.freedesktop.DBus.Properties", "GetAll", &[V::Str(PLAYER.into())], 2000).unwrap();
        let R::Dict(d) = &all[0] else { panic!() };
        assert!(d.iter().any(|(k, _)| k == "CanGoNext"));
        // methods reach the app's command targets
        for m in ["Play", "Pause", "PlayPause", "Next", "Previous"] {
            client.call(dest, OBJECT, PLAYER, m, &[], 2000).unwrap();
        }
        client.call(dest, OBJECT, PLAYER, "Seek", &[V::I64(10_000_000)], 2000).unwrap();
        client.call(dest, OBJECT, PLAYER, "SetPosition", &[V::Obj("/org/obuntu/mac/track/1".into()), V::I64(42_000_000)], 2000).unwrap();
        assert_eq!(*commands.lock().unwrap(), vec![Cmd::Play, Cmd::Pause, Cmd::PlayPause, Cmd::Next, Cmd::Previous, Cmd::Seek(10_000_000), Cmd::SetPosition(42_000_000)]);
        // unknown property / method errors
        assert!(get(PLAYER, "Nope").is_err());
        assert!(client.call(dest, OBJECT, PLAYER, "Explode", &[], 2000).is_err());
        // introspection lists the interfaces
        let x = client.call(dest, OBJECT, "org.freedesktop.DBus.Introspectable", "Introspect", &[], 2000).unwrap();
        let R::Str(xml) = &x[0] else { panic!() };
        assert!(xml.contains("org.mpris.MediaPlayer2.Player") && xml.contains("PlayPause"));
        drop(server);
    }
}
