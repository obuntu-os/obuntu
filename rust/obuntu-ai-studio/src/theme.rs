//! Obuntu palette -> GPUI colours, plus the small set of styled building
//! blocks (buttons, chips, dots) shared by every part of the window.

use gpui::{div, prelude::*, px, rgb, Div, ElementId, Hsla, SharedString, Stateful};
use obuntu_ai_core::theme::Palette;
use obuntu_ai_core::StatusClass;

#[derive(Clone)]
pub struct Theme {
    pub bg: Hsla,
    pub surface: Hsla,
    pub fg: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    pub border: Hsla,
    pub red: Hsla,
    pub green: Hsla,
    pub yellow: Hsla,
    pub is_dark: bool,
    pub bg_hex: String,
    pub surface_hex: String,
    pub fg_hex: String,
    pub border_hex: String,
    pub accent_hex: String,
    pub font: SharedString,
    pub mono: SharedString,
}

fn c(v: u32) -> Hsla {
    rgb(v).into()
}

fn hex(v: u32) -> String {
    format!("#{:06x}", v & 0x00ff_ffff)
}

fn is_dark_rgb(v: u32) -> bool {
    let r = ((v >> 16) & 0xff) as f32 / 255.0;
    let g = ((v >> 8) & 0xff) as f32 / 255.0;
    let b = (v & 0xff) as f32 / 255.0;
    (0.2126 * r + 0.7152 * g + 0.0722 * b) < 0.5
}

impl Theme {
    pub fn from_palette(p: &Palette, have_font: impl Fn(&str) -> bool) -> Self {
        let pick = |want: &str, fallbacks: &[&str]| -> SharedString {
            std::iter::once(want)
                .chain(fallbacks.iter().copied())
                .find(|f| have_font(f))
                .unwrap_or(want)
                .to_string()
                .into()
        };
        Theme {
            bg: c(p.bg),
            surface: c(p.surface),
            fg: c(p.fg),
            muted: c(p.muted),
            accent: c(p.accent),
            border: c(p.border),
            red: c(p.red),
            green: c(p.green),
            yellow: c(p.yellow),
            is_dark: is_dark_rgb(p.bg),
            bg_hex: hex(p.bg),
            surface_hex: hex(p.surface),
            fg_hex: hex(p.fg),
            border_hex: hex(p.border),
            accent_hex: hex(p.accent),
            font: pick(&p.font, &["Inter", "Noto Sans", "DejaVu Sans", "Liberation Sans"]),
            mono: pick(&p.mono, &["JetBrains Mono", "JetBrainsMono Nerd Font", "Noto Sans Mono", "DejaVu Sans Mono"]),
        }
    }

    pub fn status(&self, s: StatusClass) -> Hsla {
        match s {
            StatusClass::Working => self.accent,
            StatusClass::NeedsYou => self.yellow,
            StatusClass::Done => self.green,
            StatusClass::Failed => self.red,
            StatusClass::Idle => self.muted.opacity(0.6),
            StatusClass::Waiting => self.yellow.opacity(0.55),
        }
    }

    pub fn hover(&self) -> Hsla {
        self.fg.opacity(0.06)
    }

    pub fn selected(&self) -> Hsla {
        self.accent.opacity(if self.is_dark { 0.16 } else { 0.12 })
    }

    pub fn user_bubble_bg(&self) -> Hsla {
        self.accent.opacity(if self.is_dark { 0.19 } else { 0.13 })
    }

    pub fn user_bubble_border(&self) -> Hsla {
        self.accent.opacity(if self.is_dark { 0.36 } else { 0.28 })
    }

    /// Thin bordered button; keyboard focus shows an accent ring.
    pub fn button(&self, id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
        self.button_with_hover(id, label, self.hover())
    }

    fn button_with_hover(&self, id: impl Into<ElementId>, label: impl Into<SharedString>, hover: Hsla) -> Stateful<Div> {
        div()
            .id(id)
            .tab_index(0)
            .flex()
            .items_center()
            .gap_1()
            .h(px(26.))
            .px(px(10.))
            .rounded(px(7.))
            .border_1()
            .border_color(self.border)
            .text_size(px(12.))
            .text_color(self.fg)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .focus_visible({
                let a = self.accent;
                move |s| s.border_color(a)
            })
            .child(label.into())
    }

    /// Button with no border until hovered/focused (header and row actions).
    pub fn ghost(&self, id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
        self.button(id, label).border_color(gpui::transparent_black())
    }

    pub fn primary(&self, id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
        let accent = self.accent;
        let text_col: Hsla = if is_dark_rgb(u32::from_str_radix(self.accent_hex.trim_start_matches('#'), 16).unwrap_or(0x3b6dff)) {
            rgb(0xffffff).into()
        } else {
            rgb(0x0b0e14).into()
        };
        self.button_with_hover(id, label, accent.opacity(0.88))
            .bg(accent)
            .text_color(text_col)
            .border_color(accent)
    }

    pub fn mini_action(&self, id: impl Into<ElementId>, label: impl Into<SharedString>, active: bool) -> Stateful<Div> {
        let hover = self.hover();
        let active_bg = self.accent.opacity(0.18);
        let active_border = self.accent.opacity(0.45);
        div()
            .id(id)
            .tab_index(0)
            .flex()
            .items_center()
            .h(px(22.))
            .px(px(8.))
            .rounded(px(5.))
            .border_1()
            .border_color(if active { active_border } else { gpui::transparent_black() })
            .when(active, |d| d.bg(active_bg))
            .text_size(px(11.))
            .text_color(if active { self.fg } else { self.muted })
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .child(label.into())
    }

    pub fn dot(&self, color: Hsla) -> Div {
        div().flex_none().size(px(7.)).rounded_full().bg(color)
    }

    /// Small key hint ("Ctrl+K").
    pub fn kbd(&self, keys: &'static str) -> Div {
        div()
            .px(px(4.))
            .rounded(px(3.))
            .border_1()
            .border_color(self.border)
            .text_size(px(10.))
            .text_color(self.muted)
            .font_family(self.mono.clone())
            .child(keys)
    }
}
