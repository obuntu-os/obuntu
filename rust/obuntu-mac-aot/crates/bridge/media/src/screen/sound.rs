//! What the other programs play, for an app that shares the screen with its sound.
//!
//! Each is listened to by itself and all are put together here, so that an app can be left out:
//! those it shares with would hear themselves otherwise.

use crate::avf::reader::pcm_sample;
use crate::format;
use crate::obj::lock;
use crate::time::CMTime;
use obuntu_bridge_audio::cf::{self, CFTypeRef};
use obuntu_bridge_audio::converter::Conv;
use obuntu_bridge_audio::types::{Asbd, AudioBuffer};
use obuntu_bridge_audio::{backend, pod, pw};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const RATE: u32 = 48000;
const CHANNELS: u32 = 2;
/// How much is put together at once.
const PART: Duration = Duration::from_millis(20);
const FRAMES: usize = RATE as usize / 50;
/// What waits at most, so that nothing falls behind.
const MOST: usize = FRAMES * CHANNELS as usize * 10;

type Heard = Arc<Mutex<VecDeque<f32>>>;
struct Program {
    heard: Heard,
    /// It is given some before it begins, so that it does not stop and start.
    began: bool,
    _stream: pw::PwStream,
}

fn listen(serial: u64) -> Option<Program> {
    let heard = Heard::default();
    let own = heard.clone();
    let cfg = pw::AudioCfg {
        name: format!("{} (screen sharing)", backend::app_name()),
        output: false,
        rate: RATE,
        channels: CHANNELS,
        fmt: pod::AF_F32,
        frames: FRAMES as u32 / 2,
        target: Some(serial.to_string()),
        autoconnect: true,
        role: "Production",
        // It is that program or nothing: never the microphone instead.
        extra: vec![("node.dont-reconnect".into(), "true".into()), ("node.dont-fallback".into(), "true".into())],
    };
    let io = pw::Io::In(Box::new(move |b, _| {
        let mut q = lock(&own);
        q.extend(b.chunks_exact(4).map(|s| f32::from_ne_bytes([s[0], s[1], s[2], s[3]])));
        let over = q.len().saturating_sub(MOST);
        q.drain(..over);
    }));
    let s = pw::PwStream::audio(&cfg, io).ok()?;
    s.set_active(true);
    Some(Program { heard, began: false, _stream: s })
}

/// The first process of the app that a process is part of: the last of those above it that run
/// the same engine.
pub fn first_of(pid: u32) -> u32 {
    let runs = |pid: u32| -> Option<PathBuf> { std::fs::read_link(format!("/proc/{pid}/exe")).ok() };
    let above = |pid: u32| -> Option<u32> {
        let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // The name before it may have anything in it, brackets too.
        s.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
    };
    let engine = runs(pid);
    let (mut at, mut steps) = (pid, 0);
    while let Some(up) = above(at).filter(|&u| u > 1 && engine.is_some() && runs(u) == engine && steps < 32) {
        (at, steps) = (up, steps + 1);
    }
    at
}

/// Everything that plays, put together: 20 ms of it each time.
#[derive(Default)]
pub struct Mixer {
    programs: HashMap<u64, Program>,
    /// Whose sound is left out: the first process of this app, if any.
    pub without: Option<u32>,
}
impl Mixer {
    /// Begins to listen to those that are new, and forgets those that are gone.
    pub fn look(&mut self) {
        let now = pw::playing();
        self.programs.retain(|s, _| now.iter().any(|n| n.0 == *s));
        for (serial, pid) in now {
            let own = self.without.is_some_and(|w| first_of(pid) == w);
            if !own && !self.programs.contains_key(&serial) {
                self.programs.extend(listen(serial).map(|p| (serial, p)));
            }
        }
    }
    pub fn next(&mut self) -> Vec<f32> {
        let mut out = vec![0f32; FRAMES * CHANNELS as usize];
        for p in self.programs.values_mut() {
            let mut q = lock(&p.heard);
            p.began = if p.began { !q.is_empty() } else { q.len() >= out.len() * 2 };
            if p.began {
                let n = q.len().min(out.len());
                out.iter_mut().zip(q.drain(..n)).for_each(|(o, s)| *o += s);
            }
        }
        out.iter_mut().for_each(|o| *o = o.clamp(-1.0, 1.0));
        out
    }
}

/// Gives samples in an app's format until `each` says no more.
pub fn run(rate: u32, channels: u32, without_us: bool, mut each: impl FnMut(CFTypeRef) -> bool) {
    pw::nodes();
    let to = Asbd::pcm_f32(rate as f64, channels, false);
    let Ok(mut conv) = Conv::new(Asbd::pcm_f32(RATE as f64, CHANNELS, true), to) else { return };
    let desc = format::new_audio(to, &[], &[], std::ptr::null());
    let mut m = Mixer { without: without_us.then(|| first_of(std::process::id())), ..Default::default() };
    let (mut next, mut turn) = (Instant::now(), 0u32);
    loop {
        // Who plays is looked at five times a second.
        if turn % 10 == 0 {
            m.look();
        }
        turn = turn.wrapping_add(1);
        let at = backend::host_time_ns();
        let part = m.next();
        let buffer = AudioBuffer { channels: CHANNELS, size: std::mem::size_of_val(&part[..]) as u32, data: part.as_ptr() as *mut u8 };
        conv.feed(&[buffer], FRAMES, &[]);
        let go = match pcm_sample(&mut conv, desc, CMTime::new(at as i64, 1_000_000_000)) {
            Some((s, _)) => {
                let go = each(s);
                cf::release(s);
                go
            }
            None => true,
        };
        if !go {
            break;
        }
        next += PART;
        // After a long stop it goes on from now.
        next = next.max(Instant::now() - PART * 5);
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
    cf::release(desc);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_program_plays_is_heard_unless_it_is_left_out() {
        if pw::get().is_none() {
            return eprintln!("SKIP: PipeWire is not reachable");
        }
        pw::nodes();
        // It plays to nobody but those who ask for it, so nothing is to be heard in the room.
        let cfg = pw::AudioCfg { name: "obuntu-mac-test-tone".into(), output: true, rate: RATE, channels: 2, fmt: pod::AF_F32, frames: 480, target: None, autoconnect: false, role: "Test", extra: vec![] };
        let tone = pw::PwStream::audio(&cfg, pw::Io::Out(Box::new(|b, _| b.chunks_exact_mut(4).for_each(|s| s.copy_from_slice(&0.25f32.to_ne_bytes()))))).unwrap();
        tone.set_active(true);
        assert!(tone.wait_connected(3000) >= pw::ST_PAUSED);
        let me = std::process::id();
        let from = Instant::now();
        while !pw::playing().iter().any(|p| p.1 == me) {
            assert!(from.elapsed().as_secs() < 5, "it is not told of: {:?}", pw::playing());
            std::thread::sleep(Duration::from_millis(10));
        }
        // Only what the test plays: others may be playing on this computer.
        let mut m = Mixer { without: Some(first_of(me)), ..Default::default() };
        m.look();
        let mine: Vec<u64> = pw::playing().into_iter().filter(|p| p.1 == me).map(|p| p.0).collect();
        assert!(!mine.iter().any(|s| m.programs.contains_key(s)));
        let mut m = Mixer::default();
        m.programs.extend(listen(mine[0]).map(|p| (mine[0], p)));
        let from = Instant::now();
        loop {
            std::thread::sleep(PART);
            let p = m.next();
            assert_eq!(p.len(), FRAMES * 2);
            if p.iter().all(|s| (*s - 0.25).abs() < 0.01) {
                break;
            }
            assert!(from.elapsed().as_secs() < 10, "nothing is heard: {:?}", &p[..4]);
        }
    }

    #[test]
    fn processes_know_whose_they_are() {
        let me = std::process::id();
        assert_eq!(first_of(first_of(me)), first_of(me));
        // Another program below this one is not part of it.
        let mut c = std::process::Command::new("sleep").arg("5").spawn().unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(first_of(c.id()), c.id());
        c.kill().unwrap();
        c.wait().unwrap();
    }
}
