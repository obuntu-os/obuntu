//! SF Symbols names mapped to the desktop's icon theme (freedesktop icon naming), so
//! `Image(systemName:)` shows the icons every other Obuntu app uses.

/// Freedesktop icon names for a symbol, best match first.
pub fn icon_names(symbol: &str) -> Vec<String> {
    let base = symbol.trim_end_matches(".fill").trim_end_matches(".circle").trim_end_matches(".square");
    let mapped: &[&str] = match base {
        "xmark" => &["window-close-symbolic", "process-stop-symbolic"],
        "checkmark" => &["object-select-symbolic", "emblem-ok-symbolic"],
        "plus" => &["list-add-symbolic"],
        "minus" => &["list-remove-symbolic"],
        "magnifyingglass" => &["system-search-symbolic", "edit-find-symbolic"],
        "gear" | "gearshape" => &["preferences-system-symbolic", "emblem-system-symbolic"],
        "trash" => &["user-trash-symbolic"],
        "folder" => &["folder-symbolic"],
        "doc" | "doc.text" => &["text-x-generic-symbolic"],
        "square.and.arrow.up" => &["document-send-symbolic", "emblem-shared-symbolic"],
        "square.and.arrow.down" => &["document-save-symbolic"],
        "arrow.clockwise" => &["view-refresh-symbolic"],
        "chevron.right" => &["go-next-symbolic"],
        "chevron.left" => &["go-previous-symbolic"],
        "chevron.down" => &["pan-down-symbolic", "go-down-symbolic"],
        "chevron.up" => &["pan-up-symbolic", "go-up-symbolic"],
        "arrow.up" => &["go-up-symbolic"],
        "arrow.down" => &["go-down-symbolic"],
        "info" => &["dialog-information-symbolic"],
        "exclamationmark.triangle" => &["dialog-warning-symbolic"],
        "questionmark" => &["help-about-symbolic"],
        "person" | "person.crop" => &["avatar-default-symbolic", "system-users-symbolic"],
        "ellipsis" => &["view-more-symbolic"],
        "star" => &["starred-symbolic"],
        "heart" => &["emblem-favorite-symbolic"],
        "lock" => &["changes-prevent-symbolic", "system-lock-screen-symbolic"],
        "eye" => &["view-reveal-symbolic"],
        "eye.slash" => &["view-conceal-symbolic"],
        "pencil" => &["document-edit-symbolic"],
        "paperplane" => &["mail-send-symbolic"],
        "mic" => &["audio-input-microphone-symbolic"],
        "speaker.wave.2" => &["audio-volume-high-symbolic"],
        "photo" => &["image-x-generic-symbolic"],
        "link" => &["insert-link-symbolic"],
        "globe" => &["web-browser-symbolic"],
        "sidebar.left" => &["sidebar-show-symbolic"],
        "square.and.pencil" => &["document-new-symbolic"],
        "doc.on.doc" => &["edit-copy-symbolic"],
        "clock" => &["preferences-system-time-symbolic"],
        "bell" => &["preferences-system-notifications-symbolic"],
        "cloud" => &["weather-overcast-symbolic"],
        "wifi" => &["network-wireless-symbolic"],
        "bolt" => &["thunderbolt-symbolic"],
        _ => &[],
    };
    let mut names: Vec<String> = mapped.iter().map(|s| (*s).to_owned()).collect();
    names.push(format!("{}-symbolic", base.replace('.', "-")));
    names
}

/// A character standing in for a symbol inside text (`Text(Image(systemName:))`).
pub fn symbol_text(symbol: &str) -> String {
    match symbol.trim_end_matches(".fill").trim_end_matches(".circle") {
        "checkmark" => "✓",
        "xmark" => "✕",
        "plus" => "+",
        "minus" => "−",
        "chevron.right" => "›",
        "chevron.left" => "‹",
        "chevron.down" => "⌄",
        "arrow.right" => "→",
        "arrow.left" => "←",
        "arrow.up" => "↑",
        "arrow.down" => "↓",
        "star" => "★",
        "heart" => "♥",
        "info" => "ⓘ",
        "exclamationmark.triangle" => "⚠",
        "ellipsis" => "…",
        "command" => "⌘",
        "return" => "↩",
        _ => "",
    }
    .to_owned()
}
