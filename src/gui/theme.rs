//! Every colour of the window. All of them are greys: what something means is said by its shape and in words, never by a colour.
//! Read them while drawing, as the person can change between dark and light at any time.

use crate::home::{Home, private};
use anyhow::Result;
use gpui_kit::{
    App, BoxShadow, Hsla, WindowAppearance, black,
    component::{Theme as Kit, ThemeMode},
    px, rgba,
};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};

pub const TEXT: &str = "Hanken Grotesk";
pub const MONO: &str = "Geist Mono";

static FACES: [&[u8]; 5] = [
    include_bytes!("fonts/HankenGrotesk-Regular.ttf"),
    include_bytes!("fonts/HankenGrotesk-Medium.ttf"),
    include_bytes!("fonts/GeistMono-Regular.ttf"),
    include_bytes!("fonts/GeistMono-Bold.ttf"),
    include_bytes!("fonts/GeistMono-Italic.ttf"),
];

static DARK: AtomicBool = AtomicBool::new(true);
/// Whether programs in the terminal keep their own colours.
static COLORED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shade {
    #[default]
    Dark,
    Light,
    System,
}

impl Shade {
    pub const ALL: [Shade; 3] = [Shade::Dark, Shade::Light, Shade::System];

    pub fn name(self) -> &'static str {
        match self {
            Shade::Dark => "Dark",
            Shade::Light => "Light",
            Shade::System => "As the system",
        }
    }
}

/// What the person chose for this window. Kept beside Kinwire's own files, as it is about this computer only.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub shade: Shade,
    /// Red, green and the rest in sessions. Off, they are greys like everything else.
    pub colored: bool,
}

impl Look {
    pub fn load(home: &Home) -> Self {
        let text = std::fs::read_to_string(home.path().join("window.json")).unwrap_or_default();
        serde_json::from_str(&text).unwrap_or_default()
    }

    pub fn save(&self, home: &Home) -> Result<()> {
        let mut file = private().create(true).truncate(true).write(true).open(home.path().join("window.json"))?;
        Ok(file.write_all(&serde_json::to_vec(self)?)?)
    }

    pub fn show(&self, cx: &mut App) {
        let dark = match self.shade {
            Shade::Dark => true,
            Shade::Light => false,
            Shade::System => matches!(cx.window_appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark),
        };
        DARK.store(dark, Ordering::Relaxed);
        COLORED.store(self.colored, Ordering::Relaxed);
        paint_kit(cx);
        cx.refresh_windows();
    }
}

pub fn is_dark() -> bool {
    DARK.load(Ordering::Relaxed)
}

pub fn is_colored() -> bool {
    COLORED.load(Ordering::Relaxed)
}

macro_rules! greys {
    ($($(#[$doc:meta])* $name:ident: $dark:literal, $light:literal;)*) => {
        $($(#[$doc])* pub fn $name() -> Hsla { rgba(if is_dark() { $dark } else { $light }).into() })*

        #[cfg(test)]
        const GREYS: &[(&str, u32, u32)] = &[$((stringify!($name), $dark, $light),)*];
    };
}

greys! {
    /// The page.
    bg: 0x151515ff, 0xffffffff;
    /// The sidebar, a step below the page.
    sidebar: 0x0e0e0eff, 0xf4f4f4ff;
    /// The one raised surface: fields and what stands on the page.
    raised: 0x1f1f1fff, 0xf4f4f4ff;
    /// What stands in front of everything: dialogs, menus, notices.
    floating: 0x222222ff, 0xffffffff;
    hover: 0xffffff0f, 0x0000000a;
    selected: 0xffffff1c, 0x00000014;
    line: 0xffffff1f, 0x00000021;
    text: 0xedededff, 0x1a1a1aff;
    /// Everything that supports the text. There is no third text colour.
    muted: 0xa6a6a6ff, 0x616161ff;
    /// Behind `on_fill`: the one primary button on a screen.
    fill: 0xedededff, 0x1f1f1fff;
    fill_hover: 0xffffffff, 0x3d3d3dff;
    on_fill: 0x151515ff, 0xffffffff;
    selection: 0xffffff33, 0x00000029;
    clear: 0x00000000, 0x00000000;
}

/// Darkens what lies behind a dialog.
pub fn behind() -> Hsla {
    black().opacity(if is_dark() { 0.55 } else { 0.3 })
}

/// What everything that floats throws on the page: a thin one close to it, and a wide one further down.
pub fn shadow() -> Vec<BoxShadow> {
    let ink = if is_dark() { [0.5, 0.5] } else { [0.08, 0.14] };
    let layer = |down: f32, blur: f32, spread: f32, ink: f32| {
        BoxShadow::new(px(0.0), px(down), black().opacity(ink)).blur_radius(px(blur)).spread_radius(px(spread))
    };
    vec![layer(1.0, 3.0, 0.0, ink[0]), layer(18.0, 48.0, -6.0, ink[1])]
}

pub fn init(cx: &mut App) {
    let faces = FACES.iter().map(|face| Cow::Borrowed(*face)).collect();
    if let Err(error) = cx.text_system().add_fonts(faces) {
        eprintln!("kinwire: the fonts could not be loaded: {error:#}");
    }
}

/// Gives the parts of the kit the same greys, also those that are red or green there.
fn paint_kit(cx: &mut App) {
    Kit::change(if is_dark() { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
    Kit::update(cx, |theme| {
        theme.font_family = TEXT.into();
        theme.mono_font_family = MONO.into();
        theme.font_size = px(16.0);
        theme.mono_font_size = px(13.0);
        theme.radius = px(8.0);
        theme.radius_lg = px(12.0);
        theme.focus_ring = false;
        let c = &mut theme.colors;
        (c.background, c.foreground) = (bg(), text());
        (c.muted, c.muted_foreground) = (raised(), muted());
        (c.border, c.input, c.window_border) = (line(), line(), line());
        (c.ring, c.caret, c.selection) = (muted(), text(), selection());
        (c.accent, c.accent_foreground) = (selected(), text());
        (c.primary, c.primary_foreground) = (fill(), on_fill());
        (c.primary_hover, c.primary_active) = (fill_hover(), fill_hover());
        (c.button_primary, c.button_primary_foreground) = (fill(), on_fill());
        (c.button_primary_hover, c.button_primary_active) = (fill_hover(), fill_hover());
        (c.secondary, c.secondary_foreground) = (raised(), text());
        (c.secondary_hover, c.secondary_active) = (selected(), selected());
        (c.button, c.button_foreground) = (raised(), text());
        (c.button_hover, c.button_active) = (selected(), selected());
        (c.button_secondary, c.button_secondary_foreground) = (raised(), text());
        (c.button_secondary_hover, c.button_secondary_active) = (selected(), selected());
        (c.popover, c.popover_foreground) = (floating(), text());
        (c.link, c.link_hover, c.link_active) = (text(), text(), text());
        (c.list, c.list_hover, c.list_active) = (bg(), hover(), selected());
        (c.table, c.table_even, c.table_hover, c.table_active) = (bg(), bg(), hover(), selected());
        (c.table_head, c.table_head_foreground, c.table_row_border) = (bg(), muted(), line());
        (c.success, c.warning, c.danger, c.info) = (text(), text(), text(), text());
        (c.success_foreground, c.warning_foreground) = (on_fill(), on_fill());
        (c.danger_foreground, c.info_foreground) = (on_fill(), on_fill());
        (c.switch, c.switch_thumb) = (line(), if is_dark() { text() } else { floating() });
        (c.scrollbar, c.scrollbar_thumb, c.scrollbar_thumb_hover) = (clear(), line(), selection());
        (c.overlay, c.title_bar, c.title_bar_border) = (behind(), bg(), bg());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn over(color: u32, ground: u32) -> f64 {
        let part = (color & 0xff) as f64 / 255.0;
        let channel = |c: u32| (c >> 8 & 0xff) as f64 / 255.0;
        channel(color) * part + channel(ground) * (1.0 - part)
    }

    fn contrast(a: f64, b: f64) -> f64 {
        let light = |c: f64| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
        let (a, b) = (light(a) + 0.05, light(b) + 0.05);
        a.max(b) / a.min(b)
    }

    #[test]
    fn there_is_no_colour() {
        for (name, dark, light) in GREYS {
            for color in [dark, light] {
                assert!(color >> 24 == color >> 16 & 0xff && color >> 24 == color >> 8 & 0xff, "{name} is not a grey");
            }
        }
    }

    #[test]
    fn everything_can_be_read() {
        let get = |name: &str, dark: bool| {
            let (_, d, l) = GREYS.iter().find(|(n, ..)| *n == name).unwrap();
            if dark { *d } else { *l }
        };
        for dark in [true, false] {
            for ground in ["bg", "sidebar", "raised", "floating"] {
                let ground = get(ground, dark);
                for behind in ["clear", "hover", "selected"] {
                    let behind = over(get(behind, dark), ground);
                    for words in ["text", "muted"] {
                        let found = contrast(over(get(words, dark), ground), behind);
                        assert!(found >= 4.5, "{words} on {ground:x}, dark {dark}: {found:.2}");
                    }
                }
            }
            assert!(contrast(over(get("on_fill", dark), 0), over(get("fill", dark), 0)) >= 7.0);
        }
    }
}
