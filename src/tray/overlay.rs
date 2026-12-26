//! Preview overlay windows: the bar ("pill"), its shortcut buttons, painting and placement.

use crate::tray::{instance, wide};
use dflow::{hotkey::Hotkey, locale::Locale};
use std::{
    collections::VecDeque,
    ptr::{null, null_mut},
    time::Duration,
};
use unicode_segmentation::UnicodeSegmentation;
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    UI::{
        Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
        HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
        Input::KeyboardAndMouse::*,
        WindowsAndMessaging::*,
    },
};

pub(super) const PREVIEW_ACTION: u32 = WM_APP + 4;
pub(super) const PREVIEW_HOLD: u32 = WM_APP + 5;
pub(super) const PREVIEW_DRAG_START: u32 = WM_APP + 7;
pub(super) const PREVIEW_DRAG: u32 = WM_APP + 8;
pub(super) const PREVIEW_DRAG_END: u32 = WM_APP + 9;
pub(super) const ABORT_HOLD: Duration = Duration::from_millis(750);
pub(super) const COMPLETED_PREVIEW_TIME: Duration = Duration::from_secs(3);
pub(super) const FAILURE_NOTICE_TIME: Duration = Duration::from_secs(6);
pub(super) const LAUNCH_PREVIEW_TIME: Duration = Duration::from_secs(7);
pub(super) const PREVIEW_LINES: usize = 3;
pub(super) const PREVIEW_SIDE_PADDING: i32 = 12;
pub(super) const PREVIEW_VERTICAL_PADDING: i32 = 10;
pub(super) const PREVIEW_LINE_GAP: i32 = 3;
pub(super) const PREVIEW_ACCENT_WIDTH: i32 = 3;
pub(super) const SHORTCUT_HEIGHT: i32 = 23;
pub(super) const SHORTCUT_GAP: i32 = 4;
pub(super) const SHORTCUT_MIN_WIDTH: i32 = 72;
pub(super) const PROGRESS_CYCLE_MS: isize = 1100;
pub(super) const PILL_WELCOME_SLOT: i32 = size_of::<isize>() as i32;
pub(super) const PILL_BADGE_SLOT: i32 = PILL_WELCOME_SLOT + size_of::<isize>() as i32;
pub(super) const SHORTCUT_COPY_READY_SLOT: i32 = size_of::<isize>() as i32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(isize)]
pub(super) enum PreviewBadge {
    Cancel = 0,
    Stop = 1,
    SkipCleanup,
    Dismiss,
    Transcribing,
    Copying,
    Copied,
    CopyFailed,
    Listening,
    CopyLast,
    Holding,
    Reconnecting,
    ErrorDismiss,
    MoveDone,
    MoveReset,
    HoldCancel,
    Restore,
}

impl PreviewBadge {
    pub(super) fn from_id(id: isize) -> Option<Self> {
        const BADGES: [PreviewBadge; 17] = [
            PreviewBadge::Cancel,
            PreviewBadge::Stop,
            PreviewBadge::SkipCleanup,
            PreviewBadge::Dismiss,
            PreviewBadge::Transcribing,
            PreviewBadge::Copying,
            PreviewBadge::Copied,
            PreviewBadge::CopyFailed,
            PreviewBadge::Listening,
            PreviewBadge::CopyLast,
            PreviewBadge::Holding,
            PreviewBadge::Reconnecting,
            PreviewBadge::ErrorDismiss,
            PreviewBadge::MoveDone,
            PreviewBadge::MoveReset,
            PreviewBadge::HoldCancel,
            PreviewBadge::Restore,
        ];
        BADGES.get(id as usize).copied()
    }

    pub(super) fn working(self) -> bool {
        matches!(self, Self::Transcribing | Self::SkipCleanup | Self::Copying)
    }

    pub(super) fn clickable(self) -> bool {
        matches!(
            self,
            Self::Cancel
                | Self::Stop
                | Self::SkipCleanup
                | Self::Dismiss
                | Self::ErrorDismiss
                | Self::Copied
                | Self::CopyFailed
                | Self::CopyLast
                | Self::Holding
                | Self::MoveDone
                | Self::MoveReset
                | Self::HoldCancel
                | Self::Restore
        )
    }

    pub(super) fn accent(self) -> Option<COLORREF> {
        match self {
            Self::Listening | Self::Cancel | Self::HoldCancel | Self::Stop | Self::CopyLast => {
                Some(rgb(0, 129, 146))
            }
            Self::Transcribing => Some(rgb(27, 104, 227)),
            Self::SkipCleanup => Some(rgb(126, 69, 211)),
            Self::Copying => Some(rgb(0, 119, 193)),
            Self::Copied => Some(rgb(0, 137, 77)),
            Self::CopyFailed | Self::ErrorDismiss => Some(rgb(184, 70, 24)),
            Self::Holding => Some(rgb(207, 66, 39)),
            Self::Restore => Some(rgb(126, 69, 211)),
            Self::Reconnecting => Some(rgb(191, 122, 0)),
            Self::Dismiss | Self::MoveDone | Self::MoveReset => None,
        }
    }

    pub(super) fn countdown(action: isize) -> Option<Duration> {
        match action {
            value if value == Self::Dismiss as isize => Some(LAUNCH_PREVIEW_TIME),
            value if value == Self::ErrorDismiss as isize => Some(FAILURE_NOTICE_TIME),
            value if value == Self::Copied as isize => Some(COMPLETED_PREVIEW_TIME),
            _ => None,
        }
    }

    pub(super) fn label(self, hotkey: Option<Hotkey>, locale: Locale) -> String {
        let label = match self {
            Self::Cancel => locale.text("CANCEL", "取消"),
            Self::Stop => locale.text("STOP & COPY", "停止并复制"),
            Self::SkipCleanup => locale.text("SKIP CLEANUP", "跳过润色环节"),
            Self::Dismiss => locale.text("DISMISS", "知道了"),
            Self::ErrorDismiss => locale.text("DISMISS", "关闭"),
            Self::Transcribing => locale.text("TRANSCRIBING…", "正在转写…"),
            Self::Copying => locale.text("COPYING…", "正在复制…"),
            Self::Copied => locale.text("COPIED ×", "已复制 ×"),
            Self::CopyFailed => locale.text("COPY FAILED ×", "复制失败 ×"),
            Self::Listening => locale.text("LISTENING…", "正在录音…"),
            Self::CopyLast => locale.text("COPY LAST TRANSCRIPT", "复制上次听写结果"),
            Self::Restore => locale.text("RESTORE PREVIOUS", "恢复上次听写"),
            Self::HoldCancel => locale.text("HOLD TO CANCEL", "按住取消"),
            Self::Holding => locale.text("HOLD TO ABORT", "继续按住以取消"),
            Self::Reconnecting => locale.text("RECONNECTING…", "正在重新连接…"),
            Self::MoveDone => locale.text("DONE", "完成"),
            Self::MoveReset => locale.text("RESET POSITION", "重置位置"),
        };
        match hotkey {
            Some(hotkey)
                if matches!(
                    self,
                    Self::Cancel | Self::HoldCancel | Self::Stop | Self::SkipCleanup
                ) =>
            {
                format!("{label} · {}", hotkey.to_string().to_ascii_uppercase())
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

pub(super) struct PreviewContent {
    pub(super) text: String,
    pub(super) badge: Option<PreviewBadge>,
    pub(super) pill_badge: Option<PreviewBadge>,
}

pub(super) fn blend_color(base: COLORREF, ink: COLORREF, ink_parts: u32) -> COLORREF {
    let mut color = 0;
    for shift in [0, 8, 16] {
        let base_channel = (base >> shift) & 0xff;
        let ink_channel = (ink >> shift) & 0xff;
        color |= (((12 - ink_parts) * base_channel + ink_parts * ink_channel) / 12) << shift;
    }
    color
}

pub(super) const fn rgb(red: u32, green: u32, blue: u32) -> COLORREF {
    red | (green << 8) | (blue << 16)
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

pub(super) fn scale_preview(px: i32, dpi: i32) -> i32 {
    (px * dpi + 48) / 96
}

pub(super) fn preview_text_height(rows: i32, line_height: i32, dpi: i32) -> i32 {
    rows * line_height + (rows - 1) * scale_preview(PREVIEW_LINE_GAP, dpi)
}

pub(super) fn place_bar(
    work: RECT,
    width: i32,
    height: i32,
    button_row: i32,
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
        top.clamp((work.top + button_row).min(bottom_limit), bottom_limit),
    )
}

pub(super) fn monitor_work_area(monitor: HMONITOR) -> Option<RECT> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    (unsafe { GetMonitorInfoW(monitor, &mut info) } != 0).then_some(info.rcWork)
}

pub(super) fn line_height(dc: HDC, dpi: i32) -> i32 {
    let mut metrics = TEXTMETRICW::default();
    if unsafe { GetTextMetricsW(dc, &mut metrics) } != 0 {
        metrics.tmHeight
    } else {
        scale_preview(18, dpi)
    }
}

pub(super) fn create_pill(owner: HWND) -> HWND {
    let class = wide("DFlowPreview");
    let window_class = WNDCLASSW {
        lpfnWndProc: Some(pill_proc),
        cbWndExtra: PILL_BADGE_SLOT + size_of::<isize>() as i32,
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
            WS_POPUP | WS_BORDER | WS_CLIPCHILDREN,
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
                paint_preview_window(hwnd, draw_pill);
                0
            }
            WM_PRINTCLIENT => {
                draw_pill(hwnd, wp as HDC);
                0
            }
            WM_NCHITTEST => HTCLIENT as LRESULT,
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            WM_SETCURSOR => {
                SetCursor(LoadCursorW(null_mut(), IDC_SIZEALL));
                1
            }
            WM_LBUTTONDOWN => {
                SetCapture(hwnd);
                if GetCapture() == hwnd {
                    post_preview_pointer(hwnd, PREVIEW_DRAG_START, lp);
                }
                0
            }
            WM_MOUSEMOVE if GetCapture() == hwnd => {
                post_preview_pointer(hwnd, PREVIEW_DRAG, lp);
                0
            }
            WM_LBUTTONUP if GetCapture() == hwnd => {
                post_preview_pointer(hwnd, PREVIEW_DRAG, lp);
                ReleaseCapture(); // WM_CAPTURECHANGED posts PREVIEW_DRAG_END.
                0
            }
            WM_CAPTURECHANGED => {
                PostMessageW(GetWindow(hwnd, GW_OWNER), PREVIEW_DRAG_END, 0, 0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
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
        let mut area = RECT::default();
        GetClientRect(hwnd, &mut area);
        let buffer = CreateCompatibleDC(dc);
        let bitmap = CreateCompatibleBitmap(dc, area.right, area.bottom);
        if buffer.is_null() || bitmap.is_null() {
            draw(hwnd, dc);
        } else {
            let previous = SelectObject(buffer, bitmap);
            draw(hwnd, buffer);
            BitBlt(dc, 0, 0, area.right, area.bottom, buffer, 0, 0, SRCCOPY);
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

pub(super) fn draw_pill(hwnd: HWND, dc: HDC) {
    unsafe {
        let mut area = RECT::default();
        GetClientRect(hwnd, &mut area);
        let layout_dpi = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as i32;
        let preview = layout_dpi > 0;
        let dpi = layout_dpi.abs().max(96);
        let face = GetSysColor(COLOR_BTNFACE);
        let badge = PreviewBadge::from_id(GetWindowLongPtrW(hwnd, PILL_BADGE_SLOT) - 1);
        let accent = badge.and_then(PreviewBadge::accent);
        let contrast = high_contrast();
        let white_welcome = badge == Some(PreviewBadge::Dismiss) && !contrast;
        let ink = if white_welcome {
            rgb(23, 23, 23)
        } else {
            GetSysColor(COLOR_BTNTEXT)
        };
        let background = if white_welcome {
            rgb(255, 255, 255)
        } else {
            match accent {
                Some(accent) if !contrast => blend_color(face, accent, 2),
                _ if preview && !contrast => blend_color(face, ink, 1),
                _ => face,
            }
        };
        SetDCBrushColor(dc, background);
        FillRect(dc, &area, GetStockObject(DC_BRUSH));
        if let Some(accent) = accent {
            let edge = RECT {
                right: scale_preview(PREVIEW_ACCENT_WIDTH, dpi),
                ..area
            };
            SetDCBrushColor(
                dc,
                if contrast {
                    GetSysColor(COLOR_HIGHLIGHT)
                } else {
                    accent
                },
            );
            FillRect(dc, &edge, GetStockObject(DC_BRUSH));
        }
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, ink);
        let font = GetWindowLongPtrW(hwnd, 0) as HFONT;
        let previous = if font.is_null() {
            null_mut()
        } else {
            SelectObject(dc, font)
        };
        let mut text = vec![0; GetWindowTextLengthW(hwnd) as usize + 1];
        let length = GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32);
        let inset = scale_preview(PREVIEW_SIDE_PADDING, dpi);
        area.left += inset;
        area.right -= inset;
        if preview {
            let rows = text[..length as usize].split(|&unit| unit == b'\n' as u16);
            let height = line_height(dc, dpi);
            let block = preview_text_height(rows.clone().count() as i32, height, dpi);
            area.top += (area.bottom - area.top - block).max(0) / 2;
            let prefix = GetWindowLongPtrW(hwnd, PILL_WELCOME_SLOT) as usize;
            for (index, row) in rows.enumerate() {
                let row = row.strip_suffix(&[b'\r' as u16]).unwrap_or(row);
                area.bottom = area.top + height;
                if !(prefix > 0 && index == 0 && draw_welcome_title(dc, row, area, dpi, prefix)) {
                    DrawTextW(
                        dc,
                        row.as_ptr(),
                        row.len() as i32,
                        &mut area,
                        DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
                    );
                }
                area.top += height + scale_preview(PREVIEW_LINE_GAP, dpi);
            }
        } else {
            let flags = DT_CENTER | DT_WORDBREAK | DT_NOPREFIX;
            let mut measured = area;
            DrawTextW(
                dc,
                text.as_ptr(),
                length,
                &mut measured,
                flags | DT_CALCRECT,
            );
            area.top += (area.bottom - measured.bottom).max(0) / 2;
            DrawTextW(dc, text.as_ptr(), length, &mut area, flags);
        }
        if !previous.is_null() {
            SelectObject(dc, previous);
        }
    }
}

pub(super) fn welcome_prefix(locale: Locale) -> &'static str {
    locale.text("Welcome to ", "欢迎使用 ")
}

pub(super) fn draw_welcome_title(
    dc: HDC,
    row: &[u16],
    area: RECT,
    dpi: i32,
    prefix: usize,
) -> bool {
    if row.len() <= prefix {
        return false;
    }
    let (welcome, name) = row.split_at(prefix);
    let bold = create_indicator_font_with_weight(dpi, 14, FW_BOLD);
    if bold.is_null() {
        return false;
    }
    unsafe {
        let mut regular_size = SIZE::default();
        let mut bold_size = SIZE::default();
        GetTextExtentPoint32W(
            dc,
            welcome.as_ptr(),
            welcome.len() as i32,
            &mut regular_size,
        );
        let regular = SelectObject(dc, bold);
        GetTextExtentPoint32W(dc, name.as_ptr(), name.len() as i32, &mut bold_size);
        let start = (area.left + area.right - regular_size.cx - bold_size.cx) / 2;
        let top = area.top + (area.bottom - area.top - bold_size.cy) / 2;
        TextOutW(
            dc,
            start + regular_size.cx,
            top,
            name.as_ptr(),
            name.len() as i32,
        );
        SelectObject(dc, regular);
        TextOutW(dc, start, top, welcome.as_ptr(), welcome.len() as i32);
        DeleteObject(bold);
    }
    true
}

pub(super) fn create_preview_shortcut(pill: HWND) -> HWND {
    let class = wide("DFlowPreviewShortcut");
    let window_class = WNDCLASSW {
        lpfnWndProc: Some(preview_shortcut_proc),
        cbWndExtra: 2 * size_of::<isize>() as i32,
        hInstance: instance(),
        lpszClassName: class.as_ptr(),
        hCursor: unsafe { LoadCursorW(null_mut(), IDC_HAND) },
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
            WM_SETCURSOR
                if !PreviewBadge::from_id(GetWindowLongPtrW(hwnd, GWLP_USERDATA))
                    .is_some_and(PreviewBadge::clickable) =>
            {
                SetCursor(LoadCursorW(null_mut(), IDC_ARROW));
                1
            }
            WM_LBUTTONDOWN
                if PreviewBadge::from_id(GetWindowLongPtrW(hwnd, GWLP_USERDATA))
                    .is_some_and(PreviewBadge::clickable) =>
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
                if PreviewBadge::from_id(action).is_some_and(PreviewBadge::clickable)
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

pub(super) fn draw_preview_shortcut(hwnd: HWND, dc: HDC) {
    let mut area = RECT::default();
    let mut text = [0; 64];
    unsafe {
        GetClientRect(hwnd, &mut area);
        let action = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
        let badge = PreviewBadge::from_id(action).unwrap_or(PreviewBadge::Cancel);
        let copy_button = badge == PreviewBadge::CopyLast;
        let face = GetSysColor(COLOR_BTNFACE);
        let ink = GetSysColor(COLOR_BTNTEXT);
        let highlight = GetSysColor(COLOR_HIGHLIGHT);
        let contrast = high_contrast();
        let accent = if contrast {
            highlight
        } else if copy_button && GetWindowLongPtrW(hwnd, SHORTCUT_COPY_READY_SLOT) != 0 {
            rgb(54, 98, 172)
        } else {
            badge.accent().unwrap_or(highlight)
        };
        let pressed = GetCapture() == hwnd && badge != PreviewBadge::Holding;
        let background = if pressed {
            highlight
        } else if contrast {
            face
        } else {
            match badge {
                PreviewBadge::Cancel | PreviewBadge::HoldCancel | PreviewBadge::Stop => {
                    blend_color(face, ink, 1)
                }
                PreviewBadge::CopyLast => blend_color(face, accent, 2),
                _ => blend_color(face, accent, 3),
            }
        };
        let dpi = GetDpiForWindow(hwnd).max(96) as i32;
        SetDCBrushColor(dc, background);
        FillRect(dc, &area, GetStockObject(DC_BRUSH));
        if badge.clickable() && badge != PreviewBadge::Holding {
            SetDCBrushColor(
                dc,
                if pressed {
                    GetSysColor(COLOR_HIGHLIGHTTEXT)
                } else if contrast {
                    ink
                } else if copy_button {
                    GetSysColor(COLOR_WINDOWFRAME)
                } else {
                    accent
                },
            );
            FrameRect(dc, &area, GetStockObject(DC_BRUSH));
        }
        if copy_button {
            let owner = GetWindow(hwnd, GW_OWNER);
            let preview_dpi = (GetWindowLongPtrW(owner, GWLP_USERDATA) as i32)
                .abs()
                .max(96);
            let inset = GetSystemMetricsForDpi(SM_CXBORDER, preview_dpi as u32);
            let edge = RECT {
                left: inset,
                top: 1,
                right: inset + scale_preview(PREVIEW_ACCENT_WIDTH, preview_dpi),
                bottom: area.bottom - 1,
            };
            SetDCBrushColor(
                dc,
                if pressed {
                    GetSysColor(COLOR_HIGHLIGHTTEXT)
                } else {
                    accent
                },
            );
            FillRect(dc, &edge, GetStockObject(DC_BRUSH));
            area.left = edge.right;
        }
        let progress = GetWindowLongPtrW(hwnd, 0);
        let width = area.right;
        let mut track = area;
        if badge.working() {
            let segment = width / 3;
            let start =
                ((width + segment) as isize * progress / PROGRESS_CYCLE_MS) as i32 - segment;
            track.left = start.max(0);
            track.right = (start + segment).min(width);
        } else if let Some(duration) = PreviewBadge::countdown(action) {
            track.right = (width as isize * progress / duration.as_millis() as isize) as i32;
        } else if badge == PreviewBadge::Holding {
            track.right = (width as isize * progress / ABORT_HOLD.as_millis() as isize) as i32;
        } else {
            track.right = 0;
        }
        if track.right > track.left {
            track.top = track.bottom - scale_preview(3, dpi);
            SetDCBrushColor(
                dc,
                if pressed && contrast {
                    GetSysColor(COLOR_HIGHLIGHTTEXT)
                } else {
                    accent
                },
            );
            FillRect(dc, &track, GetStockObject(DC_BRUSH));
        }
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(
            dc,
            if pressed {
                GetSysColor(COLOR_HIGHLIGHTTEXT)
            } else {
                ink
            },
        );
        let length = GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32).max(0) as usize;
        let label = &text[..length];
        let style = ShortcutStyle::for_label(label);
        let font = style.font(dpi);
        if !font.is_null() {
            let previous = SelectObject(dc, font);
            let tracking = style.tracking(dpi);
            let previous_tracking = SetTextCharacterExtra(dc, tracking);
            let width = shortcut_text_width(dc, label, tracking);
            let mut metrics = TEXTMETRICW::default();
            // Centre the glyphs, not the font's line box: capitals and CJK ideographs both
            // have their visual middle about 0.37 em above the baseline.
            let top = if GetTextMetricsW(dc, &mut metrics) != 0 {
                let em = metrics.tmHeight - metrics.tmInternalLeading;
                (area.top + area.bottom) / 2 + (em * 37 + 50) / 100 - metrics.tmAscent
            } else {
                area.top
            };
            TextOutW(
                dc,
                (area.left + area.right - width) / 2,
                top,
                label.as_ptr(),
                label.len() as i32,
            );
            SetTextCharacterExtra(dc, previous_tracking);
            SelectObject(dc, previous);
            DeleteObject(font);
        }
    }
}

pub(super) fn is_ideographic(character: char) -> bool {
    matches!(character, '\u{2E80}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{FF00}'..='\u{FFEF}')
}

/// Type and box metrics for the small overlay buttons, in 96-dpi pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ShortcutStyle {
    pub(super) face: &'static str,
    pub(super) charset: u8,
    pub(super) size: i32,
    pub(super) tracking: i32,
    pub(super) padding: i32,
    pub(super) height: i32,
}

impl ShortcutStyle {
    pub(super) const LATIN: Self = Self {
        face: "Segoe UI",
        charset: ANSI_CHARSET,
        size: 11,
        tracking: 0,
        padding: 18,
        height: SHORTCUT_HEIGHT,
    };
    // Chinese glyphs borrowed by Segoe UI at 11 px set too close and too small; use the
    // native CJK UI face a size up, with a pixel of tracking and a roomier box.
    pub(super) const IDEOGRAPHIC: Self = Self {
        face: "Microsoft YaHei UI",
        charset: DEFAULT_CHARSET,
        size: 13,
        tracking: 1,
        padding: 32,
        height: 27,
    };

    pub(super) fn for_label(label: &[u16]) -> Self {
        Self::for_label_characters(char::decode_utf16(label.iter().copied()).filter_map(Result::ok))
    }

    pub(super) fn for_label_characters(mut label: impl Iterator<Item = char>) -> Self {
        if label.any(is_ideographic) {
            Self::IDEOGRAPHIC
        } else {
            Self::LATIN
        }
    }

    pub(super) fn font(self, dpi: i32) -> HFONT {
        create_font(dpi, self.size, FW_NORMAL, self.face, self.charset)
    }

    pub(super) fn tracking(self, dpi: i32) -> i32 {
        scale_preview(self.tracking, dpi)
    }
}

/// Ink width of a label drawn with `tracking` set: GDI adds the extra after every
/// character, including the last, which would push centred text off by a pixel.
pub(super) fn shortcut_text_width(dc: HDC, label: &[u16], tracking: i32) -> i32 {
    let mut size = SIZE::default();
    unsafe { GetTextExtentPoint32W(dc, label.as_ptr(), label.len() as i32, &mut size) };
    size.cx - if label.is_empty() { 0 } else { tracking }
}

pub(super) fn create_indicator_font(dpi: i32, size: i32) -> HFONT {
    create_indicator_font_with_weight(dpi, size, FW_NORMAL)
}

pub(super) fn create_indicator_font_with_weight(dpi: i32, size: i32, weight: u32) -> HFONT {
    create_font(dpi, size, weight, "Segoe UI", ANSI_CHARSET)
}

pub(super) fn create_font(dpi: i32, size: i32, weight: u32, face: &str, charset: u8) -> HFONT {
    let mut font = LOGFONTW {
        lfHeight: -(size * dpi + 48) / 96,
        lfWeight: weight as i32,
        lfCharSet: charset,
        lfQuality: CLEARTYPE_QUALITY,
        ..Default::default()
    };
    for (slot, unit) in font.lfFaceName.iter_mut().zip(face.encode_utf16()) {
        *slot = unit;
    }
    unsafe { CreateFontIndirectW(&font) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_width::UnicodeWidthStr;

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
        let button_row = scale_preview(ShortcutStyle::IDEOGRAPHIC.height, dpi)
            + scale_preview(SHORTCUT_GAP, dpi);
        let place = |anchor| place_bar(work, width, height, button_row, anchor, dpi);
        assert_eq!(
            place(None),
            (
                (work.left + work.right - width) / 2,
                work.bottom - height - 24 * dpi / 96
            )
        );
        assert_eq!(place(Some((0.5, 0.5))), (-800, 350));
        assert_eq!(place(Some((0.0, 0.0))), (work.left, work.top + button_row));
        assert_eq!(
            place(Some((1.0, 1.0))),
            (work.right - width, work.bottom - height)
        );
    }

    #[test]
    fn indicator_resolves_to_segoe_ui() {
        let font = create_indicator_font(96, 14);
        assert!(!font.is_null());
        let dc = unsafe { CreateCompatibleDC(null_mut()) };
        assert!(!dc.is_null());
        let previous = unsafe { SelectObject(dc, font) };
        let mut name = [0; 32];
        let length = unsafe { GetTextFaceW(dc, name.len() as i32, name.as_mut_ptr()) };
        unsafe {
            SelectObject(dc, previous);
            DeleteDC(dc);
            DeleteObject(font);
        }
        assert!(length > 0);
        let end = name.iter().position(|&unit| unit == 0).unwrap();
        assert_eq!(String::from_utf16_lossy(&name[..end]), "Segoe UI");
    }

    #[test]
    fn preview_paints_centered_rows_at_normal_and_high_dpi() {
        unsafe {
            let pill = create_pill(null_mut());
            assert!(!pill.is_null());
            let screen = GetDC(null_mut());
            let dc = CreateCompatibleDC(screen);
            let face = GetSysColor(COLOR_BTNFACE);
            let background = if high_contrast() {
                face
            } else {
                blend_color(face, GetSysColor(COLOR_BTNTEXT), 1)
            };
            for dpi in [96, 144] {
                let font = create_indicator_font(dpi, 14);
                assert!(!font.is_null());
                let previous_font = SelectObject(dc, font);
                SetWindowLongPtrW(pill, 0, font as isize);
                SetWindowLongPtrW(pill, GWLP_USERDATA, dpi as isize);
                let line = line_height(dc, dpi);
                let padding = scale_preview(PREVIEW_VERTICAL_PADDING, dpi);
                let gap = scale_preview(PREVIEW_LINE_GAP, dpi);
                let width = scale_preview(300, dpi);
                for rows in 1..=3 {
                    let height = preview_text_height(rows, line, dpi) + 2 * padding;
                    let bitmap = CreateCompatibleBitmap(screen, width, height);
                    assert!(!bitmap.is_null());
                    let previous_bitmap = SelectObject(dc, bitmap);
                    let sample = vec!["Agjp & Agjp"; rows as usize].join("\r\n");
                    SetWindowTextW(pill, wide(&sample).as_ptr());
                    let mut area = RECT {
                        left: 0,
                        top: 0,
                        right: width,
                        bottom: height,
                    };
                    AdjustWindowRect(&mut area, WS_POPUP | WS_BORDER | WS_CLIPCHILDREN, 0);
                    SetWindowPos(
                        pill,
                        null_mut(),
                        0,
                        0,
                        area.right - area.left,
                        area.bottom - area.top,
                        SWP_NOACTIVATE | SWP_NOZORDER,
                    );
                    SendMessageW(pill, WM_PRINTCLIENT, dc as WPARAM, 0);
                    let ink = |y| {
                        ((width / 4)..(3 * width / 4)).any(|x| GetPixel(dc, x, y) != background)
                    };
                    assert!(!(0..padding).any(ink));
                    assert!(!(height - padding..height).any(ink));
                    for row in 0..rows {
                        let top = padding + row * (line + gap);
                        assert!((top..top + line).any(ink));
                        if row + 1 < rows {
                            assert!(!(top + line..top + line + gap).any(ink));
                        }
                    }
                    SetWindowLongPtrW(pill, PILL_BADGE_SLOT, PreviewBadge::Dismiss as isize + 1);
                    SendMessageW(pill, WM_PRINTCLIENT, dc as WPARAM, 0);
                    let welcome = if high_contrast() {
                        face
                    } else {
                        rgb(255, 255, 255)
                    };
                    assert_eq!(GetPixel(dc, width / 2, 0), welcome);
                    SetWindowLongPtrW(pill, PILL_BADGE_SLOT, 0);
                    SelectObject(dc, previous_bitmap);
                    DeleteObject(bitmap);
                }
                SetWindowLongPtrW(pill, 0, 0);
                SelectObject(dc, previous_font);
                DeleteObject(font);
            }
            DeleteDC(dc);
            ReleaseDC(null_mut(), screen);
            DestroyWindow(pill);
        }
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
