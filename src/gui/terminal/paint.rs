//! Draws what a terminal shows. In greys, unless the person wants the colours of the programs: then how light a colour is still
//! tells things apart, and what matters has a word or a sign as well, such as + and − in a change.

use super::pty::Pty;
use crate::gui::theme;
use alacritty_terminal::grid::Dimensions as _;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::point_to_viewport;
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Rgb};
use gpui_kit::{
    App, Bounds, Font, FontFeatures, FontStyle, FontWeight, Hsla, PathBuilder, Pixels, Point, Rgba, ShapedLine, Size,
    StrikethroughStyle, TextAlign, TextRun, UnderlineStyle, Window, fill, font, outline, point, px, size,
};
use std::ops::Range;

/// A gap this wide splits a row into parts that are shaped alone, so that rows full of spaces cost little.
const GAP: usize = 12;

const BASE: [u32; 16] = [
    0x3a3a3a, 0xe06c66, 0x7fbf7a, 0xd9b45f, 0x6fa8e8, 0xc58fe0, 0x5fc0c4, 0xd0d0d0, 0x7a7a7a, 0xf08a84, 0x9ad695, 0xecca7c,
    0x8fbef2, 0xd9abee, 0x82d6d9, 0xf2f2f2,
];

fn hex(rgb: Rgb) -> u32 {
    u32::from(rgb.r) << 16 | u32::from(rgb.g) << 8 | u32::from(rgb.b)
}

fn indexed(index: usize) -> u32 {
    match index {
        0..16 => BASE[index],
        16..232 => {
            let level = |n: usize| if n == 0 { 0 } else { 55 + 40 * n as u32 };
            let n = index - 16;
            level(n / 36) << 16 | level(n / 6 % 6) << 8 | level(n % 6)
        }
        _ => (8 + 10 * (index.min(255) as u32 - 232)) * 0x010101,
    }
}

/// How light a colour is to the eye, from 0 to 1.
fn light(c: Rgba) -> f32 {
    let line = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    0.2126 * line(c.r) + 0.7152 * line(c.g) + 0.0722 * line(c.b)
}

fn grey(value: f32) -> Rgba {
    Rgba { r: value, g: value, b: value, a: 1.0 }
}

fn opaque(color: Hsla) -> Rgba {
    Rgba::from(color)
}

fn contrast(a: Rgba, b: Rgba) -> f32 {
    let (a, b) = (light(a) + 0.05, light(b) + 0.05);
    a.max(b) / a.min(b)
}

/// The colour a program means. `None` is the page itself.
fn meant(color: Color, own: &Colors) -> Option<Rgba> {
    let of = |index: usize| gpui_kit::rgb(own[index].map_or_else(|| indexed(index), hex));
    match color {
        Color::Spec(rgb) => Some(gpui_kit::rgb(hex(rgb))),
        Color::Indexed(n) => Some(of(n as usize)),
        Color::Named(NamedColor::Background) => None,
        Color::Named(NamedColor::Foreground | NamedColor::BrightForeground | NamedColor::Cursor) => Some(opaque(theme::text())),
        Color::Named(NamedColor::DimForeground) => Some(opaque(theme::muted())),
        Color::Named(name) => {
            let n = name as usize;
            // The dim ones come after the others, in the same order.
            Some(of(if n < 16 { n } else { (n - NamedColor::DimBlack as usize) % 8 }))
        }
    }
}

/// The ground of a cell. Greys stay close to the page, so that words on them can be read.
fn ground(color: Rgba) -> Rgba {
    if theme::is_colored() {
        return color;
    }
    let value = light(color).powf(1.0 / 2.2);
    grey(if theme::is_dark() { 0.12 + 0.5 * value } else { 0.55 + 0.42 * value })
}

/// Words that can be read on their ground, whatever the program thought the page looks like.
fn ink(color: Rgba, ground: Rgba) -> Rgba {
    let color = if theme::is_colored() { color } else { grey(light(color).powf(1.0 / 2.2)) };
    if contrast(color, ground) >= 4.5 {
        return color;
    }
    let end = if light(ground) > 0.18 { 0.0 } else { 1.0 };
    let mix = |part: f32| Rgba {
        r: color.r + (end - color.r) * part,
        g: color.g + (end - color.g) * part,
        b: color.b + (end - color.b) * part,
        a: 1.0,
    };
    [0.25, 0.4, 0.55, 0.7, 0.85].into_iter().map(mix).find(|c| contrast(*c, ground) >= 4.5).unwrap_or_else(|| mix(1.0))
}

/// For programs that ask which colours there are, for example to know whether the page is dark.
pub fn answer(index: usize) -> Rgb {
    let color = match index {
        0..256 => gpui_kit::rgb(indexed(index)),
        n if n == NamedColor::Background as usize => opaque(theme::bg()),
        _ => opaque(theme::text()),
    };
    let part = |c: f32| (c * 255.0).round() as u8;
    Rgb { r: part(color.r), g: part(color.g), b: part(color.b) }
}

#[derive(Clone)]
pub struct Metrics {
    font: Font,
    pub cell: Size<Pixels>,
}

impl Metrics {
    pub fn new(window: &Window) -> Self {
        let mut font = font(theme::mono());
        // Joined characters would leave their cells.
        font.features = FontFeatures::disable_ligatures();
        let text = window.text_system();
        let wide = text.advance(text.resolve_font(&font), theme::code_size(13.0), 'm').map_or(px(8.0), |s| s.width);
        Self { font, cell: size(wide, theme::code_size(18.0).round()) }
    }
}

struct Cursor {
    at: (usize, usize),
    wide: usize,
    shape: CursorShape,
    text: String,
}

#[derive(Default)]
struct Row {
    fills: Vec<(Range<usize>, Hsla)>,
    shapes: Vec<(char, usize, Hsla)>,
    /// Where each begins, how many cells its characters take, and its text.
    text: Vec<(usize, usize, String, Vec<TextRun>)>,
}

/// The screen as it was read last.
#[derive(Default)]
pub struct Screen {
    rows: Vec<Row>,
    chosen: Vec<(usize, Range<usize>)>,
    cursor: Option<Cursor>,
}

impl Screen {
    pub fn read(pty: &Pty, metrics: &Metrics) -> Self {
        pty.seen();
        let term = pty.term.lock();
        let (lines, columns) = (term.screen_lines(), term.columns());
        let content = term.renderable_content();
        let (offset, selection) = (content.display_offset, content.selection);
        let rows = (0..lines).map(|line| {
            let row = &term.grid()[Line(line as i32 - offset as i32)];
            read_row((0..columns).map(|c| &row[Column(c)]), term.colors(), &metrics.font)
        });
        let rows = rows.collect();
        let mut chosen = Vec::new();
        for line in 0..lines {
            let Some(s) = selection else { break };
            let at = Line(line as i32 - offset as i32);
            if at < s.start.line || at > s.end.line {
                continue;
            }
            let start = if at == s.start.line || s.is_block { s.start.column.0 } else { 0 };
            let end = if at == s.end.line || s.is_block { s.end.column.0 + 1 } else { columns };
            chosen.push((line, start..end.min(columns)));
        }
        let cursor = point_to_viewport(offset, content.cursor.point)
            .filter(|at| content.cursor.shape != CursorShape::Hidden && at.line < lines)
            .map(|at| {
                let cell = &term.grid()[content.cursor.point];
                Cursor {
                    at: (at.column.0, at.line),
                    wide: if cell.flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 },
                    shape: content.cursor.shape,
                    text: if cell.c.is_control() { ' ' } else { cell.c }.into(),
                }
            });
        Self { rows, chosen, cursor }
    }

    pub fn hide_cursor(&mut self) {
        self.cursor = None;
    }

    /// The column and line of the cursor.
    pub fn cursor(&self) -> Option<(usize, usize)> {
        self.cursor.as_ref().map(|c| c.at)
    }

    pub fn paint(&self, origin: Point<Pixels>, metrics: &Metrics, focused: bool, window: &mut Window, cx: &mut App) {
        let cell = metrics.cell;
        let area = |line: usize, columns: Range<usize>| {
            Bounds::from_corners(
                origin + point(cell.width * columns.start as f32, cell.height * line as f32),
                origin + point(cell.width * columns.end as f32, cell.height * (line + 1) as f32),
            )
        };
        for (line, row) in self.rows.iter().enumerate() {
            for (columns, color) in &row.fills {
                window.paint_quad(fill(area(line, columns.clone()), *color));
            }
        }
        for (line, columns) in &self.chosen {
            window.paint_quad(fill(area(*line, columns.clone()), theme::selection()));
        }
        for (line, row) in self.rows.iter().enumerate() {
            for (glyph, column, color) in &row.shapes {
                shape(*glyph, area(line, *column..*column + 1), *color, window);
            }
            for (column, wide, text, runs) in &row.text {
                let text = text.clone().into();
                let shaped = window.text_system().shape_line(text, theme::code_size(13.0), runs, Some(cell.width * *wide as f32));
                put(&shaped, area(line, *column..*column).origin, window, cx);
            }
        }
        let Some(cursor) = &self.cursor else { return };
        let (column, line) = cursor.at;
        let at = area(line, column..column + cursor.wide);
        match cursor.shape {
            _ if !focused => window.paint_quad(outline(at, theme::muted(), Default::default())),
            CursorShape::Beam => window.paint_quad(fill(Bounds::new(at.origin, size(px(2.0), cell.height)), theme::text())),
            CursorShape::Underline => {
                let top = point(at.left(), at.bottom() - px(2.0));
                window.paint_quad(fill(Bounds::from_corners(top, at.bottom_right()), theme::text()));
            }
            _ => {
                window.paint_quad(fill(at, theme::text()));
                let runs = [run(cursor.text.len(), &metrics.font, theme::bg())];
                let shaped = window.text_system().shape_line(cursor.text.clone().into(), theme::code_size(13.0), &runs, None);
                put(&shaped, at.origin, window, cx);
            }
        }
    }
}

fn put(line: &ShapedLine, at: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let _ = line.paint(at, theme::code_size(18.0).round(), TextAlign::Left, None, window, cx);
}

/// Text that an input method has not finished, over the cursor.
pub fn composing(text: &str, at: Point<Pixels>, metrics: &Metrics, window: &mut Window, cx: &mut App) {
    let mut run = run(text.len(), &metrics.font, theme::text());
    run.underline = Some(UnderlineStyle { thickness: px(1.0), color: None, wavy: false });
    let line = window.text_system().shape_line(text.replace('\n', " ").into(), theme::code_size(13.0), &[run], None);
    window.paint_quad(fill(Bounds::new(at, size(line.width, theme::code_size(18.0).round())), theme::raised()));
    put(&line, at, window, cx);
}

fn run(len: usize, font: &Font, color: Hsla) -> TextRun {
    TextRun { len, font: font.clone(), color, background_color: None, underline: None, strikethrough: None }
}

fn read_row<'a>(cells: impl Iterator<Item = &'a Cell>, own: &Colors, font: &Font) -> Row {
    let mut row = Row::default();
    let page = opaque(theme::bg());
    // Empty cells since the last character. At the end of a row they are dropped.
    let mut blanks = 0;
    for (column, cell) in cells.enumerate() {
        let flags = cell.flags;
        let (mut front, mut behind) = (meant(cell.fg, own), meant(cell.bg, own));
        if flags.contains(Flags::INVERSE) {
            (front, behind) = (Some(behind.unwrap_or(page)), Some(front.unwrap_or(page)));
        }
        let behind = behind.map(ground);
        let mut color = Hsla::from(ink(front.unwrap_or(page), behind.unwrap_or(page)));
        if flags.contains(Flags::DIM) {
            color.a = 0.7;
        }
        if let Some(behind) = behind.map(Hsla::from) {
            match row.fills.last_mut() {
                Some((columns, last)) if columns.end == column && *last == behind => columns.end += 1,
                _ => row.fills.push((column..column + 1, behind)),
            }
        }
        if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            continue;
        }
        let lined = flags.intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT);
        if flags.contains(Flags::HIDDEN) || cell.c.is_control() || (cell.c == ' ' && !lined) {
            blanks += 1;
            continue;
        }
        if is_shape(cell.c) {
            row.shapes.push((cell.c, column, color));
            blanks = GAP;
            continue;
        }
        let wide = if flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
        let mut text = String::from(cell.c);
        text.extend(cell.zerowidth().into_iter().flatten());
        let mut now = run(text.len(), font, color);
        if flags.contains(Flags::BOLD) {
            now.font.weight = FontWeight::BOLD;
        }
        if flags.contains(Flags::ITALIC) {
            now.font.style = FontStyle::Italic;
        }
        if flags.intersects(Flags::ALL_UNDERLINES) {
            now.underline = Some(UnderlineStyle { thickness: px(1.0), color: None, wavy: flags.contains(Flags::UNDERCURL) });
        }
        if flags.contains(Flags::STRIKEOUT) {
            now.strikethrough = Some(StrikethroughStyle { thickness: px(1.0), color: None });
        }
        let goes_on = |(_, before, ..): &(usize, usize, String, Vec<TextRun>)| {
            *before == wide && blanks < GAP && (wide == 1 || blanks == 0)
        };
        if !row.text.last().is_some_and(goes_on) {
            row.text.push((column, wide, String::new(), Vec::new()));
            blanks = 0;
        }
        let Some((.., line, runs)) = row.text.last_mut() else { continue };
        if blanks > 0 {
            line.extend(std::iter::repeat_n(' ', blanks));
            runs.push(run(blanks, font, color));
        }
        blanks = 0;
        line.push_str(&text);
        match runs.last_mut() {
            Some(last) if TextRun { len: last.len, ..now.clone() } == *last => last.len += now.len,
            _ => runs.push(now),
        }
    }
    row
}

/// The arms of a line that goes from cell to cell: left, right, up and down, each as thick as this.
fn arms(glyph: char) -> Option<[u8; 4]> {
    Some(match glyph {
        '─' => [1, 1, 0, 0],
        '━' => [2, 2, 0, 0],
        '│' => [0, 0, 1, 1],
        '┃' => [0, 0, 2, 2],
        '┌' | '╭' => [0, 1, 0, 1],
        '┐' | '╮' => [1, 0, 0, 1],
        '└' | '╰' => [0, 1, 1, 0],
        '┘' | '╯' => [1, 0, 1, 0],
        '├' => [0, 1, 1, 1],
        '┤' => [1, 0, 1, 1],
        '┬' => [1, 1, 0, 1],
        '┴' => [1, 1, 1, 0],
        '┼' => [1, 1, 1, 1],
        '╴' => [1, 0, 0, 0],
        '╶' => [0, 1, 0, 0],
        '╵' => [0, 0, 1, 0],
        '╷' => [0, 0, 0, 1],
        _ => return None,
    })
}

/// Blocks as parts of a cell: left, top, right and bottom.
fn blocks(glyph: char) -> Vec<[f32; 4]> {
    let quarters = |list: &[usize]| {
        let all = [[0.0, 0.0, 0.5, 0.5], [0.5, 0.0, 1.0, 0.5], [0.0, 0.5, 0.5, 1.0], [0.5, 0.5, 1.0, 1.0]];
        list.iter().map(|n| all[*n]).collect()
    };
    let n = glyph as u32;
    match glyph {
        '▀' => vec![[0.0, 0.0, 1.0, 0.5]],
        '▁'..='█' => vec![[0.0, 1.0 - (n - 0x2580) as f32 / 8.0, 1.0, 1.0]],
        '▉'..='▏' => vec![[0.0, 0.0, (0x2590 - n) as f32 / 8.0, 1.0]],
        '▐' => vec![[0.5, 0.0, 1.0, 1.0]],
        '▔' => vec![[0.0, 0.0, 1.0, 0.125]],
        '▕' => vec![[0.875, 0.0, 1.0, 1.0]],
        '▖' => quarters(&[2]),
        '▗' => quarters(&[3]),
        '▘' => quarters(&[0]),
        '▙' => quarters(&[0, 2, 3]),
        '▚' => quarters(&[0, 3]),
        '▛' => quarters(&[0, 1, 2]),
        '▜' => quarters(&[0, 1, 3]),
        '▝' => quarters(&[1]),
        '▞' => quarters(&[1, 2]),
        '▟' => quarters(&[1, 2, 3]),
        _ => Vec::new(),
    }
}

/// Drawn here and not by the font, so that lines and blocks meet from cell to cell.
fn is_shape(glyph: char) -> bool {
    matches!(glyph, '─'..='╿' if arms(glyph).is_some()) || matches!(glyph, '▀'..='▟' if !matches!(glyph, '░' | '▒' | '▓'))
}

fn shape(glyph: char, cell: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let sharp = |at: Pixels| px(f32::from(at).round());
    for [left, top, right, bottom] in blocks(glyph) {
        let at = |x: f32, y: f32| point(sharp(cell.left() + cell.size.width * x), sharp(cell.top() + cell.size.height * y));
        window.paint_quad(fill(Bounds::from_corners(at(left, top), at(right, bottom)), color));
    }
    let Some([left, right, up, down]) = arms(glyph) else { return };
    let middle = point(sharp(cell.center().x), sharp(cell.center().y));
    if matches!(glyph, '╭' | '╮' | '╰' | '╯') {
        // Lines are drawn from their edge, and a path from its middle.
        let half = px(0.5);
        let round = cell.size.width / 2.0;
        let side = if right > 0 { cell.right() } else { cell.left() };
        let end = if down > 0 { cell.bottom() } else { cell.top() };
        let (dx, dy) = (if right > 0 { round } else { -round }, if down > 0 { round } else { -round });
        let mut path = PathBuilder::stroke(px(1.0));
        path.move_to(point(middle.x + half, end));
        path.line_to(point(middle.x + half, middle.y + half + dy));
        path.curve_to(point(middle.x + half + dx, middle.y + half), point(middle.x + half, middle.y + half));
        path.line_to(point(side, middle.y + half));
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
        return;
    }
    let mut line = |from: Point<Pixels>, to: Point<Pixels>| window.paint_quad(fill(Bounds::from_corners(from, to), color));
    let thick = |n: u8| px(f32::from(n));
    let own = thick(left.max(right).max(up).max(down));
    if left > 0 {
        line(point(cell.left(), middle.y), point(middle.x + own, middle.y + thick(left)));
    }
    if right > 0 {
        line(middle, point(cell.right(), middle.y + thick(right)));
    }
    if up > 0 {
        line(point(middle.x, cell.top()), point(middle.x + thick(up), middle.y + own));
    }
    if down > 0 {
        line(middle, point(middle.x + thick(down), cell.bottom()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_are_grey_and_can_be_read() {
        let page = opaque(theme::bg());
        for index in 0..256 {
            let color = gpui_kit::rgb(indexed(index));
            for behind in [page, ground(color)] {
                assert!(behind.r == behind.g && behind.g == behind.b);
                for words in 0..16 {
                    let words = ink(gpui_kit::rgb(indexed(words)), behind);
                    assert!(words.r == words.g && words.g == words.b);
                    assert!(contrast(words, behind) >= 4.4, "{index}: {:.2}", contrast(words, behind));
                }
            }
        }
    }

    #[test]
    fn blocks_fill_what_they_should() {
        assert_eq!(blocks('█'), [[0.0, 0.0, 1.0, 1.0]]);
        assert_eq!(blocks('▄'), [[0.0, 0.5, 1.0, 1.0]]);
        assert_eq!(blocks('▌'), [[0.0, 0.0, 0.5, 1.0]]);
        assert_eq!(blocks('▏'), [[0.0, 0.0, 0.125, 1.0]]);
        assert!(is_shape('╭') && is_shape('▛') && !is_shape('░') && !is_shape('═') && !is_shape('a'));
    }
}
