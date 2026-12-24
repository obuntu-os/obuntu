//! Asks the desktop for a screen or window to see: `org.freedesktop.portal.ScreenCast`, whose
//! dialog lets the person choose.

use obuntu_bridge_desktop::bus::{Bus, Value};
use obuntu_bridge_desktop::portal::{ask, property, Session, SOON};
pub use obuntu_bridge_desktop::portal::Refused;
use std::sync::Arc;

const CAST: &str = "org.freedesktop.portal.ScreenCast";
pub const SCREENS: u32 = 1;
pub const WINDOWS: u32 = 2;

/// What the person let the app see. It ends when this goes.
pub struct Chosen {
    session: Session,
    pub node: u32,
    /// In points, where the desktop tells.
    pub size: Option<(u32, u32)>,
    pub is_window: bool,
    /// Shows the same again without asking, for as long as the app runs.
    pub token: Option<String>,
}
impl Chosen {
    /// Whether the desktop or the person ended it.
    pub fn is_over(&self) -> bool {
        self.session.is_over()
    }
}

/// Has the person choose one of `kinds`. Waits for them, so not for a thread that must go on.
pub fn choose(bus: Arc<Bus>, kinds: u32, cursor: bool, token: Option<&str>) -> Result<Chosen, Refused> {
    let kinds = match property(&bus, CAST, "AvailableSourceTypes") & kinds {
        0 => return Err(Refused::Failed("this desktop cannot share that".into())),
        k => k,
    };
    let session = Session::new(&bus, CAST)?;
    const HIDDEN: u32 = 1;
    const DRAWN: u32 = 2;
    const WHILE_THE_APP_RUNS: u32 = 1;
    let mut options = vec![("types", Value::U32(kinds)), ("multiple", Value::Bool(false))];
    let mode = if cursor { DRAWN } else { HIDDEN };
    if property(&bus, CAST, "AvailableCursorModes") & mode != 0 {
        options.push(("cursor_mode", Value::U32(mode)));
    }
    if property(&bus, CAST, "version") >= 4 {
        options.push(("persist_mode", Value::U32(WHILE_THE_APP_RUNS)));
        options.extend(token.map(|t| ("restore_token", t.into())));
    }
    let path = || Value::Path(session.path.clone());
    ask(&bus, CAST, "SelectSources", vec![path()], options, SOON)?;
    let shown = ask(&bus, CAST, "Start", vec![path(), "".into()], vec![], None)?;
    let stream = shown.get("streams").and_then(|s| s.items().first()).ok_or(Refused::ByPerson)?;
    let node = stream.items().first().and_then(Value::number).ok_or_else(|| Refused::Failed("the desktop gave no stream".into()))? as u32;
    let about = stream.items().get(1);
    let size = about.and_then(|a| a.get("size")).and_then(|s| Some((s.items().first()?.number()? as u32, s.items().get(1)?.number()? as u32))).filter(|s| s.0 > 0 && s.1 > 0);
    let is_window = about.and_then(|a| a.get("source_type")).and_then(Value::number) == Some(WINDOWS as i64);
    let token = shown.get("restore_token").and_then(Value::text).map(str::to_owned);
    Ok(Chosen { node, size, is_window, token, session })
}
