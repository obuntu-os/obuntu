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
    pub font: SharedString,
    pub mono: SharedString,
}

fn c(v: u32) -> Hsla {
    rgb(v).into()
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
        self.fg.opacity(0.09)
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
            .rounded(px(6.))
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
        let fg = self.fg;
        self.button_with_hover(id, label, fg).bg(fg.opacity(0.92)).text_color(self.bg).border_color(fg)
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
