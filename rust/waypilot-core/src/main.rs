#![forbid(unsafe_code)]

mod atspi;
mod esc;
mod runtime;
mod vision;
mod wl_pointer;

use std::env;
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn parse_pair_i32(s: &str) -> Result<(i32, i32), String> {
    let mut parts = s.split(',');
    let a = parts.next().ok_or("missing x")?.trim().parse::<i32>().map_err(|_| "bad x")?;
    let b = parts.next().ok_or("missing y")?.trim().parse::<i32>().map_err(|_| "bad y")?;
    Ok((a, b))
}

fn parse_quad_i32(s: &str) -> Result<(i32, i32, i32, i32), String> {
    let vals: Result<Vec<i32>, _> = s.split(',').map(|p| p.trim().parse::<i32>()).collect();
    let vals = vals.map_err(|_| format!("invalid rect '{s}' (expected x,y,w,h)"))?;
    if vals.len() != 4 {
        return Err(format!("invalid rect '{s}' (expected 4 ints)"));
    }
    Ok((vals[0], vals[1], vals[2], vals[3]))
}

fn run_self_test() -> Result<(), String> {
    // 1. Verify Wayland wire encoding invariants
    let s = wl_pointer::wl_str("zwlr_virtual_pointer_manager_v1");
    if s.len() % 4 != 0 {
        return Err("wl_str not 4-byte aligned".into());
    }
    let m = wl_pointer::wl_msg(1, 0, &[0, 0, 0, 0]);
    if m.len() != 12 {
        return Err("wl_msg wrong length".into());
    }
    if wl_pointer::wl_fixed(1.5) != 384 || wl_pointer::wl_fixed(-2.0) != -512 {
        return Err("wl_fixed conversion failed".into());
    }

    // 2. Verify AT-SPI2 Ubuntu 26.04 state bitmask helper
    let words = [
        (1u32 << atspi::STATE_SHOWING) | (1u32 << atspi::STATE_VISIBLE) | (1u32 << atspi::STATE_FOCUSED),
        1u32 << (atspi::STATE_CHECKABLE - 32),
    ];
    if !atspi::has_state(&words, atspi::STATE_SHOWING)
        || !atspi::has_state(&words, atspi::STATE_CHECKABLE)
        || atspi::has_state(&words, atspi::STATE_DEFUNCT)
    {
        return Err("AT-SPI state bitmask check failed".into());
    }

    // 3. Verify PNG dHash + atomic 0600 blackout + off-screen rect safety
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let td = env::temp_dir().join(format!("waypilot-selftest-{}-{nanos}", std::process::id()));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&td)
        .map_err(|e| format!("mkdir temp failed: {e}"))?;

    let test_result = (|| -> Result<(), String> {
        let img_path = td.join("grad.png");
        let img = image::RgbImage::from_fn(64, 32, |x, _y| {
            let v = (255u32.saturating_sub(x * 4)) as u8;
            image::Rgb([v, v, v])
        });
        img.save(&img_path).map_err(|e| format!("save synthetic png failed: {e}"))?;
        let h1 = vision::compute_dhash(&img_path)?;
        if h1 != "ffffffffffffffff" {
            return Err(format!("unexpected decreasing-gradient dhash: {h1}"));
        }
        // Off-screen rect must not alter any in-bounds pixels
        vision::blackout_rects(&img_path, (0, 0, 64, 32), &[(100, 100, 20, 20)])?;
        let h_off = vision::compute_dhash(&img_path)?;
        if h_off != h1 {
            return Err(format!("off-screen blackout altered image ({h1} -> {h_off})"));
        }
        vision::blackout_rects(&img_path, (0, 0, 64, 32), &[(0, 0, 64, 32)])?;
        let h2 = vision::compute_dhash(&img_path)?;
        if h2 != "0000000000000000" {
            return Err(format!("blackout did not zero image (dhash={h2})"));
        }

        // 4. Verify atomic_write_0600 helper
        let fpath = td.join("probe.json");
        runtime::atomic_write_0600(&fpath, b"{\"ok\":true}\n").map_err(|e| e.to_string())?;
        let read_back = fs::read_to_string(&fpath).map_err(|e| e.to_string())?;
        if read_back.trim() != "{\"ok\":true}" {
            return Err("atomic_write_0600 mismatch".into());
        }
        Ok(())
    })();

    let _ = fs::remove_dir_all(&td);
    test_result?;
    println!("waypilot-core {VERSION} self-test PASSED (wl_pointer, AT-SPI2 bitmasks, dHash, blackout, atomic_write)");
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(cmd) = args.first().map(|s| s.as_str()) else {
        eprintln!("waypilot-core {VERSION}: use --version | self-test | esc [--stop] | dhash | blackout | pointer | atspi-walk | atspi-click | atspi-set-text");
        return ExitCode::from(2);
    };

    let res: Result<(), String> = match cmd {
        "--version" | "-V" | "version" => {
            println!("waypilot-core {VERSION}");
            Ok(())
        }
        "self-test" => run_self_test(),
        "esc" => {
            let stop_only = match args.get(1).map(|s| s.as_str()) {
                None => false,
                Some("--stop") => true,
                Some(other) => {
                    eprintln!("unknown esc arg: {other}");
                    return ExitCode::from(2);
                }
            };
            esc::run_esc(stop_only)
        }
        "dhash" => {
            let Some(p) = args.get(1) else {
                return ExitCode::from(2);
            };
            vision::compute_dhash(&PathBuf::from(p)).map(|h| println!("{h}"))
        }
        "blackout" => {
            if args.len() < 4 {
                return ExitCode::from(2);
            }
            let path = PathBuf::from(&args[1]);
            parse_quad_i32(&args[2]).and_then(|origin| {
                let mut rects = Vec::new();
                for r in &args[3..] {
                    rects.push(parse_quad_i32(r)?);
                }
                vision::blackout_rects(&path, origin, &rects)
            })
        }
        "pointer" => match args.get(1).map(|s| s.as_str()) {
            Some("check") => wl_pointer::WaylandVirtualPointer::connect(Duration::from_millis(500)).map(|_| ()),
            Some("click") => {
                let mut button = "left".to_string();
                let mut count: u32 = 1;
                let mut i = 2;
                while i < args.len() {
                    match args[i].as_str() {
                        "--button" if i + 1 < args.len() => {
                            button = args[i + 1].clone();
                            i += 2;
                        }
                        "--count" if i + 1 < args.len() => {
                            count = args[i + 1].parse().unwrap_or(1);
                            i += 2;
                        }
                        _ => i += 1,
                    }
                }
                wl_pointer::run_click(&button, count)
            }
            Some("drag") => {
                let mut from = (0, 0);
                let mut to = (0, 0);
                let mut extent = (0, 0, 1920, 1080);
                let mut button = "left".to_string();
                let mut duration_ms: u64 = 350;
                let mut watch_takeover = false;
                let mut threshold_px: f64 = 16.0;
                let mut i = 2;
                let mut parse_err: Option<String> = None;
                while i < args.len() {
                    match args[i].as_str() {
                        "--from" if i + 1 < args.len() => {
                            match parse_pair_i32(&args[i + 1]) {
                                Ok(v) => from = v,
                                Err(e) => parse_err = Some(e),
                            }
                            i += 2;
                        }
                        "--to" if i + 1 < args.len() => {
                            match parse_pair_i32(&args[i + 1]) {
                                Ok(v) => to = v,
                                Err(e) => parse_err = Some(e),
                            }
                            i += 2;
                        }
                        "--extent" if i + 1 < args.len() => {
                            match parse_quad_i32(&args[i + 1]) {
                                Ok(v) => extent = v,
                                Err(e) => parse_err = Some(e),
                            }
                            i += 2;
                        }
                        "--button" if i + 1 < args.len() => {
                            button = args[i + 1].clone();
                            i += 2;
                        }
                        "--duration-ms" if i + 1 < args.len() => {
                            duration_ms = args[i + 1].parse().unwrap_or(350);
                            i += 2;
                        }
                        "--threshold-px" if i + 1 < args.len() => {
                            threshold_px = args[i + 1].parse().unwrap_or(16.0);
                            i += 2;
                        }
                        "--watch-takeover" => {
                            watch_takeover = true;
                            i += 1;
                        }
                        _ => i += 1,
                    }
                }
                if let Some(e) = parse_err {
                    Err(e)
                } else {
                    wl_pointer::run_drag(from, to, extent, &button, duration_ms, watch_takeover, threshold_px)
                }
            }
            Some("scroll") => {
                let mut dy: i32 = 0;
                let mut dx: i32 = 0;
                let mut i = 2;
                while i < args.len() {
                    match args[i].as_str() {
                        "--dy" if i + 1 < args.len() => {
                            dy = args[i + 1].parse().unwrap_or(0);
                            i += 2;
                        }
                        "--dx" if i + 1 < args.len() => {
                            dx = args[i + 1].parse().unwrap_or(0);
                            i += 2;
                        }
                        _ => i += 1,
                    }
                }
                wl_pointer::WaylandVirtualPointer::connect(Duration::from_millis(1200))
                    .and_then(|mut vp| vp.scroll(dy, dx))
            }
            _ => Err("usage: waypilot-core pointer {check|click|drag|scroll}".into()),
        },
        "atspi-walk" => {
            let mut pid: u32 = 0;
            let mut cls = String::new();
            let mut title = String::new();
            let mut wx: i32 = 0;
            let mut wy: i32 = 0;
            let mut ww: i32 = 0;
            let mut wh: i32 = 0;
            let mut max_elements: usize = 70;
            let mut budget_ms: u64 = 900;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--pid" if i + 1 < args.len() => {
                        pid = args[i + 1].parse().unwrap_or(0);
                        i += 2;
                    }
                    "--class" if i + 1 < args.len() => {
                        cls = args[i + 1].clone();
                        i += 2;
                    }
                    "--title" if i + 1 < args.len() => {
                        title = args[i + 1].clone();
                        i += 2;
                    }
                    "--win-x" if i + 1 < args.len() => {
                        wx = args[i + 1].parse().unwrap_or(0);
                        i += 2;
                    }
                    "--win-y" if i + 1 < args.len() => {
                        wy = args[i + 1].parse().unwrap_or(0);
                        i += 2;
                    }
                    "--win-w" if i + 1 < args.len() => {
                        ww = args[i + 1].parse().unwrap_or(0);
                        i += 2;
                    }
                    "--win-h" if i + 1 < args.len() => {
                        wh = args[i + 1].parse().unwrap_or(0);
                        i += 2;
                    }
                    "--max-elements" if i + 1 < args.len() => {
                        max_elements = args[i + 1].parse().unwrap_or(70).clamp(1, 200);
                        i += 2;
                    }
                    "--budget-ms" if i + 1 < args.len() => {
                        budget_ms = args[i + 1].parse().unwrap_or(900);
                        i += 2;
                    }
                    _ => i += 1,
                }
            }
            let cfg = atspi::WalkConfig {
                target_pid: pid,
                target_class: cls,
                target_title: title,
                win_rect: (ww > 20 && wh > 20).then_some((wx, wy, ww, wh)),
                max_elements,
                budget_ms,
            };
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .map_err(|e| format!("tokio runtime failed: {e}"));
            rt.and_then(|r| {
                let els = r.block_on(atspi::walk_active_window(cfg))?;
                serde_json::to_string(&els)
                    .map(|j| println!("{j}"))
                    .map_err(|e| format!("json serialize failed: {e}"))
            })
        }
        "atspi-click" => {
            let mut bus = String::new();
            let mut path = String::new();
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--bus" if i + 1 < args.len() => {
                        bus = args[i + 1].clone();
                        i += 2;
                    }
                    "--path" if i + 1 < args.len() => {
                        path = args[i + 1].clone();
                        i += 2;
                    }
                    _ => i += 1,
                }
            }
            if bus.is_empty() || path.is_empty() {
                Err("usage: waypilot-core atspi-click --bus <B> --path <P>".into())
            } else {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| format!("tokio runtime failed: {e}"));
                rt.and_then(|r| r.block_on(atspi::atspi_click(&bus, &path)).map(|m| println!("{m}")))
            }
        }
        "atspi-set-text" => {
            let mut bus = String::new();
            let mut path = String::new();
            let mut text = String::new();
            let mut focus = false;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--bus" if i + 1 < args.len() => {
                        bus = args[i + 1].clone();
                        i += 2;
                    }
                    "--path" if i + 1 < args.len() => {
                        path = args[i + 1].clone();
                        i += 2;
                    }
                    "--text" if i + 1 < args.len() => {
                        text = args[i + 1].clone();
                        i += 2;
                    }
                    "--focus" => {
                        focus = true;
                        i += 1;
                    }
                    _ => i += 1,
                }
            }
            if bus.is_empty() || path.is_empty() {
                Err("usage: waypilot-core atspi-set-text --bus <B> --path <P> --text <T> [--focus]".into())
            } else {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| format!("tokio runtime failed: {e}"));
                rt.and_then(|r| {
                    let out = r.block_on(atspi::atspi_set_text(&bus, &path, &text, focus));
                    serde_json::to_string(&out)
                        .map(|j| println!("{j}"))
                        .map_err(|e| format!("json serialize failed: {e}"))
                })
            }
        }
        other => Err(format!("unknown subcommand: {other}")),
    };

    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
