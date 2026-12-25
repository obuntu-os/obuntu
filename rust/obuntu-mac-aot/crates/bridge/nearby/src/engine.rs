//! Finds and tells of services: what to say when, and what to make of what is heard. It has
//! no socket and no clock of its own, so that it can be tried without a network.

use crate::packet::{name, same, Data, Name, Packet, Record, A, AAAA, ANY, PTR, SRV, TXT};
use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A service, as far as it is known.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Service {
    pub name: String,
    /// Without its end: `_ipp._tcp`.
    pub kind: String,
    pub host: String,
    pub port: u16,
    pub text: Vec<u8>,
    pub addresses: Vec<IpAddr>,
}
#[derive(Clone, Debug, PartialEq)]
pub enum News {
    Found(Service),
    Lost(Service),
    /// Its place, or what it says, is known or is another.
    Resolved(Service),
    /// Ours is told of by this name.
    Published(Service),
}
pub type Hear = Arc<dyn Fn(&News) + Send + Sync>;

struct Known {
    record: Record,
    until: Instant,
}
enum Work {
    Browse { kind: Name, found: Vec<Name> },
    Resolve { full: Name, last: Option<Service> },
    Publish { service: Service, tries: u32, sent: u32 },
}
struct Job {
    id: u64,
    work: Work,
    hear: Hear,
    next: Instant,
    wait: Duration,
}
#[derive(Default)]
pub struct Engine {
    known: Vec<Known>,
    jobs: Vec<Job>,
    last: u64,
    /// What this computer is called and where it is, for what it publishes.
    pub host: String,
    pub addresses: Vec<IpAddr>,
    news: Vec<(Hear, News)>,
}
const LOCAL: &str = "local";
const LONG: u32 = 4500;
const SHORT: u32 = 120;
const PROBES: u32 = 3;

fn full_kind(kind: &str) -> Name {
    let mut n = name(kind);
    n.push(LOCAL.into());
    n
}
fn full(s: &Service) -> Name {
    std::iter::once(s.name.clone()).chain(full_kind(&s.kind)).collect()
}
fn plain(n: &Name) -> Option<Service> {
    let (first, rest) = n.split_first()?;
    let (end, kind) = rest.split_last()?;
    end.eq_ignore_ascii_case(LOCAL).then(|| Service { name: first.clone(), kind: kind.join("."), ..Default::default() })
}
fn next_name(n: &str) -> String {
    // "Name", then "Name (2)", and so on.
    let numbered = n.strip_suffix(')').and_then(|n| n.rsplit_once(" (")).and_then(|(a, b)| Some((a, b.parse::<u32>().ok()?)));
    numbered.map_or_else(|| format!("{n} (2)"), |(a, i)| format!("{a} ({})", i + 1))
}

impl Engine {
    fn job(&mut self, now: Instant, work: Work, hear: Hear) -> u64 {
        self.last += 1;
        self.jobs.push(Job { id: self.last, work, hear, next: now, wait: Duration::from_secs(1) });
        self.look();
        self.last
    }
    pub fn browse(&mut self, now: Instant, kind: &str, hear: Hear) -> u64 {
        self.job(now, Work::Browse { kind: full_kind(kind), found: Vec::new() }, hear)
    }
    pub fn resolve(&mut self, now: Instant, service: &Service, hear: Hear) -> u64 {
        self.job(now, Work::Resolve { full: full(service), last: None }, hear)
    }
    pub fn publish(&mut self, now: Instant, service: Service, hear: Hear) -> u64 {
        self.job(now, Work::Publish { service, tries: 0, sent: 0 }, hear)
    }
    /// Says something else with a service that is told of.
    pub fn change_text(&mut self, now: Instant, id: u64, text: Vec<u8>) {
        if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) {
            if let Work::Publish { service, sent, .. } = &mut j.work {
                service.text = text;
                (*sent, j.next) = (0, now);
            }
        }
    }
    /// Ends one; what is to be said then.
    pub fn end(&mut self, id: u64) -> Option<Packet> {
        let i = self.jobs.iter().position(|j| j.id == id)?;
        match self.jobs.remove(i).work {
            Work::Publish { service, tries, .. } if tries >= PROBES => {
                let gone = |mut r: Record| {
                    r.lasts = 0;
                    r
                };
                Some(Packet { is_answer: true, records: self.records(&service).into_iter().filter(|r| r.kind != A && r.kind != AAAA).map(gone).collect(), ..Default::default() })
            }
            _ => None,
        }
    }
    fn records(&self, s: &Service) -> Vec<Record> {
        let host = if s.host.is_empty() { &self.host } else { &s.host };
        let host = name(host.strip_suffix(".local").unwrap_or(host)).into_iter().chain([LOCAL.to_owned()]).collect::<Name>();
        // One with nothing to say still says so.
        let text = if s.text.is_empty() { vec![0] } else { s.text.clone() };
        let r = |name: Name, kind, lasts, only, data| Record { name, kind, lasts, only, data };
        let mut all = vec![
            r(full_kind(&s.kind), PTR, LONG, false, Data::Points(full(s))),
            r(full(s), SRV, SHORT, true, Data::At { host: host.clone(), port: s.port }),
            r(full(s), TXT, LONG, true, Data::Text(text)),
        ];
        all.extend(self.addresses.iter().map(|a| r(host.clone(), if a.is_ipv4() { A } else { AAAA }, SHORT, true, Data::Address(*a))));
        all
    }

    /// What is to be sent now, and when to ask again.
    pub fn due(&mut self, now: Instant) -> (Vec<Packet>, Instant) {
        let mut out = Vec::new();
        let old: usize = self.known.len();
        self.known.retain(|k| k.until > now);
        if self.known.len() != old {
            self.look();
        }
        let known: Vec<Record> = self.known.iter().map(|k| k.record.clone()).collect();
        for i in 0..self.jobs.len() {
            if self.jobs[i].next > now {
                continue;
            }
            let publishing = if let Work::Publish { service, tries, sent } = &self.jobs[i].work { Some((service.clone(), *tries, *sent)) } else { None };
            let j = &mut self.jobs[i];
            match &mut j.work {
                Work::Browse { kind, .. } => {
                    // Those that are known need not answer.
                    let had = known.iter().filter(|r| r.kind == PTR && same(&r.name, kind)).cloned().collect();
                    out.push(Packet { asks: vec![(kind.clone(), PTR)], records: had, ..Default::default() });
                    j.next = now + j.wait;
                    j.wait = (j.wait * 3).min(Duration::from_secs(600));
                }
                Work::Resolve { full, last } => {
                    let mut asks = vec![(full.clone(), SRV), (full.clone(), TXT)];
                    let host = known.iter().find(|r| r.kind == SRV && same(&r.name, full)).and_then(|r| if let Data::At { host, .. } = &r.data { Some(host.clone()) } else { None });
                    asks.extend(host.into_iter().flat_map(|h| [(h.clone(), A), (h, AAAA)]));
                    out.push(Packet { asks, ..Default::default() });
                    j.next = now + j.wait;
                    j.wait = if last.is_some() { Duration::from_secs(60) } else { (j.wait * 2).min(Duration::from_secs(30)) };
                }
                Work::Publish { tries, sent, .. } => {
                    let Some((service, had, told)) = publishing else { continue };
                    if had < PROBES {
                        // Whether someone else is called that.
                        *tries += 1;
                        j.next = now + Duration::from_millis(250);
                        out.push(Packet { asks: vec![(full(&service), ANY)], ..Default::default() });
                    } else {
                        *sent += 1;
                        if told == 0 {
                            self.news.push((j.hear.clone(), News::Published(service.clone())));
                        }
                        // Said a few times, and after that when it is asked for.
                        j.next = now + if told < 2 { Duration::from_secs(1) } else { Duration::from_secs(LONG as u64 / 2) };
                        out.push(Packet { is_answer: true, records: self.records(&service), ..Default::default() });
                    }
                }
            }
        }
        let next = self.jobs.iter().map(|j| j.next).chain(self.known.iter().map(|k| k.until)).min().unwrap_or(now + Duration::from_secs(60));
        (out, next)
    }
    /// Takes in a packet; what is to be answered.
    pub fn take(&mut self, now: Instant, p: &Packet) -> Option<Packet> {
        if !p.is_answer {
            return self.answer(p);
        }
        for r in &p.records {
            if r.data == Data::Other || r.name.last().is_none_or(|l| !l.eq_ignore_ascii_case(LOCAL)) {
                continue;
            }
            self.conflict(now, r);
            let is = |k: &Known| k.record.kind == r.kind && same(&k.record.name, &r.name);
            // One that is gone may be said once more by who has it, within a second.
            const SOON: Duration = Duration::from_secs(1);
            if r.only {
                self.known.retain(|k| !is(k) || k.record.data == r.data || p.records.contains(&k.record));
            }
            let until = if r.lasts == 0 { now + SOON } else { now + Duration::from_secs(r.lasts as u64) };
            match self.known.iter_mut().find(|k| is(k) && k.record.data == r.data) {
                Some(k) => k.until = until,
                // What is gone and was never known is no news.
                None if r.lasts == 0 => {}
                None => {
                    const MOST: usize = 4096;
                    if self.known.len() < MOST {
                        self.known.push(Known { record: r.clone(), until });
                    }
                }
            }
        }
        self.look();
        None
    }
    fn conflict(&mut self, now: Instant, r: &Record) {
        let own: Vec<(u64, Vec<Record>)> = self.jobs.iter().filter_map(|j| if let Work::Publish { service, .. } = &j.work { Some((j.id, self.records(service))) } else { None }).collect();
        for (id, records) in own {
            let mine = records.iter().find(|m| m.kind == SRV && r.kind == SRV && same(&m.name, &r.name));
            if mine.is_some_and(|m| m.data != r.data) {
                if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) {
                    if let Work::Publish { service, tries, sent } = &mut j.work {
                        service.name = next_name(&service.name);
                        (*tries, *sent, j.next) = (0, 0, now);
                    }
                }
            }
        }
    }
    fn answer(&self, p: &Packet) -> Option<Packet> {
        let mut out: Vec<Record> = Vec::new();
        let ours = self.jobs.iter().filter_map(|j| if let Work::Publish { service, tries, .. } = &j.work { (*tries >= PROBES).then_some(service) } else { None });
        for s in ours {
            let all = self.records(s);
            let asked = |r: &Record| p.asks.iter().any(|(n, k)| same(n, &r.name) && (*k == r.kind || *k == ANY));
            let had = |r: &Record| p.records.iter().any(|x| x.kind == r.kind && x.data == r.data && same(&x.name, &r.name) && x.lasts >= r.lasts / 2);
            if all.iter().any(|r| asked(r) && !had(r)) {
                // With all else that is wanted next.
                out.extend(all.into_iter().filter(|r| !had(r)));
            }
        }
        (!out.is_empty()).then(|| Packet { is_answer: true, records: out, ..Default::default() })
    }
    fn service(&self, full: &Name) -> Option<Service> {
        let mut s = plain(full)?;
        let of = |n: &Name, k: u16| self.known.iter().filter(|x| x.record.kind == k && same(&x.record.name, n)).map(|x| x.record.data.clone()).collect::<Vec<_>>();
        let host = of(full, SRV).into_iter().find_map(|d| if let Data::At { host, port } = d { Some((host, port)) } else { None });
        if let Some((host, port)) = host {
            (s.host, s.port) = (host.join("."), port);
            s.addresses = [A, AAAA].iter().flat_map(|k| of(&host, *k)).filter_map(|d| if let Data::Address(a) = d { Some(a) } else { None }).collect();
        }
        s.text = of(full, TXT).into_iter().find_map(|d| if let Data::Text(t) = d { Some(t) } else { None }).unwrap_or_default();
        Some(s)
    }
    /// Finds what is new for each of those who listen.
    fn look(&mut self) {
        for i in 0..self.jobs.len() {
            match &self.jobs[i].work {
                Work::Browse { kind, found } => {
                    let now: Vec<Name> = self.known.iter().filter(|k| k.record.kind == PTR && same(&k.record.name, kind)).filter_map(|k| if let Data::Points(n) = &k.record.data { Some(n.clone()) } else { None }).collect();
                    let new: Vec<Service> = now.iter().filter(|n| !found.iter().any(|f| same(f, n))).filter_map(|n| self.service(n)).collect();
                    let gone: Vec<Service> = found.iter().filter(|f| !now.iter().any(|n| same(f, n))).filter_map(plain).collect();
                    let hear = self.jobs[i].hear.clone();
                    self.news.extend(new.into_iter().map(News::Found).chain(gone.into_iter().map(News::Lost)).map(|n| (hear.clone(), n)));
                    if let Work::Browse { found, .. } = &mut self.jobs[i].work {
                        *found = now;
                    }
                }
                Work::Resolve { full, last } => {
                    let has_text = self.known.iter().any(|k| k.record.kind == TXT && same(&k.record.name, full));
                    let s = self.service(full).filter(|s| s.port != 0 && has_text && !s.addresses.is_empty());
                    if s.is_some() && s != *last {
                        self.news.extend(s.clone().map(|s| (self.jobs[i].hear.clone(), News::Resolved(s))));
                        if let Work::Resolve { last, .. } = &mut self.jobs[i].work {
                            *last = s;
                        }
                    } else if s.is_none() && last.is_none() {
                        // Part of it is known: the rest is asked for at once.
                        let part = self.known.iter().any(|k| k.record.kind == SRV && same(&k.record.name, full));
                        let j = &mut self.jobs[i];
                        if part && j.wait > Duration::from_secs(1) {
                            (j.next, j.wait) = (j.next - j.wait / 2, Duration::from_secs(1));
                        }
                    }
                }
                Work::Publish { .. } => {}
            }
        }
    }
    /// What there is to tell; the caller does so without the engine.
    pub fn news(&mut self) -> Vec<(Hear, News)> {
        std::mem::take(&mut self.news)
    }
}

/// `key=value` pairs as records have them, and back.
pub fn text_record(pairs: &[(String, Option<Vec<u8>>)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (k, v) in pairs {
        let mut one = k.clone().into_bytes();
        if let Some(v) = v {
            one.push(b'=');
            one.extend(v);
        }
        one.truncate(255);
        out.push(one.len() as u8);
        out.extend(one);
    }
    out
}
pub fn text_pairs(mut b: &[u8]) -> Vec<(String, Option<Vec<u8>>)> {
    let mut out: Vec<(String, Option<Vec<u8>>)> = Vec::new();
    while let Some((&n, rest)) = b.split_first() {
        let n = (n as usize).min(rest.len());
        let (one, more) = rest.split_at(n);
        b = more;
        let mut parts = one.splitn(2, |c| *c == b'=');
        let k = String::from_utf8_lossy(parts.next().unwrap_or_default()).into_owned();
        // The first of a name is the one that counts.
        if !k.is_empty() && !out.iter().any(|x| x.0.eq_ignore_ascii_case(&k)) {
            out.push((k, parts.next().map(<[u8]>::to_vec)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    type Log = Arc<Mutex<Vec<News>>>;
    fn log() -> (Log, Hear) {
        let l = Log::default();
        let own = l.clone();
        (l, Arc::new(move |n: &News| own.lock().unwrap().push(n.clone())))
    }
    /// Some computers on a network of their own, and time that goes as it is told.
    struct Net {
        all: Vec<Engine>,
        now: Instant,
        sent: usize,
    }
    impl Net {
        fn new(n: u8) -> Net {
            let all = (0..n).map(|i| Engine { host: format!("box{i}"), addresses: vec![[192, 0, 2, i].into()], ..Default::default() }).collect();
            Net { all, now: Instant::now(), sent: 0 }
        }
        fn send(&mut self, from: usize, p: Packet) {
            self.sent += 1;
            let p = Packet::read(&p.bytes()).unwrap();
            for i in (0..self.all.len()).filter(|&i| i != from) {
                if let Some(a) = self.all[i].take(self.now, &p) {
                    self.send(i, a);
                }
            }
        }
        fn go(&mut self, seconds: f64) {
            for _ in 0..(seconds * 10.0) as usize {
                for i in 0..self.all.len() {
                    let (out, _) = self.all[i].due(self.now);
                    out.into_iter().for_each(|p| self.send(i, p));
                }
                self.all.iter_mut().flat_map(|e| e.news()).for_each(|(h, n)| h(&n));
                self.now += Duration::from_millis(100);
            }
        }
    }
    fn printer() -> Service {
        Service { name: "Front desk 1.2".into(), kind: "_ipp._tcp".into(), port: 631, text: text_record(&[("a".into(), Some(b"1".to_vec()))]), ..Default::default() }
    }

    #[test]
    fn a_service_is_found_looked_up_and_lost() {
        let mut net = Net::new(2);
        let (told, hear) = log();
        net.all[1].browse(net.now, "_ipp._tcp", hear);
        net.go(2.0);
        assert!(told.lock().unwrap().is_empty());
        let (ours, own) = log();
        let id = net.all[0].publish(net.now, printer(), own);
        net.go(2.0);
        assert!(matches!(&ours.lock().unwrap()[..], [News::Published(s)] if s.name == "Front desk 1.2"));
        let found = told.lock().unwrap().clone();
        assert!(matches!(&found[..], [News::Found(s)] if s.name == "Front desk 1.2" && s.kind == "_ipp._tcp"), "{found:?}");
        let (where_, hear) = log();
        net.all[1].resolve(net.now, &printer(), hear);
        net.go(1.0);
        let s = Service { host: "box0.local".into(), addresses: vec![[192, 0, 2, 0].into()], ..printer() };
        assert_eq!(*where_.lock().unwrap(), [News::Resolved(s.clone())]);
        // It says something else, and then goes.
        net.all[0].change_text(net.now, id, b"\x03a=2".to_vec());
        net.go(1.5);
        assert_eq!(where_.lock().unwrap().last(), Some(&News::Resolved(Service { text: b"\x03a=2".to_vec(), ..s })));
        let bye = net.all[0].end(id).unwrap();
        net.send(0, bye);
        net.go(2.0);
        assert!(matches!(told.lock().unwrap().last(), Some(News::Lost(s)) if s.name == "Front desk 1.2"));
    }

    #[test]
    fn two_of_one_name_get_two_names() {
        let mut net = Net::new(3);
        let ((a, one), (b, two), (seen, hear)) = (log(), log(), log());
        net.all[0].publish(net.now, printer(), one);
        net.go(2.0);
        net.all[1].publish(net.now, printer(), two);
        net.go(4.0);
        assert!(matches!(a.lock().unwrap().last(), Some(News::Published(s)) if s.name == "Front desk 1.2"));
        assert!(matches!(b.lock().unwrap().last(), Some(News::Published(s)) if s.name == "Front desk 1.2 (2)"));
        // Who comes later finds both, and they are left in peace after that.
        net.all[2].browse(net.now, "_IPP._tcp", hear);
        net.go(5.0);
        assert_eq!(seen.lock().unwrap().len(), 2);
        let before = net.sent;
        net.go(20.0);
        assert!(net.sent - before < 12, "{}", net.sent - before);
        assert_eq!(next_name("x (9)"), "x (10)");
    }

    #[test]
    fn one_that_goes_without_a_word_is_lost_in_time() {
        let mut net = Net::new(2);
        let ((_, own), (told, hear)) = (log(), log());
        net.all[0].publish(net.now, printer(), own);
        net.go(2.0);
        net.all[1].browse(net.now, "_ipp._tcp", hear);
        net.go(3.0);
        net.all.remove(0);
        net.now += Duration::from_secs(LONG as u64 + 5);
        net.go(1.0);
        assert!(matches!(told.lock().unwrap().last(), Some(News::Lost(_))));
        assert_eq!(text_pairs(b"\x03a=1\x01b\x03A=2\x00\x09c="), [("a".into(), Some(b"1".to_vec())), ("b".into(), None), ("c".into(), Some(Vec::new()))]);
    }
}
