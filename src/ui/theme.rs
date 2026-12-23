//! The look shared by every view.

use rune::{Color, El, Family, Icon, TextStyle, col, icon, text};
use rune_kit::Kit;

use crate::models::Theme;
use crate::services::logs::Level;

pub static PAPER_MONO: &[u8] = include_bytes!("../../resources/fonts/paper-mono/PaperMono.ttf");

/// The families for prose and for code.
pub const FAMILIES: (&str, &str) = ("Inter", "Paper Mono");

/// Code, logs and anything else that's read character by character.
pub const CODE: TextStyle = TextStyle::new(13.0, 400.0).family(Family::Mono).lh(20.0);
pub const CODE_SMALL: TextStyle = TextStyle::new(12.0, 400.0).family(Family::Mono).lh(18.0);

pub fn kit(theme: Theme, system_dark: bool) -> Kit {
    Kit::neutral(match theme {
        Theme::Dark => true,
        Theme::Light => false,
        Theme::System => system_dark,
    })
}

pub fn scheme(theme: Theme) -> rune::ColorScheme {
    match theme {
        Theme::Dark => rune::ColorScheme::Dark,
        Theme::Light => rune::ColorScheme::Light,
        Theme::System => rune::ColorScheme::System,
    }
}

pub fn muted(k: &Kit, content: impl Into<String>) -> El {
    text(content.into()).font(k.ty.small).color(k.c.text_muted)
}

/// A view with nothing to show yet: what's missing, and what to do about it.
pub fn blank(
    k: &Kit,
    glyph: &'static Icon,
    title: &str,
    hint: &str,
    actions: impl IntoIterator<Item = El>,
) -> El {
    let actions = actions
        .into_iter()
        .fold(rune::row().gap(8.0).mt(8.0), El::child);

    col()
        .w_full()
        .grow(1.0)
        .center()
        .padding(24.0)
        .gap(6.0)
        .child(icon(glyph, 20.0).color(k.c.icon_faint))
        .child(
            text(title.to_owned())
                .font(k.ty.ui_medium)
                .color(k.c.text_base),
        )
        .child(
            text(hint.to_owned())
                .font(k.ty.small)
                .color(k.c.text_muted)
                .max_w(380.0)
                .align(rune::Align::Center)
                .wrap(),
        )
        .child(actions)
}

pub fn level_color(k: &Kit, level: Level) -> Color {
    match level {
        Level::Trace | Level::Debug => k.c.text_faint,
        Level::Info | Level::Notice => k.c.info.fg,
        Level::Warning => k.c.warning.fg,
        Level::Error | Level::Critical | Level::Alert | Level::Emergency => k.c.danger.fg,
    }
}

pub fn language_badge(language: crate::models::Language) -> El {
    // A letterform stands in for each language's logo, which are trademarks...
    let (letters, hue) = match language {
        crate::models::Language::Php => ("php", 285.0),
        crate::models::Language::Rust => ("rs", 45.0),
        crate::models::Language::Go => ("go", 215.0),
    };

    rune::row()
        .size(22.0, 16.0)
        .radius(4.0)
        .center()
        .fill(rune::oklch(0.55, 0.11, hue))
        .child(
            text(letters)
                .font(TextStyle::new(9.5, 600.0).family(Family::Mono))
                .color(Color::WHITE)
                .a11y_hidden(),
        )
}
