//! How something is to be printed, and the desktop's dialog and printers for it, through
//! `org.freedesktop.portal.Print`.

use obuntu_bridge_desktop::bus::{Bus, Value};
use obuntu_bridge_desktop::portal::{self, Refused};
use std::collections::BTreeMap;
use std::os::fd::AsRawFd;
use std::sync::Arc;

const PORTAL: &str = "org.freedesktop.portal.Print";
const POINTS_IN_A_MILLIMETRE: f64 = 72.0 / 25.4;
/// `kPMPrintAllPages`.
pub const TO_THE_LAST: u32 = i32::MAX as u32;

/// Its sizes are in points, as it stands upright.
#[derive(Clone, Debug, PartialEq)]
pub struct Paper {
    /// As PPD files call it.
    pub name: String,
    pub title: String,
    pub size: (f64, f64),
    /// Top, left, bottom and right.
    pub margins: [f64; 4],
}
const EDGE: f64 = 18.0;
const PAPERS: [(&str, &str, f64, f64); 9] = [
    ("A4", "A4", 595.0, 842.0),
    ("Letter", "US Letter", 612.0, 792.0),
    ("Legal", "US Legal", 612.0, 1008.0),
    ("Tabloid", "Tabloid", 792.0, 1224.0),
    ("A3", "A3", 842.0, 1191.0),
    ("A5", "A5", 420.0, 595.0),
    ("A6", "A6", 297.0, 420.0),
    ("ISOB5", "B5", 499.0, 709.0),
    ("Env10", "Envelope #10", 297.0, 684.0),
];
pub fn papers() -> Vec<Paper> {
    PAPERS.iter().map(|&(name, title, w, h)| Paper { name: name.into(), title: title.into(), size: (w, h), margins: [EDGE; 4] }).collect()
}
impl Default for Paper {
    /// What people have in their printers where they are.
    fn default() -> Paper {
        let place = ["LC_ALL", "LC_PAPER", "LANG"].iter().find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty())).unwrap_or_default();
        let country = place.split('.').next().unwrap_or_default().rsplit('_').next().unwrap_or_default().to_owned();
        let letter = ["US", "CA", "MX", "PH", "CL", "CO", "VE", "PR"].contains(&country.as_str());
        papers().swap_remove(letter as usize)
    }
}

pub const UPRIGHT: u16 = 1;
pub const ON_ITS_SIDE: u16 = 2;
#[derive(Clone, Debug, PartialEq)]
pub struct Format {
    pub paper: Paper,
    /// `PMOrientation`: 1 upright, 2 on its side, and 3 and 4 the same the other way.
    pub orientation: u16,
    /// In hundredths.
    pub scale: f64,
}
impl Default for Format {
    fn default() -> Format {
        Format { paper: Paper::default(), orientation: UPRIGHT, scale: 100.0 }
    }
}
const TURNS: [&str; 4] = ["portrait", "landscape", "reverse_portrait", "reverse_landscape"];
impl Format {
    pub fn is_sideways(&self) -> bool {
        self.orientation % 2 == 0
    }
    /// Width and height as it is held.
    pub fn size(&self) -> (f64, f64) {
        let (w, h) = self.paper.size;
        if self.is_sideways() { (h, w) } else { (w, h) }
    }
    /// Top, left, bottom and right, as it is held.
    pub fn margins(&self) -> [f64; 4] {
        let [t, l, b, r] = self.paper.margins;
        match self.orientation {
            2 => [l, b, r, t],
            3 => [b, r, t, l],
            4 => [r, t, l, b],
            _ => [t, l, b, r],
        }
    }
    fn told(&self) -> Value {
        let mm = |n: f64| Value::F64(n / POINTS_IN_A_MILLIMETRE);
        let p = &self.paper;
        Value::table(vec![
            ("PPDName", p.name.as_str().into()),
            ("Name", p.name.to_lowercase().as_str().into()),
            ("DisplayName", p.title.as_str().into()),
            ("Width", mm(p.size.0)),
            ("Height", mm(p.size.1)),
            ("MarginTop", mm(p.margins[0])),
            ("MarginLeft", mm(p.margins[1])),
            ("MarginBottom", mm(p.margins[2])),
            ("MarginRight", mm(p.margins[3])),
            ("Orientation", TURNS[(self.orientation as usize - 1) % 4].into()),
        ])
    }
    fn hear(&mut self, v: &Value) {
        let real = |k: &str| match v.get(k) {
            Some(Value::F64(n)) => Some(n * POINTS_IN_A_MILLIMETRE),
            Some(v) => v.number().map(|n| n as f64 * POINTS_IN_A_MILLIMETRE),
            None => None,
        };
        let word = |k: &str| v.get(k).and_then(Value::text).map(str::to_owned);
        if let (Some(w), Some(h)) = (real("Width").filter(|n| *n > 0.0), real("Height").filter(|n| *n > 0.0)) {
            // To the point, as the sizes of paper are.
            self.paper.size = (w.round(), h.round());
            let name = word("PPDName").filter(|n| !n.is_empty()).or_else(|| word("Name")).unwrap_or_default();
            self.paper.title = word("DisplayName").filter(|n| !n.is_empty()).unwrap_or_else(|| name.clone());
            self.paper.name = name;
        }
        for (i, k) in ["MarginTop", "MarginLeft", "MarginBottom", "MarginRight"].into_iter().enumerate() {
            self.paper.margins[i] = real(k).unwrap_or(self.paper.margins[i]);
        }
        if let Some(i) = word("Orientation").and_then(|o| TURNS.iter().position(|t| *t == o)) {
            self.orientation = i as u16 + 1;
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub copies: u32,
    pub collate: bool,
    /// `PMDuplexMode`: 1 for one side, 2 turned over its long edge, 3 over its short one.
    pub duplex: u32,
    pub first: u32,
    pub last: u32,
    pub title: String,
    /// What else the desktop was told or said, by its own names.
    pub more: BTreeMap<String, String>,
    /// The person's choice, which is good for one job.
    pub token: Option<u32>,
}
impl Default for Settings {
    fn default() -> Settings {
        Settings { copies: 1, collate: true, duplex: 1, first: 1, last: TO_THE_LAST, title: String::new(), more: BTreeMap::new(), token: None }
    }
}
const SIDES: [&str; 3] = ["simplex", "horizontal", "vertical"];
impl Settings {
    fn told(&self) -> Value {
        let mut all = self.more.clone();
        let mut put = |k: &str, v: String| {
            all.insert(k.into(), v);
        };
        put("n-copies", self.copies.to_string());
        put("collate", self.collate.to_string());
        put("duplex", SIDES[(self.duplex.clamp(1, 3) - 1) as usize].into());
        if self.first > 1 || self.last != TO_THE_LAST {
            put("print-pages", "ranges".into());
            // They count from 0.
            put("page-ranges", format!("{}-{}", self.first - 1, self.last.max(self.first) - 1));
        }
        Value::table(all.iter().map(|(k, v)| (k.as_str(), v.as_str().into())).collect())
    }
    fn hear(&mut self, v: &Value) {
        for e in v.items() {
            if let Value::Entry(e) = e {
                if let (Some(k), Some(t)) = (e.0.text(), e.1.text()) {
                    self.more.insert(k.into(), t.into());
                }
            }
        }
        let get = |k: &str| self.more.get(k).cloned();
        self.copies = get("n-copies").and_then(|n| n.parse().ok()).unwrap_or(self.copies).max(1);
        self.collate = get("collate").map_or(self.collate, |c| c == "true");
        self.duplex = get("duplex").and_then(|d| SIDES.iter().position(|s| *s == d)).map_or(self.duplex, |i| i as u32 + 1);
        let ranges = get("page-ranges").filter(|_| get("print-pages").as_deref() == Some("ranges"));
        (self.first, self.last) = (1, TO_THE_LAST);
        // Apps know of one range: from the first page of all to the last.
        let ends: Vec<u32> = ranges.iter().flat_map(|r| r.split(',')).flat_map(|r| r.split('-').filter_map(|n| n.trim().parse().ok()).collect::<Vec<u32>>()).collect();
        if let (Some(a), Some(b)) = (ends.iter().min(), ends.iter().max()) {
            (self.first, self.last) = (a + 1, b + 1);
        }
    }
}

fn bus() -> Result<Arc<Bus>, Refused> {
    Bus::session().ok_or_else(|| Refused::Failed("there is no desktop bus".into()))
}
/// Shows the desktop's dialog and waits for the person, so not for a thread that must go on.
pub fn choose(title: &str, s: &Settings, f: &Format) -> Result<(Settings, Format), Refused> {
    let r = portal::ask(&bus()?, PORTAL, "PreparePrint", vec!["".into(), title.into(), s.told(), f.told()], vec![], None)?;
    let (mut s, mut f) = (s.clone(), f.clone());
    if let Some(v) = r.get("settings") {
        s.hear(v);
    }
    if let Some(v) = r.get("page-setup") {
        f.hear(v);
    }
    s.token = r.get("token").and_then(Value::number).map(|n| n as u32);
    Ok((s, f))
}
/// Prints a PDF, as was chosen; asks if nothing was.
pub fn print(title: &str, token: Option<u32>, pdf: &[u8]) -> Result<(), Refused> {
    let failed = |e: std::io::Error| Refused::Failed(e.to_string());
    let path = std::env::temp_dir().join(format!("print-{}-{:x}.pdf", std::process::id(), pdf.as_ptr() as usize));
    std::fs::write(&path, pdf).map_err(failed)?;
    let file = std::fs::File::open(&path).map_err(failed)?;
    // Whoever has it open keeps it.
    std::fs::remove_file(&path).map_err(failed)?;
    let options = token.map(|t| ("token", Value::U32(t))).into_iter().collect();
    portal::ask(&bus()?, PORTAL, "Print", vec!["".into(), title.into(), Value::File(file.as_raw_fd())], options, None).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_wanted_and_chosen_is_understood() {
        let mut s = Settings { first: 2, last: 3, ..Default::default() };
        let told = s.told();
        assert_eq!((told.get("page-ranges").and_then(Value::text), told.get("n-copies").and_then(Value::text)), (Some("1-2"), Some("1")));
        s.hear(&Value::table(vec![("n-copies", "3".into()), ("duplex", "vertical".into()), ("print-pages", "ranges".into()), ("page-ranges", "4-5,0".into())]));
        assert_eq!((s.copies, s.duplex, s.first, s.last), (3, 3, 1, 6));
        s.hear(&Value::table(vec![("print-pages", "all".into())]));
        assert_eq!((s.first, s.last), (1, TO_THE_LAST));

        let mut f = Format { paper: papers().swap_remove(1), ..Default::default() };
        let a4 = Format { paper: papers().swap_remove(0), orientation: ON_ITS_SIDE, scale: 100.0 };
        f.hear(&a4.told());
        assert_eq!((f.paper.name.as_str(), f.paper.size, f.size()), ("A4", (595.0, 842.0), (842.0, 595.0)));
        assert!((f.paper.margins[0] - EDGE).abs() < 1e-9);
    }
}
