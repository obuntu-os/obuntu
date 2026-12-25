//! Apple's symbol names (`NSImage(systemSymbolName:)`, `Image(systemName:)`) and system
//! image names (`NSAddTemplate`), shown with the desktop's own icons so a Mac app looks
//! like every other Obuntu app. The enclosed and crossed-out forms are made from the plain ones.

use crate::image::{image_is_template, init_image_from_rgba};
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_bridge_cg::{CGContext, CGSize, CTFont, CTLine};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// Symbols an icon of the desktop shows: icon names without `-symbolic`, best first.
#[rustfmt::skip]
const ICONS: &[(&str, &[&str])] = &[
    ("app.badge", &["preferences-system-notifications"]),
    ("airplane", &["airplane-mode"]),
    ("airplayvideo", &["display-projector"]),
    ("alarm", &["alarm"]),
    ("antenna.radiowaves.left.and.right", &["network-wireless-hotspot", "network-cellular"]),
    ("applescript", &["system-run"]),
    ("archivebox", &["package-x-generic"]),
    ("arrow.2.squarepath", &["media-playlist-repeat"]),
    ("arrow.clockwise", &["view-refresh", "object-rotate-right"]),
    ("arrow.counterclockwise", &["edit-undo", "object-rotate-left"]),
    ("arrow.down.doc", &["document-save"]),
    ("arrow.down.right.and.arrow.up.left", &["view-restore"]),
    ("arrow.down.to.line", &["folder-download", "go-bottom"]),
    ("arrow.triangle.2.circlepath", &["emblem-synchronizing", "view-refresh"]),
    ("arrow.up.and.down.and.arrow.left.and.right", &["view-fullscreen"]),
    ("arrow.up.arrow.down", &["view-sort-ascending"]),
    ("arrow.up.backward.and.arrow.down.forward", &["view-fullscreen"]),
    ("arrow.up.doc", &["document-send"]),
    ("arrow.up.left.and.arrow.down.right", &["view-fullscreen"]),
    ("arrow.up.right.square", &["external-link", "window-new", "send-to"]),
    ("arrow.uturn.backward", &["edit-undo"]),
    ("arrow.uturn.forward", &["edit-redo"]),
    ("arrow.uturn.left", &["edit-undo"]),
    ("arrow.uturn.right", &["edit-redo"]),
    ("arrowshape.turn.up.forward", &["mail-forward"]),
    ("arrowshape.turn.up.left", &["mail-reply-sender"]),
    ("arrowshape.turn.up.left.2", &["mail-reply-all"]),
    ("arrowshape.turn.up.right", &["mail-forward"]),
    ("backward", &["media-seek-backward"]),
    ("backward.end", &["media-skip-backward"]),
    ("battery.0", &["battery-level-0"]),
    ("battery.25", &["battery-level-20"]),
    ("battery.50", &["battery-level-50"]),
    ("battery.75", &["battery-level-80"]),
    ("battery.100", &["battery-level-100"]),
    ("bell", &["preferences-system-notifications"]),
    ("bell.slash", &["notifications-disabled"]),
    ("bold", &["format-text-bold"]),
    ("bolt", &["thunderbolt"]),
    ("book", &["accessories-dictionary"]),
    ("bookmark", &["user-bookmarks"]),
    ("bubble.left", &["chat-message-new", "user-available"]),
    ("bubble.left.and.bubble.right", &["chat-message-new"]),
    ("bubble.right", &["chat-message-new"]),
    ("building.columns", &["applications-office", "go-home"]),
    ("calendar", &["x-office-calendar"]),
    ("camera", &["camera-photo"]),
    ("chart.bar", &["utilities-system-monitor", "x-office-spreadsheet"]),
    ("checkmark", &["object-select"]),
    ("checkmark.circle.fill", &["emblem-ok"]),
    ("checkmark.shield", &["security-high"]),
    ("checkmark.square", &["checkbox-checked"]),
    ("chevron.backward", &["go-previous"]),
    ("chevron.compact.left", &["go-previous"]),
    ("chevron.compact.right", &["go-next"]),
    ("chevron.down", &["go-down"]),
    ("chevron.forward", &["go-next"]),
    ("chevron.left", &["go-previous"]),
    ("chevron.right", &["go-next"]),
    ("chevron.up", &["go-up"]),
    ("clock", &["preferences-system-time"]),
    ("clock.arrow.circlepath", &["document-open-recent"]),
    ("cloud", &["weather-overcast"]),
    ("cloud.rain", &["weather-showers"]),
    ("cloud.snow", &["weather-snow"]),
    ("cloud.bolt", &["weather-storm"]),
    ("cloud.fog", &["weather-fog"]),
    ("cloud.sun", &["weather-few-clouds"]),
    ("cloud.moon", &["weather-few-clouds-night"]),
    ("creditcard", &["auth-smartcard"]),
    ("cpu", &["computer", "applications-system"]),
    ("cursorarrow", &["input-mouse"]),
    ("delete.left", &["edit-clear"]),
    ("desktopcomputer", &["computer"]),
    ("display", &["video-display"]),
    ("display.2", &["video-joined-displays"]),
    ("doc", &["text-x-generic"]),
    ("doc.badge.plus", &["document-new"]),
    ("doc.on.clipboard", &["edit-paste"]),
    ("doc.on.doc", &["edit-copy"]),
    ("doc.richtext", &["x-office-document"]),
    ("doc.text", &["text-x-generic"]),
    ("doc.text.magnifyingglass", &["document-print-preview"]),
    ("doc.zipper", &["package-x-generic"]),
    ("ellipsis", &["view-more-horizontal", "view-more"]),
    ("envelope", &["mail-unread"]),
    ("envelope.open", &["mail-read"]),
    ("exclamationmark.circle", &["dialog-error", "emblem-important"]),
    ("exclamationmark.lock", &["channel-insecure"]),
    ("exclamationmark.shield", &["security-low"]),
    ("exclamationmark.triangle", &["dialog-warning"]),
    ("externaldrive", &["drive-harddisk"]),
    ("eye", &["view-reveal"]),
    ("eye.slash", &["view-conceal"]),
    ("nosign", &["action-unavailable", "process-stop"]),
    ("eyedropper", &["color-select"]),
    ("face.smiling", &["face-smile"]),
    ("faceid", &["auth-face"]),
    ("flag", &["emoji-flags"]),
    ("flame", &["emoji-nature"]),
    ("folder", &["folder"]),
    ("folder.badge.plus", &["folder-new"]),
    ("forward", &["media-seek-forward"]),
    ("forward.end", &["media-skip-forward"]),
    ("gamecontroller", &["input-gaming"]),
    ("gear", &["emblem-system"]),
    ("gearshape", &["emblem-system"]),
    ("gearshape.2", &["applications-system", "emblem-system"]),
    ("gift", &["emoji-activities"]),
    ("globe", &["web-browser", "network-workgroup"]),
    ("grid", &["view-grid"]),
    ("headphones", &["audio-headphones"]),
    ("heart", &["emote-love", "emblem-favorite"]),
    ("house", &["user-home"]),
    ("hourglass", &["content-loading"]),
    ("increase.indent", &["format-indent-more"]),
    ("decrease.indent", &["format-indent-less"]),
    ("info", &["dialog-information"]),
    ("info.circle", &["dialog-information"]),
    ("internaldrive", &["drive-harddisk-system"]),
    ("iphone", &["phone"]),
    ("ipad", &["tablet"]),
    ("italic", &["format-text-italic"]),
    ("key", &["dialog-password"]),
    ("keyboard", &["input-keyboard"]),
    ("laptopcomputer", &["computer-laptop", "computer"]),
    ("lifepreserver", &["help-browser"]),
    ("lightbulb", &["display-brightness"]),
    ("line.3.horizontal", &["open-menu"]),
    ("line.horizontal.3", &["open-menu"]),
    ("link", &["insert-link"]),
    ("list.bullet", &["view-list-bullet"]),
    ("list.bullet.rectangle", &["view-list"]),
    ("list.dash", &["view-list"]),
    ("list.number", &["view-list-ordered"]),
    ("location", &["find-location"]),
    ("lock", &["changes-prevent"]),
    ("lock.open", &["changes-allow"]),
    ("lock.shield", &["security-high"]),
    ("macwindow", &["window-new", "preferences-system-windows"]),
    ("magnifyingglass", &["system-search", "edit-find"]),
    ("mail", &["mail-unread"]),
    ("mappin", &["mark-location"]),
    ("memorychip", &["drive-harddisk", "computer"]),
    ("message", &["chat-message-new"]),
    ("mic", &["audio-input-microphone"]),
    ("mic.slash", &["microphone-disabled", "microphone-sensitivity-muted"]),
    ("minus", &["list-remove"]),
    ("minus.magnifyingglass", &["zoom-out"]),
    ("moon", &["weather-clear-night"]),
    ("mountain.2", &["image-x-generic"]),
    ("music.note", &["audio-x-generic"]),
    ("music.note.list", &["folder-music"]),
    ("network", &["network-workgroup"]),
    ("network.badge.shield.half.filled", &["network-vpn"]),
    ("newspaper", &["application-rss+xml"]),
    ("note.text", &["text-x-generic"]),
    ("paintbrush", &["applications-graphics"]),
    ("paintpalette", &["preferences-color"]),
    ("paperclip", &["mail-attachment"]),
    ("paperplane", &["mail-send", "document-send"]),
    ("pause", &["media-playback-pause"]),
    ("pencil", &["document-edit"]),
    ("person", &["avatar-default"]),
    ("person.2", &["system-users"]),
    ("person.3", &["system-users"]),
    ("person.badge.plus", &["contact-new"]),
    ("person.crop", &["avatar-default"]),
    ("person.crop.circle.badge.plus", &["contact-new"]),
    ("person.text.rectangle", &["x-office-address-book"]),
    ("phone", &["call-start"]),
    ("phone.down", &["call-stop"]),
    ("photo", &["image-x-generic"]),
    ("photo.on.rectangle", &["folder-pictures"]),
    ("pin", &["view-pin"]),
    ("play", &["media-playback-start"]),
    ("play.rectangle", &["video-x-generic"]),
    ("plus", &["list-add"]),
    ("plus.magnifyingglass", &["zoom-in"]),
    ("plus.message", &["chat-message-new"]),
    ("1.magnifyingglass", &["zoom-original"]),
    ("power", &["system-shutdown"]),
    ("printer", &["printer"]),
    ("puzzlepiece", &["application-x-addon"]),
    ("puzzlepiece.extension", &["application-x-addon"]),
    ("questionmark", &["dialog-question"]),
    ("questionmark.circle", &["help-browser", "help-about"]),
    ("rectangle.3.group", &["view-app-grid"]),
    ("rectangle.grid.1x2", &["view-list"]),
    ("rectangle.portrait.and.arrow.right", &["system-log-out", "application-exit"]),
    ("rectangle.split.3x1", &["view-column", "view-dual"]),
    ("rectangle.split.2x1", &["view-dual"]),
    ("repeat", &["media-playlist-repeat"]),
    ("repeat.1", &["media-playlist-repeat-song"]),
    ("safari", &["web-browser"]),
    ("scissors", &["edit-cut"]),
    ("server.rack", &["network-server"]),
    ("shield", &["security-medium"]),
    ("shuffle", &["media-playlist-shuffle"]),
    ("sidebar.leading", &["sidebar-show"]),
    ("sidebar.left", &["sidebar-show"]),
    ("sidebar.right", &["sidebar-show-right"]),
    ("sidebar.squares.left", &["sidebar-show"]),
    ("sidebar.trailing", &["sidebar-show-right"]),
    ("slider.horizontal.3", &["preferences-other"]),
    ("sparkles", &["starred"]),
    ("speaker", &["audio-volume-low"]),
    ("speaker.slash", &["audio-volume-muted"]),
    ("speaker.wave.1", &["audio-volume-low"]),
    ("speaker.wave.2", &["audio-volume-medium"]),
    ("speaker.wave.3", &["audio-volume-high"]),
    ("square.and.arrow.down", &["document-save"]),
    ("square.and.arrow.up", &["document-send", "emblem-shared"]),
    ("square.and.pencil", &["document-edit"]),
    ("square.grid.2x2", &["view-grid"]),
    ("square.grid.3x3", &["view-app-grid"]),
    ("square.on.square", &["edit-copy"]),
    ("star", &["non-starred"]),
    ("star.fill", &["starred"]),
    ("star.leadinghalf.filled", &["semi-starred"]),
    ("stop", &["media-playback-stop"]),
    ("strikethrough", &["format-text-strikethrough"]),
    ("sun.max", &["weather-clear", "display-brightness"]),
    ("sunrise", &["daytime-sunrise"]),
    ("sunset", &["daytime-sunset"]),
    ("switch.2", &["preferences-system"]),
    ("tablecells", &["x-office-spreadsheet"]),
    ("tag", &["bookmark-new"]),
    ("terminal", &["utilities-terminal"]),
    ("text.aligncenter", &["format-justify-center"]),
    ("text.alignleft", &["format-justify-left"]),
    ("text.alignright", &["format-justify-right"]),
    ("text.bubble", &["chat-message-new"]),
    ("text.justify", &["format-justify-fill"]),
    ("textformat", &["font-select", "font-x-generic"]),
    ("thermometer", &["power-profile-performance"]),
    ("timer", &["alarm"]),
    ("touchid", &["auth-fingerprint"]),
    ("trash", &["user-trash"]),
    ("tray", &["mail-send-receive"]),
    ("tray.and.arrow.down", &["folder-download"]),
    ("tv", &["tv"]),
    ("underline", &["format-text-underline"]),
    ("video", &["camera-video"]),
    ("video.slash", &["camera-disabled"]),
    ("wand.and.stars", &["applications-graphics"]),
    ("wifi", &["network-wireless"]),
    ("wifi.slash", &["network-wireless-disabled"]),
    ("wrench", &["applications-engineering"]),
    ("wrench.and.screwdriver", &["applications-utilities"]),
    ("xmark", &["window-close"]),
    ("xmark.octagon", &["process-stop"]),
    ("xmark.shield", &["security-low"]),
];

/// Symbols that are written: a character of the desktop's font.
#[rustfmt::skip]
const SIGNS: &[(&str, &str)] = &[
    ("arrow.backward", "←"), ("arrow.down", "↓"), ("arrow.down.left", "↙"), ("arrow.down.right", "↘"),
    ("arrow.forward", "→"), ("arrow.left", "←"), ("arrow.left.and.right", "↔"), ("arrow.left.arrow.right", "⇄"),
    ("arrow.right", "→"), ("arrow.up", "↑"), ("arrow.up.and.down", "↕"), ("arrow.up.left", "↖"), ("arrow.up.right", "↗"),
    ("arrow.turn.down.left", "↵"), ("arrow.turn.down.right", "↳"), ("at", "@"), ("asterisk", "∗"),
    ("chevron.up.chevron.down", "⇅"), ("command", "⌘"), ("control", "⌃"), ("option", "⌥"), ("shift", "⇧"), ("capslock", "⇪"), ("escape", "⎋"),
    ("delete.right", "⌦"), ("divide", "÷"), ("dollarsign", "$"), ("equal", "="), ("eurosign", "€"), ("sterlingsign", "£"), ("yensign", "¥"),
    ("exclamationmark", "!"), ("greaterthan", ">"), ("lessthan", "<"), ("infinity", "∞"), ("multiply", "×"), ("number", "#"),
    ("percent", "%"), ("plusminus", "±"), ("poweron", "|"), ("return", "↩"), ("sum", "∑"), ("x.squareroot", "√"), ("function", "ƒ"),
    ("curlybraces", "{}"), ("chevron.left.forwardslash.chevron.right", "</>"), ("quote.opening", "“"), ("quote.closing", "”"),
];

/// System images: the desktop's icon names without `-symbolic`.
#[rustfmt::skip]
const SYSTEM_IMAGES: &[(&str, &str)] = &[
    ("AddTemplate", "list-add"), ("RemoveTemplate", "list-remove"), ("ActionTemplate", "emblem-system"), ("SmartBadgeTemplate", "emblem-system"),
    ("RefreshTemplate", "view-refresh"), ("RefreshFreestandingTemplate", "view-refresh"),
    ("StopProgressTemplate", "window-close"), ("StopProgressFreestandingTemplate", "process-stop"),
    ("GoLeftTemplate", "go-previous"), ("GoBackTemplate", "go-previous"), ("LeftFacingTriangleTemplate", "pan-start"),
    ("GoRightTemplate", "go-next"), ("GoForwardTemplate", "go-next"), ("RightFacingTriangleTemplate", "pan-end"),
    ("ShareTemplate", "document-send"), ("QuickLookTemplate", "view-reveal"), ("SlideshowTemplate", "x-office-presentation"),
    ("ListViewTemplate", "view-list"), ("IconViewTemplate", "view-grid"), ("ColumnViewTemplate", "view-dual"), ("FlowViewTemplate", "view-paged"), ("CoverFlowTemplate", "view-paged"),
    ("PathTemplate", "folder-open"), ("LockLockedTemplate", "changes-prevent"), ("LockUnlockedTemplate", "changes-allow"),
    ("BookmarksTemplate", "user-bookmarks"), ("BluetoothTemplate", "bluetooth"), ("HomeTemplate", "user-home"),
    ("FollowLinkFreestandingTemplate", "go-jump"), ("RevealFreestandingTemplate", "folder-open"), ("InvalidDataFreestandingTemplate", "dialog-error"),
    ("EnterFullScreenTemplate", "view-fullscreen"), ("ExitFullScreenTemplate", "view-restore"),
    ("MenuOnStateTemplate", "object-select"), ("MenuMixedStateTemplate", "list-remove"),
    ("Caution", "dialog-warning"), ("Folder", "folder"), ("FolderBurnable", "media-optical"), ("FolderSmart", "folder-saved-search"),
    ("TrashEmpty", "user-trash"), ("TrashFull", "user-trash-full"), ("Computer", "computer"), ("Network", "network-workgroup"), ("Bonjour", "network-workgroup"),
    ("UserAccounts", "system-users"), ("Everyone", "system-users"), ("UserGroup", "system-users"), ("User", "avatar-default"), ("UserGuest", "avatar-default"),
    ("PreferencesGeneral", "preferences-system"), ("Advanced", "applications-system"), ("Info", "dialog-information"),
    ("FontPanel", "preferences-desktop-font"), ("ColorPanel", "preferences-color"), ("MultipleDocuments", "edit-copy"),
    ("TouchBarPlayTemplate", "media-playback-start"), ("TouchBarPauseTemplate", "media-playback-pause"), ("TouchBarPlayPauseTemplate", "media-playback-start"),
    ("TouchBarRecordStartTemplate", "media-record"), ("TouchBarRecordStopTemplate", "media-playback-stop"),
    ("TouchBarFastForwardTemplate", "media-seek-forward"), ("TouchBarRewindTemplate", "media-seek-backward"),
    ("TouchBarSkipAheadTemplate", "media-skip-forward"), ("TouchBarSkipBackTemplate", "media-skip-backward"),
    ("TouchBarSkipToEndTemplate", "media-skip-forward"), ("TouchBarSkipToStartTemplate", "media-skip-backward"),
    ("TouchBarAddTemplate", "list-add"), ("TouchBarAddDetailTemplate", "list-add"), ("TouchBarRemoveTemplate", "list-remove"), ("TouchBarDeleteTemplate", "user-trash"),
    ("TouchBarSearchTemplate", "system-search"), ("TouchBarShareTemplate", "document-send"), ("TouchBarRefreshTemplate", "view-refresh"),
    ("TouchBarGoBackTemplate", "go-previous"), ("TouchBarGoForwardTemplate", "go-next"), ("TouchBarGoUpTemplate", "go-up"), ("TouchBarGoDownTemplate", "go-down"),
    ("TouchBarComposeTemplate", "document-edit"), ("TouchBarBookmarksTemplate", "user-bookmarks"), ("TouchBarNewFolderTemplate", "folder-new"), ("TouchBarNewMessageTemplate", "mail-message-new"),
    ("TouchBarFolderTemplate", "folder"), ("TouchBarFolderCopyToTemplate", "edit-copy"), ("TouchBarDownloadTemplate", "folder-download"), ("TouchBarOpenInBrowserTemplate", "web-browser"),
    ("TouchBarMailTemplate", "mail-unread"), ("TouchBarUserTemplate", "avatar-default"), ("TouchBarUserAddTemplate", "contact-new"), ("TouchBarUserGroupTemplate", "system-users"),
    ("TouchBarCommunicationAudioTemplate", "call-start"), ("TouchBarCommunicationVideoTemplate", "camera-video"),
    ("TouchBarVolumeUpTemplate", "audio-volume-high"), ("TouchBarVolumeDownTemplate", "audio-volume-low"), ("TouchBarAudioOutputVolumeHighTemplate", "audio-volume-high"),
    ("TouchBarAudioOutputVolumeMediumTemplate", "audio-volume-medium"), ("TouchBarAudioOutputVolumeLowTemplate", "audio-volume-low"), ("TouchBarAudioOutputMuteTemplate", "audio-volume-muted"),
    ("TouchBarAudioOutputVolumeOffTemplate", "audio-volume-muted"), ("TouchBarAudioInputTemplate", "audio-input-microphone"), ("TouchBarAudioInputMuteTemplate", "microphone-disabled"),
    ("TouchBarTextBoldTemplate", "format-text-bold"), ("TouchBarTextItalicTemplate", "format-text-italic"), ("TouchBarTextUnderlineTemplate", "format-text-underline"), ("TouchBarTextStrikethroughTemplate", "format-text-strikethrough"),
    ("TouchBarTextListTemplate", "view-list-bullet"), ("TouchBarTextBoxTemplate", "insert-text"), ("TouchBarTextLeftAlignTemplate", "format-justify-left"), ("TouchBarTextRightAlignTemplate", "format-justify-right"),
    ("TouchBarTextCenterAlignTemplate", "format-justify-center"), ("TouchBarTextJustifiedAlignTemplate", "format-justify-fill"),
    ("TouchBarEnterFullScreenTemplate", "view-fullscreen"), ("TouchBarExitFullScreenTemplate", "view-restore"), ("TouchBarSidebarTemplate", "sidebar-show"),
    ("TouchBarListViewTemplate", "view-list"), ("TouchBarIconViewTemplate", "view-grid"), ("TouchBarQuickLookTemplate", "view-reveal"), ("TouchBarSlideshowTemplate", "x-office-presentation"),
    ("TouchBarRotateLeftTemplate", "object-rotate-left"), ("TouchBarRotateRightTemplate", "object-rotate-right"), ("TouchBarColorPickerFont", "preferences-desktop-font"),
    ("TouchBarGetInfoTemplate", "dialog-information"), ("TouchBarHistoryTemplate", "document-open-recent"), ("TouchBarAlarmTemplate", "alarm"), ("TouchBarTagIconTemplate", "bookmark-new"),
];
/// The round lights of `NSStatusAvailable` and its kind.
const LIGHTS: &[(&str, [u8; 3])] = &[("StatusAvailable", [40, 200, 64]), ("StatusPartiallyAvailable", [254, 188, 46]), ("StatusUnavailable", [255, 95, 87]), ("StatusNone", [160, 160, 160])];

// ---------------------------------------------------------------- Icons on disk

/// Icon theme directories, the user's theme first.
fn icon_dirs() -> &'static [PathBuf] {
    static DIRS: OnceLock<Vec<PathBuf>> = OnceLock::new();
    DIRS.get_or_init(|| {
        let mut themes = Vec::new();
        if let Ok(o) = std::process::Command::new("gsettings").args(["get", "org.gnome.desktop.interface", "icon-theme"]).output() {
            let t = String::from_utf8_lossy(&o.stdout).trim().trim_matches('\'').to_owned();
            if !t.is_empty() {
                themes.push(t);
            }
        }
        themes.extend(["Adwaita", "hicolor"].map(String::from));
        let mut roots = Vec::new();
        if let Some(home) = std::env::var_os("HOME") {
            roots.push(Path::new(&home).join(".local/share/icons"));
        }
        let data = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
        roots.extend(data.split(':').map(|d| Path::new(d).join("icons")));
        themes.iter().flat_map(|t| roots.iter().map(move |r| r.join(t))).filter(|d| d.is_dir()).collect()
    })
}
fn icon_file(name: &str) -> Option<PathBuf> {
    const KINDS: [&str; 11] = ["actions", "emotes", "status", "places", "devices", "mimetypes", "ui", "apps", "categories", "emblems", "legacy"];
    icon_dirs().iter().flat_map(|d| ["symbolic", "scalable"].into_iter().flat_map(move |s| KINDS.map(|k| d.join(s).join(k)))).map(|d| d.join(format!("{name}-symbolic.svg"))).find(|p| p.is_file())
}
/// How much of each dot of a `px` by `px` picture an icon covers.
fn icon(name: &str, px: usize) -> Option<Vec<u8>> {
    let bytes = std::fs::read(icon_file(name)?).ok()?;
    let natural = obuntu_bridge_assets::vector::render(&bytes, 1.0)?;
    let art = obuntu_bridge_assets::vector::render(&bytes, px as f64 / natural.width.max(natural.height).max(1) as f64)?;
    let (w, h) = (art.width as usize, art.height as usize);
    let (dx, dy) = (px.saturating_sub(w) / 2, px.saturating_sub(h) / 2);
    let mut out = vec![0; px * px];
    for y in 0..h.min(px) {
        for x in 0..w.min(px) {
            out[(y + dy).min(px - 1) * px + (x + dx).min(px - 1)] = art.rgba[(y * w + x) * 4 + 3];
        }
    }
    Some(out)
}
/// The same for a piece of text.
fn sign(t: &str, px: usize) -> Vec<u8> {
    let side = px as f64;
    let mut size = side * 0.9;
    let line = |size: f64| CTLine::new(t, CTFont::styled("", size, true), Some([0.0, 0.0, 0.0, 1.0]));
    let wide = line(size).measure_width();
    if wide > side {
        size *= side / wide;
    }
    let l = line(size);
    let mut c = CGContext::new(px as u32, px as u32);
    l.draw_at(&mut c, (side - l.measure_width()) / 2.0, side * 0.5 + size * 0.36);
    // What was drawn is put in the middle: signs sit at different heights.
    let a: Vec<u8> = c.pixels().chunks_exact(4).map(|p| p[3]).collect();
    let inked = |y: usize| a[y * px..(y + 1) * px].iter().any(|&v| v > 40);
    let (Some(top), Some(end)) = ((0..px).find(|&y| inked(y)), (0..px).rev().find(|&y| inked(y))) else { return a };
    let by = (px as isize - 1 - end as isize - top as isize) / 2;
    (0..px * px).map(|i| usize::try_from(i as isize - by * px as isize).ok().and_then(|j| a.get(j)).copied().unwrap_or(0)).collect()
}

// ---------------------------------------------------------------- What a symbol looks like

#[derive(Clone, Copy, PartialEq)]
enum Frame {
    Circle,
    Square,
}
/// How far a place is inside a frame's edge, in parts of its side; below nothing is outside.
fn inside(f: Frame, x: f64, y: f64) -> f64 {
    let (x, y) = ((x - 0.5).abs(), (y - 0.5).abs());
    match f {
        Frame::Circle => 0.47 - x.hypot(y),
        Frame::Square => {
            const CORNER: f64 = 0.1;
            let (x, y) = (x - 0.44 + CORNER, y - 0.44 + CORNER);
            CORNER - x.max(0.0).hypot(y.max(0.0)) - x.max(y).min(0.0)
        }
    }
}
/// Puts a picture in a frame: in outline, or cut out of a solid one.
fn framed(inner: Option<Vec<u8>>, small: usize, f: Frame, solid: bool, px: usize) -> Vec<u8> {
    let at = (px - small) / 2;
    let line = 0.075;
    let cover = |d: f64| (d * px as f64 + 0.5).clamp(0.0, 1.0);
    (0..px * px)
        .map(|i| {
            let (x, y) = (i % px, i / px);
            let d = inside(f, (x as f64 + 0.5) / px as f64, (y as f64 + 0.5) / px as f64);
            let ink = match &inner {
                Some(m) if x >= at && y >= at && x < at + small && y < at + small => f64::from(m[(y - at) * small + x - at]) / 255.0,
                _ => 0.0,
            };
            let a = if solid { cover(d) * (1.0 - ink) } else { (cover(d) * (1.0 - cover(d - line))).max(ink) };
            (a * 255.0).round() as u8
        })
        .collect()
}
/// Crosses a picture out.
fn slashed(m: Vec<u8>, px: usize) -> Vec<u8> {
    let cover = |d: f64| (d * px as f64 + 0.5).clamp(0.0, 1.0);
    m.into_iter()
        .enumerate()
        .map(|(i, a)| {
            let (x, y) = (((i % px) as f64 + 0.5) / px as f64, ((i / px) as f64 + 0.5) / px as f64);
            let off = (x - y).abs() / std::f64::consts::SQRT_2;
            let end = (x + y - 0.16).min(1.84 - x - y);
            let (line, gap) = (cover(0.045 - off) * cover(end), cover(0.115 - off));
            ((f64::from(a) / 255.0 * (1.0 - gap)).max(line) * 255.0).round() as u8
        })
        .collect()
}
fn known(name: &str, px: usize) -> Option<Vec<u8>> {
    if let Some((_, icons)) = ICONS.iter().find(|(n, _)| *n == name) {
        if let Some(m) = icons.iter().find_map(|i| icon(i, px)) {
            return Some(m);
        }
    }
    SIGNS.iter().find(|(n, _)| *n == name).map(|(_, t)| sign(t, px))
}
fn drawn(name: &str, px: usize) -> Option<Vec<u8>> {
    if let Some(m) = known(name, px) {
        return Some(m);
    }
    let (plain, solid) = name.strip_suffix(".fill").map_or((name, false), |n| (n, true));
    match plain {
        "circle" | "circlebadge" => return Some(framed(None, 0, Frame::Circle, solid, px)),
        "square" | "app" | "rectangle" => return Some(framed(None, 0, Frame::Square, solid, px)),
        "largecircle.fill.circle" | "record.circle" => {
            let small = (px * 3 / 5).max(1);
            return Some(framed(Some(framed(None, 0, Frame::Circle, true, small)), small, Frame::Circle, solid, px));
        }
        _ => {}
    }
    if solid {
        return drawn(plain, px).filter(|_| !plain.ends_with(".circle") && !plain.ends_with(".square")).or_else(|| enclosed(plain, true, px));
    }
    if let Some(m) = enclosed(plain, false, px) {
        return Some(m);
    }
    if let Some(m) = plain.strip_suffix(".slash").and_then(|n| drawn(n, px)) {
        return Some(slashed(m, px));
    }
    // A single letter or a number stands for itself, in its frame.
    if plain.len() == 1 || plain.parse::<u8>().is_ok() {
        return Some(sign(&plain.to_uppercase(), px));
    }
    icon(&plain.replace('.', "-"), px)
}
fn enclosed(name: &str, solid: bool, px: usize) -> Option<Vec<u8>> {
    let (inner, f) = name.strip_suffix(".circle").map(|n| (n, Frame::Circle)).or_else(|| name.strip_suffix(".square").map(|n| (n, Frame::Square)))?;
    // The desktop has these solid and round as they are.
    if solid {
        if let Some(m) = known(name, px) {
            return Some(m);
        }
    }
    let small = (px * 11 / 20).max(1);
    Some(framed(Some(drawn(inner, small)?), small, f, solid, px))
}

/// How much of each dot of a `px` by `px` picture a symbol covers. A symbol the desktop has
/// nothing for shows what it is a variant of ("folder" for "folder.badge.gearshape"); one
/// nothing at all is known of has no picture.
pub fn mask(name: &str, px: usize) -> Option<Arc<Vec<u8>>> {
    type Known = HashMap<(String, usize), Option<Arc<Vec<u8>>>>;
    static KNOWN: OnceLock<Mutex<Known>> = OnceLock::new();
    let px = px.clamp(1, 1024);
    let cache = KNOWN.get_or_init(Default::default);
    let key = (name.to_owned(), px);
    if let Some(m) = cache.lock().unwrap().get(&key) {
        return m.clone();
    }
    let mut rest = name;
    let mut m = drawn(name, px);
    while m.is_none() {
        let Some((shorter, _)) = rest.rsplit_once('.') else { break };
        rest = shorter;
        m = drawn(rest, px);
    }
    if m.is_none() || rest != name {
        static TOLD: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
        if TOLD.get_or_init(Default::default).lock().unwrap().insert(name.to_owned()) {
            eprintln!("[obuntu-mac-aot] symbol {name:?}: {}", if m.is_none() { "no picture for it".into() } else { format!("shown as {rest:?}") });
        }
    }
    let m = m.map(Arc::new);
    cache.lock().unwrap().insert(key, m.clone());
    m
}
/// The picture of a symbol in one colour, a dot for every four bytes.
pub fn picture(name: &str, px: usize, [r, g, b, a]: [f32; 4]) -> Option<Vec<u8>> {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Some(mask(name, px)?.iter().flat_map(|&m| [byte(r), byte(g), byte(b), (f32::from(m) * a.clamp(0.0, 1.0)).round() as u8]).collect())
}

/// A character standing in for a symbol inside text (`Text(Image(systemName:))`).
pub fn symbol_text(symbol: &str) -> String {
    let plain = symbol.trim_end_matches(".fill").trim_end_matches(".circle").trim_end_matches(".square");
    const MORE: &[(&str, &str)] = &[("checkmark", "✓"), ("xmark", "✕"), ("plus", "+"), ("minus", "−"), ("chevron.right", "›"), ("chevron.left", "‹"), ("chevron.down", "⌄"), ("star", "★"), ("heart", "♥"), ("info", "ⓘ"), ("exclamationmark.triangle", "⚠"), ("ellipsis", "…")];
    MORE.iter().chain(SIGNS).find(|(n, _)| *n == plain).map_or(String::new(), |(_, t)| (*t).to_owned())
}

// ---------------------------------------------------------------- NSImage

/// Pictures are kept with this many dots to a point.
const DENSITY: f64 = 2.0;
/// The side of a symbol next to text of a size.
fn side_for(points: f64) -> f64 {
    (points * 1.23).round().max(1.0)
}
fn image_of(rgba: Vec<u8>, px: usize, side: f64) -> Id {
    let i = send(class("NSImage"), "alloc", &[]);
    objc_autorelease(init_image_from_rgba(i, px as u32, px as u32, rgba, CGSize { width: side, height: side }))
}
fn symbol_image(name: &str, points: f64, tint: Option<[f32; 4]>) -> Id {
    let side = side_for(points);
    let px = (side * DENSITY) as usize;
    let Some(rgba) = picture(name, px, tint.unwrap_or([0.0, 0.0, 0.0, 1.0])) else { return NIL };
    let i = image_of(rgba, px, side);
    send(i, "setTemplate:", &[tint.is_none() as usize]);
    props::store(i, "symbolName", Kind::Copy, text(name) as u64);
    i
}
/// One of the images every Mac has, by the name `imageNamed:` is given.
pub(crate) fn system_image(name: &str) -> Id {
    let Some(short) = name.strip_prefix("NSImageName").or_else(|| name.strip_prefix("NS")) else { return NIL };
    const SIDE: f64 = 16.0;
    let px = (SIDE * DENSITY) as usize;
    if let Some((_, [r, g, b])) = LIGHTS.iter().find(|(n, _)| *n == short) {
        let m = framed(None, 0, Frame::Circle, true, px);
        return image_of(m.into_iter().flat_map(|a| [*r, *g, *b, a]).collect(), px, SIDE);
    }
    let Some((_, art)) = SYSTEM_IMAGES.iter().find(|(n, _)| *n == short) else { return NIL };
    // The large pictures (folders, the computer) are the desktop's coloured ones where it has them.
    if !short.ends_with("Template") {
        let file = icon_dirs().iter().flat_map(|d| ["places", "devices", "status", "mimetypes"].map(|k| d.join("scalable").join(k).join(format!("{art}.svg")))).find(|p| p.is_file());
        if let Some(bytes) = file.and_then(|f| std::fs::read(f).ok()) {
            const LARGE: f64 = 32.0;
            let natural = obuntu_bridge_assets::vector::render(&bytes, 1.0).map_or(0, |a| a.width.max(a.height));
            if let Some(a) = (natural > 0).then(|| obuntu_bridge_assets::vector::render(&bytes, LARGE * 4.0 / f64::from(natural))).flatten() {
                let i = send(class("NSImage"), "alloc", &[]);
                return objc_autorelease(init_image_from_rgba(i, a.width, a.height, a.rgba, CGSize { width: LARGE, height: LARGE }));
            }
        }
    }
    let Some(m) = icon(art, px) else { return NIL };
    let i = image_of(m.into_iter().flat_map(|a| [0, 0, 0, a]).collect(), px, SIDE);
    send(i, "setTemplate:", &[1]);
    i
}

/// Text of the usual size, which a symbol goes with unless it is told otherwise.
const USUAL: f64 = 13.0;
extern "C-unwind" fn with_symbol(_: Id, _: Sel, name: Id, described: Id) -> Id {
    let i = string(name).map_or(NIL, |n| symbol_image(&n, USUAL, None));
    if !i.is_null() {
        props::store(i, "accessibilityDescription", Kind::Copy, described as u64);
    }
    i
}
extern "C-unwind" fn with_symbol_value(this: Id, sel: Sel, name: Id, _value: f64, described: Id) -> Id {
    with_symbol(this, sel, name, described)
}

// ---------------------------------------------------------------- NSImageSymbolConfiguration

/// What a configuration says; what it leaves out is as it was.
#[derive(Default, Clone)]
struct Look {
    points: Option<f64>,
    scale: Option<usize>,
    weight: Option<f64>,
    colors: Vec<Held>,
    many: bool,
}
const LOOK: &str = "NSImageSymbolConfiguration";
fn look(l: Look) -> Id {
    make(class(LOOK), l)
}
extern "C-unwind" fn sized(_: Id, _: Sel, points: f64, weight: f64) -> Id {
    look(Look { points: Some(points), weight: Some(weight), ..Look::default() })
}
extern "C-unwind" fn sized_scaled(_: Id, _: Sel, points: f64, weight: f64, scale: usize) -> Id {
    look(Look { points: Some(points), weight: Some(weight), scale: Some(scale), ..Look::default() })
}
fn style_points(style: Id) -> f64 {
    let f = send(class("NSFont"), "preferredFontForTextStyle:options:", &[style as usize, 0]);
    let p = asks_real(f, "pointSize");
    if p > 0.0 { p } else { USUAL }
}
extern "C-unwind" fn styled(_: Id, _: Sel, style: Id) -> Id {
    look(Look { points: Some(style_points(style)), ..Look::default() })
}
extern "C-unwind" fn styled_scaled(_: Id, _: Sel, style: Id, scale: usize) -> Id {
    look(Look { points: Some(style_points(style)), scale: Some(scale), ..Look::default() })
}
extern "C-unwind" fn scaled(_: Id, _: Sel, scale: usize) -> Id {
    look(Look { scale: Some(scale), ..Look::default() })
}
extern "C-unwind" fn one_color(_: Id, _: Sel, c: Id) -> Id {
    look(Look { colors: vec![Held::new(c)], ..Look::default() })
}
extern "C-unwind" fn palette(_: Id, _: Sel, colors: Id) -> Id {
    look(Look { colors: list(colors).into_iter().map(Held::new).collect(), ..Look::default() })
}
extern "C-unwind" fn plain(_: Id, _: Sel) -> Id {
    look(Look::default())
}
extern "C-unwind" fn many(_: Id, _: Sel) -> Id {
    look(Look { many: true, ..Look::default() })
}
/// This one with what another says laid over it.
extern "C-unwind" fn applied(this: Id, _: Sel, other: Id) -> Id {
    if other.is_null() {
        return this;
    }
    let (mut a, b) = (with::<Look, _>(this, |l| l.clone()), with::<Look, _>(other, |l| l.clone()));
    (a.points, a.scale, a.weight) = (b.points.or(a.points), b.scale.or(a.scale), b.weight.or(a.weight));
    if !b.colors.is_empty() {
        a.colors = b.colors;
    }
    a.many |= b.many;
    look(a)
}
extern "C-unwind" fn copy_look(this: Id, _: Sel, _: usize) -> Id {
    obuntu_abi_objc::dispatch::objc_retain(this)
}
extern "C-unwind" fn configured(this: Id, _: Sel, c: Id) -> Id {
    let Some(name) = string(props::load(this, "symbolName") as Id) else { return NIL };
    if c.is_null() {
        return this;
    }
    let before = props::load(this, "symbolConfiguration") as Id;
    let c = if before.is_null() { c } else { applied(before, std::ptr::null(), c) };
    let l = with::<Look, _>(c, |l| l.clone());
    const SMALL: usize = 1;
    const LARGE: usize = 3;
    let by = match l.scale {
        Some(SMALL) => 0.8,
        Some(LARGE) => 1.28,
        _ => 1.0,
    };
    // Every layer of a symbol here is in one colour: the first.
    let i = symbol_image(&name, l.points.unwrap_or(USUAL) * by, l.colors.first().map(|c| crate::drawing::colour(c.get())));
    props::store(i, "symbolConfiguration", Kind::Strong, c as u64);
    props::store(i, "accessibilityDescription", Kind::Copy, props::load(this, "accessibilityDescription"));
    if !image_is_template(this as usize) && l.colors.is_empty() {
        send(i, "setTemplate:", &[0]);
    }
    i
}
extern "C-unwind" fn configuration(this: Id, _: Sel) -> Id {
    let c = props::load(this, "symbolConfiguration") as Id;
    if c.is_null() { look(Look::default()) } else { c }
}

pub(crate) fn register() {
    let i = class("NSImage");
    props::property(i as *mut _, "accessibilityDescription", Kind::Copy, None, 0);
    class_methods(i, &[
        ("imageWithSystemSymbolName:accessibilityDescription:", with_symbol as P),
        ("imageWithSystemSymbolName:variableValue:accessibilityDescription:", with_symbol_value as P),
    ]);
    methods(i, &[("imageWithSymbolConfiguration:", configured as P), ("symbolConfiguration", configuration as P)]);
    let c = define::<Look>(LOOK, "NSObject");
    class_methods(c, &[
        ("configurationWithPointSize:weight:", sized as P),
        ("configurationWithPointSize:weight:scale:", sized_scaled as P),
        ("configurationWithTextStyle:", styled as P),
        ("configurationWithTextStyle:scale:", styled_scaled as P),
        ("configurationWithScale:", scaled as P),
        ("configurationWithHierarchicalColor:", one_color as P),
        ("configurationWithPaletteColors:", palette as P),
        ("configurationPreferringMonochrome", plain as P),
        ("configurationPreferringHierarchical", plain as P),
        ("configurationPreferringMulticolor", many as P),
    ]);
    methods(c, &[("configurationByApplyingConfiguration:", applied as P), ("copyWithZone:", copy_look as P)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ink(m: &[u8]) -> usize {
        m.iter().map(|&a| a as usize).sum::<usize>() / 255
    }

    #[test]
    fn symbols_have_pictures() {
        crate::init_appkit_classes();
        let plain = mask("circle", 64).unwrap();
        let solid = mask("circle.fill", 64).unwrap();
        assert!(ink(&solid) > 2 * ink(&plain));
        let number = mask("4.circle.fill", 64).unwrap();
        assert!(ink(&number) < ink(&solid) && ink(&number) > ink(&solid) / 2, "the number is cut out");
        assert!(mask("there.is.no.such.symbol", 32).is_none());
    }

    #[test]
    fn a_configuration_sizes_and_colours_a_symbol() {
        crate::init_appkit_classes();
        let i = send(class("NSImage"), "imageWithSystemSymbolName:accessibilityDescription:", &[text("circle.fill") as usize, text("dot") as usize]);
        assert!(image_is_template(i as usize));
        assert_eq!(crate::image::image_bitmap(i as usize).unwrap().0, (16.0, 16.0));
        let red = send(class("NSColor"), "redColor", &[]);
        let c = send(send(class(LOOK), "configurationWithHierarchicalColor:", &[red as usize]), "configurationByApplyingConfiguration:", &[send(class(LOOK), "configurationWithScale:", &[3]) as usize]);
        let j = send(i, "imageWithSymbolConfiguration:", &[c as usize]);
        assert!(!image_is_template(j as usize));
        let ((w, _), art) = crate::image::image_bitmap(j as usize).unwrap();
        assert_eq!(w, 20.0);
        let art = unsafe { &*(art as *const obuntu_bridge_cg::CGImage) };
        let middle = ((art.height / 2 * art.width + art.width / 2) * 4) as usize;
        assert!(art.rgba[middle] > 200 && art.rgba[middle + 3] == 255);
        assert_eq!(string(send(j, "accessibilityDescription", &[])).as_deref(), Some("dot"));
    }
}
