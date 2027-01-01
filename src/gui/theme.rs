//! Every colour of the window. All grounds and words are greys. Only code and the few signs that say how something stands have a
//! colour, which adds to their shape and their word and never stands for them. The person can turn that off as well.
//! Read them while drawing, as the person can change between dark and light at any time.

use super::code::Part;
use super::notices::Tells;
use super::talk::Mode;
use crate::home::{Home, private};
use anyhow::Result;
use gpui_kit::{
    App, Background, BoxShadow, Hsla, Pixels, WindowAppearance, WindowBackgroundAppearance, black,
    component::{Theme as Kit, ThemeMode, highlighter::HighlightTheme},
    linear_color_stop, linear_gradient, px, rgba, white,
};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::io::Write;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};

pub const TEXT: &str = "Hanken Grotesk";
pub const MONO: &str = "Geist Mono";

/// Without signs drawn as one, which would hide the spaces in code around an arrow, for example.
pub fn plain_letters() -> gpui_kit::FontFeatures {
    gpui_kit::FontFeatures(std::sync::Arc::new(vec![("calt".into(), 0), ("liga".into(), 0)]))
}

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
/// Whether code and signs have colours.
static COLOR: AtomicBool = AtomicBool::new(true);
/// Whether what lies behind the window shows through it.
static GLASS: AtomicBool = AtomicBool::new(false);
/// Only there does the system surely blur what is behind. Without that, nothing could be read.
pub const HAS_GLASS: bool = cfg!(target_os = "macos");

/// Something with a few choices, the first of which is the usual one.
pub trait Choice: Copy + PartialEq + Default + 'static {
    const ALL: &'static [Self];
    fn name(self) -> &'static str;
}

macro_rules! choices {
    ($($(#[$doc:meta])* $name:ident { $first:ident: $first_word:literal, $($one:ident: $word:literal),* $(,)? })*) => {
        $($(#[$doc])*
        #[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name {
            #[default]
            $first,
            $($one),*
        }

        impl Choice for $name {
            const ALL: &'static [Self] = &[$name::$first, $($name::$one),*];

            fn name(self) -> &'static str {
                match self {
                    $name::$first => $first_word,
                    $($name::$one => $word),*
                }
            }
        })*
    };
}

choices! {
    Shade { Dark: "Dark", Light: "Light", System: "As the system" }
    /// The colour of the main button and of switches that are on.
    Accent { Grey: "Grey", Blue: "Blue", Teal: "Teal", Green: "Green", Orange: "Orange", Pink: "Pink", Purple: "Purple" }
    /// How large something is written.
    Letters { Usual: "Usual", Small: "Small", Large: "Large", Larger: "Larger", Largest: "Largest" }
    Corners { Usual: "Usual", Sharp: "Sharp", Slight: "Slightly round", Round: "Very round" }
    /// How much room the lines of a list have.
    Lines { Usual: "Usual", Close: "Close together", Wide: "Far apart" }
    Column { Usual: "Usual", Narrow: "Narrow", Wide: "Wide", Full: "As wide as the window" }
    Motion { System: "As the system", Still: "None" }
    /// What costs are shown in.
    Money { Dollars: "Dollars", Euros: "Euros" }
    /// What is open at first.
    First { Last: "The last session", New: "A new session", Overview: "The overview" }
}

impl Money {
    pub fn sign(self) -> &'static str {
        match self {
            Money::Dollars => "$",
            Money::Euros => "€",
        }
    }
}

impl Letters {
    fn part(self) -> f32 {
        match self {
            Letters::Small => 0.92,
            Letters::Usual => 1.0,
            Letters::Large => 1.1,
            Letters::Larger => 1.2,
            Letters::Largest => 1.35,
        }
    }
}

/// A font by its name, or nothing for the one that Kinwire brings along. There are few and they stay, so that a look can be passed
/// around as easily as a number.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Face(pub Option<&'static str>);

impl Face {
    pub fn named(name: &str) -> Self {
        static KNOWN: RwLock<Vec<&'static str>> = RwLock::new(Vec::new());
        if name.is_empty() || name.len() > 100 {
            return Self(None);
        }
        let mut known = KNOWN.write().unwrap_or_else(|e| e.into_inner());
        if let Some(one) = known.iter().find(|k| **k == name) {
            return Self(Some(one));
        }
        let one: &'static str = Box::leak(name.to_string().into_boxed_str());
        known.push(one);
        Self(Some(one))
    }
}

impl Serialize for Face {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        self.0.unwrap_or_default().serialize(to)
    }
}

impl<'de> Deserialize<'de> for Face {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        Ok(Self::named(&String::deserialize(from)?))
    }
}

/// What the system calls its own font.
pub const SYSTEM: &str = ".SystemUIFont";
/// Fonts that are easy to read in lists and buttons. Only those that are there can be chosen.
const FOR_TEXT: [&str; 14] = [
    "Inter",
    "Helvetica Neue",
    "Avenir Next",
    "Atkinson Hyperlegible",
    "Atkinson Hyperlegible Next",
    "OpenDyslexic",
    "Verdana",
    "Georgia",
    "Charter",
    "New York",
    "Noto Sans",
    "Ubuntu",
    "Cantarell",
    "DejaVu Sans",
];

/// The fonts one can choose here, for text and for code.
pub fn faces(cx: &App) -> [Vec<String>; 2] {
    let mut all = cx.text_system().all_font_names();
    all.sort();
    all.dedup();
    let text = std::iter::once(SYSTEM).chain(FOR_TEXT.into_iter().filter(|f| all.iter().any(|a| a == f)));
    // Every letter of these is equally wide, which a terminal needs.
    let wide = ["Mono", "Code", "Menlo", "Monaco", "Consolas", "Courier", "Hack", "Iosevka"];
    // The one that is there anyway is the usual one.
    let fits = |name: &&String| wide.iter().any(|w| name.contains(w)) && *name != MONO && !name.starts_with('.');
    let code = all.iter().filter(fits).take(40).cloned().collect();
    [text.map(String::from).collect(), code]
}

/// What the person chose for this window. Kept beside Kinwire's own files, as it is about this computer only.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub shade: Shade,
    pub accent: Accent,
    /// Dark is black.
    pub black: bool,
    pub letters: Letters,
    pub code_letters: Letters,
    pub face: Face,
    pub code_face: Face,
    pub corners: Corners,
    pub lines: Lines,
    pub column: Column,
    pub motion: Motion,
    pub first: First,
    /// Enter sends a message. Otherwise it begins a new line, and Cmd or Ctrl with it sends.
    pub enter: bool,
    /// What a message used stands below it.
    pub tokens: bool,
    /// What was used in all stands on the overview, and in which money.
    pub total: bool,
    pub money: Money,
    /// Automations and earlier sessions in the sidebar.
    pub side_plans: bool,
    pub side_earlier: bool,
    /// Red, green and the rest in sessions. Off, they are greys like everything else.
    pub colored: bool,
    /// Code, and the signs for how something stands.
    pub color: bool,
    pub glass: bool,
    /// Commands and some of the thinking stay in sight once a turn is over.
    pub details: bool,
    /// Whether sessions can be followed from the Claude app.
    pub remote: bool,
    /// Whether agents may use the browser of this window.
    pub browser: bool,
    /// Whether agents may use apps of this computer, each with leave.
    pub computer: bool,
    /// Whether the use of computers is shown as graphs over time.
    pub graphs: bool,
    /// What sessions may do here that another computer of the person began.
    pub help_mode: Mode,
    pub tells: Tells,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            shade: Shade::default(),
            accent: Accent::default(),
            black: false,
            letters: Letters::default(),
            code_letters: Letters::default(),
            face: Face::default(),
            code_face: Face::default(),
            corners: Corners::default(),
            lines: Lines::default(),
            column: Column::default(),
            motion: Motion::default(),
            first: First::default(),
            enter: true,
            tokens: true,
            total: true,
            money: Money::default(),
            side_plans: true,
            side_earlier: true,
            colored: false,
            color: true,
            glass: true,
            details: true,
            remote: true,
            browser: true,
            computer: false,
            graphs: false,
            help_mode: Mode::default(),
            tells: Tells::default(),
        }
    }
}

/// Whether the person told the system that they want to see through less.
#[cfg(target_os = "macos")]
fn wants_solid() -> bool {
    let space = objc2_app_kit::NSWorkspace::sharedWorkspace();
    space.accessibilityDisplayShouldReduceTransparency() || space.accessibilityDisplayShouldIncreaseContrast()
}

/// The same for things that move.
#[cfg(target_os = "macos")]
fn wants_still() -> bool {
    objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

#[cfg(not(target_os = "macos"))]
fn wants_solid() -> bool {
    false
}

#[cfg(not(target_os = "macos"))]
fn wants_still() -> bool {
    false
}

/// Puts the icon in the Dock. The app has its own there, but a program that is started in a terminal has none.
#[cfg(target_os = "macos")]
pub fn show_icon() {
    use objc2::{AnyThread as _, MainThreadMarker};
    let Some(main) = MainThreadMarker::new() else { return };
    let data = objc2_foundation::NSData::with_bytes(include_bytes!("icon.png"));
    if let Some(image) = objc2_app_kit::NSImage::initWithData(objc2_app_kit::NSImage::alloc(), &data) {
        // SAFETY: this is the main thread, and the image is whole.
        unsafe { objc2_app_kit::NSApplication::sharedApplication(main).setApplicationIconImage(Some(&image)) };
    }
}

#[cfg(not(target_os = "macos"))]
pub fn show_icon() {}

/// What counts right now.
static LOOK: RwLock<Option<Look>> = RwLock::new(None);

pub fn look() -> Look {
    LOOK.read().unwrap_or_else(|e| e.into_inner()).unwrap_or_default()
}

/// A size of text, as large as the person wants it.
pub fn letters(size: f32) -> Pixels {
    px(size * look().letters.part())
}

pub fn code_size(size: f32) -> Pixels {
    px(size * look().code_letters.part())
}

/// How round something is that is this round usually.
pub fn corner(size: f32) -> Pixels {
    px(match look().corners {
        Corners::Sharp => 0.0,
        Corners::Slight => size * 0.45,
        Corners::Usual => size,
        Corners::Round => size * 1.5,
    })
}

/// How high a line of a list is that is this high usually.
pub fn high(size: f32) -> Pixels {
    let more = match look().lines {
        Lines::Close => -4.0,
        Lines::Usual => 0.0,
        Lines::Wide => 8.0,
    };
    letters(size + more).round()
}

/// How wide a conversation gets.
pub fn column() -> Pixels {
    match look().column {
        Column::Narrow => letters(620.0),
        Column::Usual => letters(760.0),
        Column::Wide => letters(1000.0),
        Column::Full => px(4000.0),
    }
}

pub fn face() -> &'static str {
    look().face.0.unwrap_or(TEXT)
}

pub fn mono() -> &'static str {
    look().code_face.0.unwrap_or(MONO)
}

impl Look {
    /// How everything looked at first. What the window does stays as it was chosen.
    pub fn plain(self) -> Self {
        let Self {
            details,
            remote,
            browser,
            computer,
            graphs,
            help_mode,
            tells,
            first,
            enter,
            tokens,
            total,
            money,
            side_plans,
            side_earlier,
            ..
        } = self;
        Self {
            details,
            remote,
            browser,
            computer,
            graphs,
            help_mode,
            tells,
            first,
            enter,
            tokens,
            total,
            money,
            side_plans,
            side_earlier,
            ..Self::default()
        }
    }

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
        COLOR.store(self.color, Ordering::Relaxed);
        GLASS.store(HAS_GLASS && self.glass && !wants_solid(), Ordering::Relaxed);
        *LOOK.write().unwrap_or_else(|e| e.into_inner()) = Some(*self);
        cx.set_reduce_motion(wants_still() || self.motion == Motion::Still);
        paint_kit(cx);
        // A window that is drawing right now cannot be reached before it is done.
        cx.defer(|cx| {
            for window in cx.windows() {
                let _ = window.update(cx, |_, window, _| window.set_background_appearance(ground()));
            }
        });
        cx.refresh_windows();
    }
}

pub fn is_dark() -> bool {
    DARK.load(Ordering::Relaxed)
}

pub fn is_glass() -> bool {
    GLASS.load(Ordering::Relaxed)
}

/// What the system does with what lies behind the window.
pub fn ground() -> WindowBackgroundAppearance {
    if is_glass() { WindowBackgroundAppearance::Blurred } else { WindowBackgroundAppearance::Opaque }
}

pub fn is_colored() -> bool {
    COLORED.load(Ordering::Relaxed)
}

macro_rules! greys {
    ($($(#[$doc:meta])* $name:ident: $dark:literal, $light:literal, $dark_glass:literal, $light_glass:literal;)*) => {
        $($(#[$doc])* pub fn $name() -> Hsla {
            rgba(match (is_glass(), is_dark()) {
                (false, true) => $dark,
                (false, false) => $light,
                (true, true) => $dark_glass,
                (true, false) => $light_glass,
            }).into()
        })*

        #[cfg(test)]
        const GREYS: &[(&str, [u32; 4])] = &[$((stringify!($name), [$dark, $light, $dark_glass, $light_glass]),)*];
    };
}

// Dark and light, and then both as glass. There the window is one tinted pane, and everything on it only adds a little light.
// What floats is solid, as the toolkit blurs what is behind the window, but not what is behind a part of it.
greys! {
    /// The page, and what it is for those who want it black.
    usual_bg: 0x151515ff, 0xffffffff, 0x141414cc, 0xf7f7f7cc;
    black_bg: 0x000000ff, 0xffffffff, 0x000000d9, 0xf7f7f7cc;
    /// The one raised surface: fields and what stands on the page.
    raised: 0x1f1f1fff, 0xf4f4f4ff, 0xffffff0b, 0xffffff73;
    /// Behind a terminal, where programs choose their own greys.
    well: 0x151515ff, 0xffffffff, 0x0000004d, 0xffffff80;
    /// What stands in front of everything: dialogs, menus, notices.
    floating: 0x222222ff, 0xffffffff, 0x282828ff, 0xfcfcfcff;
    hover: 0xffffff0f, 0x0000000a, 0xffffff0d, 0x00000009;
    selected: 0xffffff1c, 0x00000014, 0xffffff17, 0x00000012;
    line: 0xffffff1f, 0x00000021, 0xffffff29, 0x00000024;
    text: 0xedededff, 0x1a1a1aff, 0xfafafaff, 0x111111ff;
    /// Everything that supports the text. There is no third text colour.
    muted: 0xa6a6a6ff, 0x616161ff, 0xd6d6d6ff, 0x474747ff;
    /// Behind `on_fill`: the one primary button on a screen.
    grey_fill: 0xedededff, 0x1f1f1fff, 0xf5f5f5ff, 0x1a1a1aff;
    grey_fill_hover: 0xffffffff, 0x3d3d3dff, 0xffffffff, 0x3d3d3dff;
    on_fill: 0x151515ff, 0xffffffff, 0x151515ff, 0xffffffff;
    selection: 0xffffff33, 0x00000029, 0xffffff33, 0x00000029;
    clear: 0x00000000, 0x00000000, 0x00000000, 0x00000000;
}

/// The page.
pub fn bg() -> Hsla {
    if look().black { black_bg() } else { usual_bg() }
}

/// Dark and light. Words on it are dark on the first and white on the second.
fn accent(accent: Accent) -> Option<[u32; 2]> {
    Some(match accent {
        Accent::Grey => return None,
        Accent::Blue => [0x94c1f8ff, 0x17508fff],
        Accent::Teal => [0x86d3ceff, 0x125a56ff],
        Accent::Green => [0x8fd6a0ff, 0x1c5d30ff],
        Accent::Orange => [0xf0b585ff, 0x7d3e0aff],
        Accent::Pink => [0xf5a9cfff, 0x8f1f5cff],
        Accent::Purple => [0xd6aff8ff, 0x6c2ba8ff],
    })
}

/// Behind `on_fill`: the one primary button on a screen, and switches that are on.
pub fn fill() -> Hsla {
    let color = accent(look().accent).filter(|_| has_color());
    color.map_or_else(grey_fill, |c| rgba(c[usize::from(!is_dark())]).into())
}

pub fn fill_hover() -> Hsla {
    match look().accent != Accent::Grey && has_color() {
        true => fill().blend(if is_dark() { white().opacity(0.25) } else { black().opacity(0.15) }),
        false => grey_fill_hover(),
    }
}

pub fn has_color() -> bool {
    COLOR.load(Ordering::Relaxed)
}

/// Dark and light.
fn part(part: Part) -> [u32; 2] {
    match part {
        Part::Word => [0xd6aff8ff, 0x6c2ba8ff],
        Part::Comment => [0xbfbfbfff, 0x515151ff],
        Part::Text => [0xa5d694ff, 0x2d5a19ff],
        Part::Number => [0xf0b585ff, 0x7d3e0aff],
        Part::Name => [0x94c1f8ff, 0x17508fff],
        Part::Type => [0x86d3ceff, 0x125a56ff],
    }
}

pub fn code(one: Part) -> Hsla {
    rgba(part(one)[usize::from(!is_dark())]).into()
}

/// How something stands, where that matters at a glance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tone {
    Good,
    Works,
    Waits,
    Bad,
}

fn tone(tone: Tone) -> [u32; 2] {
    match tone {
        Tone::Good => [0x8fd6a0ff, 0x1c5d30ff],
        Tone::Works => [0x94c1f8ff, 0x17508fff],
        Tone::Waits => [0xf0c274ff, 0x6f4500ff],
        Tone::Bad => [0xffa69eff, 0x94281eff],
    }
}

/// The colour of a sign, or that of all text for whoever wants none.
pub fn sign(one: Tone) -> Hsla {
    if has_color() { rgba(tone(one)[usize::from(!is_dark())]).into() } else { text() }
}

/// Behind lines that came or went.
pub fn behind_line(new: bool) -> Hsla {
    match has_color() {
        true => sign(if new { Tone::Good } else { Tone::Bad }).opacity(if is_dark() { 0.13 } else { 0.10 }),
        false if new => selected(),
        false => hover(),
    }
}

/// The same for blocks of code in what an agent says, which the kit draws.
fn code_theme() -> std::sync::Arc<HighlightTheme> {
    let base = if is_dark() { HighlightTheme::default_dark() } else { HighlightTheme::default_light() };
    let kind = |name: &str| match name.split('.').next().unwrap_or_default() {
        "comment" | "hint" => Some(Part::Comment),
        "keyword" | "preproc" | "tag" => Some(Part::Word),
        "string" => Some(Part::Text),
        "number" | "boolean" | "constant" => Some(Part::Number),
        "function" | "attribute" => Some(Part::Name),
        "type" | "constructor" | "enum" => Some(Part::Type),
        _ => None,
    };
    let Ok(mut all) = serde_json::to_value(&*base) else { return base };
    for (name, style) in all["style"]["syntax"].as_object_mut().into_iter().flatten() {
        *style = kind(name).map_or(serde_json::Value::Null, |part| {
            let look = super::code::look(part);
            serde_json::json!({
                "color": look.color,
                "font_style": look.font_style.map(|_| "italic"),
                "font_weight": look.font_weight.map(|w| w.0 as u16),
            })
        });
    }
    serde_json::from_value(all).map_or(base, std::sync::Arc::new)
}

/// Seen on the dark way of a switch and on the bright one.
fn knob() -> Hsla {
    rgba(0x858585ff).into()
}

/// A pane in front of everything, which catches the light from above.
pub fn pane() -> Background {
    // Solid, as words that show through without being blurred only disturb.
    let color = floating();
    if !is_glass() {
        return color.into();
    }
    let lit = color.blend(white().opacity(if is_dark() { 0.05 } else { 1.0 }));
    linear_gradient(180.0, linear_color_stop(lit, 0.0), linear_color_stop(color, 0.3))
}

/// Below a table.
fn sheet() -> Hsla {
    if is_glass() { raised() } else { bg() }
}

/// The page where it is not drawn once more on top of itself, as glass would get thicker by that.
fn page() -> Hsla {
    if is_glass() { clear() } else { bg() }
}

/// Darkens what lies behind a dialog.
pub fn behind() -> Hsla {
    black().opacity(if is_dark() { 0.55 } else { 0.3 })
}

/// What everything that floats throws on the page: a thin one close to it, and a wide one further down.
pub fn shadow() -> Vec<BoxShadow> {
    // Nothing else says where it ends, so this has to.
    let ink = if is_dark() { [0.55, 0.6] } else { [0.16, 0.22] };
    let layer = |down: f32, blur: f32, spread: f32, ink: f32| {
        BoxShadow::new(px(0.0), px(down), black().opacity(ink)).blur_radius(px(blur)).spread_radius(px(spread))
    };
    vec![layer(1.0, 4.0, 0.0, ink[0]), layer(18.0, 48.0, -6.0, ink[1])]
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
        theme.font_family = face().into();
        theme.mono_font_family = mono().into();
        theme.font_size = letters(16.0);
        theme.mono_font_size = code_size(13.0);
        theme.radius = corner(8.0);
        theme.radius_lg = corner(12.0);
        theme.focus_ring = false;
        theme.highlight_theme = code_theme();
        let c = &mut theme.colors;
        (c.background, c.foreground) = (page(), text());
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
        (c.list, c.list_hover, c.list_active) = (page(), hover(), selected());
        (c.table, c.table_even, c.table_hover, c.table_active) = (sheet(), sheet(), hover(), selected());
        (c.table_head, c.table_head_foreground, c.table_row_border) = (sheet(), muted(), line());
        (c.success, c.warning, c.danger, c.info) = (text(), text(), text(), text());
        (c.success_foreground, c.warning_foreground) = (on_fill(), on_fill());
        (c.danger_foreground, c.info_foreground) = (on_fill(), on_fill());
        (c.switch, c.switch_thumb) = (line(), if is_dark() { knob() } else { floating() });
        (c.scrollbar, c.scrollbar_thumb, c.scrollbar_thumb_hover) = (clear(), line(), selection());
        (c.overlay, c.title_bar, c.title_bar_border) = (behind(), page(), page());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: f64, b: f64) -> f64 {
        let light = |c: f64| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
        let (a, b) = (light(a) + 0.05, light(b) + 0.05);
        a.max(b) / a.min(b)
    }

    #[test]
    fn there_is_no_colour_but_a_chosen_one() {
        for (name, all) in GREYS {
            for color in all {
                assert!(color >> 24 == color >> 16 & 0xff && color >> 24 == color >> 8 & 0xff, "{name} is not a grey");
            }
        }
    }

    #[test]
    fn code_looks_the_same_wherever_it_stands() {
        let theme = code_theme();
        let (word, comment) = (theme.style("keyword").unwrap(), theme.style("comment.doc").unwrap());
        assert_eq!((word, comment), (super::super::code::look(Part::Word), super::super::code::look(Part::Comment)));
        assert!(theme.style("variable").is_none_or(|s| s.color.is_none()));
    }

    #[test]
    fn everything_can_be_read() {
        for (n, dark, glass) in [(0, true, false), (1, false, false), (2, true, true), (3, false, true)] {
            let get = |name: &str| GREYS.iter().find(|(n, _)| *n == name).unwrap().1[n];
            let on = |color: u32, ground: f64| {
                let part = (color & 0xff) as f64 / 255.0;
                (color >> 8 & 0xff) as f64 / 255.0 * part + ground * (1.0 - part)
            };
            // The worst that can be behind glass: a white window behind the dark one, and a black one behind the light one.
            for bg in ["usual_bg", "black_bg"] {
                let page = on(get(bg), if dark { 1.0 } else { 0.0 });
                for name in ["bg", "raised", "floating", "well"] {
                    let ground = if name == "bg" { page } else { on(get(name), page) };
                    for behind in ["clear", "hover", "selected"] {
                        let behind = on(get(behind), ground);
                        for words in ["text", "muted"] {
                            let found = contrast(on(get(words), ground), behind);
                            assert!(found >= 4.5, "{words} on {name}, dark {dark}, glass {glass}: {found:.2}");
                        }
                    }
                }
                // What has a colour, on the page and on everything raised, also where a line came or went.
                let kinds = [Part::Word, Part::Comment, Part::Text, Part::Number, Part::Name, Part::Type].map(part);
                let colors = kinds.into_iter().chain([Tone::Good, Tone::Works, Tone::Waits, Tone::Bad].map(tone));
                let light = |c: f64| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
                let bright = |color: u32| {
                    let of = |shift: u32| light((color >> shift & 0xff) as f64 / 255.0);
                    0.2126 * of(24) + 0.7152 * of(16) + 0.0722 * of(8) + 0.05
                };
                for color in colors {
                    let color = bright(color[usize::from(!dark)]);
                    for name in ["bg", "raised", "floating"] {
                        let ground = light(if name == "bg" { page } else { on(get(name), page) }) + 0.05;
                        let found = color.max(ground) / color.min(ground);
                        assert!(found >= 4.5, "a colour on {name}, dark {dark}, glass {glass}: {found:.2}");
                    }
                }
                assert!(contrast(on(get("on_fill"), 0.0), on(get("grey_fill"), 0.0)) >= 7.0);
                let words = bright(get("on_fill"));
                for one in Accent::ALL.iter().filter_map(|a| accent(*a)) {
                    let ground = bright(one[usize::from(!dark)]);
                    assert!(words.max(ground) / words.min(ground) >= 7.0, "{one:x?}");
                }
            }
        }
    }

    #[test]
    fn a_look_is_kept_and_an_older_or_broken_one_is_read() {
        let look = Look { accent: Accent::Teal, letters: Letters::Largest, face: Face::named("Georgia"), ..Look::default() };
        let text = serde_json::to_string(&look).unwrap();
        assert_eq!(serde_json::from_str::<Look>(&text).unwrap(), look);
        let old: Look = serde_json::from_str(r#"{"shade":"light","glass":false}"#).unwrap();
        assert!(old.enter && old.shade == Shade::Light && !old.glass && old.face == Face(None));
        assert_eq!(Face::named("Georgia"), Face::named("Georgia"));
        // Back to the first look, and what the window does stays.
        let plain = Look { enter: false, browser: false, ..look }.plain();
        assert_eq!(plain, Look { enter: false, browser: false, ..Look::default() });
    }
}
