//! The look of Settings, Dictation setup and the Voice Dictionary: a ruled
//! window around native controls, which keep the keyboard, IME and
//! accessibility behaviour.

use crate::{
    light,
    overlay::{
        Colors, Display, ICON_SHIFT, KEY_GAP, KEY_HEIGHT, LABEL_SIZE, draw_leader, fill,
        high_contrast, key_width, paint_preview_window, rim, scale_preview,
    },
    paint::{BarFont, Glyph, Style, is_ideographic},
    palette::{self, warm},
    ruler::{DISPLAY_LEFT, DOT_PITCH, Mark, Particle},
    tray::wide,
};
use dflow::hotkey::Hotkey;
use std::ptr::{null, null_mut};
use unicode_segmentation::UnicodeSegmentation;
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*},
    UI::{
        Controls::*,
        HiDpi::*,
        Input::KeyboardAndMouse::*,
        Shell::{DefSubclassProc, GetWindowSubclass, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};
use windows_sys::w;

/// The title strip's × button, in every template.
pub(super) const CLOSE: i32 = 199;
pub(super) const WIDTH: i32 = 580;
const MARGIN: i32 = 16;
const LABELS: i32 = 182;
const TITLE_HEIGHT: i32 = 32;
const SECTION_HEIGHT: i32 = 29;
const FOOTER_HEIGHT: i32 = 31;
/// Text sizes in tenths of a pixel at 96 dpi.
const TEXT: i32 = LABEL_SIZE;
const NOTE: i32 = 115;
const FRAME_ID: usize = 7;
const COMBO_ID: usize = 8;
const BUTTON_ID: usize = 9;

/// How a control is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Role {
    Label,
    Version,
    /// Small wrapped text.
    Note,
    Error,
    Section(Glyph),
    /// Right-aligned in a section strip.
    Status(Dot),
    Button,
    /// Fills its part of the footer.
    Footer,
    UpdateAction,
    Save,
    Shortcut,
    Check,
    Combo,
    Edit,
    /// Read-only and selectable.
    Output,
    OutputError,
    List,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Dot {
    None,
    On,
    Error,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Area {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Area {
    fn rect(self) -> RECT {
        RECT {
            left: self.left,
            top: self.top,
            right: self.right,
            bottom: self.bottom,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Item {
    id: i32,
    role: Role,
    /// Where it is drawn. An edit sits inside its field.
    area: Area,
}

/// Places controls from top to bottom. Controls it does not place are hidden.
pub(super) struct Layout {
    hwnd: HWND,
    dc: HDC,
    dpi: i32,
    /// The dialog's own state, from `set_flags`.
    pub(super) flags: u32,
    /// Tighter rows, for screens the window would not fit.
    compact: bool,
    y: i32,
    items: Vec<Item>,
    lines: Vec<Area>,
    marks: Option<Area>,
}

impl Layout {
    fn px(&self, value: i32) -> i32 {
        scale_preview(value, self.dpi)
    }

    fn row(&self) -> i32 {
        self.px(if self.compact { 25 } else { 28 })
    }

    fn left(&self) -> i32 {
        self.px(1) + self.px(MARGIN)
    }

    fn right(&self) -> i32 {
        self.px(WIDTH) - self.left()
    }

    fn fields(&self) -> i32 {
        self.left() + self.px(LABELS)
    }

    pub(super) fn gap(&mut self) {
        self.y += self.px(if self.compact { 4 } else { 8 });
    }

    fn width(&self, text: &str, size: i32, style: Style) -> i32 {
        BarFont::new(self.dpi, size, style).width(self.dc, text)
    }

    fn put(&mut self, id: i32, role: Role, left: i32, right: i32, height: i32) {
        self.items.push(Item {
            id,
            role,
            area: Area {
                left,
                top: self.y,
                right,
                bottom: self.y + height,
            },
        });
    }

    fn line(&mut self) {
        let edge = self.px(1);
        let (top, right) = (self.y, self.px(WIDTH));
        self.lines.push(Area {
            left: 0,
            top,
            right,
            bottom: top + edge,
        });
        self.y += edge;
    }

    fn title(&mut self) {
        self.y = self.px(1);
        let right = self.px(WIDTH) - self.px(1);
        let height = self.px(TITLE_HEIGHT);
        self.put(CLOSE, Role::Close, right - self.px(46), right, height);
        self.y += height;
        self.line();
    }

    /// A strip with an icon and the section's name, and a status at the right.
    pub(super) fn section(&mut self, id: i32, glyph: Glyph, status: Option<(i32, Dot)>) {
        if self.y > self.px(1) + self.px(TITLE_HEIGHT) + self.px(1) {
            self.line();
        }
        let height = self.px(SECTION_HEIGHT);
        let (left, mut right) = (self.px(1), self.px(WIDTH) - self.px(1));
        if let Some((id, dot)) = status {
            let width = self.width(&text(self.hwnd, id), NOTE, Style::Regular);
            let start = right - self.px(MARGIN) - width - self.px(18);
            self.put(id, Role::Status(dot), start, right, height);
            right = start;
        }
        self.put(id, Role::Section(glyph), left, right, height);
        self.y += height;
        self.line();
        self.y += self.px(if self.compact { 5 } else { 10 });
    }

    pub(super) fn end_section(&mut self) {
        self.y += self.px(if self.compact { 6 } else { 12 });
    }

    /// Extra space, in 96-dpi pixels.
    pub(super) fn space(&mut self, value: i32) {
        self.y += self.px(value);
    }

    /// A label on the row that the next call fills.
    pub(super) fn label(&mut self, id: i32) {
        let height = self.row();
        self.put(id, Role::Label, self.left(), self.fields(), height);
    }

    /// A label with a control in the field column.
    pub(super) fn labelled(&mut self, label: i32, id: i32, role: Role) {
        self.label(label);
        self.field(id, role);
    }

    pub(super) fn field(&mut self, id: i32, role: Role) {
        let height = self.row();
        self.put(id, role, self.fields(), self.right(), height);
        self.y += height;
    }

    /// A checkbox in the label column, with an edit or another checkbox beside it.
    pub(super) fn checked_field(&mut self, check: i32, field: i32, role: Role) {
        let height = self.row();
        self.put(
            check,
            Role::Check,
            self.left(),
            self.fields() - self.px(8),
            height,
        );
        self.field(field, role);
    }

    /// Two buttons that fill the field column, the first as wide as its text
    /// when `fit` is set.
    pub(super) fn buttons(&mut self, first: i32, second: i32, fit: bool) {
        let (left, right, gap, height) = (self.fields(), self.right(), self.px(8), self.row());
        let width = if fit {
            self.width(&text(self.hwnd, first), TEXT, Style::Regular) + self.px(18)
        } else {
            (right - left - gap) / 2
        };
        self.put(first, Role::Button, left, left + width, height);
        self.put(second, Role::Button, left + width + gap, right, height);
        self.y += height;
    }

    pub(super) fn edit_and_button(&mut self, edit: i32, button: i32) {
        let (left, right, height) = (self.left(), self.right(), self.row());
        let width = self.width(&text(self.hwnd, button), TEXT, Style::Regular) + self.px(36);
        self.put(edit, Role::Edit, left, right - width - self.px(8), height);
        self.put(button, Role::Button, right - width, right, height);
        self.y += height;
    }

    /// Checkboxes on one row, each as wide as its text.
    pub(super) fn checks(&mut self, ids: &[i32]) {
        let height = self.px(18);
        let mut left = self.left();
        for &id in ids {
            let width = self.width(&text(self.hwnd, id), TEXT, Style::Regular) + self.px(26);
            self.put(id, Role::Check, left, left + width, height);
            left += width + self.px(22);
        }
        self.y += height;
    }

    /// Wrapped text. Takes no space when it is empty.
    pub(super) fn note(&mut self, id: i32, role: Role, at: Column) -> bool {
        let text = text(self.hwnd, id);
        if text.trim().is_empty() {
            return false;
        }
        let left = match at {
            Column::Labels => self.left(),
            Column::Fields => self.fields(),
        };
        let font = BarFont::new(self.dpi, NOTE, Style::Regular);
        let room = self.right() - left;
        let rows = wrap(&text, |part| font.width(self.dc, part) <= room).len();
        let output = matches!(role, Role::Output | Role::OutputError);
        let rows = if output { rows.min(3) } else { rows };
        // An edit needs whole lines of its own font.
        let line = self.px(if output { 17 } else { 16 });
        self.put(id, role, left, self.right(), rows as i32 * line);
        self.y += rows as i32 * line;
        true
    }

    pub(super) fn list(&mut self, id: i32, height: i32) {
        self.put(id, Role::List, self.left(), self.right(), self.px(height));
        self.y += self.px(height);
    }

    /// Room for the voice marks under the microphone.
    pub(super) fn voice(&mut self) {
        let (left, right) = (self.fields(), self.right());
        let top = self.y + self.px(if self.compact { 2 } else { 4 });
        let bottom = top + self.px(light::TALL);
        self.marks = Some(Area {
            // The light starts on the fields' edge, and its glow before it.
            left: left - self.px(light::GLOW),
            top,
            right,
            bottom,
        });
        self.y = bottom - self.px(if self.compact { 2 } else { 0 });
    }

    fn footer_button_width(&self, id: i32) -> i32 {
        let width = self.width(&text(self.hwnd, id), NOTE, Style::Regular);
        (width + self.px(28)).max(self.px(74))
    }

    /// The bottom strip, with buttons at its left and right ends.
    pub(super) fn footer(&mut self, left: &[i32], right: &[(i32, Role)]) {
        self.line();
        let mut x = self.px(1);
        for &id in left {
            let width = self.footer_button_width(id);
            self.put(id, Role::Footer, x, x + width, self.px(FOOTER_HEIGHT));
            x += width;
        }
        self.end_footer(right);
    }

    pub(super) fn version_footer(&mut self, version: i32, update: i32, right: &[(i32, Role)]) {
        self.line();
        let height = self.px(FOOTER_HEIGHT);
        let width = self.width(&text(self.hwnd, version), NOTE, Style::Bold);
        let x = self.left() + width + self.px(MARGIN);
        self.put(version, Role::Version, self.left(), x, height);
        let width = self.width(&text(self.hwnd, update), NOTE, Style::Regular) + self.px(34);
        self.put(update, Role::UpdateAction, x, x + width, height);
        self.end_footer(right);
    }

    fn end_footer(&mut self, right: &[(i32, Role)]) {
        let height = self.px(FOOTER_HEIGHT);
        let mut x = self.px(WIDTH) - self.px(1);
        for &(id, role) in right.iter().rev() {
            let width = self.footer_button_width(id);
            self.put(id, role, x - width, x, height);
            x -= width;
        }
        self.y += height;
        self.line();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Column {
    Labels,
    Fields,
}

/// What a dialog adds to the frame: where its controls go.
pub(super) type Arrange = fn(HWND, &mut Layout);

/// What the voice display shows.
#[derive(Default, PartialEq)]
pub(super) struct Voice {
    pub(super) marks: Vec<Mark>,
    pub(super) particles: Vec<Particle>,
    pub(super) glow: f32,
    /// Whether the microphone is on.
    pub(super) lit: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Theme {
    Graphite,
    Warm,
}

impl Theme {
    fn colors(self, contrast: bool) -> Colors {
        if self == Self::Warm && !contrast {
            Colors {
                ground: warm::PANEL,
                raised: warm::RAISED,
                line: warm::LINE,
                text: warm::TEXT,
                muted: warm::MUTED,
                unlit: warm::LINE,
            }
        } else {
            Colors::current(contrast)
        }
    }
}

struct Frame {
    theme: Theme,
    arrange: Arrange,
    flags: u32,
    dpi: i32,
    height: i32,
    resize_on_restore: bool,
    items: Vec<Item>,
    lines: Vec<Area>,
    marks_area: Option<Area>,
    voice: Voice,
    font: HFONT,
    note_font: HFONT,
}

impl Drop for Frame {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.font);
            DeleteObject(self.note_font);
        }
    }
}

pub(super) fn text(hwnd: HWND, id: i32) -> String {
    window_text(unsafe { GetDlgItem(hwnd, id) })
}

fn window_text(hwnd: HWND) -> String {
    unsafe {
        let mut units = vec![0; GetWindowTextLengthW(hwnd) as usize + 1];
        let length = GetWindowTextW(hwnd, units.as_mut_ptr(), units.len() as i32);
        String::from_utf16_lossy(&units[..length as usize])
    }
}

/// Wraps text at spaces and between Chinese characters. Closing punctuation
/// never starts a row and words are split only when longer than one.
pub(super) fn wrap(text: &str, mut fits: impl FnMut(&str) -> bool) -> Vec<String> {
    let mut rows = Vec::new();
    for paragraph in text.lines() {
        let mut row = String::new();
        for unit in units(paragraph) {
            if fits(&format!("{row}{}", unit.trim_end())) {
                row.push_str(unit);
                continue;
            }
            if !row.is_empty() {
                rows.push(std::mem::take(&mut row).trim_end().to_owned());
            }
            for grapheme in unit.graphemes(true) {
                if !row.is_empty() && !fits(&format!("{row}{}", grapheme.trim_end())) {
                    rows.push(std::mem::take(&mut row));
                }
                row.push_str(grapheme);
            }
        }
        rows.push(row.trim_end().to_owned());
    }
    rows
}

/// The pieces a row can break between, each with its trailing spaces.
fn units(text: &str) -> Vec<&str> {
    let closes = |c: char| "，。、；：？！”’）》…·".contains(c);
    let opens = |c: char| "“‘（《".contains(c);
    let mut units = Vec::new();
    let mut start = 0;
    let mut previous: Option<char> = None;
    for (index, next) in text.char_indices() {
        if let Some(previous) = previous
            && !next.is_whitespace()
            && !closes(next)
            && !opens(previous)
            && (previous.is_whitespace()
                || is_ideographic(previous)
                || is_ideographic(next)
                || opens(next))
        {
            units.push(&text[start..index]);
            start = index;
        }
        previous = Some(next);
    }
    if start < text.len() {
        units.push(&text[start..]);
    }
    units
}

/// Undocumented messages the theme service uses to draw a window's frame.
const WM_NCUAHDRAWCAPTION: u32 = 0x00AE;
const WM_NCUAHDRAWFRAME: u32 = 0x00AF;

/// Gives a dialog the ruled look. Call it first in `WM_INITDIALOG`, then set
/// the texts and call `show`.
pub(super) fn attach(hwnd: HWND, arrange: Arrange, theme: Theme) {
    let frame = Box::new(Frame {
        theme,
        arrange,
        flags: 0,
        dpi: 0,
        height: 0,
        resize_on_restore: false,
        items: Vec::new(),
        lines: Vec::new(),
        marks_area: None,
        voice: Voice::default(),
        font: null_mut(),
        note_font: null_mut(),
    });
    unsafe {
        SetWindowSubclass(
            hwnd,
            Some(frame_proc),
            FRAME_ID,
            Box::into_raw(frame) as usize,
        );
        SetDialogDpiChangeBehavior(hwnd, DDC_DISABLE_ALL, DDC_DISABLE_ALL);
        // Without a frame, one extended pixel keeps the window's shadow.
        let margins = MARGINS {
            cxLeftWidth: 0,
            cxRightWidth: 0,
            cyTopHeight: 1,
            cyBottomHeight: 0,
        };
        DwmExtendFrameIntoClientArea(hwnd, &margins);
        let corners = DWMWCP_DONOTROUND;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            (&corners as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
            size_of_val(&corners) as u32,
        );
        let mut child = GetWindow(hwnd, GW_CHILD);
        while !child.is_null() {
            match class_name(child).as_str() {
                "ListBox" => {
                    SetWindowTheme(child, w!("DarkMode_Explorer"), null());
                }
                "ComboBox" => {
                    SetWindowSubclass(child, Some(combo_proc), COMBO_ID, 0);
                    let mut info = COMBOBOXINFO {
                        cbSize: size_of::<COMBOBOXINFO>() as u32,
                        ..Default::default()
                    };
                    if GetComboBoxInfo(child, &mut info) != 0 {
                        SetWindowTheme(info.hwndList, w!("DarkMode_Explorer"), null());
                    }
                }
                "Button" => {
                    SetWindowSubclass(child, Some(button_proc), BUTTON_ID, 0);
                }
                _ => {}
            }
            child = GetWindow(child, GW_HWNDNEXT);
        }
    }
    set_dpi(hwnd, unsafe { GetDpiForWindow(hwnd) }.max(96) as i32);
}

fn class_name(hwnd: HWND) -> String {
    let mut name = [0; 32];
    let length = unsafe { GetClassNameW(hwnd, name.as_mut_ptr(), name.len() as i32) };
    String::from_utf16_lossy(&name[..length as usize])
}

fn frame<'a>(hwnd: HWND) -> Option<&'a mut Frame> {
    let mut data = 0;
    unsafe {
        (GetWindowSubclass(hwnd, Some(frame_proc), FRAME_ID, &mut data) != 0)
            .then(|| &mut *(data as *mut Frame))
    }
}

fn work_area(hwnd: HWND) -> RECT {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info);
    }
    info.rcWork
}

/// Lays the finished dialog out and centres it on its monitor.
pub(super) fn show(hwnd: HWND) {
    relayout(hwnd);
    let work = work_area(hwnd);
    let mut window = RECT::default();
    unsafe {
        GetWindowRect(hwnd, &mut window);
        SetWindowPos(
            hwnd,
            null_mut(),
            (work.left + work.right - (window.right - window.left)) / 2,
            ((work.top + work.bottom - (window.bottom - window.top)) / 2).max(work.top),
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// Windows' own text drawing, for the edits. It finds a good Chinese face only
/// beside its own Segoe UI.
fn edit_font(dpi: i32, size: i32) -> HFONT {
    let mut font = LOGFONTW {
        lfHeight: -((size * dpi + 480) / 960),
        lfWeight: FW_NORMAL as i32,
        lfCharSet: DEFAULT_CHARSET,
        lfQuality: CLEARTYPE_NATURAL_QUALITY as u8,
        ..Default::default()
    };
    for (slot, unit) in font.lfFaceName.iter_mut().zip("Segoe UI".encode_utf16()) {
        *slot = unit;
    }
    unsafe { CreateFontIndirectW(&font) }
}

pub(super) fn set_dpi(hwnd: HWND, dpi: i32) {
    let Some(frame) = frame(hwnd) else { return };
    let previous = [frame.font, frame.note_font];
    frame.dpi = dpi;
    frame.font = edit_font(dpi, TEXT);
    frame.note_font = edit_font(dpi, NOTE);
    frame.items.clear();
    relayout(hwnd);
    for font in previous {
        unsafe { DeleteObject(font) };
    }
}

/// Records the dialog's state for its layout.
pub(super) fn set_flags(hwnd: HWND, flags: u32) {
    if let Some(frame) = frame(hwnd) {
        frame.flags = flags;
    }
}

/// Runs the dialog's layout again and moves what changed. Call it after a
/// text, a state or a message changes.
pub(super) fn relayout(hwnd: HWND) {
    let Some(frame) = frame(hwnd) else { return };
    let work = work_area(hwnd);
    let arrange = |compact| {
        let dc = unsafe { GetDC(hwnd) };
        let mut layout = Layout {
            hwnd,
            dc,
            dpi: frame.dpi,
            flags: frame.flags,
            compact,
            y: 0,
            items: Vec::new(),
            lines: Vec::new(),
            marks: None,
        };
        layout.title();
        (frame.arrange)(hwnd, &mut layout);
        unsafe { ReleaseDC(hwnd, dc) };
        layout
    };
    let mut layout = arrange(false);
    if layout.y > work.bottom - work.top {
        layout = arrange(true);
    }
    if layout.items == frame.items && layout.lines == frame.lines && layout.y == frame.height {
        return;
    }
    let first = frame.items.is_empty();
    frame.items = layout.items;
    frame.lines = layout.lines;
    frame.marks_area = layout.marks;
    frame.height = layout.y;
    // A minimized HWND has a separate normal rectangle. Keep its controls
    // current, but defer sizing the frame until Windows restores that rectangle.
    let minimized = unsafe { IsIconic(hwnd) != 0 };
    frame.resize_on_restore = minimized;
    let (dpi, font, note_font) = (frame.dpi, frame.font, frame.note_font);
    let items = frame.items.clone();
    unsafe {
        // Grow the window first, so no control starts outside it.
        if !minimized {
            size_to_layout(hwnd, work, dpi, layout.y, first);
        }
        let mut child = GetWindow(hwnd, GW_CHILD);
        while !child.is_null() {
            let id = GetDlgCtrlID(child);
            if !items.iter().any(|item| item.id == id) {
                ShowWindow(child, SW_HIDE);
            }
            child = GetWindow(child, GW_HWNDNEXT);
        }
        for item in &items {
            let control = GetDlgItem(hwnd, item.id);
            if first {
                let font = if matches!(item.role, Role::Output | Role::OutputError) {
                    note_font
                } else {
                    font
                };
                SendMessageW(control, WM_SETFONT, font as WPARAM, 0);
            }
            let area = control_area(item, dpi);
            let mut height = area.bottom - area.top;
            if item.role == Role::Combo {
                // The face is this tall plus the native border. The list below it
                // takes the height given here.
                let border = 2 * GetSystemMetricsForDpi(SM_CYFIXEDFRAME, dpi as u32);
                SendMessageW(
                    control,
                    CB_SETITEMHEIGHT,
                    usize::MAX,
                    (height - border) as LPARAM,
                );
                SendMessageW(
                    control,
                    CB_SETITEMHEIGHT,
                    0,
                    scale_preview(24, dpi) as LPARAM,
                );
                height += scale_preview(24 * 8, dpi);
            } else if item.role == Role::List {
                SendMessageW(
                    control,
                    LB_SETITEMHEIGHT,
                    0,
                    scale_preview(24, dpi) as LPARAM,
                );
            }
            SetWindowPos(
                control,
                null_mut(),
                area.left,
                area.top,
                area.right - area.left,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            if item.role == Role::Combo {
                fit_combo(control, area.bottom - area.top);
            } else if matches!(item.role, Role::Output | Role::OutputError) {
                // Text starts at the edge, like the notes around it.
                let inside = RECT {
                    left: 0,
                    top: 0,
                    right: area.right - area.left,
                    bottom: height,
                };
                SendMessageW(control, EM_SETRECT, 0, &inside as *const RECT as LPARAM);
            }
        }
        RedrawWindow(hwnd, null(), null_mut(), RDW_INVALIDATE | RDW_ALLCHILDREN);
    }
}

fn size_to_layout(hwnd: HWND, work: RECT, dpi: i32, height: i32, first: bool) {
    unsafe {
        let mut window = RECT::default();
        GetWindowRect(hwnd, &mut window);
        let top = window.top.min(work.bottom - height).max(work.top);
        SetWindowPos(
            hwnd,
            null_mut(),
            window.left,
            if first { window.top } else { top },
            scale_preview(WIDTH, dpi),
            height,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

/// Corrects the face's height, because its border differs between versions.
fn fit_combo(control: HWND, wanted: i32) {
    unsafe {
        let mut bounds = RECT::default();
        GetWindowRect(control, &mut bounds);
        let item = SendMessageW(control, CB_GETITEMHEIGHT, usize::MAX, 0) as i32;
        let off = wanted - (bounds.bottom - bounds.top);
        if off != 0 {
            SendMessageW(
                control,
                CB_SETITEMHEIGHT,
                usize::MAX,
                (item + off) as LPARAM,
            );
        }
    }
}

/// An edit is centred inside its drawn field, and a list sits inside its line.
fn control_area(item: &Item, dpi: i32) -> Area {
    let px = |value| scale_preview(value, dpi);
    let area = item.area;
    match item.role {
        Role::Edit => {
            let height = px(18);
            let top = area.top + (area.bottom - area.top - height) / 2;
            Area {
                left: area.left + px(9),
                top,
                right: area.right - px(9),
                bottom: top + height,
            }
        }
        Role::List => Area {
            left: area.left + px(1),
            top: area.top + px(1),
            right: area.right - px(1),
            bottom: area.bottom - px(1),
        },
        _ => area,
    }
}

/// Updates the voice display, and redraws only it.
pub(super) fn set_voice(hwnd: HWND, voice: Voice) {
    if let Some(frame) = frame(hwnd)
        && frame.voice != voice
        && let Some(area) = frame.marks_area
    {
        // The title's light follows the microphone too.
        let title = frame.voice.lit != voice.lit;
        frame.voice = voice;
        unsafe { InvalidateRect(hwnd, &area.rect(), 0) };
        if title {
            let strip = title_light(frame.dpi);
            unsafe { InvalidateRect(hwnd, &strip, 0) };
        }
    }
}

/// The light in the title strip, with room for its glow.
fn title_light(dpi: i32) -> RECT {
    let px = |value| scale_preview(value, dpi);
    let top = px(1) + (px(TITLE_HEIGHT) - px(light::TALL)) / 2;
    let left = px(1) + px(MARGIN) - px(light::GLOW);
    RECT {
        left,
        top,
        right: left + px(light::TALL),
        bottom: top + px(light::TALL),
    }
}

pub(super) fn mark_count(hwnd: HWND) -> usize {
    frame(hwnd)
        .and_then(|frame| {
            let area = frame.marks_area?;
            let px = |value| scale_preview(value, frame.dpi);
            let span = area.right - area.left - px(DISPLAY_LEFT) - px(2);
            Some((span / px(DOT_PITCH) + 1) as usize)
        })
        .unwrap_or(0)
}

fn focus_shown(hwnd: HWND, control: HWND) -> bool {
    unsafe {
        GetFocus() == control
            && SendMessageW(hwnd, WM_QUERYUISTATE, 0, 0) as u32 & UISF_HIDEFOCUS == 0
    }
}

fn outline(dc: HDC, area: RECT, width: i32, color: COLORREF) {
    let RECT {
        left,
        top,
        right,
        bottom,
    } = area;
    for rect in [
        RECT {
            bottom: top + width,
            ..area
        },
        RECT {
            top: bottom - width,
            ..area
        },
        RECT {
            right: left + width,
            ..area
        },
        RECT {
            left: right - width,
            ..area
        },
    ] {
        fill(dc, rect, color);
    }
}

fn draw_frame(hwnd: HWND, dc: HDC) {
    let Some(frame) = frame(hwnd) else { return };
    let dpi = frame.dpi;
    let px = |value| scale_preview(value, dpi);
    let contrast = high_contrast();
    let warm = frame.theme == Theme::Warm && !contrast;
    let colors = frame.theme.colors(contrast);
    let mut area = RECT::default();
    unsafe { GetClientRect(hwnd, &mut area) };
    let edge = px(1);
    if warm {
        fill(dc, area, colors.ground);
        outline(dc, area, edge, warm::RIM);
    } else {
        rim(dc, area, edge, contrast);
    }
    let title = RECT {
        left: edge,
        top: edge,
        right: area.right - edge,
        bottom: edge + px(TITLE_HEIGHT),
    };
    let (ground, ink) = title_colors(contrast, warm);
    fill(dc, title, ground);
    let font = BarFont::new(dpi, TEXT, Style::Bold);
    let name = window_text(hwnd);
    let mut left = edge + px(MARGIN);
    let light = title_light(dpi);
    Display {
        marks: &[],
        particles: &[],
        glow: 0.0,
        lit: frame.voice.lit,
    }
    .draw(
        dc,
        light,
        dpi,
        contrast,
        if warm {
            warm::LAMP
        } else {
            light_color(contrast)
        },
        &colors,
    );
    left += px(light::TALL - 2 * light::GLOW) + px(9);
    let free = (
        left + font.ink_width(dc, &name) + px(9),
        title.right - px(46),
    );
    let faint = if contrast {
        colors.line
    } else if warm {
        warm::LEADER
    } else {
        palette::BUTTON_LINE
    };
    draw_leader(dc, dpi, title.top, free, [faint, ground]);
    font.draw_flush(dc, &name, left, title.top, title.bottom, ink);
    for line in &frame.lines {
        fill(dc, line.rect(), colors.line);
    }
    for item in &frame.items {
        if matches!(item.role, Role::Edit | Role::List) {
            let control = unsafe { GetDlgItem(hwnd, item.id) };
            let focused = unsafe { GetFocus() } == control;
            fill(dc, item.area.rect(), field_ground(contrast));
            let line = if focused { colors.text } else { colors.line };
            outline(dc, item.area.rect(), edge, line);
        }
    }
    if let Some(area) = frame.marks_area {
        let voice = &frame.voice;
        Display {
            marks: &voice.marks,
            particles: &voice.particles,
            glow: voice.glow,
            lit: voice.lit,
        }
        .draw(
            dc,
            area.rect(),
            dpi,
            contrast,
            light_color(contrast),
            &colors,
        );
    }
}

fn light_color(contrast: bool) -> COLORREF {
    if contrast {
        unsafe { GetSysColor(COLOR_HIGHLIGHT) }
    } else {
        palette::RED
    }
}

fn title_colors(contrast: bool, warm: bool) -> (COLORREF, COLORREF) {
    if contrast {
        unsafe {
            (
                GetSysColor(COLOR_HIGHLIGHT),
                GetSysColor(COLOR_HIGHLIGHTTEXT),
            )
        }
    } else if warm {
        (warm::TITLE, warm::TITLE_INK)
    } else {
        (palette::GROUND, palette::TEXT)
    }
}

fn field_ground(contrast: bool) -> COLORREF {
    if contrast {
        unsafe { GetSysColor(COLOR_WINDOW) }
    } else {
        palette::FIELD
    }
}

fn field_ink(contrast: bool) -> COLORREF {
    if contrast {
        unsafe { GetSysColor(COLOR_WINDOWTEXT) }
    } else {
        palette::TEXT
    }
}

fn error_ink(contrast: bool) -> COLORREF {
    if contrast {
        unsafe { GetSysColor(COLOR_BTNTEXT) }
    } else {
        palette::DANGER
    }
}

/// Width of a section's icon cell: the icon with the same space on both sides
/// at every scale, before `ICON_SHIFT`.
fn section_cell(glyph: Glyph, dpi: i32) -> i32 {
    scale_preview(glyph.size(), dpi) + 2 * scale_preview(7, dpi)
}

/// Labels, notes and section strips.
fn draw_static(control: HWND, dc: HDC, role: Role, dpi: i32, theme: Theme) {
    let px = |value| scale_preview(value, dpi);
    let contrast = high_contrast();
    let colors = theme.colors(contrast);
    let mut area = RECT::default();
    unsafe { GetClientRect(control, &mut area) };
    let content = window_text(control);
    match role {
        Role::Section(glyph) => {
            fill(dc, area, colors.raised);
            let size = px(glyph.size());
            let cell = section_cell(glyph, dpi);
            fill(
                dc,
                RECT {
                    left: cell,
                    right: cell + px(1),
                    ..area
                },
                colors.line,
            );
            let ink = if contrast { colors.text } else { palette::ICON };
            let left = (cell - size) / 2 + px(ICON_SHIFT);
            glyph.draw(dc, left, (area.bottom - size) / 2, dpi, ink);
            BarFont::new(dpi, TEXT, Style::Bold).draw_flush(
                dc,
                &content,
                cell + px(1) + px(8),
                0,
                area.bottom,
                colors.text,
            );
        }
        Role::Status(dot) => {
            fill(dc, area, colors.raised);
            let font = BarFont::new(dpi, NOTE, Style::Regular);
            let left = area.right - px(MARGIN) - font.ink_width(dc, &content);
            let ink = if dot == Dot::Error {
                error_ink(contrast)
            } else {
                colors.muted
            };
            if dot == Dot::On {
                let size = light::DOT;
                let color = if contrast { colors.text } else { palette::OK };
                let top = (area.bottom - px(size)) / 2;
                light::draw_dot(dc, left - px(7 + size), top, dpi, color);
            }
            font.draw_flush(dc, &content, left, 0, area.bottom, ink);
        }
        Role::Version => {
            fill(dc, area, colors.ground);
            // Keep one accessible static label, with two type weights.
            let (label, value) = content.split_once(' ').unwrap_or(("", &content));
            let font = BarFont::new(dpi, NOTE, Style::Regular);
            font.draw_flush(dc, label, 0, 0, area.bottom, colors.muted);
            let x = font.ink_width(dc, label) + px(6);
            BarFont::new(dpi, NOTE, Style::Bold).draw_flush(
                dc,
                value,
                x,
                0,
                area.bottom,
                colors.text,
            );
        }
        Role::Label => {
            fill(dc, area, colors.ground);
            let font = BarFont::new(dpi, TEXT, Style::Regular);
            font.draw_flush(dc, &content, 0, 0, area.bottom, colors.text);
        }
        _ => {
            fill(dc, area, colors.ground);
            let font = BarFont::new(dpi, NOTE, Style::Regular);
            let ink = if role == Role::Error {
                error_ink(contrast)
            } else {
                colors.muted
            };
            let rows = wrap(&content, |part| font.width(dc, part) <= area.right);
            for (index, row) in rows.iter().enumerate() {
                let top = index as i32 * px(16);
                font.draw_flush(dc, row, 0, top, top + px(16), ink);
            }
        }
    }
}

struct ButtonState {
    hot: bool,
    pressed: bool,
    disabled: bool,
    focused: bool,
}

fn draw_button(control: HWND, dc: HDC, role: Role, dpi: i32, theme: Theme, state: ButtonState) {
    let px = |value| scale_preview(value, dpi);
    let contrast = high_contrast();
    let warm = theme == Theme::Warm && !contrast;
    let colors = theme.colors(contrast);
    let hover = if warm {
        warm::BUTTON_LINE
    } else {
        palette::HOVER
    };
    let edge = px(1);
    let mut area = RECT::default();
    unsafe { GetClientRect(control, &mut area) };
    let content = window_text(control);
    let active = state.hot || state.pressed;
    let (raised, ink) = match (contrast, active) {
        (true, true) => unsafe {
            (
                GetSysColor(COLOR_HIGHLIGHT),
                GetSysColor(COLOR_HIGHLIGHTTEXT),
            )
        },
        (true, false) => (colors.raised, colors.text),
        (false, _) => (
            match (state.pressed, state.hot) {
                (true, _) => palette::FIELD,
                (_, true) => hover,
                _ if matches!(role, Role::Footer | Role::Save) => colors.ground,
                _ if warm => warm::BUTTON,
                _ => palette::BUTTON,
            },
            colors.text,
        ),
    };
    let ink = match (state.disabled, contrast) {
        (true, true) => unsafe { GetSysColor(COLOR_GRAYTEXT) },
        (true, false) if warm => palette::blend(colors.ground, colors.text, 50),
        (true, false) => palette::DISABLED,
        _ => ink,
    };
    let centred = |font: &BarFont, ink| {
        let width = font.ink_width(dc, &content);
        let left = (area.right - width) / 2;
        font.draw_flush(dc, &content, left, 0, area.bottom, ink);
        (left, left + width)
    };
    match role {
        Role::Check => {
            fill(dc, area, colors.ground);
            let size = px(14);
            let top = (area.bottom - size) / 2;
            let square = RECT {
                left: 0,
                top,
                right: size,
                bottom: top + size,
            };
            let on = unsafe { SendMessageW(control, BM_GETCHECK, 0, 0) } != 0;
            let (box_ground, box_line) = match (on, contrast) {
                _ if state.disabled => (field_ground(contrast), colors.line),
                (true, _) => (colors.text, colors.text),
                (false, true) => (field_ground(true), colors.line),
                (false, false) if active => (hover, colors.muted),
                (false, false) => (palette::FIELD, palette::CHECK_LINE),
            };
            fill(dc, square, box_ground);
            outline(dc, square, edge, box_line);
            if on {
                let tick = if state.disabled { ink } else { colors.raised };
                Glyph::Tick.draw(dc, 0, top, dpi, tick);
            }
            let font = BarFont::new(dpi, TEXT, Style::Regular);
            let text_ink = if state.disabled { ink } else { colors.text };
            font.draw_flush(dc, &content, px(22), 0, area.bottom, text_ink);
            if state.focused {
                let width = px(22) + font.width(dc, &content) + px(3);
                outline(
                    dc,
                    RECT {
                        left: px(19),
                        right: width.min(area.right),
                        ..area
                    },
                    edge,
                    colors.text,
                );
            }
        }
        Role::Close => {
            let (ground, title_ink) = title_colors(contrast, warm);
            let ground = match (active, contrast) {
                (true, false) => hover,
                _ => ground,
            };
            fill(dc, area, ground);
            let line = if contrast {
                title_ink
            } else if warm {
                warm::TITLE_LINE
            } else {
                colors.line
            };
            fill(
                dc,
                RECT {
                    right: edge,
                    ..area
                },
                line,
            );
            let size = px(14);
            Glyph::Close.draw(
                dc,
                edge + (area.right - edge - size) / 2,
                (area.bottom - size) / 2,
                dpi,
                title_ink,
            );
        }
        Role::UpdateAction => {
            fill(dc, area, colors.ground);
            let inset = px(4);
            let inner = RECT {
                left: inset,
                top: inset,
                right: area.right - inset,
                bottom: area.bottom - inset,
            };
            if active || contrast {
                fill(dc, inner, raised);
            }
            let font = BarFont::new(dpi, NOTE, Style::Regular);
            let (left, right) = centred(&font, ink);
            if !state.disabled {
                let top = font.baseline(dc, area.bottom) + px(4);
                let underline = RECT {
                    left,
                    top,
                    right,
                    bottom: top + edge,
                };
                let color = if active || contrast {
                    ink
                } else {
                    colors.muted
                };
                fill(dc, underline, color);
            }
            if state.focused {
                outline(dc, inner, edge, ink);
            }
        }
        Role::Footer | Role::Save => {
            let save = role == Role::Save && !contrast && !state.disabled;
            let (ground, ink) = if save {
                (
                    if active {
                        palette::SAVE_HOVER
                    } else {
                        palette::TEXT
                    },
                    palette::GROUND,
                )
            } else {
                (raised, ink)
            };
            fill(dc, area, ground);
            let mut parent = RECT::default();
            let mut place = RECT::default();
            unsafe {
                GetClientRect(GetParent(control), &mut parent);
                GetWindowRect(control, &mut place);
                MapWindowPoints(
                    null_mut(),
                    GetParent(control),
                    (&mut place as *mut RECT).cast(),
                    2,
                );
            }
            // The line is on the side towards the empty middle of the strip.
            let line = if place.left < parent.right / 2 && place.right < parent.right - edge {
                RECT {
                    left: area.right - edge,
                    ..area
                }
            } else {
                RECT {
                    right: edge,
                    ..area
                }
            };
            if !save {
                fill(dc, line, colors.line);
            }
            let style = if role == Role::Save {
                Style::Bold
            } else {
                Style::Regular
            };
            centred(&BarFont::new(dpi, NOTE, style), ink);
            if state.focused {
                let inner = RECT {
                    left: px(3),
                    top: px(3),
                    right: area.right - px(3),
                    bottom: area.bottom - px(3),
                };
                outline(dc, inner, edge, ink);
            }
        }
        Role::Shortcut => draw_shortcut(dc, area, &content, dpi, &state),
        _ => {
            fill(dc, area, raised);
            let line = match (state.focused, contrast) {
                (true, _) => colors.text,
                (_, true) => colors.line,
                _ if warm => warm::BUTTON_LINE,
                _ => palette::BUTTON_LINE,
            };
            outline(dc, area, edge, line);
            centred(&BarFont::new(dpi, TEXT, Style::Regular), ink);
        }
    }
}

/// Keycaps, or a field with the prompt while a shortcut is captured.
fn draw_shortcut(dc: HDC, area: RECT, content: &str, dpi: i32, state: &ButtonState) {
    let px = |value| scale_preview(value, dpi);
    let contrast = high_contrast();
    let colors = Colors::current(contrast);
    let edge = px(1);
    if content.parse::<Hotkey>().is_err() {
        fill(dc, area, field_ground(contrast));
        let line = if contrast { colors.text } else { palette::RED };
        outline(dc, area, edge, line);
        BarFont::new(dpi, TEXT, Style::Regular).draw(
            dc,
            content,
            px(10),
            0,
            area.bottom,
            field_ink(contrast),
        );
        return;
    }
    fill(dc, area, colors.ground);
    let font = BarFont::new(dpi, TEXT, Style::Regular);
    let mut left = 0;
    for key in content.split('+') {
        let top = (area.bottom - px(KEY_HEIGHT)) / 2;
        let cap = RECT {
            left,
            top,
            right: left + key_width(dc, &font, key, dpi),
            bottom: top + px(KEY_HEIGHT),
        };
        let ground = if state.hot && !contrast {
            palette::HOVER
        } else {
            colors.ground
        };
        fill(dc, cap, ground);
        let line = if state.focused || (state.hot && !contrast) {
            colors.muted
        } else if contrast {
            colors.line
        } else {
            palette::BUTTON_LINE
        };
        outline(dc, cap, edge, line);
        let text_left = left + (cap.right - left - font.ink_width(dc, key)) / 2;
        font.draw_flush(dc, key, text_left, 0, area.bottom, colors.muted);
        left = cap.right + px(KEY_GAP);
    }
    if state.focused {
        let ring = RECT {
            left: 0,
            top: area.bottom - edge,
            right: left - px(KEY_GAP),
            bottom: area.bottom,
        };
        fill(dc, ring, colors.text);
    }
}

/// A row of a combo box or of the word list.
fn draw_row(item: &DRAWITEMSTRUCT, dpi: i32, theme: Theme) {
    let px = |value| scale_preview(value, dpi);
    let contrast = high_contrast();
    let face = item.itemState & ODS_COMBOBOXEDIT != 0;
    if face {
        // `combo_proc` draws the face.
        draw_combo(item.hwndItem, unsafe { GetDC(item.hwndItem) }, true);
        return;
    }
    let selected = item.itemState & ODS_SELECTED != 0;
    let (ground, ink) = match (selected, contrast) {
        (true, true) => unsafe {
            (
                GetSysColor(COLOR_HIGHLIGHT),
                GetSysColor(COLOR_HIGHLIGHTTEXT),
            )
        },
        (true, false) if theme == Theme::Warm => (warm::BUTTON_LINE, warm::TEXT),
        (true, false) => (palette::HOVER, palette::TEXT),
        _ => (field_ground(contrast), field_ink(contrast)),
    };
    fill(item.hDC, item.rcItem, ground);
    if item.itemID == u32::MAX {
        return;
    }
    let (length, read) = if item.CtlType == ODT_LISTBOX {
        (LB_GETTEXTLEN, LB_GETTEXT)
    } else {
        (CB_GETLBTEXTLEN, CB_GETLBTEXT)
    };
    let content = unsafe {
        let count = SendMessageW(item.hwndItem, length, item.itemID as usize, 0).max(0);
        let mut units = vec![0u16; count as usize + 1];
        let count = SendMessageW(
            item.hwndItem,
            read,
            item.itemID as usize,
            units.as_mut_ptr() as LPARAM,
        );
        String::from_utf16_lossy(&units[..count.max(0) as usize])
    };
    let RECT {
        left, top, bottom, ..
    } = item.rcItem;
    if selected && !contrast {
        fill(
            item.hDC,
            RECT {
                right: left + px(2),
                ..item.rcItem
            },
            palette::RED,
        );
    }
    BarFont::new(dpi, TEXT, Style::Regular).draw(
        item.hDC,
        &content,
        left + px(10),
        top,
        bottom,
        ink,
    );
}

/// The closed combo box: a field with a chevron.
fn draw_combo(control: HWND, dc: HDC, release: bool) {
    unsafe {
        let parent = GetParent(control);
        let dpi = frame(parent).map_or(96, |frame| frame.dpi);
        let px = |value| scale_preview(value, dpi);
        let contrast = high_contrast();
        let colors = Colors::current(contrast);
        let mut area = RECT::default();
        GetClientRect(control, &mut area);
        fill(dc, area, field_ground(contrast));
        let line = if GetFocus() == control {
            colors.text
        } else {
            colors.line
        };
        outline(dc, area, px(1), line);
        let font = BarFont::new(dpi, TEXT, Style::Regular);
        let room = area.right - px(10) - px(30);
        let mut content = window_text(control);
        if font.width(dc, &content) > room {
            while !content.is_empty() && font.width(dc, &format!("{content}…")) > room {
                content.pop();
            }
            content.push('…');
        }
        font.draw(dc, &content, px(10), 0, area.bottom, field_ink(contrast));
        let size = px(14);
        Glyph::Down.draw(
            dc,
            area.right - px(8) - size,
            (area.bottom - size) / 2,
            dpi,
            colors.muted,
        );
        if release {
            ReleaseDC(control, dc);
        }
    }
}

fn paint_button(control: HWND, dc: HDC) {
    unsafe {
        let parent = GetParent(control);
        let id = GetDlgCtrlID(control);
        let Some((role, dpi, theme)) = frame(parent).and_then(|frame| {
            let item = frame.items.iter().find(|item| item.id == id)?;
            Some((item.role, frame.dpi, frame.theme))
        }) else {
            return;
        };
        let bits = SendMessageW(control, BM_GETSTATE, 0, 0) as u32;
        let state = ButtonState {
            hot: bits & BST_HOT != 0,
            pressed: bits & BST_PUSHED != 0,
            disabled: IsWindowEnabled(control) == 0,
            focused: focus_shown(parent, control),
        };
        draw_button(control, dc, role, dpi, theme, state);
    }
}

/// Paints a button without the themed fade between its states.
unsafe extern "system" fn button_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                paint_preview_window(hwnd, paint_button);
                0
            }
            WM_PRINTCLIENT => {
                paint_button(hwnd, wp as HDC);
                0
            }
            WM_ERASEBKGND => 1,
            WM_NCDESTROY => {
                RemoveWindowSubclass(hwnd, Some(button_proc), id);
                DefSubclassProc(hwnd, msg, wp, lp)
            }
            _ => {
                let state = || SendMessageW(hwnd, BM_GETSTATE, 0, 0);
                let watched = matches!(
                    msg,
                    WM_MOUSEMOVE
                        | WM_MOUSELEAVE
                        | WM_LBUTTONDOWN
                        | WM_LBUTTONUP
                        | WM_KEYDOWN
                        | WM_KEYUP
                        | WM_SETFOCUS
                        | WM_KILLFOCUS
                        | WM_UPDATEUISTATE
                        | WM_ENABLE
                        | WM_SETTEXT
                        | BM_SETCHECK
                        | BM_SETSTATE
                );
                let before = if watched { state() } else { 0 };
                let result = DefSubclassProc(hwnd, msg, wp, lp);
                if watched && (msg != WM_MOUSEMOVE || state() != before) {
                    InvalidateRect(hwnd, null(), 0);
                }
                result
            }
        }
    }
}

unsafe extern "system" fn combo_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                paint_preview_window(hwnd, |hwnd, dc| draw_combo(hwnd, dc, false));
                0
            }
            WM_PRINTCLIENT => {
                draw_combo(hwnd, wp as HDC, false);
                0
            }
            WM_ERASEBKGND => 1,
            WM_NCDESTROY => {
                RemoveWindowSubclass(hwnd, Some(combo_proc), id);
                DefSubclassProc(hwnd, msg, wp, lp)
            }
            WM_SETFOCUS | WM_KILLFOCUS | WM_MOUSELEAVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
                let result = DefSubclassProc(hwnd, msg, wp, lp);
                InvalidateRect(hwnd, null(), 0);
                result
            }
            _ => DefSubclassProc(hwnd, msg, wp, lp),
        }
    }
}

unsafe extern "system" fn frame_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    unsafe {
        let role = |control: HWND| {
            let id = GetDlgCtrlID(control);
            frame(hwnd)?
                .items
                .iter()
                .find(|item| item.id == id)
                .map(|item| item.role)
        };
        let (dpi, theme) =
            frame(hwnd).map_or((96, Theme::Graphite), |frame| (frame.dpi, frame.theme));
        match msg {
            // The client area covers the whole window. DFlow draws the frame.
            WM_NCCALCSIZE if wp != 0 => return 0,
            // Windows would paint its own basic frame over ours for these.
            WM_NCPAINT | WM_NCUAHDRAWCAPTION | WM_NCUAHDRAWFRAME => return 0,
            WM_NCACTIVATE => return 1,
            WM_NCHITTEST => {
                let mut point = POINT {
                    x: i32::from(lp as i16),
                    y: i32::from((lp >> 16) as i16),
                };
                ScreenToClient(hwnd, &mut point);
                let title = scale_preview(1 + TITLE_HEIGHT, dpi);
                return if point.y < title { HTCAPTION } else { HTCLIENT } as LRESULT;
            }
            WM_ERASEBKGND => return 1,
            WM_PAINT => {
                paint_preview_window(hwnd, draw_frame);
                return 0;
            }
            WM_PRINTCLIENT => {
                draw_frame(hwnd, wp as HDC);
                return 0;
            }
            WM_SETTEXT | WM_SETICON => {
                // Windows draws its caption here too, but only on a visible window.
                let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
                let shown = style & WS_VISIBLE as isize != 0;
                if shown {
                    SetWindowLongPtrW(hwnd, GWL_STYLE, style & !(WS_VISIBLE as isize));
                }
                let result = DefSubclassProc(hwnd, msg, wp, lp);
                if shown {
                    SetWindowLongPtrW(hwnd, GWL_STYLE, style);
                }
                InvalidateRect(hwnd, null(), 0);
                return result;
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC | WM_CTLCOLORLISTBOX | WM_CTLCOLORBTN => {
                let contrast = high_contrast();
                let role = role(lp as HWND);
                let output = matches!(role, Some(Role::Output | Role::OutputError));
                let (ground, ink) = if msg == WM_CTLCOLORBTN || output {
                    let colors = theme.colors(contrast);
                    let ink = if role == Some(Role::OutputError) {
                        error_ink(contrast)
                    } else {
                        colors.muted
                    };
                    (colors.ground, ink)
                } else {
                    (field_ground(contrast), field_ink(contrast))
                };
                let dc = wp as HDC;
                SetTextColor(dc, ink);
                SetBkColor(dc, ground);
                SetDCBrushColor(dc, ground);
                return GetStockObject(DC_BRUSH) as LRESULT;
            }
            WM_DRAWITEM => {
                let item = &*(lp as *const DRAWITEMSTRUCT);
                if item.CtlType == ODT_STATIC {
                    if let Some(role) = role(item.hwndItem) {
                        draw_static(item.hwndItem, item.hDC, role, dpi, theme);
                    }
                } else {
                    draw_row(item, dpi, theme);
                }
                return 1;
            }
            WM_NOTIFY => {
                let header = &*(lp as *const NMHDR);
                if header.code == NM_CUSTOMDRAW && role(header.hwndFrom).is_some() {
                    // For the times Windows paints a button outside WM_PAINT.
                    paint_button(header.hwndFrom, (*(lp as *const NMCUSTOMDRAW)).hdc);
                    return CDRF_SKIPDEFAULT as LRESULT;
                }
            }
            WM_COMMAND => {
                let (command, code) = ((wp & 0xffff) as i32, (wp >> 16) as u32);
                if command == CLOSE && code == BN_CLICKED {
                    PostMessageW(hwnd, WM_COMMAND, IDCANCEL as WPARAM, 0);
                    return 0;
                }
                if matches!(
                    code,
                    EN_SETFOCUS | EN_KILLFOCUS | LBN_SETFOCUS | LBN_KILLFOCUS
                ) && matches!(role(lp as HWND), Some(Role::Edit | Role::List))
                    && let Some(item) = frame(hwnd)
                        .and_then(|frame| frame.items.iter().find(|item| item.id == command))
                {
                    InvalidateRect(hwnd, &item.area.rect(), 0);
                }
            }
            // A click on a field's padding belongs to its edit.
            WM_LBUTTONDOWN => {
                let point = (i32::from(lp as i16), i32::from((lp >> 16) as i16));
                let hit = frame(hwnd).and_then(|frame| {
                    frame.items.iter().find(|item| {
                        item.role == Role::Edit
                            && (item.area.left..item.area.right).contains(&point.0)
                            && (item.area.top..item.area.bottom).contains(&point.1)
                    })
                });
                if let Some(item) = hit {
                    SetFocus(GetDlgItem(hwnd, item.id));
                }
            }
            WM_SIZE if wp == SIZE_RESTORED as WPARAM => {
                // SetWindowPos can send WM_SIZE again. Consume the flag and
                // release the frame borrow before making any native calls.
                if let Some(height) = frame(hwnd).and_then(|frame| {
                    std::mem::take(&mut frame.resize_on_restore).then_some(frame.height)
                }) {
                    size_to_layout(hwnd, work_area(hwnd), dpi, height, false);
                }
            }
            WM_DPICHANGED => {
                let place = &*(lp as *const RECT);
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    place.left,
                    place.top,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
                set_dpi(hwnd, (wp & 0xffff) as i32);
                return 0;
            }
            WM_SETTINGCHANGE | WM_SYSCOLORCHANGE | WM_THEMECHANGED => {
                RedrawWindow(hwnd, null(), null_mut(), RDW_INVALIDATE | RDW_ALLCHILDREN);
            }
            WM_NCDESTROY => {
                RemoveWindowSubclass(hwnd, Some(frame_proc), id);
                drop(Box::from_raw(data as *mut Frame));
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

/// Sets a control's text, and redraws it only when the text changed.
pub(super) fn set_text(hwnd: HWND, id: i32, value: &str) {
    if text(hwnd, id) != value {
        unsafe {
            let control = GetDlgItem(hwnd, id);
            SetWindowTextW(control, wide(value).as_ptr());
            InvalidateRect(control, null(), 0);
        }
    }
}

#[cfg(test)]
pub(super) fn assert_update_action(control: HWND, dpi: i32, enabled: bool) {
    let mut area = RECT::default();
    let font = BarFont::new(dpi, NOTE, Style::Regular);
    let colors = Colors::current(high_contrast());
    let (ink, row) = unsafe {
        assert_ne!(GetClientRect(control, &mut area), 0);
        assert!(area.right > 0 && area.bottom > 0);
        let screen = GetDC(control);
        let dc = CreateCompatibleDC(screen);
        let bitmap = CreateCompatibleBitmap(screen, area.right, area.bottom);
        let previous = SelectObject(dc, bitmap);
        SendMessageW(control, WM_PRINTCLIENT, dc as WPARAM, 0);
        let width = font.ink_width(dc, &window_text(control));
        let left = (area.right - width) / 2;
        let y = font.baseline(dc, area.bottom) + scale_preview(4, dpi);
        let row: Vec<_> = (0..area.right).map(|x| GetPixel(dc, x, y)).collect();
        SelectObject(dc, previous);
        DeleteObject(bitmap);
        DeleteDC(dc);
        ReleaseDC(control, screen);
        (left..left + width, row)
    };

    // The rest of the row, including the old divider, stays clear.
    for (x, color) in (0..area.right).zip(row) {
        let line = enabled && ink.contains(&x);
        assert_eq!(
            color,
            if line { colors.muted } else { colors.ground },
            "update action at column {x}, {dpi} dpi"
        );
    }
}

#[cfg(test)]
pub(super) fn assert_layout(hwnd: HWND) {
    let mut bounds = RECT::default();
    assert_ne!(unsafe { GetWindowRect(hwnd, &mut bounds) }, 0);
    let frame = frame(hwnd).unwrap();
    assert_eq!(
        bounds.bottom - bounds.top,
        frame.height,
        "native height differs from layout"
    );
    let px = |value| scale_preview(value, frame.dpi);
    let dc = unsafe { GetDC(hwnd) };
    for (index, item) in frame.items.iter().enumerate() {
        let Area {
            left,
            top,
            right,
            bottom,
        } = item.area;
        let content = text(hwnd, item.id);
        assert!(
            left >= px(1) && right <= px(WIDTH) - px(1) && top > 0 && bottom < frame.height,
            "{} is outside the window",
            item.id
        );
        let room = right - left;
        let needed = |size, style| BarFont::new(frame.dpi, size, style).width(dc, &content);
        let fits = match item.role {
            Role::Label => needed(TEXT, Style::Regular) <= room,
            Role::Version => {
                let (label, value) = content.split_once(' ').unwrap();
                BarFont::new(frame.dpi, NOTE, Style::Regular).ink_width(dc, label)
                    + px(6)
                    + BarFont::new(frame.dpi, NOTE, Style::Bold).ink_width(dc, value)
                    <= room
            }
            Role::Check => needed(TEXT, Style::Regular) + px(22) <= room,
            Role::Button => needed(TEXT, Style::Regular) + px(8) <= room,
            Role::UpdateAction | Role::Footer | Role::Save => {
                needed(NOTE, Style::Bold) + px(8) <= room
            }
            Role::Section(_) => needed(TEXT, Style::Bold) + px(42) <= room,
            _ => true,
        };
        assert!(fits, "{content:?} does not fit");
        for other in &frame.items[index + 1..] {
            let o = other.area;
            assert!(
                right <= o.left || o.right <= left || bottom <= o.top || o.bottom <= top,
                "{} and {} overlap",
                item.id,
                other.id
            );
        }
    }
    unsafe { ReleaseDC(hwnd, dc) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section_icons_are_centred_in_their_cells() {
        unsafe {
            let screen = GetDC(null_mut());
            let dc = CreateCompatibleDC(screen);
            let bitmap = CreateCompatibleBitmap(screen, 100, 100);
            let previous = SelectObject(dc, bitmap);
            for dpi in [96, 120, 144, 168, 192] {
                for glyph in [
                    Glyph::Dictation,
                    Glyph::Transcript,
                    Glyph::Connection,
                    Glyph::General,
                ] {
                    let cell = section_cell(glyph, dpi);
                    let area = RECT {
                        left: 0,
                        top: 0,
                        right: 100,
                        bottom: 100,
                    };
                    fill(dc, area, 0);
                    let size = scale_preview(glyph.size(), dpi);
                    glyph.draw(dc, (cell - size) / 2, 10, dpi, 0x00ff_ffff);
                    let column = |x| (0..100).map(|y| GetPixel(dc, x, y) & 0xff).max().unwrap();
                    let ink: Vec<_> = (0..cell).map(column).collect();
                    // A partly lit edge pixel counts as partly empty.
                    let gap = |ink: &mut dyn Iterator<Item = &u32>| {
                        let mut empty = 0.0;
                        for &light in ink {
                            empty += 1.0 - light as f32 / 255.0;
                            if light > 0 {
                                break;
                            }
                        }
                        empty
                    };
                    let (left, right) = (gap(&mut ink.iter()), gap(&mut ink.iter().rev()));
                    assert!(
                        (left - right).abs() < 0.75,
                        "{glyph:?} at {dpi} dpi: {left} left, {right} right"
                    );
                }
            }
            SelectObject(dc, previous);
            DeleteObject(bitmap);
            DeleteDC(dc);
            ReleaseDC(null_mut(), screen);
        }
    }

    #[test]
    fn wraps_words_and_chinese_without_stranding_punctuation() {
        let rows = |text, width| wrap(text, |part| part.chars().count() <= width);
        assert_eq!(rows("one two three", 8), ["one two", "three"]);
        assert_eq!(rows("abcdefgh", 3), ["abc", "def", "gh"]);
        assert_eq!(
            rows("请检查网络，再试一次", 5),
            ["请检查网", "络，再试一", "次"]
        );
        assert_eq!(rows("发到 chatgpt.com。", 12), ["发到", "chatgpt.com。"]);
        assert_eq!(rows("one\ntwo", 9), ["one", "two"]);
    }
}
