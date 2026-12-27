//! Smooth text and icons for the bar.
//!
//! At 100 % scaling GDI fits each letter to whole pixels, which makes small
//! text tall and thin. This draws at four times the size and averages down.

use crate::{overlay::scale_preview, tray::wide};
use std::{cell::RefCell, collections::HashMap, ptr::null_mut, slice, sync::OnceLock};
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::*};

const SCALE: i32 = 4;
/// Below 1 makes strokes fuller, which light text on a dark ground needs.
const STROKE_GAMMA: f32 = 0.6;

/// Paints white on black at four times the size, then blends the coverage in `ink`.
fn smooth(dc: HDC, area: RECT, gamma: f32, ink: COLORREF, paint: impl FnOnce(HDC)) {
    let (width, height) = (area.right - area.left, area.bottom - area.top);
    if width <= 0 || height <= 0 {
        return;
    }
    let bitmap = |scale: i32| {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width * scale,
                biHeight: -height * scale,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = null_mut();
        let bitmap =
            unsafe { CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0) };
        (bitmap, bits.cast::<u32>())
    };
    unsafe {
        let memory = CreateCompatibleDC(dc);
        let (large, source) = bitmap(SCALE);
        let (small, target) = bitmap(1);
        if !memory.is_null() && !large.is_null() && !small.is_null() {
            let previous = SelectObject(memory, large);
            SetBkMode(memory, TRANSPARENT as i32);
            SetTextColor(memory, 0x00ff_ffff);
            paint(memory);
            GdiFlush();
            let row = (width * SCALE) as usize;
            let source = slice::from_raw_parts(source, row * (height * SCALE) as usize);
            let target = slice::from_raw_parts_mut(target, (width * height) as usize);
            let samples = SCALE as usize;
            for (index, pixel) in target.iter_mut().enumerate() {
                let (x, y) = (index % width as usize, index / width as usize);
                let sum: u32 = (0..samples)
                    .flat_map(|dy| {
                        let start = (y * samples + dy) * row + x * samples;
                        &source[start..start + samples]
                    })
                    .map(|value| (value >> 8) & 0xff)
                    .sum();
                if sum == 0 {
                    *pixel = 0;
                    continue;
                }
                let alpha = (sum as f32 / (255 * SCALE * SCALE) as f32).powf(gamma);
                let channel = |shift: u32| (((ink >> shift) & 0xff) as f32 * alpha).round() as u32;
                *pixel = (((alpha * 255.0).round() as u32) << 24)
                    | (channel(0) << 16)
                    | (channel(8) << 8)
                    | channel(16);
            }
            SelectObject(memory, small);
            AlphaBlend(
                dc,
                area.left,
                area.top,
                width,
                height,
                memory,
                0,
                0,
                width,
                height,
                BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                },
            );
            SelectObject(memory, previous);
        }
        DeleteObject(large);
        DeleteObject(small);
        DeleteDC(memory);
    }
}

fn create_font(height: i32, style: Style, face: &str) -> HFONT {
    let weight = if style == Style::Bold {
        FW_BOLD
    } else {
        FW_NORMAL
    };
    let mut font = LOGFONTW {
        lfHeight: -height,
        lfWeight: weight as i32,
        // Windows slants the Chinese faces, which have no italic of their own.
        lfItalic: u8::from(style == Style::Italic),
        lfCharSet: DEFAULT_CHARSET,
        lfQuality: ANTIALIASED_QUALITY,
        ..Default::default()
    };
    for (slot, unit) in font.lfFaceName.iter_mut().zip(face.encode_utf16()) {
        *slot = unit;
    }
    unsafe { CreateFontIndirectW(&font) }
}

/// DFlow's own Latin face, or Segoe UI if Windows cannot load it.
fn bar_face() -> &'static str {
    static FACE: OnceLock<&str> = OnceLock::new();
    FACE.get_or_init(|| {
        let files: [&[u8]; 2] = [
            include_bytes!("../../assets/fonts/DFlowSaira-Regular.ttf"),
            include_bytes!("../../assets/fonts/DFlowSaira-Bold.ttf"),
        ];
        let loaded = files.iter().all(|file| {
            let mut count = 0;
            // Stays loaded for as long as DFlow runs.
            let font = unsafe {
                AddFontMemResourceEx(
                    file.as_ptr().cast(),
                    file.len() as u32,
                    null_mut(),
                    &raw mut count,
                )
            };
            !font.is_null() && count > 0
        });
        if loaded { "DFlow Saira" } else { "Segoe UI" }
    })
}

/// Whether the bar's Latin face has this character. Segoe UI draws the others.
fn in_bar_face(character: char) -> bool {
    matches!(character, ' '..='~' | '\u{A0}'..='\u{FF}' | '–' | '—' | '‘'..='‚' | '“'..='„' | '•' | '…' | '€' | '™')
}

/// Noto Sans SC, or Microsoft YaHei UI where Windows does not have it.
fn chinese_face() -> &'static str {
    static FACE: OnceLock<&str> = OnceLock::new();
    FACE.get_or_init(|| {
        let wanted = "Noto Sans SC";
        let mut name = [0; 32];
        let length = unsafe {
            let dc = CreateCompatibleDC(null_mut());
            let font = create_font(16, Style::Regular, wanted);
            let previous = SelectObject(dc, font);
            let length = GetTextFaceW(dc, name.len() as i32, name.as_mut_ptr());
            SelectObject(dc, previous);
            DeleteObject(font);
            DeleteDC(dc);
            length.max(0) as usize
        };
        if name[..length] == wide(wanted)[..] {
            wanted
        } else {
            "Microsoft YaHei UI"
        }
    })
}

pub(super) fn is_ideographic(character: char) -> bool {
    matches!(character, '\u{2E80}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{FF00}'..='\u{FFEF}')
}

/// Splits text into Chinese and other runs. Quotes, ellipses and middle dots
/// follow the text before them, or the text after them at the start.
fn runs(text: &str) -> Vec<(bool, &str)> {
    let mut runs: Vec<(bool, &str)> = Vec::new();
    let mut start = 0;
    let mut current = text
        .chars()
        .find(|&character| !shared_mark(character))
        .is_some_and(is_ideographic);
    for (index, character) in text.char_indices() {
        let chinese = if shared_mark(character) {
            current
        } else {
            is_ideographic(character)
        };
        if chinese != current {
            if start < index {
                runs.push((current, &text[start..index]));
            }
            (start, current) = (index, chinese);
        }
    }
    if start < text.len() {
        runs.push((current, &text[start..]));
    }
    runs
}

fn shared_mark(character: char) -> bool {
    matches!(character, '\u{2018}'..='\u{201D}' | '…' | '·')
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Style {
    Regular,
    Bold,
    Italic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Face {
    Latin,
    /// For letters that the Latin face lacks.
    Fallback,
    Chinese,
}

/// A Latin and a Chinese face, at four times the size, on one baseline.
pub(super) struct BarFont {
    latin: HFONT,
    /// Null when the Latin face is Segoe UI, which needs no other.
    fallback: HFONT,
    chinese: HFONT,
    /// Enlarged widths of characters already measured, so wrapping a long
    /// transcript stays fast.
    widths: RefCell<HashMap<(Face, char), i32>>,
}

impl BarFont {
    /// `size` is in tenths of a pixel at 96 dpi.
    pub(super) fn new(dpi: i32, size: i32, style: Style) -> Self {
        let face = bar_face();
        let height = (size * SCALE * dpi + 480) / 960;
        Self {
            latin: create_font(height, style, face),
            fallback: if face == "Segoe UI" {
                null_mut()
            } else {
                create_font(height, style, "Segoe UI")
            },
            chinese: create_font(height, style, chinese_face()),
            widths: RefCell::default(),
        }
    }

    fn face(&self, chinese: bool, character: char) -> Face {
        if chinese {
            Face::Chinese
        } else if self.fallback.is_null() || in_bar_face(character) {
            Face::Latin
        } else {
            Face::Fallback
        }
    }

    fn handle(&self, face: Face) -> HFONT {
        match face {
            Face::Latin => self.latin,
            Face::Fallback => self.fallback,
            Face::Chinese => self.chinese,
        }
    }

    /// Calls `each` with every run's text and its left edge, and returns the
    /// total width. Both are in the enlarged units.
    fn lay_out(&self, dc: HDC, text: &str, mut each: impl FnMut(&[u16], i32)) -> i32 {
        let mut left = 0;
        unsafe {
            let previous = SelectObject(dc, self.latin);
            for (chinese, run) in runs(text) {
                let mut rest = run;
                while let Some(first) = rest.chars().next() {
                    let face = self.face(chinese, first);
                    let end = rest
                        .find(|character| self.face(chinese, character) != face)
                        .unwrap_or(rest.len());
                    let (part, after) = rest.split_at(end);
                    rest = after;
                    SelectObject(dc, self.handle(face));
                    let units: Vec<u16> = part.encode_utf16().collect();
                    each(&units, left);
                    let mut size = SIZE::default();
                    GetTextExtentPoint32W(dc, units.as_ptr(), units.len() as i32, &mut size);
                    left += size.cx;
                }
            }
            SelectObject(dc, previous);
        }
        left
    }

    pub(super) fn width(&self, dc: HDC, text: &str) -> i32 {
        // Letters in these ranges always advance by their own width.
        let plain = |c: char| c < '\u{0300}' || shared_mark(c) || is_ideographic(c);
        let total = if text.chars().all(plain) {
            let mut widths = self.widths.borrow_mut();
            runs(text)
                .into_iter()
                .flat_map(|(chinese, run)| run.chars().map(move |c| (self.face(chinese, c), c)))
                .map(|key| {
                    *widths.entry(key).or_insert_with(|| {
                        let font = self.handle(key.0);
                        let mut units = [0; 2];
                        let units = key.1.encode_utf16(&mut units);
                        let mut size = SIZE::default();
                        unsafe {
                            let previous = SelectObject(dc, font);
                            GetTextExtentPoint32W(
                                dc,
                                units.as_ptr(),
                                units.len() as i32,
                                &mut size,
                            );
                            SelectObject(dc, previous);
                        }
                        size.cx
                    })
                })
                .sum()
        } else {
            self.lay_out(dc, text, |_, _| {})
        };
        (total + SCALE - 1) / SCALE
    }

    /// The empty space on the left of the first letter and on the right of the
    /// last, in the enlarged units.
    fn bearings(&self, dc: HDC, text: &str) -> (i32, i32) {
        let widths = |found: Option<(bool, char)>| {
            let mut widths = ABC::default();
            if let Some((chinese, letter)) = found.filter(|(_, c)| u32::from(*c) <= 0xffff) {
                unsafe {
                    let face = self.handle(self.face(chinese, letter));
                    let previous = SelectObject(dc, face);
                    GetCharABCWidthsW(dc, u32::from(letter), u32::from(letter), &mut widths);
                    SelectObject(dc, previous);
                }
            }
            widths
        };
        let runs = runs(text);
        let first = runs
            .first()
            .and_then(|(c, run)| Some((*c, run.chars().next()?)));
        let last = runs
            .last()
            .and_then(|(c, run)| Some((*c, run.chars().next_back()?)));
        (widths(first).abcA, widths(last).abcC)
    }

    /// The width of what is visible, which `draw_flush` starts exactly at `left`.
    pub(super) fn ink_width(&self, dc: HDC, text: &str) -> i32 {
        let (before, after) = self.bearings(dc, text);
        (self.lay_out(dc, text, |_, _| {}) - before - after + SCALE / 2) / SCALE
    }

    /// How far below the top of a row of this height its letters stand.
    pub(super) fn baseline(&self, dc: HDC, height: i32) -> i32 {
        let mut metrics = TEXTMETRICW::default();
        unsafe {
            let previous = SelectObject(dc, self.latin);
            GetTextMetricsW(dc, &mut metrics);
            SelectObject(dc, previous);
        }
        (height - metrics.tmHeight / SCALE) / 2 + (metrics.tmAscent + SCALE / 2) / SCALE
    }

    /// The left edge and the width of every character of a clock, in the
    /// enlarged units. All digits are as wide as the widest, so that nothing
    /// moves as the time runs.
    fn clock_cells(&self, dc: HDC, text: &str) -> (Vec<(i32, i32)>, i32) {
        let wide = |text: &str| self.lay_out(dc, text, |_, _| {});
        let digit = (0..10).map(|n| wide(&n.to_string())).max().unwrap_or(0);
        let colon = wide(":") + digit / 8;
        let mut left = 0;
        let cells = text
            .chars()
            .map(|character| {
                let cell = if character == ':' { colon } else { digit };
                let inset = (cell - wide(character.encode_utf8(&mut [0; 4]))) / 2;
                left += cell;
                (left - cell + inset, cell)
            })
            .collect();
        (cells, left)
    }

    pub(super) fn clock_width(&self, dc: HDC, text: &str) -> i32 {
        (self.clock_cells(dc, text).1 + SCALE - 1) / SCALE
    }

    /// Draws a time with digits of one width.
    pub(super) fn draw_clock(
        &self,
        dc: HDC,
        text: &str,
        left: i32,
        (top, bottom): (i32, i32),
        [ink, colon]: [COLORREF; 2],
    ) {
        let (cells, _) = self.clock_cells(dc, text);
        for (character, (at, _)) in text.chars().zip(cells) {
            let ink = if character == ':' { colon } else { ink };
            let mut buffer = [0; 4];
            let place = (left + at / SCALE, -(at % SCALE));
            self.draw_shifted(
                dc,
                character.encode_utf8(&mut buffer),
                place,
                top,
                bottom,
                ink,
            );
        }
    }

    /// Like `draw`, with the first letter's own edge exactly at `left`.
    pub(super) fn draw_flush(
        &self,
        dc: HDC,
        text: &str,
        left: i32,
        top: i32,
        bottom: i32,
        ink: COLORREF,
    ) {
        let (before, _) = self.bearings(dc, text);
        self.draw_shifted(dc, text, (left, before), top, bottom, ink);
    }

    /// Draws one line centred between `top` and `bottom` by the Latin font's
    /// height, so every script keeps the same baseline.
    pub(super) fn draw(
        &self,
        dc: HDC,
        text: &str,
        left: i32,
        top: i32,
        bottom: i32,
        ink: COLORREF,
    ) {
        self.draw_shifted(dc, text, (left, 0), top, bottom, ink);
    }

    /// `shift` moves the text left, in the enlarged units.
    fn draw_shifted(
        &self,
        dc: HDC,
        text: &str,
        (left, shift): (i32, i32),
        top: i32,
        bottom: i32,
        ink: COLORREF,
    ) {
        let baseline = self.baseline(dc, bottom - top) * SCALE;
        // Room for italic letters that lean past their own width.
        let lean = (bottom - top) / 5;
        let area = RECT {
            left: left - lean,
            top,
            right: left + self.width(dc, text) + lean,
            bottom,
        };
        smooth(dc, area, STROKE_GAMMA, ink, |memory| {
            unsafe { SetTextAlign(memory, TA_BASELINE | TA_LEFT) };
            self.lay_out(memory, text, |units, x| unsafe {
                TextOutW(
                    memory,
                    x + lean * SCALE - shift,
                    baseline,
                    units.as_ptr(),
                    units.len() as i32,
                );
            });
        });
    }
}

impl Drop for BarFont {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.latin);
            if !self.fallback.is_null() {
                DeleteObject(self.fallback);
            }
            DeleteObject(self.chinese);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Glyph {
    Copy,
    Restore,
    Close,
    /// The 15 px icons of the settings sections.
    Dictation,
    Transcript,
    Connection,
    General,
    Tick,
    Down,
}

impl Glyph {
    pub(super) fn size(self) -> i32 {
        match self {
            Self::Dictation | Self::Transcript | Self::Connection | Self::General => 15,
            _ => 14,
        }
    }

    /// Where the lines start in the glyph's box, and how wide they are.
    pub(super) fn span(self) -> (i32, i32) {
        match self {
            Self::Close => (3, 8),
            Self::Copy | Self::Restore => (2, 10),
            _ => (0, self.size()),
        }
    }

    /// Points are in tenths of a pixel.
    pub(super) fn draw(self, dc: HDC, left: i32, top: i32, dpi: i32, ink: COLORREF) {
        let size = scale_preview(self.size(), dpi);
        let area = RECT {
            left,
            top,
            right: left + size,
            bottom: top + size,
        };
        let at = |value: i32| (value * SCALE * dpi + 480) / 960;
        smooth(dc, area, 1.0, ink, |memory| unsafe {
            let weight = match self {
                Self::Tick | Self::Down => 15,
                _ => 12,
            };
            let pen = CreatePen(PS_SOLID, at(weight), 0x00ff_ffff);
            let previous = SelectObject(memory, pen);
            SelectObject(memory, GetStockObject(NULL_BRUSH));
            let line = |points: &[(i32, i32)]| {
                let points: Vec<_> = points
                    .iter()
                    .map(|&(x, y)| POINT { x: at(x), y: at(y) })
                    .collect();
                Polyline(memory, points.as_ptr(), points.len() as i32);
            };
            // Counter-clockwise from the first point to the second.
            let arc = |bounds: [i32; 4], from: (i32, i32), to: (i32, i32)| {
                let [l, t, r, b] = bounds.map(at);
                Arc(
                    memory,
                    l,
                    t,
                    r,
                    b,
                    at(from.0),
                    at(from.1),
                    at(to.0),
                    at(to.1),
                );
            };
            match self {
                Self::Copy => {
                    line(&[(45, 45), (115, 45), (115, 115), (45, 115), (45, 45)]);
                    line(&[(95, 25), (25, 25), (25, 95)]);
                }
                Self::Restore => {
                    line(&[(25, 25), (25, 65), (65, 65)]);
                    arc([27, 27, 119, 119], (40, 110), (28, 62));
                }
                Self::Close => {
                    line(&[(35, 35), (105, 105)]);
                    line(&[(105, 35), (35, 105)]);
                }
                Self::Dictation => {
                    RoundRect(memory, at(52), at(14), at(98), at(88), at(46), at(46));
                    arc([28, 23, 122, 117], (28, 70), (122, 70));
                    line(&[(75, 117), (75, 140)]);
                }
                Self::Transcript => {
                    line(&[(23, 38), (127, 38)]);
                    line(&[(23, 75), (127, 75)]);
                    line(&[(23, 112), (85, 112)]);
                }
                Self::Connection => {
                    Ellipse(memory, at(22), at(22), at(128), at(128));
                    Ellipse(memory, at(50), at(22), at(100), at(128));
                    line(&[(22, 75), (128, 75)]);
                }
                Self::General => {
                    line(&[(18, 47), (75, 47)]);
                    Ellipse(memory, at(75), at(29), at(111), at(65));
                    line(&[(111, 47), (132, 47)]);
                    line(&[(18, 103), (39, 103)]);
                    Ellipse(memory, at(39), at(85), at(75), at(121));
                    line(&[(75, 103), (132, 103)]);
                }
                Self::Tick => line(&[(35, 72), (60, 97), (107, 46)]),
                Self::Down => line(&[(30, 50), (70, 90), (110, 50)]),
            }
            SelectObject(memory, previous);
            DeleteObject(pen);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembered_character_widths_match_the_drawn_text() {
        let dc = unsafe { CreateCompatibleDC(null_mut()) };
        for (dpi, style) in [
            (96, Style::Regular),
            (144, Style::Bold),
            (96, Style::Italic),
        ] {
            let font = BarFont::new(dpi, 144, style);
            for text in [
                "AVATAR, fi ffl: Let's move it to 3:30…",
                "周三 3:30 开会，把“v3.0”发给大家。",
                "naïve Ünïcode · 테스트 🙂",
                "Dvořák, Łódź, Привет",
            ] {
                let drawn = font.lay_out(dc, text, |_, _| {});
                assert_eq!(font.width(dc, text), (drawn + SCALE - 1) / SCALE, "{text}");
            }
        }
        unsafe { DeleteDC(dc) };
    }

    #[test]
    fn splits_mixed_text_and_keeps_shared_marks_with_their_neighbours() {
        assert_eq!(
            runs("把 v3.0 发给“大家”…"),
            [(true, "把"), (false, " v3.0 "), (true, "发给“大家”…"),]
        );
        assert_eq!(runs("“听写”"), [(true, "“听写”")]);
        assert_eq!(runs("Copying…"), [(false, "Copying…")]);
        assert!(runs("").is_empty());
    }
}
