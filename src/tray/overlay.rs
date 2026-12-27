//! Preview overlay windows: the bar ("pill"), its button cells, painting and placement.

use crate::{
    light,
    paint::{BarFont, Glyph, Style},
    palette,
    ruler::{DISPLAY_LEFT, DOT_PITCH, Mark, Particle},
    tray::{instance, wide},
};
use dflow::{hotkey::Hotkey, locale::Locale, update::Version};
use std::{
    collections::VecDeque,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use unicode_segmentation::UnicodeSegmentation;
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    UI::{
        Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
        Controls::WM_MOUSELEAVE,
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::*,
        WindowsAndMessaging::*,
    },
};

pub(super) const PREVIEW_ACTION: u32 = WM_APP + 4;
pub(super) const PREVIEW_HOLD: u32 = WM_APP + 5;
pub(super) const PREVIEW_DRAG_START: u32 = WM_APP + 7;
pub(super) const PREVIEW_DRAG: u32 = WM_APP + 8;
pub(super) const PREVIEW_DRAG_END: u32 = WM_APP + 9;
pub(super) const PREVIEW_UPDATE: u32 = WM_APP + 10;
pub(super) const ABORT_HOLD: Duration = Duration::from_millis(750);
/// How long a press lasts before the bar shows it as a hold. A tap is shorter,
/// so stopping does not flash the hold.
pub(super) const HOLD_SHOWN: Duration = Duration::from_millis(200);
pub(super) const COMPLETED_PREVIEW_TIME: Duration = Duration::from_secs(3);
pub(super) const FAILURE_NOTICE_TIME: Duration = Duration::from_secs(6);
pub(super) const LAUNCH_PREVIEW_TIME: Duration = Duration::from_secs(7);
pub(super) const PREVIEW_LINES: usize = 3;
pub(super) const PREVIEW_SIDE_PADDING: i32 = 14;
/// Inner height of the bar's top and bottom strips, and of the buttons in them.
pub(super) const STRIP_HEIGHT: i32 = 31;
/// Body and label text sizes, in tenths of a pixel at 96 dpi.
pub(super) const TEXT_SIZE: i32 = 140;
/// The state, the clock, the buttons and the keys share one size, so they also
/// share one baseline.
pub(super) const LABEL_SIZE: i32 = 125;
/// From the outer edge of a clock's bracket to its digits.
const BRACKET: i32 = 6;
const CELL_PADDING: i32 = 14;
/// From the state label to the clock.
const CLOCK_GAP: i32 = 9;
const PILL_STYLE_SLOT: i32 = 0;
const PILL_RULER_SLOT: i32 = PILL_STYLE_SLOT + size_of::<isize>() as i32;
/// How green the bar is after a copy, from 0 to 100.
const PILL_PULSE_SLOT: i32 = PILL_RULER_SLOT + size_of::<isize>() as i32;
const PILL_UPDATE_HOVER_SLOT: i32 = PILL_PULSE_SLOT + size_of::<isize>() as i32;
const PILL_UPDATE_PRESS_SLOT: i32 = PILL_UPDATE_HOVER_SLOT + size_of::<isize>() as i32;
/// Icons in Settings sit this far right of the middle of their cell. The wider
/// space after the cell makes a centred icon look too far left.
pub(super) const ICON_SHIFT: i32 = 1;
const SHORTCUT_HOVER_SLOT: i32 = 0;
const ITALIC_SHIFT: i32 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(isize)]
pub(super) enum PreviewBadge {
    Cancel = 0,
    Stop = 1,
    SkipCleanup = 2,
    Dismiss = 3,
    Copied = 6,
    CopyFailed = 7,
    CopyLast = 9,
    ErrorDismiss = 12,
    MoveDone = 13,
    MoveReset = 14,
    HoldCancel = 15,
    Restore = 16,
}

impl PreviewBadge {
    pub(super) fn from_id(id: isize) -> Option<Self> {
        [
            Self::Cancel,
            Self::Stop,
            Self::SkipCleanup,
            Self::Dismiss,
            Self::Copied,
            Self::CopyFailed,
            Self::CopyLast,
            Self::ErrorDismiss,
            Self::MoveDone,
            Self::MoveReset,
            Self::HoldCancel,
            Self::Restore,
        ]
        .into_iter()
        .find(|&badge| badge as isize == id)
    }

    pub(super) fn label(self, hotkey: Option<Hotkey>, locale: Locale) -> String {
        let label = match self {
            Self::Cancel => locale.text("Cancel", "取消"),
            Self::Stop => locale.text("Stop & copy", "停止并复制"),
            Self::SkipCleanup => locale.text("Skip cleanup", "跳过润色环节"),
            Self::Dismiss => locale.text("Dismiss", "知道了"),
            Self::ErrorDismiss => locale.text("Dismiss", "关闭"),
            Self::Copied => locale.text("Dismiss", "关闭"),
            Self::CopyFailed => locale.text("Dismiss", "关闭"),
            Self::CopyLast => locale.text("Copy last", "复制上次听写结果"),
            Self::Restore => locale.text("Restore previous", "恢复上次听写"),
            Self::HoldCancel => locale.text("Hold to cancel", "按住取消"),
            Self::MoveDone => locale.text("Done", "完成"),
            Self::MoveReset => locale.text("Reset position", "重置位置"),
        };
        match hotkey {
            Some(hotkey)
                if matches!(
                    self,
                    Self::Cancel | Self::HoldCancel | Self::Stop | Self::SkipCleanup
                ) =>
            {
                format!("{label}\t{hotkey}")
            }
            _ => label.into(),
        }
    }
}

pub(super) fn transcript_preview(text: &str, mut fits: impl FnMut(&str) -> bool) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut rows = VecDeque::with_capacity(PREVIEW_LINES);
    let mut push = |row| {
        if rows.len() == PREVIEW_LINES {
            rows.pop_front();
        }
        rows.push_back(row);
    };
    let mut start = 0;
    let mut end = 0;
    for word in line.split(' ') {
        let word_start = end + usize::from(end != 0);
        let word_end = word_start + word.len();
        if !fits(&line[start..word_end]) {
            if start < word_start {
                push(&line[start..end]);
                start = word_start;
            }
            if !fits(&line[start..word_end]) {
                for (offset, grapheme) in word.grapheme_indices(true) {
                    let at = word_start + offset;
                    if start < at && !fits(&line[start..at + grapheme.len()]) {
                        push(&line[start..at]);
                        start = at;
                    }
                }
            }
        }
        end = word_end;
    }
    push(&line[start..end]);
    rows.make_contiguous().join("\r\n")
}

pub(super) struct PreviewDrag {
    pub(super) pointer: POINT,
    pub(super) offset: POINT,
    pub(super) moved: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BarState {
    Notice,
    Starting,
    ListeningEarly,
    Listening,
    Quiet,
    Reconnecting,
    Restored,
    Holding,
    Transcribing,
    Stalled,
    Cleanup,
    Copied,
    CopyFailed,
    DictationFailed,
    Error,
    StartupTip,
    MovePreview,
}

impl BarState {
    pub(super) const STATES: [Self; 17] = [
        Self::Notice,
        Self::Starting,
        Self::ListeningEarly,
        Self::Listening,
        Self::Quiet,
        Self::Reconnecting,
        Self::Restored,
        Self::Holding,
        Self::Transcribing,
        Self::Stalled,
        Self::Cleanup,
        Self::Copied,
        Self::CopyFailed,
        Self::DictationFailed,
        Self::Error,
        Self::StartupTip,
        Self::MovePreview,
    ];

    pub(super) fn label(self, locale: Locale) -> &'static str {
        match self {
            Self::Notice => "",
            Self::Starting => locale.text("Starting microphone…", "正在启动麦克风…"),
            Self::ListeningEarly | Self::Listening | Self::Quiet | Self::Restored => {
                locale.text("Listening", "正在录音")
            }
            Self::Reconnecting => locale.text("Reconnecting…", "正在重新连接…"),
            Self::Holding => locale.text("Hold to abort", "继续按住以取消"),
            Self::Transcribing | Self::Stalled => locale.text("Transcribing…", "正在转写…"),
            Self::Cleanup => locale.text("Cleaning up…", "正在润色…"),
            Self::Copied => locale.text("Copied", "已复制"),
            Self::CopyFailed => locale.text("Copy failed", "复制失败"),
            Self::DictationFailed => locale.text("Dictation stopped", "听写中断"),
            Self::Error => "DFlow",
            Self::StartupTip => locale.text("Welcome to DFlow :O", "欢迎使用 DFlow :O"),
            Self::MovePreview => locale.text("Move preview", "移动预览条"),
        }
    }

    pub(super) fn hint(self, locale: Locale) -> &'static str {
        match self {
            Self::Starting | Self::ListeningEarly => {
                locale.text("Press again to discard", "再按一次将丢弃录音")
            }
            Self::Listening => locale.text("Waiting for transcript", "等待转写"),
            Self::Quiet => locale.text("Microphone is quiet", "麦克风音量过低"),
            Self::Reconnecting => locale.text("Recording continues", "录音仍在继续"),
            Self::Restored => locale.text(
                "Previous recording restored · Keep talking or stop",
                "已恢复上次录音 · 可继续说话或停止",
            ),
            _ => "",
        }
    }

    pub(super) fn countdown(self) -> Option<Duration> {
        match self {
            Self::StartupTip => Some(LAUNCH_PREVIEW_TIME),
            Self::Error | Self::DictationFailed => Some(FAILURE_NOTICE_TIME),
            Self::Copied => Some(COMPLETED_PREVIEW_TIME),
            _ => None,
        }
    }

    pub(super) fn color(self) -> COLORREF {
        match self {
            Self::Copied => palette::OK,
            Self::Quiet | Self::Reconnecting => palette::ATTENTION,
            Self::Holding | Self::CopyFailed | Self::DictationFailed | Self::Error => {
                palette::DANGER
            }
            Self::Cleanup => palette::SECOND,
            _ => palette::RED,
        }
    }

    /// The light is bright only while DFlow records.
    pub(super) fn recording(self) -> bool {
        matches!(
            self,
            Self::ListeningEarly
                | Self::Listening
                | Self::Quiet
                | Self::Reconnecting
                | Self::Restored
                | Self::Holding
        )
    }

    /// Whether the bar shows how long the recording is.
    pub(super) fn timed(self) -> bool {
        !matches!(
            self,
            Self::Notice | Self::Error | Self::StartupTip | Self::MovePreview
        )
    }
}

/// Which lines of the bar's text come from DFlow. Those are drawn in italics,
/// so they never look like dictated words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SystemText {
    None,
    All,
    FirstLine,
    LastLine,
}

impl SystemText {
    /// Splits the text into paragraphs, marking those that come from DFlow.
    pub(super) fn paragraphs(self, text: &str) -> Vec<(bool, &str)> {
        match self {
            Self::None => vec![(false, text)],
            Self::All => text.lines().map(|line| (true, line)).collect(),
            Self::FirstLine => text.split_once('\n').map_or_else(
                || vec![(true, text)],
                |(first, rest)| {
                    std::iter::once((true, first))
                        .chain(rest.lines().map(|line| (false, line)))
                        .collect()
                },
            ),
            Self::LastLine => text.rsplit_once('\n').map_or_else(
                || vec![(true, text)],
                |(rest, last)| vec![(false, rest), (true, last)],
            ),
        }
    }
}

pub(super) struct PreviewContent {
    pub(super) state: BarState,
    pub(super) hint: bool,
    pub(super) system: SystemText,
    pub(super) text: String,
    pub(super) badge: Option<PreviewBadge>,
}

pub(super) fn high_contrast() -> bool {
    let mut settings = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            settings.cbSize,
            (&mut settings as *mut HIGHCONTRASTW).cast(),
            0,
        ) != 0
            && settings.dwFlags & HCF_HIGHCONTRASTON != 0
    }
}

/// The app's colours: the palette, or system colours in high contrast.
pub(super) struct Colors {
    pub(super) ground: COLORREF,
    pub(super) raised: COLORREF,
    pub(super) line: COLORREF,
    pub(super) text: COLORREF,
    pub(super) muted: COLORREF,
    pub(super) unlit: COLORREF,
}

impl Colors {
    pub(super) fn current(contrast: bool) -> Self {
        if contrast {
            let [face, line, text] = [COLOR_BTNFACE, COLOR_WINDOWFRAME, COLOR_BTNTEXT]
                .map(|index| unsafe { GetSysColor(index) });
            Self {
                ground: face,
                raised: face,
                line,
                text,
                muted: text,
                unlit: line,
            }
        } else {
            Self {
                ground: palette::GROUND,
                raised: palette::RAISED,
                line: palette::LINE,
                text: palette::TEXT,
                muted: palette::MUTED,
                unlit: palette::LINE,
            }
        }
    }
}

fn accent(state: BarState, contrast: bool) -> COLORREF {
    if contrast {
        unsafe { GetSysColor(COLOR_HIGHLIGHT) }
    } else {
        state.color()
    }
}

pub(super) fn fill(dc: HDC, rect: RECT, color: COLORREF) {
    unsafe {
        SetDCBrushColor(dc, color);
        FillRect(dc, &rect, GetStockObject(DC_BRUSH));
    }
}

pub(super) fn scale_preview(px: i32, dpi: i32) -> i32 {
    (px * dpi + 48) / 96
}

pub(super) fn bar_height(rows: i32, dpi: i32) -> i32 {
    let px = |value| scale_preview(value, dpi);
    4 * px(1) + 2 * px(STRIP_HEIGHT) + px(19) + rows * px(22)
}

/// Bit `n` of `italic` marks row `n` of the text as DFlow's own.
pub(super) fn set_bar_style(hwnd: HWND, state: BarState, locale: Locale, hint: bool, italic: u16) {
    let index = BarState::STATES
        .iter()
        .position(|&value| value == state)
        .unwrap();
    let flags = index as isize
        | (isize::from(locale == Locale::SimplifiedChinese) << 8)
        | (isize::from(hint) << 9)
        | ((italic as isize) << ITALIC_SHIFT);
    unsafe {
        if SetWindowLongPtrW(hwnd, PILL_STYLE_SLOT, flags) != flags {
            InvalidateRect(hwnd, null(), 0);
        }
    }
}

pub(super) fn place_bar(
    work: RECT,
    width: i32,
    height: i32,
    anchor: Option<(f64, f64)>,
    dpi: i32,
) -> (i32, i32) {
    let Some((x, y)) = anchor else {
        return (
            (work.left + work.right - width) / 2,
            work.bottom - height - 24 * dpi / 96,
        );
    };
    let left = work.left + (x * f64::from(work.right - work.left)).round() as i32 - width / 2;
    let top = work.top + (y * f64::from(work.bottom - work.top)).round() as i32 - height;
    let right_limit = (work.right - width).max(work.left);
    let bottom_limit = (work.bottom - height).max(work.top);
    (
        left.clamp(work.left, right_limit),
        top.clamp(work.top, bottom_limit),
    )
}

pub(super) fn monitor_work_area(monitor: HMONITOR) -> Option<RECT> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    (unsafe { GetMonitorInfoW(monitor, &mut info) } != 0).then_some(info.rcWork)
}

pub(super) fn create_pill(owner: HWND) -> HWND {
    let class = wide("DFlowPreview");
    let window_class = WNDCLASSW {
        lpfnWndProc: Some(pill_proc),
        style: CS_DROPSHADOW,
        cbWndExtra: PILL_UPDATE_PRESS_SLOT + size_of::<isize>() as i32,
        hInstance: instance(),
        lpszClassName: class.as_ptr(),
        ..Default::default()
    };
    unsafe {
        if RegisterClassW(&window_class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return null_mut();
        }
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            class.as_ptr(),
            null(),
            WS_POPUP | WS_CLIPCHILDREN,
            0,
            0,
            0,
            0,
            owner,
            null_mut(),
            instance(),
            null(),
        )
    }
}

pub(super) unsafe extern "system" fn pill_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    unsafe {
        match msg {
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                let mut dirty = RECT::default();
                let ruler = ruler_bounds(hwnd);
                let ruler_only = GetUpdateRect(hwnd, &mut dirty, 0) != 0
                    && dirty.left >= ruler.left
                    && dirty.top >= ruler.top
                    && dirty.right <= ruler.right
                    && dirty.bottom <= ruler.bottom;
                paint_preview_window(hwnd, if ruler_only { draw_ruler } else { draw_pill });
                0
            }
            WM_NCDESTROY => {
                let data = SetWindowLongPtrW(hwnd, PILL_RULER_SLOT, 0) as *mut Ruler;
                if !data.is_null() {
                    drop(Box::from_raw(data));
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_PRINTCLIENT => {
                draw_pill(hwnd, wp as HDC);
                0
            }
            WM_NCHITTEST => HTCLIENT as LRESULT,
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            WM_SETCURSOR => {
                let cursor = if update_hover(hwnd) {
                    IDC_ARROW
                } else {
                    IDC_SIZEALL
                };
                SetCursor(LoadCursorW(null_mut(), cursor));
                1
            }
            WM_LBUTTONDOWN => {
                SetCapture(hwnd);
                if GetCapture() == hwnd {
                    if update_hit(hwnd, mouse_point(lp)) {
                        SetWindowLongPtrW(hwnd, PILL_UPDATE_PRESS_SLOT, 1);
                    } else {
                        post_preview_pointer(hwnd, PREVIEW_DRAG_START, lp);
                    }
                }
                0
            }
            WM_MOUSEMOVE if GetCapture() == hwnd => {
                if GetWindowLongPtrW(hwnd, PILL_UPDATE_PRESS_SLOT) == 0 {
                    post_preview_pointer(hwnd, PREVIEW_DRAG, lp);
                }
                0
            }
            WM_LBUTTONUP if GetCapture() == hwnd => {
                if GetWindowLongPtrW(hwnd, PILL_UPDATE_PRESS_SLOT) == 0 {
                    post_preview_pointer(hwnd, PREVIEW_DRAG, lp);
                } else if update_hit(hwnd, mouse_point(lp)) {
                    PostMessageW(GetWindow(hwnd, GW_OWNER), PREVIEW_UPDATE, 0, hwnd as LPARAM);
                }
                ReleaseCapture();
                0
            }
            WM_CAPTURECHANGED => {
                if SetWindowLongPtrW(hwnd, PILL_UPDATE_PRESS_SLOT, 0) == 0 {
                    PostMessageW(GetWindow(hwnd, GW_OWNER), PREVIEW_DRAG_END, 0, 0);
                }
                0
            }
            WM_SHOWWINDOW if wp == 0 => {
                SetWindowLongPtrW(hwnd, PILL_UPDATE_HOVER_SLOT, 0);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn mouse_point(lp: LPARAM) -> POINT {
    POINT {
        x: i32::from(lp as i16),
        y: i32::from((lp >> 16) as i16),
    }
}

pub(super) fn post_preview_pointer(hwnd: HWND, message: u32, lp: LPARAM) {
    let mut point = POINT {
        x: i32::from(lp as i16),
        y: i32::from((lp >> 16) as i16),
    };
    unsafe {
        if ClientToScreen(hwnd, &mut point) != 0 {
            PostMessageW(
                GetWindow(hwnd, GW_OWNER),
                message,
                point.x as WPARAM,
                point.y as LPARAM,
            );
        }
    }
}

pub(super) fn window_bounds(hwnd: HWND) -> Option<RECT> {
    let mut bounds = RECT::default();
    (!hwnd.is_null() && unsafe { GetWindowRect(hwnd, &mut bounds) } != 0).then_some(bounds)
}

pub(super) fn paint_preview_window(hwnd: HWND, draw: fn(HWND, HDC)) {
    unsafe {
        let mut paint = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut paint);
        let area = paint.rcPaint;
        let width = area.right - area.left;
        let height = area.bottom - area.top;
        let buffer = CreateCompatibleDC(dc);
        let bitmap = CreateCompatibleBitmap(dc, width, height);
        if buffer.is_null() || bitmap.is_null() {
            draw(hwnd, dc);
        } else {
            let previous = SelectObject(buffer, bitmap);
            SetViewportOrgEx(buffer, -area.left, -area.top, null_mut());
            draw(hwnd, buffer);
            BitBlt(
                dc, area.left, area.top, width, height, buffer, area.left, area.top, SRCCOPY,
            );
            SelectObject(buffer, previous);
        }
        if !bitmap.is_null() {
            DeleteObject(bitmap);
        }
        if !buffer.is_null() {
            DeleteDC(buffer);
        }
        EndPaint(hwnd, &paint);
    }
}

pub(super) fn set_preview_text(hwnd: HWND, text: &[u16]) -> bool {
    unsafe {
        if GetWindowTextLengthW(hwnd) as usize + 1 == text.len() {
            let mut current = vec![0; text.len()];
            GetWindowTextW(hwnd, current.as_mut_ptr(), current.len() as i32);
            if current == text {
                return false;
            }
        }
        SetWindowTextW(hwnd, text.as_ptr()) != 0
    }
}

pub(super) fn place_preview_window(hwnd: HWND, left: i32, top: i32, width: i32, height: i32) {
    unsafe {
        let mut current = RECT::default();
        let hidden = IsWindowVisible(hwnd) == 0;
        if hidden
            || GetWindowRect(hwnd, &mut current) == 0
            || (current.left, current.top, current.right, current.bottom)
                != (left, top, left + width, top + height)
        {
            // Raise to the top of the topmost band whenever the window appears.
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                left,
                top,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW | if hidden { 0 } else { SWP_NOZORDER },
            );
            InvalidateRect(hwnd, null(), 0);
        }
    }
}

pub(super) fn raise_topmost(hwnd: HWND) {
    unsafe {
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
        );
    }
}

/// What moves on the bar.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Ruler {
    /// Where the marks' area ends: the main button's left edge.
    pub(super) right: i32,
    /// The empty part of the top strip, from left to right.
    pub(super) free: (i32, i32),
    pub(super) marks: Vec<Mark>,
    pub(super) particles: Vec<Particle>,
    /// How far the light glows, from 0 to 1.
    pub(super) glow: f32,
    /// The recording time, and whether its colon is lit.
    pub(super) clock: Option<(String, bool)>,
    pub(super) update: Option<UpdateBubble>,
}

#[derive(Clone, PartialEq)]
pub(super) struct UpdateBubble {
    version: Version,
    label: String,
    bounds: (i32, i32, i32, i32),
}

impl UpdateBubble {
    fn rect(&self) -> RECT {
        let (left, top, right, bottom) = self.bounds;
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }
}

pub(super) fn allows_update(content: &PreviewContent) -> bool {
    matches!(content.state, BarState::StartupTip | BarState::Copied)
        && content.system != SystemText::LastLine
}

pub(super) fn update_bubble(
    dc: HDC,
    dpi: i32,
    locale: Locale,
    version: Version,
    title_end: i32,
    limit: i32,
) -> Option<UpdateBubble> {
    let px = |value| scale_preview(value, dpi);
    let label = format!("{version} {}", locale.text("is out", "已发布"));
    let width = title_font(dpi).ink_width(dc, &label) + 2 * px(9) + px(6) + px(7);
    let left = title_end + px(12);
    let right = left + width;
    let top = px(1) + (px(STRIP_HEIGHT) - px(20)) / 2;
    (right + px(8) <= limit).then_some(UpdateBubble {
        version,
        label,
        bounds: (left, top, right, top + px(20)),
    })
}

pub(super) fn displayed_update(hwnd: HWND) -> Option<Version> {
    let style = unsafe { GetWindowLongPtrW(hwnd, PILL_STYLE_SLOT) };
    let state = BarState::STATES[(style & 0xff) as usize];
    if matches!(state, BarState::StartupTip | BarState::Copied) {
        window_ruler(hwnd)?
            .update
            .as_ref()
            .map(|bubble| bubble.version)
    } else {
        None
    }
}

fn update_hit(hwnd: HWND, point: POINT) -> bool {
    window_ruler(hwnd)
        .and_then(|ruler| ruler.update.as_ref())
        .is_some_and(|bubble| unsafe { PtInRect(&bubble.rect(), point) != 0 })
}

pub(super) fn update_hover(hwnd: HWND) -> bool {
    let mut point = POINT::default();
    unsafe {
        let hover = displayed_update(hwnd).is_some()
            && GetCursorPos(&mut point) != 0
            && WindowFromPoint(point) == hwnd
            && ScreenToClient(hwnd, &mut point) != 0
            && update_hit(hwnd, point);
        let previous = GetWindowLongPtrW(hwnd, PILL_UPDATE_HOVER_SLOT) != 0;
        if previous != hover {
            SetWindowLongPtrW(hwnd, PILL_UPDATE_HOVER_SLOT, isize::from(hover));
            if let Some(bubble) = window_ruler(hwnd).and_then(|ruler| ruler.update.as_ref()) {
                InvalidateRect(hwnd, &bubble.rect(), 0);
            }
        }
        hover
    }
}

#[derive(Default)]
pub(super) struct UpdateHover {
    hovered: bool,
    until: Option<Instant>,
}

impl UpdateHover {
    pub(super) fn poll(&mut self, hovered: bool, now: Instant) -> bool {
        if self.hovered && !hovered {
            self.until = Some(now + Duration::from_secs(1));
        }
        self.hovered = hovered;
        self.holds(now)
    }

    pub(super) fn holds(&self, now: Instant) -> bool {
        self.hovered || self.until.is_some_and(|until| now < until)
    }
}

fn window_dpi(hwnd: HWND) -> i32 {
    unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as i32 }
        .abs()
        .max(96)
}

fn window_ruler<'a>(hwnd: HWND) -> Option<&'a mut Ruler> {
    unsafe { (GetWindowLongPtrW(hwnd, PILL_RULER_SLOT) as *mut Ruler).as_mut() }
}

/// The left edge of the light's area. The light itself starts in line with the
/// text above it, and its glow reaches into the margin.
fn light_left(dpi: i32) -> i32 {
    let px = |value| scale_preview(value, dpi);
    px(1) + px(PREVIEW_SIDE_PADDING) - px(light::GLOW)
}

fn mark_area_left(dpi: i32) -> i32 {
    light_left(dpi) + scale_preview(DISPLAY_LEFT, dpi)
}

/// How many voice marks fit before the button that starts at `right`.
pub(super) fn mark_count(right: i32, dpi: i32) -> usize {
    let px = |value| scale_preview(value, dpi);
    let span = right - px(CELL_PADDING) - mark_area_left(dpi) - px(2);
    (span / px(DOT_PITCH) + 1).max(1) as usize
}

/// The light and the voice marks.
fn ruler_bounds(hwnd: HWND) -> RECT {
    let dpi = window_dpi(hwnd);
    let px = |value| scale_preview(value, dpi);
    let mut area = RECT::default();
    unsafe { GetClientRect(hwnd, &mut area) };
    // The marks end level with the bottom of the keys.
    let bottom = area.bottom - px(1) - px(6);
    RECT {
        left: light_left(dpi),
        top: bottom - px(light::TALL),
        right: window_ruler(hwnd).map_or(area.right, |ruler| ruler.right) - px(CELL_PADDING),
        bottom,
    }
}

pub(super) fn set_ruler(hwnd: HWND, next: Ruler) {
    unsafe {
        let only_marks = if let Some(current) = window_ruler(hwnd) {
            if *current == next {
                return;
            }
            let same = current.right == next.right
                && current.free == next.free
                && current.clock == next.clock
                && current.update == next.update;
            *current = next;
            same
        } else {
            let data = Box::into_raw(Box::new(next));
            SetWindowLongPtrW(hwnd, PILL_RULER_SLOT, data as isize);
            false
        };
        if only_marks {
            InvalidateRect(hwnd, &ruler_bounds(hwnd), 0);
        } else {
            InvalidateRect(hwnd, null(), 0);
        }
    }
}

/// The marks as drawn now.
pub(super) fn current_marks(hwnd: HWND) -> Vec<Mark> {
    window_ruler(hwnd).map_or_else(Vec::new, |ruler| ruler.marks.clone())
}

#[cfg(test)]
pub(super) fn ruler_lit(hwnd: HWND) -> (usize, usize) {
    window_ruler(hwnd).map_or((0, 0), |ruler| {
        let lit = ruler.marks.iter().filter(|mark| mark.light == 1.0).count();
        (lit, ruler.marks.len())
    })
}

/// The bar turns green once after a copy: in with a quadratic ease-out, and
/// straight back out with a quadratic ease-in.
pub(super) fn copied_pulse(elapsed: Duration) -> f32 {
    let time = elapsed.as_secs_f32();
    let rise = (time / 0.1).min(1.0);
    let fade = ((time - 0.1) / 0.55).clamp(0.0, 1.0);
    rise * (2.0 - rise) * (1.0 - fade * fade)
}

pub(super) fn set_pulse(hwnd: HWND, buttons: &[HWND], strength: f32) {
    let strength = (strength * 100.0).round() as isize;
    unsafe {
        if SetWindowLongPtrW(hwnd, PILL_PULSE_SLOT, strength) != strength {
            for &window in [hwnd].iter().chain(buttons) {
                if !window.is_null() {
                    InvalidateRect(window, null(), 0);
                }
            }
        }
    }
}

/// Mixes the pulse into a colour of the bar `hwnd`.
fn pulsed(hwnd: HWND, contrast: bool, color: COLORREF, green: COLORREF) -> COLORREF {
    let strength = unsafe { GetWindowLongPtrW(hwnd, PILL_PULSE_SLOT) } as u32;
    if contrast || strength == 0 {
        color
    } else {
        palette::blend(color, green, strength)
    }
}

/// Fills from the first colour at the top to the second at the bottom.
fn slope(dc: HDC, rect: RECT, [top, bottom]: [COLORREF; 2]) {
    let last = (rect.bottom - rect.top - 1).max(1);
    for row in rect.top..rect.bottom {
        let part = ((row - rect.top) * 100 / last) as u32;
        let line = RECT {
            top: row,
            bottom: row + 1,
            ..rect
        };
        fill(dc, line, palette::blend(top, bottom, part));
    }
}

/// The window's 1 px rim, brighter towards the top.
pub(super) fn rim(dc: HDC, area: RECT, edge: i32, contrast: bool) {
    if contrast {
        fill(dc, area, Colors::current(true).line);
        return;
    }
    let middle = area.bottom * 45 / 100;
    let [top, waist, foot] = palette::RIM;
    slope(
        dc,
        RECT {
            bottom: middle,
            ..area
        },
        [top, waist],
    );
    slope(
        dc,
        RECT {
            top: middle,
            ..area
        },
        [waist, foot],
    );
    let inside = RECT {
        left: area.left + edge,
        top: area.top + edge,
        right: area.right - edge,
        bottom: area.bottom - edge,
    };
    fill(dc, inside, palette::GROUND);
}

const WHITE: COLORREF = 0x00ff_ffff;

/// The top strip of the bar `hwnd` over `ground`, with the pulse mixed in.
fn pulsed_strip(hwnd: HWND, contrast: bool, ground: COLORREF) -> [COLORREF; 2] {
    palette::COPIED.map(|green| pulsed(hwnd, contrast, ground, green))
}

fn draw_ruler(hwnd: HWND, dc: HDC) {
    let style = unsafe { GetWindowLongPtrW(hwnd, PILL_STYLE_SLOT) };
    let state = BarState::STATES[(style & 0xff) as usize];
    if state == BarState::Notice {
        return;
    }
    let area = ruler_bounds(hwnd);
    let dpi = window_dpi(hwnd);
    let contrast = high_contrast();
    let colors = Colors::current(contrast);
    fill(dc, area, colors.ground);
    let Some(ruler) = window_ruler(hwnd) else {
        return;
    };
    Display {
        marks: &ruler.marks,
        particles: &ruler.particles,
        glow: ruler.glow,
        lit: state.recording(),
    }
    .draw(dc, area, dpi, contrast, accent(state, contrast));
}

/// The light, the dots in flight and the voice marks, in the bar and in Settings.
pub(super) struct Display<'a> {
    pub(super) marks: &'a [Mark],
    pub(super) particles: &'a [Particle],
    pub(super) glow: f32,
    /// Whether DFlow is recording.
    pub(super) lit: bool,
}

impl Display<'_> {
    /// `area` starts at the light's glow and ends level with the lowest dots.
    pub(super) fn draw(&self, dc: HDC, area: RECT, dpi: i32, contrast: bool, color: COLORREF) {
        let px = |value| scale_preview(value, dpi);
        let colors = Colors::current(contrast);
        for (index, mark) in self.marks.iter().enumerate() {
            let left = area.left + px(DISPLAY_LEFT) + index as i32 * px(DOT_PITCH);
            let color = if mark.restored && !contrast {
                palette::SECOND
            } else {
                color
            };
            mark.draw(dc, left, area.bottom, dpi, [colors.unlit, color]);
        }
        let at = |value: f32| (value * dpi as f32 / 96.0).round() as i32;
        for dot in self.particles {
            let (left, top) = (area.left + at(dot.x), area.top + at(dot.y));
            let place = RECT {
                left,
                top,
                right: left + px(2),
                bottom: top + px(2),
            };
            let percent = (dot.light * 100.0).round() as u32;
            fill(dc, place, palette::blend(colors.ground, color, percent));
        }
        // Over the dots that are only just leaving it.
        let light = if contrast || self.lit {
            color
        } else {
            palette::blend(colors.ground, color, DIMMED)
        };
        let glow = if contrast { 0.0 } else { self.glow };
        light::draw_light(dc, area.left, area.top, dpi, light, colors.ground, glow);
    }
}

/// How bright the light is, in per cent, when DFlow is not recording.
const DIMMED: u32 = 45;

/// Fine lines in the empty parts of the bar: a cross at each corner of the
/// text, and a dotted line that ends in hatching in the top strip.
fn draw_print_marks(
    dc: HDC,
    dpi: i32,
    width: i32,
    body: (i32, i32),
    free: (i32, i32),
    [ink, ground]: [COLORREF; 2],
) {
    let px = |value| scale_preview(value, dpi);
    let block = |left, top, width, height, ink| {
        let place = RECT {
            left,
            top,
            right: left + width,
            bottom: top + height,
        };
        fill(dc, place, ink);
    };
    for x in [px(7), width - px(8)] {
        for y in [body.0 + px(6), body.1 - px(7)] {
            block(x - px(2), y, 2 * px(2) + px(1), px(1), ink);
            block(x, y - px(2), px(1), 2 * px(2) + px(1), ink);
        }
    }
    draw_leader(dc, dpi, px(1), free, [ink, ground]);
}

/// A dotted line that ends in hatching, in the empty part of a strip.
pub(super) fn draw_leader(
    dc: HDC,
    dpi: i32,
    top: i32,
    free: (i32, i32),
    [ink, ground]: [COLORREF; 2],
) {
    const HATCH: i32 = 38;
    let px = |value| scale_preview(value, dpi);
    let dot = |left, top, ink| {
        let place = RECT {
            left,
            top,
            right: left + px(1),
            bottom: top + px(1),
        };
        fill(dc, place, ink);
    };
    let (left, right) = (free.0 + px(8), free.1 - px(8));
    let hatch = right - px(HATCH);
    if hatch < left {
        return;
    }
    let mut x = left;
    while x < hatch - px(6) {
        dot(x, top + px(15), ink);
        x += px(4);
    }
    for x in 0..HATCH {
        let shade = palette::blend(ground, ink, (15 + x * 85 / HATCH) as u32);
        for y in 0..14 {
            if (x + y) % 4 == 0 {
                dot(hatch + px(x), top + px(8 + y), shade);
            }
        }
    }
}

pub(super) fn draw_pill(hwnd: HWND, dc: HDC) {
    unsafe {
        let mut area = RECT::default();
        GetClientRect(hwnd, &mut area);
        let dpi = window_dpi(hwnd);
        let px = |value| scale_preview(value, dpi);
        let style = GetWindowLongPtrW(hwnd, PILL_STYLE_SLOT);
        let state = BarState::STATES[(style & 0xff) as usize];
        let locale = if style & (1 << 8) != 0 {
            Locale::SimplifiedChinese
        } else {
            Locale::English
        };
        let hint = style & (1 << 9) != 0;
        let contrast = high_contrast();
        let colors = Colors::current(contrast);
        let accent = accent(state, contrast);
        let (width, height) = (area.right, area.bottom);
        let edge = px(1);
        let strip = px(STRIP_HEIGHT);
        let inside = |top, bottom| RECT {
            left: edge,
            top,
            right: width - edge,
            bottom,
        };
        rim(dc, area, edge, contrast);
        let mut text = vec![0; GetWindowTextLengthW(hwnd) as usize + 1];
        let length = GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32) as usize;
        let text = String::from_utf16_lossy(&text[..length]);
        let [upright, italic] =
            [Style::Regular, Style::Italic].map(|style| BarFont::new(dpi, TEXT_SIZE, style));
        let inset = edge + px(PREVIEW_SIDE_PADDING);
        let line = px(22);
        if state == BarState::Notice {
            fill(dc, inside(edge, height - edge), colors.ground);
            let room = width - 2 * inset;
            let rows: Vec<_> = text
                .lines()
                .map(|row| transcript_preview(row, |part| italic.width(dc, part) <= room))
                .collect();
            let rows: Vec<_> = rows.iter().flat_map(|row| row.lines()).collect();
            let mut top = (height - rows.len() as i32 * line) / 2;
            for row in rows {
                let left = (width - italic.width(dc, row)) / 2;
                italic.draw(dc, row, left, top, top + line, colors.text);
                top += line;
            }
            return;
        }
        let body_top = edge + strip + edge;
        let foot_top = height - edge - strip;
        let pulsed = |color, green| pulsed(hwnd, contrast, color, green);
        let head = pulsed_strip(hwnd, contrast, colors.ground);
        slope(dc, inside(edge, edge + strip), head);
        // The green light falls on behind the text, and is gone near its foot.
        let reach = (foot_top - edge - body_top) * 9 / 10;
        fill(dc, inside(body_top, height - edge), colors.ground);
        slope(
            dc,
            inside(body_top, body_top + reach),
            [head[1], colors.ground],
        );
        let head_line = pulsed(colors.line, palette::blend(palette::COPIED[1], WHITE, 8));
        fill(dc, inside(body_top - edge, body_top), head_line);
        fill(dc, inside(foot_top - edge, foot_top), colors.line);

        let mut free = window_ruler(hwnd).map_or((0, 0), |ruler| ruler.free);
        if let Some(bubble) = window_ruler(hwnd).and_then(|ruler| ruler.update.as_ref()) {
            free.0 = free.0.max(bubble.rect().right);
        }
        let lines = pulsed(
            if contrast {
                colors.line
            } else {
                palette::BUTTON_LINE
            },
            palette::blend(palette::COPIED[0], WHITE, 12),
        );
        draw_print_marks(
            dc,
            dpi,
            width,
            (body_top, foot_top - edge),
            free,
            [lines, head[0]],
        );
        let title = title_font(dpi);
        title.draw_flush(
            dc,
            state.label(locale),
            inset,
            edge,
            edge + strip,
            pulsed(colors.text, palette::COPIED_TEXT),
        );
        if let Some((clock, lit)) = window_ruler(hwnd).and_then(|ruler| ruler.clock.as_ref()) {
            let ink = pulsed(accent, palette::COPIED_TEXT);
            let shade = |percent| palette::blend(head[0], ink, percent);
            draw_clock(
                dc,
                &title,
                clock,
                inset + title.ink_width(dc, state.label(locale)) + px(CLOCK_GAP),
                (edge, edge + strip),
                dpi,
                [
                    ink,
                    shade(if *lit { 100 } else { 25 }),
                    shade(if contrast { 100 } else { 60 }),
                ],
            );
        }
        if let Some(bubble) = window_ruler(hwnd).and_then(|ruler| ruler.update.as_ref()) {
            let hover = GetWindowLongPtrW(hwnd, PILL_UPDATE_HOVER_SLOT) != 0;
            draw_update_bubble(dc, dpi, bubble, contrast, hover);
        }

        // The window text keeps the startup title for accessibility.
        let body = if state == BarState::StartupTip {
            text.split_once('\n').map_or(&*text, |(_, body)| body)
        } else {
            &text
        };
        let ink = if hint { colors.muted } else { colors.text };
        for (index, row) in body.lines().enumerate() {
            let top = body_top + px(9) + index as i32 * line;
            let font = if style & (1 << (ITALIC_SHIFT as usize + index)) != 0 {
                &italic
            } else {
                &upright
            };
            font.draw_flush(dc, row, inset, top, top + line, ink);
        }

        draw_ruler(hwnd, dc);
    }
}

fn draw_update_bubble(dc: HDC, dpi: i32, bubble: &UpdateBubble, contrast: bool, hover: bool) {
    let px = |value| scale_preview(value, dpi);
    let area = bubble.rect();
    let (ground, ink) = match (contrast, hover) {
        (true, true) => unsafe {
            (
                GetSysColor(COLOR_HIGHLIGHT),
                GetSysColor(COLOR_HIGHLIGHTTEXT),
            )
        },
        (true, false) => unsafe { (GetSysColor(COLOR_WINDOWTEXT), GetSysColor(COLOR_WINDOW)) },
        (false, true) => (palette::SAVE_HOVER, palette::FIELD),
        (false, false) => (palette::TEXT, palette::FIELD),
    };
    unsafe {
        let brush = CreateSolidBrush(ground);
        let old_brush = SelectObject(dc, brush);
        let old_pen = SelectObject(dc, GetStockObject(NULL_PEN));
        RoundRect(
            dc,
            area.left,
            area.top,
            area.right,
            area.bottom,
            px(4),
            px(4),
        );
        SelectObject(dc, old_pen);
        SelectObject(dc, old_brush);
        DeleteObject(brush);
    }
    title_font(dpi).draw_flush(
        dc,
        &bubble.label,
        area.left + px(9),
        area.top,
        area.bottom,
        ink,
    );
    let right = area.right - px(9) - px(1);
    let top = (area.top + area.bottom - px(7)) / 2;
    unsafe {
        let pen = CreatePen(PS_SOLID, px(1), ink);
        let previous = SelectObject(dc, pen);
        MoveToEx(dc, right - px(4), top, null_mut());
        LineTo(dc, right, top);
        LineTo(dc, right, top + px(5));
        MoveToEx(dc, right - px(6), top + px(6), null_mut());
        LineTo(dc, right, top);
        SelectObject(dc, previous);
        DeleteObject(pen);
    }
}

fn button_font(dpi: i32) -> BarFont {
    BarFont::new(dpi, LABEL_SIZE, Style::Regular)
}

fn title_font(dpi: i32) -> BarFont {
    BarFont::new(dpi, LABEL_SIZE, Style::Bold)
}

fn clock_width(dc: HDC, font: &BarFont, clock: &str, dpi: i32) -> i32 {
    let digits = font.clock_width(dc, clock);
    digits + 2 * scale_preview(BRACKET, dpi)
}

/// The recording time in thin brackets. It stands on the title's baseline, and
/// the brackets reach equally far above and below the digits.
fn draw_clock(
    dc: HDC,
    font: &BarFont,
    clock: &str,
    left: i32,
    (top, bottom): (i32, i32),
    dpi: i32,
    [ink, colon, bracket]: [COLORREF; 3],
) {
    let px = |value| scale_preview(value, dpi);
    let foot = top + font.baseline(dc, bottom - top);
    // Capitals and digits of the bar's font are 0.69 of its size.
    let height = (LABEL_SIZE * 69 * dpi / 96 + 500) / 1000;
    let inner = left + px(BRACKET);
    font.draw_clock(dc, clock, inner, (top, bottom), [ink, colon]);
    let right = left + clock_width(dc, font, clock, dpi);
    let (above, below) = (foot - height - px(3), foot + px(3));
    for (bar, arm) in [(left, left), (right - px(1), right - px(3))] {
        for (x, y, width, height) in [
            (bar, above, px(1), below - above),
            (arm, above, px(3), px(1)),
            (arm, below - px(1), px(3), px(1)),
        ] {
            let place = RECT {
                left: x,
                top: y,
                right: x + width,
                bottom: y + height,
            };
            fill(dc, place, bracket);
        }
    }
}

/// Width of the state label and the clock, with the space on both sides.
pub(super) fn state_cell_width(
    dc: HDC,
    state: BarState,
    locale: Locale,
    dpi: i32,
    clock: Option<&str>,
) -> i32 {
    let font = title_font(dpi);
    let clock = clock.map_or(0, |clock| {
        scale_preview(CLOCK_GAP, dpi) + clock_width(dc, &font, clock, dpi)
    });
    2 * scale_preview(CELL_PADDING, dpi) + font.ink_width(dc, state.label(locale)) + clock
}

pub(super) fn welcome_prefix(locale: Locale) -> &'static str {
    locale.text("Welcome to ", "欢迎使用 ")
}

pub(super) fn create_preview_shortcut(pill: HWND) -> HWND {
    let class = wide("DFlowPreviewShortcut");
    let window_class = WNDCLASSW {
        lpfnWndProc: Some(preview_shortcut_proc),
        cbWndExtra: SHORTCUT_HOVER_SLOT + size_of::<isize>() as i32,
        hInstance: instance(),
        lpszClassName: class.as_ptr(),
        hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
        ..Default::default()
    };
    unsafe {
        if RegisterClassW(&window_class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return null_mut();
        }
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            class.as_ptr(),
            null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            pill,
            null_mut(),
            instance(),
            null(),
        )
    }
}

pub(super) unsafe extern "system" fn preview_shortcut_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            WM_ERASEBKGND => 1,
            WM_LBUTTONDOWN
                if PreviewBadge::from_id(GetWindowLongPtrW(hwnd, GWLP_USERDATA)).is_some() =>
            {
                SetCapture(hwnd);
                InvalidateRect(hwnd, null(), 0);
                let action = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
                if matches!(
                    PreviewBadge::from_id(action),
                    Some(PreviewBadge::Stop | PreviewBadge::Cancel | PreviewBadge::HoldCancel)
                ) {
                    PostMessageW(
                        GetAncestor(hwnd, GA_ROOTOWNER),
                        PREVIEW_HOLD,
                        0,
                        hwnd as LPARAM,
                    );
                }
                0
            }
            WM_MOUSEMOVE if GetWindowLongPtrW(hwnd, SHORTCUT_HOVER_SLOT) == 0 => {
                let mut tracking = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    ..Default::default()
                };
                if TrackMouseEvent(&mut tracking) != 0 {
                    SetWindowLongPtrW(hwnd, SHORTCUT_HOVER_SLOT, 1);
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_MOUSELEAVE | WM_SHOWWINDOW if msg == WM_MOUSELEAVE || wp == 0 => {
                SetWindowLongPtrW(hwnd, SHORTCUT_HOVER_SLOT, 0);
                InvalidateRect(hwnd, null(), 0);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_CAPTURECHANGED => {
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_LBUTTONUP if GetCapture() == hwnd => {
                ReleaseCapture();
                let point = POINT {
                    x: i32::from(lp as i16),
                    y: i32::from((lp >> 16) as i16),
                };
                let mut area = RECT::default();
                let action = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
                if PreviewBadge::from_id(action).is_some()
                    && GetClientRect(hwnd, &mut area) != 0
                    && PtInRect(&area, point) != 0
                {
                    let owner = GetAncestor(hwnd, GA_ROOTOWNER);
                    PostMessageW(owner, PREVIEW_ACTION, action as WPARAM, hwnd as LPARAM);
                }
                0
            }
            WM_PAINT => {
                paint_preview_window(hwnd, draw_preview_shortcut);
                0
            }
            WM_PRINTCLIENT => {
                draw_preview_shortcut(hwnd, wp as HDC);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn badge_glyph(badge: PreviewBadge) -> Option<Glyph> {
    match badge {
        PreviewBadge::CopyLast => Some(Glyph::Copy),
        PreviewBadge::Restore => Some(Glyph::Restore),
        PreviewBadge::Dismiss
        | PreviewBadge::ErrorDismiss
        | PreviewBadge::Copied
        | PreviewBadge::CopyFailed => Some(Glyph::Close),
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum ButtonItem<'a> {
    Glyph(Glyph),
    Label(&'a str),
    Key(&'a str),
}

fn button_items(badge: PreviewBadge, title: &str) -> Vec<ButtonItem<'_>> {
    let (label, keys) = title.split_once('\t').unwrap_or((title, ""));
    let glyph = badge_glyph(badge);
    let mut items = Vec::with_capacity(7);
    if let Some(glyph @ (Glyph::Copy | Glyph::Restore)) = glyph {
        items.push(ButtonItem::Glyph(glyph));
    }
    items.push(ButtonItem::Label(label));
    if let Some(glyph @ Glyph::Close) = glyph {
        items.push(ButtonItem::Glyph(glyph));
    }
    items.extend(
        keys.split('+')
            .filter(|key| !key.is_empty())
            .map(ButtonItem::Key),
    );
    items
}

/// A key's box is as wide as its letters need, and never narrower than tall.
pub(super) const KEY_HEIGHT: i32 = 19;
pub(super) const KEY_GAP: i32 = 4;

pub(super) fn key_width(dc: HDC, font: &BarFont, text: &str, dpi: i32) -> i32 {
    let px = |value| scale_preview(value, dpi);
    (font.ink_width(dc, text) + 2 * px(6)).max(px(KEY_HEIGHT))
}

/// Widths and gaps are those of what is visible, not of the letters' and icons'
/// own boxes, so that every space on the bar is what it looks like.
fn button_item_width(dc: HDC, font: &BarFont, item: ButtonItem<'_>, dpi: i32) -> i32 {
    match item {
        ButtonItem::Glyph(glyph) => scale_preview(glyph.span().1, dpi),
        ButtonItem::Label(text) => font.ink_width(dc, text),
        ButtonItem::Key(text) => key_width(dc, font, text, dpi),
    }
}

fn button_item_gap(previous: ButtonItem<'_>, item: ButtonItem<'_>, dpi: i32) -> i32 {
    let gap = if matches!((previous, item), (ButtonItem::Key(_), ButtonItem::Key(_))) {
        KEY_GAP
    } else {
        9
    };
    scale_preview(gap, dpi)
}

/// The button's width with its padding and the line on its left. Restore also
/// has a line on its right.
pub(super) fn measure_button(dc: HDC, badge: PreviewBadge, title: &str, dpi: i32) -> i32 {
    let font = button_font(dpi);
    let items = button_items(badge, title);
    let widths: i32 = items
        .iter()
        .map(|&item| button_item_width(dc, &font, item, dpi))
        .sum();
    let gaps: i32 = items
        .windows(2)
        .map(|pair| button_item_gap(pair[0], pair[1], dpi))
        .sum();
    let lines = 1 + i32::from(badge == PreviewBadge::Restore);
    widths + gaps + 2 * scale_preview(CELL_PADDING, dpi) + lines * scale_preview(1, dpi)
}

pub(super) fn draw_preview_shortcut(hwnd: HWND, dc: HDC) {
    unsafe {
        let mut area = RECT::default();
        GetClientRect(hwnd, &mut area);
        let action = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
        let Some(badge) = PreviewBadge::from_id(action) else {
            return;
        };
        let contrast = high_contrast();
        let pressed = GetCapture() == hwnd;
        let hover = GetWindowLongPtrW(hwnd, SHORTCUT_HOVER_SLOT) != 0;
        let colors = Colors::current(contrast);
        // Every button is flat, and lights up only under the pointer. The words
        // of the state's own action are bright, those of an extra one are grey,
        // and Restore has the colour of the audio it brings back. An icon takes
        // the colour of its words. Keys only explain, so they are always grey.
        let (background, ink) = if contrast {
            if hover || pressed {
                (
                    GetSysColor(COLOR_HIGHLIGHT),
                    GetSysColor(COLOR_HIGHLIGHTTEXT),
                )
            } else {
                (colors.raised, colors.text)
            }
        } else {
            (
                match (pressed, hover) {
                    (true, _) => palette::FIELD,
                    (_, true) => palette::HOVER,
                    _ => colors.ground,
                },
                match badge {
                    PreviewBadge::Restore => palette::SECOND,
                    PreviewBadge::CopyLast | PreviewBadge::MoveReset => colors.muted,
                    _ => colors.text,
                },
            )
        };
        let owner = GetWindow(hwnd, GW_OWNER);
        // These two sit in the top strip.
        let top = matches!(badge, PreviewBadge::CopyLast | PreviewBadge::Restore);
        let (background, ink) = if top {
            (
                pulsed_strip(owner, contrast, background),
                pulsed(owner, contrast, ink, palette::COPIED_TEXT),
            )
        } else {
            ([background; 2], ink)
        };
        let dpi = (GetWindowLongPtrW(owner, GWLP_USERDATA) as i32).abs();
        let dpi = if dpi == 0 {
            GetDpiForWindow(hwnd).max(96) as i32
        } else {
            dpi
        };
        let px = |n| scale_preview(n, dpi);
        let edge = px(1);
        let line = if top {
            pulsed(
                owner,
                contrast,
                colors.line,
                palette::blend(palette::COPIED[0], WHITE, 8),
            )
        } else {
            colors.line
        };
        fill(dc, area, line);
        slope(
            dc,
            RECT {
                left: edge,
                right: area.right
                    - if badge == PreviewBadge::Restore {
                        edge
                    } else {
                        0
                    },
                ..area
            },
            background,
        );
        let mut title = vec![0; GetWindowTextLengthW(hwnd) as usize + 1];
        let length = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32) as usize;
        let title = String::from_utf16_lossy(&title[..length]);
        let font = button_font(dpi);
        let mut left = edge + px(CELL_PADDING);
        let mut previous_item = None;
        for item in button_items(badge, &title) {
            if let Some(previous) = previous_item {
                left += button_item_gap(previous, item, dpi);
            }
            let width = button_item_width(dc, &font, item, dpi);
            match item {
                ButtonItem::Glyph(glyph) => {
                    let left = left - px(glyph.span().0);
                    glyph.draw(dc, left, (area.bottom - px(14)) / 2, dpi, ink);
                }
                ButtonItem::Label(text) => font.draw_flush(dc, text, left, 0, area.bottom, ink),
                ButtonItem::Key(text) => {
                    let top = (area.bottom - px(KEY_HEIGHT)) / 2;
                    let cap = RECT {
                        left,
                        top,
                        right: left + width,
                        bottom: top + px(KEY_HEIGHT),
                    };
                    let inner = RECT {
                        left: cap.left + edge,
                        top: cap.top + edge,
                        right: cap.right - edge,
                        bottom: cap.bottom - edge,
                    };
                    let line = if contrast {
                        colors.line
                    } else {
                        palette::BUTTON_LINE
                    };
                    fill(dc, cap, line);
                    fill(dc, inner, background[0]);
                    let text_left = left + (width - font.ink_width(dc, text)) / 2;
                    font.draw_flush(dc, text, text_left, 0, area.bottom, colors.muted);
                }
            }
            left += width;
            previous_item = Some(item);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_bubble_is_limited_to_welcome_and_successful_copy() {
        for state in BarState::STATES {
            let mut content = PreviewContent {
                state,
                hint: false,
                system: SystemText::None,
                text: String::new(),
                badge: None,
            };
            assert_eq!(
                allows_update(&content),
                matches!(state, BarState::StartupTip | BarState::Copied)
            );
            content.system = SystemText::LastLine;
            assert!(!allows_update(&content));
        }
    }

    #[test]
    fn update_bubble_is_localized_scaled_and_keeps_clear_of_the_next_button() {
        let dc = unsafe { GetDC(null_mut()) };
        let version = Version::parse("3.2.0").unwrap();
        for (locale, text) in [
            (Locale::English, "3.2.0 is out"),
            (Locale::SimplifiedChinese, "3.2.0 已发布"),
        ] {
            for dpi in [96, 144] {
                let px = |value| scale_preview(value, dpi);
                let title_end = px(100);
                let bubble = update_bubble(dc, dpi, locale, version, title_end, px(400)).unwrap();
                let area = bubble.rect();
                assert_eq!(bubble.label, text);
                assert_eq!(area.left, title_end + px(12));
                assert_eq!(area.bottom - area.top, px(20));
                assert!(
                    update_bubble(dc, dpi, locale, version, title_end, area.right + px(8) - 1)
                        .is_none()
                );
                assert!(
                    update_bubble(dc, dpi, locale, version, title_end, area.right + px(8))
                        .is_some()
                );
            }
        }
        unsafe { ReleaseDC(null_mut(), dc) };
    }

    #[test]
    fn update_bubble_holds_the_bar_and_leaves_a_full_second_after_exit() {
        let mut hold = UpdateHover::default();
        let now = Instant::now();
        assert!(!hold.poll(false, now));
        assert!(hold.poll(true, now));
        let left = now + Duration::from_secs(30);
        assert!(hold.holds(left));
        assert!(hold.poll(false, left));
        assert!(hold.poll(false, left + Duration::from_millis(999)));
        assert!(!hold.poll(false, left + Duration::from_secs(1)));
    }
    use unicode_width::UnicodeWidthStr;

    #[test]
    fn state_labels_hints_and_colors_cover_both_languages() {
        use crate::palette::*;
        use BarState::*;
        for (state, en, zh, color) in [
            (Starting, "Starting microphone…", "正在启动麦克风…", RED),
            (ListeningEarly, "Listening", "正在录音", RED),
            (Listening, "Listening", "正在录音", RED),
            (Quiet, "Listening", "正在录音", ATTENTION),
            (Reconnecting, "Reconnecting…", "正在重新连接…", ATTENTION),
            (Restored, "Listening", "正在录音", RED),
            (Holding, "Hold to abort", "继续按住以取消", DANGER),
            (Transcribing, "Transcribing…", "正在转写…", RED),
            (Stalled, "Transcribing…", "正在转写…", RED),
            (Cleanup, "Cleaning up…", "正在润色…", SECOND),
            (Copied, "Copied", "已复制", OK),
            (CopyFailed, "Copy failed", "复制失败", DANGER),
            (DictationFailed, "Dictation stopped", "听写中断", DANGER),
            (Error, "DFlow", "DFlow", DANGER),
            (StartupTip, "Welcome to DFlow :O", "欢迎使用 DFlow :O", RED),
            (MovePreview, "Move preview", "移动预览条", RED),
        ] {
            assert_eq!(state.label(Locale::English), en, "{state:?}");
            assert_eq!(state.label(Locale::SimplifiedChinese), zh, "{state:?}");
            assert_eq!(state.color(), color, "{state:?}");
            let (en_hint, zh_hint) = match state {
                Starting | ListeningEarly => ("Press again to discard", "再按一次将丢弃录音"),
                Listening => ("Waiting for transcript", "等待转写"),
                Quiet => ("Microphone is quiet", "麦克风音量过低"),
                Reconnecting => ("Recording continues", "录音仍在继续"),
                Restored => (
                    "Previous recording restored · Keep talking or stop",
                    "已恢复上次录音 · 可继续说话或停止",
                ),
                _ => ("", ""),
            };
            assert_eq!(state.hint(Locale::English), en_hint, "{state:?}");
            assert_eq!(state.hint(Locale::SimplifiedChinese), zh_hint, "{state:?}");
        }
    }

    #[test]
    fn place_bar_preserves_the_default_and_clamps_anchored_edges() {
        let work = RECT {
            left: -1200,
            top: 50,
            right: 0,
            bottom: 850,
        };
        let width = 400;
        let height = 100;
        let dpi = 144;
        let place = |anchor| place_bar(work, width, height, anchor, dpi);
        assert_eq!(
            place(None),
            (
                (work.left + work.right - width) / 2,
                work.bottom - height - 24 * dpi / 96
            )
        );
        assert_eq!(place(Some((0.5, 0.5))), (-800, 350));
        assert_eq!(place(Some((0.0, 0.0))), (work.left, work.top));
        assert_eq!(
            place(Some((1.0, 1.0))),
            (work.right - width, work.bottom - height)
        );
    }

    #[test]
    fn preview_paints_strips_and_left_aligned_rows_at_normal_and_high_dpi() {
        unsafe {
            let pill = create_pill(null_mut());
            assert!(!pill.is_null());
            let screen = GetDC(null_mut());
            let dc = CreateCompatibleDC(screen);
            let colors = Colors::current(high_contrast());
            for dpi in [96, 144] {
                let px = |value| scale_preview(value, dpi);
                SetWindowLongPtrW(pill, GWLP_USERDATA, dpi as isize);
                set_bar_style(pill, BarState::Listening, Locale::English, false, 0);
                let width = px(560);
                for rows in 1..=3 {
                    let height = bar_height(rows, dpi);
                    if dpi == 96 {
                        assert_eq!(height, 85 + rows * 22);
                    }
                    let bitmap = CreateCompatibleBitmap(screen, width, height);
                    let previous = SelectObject(dc, bitmap);
                    let sample = vec!["Agjp & 听写"; rows as usize].join("\r\n");
                    SetWindowTextW(pill, wide(&sample).as_ptr());
                    SetWindowPos(
                        pill,
                        null_mut(),
                        0,
                        0,
                        width,
                        height,
                        SWP_NOACTIVATE | SWP_NOZORDER,
                    );
                    SendMessageW(pill, WM_PRINTCLIENT, dc as WPARAM, 0);
                    let (edge, strip) = (px(1), px(STRIP_HEIGHT));
                    let (head, foot) = (edge + strip, height - 2 * edge - strip);
                    for y in [head, foot] {
                        assert_eq!(GetPixel(dc, width / 2, y), colors.line, "line at {y}");
                    }
                    if !high_contrast() {
                        let rim = |y| GetPixel(dc, width / 2, y);
                        assert_eq!(
                            (rim(0), rim(height - 1)),
                            (palette::RIM[0], palette::RIM[2])
                        );
                    }
                    for (x, y, color) in [
                        (width / 2, head + 2 * edge, colors.ground),
                        (width / 2, head / 2, colors.ground),
                        (edge, height - 2 * edge, colors.ground),
                        (width - 2 * edge, height - 2 * edge, colors.ground),
                    ] {
                        assert_eq!(GetPixel(dc, x, y), color, "({x}, {y})");
                    }
                    // The light is dimmed until there is a recording.
                    let light = |state| {
                        set_bar_style(pill, state, Locale::English, false, 0);
                        set_ruler(
                            pill,
                            Ruler {
                                right: width - edge,
                                ..Default::default()
                            },
                        );
                        SendMessageW(pill, WM_PRINTCLIENT, dc as WPARAM, 0);
                        let area = ruler_bounds(pill);
                        GetPixel(dc, area.left + px(9), area.top + px(9))
                    };
                    assert_ne!(light(BarState::Transcribing), light(BarState::Listening));
                    // The state, the text and the light start on one edge.
                    let start = |top: i32, bottom: i32| {
                        (px(10)..px(40))
                            .find(|&x| (top..bottom).any(|y| GetPixel(dc, x, y) != colors.ground))
                    };
                    let left = edge + px(PREVIEW_SIDE_PADDING);
                    let body = head + edge + px(9);
                    assert_eq!(start(edge + px(8), edge + px(24)), Some(left), "{dpi} dpi");
                    assert_eq!(start(foot + px(8), foot + px(24)), Some(left), "{dpi} dpi");
                    let text = start(body, body + px(22)).unwrap();
                    assert!((text - left).abs() <= 1, "{dpi} dpi: {text}");
                    if !high_contrast() {
                        assert_eq!(light(BarState::Listening), palette::RED);
                    }
                    for row in 0..rows {
                        let top = head + edge + px(9) + row * px(22);
                        let ink = |x: i32| {
                            (top..top + px(22)).any(|y| GetPixel(dc, x, y) != colors.ground)
                        };
                        assert!((px(15)..px(28)).any(ink));
                        assert!(!(edge..px(14)).any(ink) && !ink(width / 2));
                    }
                    SelectObject(dc, previous);
                    DeleteObject(bitmap);
                }
            }
            DeleteDC(dc);
            ReleaseDC(null_mut(), screen);
            DestroyWindow(pill);
        }
    }

    #[test]
    fn the_copied_pulse_shows_once_and_ends_before_the_bar_closes() {
        let at = |ms| copied_pulse(Duration::from_millis(ms));
        assert_eq!((at(0), at(100)), (0.0, 1.0));
        assert!(at(250) > at(450) && at(450) > at(600));
        assert_eq!((at(651), at(2900)), (0.0, 0.0));
    }

    #[test]
    fn marks_the_lines_that_come_from_dflow() {
        use SystemText::*;
        let text = "one\ntwo\nthree";
        assert_eq!(None.paragraphs(text), [(false, text)]);
        assert_eq!(
            All.paragraphs(text),
            [(true, "one"), (true, "two"), (true, "three")]
        );
        assert_eq!(
            FirstLine.paragraphs(text),
            [(true, "one"), (false, "two"), (false, "three")]
        );
        assert_eq!(
            LastLine.paragraphs(text),
            [(false, "one\ntwo"), (true, "three")]
        );
    }

    #[test]
    fn preview_rolls_forward_by_wrapped_lines() {
        let preview = |text| transcript_preview(text, |line| line.width() <= 8);
        assert_eq!(preview("one two three"), "one two\r\nthree");
        assert_eq!(
            preview("one two three four five six seven"),
            "four\r\nfive six\r\nseven"
        );
        assert_eq!(preview("界界界界界界界界界"), "界界界界\r\n界界界界\r\n界");
    }
}
