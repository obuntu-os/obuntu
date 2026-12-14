use crate::runtime::{is_quickshell_pid, quickshell_pids};
use futures_util::stream::{self, StreamExt};
use serde::Serialize;
use std::collections::HashSet;
use std::env;
use std::time::{Duration, Instant};
use zbus::proxy::{Builder as ProxyBuilder, CacheProperties};
use zbus::zvariant::OwnedObjectPath;
use zbus::{Connection, Proxy};

async fn proxy_nocache<'a>(
    conn: &'a Connection,
    bus: &'a str,
    path: &'a str,
    iface: &'a str,
) -> Result<Proxy<'a>, zbus::Error> {
    ProxyBuilder::<Proxy<'a>>::new(conn)
        .destination(bus)?
        .path(path)?
        .interface(iface)?
        .cache_properties(CacheProperties::No)
        .build()
        .await
}

// Verified Ubuntu 26.04 LTS (`gir1.2-atspi-2.0`) Atspi.StateType bit positions:
pub const STATE_CHECKED: u32 = 4;
pub const STATE_DEFUNCT: u32 = 6;
pub const STATE_EDITABLE: u32 = 7;
pub const STATE_FOCUSED: u32 = 12;
pub const STATE_SENSITIVE: u32 = 24;
pub const STATE_SHOWING: u32 = 25;
pub const STATE_VISIBLE: u32 = 30;
pub const STATE_MANAGES_DESCENDANTS: u32 = 31;
pub const STATE_CHECKABLE: u32 = 41; // word 1, bit 9

const COORD_SCREEN: u32 = 0;
const COORD_WINDOW: u32 = 1;

const PREFERRED_ACTIONS: [&str; 6] = ["click", "press", "activate", "jump", "toggle", "open"];

pub fn has_state(words: &[u32], bit: u32) -> bool {
    let idx = (bit / 32) as usize;
    let shift = bit % 32;
    words.get(idx).map(|w| (w & (1u32 << shift)) != 0).unwrap_or(false)
}

#[derive(Debug, Clone, Serialize)]
pub struct AtspiRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct AtspiElement {
    pub id: String,
    pub role: String,
    pub name: String,
    pub rect: AtspiRect,
    pub value: String,
    pub focused: bool,
    pub checked: Option<bool>,
    pub sensitive: bool,
    pub editable: bool,
    pub clickable: bool,
    pub score: f64,
    pub bus_name: String,
    pub object_path: String,
}

#[derive(Debug, Clone)]
pub struct WalkConfig {
    pub target_pid: u32,
    pub target_class: String,
    pub target_title: String,
    pub win_rect: Option<(i32, i32, i32, i32)>,
    pub max_elements: usize,
    pub budget_ms: u64,
}

fn is_interactive_role(r: &str) -> bool {
    matches!(
        r,
        "push button"
            | "toggle button"
            | "radio button"
            | "check box"
            | "menu item"
            | "check menu item"
            | "radio menu item"
            | "menu"
            | "menu bar"
            | "link"
            | "text"
            | "entry"
            | "password text"
            | "spin button"
            | "combo box"
            | "page tab"
            | "list item"
            | "table cell"
            | "tree item"
            | "slider"
            | "icon"
            | "document web"
            | "terminal"
            | "switch"
            | "tab"
            | "button"
    )
}

fn is_editable_role(r: &str) -> bool {
    matches!(
        r,
        "text" | "entry" | "password text" | "spin button" | "combo box" | "textbox" | "password"
    )
}

fn short_role(r: &str) -> &str {
    match r {
        "push button" => "button",
        "toggle button" => "toggle",
        "radio button" => "radio",
        "check box" => "checkbox",
        "menu item" | "check menu item" | "radio menu item" => "menuitem",
        "password text" => "password",
        "entry" | "text" => "textbox",
        "spin button" => "number",
        "combo box" => "dropdown",
        "page tab" => "tab",
        "list item" => "listitem",
        "tree item" => "treeitem",
        "table cell" => "cell",
        "heading" => "heading",
        "label" => "label",
        "link" => "link",
        "static" | "paragraph" => "text",
        "" => "widget",
        other => other,
    }
}

fn rect_iou(a: &AtspiRect, b: &AtspiRect) -> f64 {
    let x1 = (a.x as i64).max(b.x as i64);
    let y1 = (a.y as i64).max(b.y as i64);
    let x2 = (a.x as i64 + a.w as i64).min(b.x as i64 + b.w as i64);
    let y2 = (a.y as i64 + a.h as i64).min(b.y as i64 + b.h as i64);
    let inter = (x2 - x1).max(0) * (y2 - y1).max(0);
    if inter <= 0 {
        return 0.0;
    }
    let area_a = (a.w as i64).max(0) * (a.h as i64).max(0);
    let area_b = (b.w as i64).max(0) * (b.h as i64).max(0);
    let union = (area_a + area_b - inter).max(1);
    (inter as f64) / (union as f64)
}

fn truncate_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

async fn connect_a11y_bus() -> Result<Connection, String> {
    if let Ok(addr) = env::var("AT_SPI_BUS_ADDRESS") {
        let trimmed = addr.trim();
        if !trimmed.is_empty() {
            if let Ok(builder) = zbus::connection::Builder::address(trimmed) {
                if let Ok(conn) = builder.build().await {
                    return Ok(conn);
                }
            }
        }
    }
    let session = Connection::session()
        .await
        .map_err(|e| format!("session dbus connect failed: {e}"))?;
    let proxy = proxy_nocache(&session, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus")
        .await
        .map_err(|e| format!("a11y bus proxy failed: {e}"))?;
    let addr: String = proxy
        .call("GetAddress", &())
        .await
        .map_err(|e| format!("org.a11y.Bus.GetAddress failed: {e}"))?;
    if addr.trim().is_empty() {
        return Err("empty AT-SPI2 bus address".into());
    }
    zbus::connection::Builder::address(addr.trim())
        .map_err(|e| format!("invalid AT-SPI2 bus address: {e}"))?
        .build()
        .await
        .map_err(|e| format!("AT-SPI2 bus connect failed: {e}"))
}

async fn bus_peer_pid(conn: &Connection, bus_name: &str) -> u32 {
    let Ok(dbus) = proxy_nocache(conn, "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus").await else {
        return 0;
    };
    dbus.call::<_, _, u32>("GetConnectionUnixProcessID", &(bus_name,))
        .await
        .unwrap_or(0)
}

async fn get_children_result(conn: &Connection, bus: &str, path: &str) -> Result<Vec<(String, String)>, String> {
    let acc = proxy_nocache(conn, bus, path, "org.a11y.atspi.Accessible")
        .await
        .map_err(|e| format!("accessible proxy failed: {e}"))?;
    let list = acc
        .call::<_, _, Vec<(String, OwnedObjectPath)>>("GetChildren", &())
        .await
        .map_err(|e| format!("GetChildren failed: {e}"))?;
    Ok(list
        .into_iter()
        .take(80)
        .filter(|(b, p)| !b.is_empty() && p.as_str() != "/org/a11y/atspi/null")
        .map(|(b, p)| (b, p.to_string()))
        .collect())
}

async fn get_children(conn: &Connection, bus: &str, path: &str) -> Vec<(String, String)> {
    get_children_result(conn, bus, path).await.unwrap_or_default()
}

struct NodeInspect {
    element: Option<AtspiElement>,
    children: Vec<(String, String)>,
}

async fn inspect_node(
    conn: Connection,
    bus: String,
    path: String,
    depth: usize,
    win_rect: Option<(i32, i32, i32, i32)>,
) -> NodeInspect {
    let empty = NodeInspect {
        element: None,
        children: Vec::new(),
    };
    let Ok(acc) = proxy_nocache(&conn, bus.as_str(), path.as_str(), "org.a11y.atspi.Accessible").await else {
        return empty;
    };

    // Pipeline State, RoleName, Name, Description concurrently in one roundtrip wave!
    let (states_res, role_res, name_res, desc_res) = tokio::join!(
        acc.call::<_, _, Vec<u32>>("GetState", &()),
        acc.call::<_, _, String>("GetRoleName", &()),
        acc.get_property::<String>("Name"),
        acc.get_property::<String>("Description"),
    );

    let states = states_res.unwrap_or_default();
    if has_state(&states, STATE_DEFUNCT) || has_state(&states, STATE_MANAGES_DESCENDANTS) {
        return empty;
    }
    if depth > 1 && !(has_state(&states, STATE_SHOWING) && has_state(&states, STATE_VISIBLE)) {
        return empty;
    }

    let role_raw = role_res.unwrap_or_default().to_lowercase();
    let name = name_res.unwrap_or_default().trim().to_string();
    let desc = desc_res.unwrap_or_default().trim().to_string();
    let label = if !name.is_empty() { name } else { desc };

    let focused = has_state(&states, STATE_FOCUSED);
    let checked = if has_state(&states, STATE_CHECKABLE) {
        Some(has_state(&states, STATE_CHECKED))
    } else {
        None
    };
    let editable = is_editable_role(&role_raw) || has_state(&states, STATE_EDITABLE);
    let sensitive = role_raw == "password text";
    let is_interactive = is_interactive_role(&role_raw) || editable || focused;
    let is_useful_text = matches!(role_raw.as_str(), "heading" | "label" | "static" | "paragraph")
        && !label.is_empty()
        && label.chars().count() <= 90;

    // Fetch children concurrently alongside extents/text if we need element details
    let children_fut = async {
        if depth < 18 {
            get_children(&conn, &bus, &path).await
        } else {
            Vec::new()
        }
    };

    let element_fut = async {
        if !(is_interactive || is_useful_text) || (label.is_empty() && !editable) {
            return None;
        }
        let comp = proxy_nocache(&conn, bus.as_str(), path.as_str(), "org.a11y.atspi.Component")
            .await
            .ok()?;
        let mut rect: Option<AtspiRect> = None;
        if let Ok((x, y, w, h)) = comp.call::<_, _, (i32, i32, i32, i32)>("GetExtents", &(COORD_WINDOW,)).await {
            if w > 3 && h > 3 {
                let (rx, ry) = if let Some((wx, wy, _, _)) = win_rect {
                    (x.saturating_add(wx), y.saturating_add(wy))
                } else {
                    (x, y)
                };
                rect = Some(AtspiRect { x: rx, y: ry, w, h });
            }
        }
        if rect.is_none() {
            if let Ok((x, y, w, h)) = comp.call::<_, _, (i32, i32, i32, i32)>("GetExtents", &(COORD_SCREEN,)).await {
                if w > 3 && h > 3 && x > -5000 && y > -5000 {
                    rect = Some(AtspiRect { x, y, w, h });
                }
            }
        }
        let rect = rect?;

        let val = if sensitive {
            "<HIDDEN_PASSWORD>".to_string()
        } else if editable {
            if let Ok(ti) = proxy_nocache(&conn, bus.as_str(), path.as_str(), "org.a11y.atspi.Text").await {
                let n = ti.get_property::<i32>("CharacterCount").await.unwrap_or(0).clamp(0, 120);
                if n > 0 {
                    ti.call::<_, _, String>("GetText", &(0i32, n))
                        .await
                        .unwrap_or_default()
                } else {
                    String::new()
                }
            } else {
                String::new()
            }
        } else {
            String::new()
        };

        let srole = short_role(&role_raw).to_string();
        let mut score = if is_interactive { 2.0 } else { 0.7 };
        if focused {
            score += 1.5;
        }
        if editable {
            score += 1.0;
        }
        let clean_name = if label.is_empty() {
            srole.clone()
        } else {
            truncate_chars(&label, 90)
        };
        Some(AtspiElement {
            id: String::new(),
            role: srole,
            name: clean_name,
            rect,
            value: truncate_chars(&val, 90),
            focused,
            checked,
            sensitive,
            editable,
            clickable: is_interactive,
            score,
            bus_name: bus.clone(),
            object_path: path.clone(),
        })
    };

    let (children, element) = tokio::join!(children_fut, element_fut);
    NodeInspect { element, children }
}

pub async fn walk_active_window(cfg: WalkConfig) -> Result<Vec<AtspiElement>, String> {
    let deadline = Instant::now() + Duration::from_millis(cfg.budget_ms.clamp(150, 3000));
    let conn = tokio::time::timeout(Duration::from_millis(350), connect_a11y_bus())
        .await
        .map_err(|_| "AT-SPI2 bus connect timed out".to_string())??;

    let qs_pids = quickshell_pids();
    let root_apps = tokio::time::timeout(
        Duration::from_millis(300),
        get_children_result(&conn, "org.a11y.atspi.Registry", "/org/a11y/atspi/accessible/root"),
    )
    .await
    .map_err(|_| "AT-SPI2 registry root timed out".to_string())??;
    if root_apps.is_empty() {
        return Ok(Vec::new());
    }

    let t_cls = cfg.target_class.to_lowercase();
    let t_title = cfg.target_title.to_lowercase();
    let t_pid = cfg.target_pid;

    // Inspect all desktop apps concurrently to pick the active window's app(s)
    let app_meta: Vec<(u8, String, String)> = stream::iter(root_apps)
        .map(|(bus, path)| {
            let conn = conn.clone();
            let qs_pids = &qs_pids;
            let t_cls = &t_cls;
            let t_title = &t_title;
            async move {
                let pid = bus_peer_pid(&conn, &bus).await;
                if pid != 0 && qs_pids.contains(&pid) {
                    return None;
                }
                let acc = proxy_nocache(&conn, bus.as_str(), path.as_str(), "org.a11y.atspi.Accessible")
                    .await
                    .ok()?;
                let name = acc.get_property::<String>("Name").await.unwrap_or_default().to_lowercase();
                if name.contains("quickshell") {
                    return None;
                }
                let prio = if t_pid != 0 && pid == t_pid {
                    3
                } else if !t_cls.is_empty() && !name.is_empty() && (t_cls.contains(&name) || name.contains(t_cls)) {
                    2
                } else if !t_title.is_empty() && !name.is_empty() && t_title.contains(&name) {
                    1
                } else {
                    0
                };
                (prio > 0).then_some((prio, bus, path))
            }
        })
        .buffer_unordered(16)
        .filter_map(|x| async move { x })
        .collect()
        .await;

    if app_meta.is_empty() {
        // Security & accuracy invariant: never fall back to unrelated background apps!
        return Ok(Vec::new());
    }

    let mut ranked = app_meta;
    ranked.sort_by(|a, b| b.0.cmp(&a.0));

    let mut frontier: Vec<(String, String, usize)> = ranked
        .into_iter()
        .take(2)
        .map(|(_, b, p)| (b, p, 0usize))
        .collect();
    let mut visited_set: HashSet<(String, String)> = HashSet::with_capacity(512);
    let mut found: Vec<AtspiElement> = Vec::with_capacity(cfg.max_elements * 2);
    let max_nodes: usize = 1200;

    while !frontier.is_empty()
        && visited_set.len() < max_nodes
        && found.len() < cfg.max_elements * 2
        && Instant::now() < deadline
    {
        let mut batch = Vec::new();
        for (b, p, d) in frontier.drain(..) {
            if visited_set.len() >= max_nodes {
                break;
            }
            if visited_set.insert((b.clone(), p.clone())) {
                batch.push((b, p, d));
            }
        }
        if batch.is_empty() {
            break;
        }
        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        let win_rect = cfg.win_rect;
        let results = match tokio::time::timeout(
            rem,
            stream::iter(batch)
                .map(|(b, p, d)| {
                    let conn = conn.clone();
                    async move { (d, inspect_node(conn, b, p, d, win_rect).await) }
                })
                .buffer_unordered(16)
                .collect::<Vec<_>>(),
        )
        .await
        {
            Ok(v) => v,
            Err(_) => break,
        };

        for (d, res) in results {
            if let Some(el) = res.element {
                found.push(el);
            }
            if d < 18 {
                for (cb, cp) in res.children {
                    frontier.push((cb, cp, d + 1));
                }
            }
        }
    }

    found.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.rect.y.cmp(&b.rect.y))
            .then_with(|| a.rect.x.cmp(&b.rect.x))
    });

    let mut dedup: Vec<AtspiElement> = Vec::with_capacity(cfg.max_elements);
    for el in found {
        if dedup
            .iter()
            .any(|prev| prev.name == el.name && rect_iou(&el.rect, &prev.rect) > 0.8)
        {
            continue;
        }
        dedup.push(el);
        if dedup.len() >= cfg.max_elements {
            break;
        }
    }

    dedup.sort_by(|a, b| a.rect.y.div_euclid(24).cmp(&b.rect.y.div_euclid(24)).then_with(|| a.rect.x.cmp(&b.rect.x)));
    for (idx, el) in dedup.iter_mut().enumerate() {
        el.id = format!("e{}", idx + 1);
    }
    Ok(dedup)
}

async fn verify_node_safe(conn: &Connection, bus: &str, path: &str) -> Result<(), String> {
    let pid = bus_peer_pid(conn, bus).await;
    if pid == 0 || is_quickshell_pid(pid) {
        return Err("refused: unknown or Quickshell PID".into());
    }
    let acc = proxy_nocache(conn, bus, path, "org.a11y.atspi.Accessible")
        .await
        .map_err(|e| format!("accessible proxy failed: {e}"))?;
    let (states_res, role_res, app_res) = tokio::join!(
        acc.call::<_, _, Vec<u32>>("GetState", &()),
        acc.call::<_, _, String>("GetRoleName", &()),
        acc.call::<_, _, (String, OwnedObjectPath)>("GetApplication", &()),
    );
    let states = states_res.map_err(|e| format!("GetState failed: {e}"))?;
    if has_state(&states, STATE_DEFUNCT)
        || !has_state(&states, STATE_SHOWING)
        || !has_state(&states, STATE_VISIBLE)
        || !has_state(&states, STATE_SENSITIVE)
    {
        return Err("AT-SPI node stale, hidden, or disabled".into());
    }
    let role = role_res
        .map_err(|e| format!("GetRoleName failed: {e}"))?
        .to_lowercase();
    if role.contains("password") {
        return Err("refused: sensitive password node".into());
    }
    let (app_bus, app_path) = app_res.map_err(|e| format!("GetApplication failed: {e}"))?;
    if app_bus.is_empty() || app_path.as_str() == "/org/a11y/atspi/null" {
        return Err("refused: missing AT-SPI application".into());
    }
    if app_bus != bus {
        let app_pid = bus_peer_pid(conn, &app_bus).await;
        if app_pid == 0 || is_quickshell_pid(app_pid) {
            return Err("refused: unknown or Quickshell application PID".into());
        }
    }
    let app_acc = proxy_nocache(conn, app_bus.as_str(), app_path.as_str(), "org.a11y.atspi.Accessible")
        .await
        .map_err(|e| format!("application proxy failed: {e}"))?;
    let app_name = app_acc
        .get_property::<String>("Name")
        .await
        .map_err(|e| format!("application Name failed: {e}"))?
        .to_lowercase();
    if app_name.contains("quickshell") {
        return Err("refused: Quickshell application".into());
    }
    Ok(())
}

pub async fn atspi_click(bus: &str, path: &str) -> Result<String, String> {
    let conn = connect_a11y_bus().await?;
    verify_node_safe(&conn, bus, path).await?;

    let act = proxy_nocache(&conn, bus, path, "org.a11y.atspi.Action")
        .await
        .map_err(|e| format!("Action proxy failed: {e}"))?;
    let n: i32 = act.get_property("NActions").await.unwrap_or(0);
    if n <= 0 {
        return Err("zero AT-SPI actions".into());
    }
    let mut best: Option<(usize, i32, String)> = None;
    for idx in 0..n.min(12) {
        if let Ok(aname) = act.call::<_, _, String>("GetName", &(idx,)).await {
            let low = aname.trim().to_lowercase();
            if let Some(rank) = PREFERRED_ACTIONS.iter().position(|&p| p == low) {
                if best.as_ref().map(|b| rank < b.0).unwrap_or(true) {
                    best = Some((rank, idx, low));
                }
            }
        }
    }
    let (_, idx, aname) = best.ok_or_else(|| "no standard click/activate action".to_string())?;
    let ok: bool = act
        .call("DoAction", &(idx,))
        .await
        .map_err(|e| format!("DoAction failed: {e}"))?;
    if ok {
        Ok(format!("AT-SPI(rust) {aname}"))
    } else {
        Err(format!("AT-SPI {aname} returned false"))
    }
}

#[derive(Serialize)]
pub struct SetTextResult {
    pub status: String, // "ok" | "mutated" | "noop"
    pub msg: String,
    pub focused: bool,
}

pub async fn atspi_set_text(bus: &str, path: &str, text: &str, focus: bool) -> SetTextResult {
    let noop = |msg: String| SetTextResult {
        status: "noop".into(),
        msg,
        focused: false,
    };
    if text.contains('\n') || text.contains('\r') {
        return noop("multiline text uses focus-checked wtype".into());
    }
    let clean: String = text
        .chars()
        .filter(|&c| c == '\t' || !((c as u32) < 0x20 || (c as u32) == 0x7f))
        .collect();
    let Ok(conn) = connect_a11y_bus().await else {
        return noop("AT-SPI bus connect failed".into());
    };
    if let Err(e) = verify_node_safe(&conn, bus, path).await {
        return noop(e);
    }
    let Ok(et) = proxy_nocache(&conn, bus, path, "org.a11y.atspi.EditableText").await else {
        return noop("no EditableText interface".into());
    };
    let Ok(ti) = proxy_nocache(&conn, bus, path, "org.a11y.atspi.Text").await else {
        return noop("no Text interface".into());
    };

    let before_n = ti.get_property::<i32>("CharacterCount").await.unwrap_or(0).max(0);
    let before_val = if before_n > 0 {
        ti.call::<_, _, String>("GetText", &(0i32, before_n)).await.unwrap_or_default()
    } else {
        String::new()
    };

    let set_ok: bool = et.call("SetTextContents", &(clean.as_str(),)).await.unwrap_or(false);
    if !set_ok {
        return noop("SetTextContents returned false".into());
    }
    let after_n = ti.get_property::<i32>("CharacterCount").await.unwrap_or(0).max(0);
    let actual = if after_n > 0 {
        ti.call::<_, _, String>("GetText", &(0i32, after_n)).await.unwrap_or_default()
    } else {
        String::new()
    };

    if actual != clean {
        return SetTextResult {
            status: if actual != before_val { "mutated" } else { "noop" }.into(),
            msg: "AT-SPI read-back mismatch".into(),
            focused: false,
        };
    }

    let mut focused = false;
    if focus {
        if let Ok(comp) = proxy_nocache(&conn, bus, path, "org.a11y.atspi.Component").await {
            let _ = comp.call::<_, _, bool>("GrabFocus", &()).await;
        }
        if let Ok(acc) = proxy_nocache(&conn, bus, path, "org.a11y.atspi.Accessible").await {
            let st = acc.call::<_, _, Vec<u32>>("GetState", &()).await.unwrap_or_default();
            focused = has_state(&st, STATE_FOCUSED);
        }
    }

    SetTextResult {
        status: "ok".into(),
        msg: format!("AT-SPI(rust) set_text ({} chars)", clean.chars().count()),
        focused,
    }
}
