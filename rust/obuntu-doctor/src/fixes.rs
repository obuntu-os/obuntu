//! Known fixes first. Rules look at the problem + its context and PROPOSE fixes; nothing runs until the owner
//! approves one (`apply(..., approved=true)`). Each fix says exactly what it will run, whether it can be undone,
//! and whether it needs the admin password (graphical prompt via pkexec). Nothing destructive: caches are moved
//! aside, not deleted; packages are reinstalled or downgraded one at a time; a whole-system rollback is only ever
//! offered, never run on its own.

use regex::Regex;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use crate::context::Context;
use crate::events::friendly;
use crate::util::{self, gf, gs, Runner};

fn rx(cell: &'static OnceLock<Regex>, p: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(p).unwrap())
}

fn full(p: &str) -> String {
    format!(r"\A(?:{p})\z")
}

fn unit_rx() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, &full(r"[A-Za-z0-9@_.:\\-]{1,120}"))
}
fn pkg_rx() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, &full(r"[a-z0-9][a-z0-9.+-]{0,80}"))
}
fn ver_rx() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, &full(r"[A-Za-z0-9.+:~-]{1,80}"))
}
fn corrupt_rx() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(
        &R,
        r"database disk image is malformed|(corrupt|damaged|invalid)[a-z ]{0,20}(cache|database|index|profile)|(cache|database|index)[a-z ]{0,30}(is |was |appears )?(corrupt|damaged|invalid|malformed)|shader cache.{0,30}(invalid|corrupt)|checksum mismatch.{0,20}cache",
    )
}
fn missing_rx() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(
        &R,
        r"cannot open shared object file|symbol lookup error|undefined symbol|error while loading shared libraries|version `[^']+' not found|no such file or directory: '/usr/",
    )
}
fn disk_rx() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"no space left on device|disk quota exceeded")
}
fn oom_rx() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"out of memory|oom-kill|cannot allocate memory|std::bad_alloc")
}
fn dracut_unpack_rx() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"unpacking of /boot/initrd\.img[^\s]* to /run/initramfs failed")
}
fn unsafe_root_transition_rx() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"detected unsafe path transition /(?:\s|\(|->|$)")
}
fn owner_rx() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, &full(r"\d{1,10}:\d{1,10}"))
}
fn mode_rx() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, &full(r"[0-7]{3,4}"))
}
fn parse_stat_owner_mode(text: &str) -> Option<(String, String)> {
    let mut parts = text.trim().split_whitespace();
    let owner = parts.next()?;
    let raw_mode = parts.next()?;
    if parts.next().is_some() || !owner_rx().is_match(owner) || !mode_rx().is_match(raw_mode) {
        return None;
    }
    let mode = if raw_mode.len() == 3 { format!("0{raw_mode}") } else { raw_mode.to_string() };
    Some((owner.to_string(), mode))
}
/// never offered as a one-click restart: restarting these can lock you out, cut the session or hurt the disk
fn never_restart() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(
        &R,
        r"^(systemd-(cryptsetup|fsck|remount-fs|logind|udevd|journald|userdbd|homed)|dbus|display-manager|gdm|sddm|lightdm|getty@|serial-getty@|user@|user-runtime-dir@|polkit|init|multipathd|lvm2|cryptdisks|local-fs|zfs)",
    )
}

/// crashed/failed component -> Obuntu's own restart action for it
fn restart_target(key: &str) -> Option<&'static str> {
    Some(match key {
        "quickshell" | "qs" => "bar",
        "pipewire" | "wireplumber" | "pipewire-pulse" => "audio",
        "networkmanager" => "wifi",
        "bluetoothd" | "bluetooth" => "bluetooth",
        _ => return None,
    })
}

#[allow(clippy::too_many_arguments)]
fn fix(rule: &str, title: &str, why: &str, steps: Vec<Vec<String>>, root: bool, undo: Option<Value>, risk: &str, fid: &str) -> Value {
    json!({"id": if fid.is_empty() { rule } else { fid }, "rule": rule, "title": title, "why": why, "steps": steps, "root": root,
           "reversible": undo.is_some(), "undo": undo, "risk": risk})
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

fn steps_of(fx: &Value) -> Vec<Vec<String>> {
    fx.get("steps")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().map(|st| st.as_array().map(|l| l.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect()).unwrap_or_default()).collect())
        .unwrap_or_default()
}

/// The exact commands, as the owner reads them before approving.
pub fn describe(fx: &Value) -> String {
    steps_of(fx).iter().map(|st| st.iter().map(|a| q(a)).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join("\n")
}

fn q(a: &str) -> String {
    static R: OnceLock<Regex> = OnceLock::new();
    if rx(&R, r"\A[A-Za-z0-9_@%+=:,./~-]+\z").is_match(a) {
        a.to_string()
    } else {
        format!("'{}'", a.replace('\'', "'\\''"))
    }
}

pub struct Env<'a> {
    pub run: Runner<'a>,
    pub home: PathBuf,
    pub now: f64,
}

// ---------------------------------------------------------------------------- rules

fn rule_restart_unit(p: &Value, ctx: &Context, _env: &Env) -> Vec<Value> {
    let f = &ctx.facts;
    let unit = f.unit.as_str();
    let kind = gs(p, "kind");
    if !(kind == "unit" || kind == "crash") || unit.is_empty() || !unit.ends_with(".service") || !unit_rx().is_match(unit) {
        return vec![];
    }
    let empty = serde_json::Map::new();
    let st = f.unit_state.as_ref().unwrap_or(&empty);
    let sget = |k: &str| st.get(k).and_then(|v| v.as_str()).unwrap_or("");
    if matches!(sget("LoadState"), "masked" | "not-found") || unit.starts_with("obuntu-doctor") || never_restart().is_match(unit) {
        return vec![];
    }
    let user = f.scope == "user";
    let limit = sget("Result") == "start-limit-hit" || f.log_text.contains("start-limit-hit");
    let name = friendly(unit);
    if user {
        let mut steps = vec![];
        if limit {
            steps.push(s(&["systemctl", "--user", "reset-failed", unit]));
        }
        steps.push(s(&["systemctl", "--user", "restart", unit]));
        return vec![fix("restart-unit", &format!("Restart {name}"), "The service stopped; starting it again often clears a one-off failure.", steps, false, None, "none", "restart-unit")];
    }
    let steps = if limit {
        vec![s(&["pkexec", "bash", "-c", "systemctl reset-failed \"$1\"; systemctl restart \"$1\"", "_", unit])]
    } else {
        vec![s(&["pkexec", "systemctl", "restart", unit])]
    };
    vec![fix(
        "restart-unit",
        &format!("Restart {name}"),
        "The service stopped; starting it again often clears a one-off failure. Asks for your password.",
        steps,
        true,
        None,
        "none",
        "restart-unit",
    )]
}

fn rule_restart_component(p: &Value, _ctx: &Context, _env: &Env) -> Vec<Value> {
    let subj = gs(p, "subject").to_lowercase();
    let key = subj.strip_suffix(".service").unwrap_or(&subj).to_lowercase();
    let Some(what) = restart_target(&key) else { return vec![] };
    let kind = gs(p, "kind");
    if kind != "crash" && kind != "unit" {
        return vec![];
    }
    vec![fix(
        "restart-component",
        &format!("Restart {what} (Obuntu's own restart)"),
        &format!("{} stopped; Obuntu can restart that part of the desktop.", gs(p, "subject")),
        vec![s(&["obuntu-restart", what])],
        what == "wifi" || what == "bluetooth",
        None,
        "none",
        "restart-component",
    )]
}

fn rule_clear_cache(p: &Value, ctx: &Context, env: &Env) -> Vec<Value> {
    if !corrupt_rx().is_match(&ctx.facts.log_text) {
        return vec![];
    }
    let cache = env.home.join(".cache");
    let mut names: Vec<String> = vec![];
    let comp = p.get("origin").map(|o| gs(o, "component")).unwrap_or("");
    for n in [gs(p, "subject"), comp, ctx.facts.package.as_str()] {
        let n = n.strip_suffix(".service").unwrap_or(n);
        static R: OnceLock<Regex> = OnceLock::new();
        if !n.is_empty() && rx(&R, &full(r"[A-Za-z0-9._+-]{2,60}")).is_match(n) && !names.iter().any(|x| x == n) {
            names.push(n.to_string());
        }
    }
    for n in names {
        let src = cache.join(&n);
        let md = std::fs::symlink_metadata(&src);
        if md.map(|m| m.is_dir()).unwrap_or(false) {
            let dst = cache.join(format!("{n}.obuntu-doctor-{}", env.now as i64));
            let (src_s, dst_s) = (src.to_string_lossy().into_owned(), dst.to_string_lossy().into_owned());
            return vec![fix(
                "clear-cache",
                &format!("Set aside the cache of {n}"),
                &format!("The log says its saved data is damaged. The folder ~/.cache/{n} is moved aside (not deleted), so {n} starts fresh and you can put it back."),
                vec![s(&["mv", "--", &src_s, &dst_s])],
                false,
                Some(json!({"type": "move", "from": dst_s, "to": src_s})),
                "none",
                "clear-cache",
            )];
        }
    }
    vec![]
}

fn rule_reinstall_package(p: &Value, ctx: &Context, env: &Env) -> Vec<Value> {
    let f = &ctx.facts;
    let pkg = f.package.as_str();
    if pkg.is_empty() || !pkg_rx().is_match(pkg) || !matches!(gs(p, "kind"), "crash" | "unit" | "error" | "task") {
        return vec![];
    }
    static CONF: OnceLock<Regex> = OnceLock::new();
    let conf = rx(&CONF, r"^\S*\s+c\s");
    let bad = (env.run)(&["dpkg", "--verify", pkg]).lines().any(|ln| !ln.trim().is_empty() && !conf.is_match(ln));
    let missing = missing_rx().is_match(&f.log_text);
    if !bad && !missing {
        return vec![];
    }
    let why = format!(
        "{}; reinstalling {pkg} puts back the packaged files. Asks for your password.",
        if bad { "Files of this package are missing or changed" } else { "The log says a file or library it needs is missing" }
    );
    vec![fix("reinstall-package", &format!("Reinstall {pkg}"), &why, vec![s(&["pkexec", "apt-get", "install", "--reinstall", "-y", "--", pkg])], true, None, "low", "reinstall-package")]
}

fn rule_rollback_update(p: &Value, ctx: &Context, env: &Env) -> Vec<Value> {
    let f = &ctx.facts;
    let first = gf(p, "first_seen");
    let origin_pkg = p.get("origin").map(|o| gs(o, "package")).unwrap_or("");
    let pkgs: Vec<&str> = [f.package.as_str(), origin_pkg].into_iter().filter(|x| !x.is_empty()).collect();
    let mut out = vec![];
    for ch in &f.recent_changes {
        let d = first - ch.ts;
        if !(0.0..=2.0 * 86400.0).contains(&d) {
            continue;
        }
        for u in &ch.upgraded {
            if pkgs.contains(&u.pkg.as_str()) && pkg_rx().is_match(&u.pkg) && ver_rx().is_match(&u.old) && ver_rx().is_match(&u.new) {
                let avail = (env.run)(&["apt-cache", "policy", &u.pkg]);
                if avail.contains(&u.old) {
                    out.push(fix(
                        "rollback-package",
                        &format!("Go back to {} {}", u.pkg, u.old),
                        &format!(
                            "It started after {} was updated on {} ({} → {}). Goes back to the previous version; undo installs {} again. Asks for your password.",
                            u.pkg,
                            util::head(&ch.date, 10),
                            u.old,
                            u.new,
                            u.new
                        ),
                        vec![s(&["pkexec", "apt-get", "install", "--allow-downgrades", "-y", "--", &format!("{}={}", u.pkg, u.old)])],
                        true,
                        Some(json!({"type": "apt", "pkg": u.pkg, "version": u.new})),
                        "low",
                        &format!("rollback-package-{}", u.pkg),
                    ));
                }
            }
        }
        let snaps = parse_snapshots(&(env.run)(&["obuntu-recovery", "os-list"]));
        let before: Vec<&Snapshot> = snaps.iter().filter(|s| s.ts != 0.0 && s.ts < ch.ts).collect();
        if !before.is_empty() && !ch.upgraded.is_empty() {
            let mut best = before[0];
            for s in &before {
                if s.ts > best.ts {
                    best = s;
                }
            }
            out.push(fix(
                "rollback-snapshot",
                &format!("Roll the whole system back to snapshot {}", best.id),
                &format!(
                    "System snapshot {} was taken before the update on {}. A fresh snapshot of now is kept and a restart is needed: use this only if the problem is serious.",
                    best.id,
                    util::head(&ch.date, 10)
                ),
                vec![s(&["pkexec", "/usr/local/bin/obuntu-recovery", "os-rollback", &best.id.to_string()])],
                true,
                None,
                "medium",
                "rollback-snapshot",
            ));
        }
        break;
    }
    out
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub id: i64,
    pub ts: f64,
}

pub fn parse_snapshots(text: &str) -> Vec<Snapshot> {
    static TZ: OnceLock<Regex> = OnceLock::new();
    let tz = rx(&TZ, r"\s+[A-Z]{2,5}$");
    let mut out = vec![];
    for ln in text.lines() {
        let cols: Vec<&str> = ln.split('|').map(|c| c.trim()).collect();
        if cols.len() < 4 || cols[0].is_empty() || !cols[0].chars().all(|c| c.is_ascii_digit()) || cols[0] == "0" {
            continue;
        }
        let d = tz.replace(cols[3], "").into_owned();
        let mut ts = 0.0;
        for fmt in ["%a %d %b %Y %I:%M:%S %p", "%a %d %b %Y %H:%M:%S", "%Y-%m-%d %H:%M:%S"] {
            if let Some(t) = util::strptime_local(&d, fmt) {
                ts = t;
                break;
            }
        }
        out.push(Snapshot { id: cols[0].parse().unwrap_or(0), ts });
    }
    out
}

fn rule_dracut_missing_cpio(p: &Value, ctx: &Context, env: &Env) -> Vec<Value> {
    let f = &ctx.facts;
    if f.unit != "dracut-shutdown.service" && gs(p, "subject") != "dracut-shutdown.service" {
        return vec![];
    }
    if !dracut_unpack_rx().is_match(&f.log_text) {
        return vec![];
    }
    if (env.run)(&["dpkg-query", "-W", "-f=${Status}", "cpio"]).contains("install ok installed") {
        return vec![];
    }
    vec![fix(
        "dracut-missing-cpio",
        "Install cpio for dracut-shutdown",
        "dracut-shutdown.service failed to unpack the initrd because /usr/bin/cpio is missing: on Ubuntu 26.04, 3cpio satisfies dracut-core's cpio dependency without providing /usr/bin/cpio. Installing the cpio package fixes shutdown initramfs unpacking; undo removes cpio. Asks for your password.",
        vec![s(&["pkexec", "apt-get", "install", "-y", "--", "cpio"])],
        true,
        Some(json!({"type": "apt-remove", "pkg": "cpio"})),
        "low",
        "dracut-missing-cpio",
    )]
}

fn rule_finalrd_root_perms(p: &Value, ctx: &Context, env: &Env) -> Vec<Value> {
    let f = &ctx.facts;
    if f.unit != "finalrd.service" && gs(p, "subject") != "finalrd.service" {
        return vec![];
    }
    if !unsafe_root_transition_rx().is_match(&f.log_text) {
        return vec![];
    }
    let stat_out = (env.run)(&["stat", "-c", "%u:%g %a", "/"]);
    let (why, undo) = match parse_stat_owner_mode(&stat_out) {
        Some((owner, mode)) if owner == "0:0" && mode == "0755" => return vec![],
        Some((owner, mode)) => (
            format!(
                "finalrd.service failed because the root directory / has drifted ownership or permissions ({owner}, mode {mode} instead of root:root 0755). Restores / to root:root and mode 0755; undo restores {owner} and {mode}. Asks for your password."
            ),
            Some(json!({"type": "path-perms", "path": "/", "owner": owner, "mode": mode})),
        ),
        None => (
            "finalrd.service failed because systemd detected unsafe ownership or permissions on the root directory /. Restores / to root:root and mode 0755. Asks for your password.".to_string(),
            None,
        ),
    };
    vec![fix(
        "finalrd-root-perms",
        "Restore root directory (/) ownership and mode",
        &why,
        vec![s(&["pkexec", "bash", "-c", "chown root:root / && chmod 0755 /"])],
        true,
        undo,
        "low",
        "finalrd-root-perms",
    )]
}

type Rule = fn(&Value, &Context, &Env) -> Vec<Value>;
const RULES: [Rule; 7] = [
    rule_restart_component,
    rule_dracut_missing_cpio,
    rule_finalrd_root_perms,
    rule_restart_unit,
    rule_clear_cache,
    rule_reinstall_package,
    rule_rollback_update,
];

pub fn advice(ctx: &Context) -> Vec<String> {
    let t = &ctx.facts.log_text;
    let mut out = vec![];
    if disk_rx().is_match(t) {
        out.push("The disk looks full. Free some space (Storage in the Obuntu menu), then try again.".to_string());
    }
    if oom_rx().is_match(t) {
        out.push("It ran out of memory. Close other apps, or check Performance in the top bar to see what is using it.".to_string());
    }
    out
}

pub fn propose(p: &Value, ctx: &Context, run: Runner, home: Option<&Path>, now: Option<f64>) -> Vec<Value> {
    let env = Env { run, home: home.map(|h| h.to_path_buf()).unwrap_or_else(util::home_dir), now: now.filter(|n| *n != 0.0).unwrap_or_else(util::now) };
    let mut all: Vec<Value> = vec![];
    for rule in RULES {
        all.extend(rule(p, ctx, &env));
    }
    let mut seen: Vec<String> = vec![];
    let mut uniq = vec![];
    for f in all {
        let id = gs(&f, "id").to_string();
        if !seen.contains(&id) {
            seen.push(id);
            uniq.push(f);
        }
    }
    uniq
}

// ---------------------------------------------------------------------------- apply / undo

pub struct Applied {
    pub ok: bool,
    #[allow(dead_code)]
    pub code: i32,
    pub output: String,
}

/// Run one fix. `approved` must be true: the CLI/UI sets it only after the owner has read describe(fix).
pub fn apply(fx: &Value, approved: bool, run: &dyn Fn(&[String]) -> (i32, String)) -> Result<Applied, &'static str> {
    if !approved {
        return Err("a fix runs only after the owner approves it");
    }
    let (mut out, mut code) = (vec![], 0);
    for step in steps_of(fx) {
        let (c, text) = run(&step);
        code = c;
        out.push(text);
        if code != 0 {
            break;
        }
    }
    Ok(Applied { ok: code == 0, code, output: util::tail(&out.join("\n"), 1500) })
}

/// Run an argv for real (stdout + stderr, 10 minute limit).
pub fn exec(argv: &[String]) -> (i32, String) {
    let refs: Vec<&str> = argv.iter().map(|a| a.as_str()).collect();
    match util::run_full(&refs, Duration::from_secs(600), None, None, &[]) {
        Ok(r) => (r.code, format!("{}{}", r.stdout, r.stderr)),
        Err(util::RunErr::NotFound) => (127, format!("{}: not found", argv.first().map(|s| s.as_str()).unwrap_or(""))),
        Err(util::RunErr::Timeout) => (124, "timed out".to_string()),
        Err(util::RunErr::Other(e)) => (126, e),
    }
}

/// The commands that put a fix back, rebuilt from its few typed fields (never a stored command line).
pub fn undo_steps(undo: Option<&Value>) -> Option<Vec<Vec<String>>> {
    let u = undo?;
    if !u.is_object() {
        return None;
    }
    match gs(u, "type") {
        "move" if u.get("from").map(|v| v.is_string()).unwrap_or(false) && u.get("to").map(|v| v.is_string()).unwrap_or(false) => {
            Some(vec![s(&["mv", "-n", "--", gs(u, "from"), gs(u, "to")])])
        }
        "apt" if pkg_rx().is_match(gs(u, "pkg")) && ver_rx().is_match(gs(u, "version")) => {
            Some(vec![s(&["pkexec", "apt-get", "install", "--allow-downgrades", "-y", "--", &format!("{}={}", gs(u, "pkg"), gs(u, "version"))])])
        }
        "apt-remove" if pkg_rx().is_match(gs(u, "pkg")) => Some(vec![s(&["pkexec", "apt-get", "remove", "-y", "--", gs(u, "pkg")])]),
        "path-perms" if gs(u, "path") == "/" && owner_rx().is_match(gs(u, "owner")) && mode_rx().is_match(gs(u, "mode")) => {
            Some(vec![s(&["pkexec", "bash", "-c", "chown \"$1\" / && chmod \"$2\" /", "_", gs(u, "owner"), gs(u, "mode")])])
        }
        _ => None,
    }
}

/// Did it work? Some(true/false) for a unit restart (is it active now?), None when we cannot tell.
pub fn verify(fx: &Value, ctx: &Context, run: Runner) -> Option<bool> {
    let unit = ctx.facts.unit.as_str();
    if gs(fx, "rule") == "restart-unit" && !unit.is_empty() && unit_rx().is_match(unit) {
        let mut argv = vec!["systemctl"];
        if ctx.facts.scope == "user" {
            argv.push("--user");
        }
        argv.extend(["is-active", unit]);
        return Some(run(&argv).trim() == "active");
    }
    None
}

/// `[...] != [...]` for the step lists of two fixes.
pub fn same_steps(a: &Value, b: &Value) -> bool {
    steps_of(a) == steps_of(b)
}
