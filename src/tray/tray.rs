use crate::{overlay::*, settings};
use dflow::{
    audio::{Kept, Session, Unfinished, Update},
    clipboard::{Clipboard, ClipboardFeedback},
    config::Config,
    history::{History, Operation},
    hotkey::Hotkey,
    locale::{APP_NAME, Locale},
    log,
    transcript::end_with_period,
};
use std::{
    cell::Cell,
    collections::VecDeque,
    io,
    path::{Path, PathBuf},
    process::Command,
    ptr::{null, null_mut},
    sync::mpsc::TryRecvError,
    time::{Duration, Instant},
};
use unicode_width::UnicodeWidthStr;
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::{LibraryLoader::GetModuleHandleW, Threading::CreateMutexW},
    UI::{
        HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem, GetDpiForWindow,
            GetSystemMetricsForDpi, SetProcessDpiAwarenessContext,
        },
        Input::KeyboardAndMouse::*,
        Shell::*,
        WindowsAndMessaging::*,
    },
};

const TRAY: u32 = WM_APP + 1;
const OPEN_MENU: u32 = WM_APP + 2;
const RESTORE_ICON: u32 = WM_APP + 3;
const RESTART_APP: u32 = WM_APP + 6;
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
const TRANSCRIPTION_STALL: Duration = Duration::from_secs(5);
const CANCEL_WINDOW: Duration = Duration::from_millis(1250);
/// How long an interrupted dictation can still be restored.
const RESTORE_WINDOW: Duration = Duration::from_secs(60 * 60);
const TICK_MS: u32 = 30;
const TIMER: usize = 1;
const SETTINGS: u32 = 1;
const CANCEL: u32 = 2;
const COPY: u32 = 3;
const EXIT: u32 = 4;
const RESTART: u32 = 6;
const MOVE_PREVIEW: u32 = 7;

thread_local! {
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}

#[derive(Clone, Copy)]
pub struct Binding {
    pub id: i32,
    pub hotkey: Hotkey,
}

impl Binding {
    pub fn register(hwnd: HWND, hotkey: Hotkey, id: i32, locale: Locale) -> Result<Self, String> {
        if unsafe { RegisterHotKey(hwnd, id, hotkey.modifiers | MOD_NOREPEAT, hotkey.key) } == 0 {
            return Err(match locale {
                Locale::English => {
                    format!("Could not register {hotkey}. Choose another shortcut in Settings.")
                }
                Locale::SimplifiedChinese => format!("无法注册 {hotkey}，请在设置中选择其他快捷键"),
            });
        }
        Ok(Self { id, hotkey })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Recording,
    Transcribing(Instant),
    Stalled,
    Cleaning,
}

impl Phase {
    /// Holding the shortcut or preview button cancels in these phases.
    fn holdable(self) -> bool {
        matches!(self, Self::Recording | Self::Stalled)
    }

    fn transcribing(self) -> bool {
        matches!(self, Self::Transcribing(_) | Self::Stalled)
    }
}

struct Recording {
    session: Session,
    started_at: Instant,
    can_stop: bool,
    listening: bool,
    quiet: bool,
    reconnecting: bool,
    phase: Phase,
    end_period: bool,
    cleanup: bool,
    cleanup_error: Option<String>,
    transcript: String,
    restored: bool,
}

#[derive(Clone, Copy)]
enum HoldInput {
    Hotkey(u32),
    Button,
}

#[derive(Clone, Copy)]
struct DictationHold {
    started_at: Instant,
    input: HoldInput,
}

enum CopyOrigin {
    Manual,
    BeforeCleanup,
    Final(u64),
    Partial(u64),
}

impl Recording {
    fn update_cancel_window(&mut self, now: Instant) -> bool {
        if matches!(self.phase, Phase::Transcribing(last) if now.saturating_duration_since(last) >= TRANSCRIPTION_STALL)
        {
            self.phase = Phase::Stalled;
            return true;
        }
        if self.phase == Phase::Recording
            && !self.can_stop
            && (self.previewing()
                || now.saturating_duration_since(self.started_at) >= CANCEL_WINDOW)
        {
            self.can_stop = true;
            return true;
        }
        false
    }

    fn finish_requested(&mut self, now: Instant) -> bool {
        if !self.previewing()
            && !self.restored
            && now.saturating_duration_since(self.started_at) < CANCEL_WINDOW
        {
            return false;
        }
        self.can_stop = true;
        self.phase = Phase::Transcribing(Instant::now());
        self.session.stop();
        true
    }

    fn previewing(&self) -> bool {
        !self.transcript.trim().is_empty()
    }

    fn preview_badge(&self) -> PreviewBadge {
        match self.phase {
            Phase::Cleaning => PreviewBadge::SkipCleanup,
            Phase::Transcribing(_) => PreviewBadge::Transcribing,
            Phase::Recording if self.can_stop => PreviewBadge::Stop,
            Phase::Recording => PreviewBadge::Cancel,
            Phase::Stalled => PreviewBadge::HoldCancel,
        }
    }

    fn status(&self, locale: Locale) -> String {
        if self.previewing() {
            if self.phase.transcribing() && self.end_period && !self.cleanup {
                return end_with_period(&self.transcript);
            }
            return self.transcript.clone();
        }
        if self.reconnecting && self.phase == Phase::Recording {
            return locale
                .text(
                    "Reconnecting… · Recording continues",
                    "正在重新连接… · 录音仍在继续",
                )
                .into();
        }
        if self.restored && self.phase == Phase::Recording {
            return locale
                .text(
                    "Previous recording restored · Keep talking or stop",
                    "已恢复上次录音 · 可继续说话或停止",
                )
                .into();
        }
        let activity = if self.phase != Phase::Recording {
            locale.text("Transcribing…", "正在转写…")
        } else if self.quiet {
            locale.text(
                "Listening… · Microphone is quiet",
                "正在录音… · 麦克风音量过低",
            )
        } else if self.listening {
            locale.text("Listening…", "正在录音…")
        } else {
            locale.text("Starting microphone…", "正在启动麦克风…")
        };
        if !self.can_stop {
            format!(
                "{activity} · {}",
                locale.text("Press again to discard", "再按一次将丢弃录音")
            )
        } else if self.phase == Phase::Recording && self.listening && !self.quiet {
            locale
                .text(
                    "Listening… · Waiting for transcript",
                    "正在录音… · 等待转写",
                )
                .into()
        } else {
            activity.into()
        }
    }
}

struct App {
    locale: Locale,
    hwnd: HWND,
    pill: HWND,
    preview_shortcut: HWND,
    copy_shortcut: HWND,
    restore_shortcut: HWND,
    /// The last dictation that did not finish, and when it ended.
    previous: Option<(Unfinished, Instant)>,
    /// A cancelled transcription that has yet to hand over its recording.
    waiting: Option<Kept>,
    pill_font: Option<(i32, HFONT)>,
    preview_anchor: Option<(f64, f64)>,
    preview_drag: Option<PreviewDrag>,
    preview_monitor: Option<HMONITOR>,
    preview_content: Option<PreviewContent>,
    move_preview: bool,
    icon: NOTIFYICONDATAW,
    path: PathBuf,
    history: History,
    history_pending: usize,
    binding: Option<Binding>,
    recording: Option<Recording>,
    hold: Option<DictationHold>,
    last_transcript: Option<String>,
    recording_id: u64,
    completed_preview: Option<PreviewBadge>,
    status_until: Option<Instant>,
    partial_error: Option<String>,
    clipboard: Clipboard,
    copies_pending: VecDeque<CopyOrigin>,
    timer: bool,
    /// Foreground window at the last tick; a change re-raises the overlay.
    foreground: HWND,
}

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

pub fn instance() -> HINSTANCE {
    unsafe { GetModuleHandleW(null()) }
}

pub fn message(owner: HWND, text: &str) {
    unsafe {
        MessageBoxW(
            owner,
            wide(text).as_ptr(),
            wide(APP_NAME).as_ptr(),
            MB_OK | MB_ICONWARNING,
        );
    }
}

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

struct SmallIcon(HICON);

impl SmallIcon {
    fn load(resource: *const u16) -> Self {
        unsafe {
            let taskbar = FindWindowW(wide("Shell_TrayWnd").as_ptr(), null());
            let dpi = match GetDpiForWindow(taskbar) {
                0 => GetDpiForSystem(),
                dpi => dpi,
            };
            let width = GetSystemMetricsForDpi(SM_CXSMICON, dpi);
            let height = GetSystemMetricsForDpi(SM_CYSMICON, dpi);
            Self(LoadImageW(
                instance(),
                resource,
                IMAGE_ICON,
                width,
                height,
                0,
            ))
        }
    }
}

impl Drop for SmallIcon {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { DestroyIcon(self.0) };
        }
    }
}

fn last_error() -> String {
    io::Error::last_os_error().to_string()
}

fn acquire_single_instance() -> Result<Option<Handle>, String> {
    let handle = unsafe { CreateMutexW(null(), 0, wide(r"Local\DFlow.Tray").as_ptr()) };
    let error = unsafe { GetLastError() };
    if handle.is_null() {
        return Err(last_error());
    }
    let handle = Handle(handle);
    Ok((error != ERROR_ALREADY_EXISTS).then_some(handle))
}

pub fn run(mut config: Config) -> Result<(), String> {
    let locale = config.locale;
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let Some(mut single_instance) = acquire_single_instance()? else {
        return Ok(());
    };
    log::start(&config.path, "dflow");
    settings::migrate_startup();
    let class = wide("DFlowTrayWindow");
    let icon_resource = std::ptr::without_provenance(1);
    let tray_resource = std::ptr::without_provenance(2);
    let icon = unsafe { LoadIconW(instance(), icon_resource) };
    let mut tray_icon = SmallIcon::load(tray_resource);
    if tray_icon.0.is_null() {
        tray_icon = SmallIcon::load(icon_resource);
    }
    let window_class = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: instance(),
        lpszClassName: class.as_ptr(),
        hIcon: icon,
        ..Default::default()
    };
    if unsafe { RegisterClassW(&window_class) } == 0 {
        return Err(last_error());
    }
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class.as_ptr(),
            wide(APP_NAME).as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance(),
            null(),
        )
    };
    if hwnd.is_null() {
        return Err(last_error());
    }
    let pill = create_pill(hwnd);
    if pill.is_null() {
        let error = last_error();
        unsafe {
            DestroyWindow(hwnd);
        }
        return Err(error);
    }
    TASKBAR_CREATED.set(unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) });
    let mut app = App {
        locale,
        hwnd,
        pill,
        preview_shortcut: create_preview_shortcut(pill),
        copy_shortcut: create_preview_shortcut(pill),
        restore_shortcut: create_preview_shortcut(pill),
        previous: None,
        waiting: None,
        pill_font: None,
        preview_anchor: config.tray_preview_anchor(),
        preview_drag: None,
        preview_monitor: None,
        preview_content: None,
        move_preview: false,
        path: config.path.clone(),
        history: History::new(history_directory(&config.path).unwrap_or_default()),
        history_pending: 0,
        binding: None,
        recording: None,
        hold: None,
        last_transcript: None,
        recording_id: 0,
        completed_preview: None,
        status_until: None,
        partial_error: None,
        clipboard: Clipboard::new(),
        copies_pending: VecDeque::new(),
        timer: false,
        foreground: null_mut(),
        icon: NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: TRAY,
            hIcon: if tray_icon.0.is_null() {
                icon
            } else {
                tray_icon.0
            },
            ..Default::default()
        },
    };
    let binding = config
        .tray_hotkey()
        .and_then(|hotkey| Binding::register(hwnd, hotkey, 1, locale));
    match binding {
        Ok(binding) => app.binding = Some(binding),
        Err(error) => app.notice(&error),
    }
    if !app.add_icon() {
        return Err(locale
            .text(
                "Could not add the DFlow notification icon.",
                "无法添加 DFlow 托盘图标",
            )
            .into());
    }
    if config.settings.cloud_dictation.is_none() {
        match settings::ask_consent(hwnd, config.settings.proxy.clone(), locale) {
            Ok(Some((enabled, proxy))) => {
                let mut choice = config.settings.clone();
                choice.cloud_dictation = Some(enabled);
                choice.proxy = proxy;
                match config.save(choice) {
                    Ok(()) if enabled => {
                        if settings::open(hwnd, &config.path, &mut app.binding, locale, true) {
                            unsafe { PostMessageW(hwnd, RESTART_APP, 0, 0) };
                        }
                    }
                    Ok(()) => {}
                    Err(error) => message(hwnd, &error.restart_message(&config)),
                }
            }
            Ok(None) => {}
            Err(error) => message(hwnd, &error),
        }
        config = Config::load_for(config.path.clone(), Some(locale));
    }
    if let Some(error) = config.error.as_deref() {
        app.notice(error);
    } else if config.settings.cloud_dictation == Some(true)
        && let Some(binding) = app.binding
    {
        match config.tray_launch_preview() {
            Ok(true) => app.show_launch_preview(binding.hotkey),
            Ok(false) => {}
            Err(error) => app.notice(&error),
        }
    }
    app.sync_timer();

    let mut msg = MSG::default();
    loop {
        match unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } {
            -1 => return Err(last_error()),
            0 => break,
            _ => {}
        }
        if msg.hwnd == hwnd {
            if app.handle_preview_drag(&msg) {
                app.sync_timer();
                continue;
            }
            match msg.message {
                WM_HOTKEY
                    if app
                        .binding
                        .is_some_and(|binding| msg.wParam == binding.id as usize) =>
                {
                    app.dictation_key_pressed()
                }
                PREVIEW_HOLD if msg.lParam as HWND == app.preview_shortcut => {
                    app.begin_button_hold();
                }
                PREVIEW_ACTION
                    if msg.lParam as HWND == app.preview_shortcut
                        || msg.lParam as HWND == app.copy_shortcut
                        || msg.lParam as HWND == app.restore_shortcut =>
                {
                    app.activate_preview_shortcut(msg.wParam as isize);
                }
                WM_TIMER if msg.wParam == TIMER => app.tick(),
                id @ (OPEN_MENU | RESTART_APP) => {
                    if id == RESTART_APP || app.menu() {
                        let error = match std::env::current_exe() {
                            Ok(exe) => {
                                let binding = app.binding.take();
                                if let Some(binding) = binding {
                                    unsafe { UnregisterHotKey(hwnd, binding.id) };
                                }
                                // Release these before the replacement initializes.
                                drop(single_instance);
                                match Command::new(exe).spawn() {
                                    Ok(_) => break,
                                    Err(error) => {
                                        let Some(handle) = acquire_single_instance()? else {
                                            return Ok(());
                                        };
                                        single_instance = handle;
                                        if let Some(binding) = binding {
                                            app.binding = Binding::register(
                                                hwnd,
                                                binding.hotkey,
                                                binding.id,
                                                locale,
                                            )
                                            .ok();
                                        }
                                        error
                                    }
                                }
                            }
                            Err(error) => error,
                        };
                        app.restart_failed(&error);
                    }
                }
                RESTORE_ICON => {
                    app.add_icon();
                }
                _ => unsafe {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                },
            }
        } else {
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        app.sync_timer();
    }
    Ok(())
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            0
        }
        TRAY => {
            // Explorer can send callbacks directly to the window procedure.
            // Queue the action so the main loop owns menu and app state.
            let event = lp as u16 as u32;
            let legacy_right_click = event == WM_RBUTTONUP && lp as usize >> 16 == 0;
            if legacy_right_click
                || matches!(
                    event,
                    WM_LBUTTONUP | WM_CONTEXTMENU | NIN_SELECT | NIN_KEYSELECT
                )
            {
                unsafe {
                    PostMessageW(hwnd, OPEN_MENU, 0, 0);
                }
            }
            0
        }
        event if event != 0 && event == TASKBAR_CREATED.get() => {
            unsafe {
                PostMessageW(hwnd, RESTORE_ICON, 0, 0);
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn key_down(key: u32) -> bool {
    unsafe { GetAsyncKeyState(key as i32) < 0 }
}

impl App {
    fn add_icon(&mut self) -> bool {
        self.set_tooltip();
        if unsafe { Shell_NotifyIconW(NIM_ADD, &self.icon) } == 0 {
            return false;
        }
        self.icon.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        unsafe {
            Shell_NotifyIconW(NIM_SETVERSION, &self.icon);
        }
        true
    }

    fn set_tooltip(&mut self) {
        let label = if let Some(binding) = self.binding {
            match self.locale {
                Locale::English => {
                    format!("DFlow · {} to start or finish", binding.hotkey)
                }
                Locale::SimplifiedChinese => {
                    format!("DFlow · {} 开始或结束听写", binding.hotkey)
                }
            }
        } else {
            self.locale
                .text(
                    "DFlow · Shortcut unavailable · Open Settings",
                    "DFlow · 快捷键不可用 · 请打开设置",
                )
                .into()
        };
        self.icon.szTip.fill(0);
        for (slot, unit) in self.icon.szTip.iter_mut().zip(label.encode_utf16()) {
            *slot = unit;
        }
    }

    fn dictation_key_pressed(&mut self) {
        let now = Instant::now();
        let Some(recording) = &self.recording else {
            self.toggle(now);
            return;
        };
        if recording.phase == Phase::Cleaning {
            self.finish_recording(None);
            return;
        }
        if let Some(hold) = self.hold {
            // MOD_NOREPEAT means another hotkey message follows a release.
            if matches!(hold.input, HoldInput::Hotkey(_)) {
                self.finish_hold(hold, now);
            }
            return;
        }
        let Some(binding) = self.binding else { return };
        if key_down(binding.hotkey.key) {
            self.begin_hold(HoldInput::Hotkey(binding.hotkey.key), now);
        } else {
            self.toggle(now);
        }
    }

    fn begin_button_hold(&mut self) {
        if unsafe { GetCapture() == self.preview_shortcut } {
            self.begin_hold(HoldInput::Button, Instant::now());
        }
    }

    fn begin_hold(&mut self, input: HoldInput, now: Instant) {
        if self.hold.is_none() && self.recording.as_ref().is_some_and(|r| r.phase.holdable()) {
            self.hold = Some(DictationHold {
                started_at: now,
                input,
            });
            self.recording_status();
        }
    }

    fn finish_hold(&mut self, hold: DictationHold, now: Instant) {
        self.hold = None;
        if now.saturating_duration_since(hold.started_at) >= ABORT_HOLD {
            self.cancel_recording("held to cancel");
        } else {
            // A tap does nothing once the transcription has stalled.
            self.toggle(hold.started_at);
            self.recording_status();
        }
    }

    fn tick_hold(&mut self, now: Instant) {
        let Some(hold) = self.hold else { return };
        let expired = now.saturating_duration_since(hold.started_at) >= ABORT_HOLD;
        match hold.input {
            HoldInput::Hotkey(key) if expired || !key_down(key) => self.finish_hold(hold, now),
            HoldInput::Button => unsafe {
                if GetCapture() != self.preview_shortcut {
                    self.hold = None;
                    self.recording_status();
                } else if expired {
                    let mut cursor = POINT::default();
                    let mut button = RECT::default();
                    if GetCursorPos(&mut cursor) != 0
                        && GetWindowRect(self.preview_shortcut, &mut button) != 0
                        && PtInRect(&button, cursor) != 0
                    {
                        self.finish_hold(hold, now);
                    } else {
                        ReleaseCapture();
                        self.hold = None;
                        self.recording_status();
                    }
                }
            },
            HoldInput::Hotkey(_) => {}
        }
    }

    fn toggle(&mut self, at: Instant) {
        if let Some(recording) = self.recording.as_mut() {
            if recording.phase == Phase::Recording {
                if recording.finish_requested(at) {
                    self.recording_status();
                } else {
                    self.cancel_recording("tapped again at the start");
                }
            }
        } else {
            self.hide();
            self.collect_waiting();
            if self
                .previous
                .as_ref()
                .is_some_and(|(_, ended)| ended.elapsed() >= RESTORE_WINDOW)
            {
                self.previous = None;
            }
            self.recording_id += 1;
            self.recording = Some(Recording {
                session: Session::start_from_config(self.path.clone(), self.locale),
                started_at: at,
                can_stop: false,
                listening: false,
                quiet: false,
                reconnecting: false,
                phase: Phase::Recording,
                end_period: false,
                cleanup: false,
                cleanup_error: None,
                transcript: String::new(),
                restored: false,
            });
            self.recording_status();
        }
    }

    /// Whether the current recording can still take in the previous one.
    fn can_restore(&self) -> bool {
        self.previous.is_some()
            && self
                .recording
                .as_ref()
                .is_some_and(|r| r.phase == Phase::Recording && !r.restored)
    }

    fn restore_previous(&mut self) {
        if !self.can_restore() {
            return;
        }
        // Keep a copy until this recording finishes, in case it fails too.
        if let (Some(recording), Some((previous, _))) = (&mut self.recording, &self.previous) {
            recording.session.restore(previous.clone());
            recording.restored = true;
            recording.can_stop = true;
        }
        self.recording_status();
    }

    fn collect_waiting(&mut self) -> bool {
        if self.recording.as_ref().is_some_and(|r| r.restored) {
            return false;
        }
        let Some(previous) = self.waiting.as_ref().and_then(Kept::take) else {
            return false;
        };
        self.waiting = None;
        self.previous = Some((previous, Instant::now()));
        true
    }

    fn show_launch_preview(&mut self, hotkey: Hotkey) {
        self.indicator(
            &format!(
                "{}{APP_NAME} :O\n{}",
                welcome_prefix(self.locale),
                match self.locale {
                    Locale::English =>
                        format!("Press {hotkey} to dictate. Press again to copy your transcript."),
                    Locale::SimplifiedChinese =>
                        format!("按 {hotkey} 开始听写，再按一次停止并复制"),
                },
            ),
            Some(PreviewBadge::Dismiss),
        );
        self.status_until = Some(Instant::now() + LAUNCH_PREVIEW_TIME);
    }

    fn show_move_preview(&mut self) {
        self.move_preview = true;
        self.status_until = None;
        self.completed_preview = None;
        self.indicator(
            self.locale.text(
                "Drag this preview anywhere. It will appear here next time.\nThis is how your words will look while you dictate. The preview grows to three lines and keeps the newest words in view.",
                "拖动预览条到任意位置，下次会显示在这里\n听写时，文字会这样实时显示在预览条中，\n最多三行，始终显示最新内容。",
            ),
            Some(PreviewBadge::MoveDone),
        );
    }

    fn activate_preview_shortcut(&mut self, action: isize) {
        match PreviewBadge::from_id(action) {
            Some(PreviewBadge::MoveDone) => {
                if self.move_preview {
                    self.hide();
                }
                return;
            }
            Some(PreviewBadge::MoveReset) => {
                if self.move_preview {
                    self.preview_anchor = None;
                    self.preview_monitor = None;
                    self.show_move_preview();
                    self.save_preview_anchor();
                }
                return;
            }
            _ => {}
        }
        if action == PreviewBadge::Restore as isize {
            self.restore_previous();
            return;
        }
        if action == PreviewBadge::CopyLast as isize {
            self.copy_last_transcript(CopyOrigin::Manual);
            return;
        }
        if action == PreviewBadge::SkipCleanup as isize {
            if self
                .recording
                .as_ref()
                .is_some_and(|recording| recording.phase == Phase::Cleaning)
            {
                self.finish_recording(None);
            }
            return;
        }
        if matches!(
            PreviewBadge::from_id(action),
            Some(
                PreviewBadge::Dismiss
                    | PreviewBadge::ErrorDismiss
                    | PreviewBadge::Copied
                    | PreviewBadge::CopyFailed
            )
        ) {
            if self.recording.is_none()
                && !self.preview_shortcut.is_null()
                && unsafe {
                    IsWindowVisible(self.preview_shortcut) != 0
                        && GetWindowLongPtrW(self.preview_shortcut, GWLP_USERDATA) == action
                }
            {
                self.hide();
            }
            return;
        }
        if self
            .recording
            .as_ref()
            .is_some_and(|recording| recording.phase.holdable())
        {
            if let Some(hold) = self.hold {
                if matches!(hold.input, HoldInput::Button) {
                    self.finish_hold(hold, Instant::now());
                }
            } else if action == PreviewBadge::Stop as isize {
                self.toggle(Instant::now());
            } else if action == PreviewBadge::Cancel as isize {
                self.cancel_recording("preview button");
            }
        }
    }

    fn cancel_recording(&mut self, how: &'static str) {
        let recording = self.recording.take();
        self.hide();
        if let Some(recording) = recording {
            recording.session.log_cancelled(how);
            // Giving up on a slow transcription is not discarding the recording.
            if recording.phase.transcribing() {
                self.waiting = Some(recording.session.kept());
            }
            self.save_history(&recording.transcript);
        }
    }

    fn restart_failed(&mut self, error: &io::Error) {
        self.cancel_recording("restart");
        let message = self
            .locale
            .text("Could not restart DFlow.", "无法重启 DFlow");
        self.error_notice(&format!("{message}\n{error}"));
    }

    fn tick(&mut self) {
        let now = Instant::now();
        self.tick_hold(now);
        let mut redraw = self.collect_waiting() && self.recording.is_some();
        while let Some(recording) = &mut self.recording {
            match recording.session.updates.try_recv() {
                Ok(Update::RecordingOptions {
                    end_period,
                    cleanup,
                }) => {
                    recording.end_period = end_period;
                    recording.cleanup = cleanup;
                }
                Ok(Update::Live) if recording.phase == Phase::Recording => {
                    recording.listening = true;
                    redraw = true;
                }
                Ok(Update::QuietInput(quiet)) if recording.phase == Phase::Recording => {
                    recording.quiet = quiet;
                    redraw = true;
                }
                Ok(Update::Reconnecting(active)) if recording.phase == Phase::Recording => {
                    recording.reconnecting = active;
                    redraw = true;
                }
                Ok(Update::Finishing) => {
                    self.hold = None;
                    if recording.phase == Phase::Recording {
                        recording.phase = Phase::Transcribing(now);
                    }
                    redraw = true;
                }
                Ok(Update::Live | Update::QuietInput(_) | Update::Reconnecting(_)) => {}
                Ok(Update::Transcript(text)) => {
                    if recording.transcript != text {
                        if recording.phase.transcribing() {
                            self.hold = None;
                            recording.phase = Phase::Transcribing(now);
                        }
                        recording.transcript = text;
                        redraw = true;
                    }
                }
                Ok(Update::Cleaning) => {
                    self.hold = None;
                    recording.phase = Phase::Cleaning;
                    if !recording.transcript.trim().is_empty()
                        && self.clipboard.copy(&recording.transcript, None)
                    {
                        self.copies_pending.push_back(CopyOrigin::BeforeCleanup);
                    }
                    redraw = true;
                    break;
                }
                Ok(Update::Cleaned(text)) => {
                    self.finish_recording(Some(text));
                }
                Ok(Update::CleanupFailed(error)) => {
                    recording.cleanup_error = Some(error);
                    self.finish_recording(None);
                }
                Ok(Update::Done) => self.finish_recording(None),
                Ok(Update::Failed(error)) => self.fail(&error),
                Err(TryRecvError::Disconnected) => self.fail(
                    self.locale
                        .text("Dictation ended unexpectedly.", "听写意外中断"),
                ),
                Err(TryRecvError::Empty) => break,
            }
        }
        redraw |= self
            .recording
            .as_mut()
            .is_some_and(|recording| recording.update_cancel_window(now));
        if redraw {
            self.recording_status();
        }
        if !self.preview_drag.as_ref().is_some_and(|drag| drag.moved)
            && self
                .status_until
                .is_some_and(|until| until <= Instant::now())
        {
            self.hide();
        }
        while let Ok(feedback) = self.clipboard.feedback.try_recv() {
            if let Some(origin) = self.copies_pending.pop_front() {
                self.copy_feedback(origin, feedback);
            }
        }
        while let Some((_, result)) = self.history.poll() {
            self.history_pending -= 1;
            if result.is_err() {
                self.history_failed();
            }
        }
        self.update_preview_progress(Instant::now());
        self.keep_overlay_on_top();
    }

    /// Other topmost windows (the taskbar, the Alt+Tab switcher, an always-on-top
    /// app) can end up above the overlay when focus moves. Re-raise it once per
    /// foreground change rather than every tick so it does not fight the shell.
    fn keep_overlay_on_top(&mut self) {
        let foreground = unsafe { GetForegroundWindow() };
        if foreground == self.foreground {
            return;
        }
        self.foreground = foreground;
        for hwnd in [
            self.pill,
            self.preview_shortcut,
            self.copy_shortcut,
            self.restore_shortcut,
        ] {
            if !hwnd.is_null() && unsafe { IsWindowVisible(hwnd) } != 0 {
                raise_topmost(hwnd);
            }
        }
    }

    fn update_preview_progress(&self, now: Instant) {
        let hwnd = self.preview_shortcut;
        if hwnd.is_null() || unsafe { IsWindowVisible(hwnd) } == 0 {
            return;
        }
        unsafe {
            let action = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
            let Some(badge) = PreviewBadge::from_id(action) else {
                return;
            };
            let progress = if badge == PreviewBadge::Holding {
                self.hold.map(|hold| {
                    now.saturating_duration_since(hold.started_at)
                        .min(ABORT_HOLD)
                        .as_millis() as isize
                })
            } else if badge.working() {
                Some((GetWindowLongPtrW(hwnd, 0) + TICK_MS as isize) % PROGRESS_CYCLE_MS)
            } else {
                self.status_until
                    .zip(PreviewBadge::countdown(action))
                    .map(|(until, duration)| {
                        until
                            .saturating_duration_since(now)
                            .min(duration)
                            .as_millis() as isize
                    })
            };
            if let Some(progress) = progress {
                SetWindowLongPtrW(hwnd, 0, progress);
                InvalidateRect(hwnd, null(), 0);
            }
        }
    }

    fn finish_recording(&mut self, cleaned: Option<String>) {
        let Some(recording) = self.recording.take() else {
            return;
        };
        self.hold = None;
        if recording.restored {
            self.previous = None;
        }
        drop(recording.session);
        let transcript = cleaned.unwrap_or_else(|| {
            if recording.end_period
                && (!recording.cleanup
                    || recording.phase == Phase::Cleaning
                    || recording.cleanup_error.is_some())
            {
                end_with_period(&recording.transcript)
            } else {
                recording.transcript
            }
        });
        if transcript.trim().is_empty() {
            self.notice_for(
                self.locale.text("No speech detected.", "未检测到语音"),
                Duration::from_secs(1),
            );
            return;
        }
        self.completed_preview = Some(PreviewBadge::Copying);
        let preview = recording.cleanup_error.map_or_else(
            || transcript.clone(),
            |error| format!("{transcript}\n{error}"),
        );
        self.indicator(&preview, self.completed_preview);
        for hwnd in [
            self.pill,
            self.preview_shortcut,
            self.copy_shortcut,
            self.restore_shortcut,
        ] {
            if !hwnd.is_null() {
                unsafe { UpdateWindow(hwnd) };
            }
        }
        self.status_until = Some(Instant::now() + COMPLETED_PREVIEW_TIME);
        self.save_history(&transcript);
        self.last_transcript = Some(transcript);
        self.copy_last_transcript(CopyOrigin::Final(self.recording_id));
    }

    fn copy_feedback(&mut self, origin: CopyOrigin, feedback: ClipboardFeedback) {
        if matches!(origin, CopyOrigin::BeforeCleanup) || self.recording.is_some() {
            return;
        }
        let copied = matches!(feedback, ClipboardFeedback::Copied(_));
        if let CopyOrigin::Partial(id) = origin {
            if id == self.recording_id
                && let Some(error) = self.partial_error.take()
                && !copied
            {
                let hint = self.locale.text(
                    "Could not copy the partial transcript. It is in history and the tray menu.",
                    "无法复制部分听写结果，可在历史记录和托盘菜单中找到",
                );
                self.error_notice(&format!("{error}\n{hint}"));
            }
            return;
        }
        if let CopyOrigin::Final(id) = origin {
            if id != self.recording_id {
                return;
            }
            if self.completed_preview.is_some() {
                let badge = if copied {
                    PreviewBadge::Copied
                } else {
                    PreviewBadge::CopyFailed
                };
                self.completed_preview = Some(badge);
                self.status_until = Some(Instant::now() + COMPLETED_PREVIEW_TIME);
                let mut area = RECT::default();
                if !self.pill.is_null() && unsafe { GetWindowRect(self.pill, &mut area) } != 0 {
                    let dpi = unsafe { GetDpiForWindow(self.pill) }.max(96) as i32;
                    self.set_pill_badge(Some(badge));
                    self.show_preview_shortcut(Some(badge), area.right, area.top, dpi);
                }
                return;
            }
            if copied || self.status_until.is_some() {
                return;
            }
        } else if self.completed_preview.is_some() {
            return;
        }
        if copied {
            self.notice(self.locale.text("Transcript copied.", "已复制听写结果"));
        } else {
            self.error_notice(
                self.locale
                    .text("Could not copy the transcript.", "无法复制听写结果"),
            );
        }
    }

    fn fail(&mut self, error: &str) {
        self.hold = None;
        self.partial_error = None;
        let recording = self.recording.take();
        if let Some(previous) = recording.as_ref().and_then(|r| r.session.kept().take()) {
            self.previous = Some((previous, Instant::now()));
            self.waiting = None;
        }
        let restore_hint = if self.previous.is_some() && recording.is_some() {
            self.locale.text(
                "You can restore it in your next dictation.",
                "可在下次听写时恢复",
            )
        } else {
            ""
        };
        if let Some(recording) =
            recording.filter(|recording| !recording.transcript.trim().is_empty())
        {
            let hint = self.locale.text(
                "Partial transcript copied and saved to history.",
                "部分听写结果已复制并保存到历史记录",
            );
            self.partial_error = Some(error.into());
            self.error_notice(format!("{error}\n{hint}\n{restore_hint}").trim_end());
            let transcript = if recording.end_period {
                end_with_period(&recording.transcript)
            } else {
                recording.transcript
            };
            self.save_history(&transcript);
            self.last_transcript = Some(transcript);
            self.copy_last_transcript(CopyOrigin::Partial(self.recording_id));
        } else {
            self.error_notice(format!("{error}\n{restore_hint}").trim_end());
        }
    }

    fn save_history(&mut self, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        let saved = history_directory(&self.path).is_some_and(|directory| {
            self.history
                .save_in(directory, text, Operation::Snapshot)
                .is_ok()
        });
        if saved {
            self.history_pending += 1;
        } else {
            self.history_failed();
        }
    }

    fn history_failed(&mut self) {
        if self.recording.is_none() {
            self.error_notice(self.locale.text(
                "Could not save the dictation to history.",
                "无法将听写保存到历史记录",
            ));
        }
    }

    fn menu(&mut self) -> bool {
        let menu = unsafe { CreatePopupMenu() };
        if menu.is_null() {
            return false;
        }
        for (id, label, enabled) in [
            (
                COPY,
                self.locale.text("Copy last transcript", "复制上次听写结果"),
                self.last_transcript.is_some() && self.copies_pending.is_empty(),
            ),
            (
                CANCEL,
                if self
                    .recording
                    .as_ref()
                    .is_some_and(|recording| recording.phase == Phase::Cleaning)
                {
                    self.locale.text("Skip cleanup", "跳过润色环节")
                } else {
                    self.locale.text("Cancel recording", "取消录音")
                },
                self.recording.is_some(),
            ),
            (0, "", false),
            (
                SETTINGS,
                self.locale.text("Settings", "设置"),
                self.recording.is_none(),
            ),
            (
                MOVE_PREVIEW,
                self.locale.text("Move preview", "移动预览条"),
                self.recording.is_none(),
            ),
            (0, "", false),
            (
                RESTART,
                self.locale.text("Restart DFlow", "重启 DFlow"),
                true,
            ),
            (EXIT, self.locale.text("Exit", "退出"), true),
        ] {
            unsafe {
                if id == 0 {
                    AppendMenuW(menu, MF_SEPARATOR, 0, null());
                } else {
                    AppendMenuW(
                        menu,
                        MF_STRING | if enabled { 0 } else { MF_GRAYED },
                        id as usize,
                        wide(label).as_ptr(),
                    );
                }
            }
        }
        let mut cursor = POINT::default();
        let command = unsafe {
            GetCursorPos(&mut cursor);
            SetForegroundWindow(self.hwnd);
            let command = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                cursor.x,
                cursor.y,
                0,
                self.hwnd,
                null(),
            );
            PostMessageW(self.hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);
            command as u32
        };
        match command {
            SETTINGS => {
                if self.move_preview
                    || !self.preview_shortcut.is_null()
                        && unsafe {
                            GetWindowLongPtrW(self.preview_shortcut, GWLP_USERDATA)
                                == PreviewBadge::Dismiss as isize
                                && IsWindowVisible(self.preview_shortcut) != 0
                        }
                {
                    self.hide();
                }
                let restart =
                    settings::open(self.hwnd, &self.path, &mut self.binding, self.locale, false);
                self.set_tooltip();
                unsafe {
                    Shell_NotifyIconW(NIM_MODIFY, &self.icon);
                }
                if restart {
                    return true;
                }
            }
            MOVE_PREVIEW if self.recording.is_none() => self.show_move_preview(),
            CANCEL
                if self
                    .recording
                    .as_ref()
                    .is_some_and(|recording| recording.phase == Phase::Cleaning) =>
            {
                self.finish_recording(None)
            }
            CANCEL => self.cancel_recording("tray menu"),
            COPY => self.copy_last_transcript(CopyOrigin::Manual),
            RESTART => return true,
            EXIT => unsafe {
                PostQuitMessage(0);
            },
            _ => {}
        }
        false
    }

    fn copy_last_transcript(&mut self, origin: CopyOrigin) {
        if let Some(text) = &self.last_transcript {
            if self.clipboard.copy(text, None) {
                self.copies_pending.push_back(origin);
            } else {
                self.copy_feedback(origin, ClipboardFeedback::Failed);
            }
        }
    }

    fn sync_timer(&mut self) {
        let needed = self.recording.is_some()
            || self.move_preview
            || self.status_until.is_some()
            || self.history_pending != 0
            || !self.copies_pending.is_empty();
        if needed && !self.timer {
            self.timer = unsafe { SetTimer(self.hwnd, TIMER, TICK_MS, None) != 0 };
        } else if !needed && self.timer {
            unsafe {
                KillTimer(self.hwnd, TIMER);
            }
            self.timer = false;
        }
    }

    fn set_pill_badge(&self, badge: Option<PreviewBadge>) {
        unsafe {
            SetWindowLongPtrW(
                self.pill,
                PILL_BADGE_SLOT,
                badge.map_or(0, |badge| badge as isize + 1),
            );
            InvalidateRect(self.pill, null(), 0);
        }
    }

    fn handle_preview_drag(&mut self, message: &MSG) -> bool {
        let pointer = POINT {
            x: message.wParam as i32,
            y: message.lParam as i32,
        };
        match message.message {
            PREVIEW_DRAG_START => self.begin_preview_drag(pointer),
            PREVIEW_DRAG => self.drag_preview(pointer),
            PREVIEW_DRAG_END => self.end_preview_drag(),
            _ => return false,
        }
        true
    }

    fn begin_preview_drag(&mut self, pointer: POINT) {
        if let Some(pill) = window_bounds(self.pill) {
            self.preview_drag = Some(PreviewDrag {
                pointer,
                offset: POINT {
                    x: pointer.x - pill.left - (pill.right - pill.left) / 2,
                    y: pointer.y - pill.bottom,
                },
                moved: false,
            });
        }
    }

    fn drag_preview(&mut self, pointer: POINT) {
        let Some(drag) = &mut self.preview_drag else {
            return;
        };
        let dpi = (unsafe { GetWindowLongPtrW(self.pill, GWLP_USERDATA) }).unsigned_abs() as u32;
        if !drag.moved
            && (pointer.x - drag.pointer.x).abs()
                <= unsafe { GetSystemMetricsForDpi(SM_CXDRAG, dpi) }
            && (pointer.y - drag.pointer.y).abs()
                <= unsafe { GetSystemMetricsForDpi(SM_CYDRAG, dpi) }
        {
            return;
        }
        let point = POINT {
            x: pointer.x - drag.offset.x,
            y: pointer.y - drag.offset.y,
        };
        let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) };
        let previous_monitor = unsafe { MonitorFromWindow(self.pill, MONITOR_DEFAULTTONEAREST) };
        let (Some(work), Some(pill)) = (monitor_work_area(monitor), window_bounds(self.pill))
        else {
            return;
        };
        if unsafe { IsWindowVisible(self.pill) } == 0 {
            return;
        }
        let anchor = (
            (f64::from(point.x - work.left) / f64::from(work.right - work.left)).clamp(0.0, 1.0),
            (f64::from(point.y - work.top) / f64::from(work.bottom - work.top)).clamp(0.0, 1.0),
        );
        drag.moved = true;
        self.preview_anchor = Some(anchor);
        self.preview_monitor = Some(monitor);

        let shortcuts = [
            self.preview_shortcut,
            self.copy_shortcut,
            self.restore_shortcut,
        ];
        let buttons = shortcuts.map(|hwnd| {
            (unsafe { IsWindowVisible(hwnd) } != 0)
                .then(|| window_bounds(hwnd))
                .flatten()
        });
        let button_row = buttons
            .iter()
            .flatten()
            .map(|button| pill.top - button.top)
            .max()
            .unwrap_or(0);
        let width = (pill.right - pill.left).min(work.right - work.left);
        let height = pill.bottom - pill.top;
        let (left, top) = place_bar(work, width, height, button_row, Some(anchor), dpi as i32);
        place_preview_window(self.pill, left, top, width, height);
        for (hwnd, bounds) in shortcuts.into_iter().zip(buttons) {
            if let Some(bounds) = bounds {
                place_preview_window(
                    hwnd,
                    bounds.left + left - pill.left,
                    bounds.top + top - pill.top,
                    bounds.right - bounds.left,
                    bounds.bottom - bounds.top,
                );
            }
        }
        // The move updates the pill HWND's DPI. Reflow only when entering another monitor.
        if monitor != previous_monitor
            && let Some(content) = self.preview_content.take()
        {
            self.render_indicator(&content);
            self.preview_content = Some(content);
        }
    }

    fn end_preview_drag(&mut self) {
        if !self.preview_drag.take().is_some_and(|drag| drag.moved) {
            return;
        }
        let expired = self
            .status_until
            .is_some_and(|until| until <= Instant::now());
        if self.save_preview_anchor() && expired {
            self.hide();
        }
    }

    fn save_preview_anchor(&mut self) -> bool {
        let mut config = Config::load_for(self.path.clone(), Some(self.locale));
        if let Err(error) = config.save_preview_anchor(self.preview_anchor) {
            self.error_notice(&error.restart_message(&config));
            return false;
        }
        true
    }

    fn indicator(&mut self, text: &str, badge: Option<PreviewBadge>) {
        self.indicator_with_pill_badge(text, badge, badge);
    }

    fn indicator_with_pill_badge(
        &mut self,
        text: &str,
        badge: Option<PreviewBadge>,
        pill_badge: Option<PreviewBadge>,
    ) {
        if badge != Some(PreviewBadge::MoveDone)
            && std::mem::take(&mut self.move_preview)
            && !self.preview_drag.as_ref().is_some_and(|drag| drag.moved)
        {
            self.preview_monitor = None;
        }
        let content = PreviewContent {
            text: text.to_owned(),
            badge,
            pill_badge,
        };
        self.render_indicator(&content);
        self.preview_content = Some(content);
    }

    fn render_indicator(&mut self, content: &PreviewContent) {
        if self.pill.is_null() {
            return;
        }
        let PreviewContent {
            ref text,
            badge,
            pill_badge,
        } = *content;
        let text = text.as_str();
        let shortcut = badge.filter(|&badge| badge != PreviewBadge::Listening);
        let preview = self.recording.is_some() || shortcut.is_some();
        let target = unsafe { GetForegroundWindow() };
        let work = self
            .preview_monitor
            .and_then(monitor_work_area)
            .or_else(|| {
                monitor_work_area(unsafe { MonitorFromWindow(target, MONITOR_DEFAULTTOPRIMARY) })
            });
        let Some(work) = work else { return };
        let dpi_target = if self.preview_monitor.is_some() {
            self.pill
        } else {
            target
        };
        let dpi = unsafe { GetDpiForWindow(dpi_target) }.max(96) as i32;
        self.update_indicator_font(dpi);
        let width = (if preview {
            560
        } else if text.lines().any(|line| line.width() > 26) {
            480
        } else {
            224
        }) * dpi
            / 96;
        let width = width.min(work.right - work.left);
        let border_x = unsafe { GetSystemMetricsForDpi(SM_CXBORDER, dpi as u32) };
        let border_y = unsafe { GetSystemMetricsForDpi(SM_CYBORDER, dpi as u32) };
        let rendered;
        let (text, height) = if preview {
            let content_width =
                (width - 2 * (border_x + scale_preview(PREVIEW_SIDE_PADDING, dpi))).max(1);
            let (wrapped, line_height) =
                if matches!(badge, Some(PreviewBadge::Dismiss | PreviewBadge::MoveDone))
                    && let Some((title, instructions)) = text.split_once('\n')
                {
                    let (title, line_height) = self.fit_preview(title, content_width, dpi);
                    let wrapped = if badge == Some(PreviewBadge::MoveDone) {
                        let instructions = instructions
                            .lines()
                            .map(|line| self.fit_preview(line, content_width, dpi).0)
                            .collect::<Vec<_>>()
                            .join("\r\n");
                        let remaining = PREVIEW_LINES.saturating_sub(title.lines().count());
                        let skip = instructions.lines().count().saturating_sub(remaining);
                        title
                            .lines()
                            .chain(instructions.lines().skip(skip))
                            .collect::<Vec<_>>()
                            .join("\r\n")
                    } else {
                        let (instructions, _) = self.fit_preview(instructions, content_width, dpi);
                        format!("{title}\r\n{instructions}")
                    };
                    (wrapped, line_height)
                } else {
                    self.fit_preview(text, content_width, dpi)
                };
            rendered = wrapped;
            let rows = rendered.lines().count().max(1) as i32;
            let height = preview_text_height(rows, line_height, dpi)
                + 2 * (border_y + scale_preview(PREVIEW_VERTICAL_PADDING, dpi));
            (rendered.as_str(), height)
        } else {
            (
                text,
                scale_preview(if text.contains('\n') { 68 } else { 36 }, dpi),
            )
        };
        let left_badge = if self.move_preview {
            Some(PreviewBadge::MoveReset)
        } else {
            self.last_transcript
                .as_ref()
                .map(|_| PreviewBadge::CopyLast)
        };
        let button_row = self.preview_button_row(shortcut, left_badge, dpi);
        let (left, top) = place_bar(work, width, height, button_row, self.preview_anchor, dpi);
        self.set_pill_badge(pill_badge);
        unsafe {
            SetWindowLongPtrW(
                self.pill,
                GWLP_USERDATA,
                if preview { dpi } else { -dpi } as isize,
            );
            SetWindowLongPtrW(
                self.pill,
                PILL_WELCOME_SLOT,
                if badge == Some(PreviewBadge::Dismiss) {
                    welcome_prefix(self.locale).encode_utf16().count() as isize
                } else {
                    0
                },
            );
        }
        set_preview_text(self.pill, &wide(text));
        place_preview_window(self.pill, left, top, width, height);
        self.show_preview_shortcut(shortcut, left + width, top, dpi);
        if !self.copy_shortcut.is_null() {
            if let Some(badge) = left_badge {
                let ready =
                    (badge == PreviewBadge::CopyLast && self.completed_preview.is_some()) as isize;
                unsafe {
                    if SetWindowLongPtrW(self.copy_shortcut, SHORTCUT_COPY_READY_SLOT, ready)
                        != ready
                    {
                        InvalidateRect(self.copy_shortcut, null(), 0);
                    }
                }
                self.position_preview_shortcut(self.copy_shortcut, badge, left, top, dpi);
            } else {
                self.hide_preview_shortcut(self.copy_shortcut);
            }
        }
        if self.can_restore() && !self.restore_shortcut.is_null() {
            let gap = scale_preview(SHORTCUT_GAP, dpi);
            let copy = left_badge
                .filter(|_| !self.copy_shortcut.is_null())
                .map_or(0, |badge| self.shortcut_width(badge, dpi) + gap);
            let needed = self.shortcut_width(PreviewBadge::Restore, dpi)
                + shortcut.map_or(0, |badge| self.shortcut_width(badge, dpi) + gap);
            let offset = if copy + needed <= width {
                copy
            } else {
                // A long shortcut leaves no room for three. The tray menu can
                // still copy the last transcript.
                self.hide_preview_shortcut(self.copy_shortcut);
                0
            };
            self.position_preview_shortcut(
                self.restore_shortcut,
                PreviewBadge::Restore,
                left + offset,
                top,
                dpi,
            );
        } else {
            self.hide_preview_shortcut(self.restore_shortcut);
        }
    }

    fn show_preview_shortcut(&self, badge: Option<PreviewBadge>, right: i32, top: i32, dpi: i32) {
        if self.preview_shortcut.is_null() {
            return;
        }
        let Some(badge) = badge else {
            self.hide_preview_shortcut(self.preview_shortcut);
            return;
        };
        self.position_preview_shortcut(self.preview_shortcut, badge, right, top, dpi);
    }

    fn preview_button_row(
        &self,
        right: Option<PreviewBadge>,
        left: Option<PreviewBadge>,
        dpi: i32,
    ) -> i32 {
        [
            right.filter(|_| !self.preview_shortcut.is_null()),
            left.filter(|_| !self.copy_shortcut.is_null()),
        ]
        .into_iter()
        .flatten()
        .map(|badge| {
            let label = badge.label(self.binding.map(|binding| binding.hotkey), self.locale);
            ShortcutStyle::for_label_characters(label.chars()).height
        })
        .max()
        .map_or(0, |height| {
            scale_preview(height, dpi) + scale_preview(SHORTCUT_GAP, dpi)
        })
    }

    fn shortcut_width(&self, badge: PreviewBadge, dpi: i32) -> i32 {
        let hotkey = self.binding.map(|binding| binding.hotkey);
        let label = wide(&badge.label(hotkey, self.locale));
        let label = &label[..label.len() - 1];
        let style = ShortcutStyle::for_label(label);
        let mut width = scale_preview(130, dpi);
        unsafe {
            let dc = GetDC(self.pill);
            if !dc.is_null() {
                let font = style.font(dpi);
                if !font.is_null() {
                    let previous = SelectObject(dc, font);
                    let tracking = style.tracking(dpi);
                    let previous_tracking = SetTextCharacterExtra(dc, tracking);
                    width = shortcut_text_width(dc, label, tracking);
                    SetTextCharacterExtra(dc, previous_tracking);
                    SelectObject(dc, previous);
                    DeleteObject(font);
                }
                ReleaseDC(self.pill, dc);
            }
        }
        let padding = if matches!(badge, PreviewBadge::Dismiss | PreviewBadge::ErrorDismiss) {
            42.max(style.padding)
        } else {
            style.padding
        };
        (width + scale_preview(padding, dpi)).max(scale_preview(SHORTCUT_MIN_WIDTH, dpi))
    }

    fn position_preview_shortcut(
        &self,
        hwnd: HWND,
        badge: PreviewBadge,
        anchor: i32,
        top: i32,
        dpi: i32,
    ) {
        let left_button = matches!(
            badge,
            PreviewBadge::CopyLast | PreviewBadge::MoveReset | PreviewBadge::Restore
        );
        let hotkey = self.binding.map(|binding| binding.hotkey);
        let label = wide(&badge.label(hotkey, self.locale));
        let style = ShortcutStyle::for_label(&label[..label.len() - 1]);
        let height = scale_preview(style.height, dpi);
        unsafe {
            let width = self.shortcut_width(badge, dpi);
            let visible = IsWindowVisible(hwnd) != 0;
            let badge_changed = GetWindowLongPtrW(hwnd, GWLP_USERDATA) != badge as isize;
            if badge_changed || !visible {
                if badge != PreviewBadge::Holding && GetCapture() == hwnd {
                    ReleaseCapture();
                }
                let progress = if let Some(duration) = PreviewBadge::countdown(badge as isize) {
                    duration.as_millis() as isize
                } else if badge.working() {
                    PROGRESS_CYCLE_MS / 8
                } else {
                    0
                };
                SetWindowLongPtrW(hwnd, 0, progress);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, badge as isize);
            }
            let label_changed = set_preview_text(hwnd, &label);
            let left = if left_button { anchor } else { anchor - width };
            let top = top - height - scale_preview(SHORTCUT_GAP, dpi);
            let mut current = RECT::default();
            if visible && GetCapture() == hwnd && GetWindowRect(hwnd, &mut current) != 0 {
                // Keep a pressed button under the pointer: grow leftward only.
                let width = width.max(current.right - current.left);
                place_preview_window(hwnd, current.right - width, current.top, width, height);
            } else {
                place_preview_window(hwnd, left, top, width, height);
            }
            if badge_changed || label_changed {
                InvalidateRect(hwnd, null(), 0);
            }
        }
    }

    fn recording_status(&mut self) {
        if let Some(recording) = &self.recording {
            let badge = if self.hold.is_some() {
                PreviewBadge::Holding
            } else {
                recording.preview_badge()
            };
            let pill_badge = if badge == PreviewBadge::Holding {
                Some(badge)
            } else if recording.reconnecting && recording.phase == Phase::Recording {
                Some(PreviewBadge::Reconnecting)
            } else if recording.listening
                || recording.phase != Phase::Recording
                || recording.previewing()
            {
                Some(badge)
            } else {
                None
            };
            self.indicator_with_pill_badge(&recording.status(self.locale), Some(badge), pill_badge);
        }
    }

    fn fit_preview(&self, text: &str, width: i32, dpi: i32) -> (String, i32) {
        let dc = unsafe { GetDC(self.pill) };
        if dc.is_null() {
            return (
                transcript_preview(text, |line| line.width() as i32 * 14 * dpi / 96 <= width),
                scale_preview(18, dpi),
            );
        }
        let previous = self
            .pill_font
            .map(|(_, font)| unsafe { SelectObject(dc, font) });
        let mut units = Vec::new();
        let rendered = transcript_preview(text, |line| {
            units.clear();
            units.extend(line.encode_utf16());
            let mut size = SIZE::default();
            (unsafe {
                GetTextExtentPoint32W(dc, units.as_ptr(), units.len() as i32, &mut size) != 0
            }) && size.cx <= width
        });
        let height = line_height(dc, dpi);
        unsafe {
            if let Some(previous) = previous {
                SelectObject(dc, previous);
            }
            ReleaseDC(self.pill, dc);
        }
        (rendered, height)
    }

    fn update_indicator_font(&mut self, dpi: i32) {
        if self.pill_font.is_some_and(|(current, _)| current == dpi) {
            return;
        }
        let font = create_indicator_font(dpi, 14);
        if !font.is_null() {
            unsafe {
                SetWindowLongPtrW(self.pill, 0, font as isize);
            }
            if let Some((_, previous)) = self.pill_font.replace((dpi, font)) {
                unsafe {
                    DeleteObject(previous);
                }
            }
        }
    }

    fn notice(&mut self, text: &str) {
        self.notice_for(text, Duration::from_secs(2));
    }

    fn notice_for(&mut self, text: &str, duration: Duration) {
        self.completed_preview = None;
        self.indicator(text, None);
        self.status_until = Some(Instant::now() + duration);
    }

    fn error_notice(&mut self, text: &str) {
        self.completed_preview = None;
        self.indicator(text, Some(PreviewBadge::ErrorDismiss));
        self.status_until = Some(Instant::now() + FAILURE_NOTICE_TIME);
    }

    fn hide(&mut self) {
        self.hold = None;
        self.status_until = None;
        self.completed_preview = None;
        self.preview_monitor = None;
        self.preview_content = None;
        self.move_preview = false;
        self.hide_preview_shortcut(self.preview_shortcut);
        self.hide_preview_shortcut(self.copy_shortcut);
        self.hide_preview_shortcut(self.restore_shortcut);
        unsafe {
            if GetCapture() == self.pill && !self.pill.is_null() {
                ReleaseCapture();
            }
            ShowWindow(self.pill, SW_HIDE);
        }
    }

    fn hide_preview_shortcut(&self, hwnd: HWND) {
        if !hwnd.is_null() {
            unsafe {
                if GetCapture() == hwnd {
                    ReleaseCapture();
                }
                ShowWindow(hwnd, SW_HIDE);
            }
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.recording.take();
        unsafe {
            if let Some(binding) = self.binding {
                UnregisterHotKey(self.hwnd, binding.id);
            }
            Shell_NotifyIconW(NIM_DELETE, &self.icon);
            DestroyWindow(self.pill);
            if let Some((_, font)) = self.pill_font {
                DeleteObject(font);
            }
            DestroyWindow(self.hwnd);
        }
    }
}

fn history_directory(settings: &Path) -> Option<PathBuf> {
    Some(settings.parent()?.parent()?.join("history"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_preview_test_owner() -> HWND {
        unsafe {
            CreateWindowExW(
                0,
                wide("STATIC").as_ptr(),
                null(),
                WS_POPUP,
                0,
                0,
                100,
                24,
                null_mut(),
                null_mut(),
                instance(),
                null(),
            )
        }
    }

    #[test]
    fn preview_shortcut_centres_labels_and_accepts_clicks() {
        unsafe {
            let parent = create_preview_test_owner();
            let shortcut = create_preview_shortcut(parent);
            assert!(!shortcut.is_null());
            assert_eq!(GetWindow(shortcut, GW_OWNER), parent);
            assert_eq!(GetWindowLongW(shortcut, GWL_STYLE) as u32 & WS_CHILD, 0);
            let width = 320;
            SetWindowTextW(shortcut, wide("STOP & COPY · CTRL+SHIFT+/").as_ptr());
            SetWindowPos(
                shortcut,
                null_mut(),
                0,
                0,
                width,
                SHORTCUT_HEIGHT,
                SWP_NOZORDER,
            );
            let screen = GetDC(null_mut());
            let dc = CreateCompatibleDC(screen);
            let bitmap = CreateCompatibleBitmap(screen, width, SHORTCUT_HEIGHT);
            let previous = SelectObject(dc, bitmap);
            SendMessageW(shortcut, WM_PRINTCLIENT, dc as WPARAM, 0);
            let face = GetSysColor(COLOR_BTNFACE);
            let background = if high_contrast() {
                face
            } else {
                blend_color(face, GetSysColor(COLOR_BTNTEXT), 1)
            };
            // Action labels are centred inside the frame, not pushed to the right edge.
            let mut action_spans = Vec::new();
            for badge in [PreviewBadge::Stop, PreviewBadge::Cancel] {
                SetWindowLongPtrW(shortcut, GWLP_USERDATA, badge as isize);
                SetWindowTextW(shortcut, wide(&badge.label(None, Locale::English)).as_ptr());
                SendMessageW(shortcut, WM_PRINTCLIENT, dc as WPARAM, 0);
                let mut ink = (1..width - 1).filter(|&x| {
                    (1..SHORTCUT_HEIGHT - 3).any(|y| GetPixel(dc, x, y) != background)
                });
                let first = ink.next().unwrap();
                let last = ink.next_back().unwrap();
                action_spans.push((first, last));
            }
            for badge in [PreviewBadge::Transcribing, PreviewBadge::Copying] {
                SetWindowLongPtrW(shortcut, GWLP_USERDATA, badge as isize);
                SetWindowTextW(shortcut, wide(&badge.label(None, Locale::English)).as_ptr());
                SendMessageW(shortcut, WM_PRINTCLIENT, dc as WPARAM, 0);
                let background = GetPixel(dc, 0, 0);
                let mut ink = (0..width)
                    .filter(|&x| (0..SHORTCUT_HEIGHT).any(|y| GetPixel(dc, x, y) != background));
                let first = ink.next().unwrap();
                let last = ink.next_back().unwrap();
                assert!((first + last - width).abs() <= 4);
            }
            SetWindowLongPtrW(shortcut, GWLP_USERDATA, PreviewBadge::CopyLast as isize);
            SendMessageW(shortcut, WM_PRINTCLIENT, dc as WPARAM, 0);
            let copy_accent = if high_contrast() {
                GetSysColor(COLOR_HIGHLIGHT)
            } else {
                PreviewBadge::CopyLast.accent().unwrap()
            };
            let y = SHORTCUT_HEIGHT / 2;
            for dpi in [96, 144] {
                SetWindowLongPtrW(parent, GWLP_USERDATA, dpi as isize);
                SendMessageW(shortcut, WM_PRINTCLIENT, dc as WPARAM, 0);
                let inset = GetSystemMetricsForDpi(SM_CXBORDER, dpi as u32);
                let edge = inset + scale_preview(PREVIEW_ACCENT_WIDTH, dpi);
                assert!((inset..edge).all(|x| GetPixel(dc, x, y) == copy_accent));
                assert_ne!(GetPixel(dc, edge, y), copy_accent);
            }
            SetWindowLongPtrW(shortcut, SHORTCUT_COPY_READY_SLOT, 1);
            SendMessageW(shortcut, WM_PRINTCLIENT, dc as WPARAM, 0);
            let ready_accent = GetPixel(dc, GetSystemMetricsForDpi(SM_CXBORDER, 144), y);
            if high_contrast() {
                assert_eq!(ready_accent, copy_accent);
            } else {
                assert_ne!(ready_accent, copy_accent);
                assert_ne!(Some(ready_accent), PreviewBadge::Copied.accent());
                assert_eq!(GetPixel(dc, 20, y), blend_color(face, ready_accent, 2));
            }
            SetWindowLongPtrW(shortcut, SHORTCUT_COPY_READY_SLOT, 0);
            for badge in [
                PreviewBadge::Transcribing,
                PreviewBadge::SkipCleanup,
                PreviewBadge::Copying,
                PreviewBadge::Holding,
            ] {
                SetWindowLongPtrW(shortcut, GWLP_USERDATA, badge as isize);
                let accent = if high_contrast() {
                    GetSysColor(COLOR_HIGHLIGHT)
                } else {
                    badge.accent().unwrap()
                };
                let y = SHORTCUT_HEIGHT - 2;
                let halfway = ABORT_HOLD.as_millis() as isize / 2;
                let (early, late) = if badge.working() {
                    (PROGRESS_CYCLE_MS / 4, PROGRESS_CYCLE_MS * 3 / 4)
                } else {
                    (halfway, halfway * 2)
                };
                SetWindowLongPtrW(shortcut, 0, early);
                SendMessageW(shortcut, WM_PRINTCLIENT, dc as WPARAM, 0);
                assert_eq!(GetPixel(dc, width / 4, y), accent);
                assert_ne!(GetPixel(dc, width * 3 / 4, y), accent);
                SetWindowLongPtrW(shortcut, 0, late);
                SendMessageW(shortcut, WM_PRINTCLIENT, dc as WPARAM, 0);
                assert_eq!(GetPixel(dc, width * 3 / 4, y), accent);
            }
            SetWindowLongPtrW(shortcut, GWLP_USERDATA, PreviewBadge::Cancel as isize);
            assert_eq!(
                SendMessageW(shortcut, WM_MOUSEACTIVATE, 0, 0),
                MA_NOACTIVATE as LRESULT
            );
            let mut message = MSG::default();
            SendMessageW(shortcut, WM_LBUTTONDOWN, 0, 0);
            SendMessageW(shortcut, WM_LBUTTONUP, 0, width as LPARAM);
            assert_eq!(
                PeekMessageW(
                    &mut message,
                    parent,
                    PREVIEW_ACTION,
                    PREVIEW_ACTION,
                    PM_REMOVE
                ),
                0
            );
            for action in [
                PreviewBadge::Cancel,
                PreviewBadge::Stop,
                PreviewBadge::Dismiss,
                PreviewBadge::SkipCleanup,
                PreviewBadge::Copied,
                PreviewBadge::CopyFailed,
                PreviewBadge::CopyLast,
            ] {
                SetWindowLongPtrW(shortcut, GWLP_USERDATA, action as isize);
                SendMessageW(shortcut, WM_LBUTTONDOWN, 0, 0);
                SendMessageW(shortcut, WM_LBUTTONUP, 0, 10);
                assert_ne!(
                    PeekMessageW(
                        &mut message,
                        parent,
                        PREVIEW_ACTION,
                        PREVIEW_ACTION,
                        PM_REMOVE
                    ),
                    0
                );
                assert_eq!(message.wParam, action as WPARAM);
                assert_eq!(message.lParam, shortcut as LPARAM);
            }
            for (badge, duration) in [
                (PreviewBadge::Dismiss, LAUNCH_PREVIEW_TIME),
                (PreviewBadge::Copied, COMPLETED_PREVIEW_TIME),
            ] {
                SetWindowLongPtrW(shortcut, GWLP_USERDATA, badge as isize);
                let accent = if high_contrast() {
                    GetSysColor(COLOR_HIGHLIGHT)
                } else {
                    badge
                        .accent()
                        .unwrap_or_else(|| GetSysColor(COLOR_HIGHLIGHT))
                };
                let background = if high_contrast() {
                    GetSysColor(COLOR_BTNFACE)
                } else {
                    blend_color(GetSysColor(COLOR_BTNFACE), accent, 3)
                };
                let total_ms = duration.as_millis() as isize;
                let y = SHORTCUT_HEIGHT - 2;
                for (remaining_ms, expected_right) in [
                    (total_ms, accent),
                    (total_ms / 2, background),
                    (0, background),
                ] {
                    SetWindowLongPtrW(shortcut, 0, remaining_ms);
                    SendMessageW(shortcut, WM_PRINTCLIENT, dc as WPARAM, 0);
                    assert_eq!(GetPixel(dc, width * 3 / 4, y), expected_right);
                    assert_eq!(
                        GetPixel(dc, width / 4, y),
                        if remaining_ms > 0 { accent } else { background }
                    );
                }
            }
            SetWindowLongPtrW(shortcut, GWLP_USERDATA, PreviewBadge::Copying as isize);
            SendMessageW(shortcut, WM_LBUTTONDOWN, 0, 0);
            SendMessageW(shortcut, WM_LBUTTONUP, 0, 10);
            assert_eq!(
                PeekMessageW(
                    &mut message,
                    parent,
                    PREVIEW_ACTION,
                    PREVIEW_ACTION,
                    PM_REMOVE
                ),
                0
            );
            SelectObject(dc, previous);
            DeleteObject(bitmap);
            DeleteDC(dc);
            ReleaseDC(null_mut(), screen);
            for (first, last) in action_spans {
                assert!((first + last - width).abs() <= 4);
            }

            let pill = create_pill(parent);
            assert!(!pill.is_null());
            let (clipboard, _writes, feedback) = Clipboard::test_sink();
            let directory = tempfile::tempdir().unwrap();
            let hotkey = "Ctrl+Shift+F2".parse().unwrap();
            let mut app = App {
                locale: Locale::English,
                hwnd: parent,
                pill,
                preview_shortcut: shortcut,
                copy_shortcut: create_preview_shortcut(pill),
                restore_shortcut: create_preview_shortcut(pill),
                previous: None,
                waiting: None,
                pill_font: None,
                preview_anchor: None,
                preview_drag: None,
                preview_monitor: None,
                preview_content: None,
                move_preview: false,
                icon: NOTIFYICONDATAW::default(),
                path: directory.path().join("config/dflow.toml"),
                history: History::new(directory.path().join("history")),
                history_pending: 0,
                binding: Some(Binding { id: 1, hotkey }),
                recording: None,
                hold: None,
                last_transcript: None,
                recording_id: 0,
                completed_preview: None,
                status_until: None,
                partial_error: None,
                clipboard,
                copies_pending: VecDeque::new(),
                timer: false,
                foreground: null_mut(),
            };
            let launch = Instant::now();
            app.show_launch_preview(hotkey);
            assert!(app.status_until.unwrap() >= launch + LAUNCH_PREVIEW_TIME);
            assert!(app.status_until.unwrap() <= Instant::now() + LAUNCH_PREVIEW_TIME);
            assert_eq!(
                GetWindowLongPtrW(shortcut, GWLP_USERDATA),
                PreviewBadge::Dismiss as isize
            );
            assert_ne!(GetWindowLongPtrW(pill, PILL_WELCOME_SLOT), 0);
            let mut title = [0; 256];
            let length = GetWindowTextW(pill, title.as_mut_ptr(), title.len() as i32);
            assert_eq!(
                String::from_utf16_lossy(&title[..length as usize]),
                "Welcome to DFlow :O\r\nPress Ctrl+Shift+F2 to dictate. Press again to copy your transcript."
            );
            assert_eq!(
                GetWindowLongPtrW(shortcut, 0),
                LAUNCH_PREVIEW_TIME.as_millis() as isize
            );
            app.status_until = Some(Instant::now() + Duration::from_secs(2));
            app.tick();
            assert!((1..=2000).contains(&GetWindowLongPtrW(shortcut, 0)));
            app.activate_preview_shortcut(PreviewBadge::Dismiss as isize);
            assert!(app.status_until.is_none());
            assert_eq!(IsWindowVisible(pill), 0);
            assert_eq!(IsWindowVisible(shortcut), 0);
            app.show_launch_preview(hotkey);
            app.status_until = Some(Instant::now());
            app.tick();
            assert_eq!(IsWindowVisible(pill), 0);
            assert_eq!(IsWindowVisible(shortcut), 0);

            app.error_notice("Connection failed.");
            assert_eq!(
                GetWindowLongPtrW(pill, PILL_BADGE_SLOT),
                PreviewBadge::ErrorDismiss as isize + 1
            );
            assert_eq!(
                GetWindowLongPtrW(shortcut, 0),
                FAILURE_NOTICE_TIME.as_millis() as isize
            );
            app.activate_preview_shortcut(PreviewBadge::ErrorDismiss as isize);
            assert_eq!(IsWindowVisible(pill), 0);
            assert_eq!(IsWindowVisible(shortcut), 0);

            assert_eq!(IsWindowVisible(app.copy_shortcut), 0);
            app.last_transcript = Some("Previous transcript.".into());
            let (session, updates) = Session::test_channel();
            app.recording = Some(Recording {
                session,
                started_at: Instant::now(),
                can_stop: false,
                listening: false,
                quiet: false,
                reconnecting: false,
                phase: Phase::Recording,
                end_period: false,
                cleanup: false,
                cleanup_error: None,
                transcript: String::new(),
                restored: false,
            });
            let bounds = |hwnd| {
                let mut area = RECT::default();
                assert_ne!(GetWindowRect(hwnd, &mut area), 0);
                (area.left, area.top, area.right, area.bottom)
            };
            app.recording_status();
            assert_ne!(IsWindowVisible(shortcut), 0);
            assert_eq!(
                GetWindowLongPtrW(shortcut, GWLP_USERDATA),
                PreviewBadge::Cancel as isize
            );
            let initial_body = bounds(pill);
            let initial_copy = bounds(app.copy_shortcut);
            assert_eq!(GetWindowLongPtrW(pill, PILL_BADGE_SLOT), 0);
            updates.send(Update::Live).unwrap();
            updates.send(Update::QuietInput(true)).unwrap();
            app.tick();
            assert_eq!(
                GetWindowLongPtrW(pill, PILL_BADGE_SLOT),
                PreviewBadge::Cancel as isize + 1
            );
            updates.send(Update::Reconnecting(true)).unwrap();
            app.tick();
            assert_eq!(
                GetWindowLongPtrW(pill, PILL_BADGE_SLOT),
                PreviewBadge::Reconnecting as isize + 1
            );
            assert_eq!(
                GetWindowLongPtrW(shortcut, GWLP_USERDATA),
                PreviewBadge::Cancel as isize
            );
            app.begin_hold(HoldInput::Button, Instant::now());
            assert_eq!(
                GetWindowLongPtrW(pill, PILL_BADGE_SLOT),
                PreviewBadge::Holding as isize + 1
            );
            assert_eq!(
                GetWindowLongPtrW(shortcut, GWLP_USERDATA),
                PreviewBadge::Holding as isize
            );
            app.hold = None;
            app.recording_status();
            assert_eq!(
                GetWindowLongPtrW(pill, PILL_BADGE_SLOT),
                PreviewBadge::Reconnecting as isize + 1
            );
            updates.send(Update::Reconnecting(false)).unwrap();
            updates.send(Update::QuietInput(false)).unwrap();
            app.tick();
            assert_eq!(
                GetWindowLongPtrW(pill, PILL_BADGE_SLOT),
                PreviewBadge::Cancel as isize + 1
            );
            assert_eq!(bounds(pill), initial_body);
            for transcript in ["First words.", "The current transcript."] {
                app.recording.as_mut().unwrap().transcript = transcript.into();
                app.recording_status();
                assert_eq!(bounds(pill), initial_body);
                assert_eq!(bounds(app.copy_shortcut), initial_copy);
            }
            let (mut copy, mut stop) = (RECT::default(), RECT::default());
            assert_ne!(GetWindowRect(app.copy_shortcut, &mut copy), 0);
            assert_ne!(GetWindowRect(shortcut, &mut stop), 0);
            let dpi = GetWindowLongPtrW(pill, GWLP_USERDATA) as i32;
            let (preview_left, preview_top, preview_right, _) = initial_body;
            assert_eq!((copy.left, stop.right), (preview_left, preview_right));
            assert_eq!((copy.top, copy.bottom), (stop.top, stop.bottom));
            assert_eq!(preview_top - copy.bottom, scale_preview(SHORTCUT_GAP, dpi));
            assert!(copy.right < stop.left);
            assert_eq!(IsWindowVisible(app.copy_shortcut), 1);
            for update in [Update::Finishing, Update::Cleaning] {
                updates.send(update).unwrap();
                app.tick();
                assert_eq!(
                    GetWindowLongPtrW(app.copy_shortcut, SHORTCUT_COPY_READY_SLOT),
                    0
                );
            }
            updates
                .send(Update::Cleaned("Cleaned transcript.".into()))
                .unwrap();
            app.tick();
            assert_eq!(app.completed_preview, Some(PreviewBadge::Copying));
            assert_eq!(
                GetWindowLongPtrW(app.copy_shortcut, SHORTCUT_COPY_READY_SLOT),
                1
            );
            assert_eq!(
                GetWindowLongPtrW(app.copy_shortcut, GWLP_USERDATA),
                PreviewBadge::CopyLast as isize
            );
            for _ in 0..2 {
                feedback.send(ClipboardFeedback::Copied(1)).unwrap();
            }
            app.tick();
            assert_eq!(app.completed_preview, Some(PreviewBadge::Copied));
            let length = GetWindowTextW(shortcut, title.as_mut_ptr(), title.len() as i32);
            assert_eq!(
                String::from_utf16_lossy(&title[..length as usize]),
                "COPIED ×"
            );
            assert_eq!(
                GetWindowLongPtrW(app.copy_shortcut, SHORTCUT_COPY_READY_SLOT),
                1
            );
            let previous_id = app.recording_id;
            app.path = tempfile::tempdir()
                .unwrap()
                .path()
                .join("config/dflow.toml");
            app.dictation_key_pressed();
            assert!(app.recording.is_some());
            assert_eq!(app.recording_id, previous_id + 1);
            assert!(app.completed_preview.is_none());
            assert!(app.status_until.is_none());
            app.cancel_recording("test");
            app.hide();
            assert_eq!(IsWindowVisible(app.copy_shortcut), 0);
            app.indicator("Listening…", Some(PreviewBadge::Listening));
            assert_eq!(
                GetWindowLongPtrW(app.copy_shortcut, SHORTCUT_COPY_READY_SLOT),
                0
            );
            app.hide();

            let mut area = RECT::default();
            app.show_preview_shortcut(Some(PreviewBadge::Stop), 560, 100, 96);
            assert_ne!(GetWindowRect(shortcut, &mut area), 0);
            for badge in [
                PreviewBadge::Stop,
                PreviewBadge::Transcribing,
                PreviewBadge::Copying,
                PreviewBadge::Copied,
            ] {
                app.show_preview_shortcut(Some(badge), 560, 100, 96);
                let mut updated = RECT::default();
                assert_ne!(GetWindowRect(shortcut, &mut updated), 0);
                assert_eq!(updated.right, area.right);
                assert_eq!(updated.top, area.top);
                assert_eq!(updated.bottom - updated.top, area.bottom - area.top);

                let length = GetWindowTextW(shortcut, title.as_mut_ptr(), title.len() as i32);
                assert!(length > 0);
                let label = &title[..length as usize];
                let style = ShortcutStyle::for_label(label);
                let font = style.font(96);
                assert!(!font.is_null());
                let dc = GetDC(shortcut);
                assert!(!dc.is_null());
                let previous = SelectObject(dc, font);
                let tracking = style.tracking(96);
                let previous_tracking = SetTextCharacterExtra(dc, tracking);
                let label_width = shortcut_text_width(dc, label, tracking);
                SetTextCharacterExtra(dc, previous_tracking);
                SelectObject(dc, previous);
                DeleteObject(font);
                ReleaseDC(shortcut, dc);
                assert!(label_width > 0 && label_width <= updated.right - updated.left);
            }
            for badge in [PreviewBadge::Transcribing, PreviewBadge::Copying] {
                app.indicator("A short transcript.", Some(badge));
                assert_eq!(GetWindowLongPtrW(shortcut, GWLP_USERDATA), badge as isize);
                assert_eq!(GetWindowLongPtrW(pill, PILL_WELCOME_SLOT), 0);
                let long_text = "This longer transcript should wrap in the preview. ".repeat(20);
                app.indicator(&long_text, Some(badge));
                assert_eq!(GetWindowLongPtrW(shortcut, GWLP_USERDATA), badge as isize);
            }

            app.locale = Locale::SimplifiedChinese;
            app.show_launch_preview(hotkey);
            let length = GetWindowTextW(pill, title.as_mut_ptr(), title.len() as i32);
            assert_eq!(
                String::from_utf16_lossy(&title[..length as usize]),
                "欢迎使用 DFlow :O\r\n按 Ctrl+Shift+F2 开始听写，再按一次停止并复制"
            );
            assert_eq!(
                GetWindowLongPtrW(pill, PILL_WELCOME_SLOT),
                "欢迎使用 ".encode_utf16().count() as isize
            );
            let mut widths = Vec::new();
            for dpi in [96, 144] {
                app.show_preview_shortcut(Some(PreviewBadge::Stop), 560, 100, dpi);
                let length = GetWindowTextW(shortcut, title.as_mut_ptr(), title.len() as i32);
                assert_eq!(
                    String::from_utf16_lossy(&title[..length as usize]),
                    "停止并复制 · CTRL+SHIFT+F2"
                );
                assert_ne!(GetWindowRect(shortcut, &mut area), 0);
                widths.push(area.right - area.left);
            }
            assert!(widths[0] > 0 && widths[1] > widths[0]);
        }
    }

    #[test]
    fn dragging_the_preview_moves_both_buttons_and_saves_only_on_release() {
        let directory = tempfile::tempdir().unwrap();
        let mut app = preview_test_app(directory.path(), Clipboard::test_sink().0);
        app.indicator("Completed transcript.", Some(PreviewBadge::Copied));
        let windows = [app.pill, app.preview_shortcut, app.copy_shortcut];
        let bounds = || windows.map(|window| window_bounds(window).unwrap());
        let before = bounds();
        let click = |message, x, y| unsafe {
            SendMessageW(windows[0], message, 0, (x | (y << 16)) as LPARAM);
        };
        let dispatch = |app: &mut App| {
            let mut message = MSG::default();
            while unsafe {
                PeekMessageW(
                    &mut message,
                    app.hwnd,
                    PREVIEW_DRAG_START,
                    PREVIEW_DRAG_END,
                    PM_REMOVE,
                )
            } != 0
            {
                assert!(app.handle_preview_drag(&message));
            }
        };
        click(WM_LBUTTONDOWN, 20, 10);
        click(WM_MOUSEMOVE, 21, 10);
        click(WM_LBUTTONUP, 21, 10);
        dispatch(&mut app);
        assert!(app.preview_anchor.is_none());
        assert!(!app.path.exists());

        let (dx, dy) = (32, -40);
        click(WM_LBUTTONDOWN, 20, 50);
        click(WM_MOUSEMOVE, 20 + dx, 50 + dy);
        dispatch(&mut app);
        assert!(app.preview_anchor.is_some());
        assert!(!app.path.exists());
        for (before, after) in before.into_iter().zip(bounds()) {
            assert_eq!(
                (after.left, after.top, after.right, after.bottom),
                (
                    before.left + dx,
                    before.top + dy,
                    before.right + dx,
                    before.bottom + dy
                )
            );
        }

        app.status_until = Some(Instant::now());
        app.tick();
        assert_ne!(unsafe { IsWindowVisible(app.pill) }, 0);
        click(WM_LBUTTONUP, 20, 50);
        dispatch(&mut app);
        assert_eq!(
            Config::load(app.path.clone()).tray_preview_anchor(),
            app.preview_anchor
        );
        assert_eq!(unsafe { IsWindowVisible(app.pill) }, 0);
    }

    fn preview_test_app(directory: &Path, clipboard: Clipboard) -> App {
        let parent = create_preview_test_owner();
        let pill = create_pill(parent);
        App {
            locale: Locale::English,
            hwnd: parent,
            pill,
            preview_shortcut: create_preview_shortcut(pill),
            copy_shortcut: create_preview_shortcut(pill),
            restore_shortcut: create_preview_shortcut(pill),
            previous: None,
            waiting: None,
            pill_font: None,
            preview_anchor: None,
            preview_drag: None,
            preview_monitor: None,
            preview_content: None,
            move_preview: false,
            icon: NOTIFYICONDATAW::default(),
            path: directory.join("config/dflow.toml"),
            history: History::new(directory.join("history")),
            history_pending: 0,
            binding: None,
            recording: None,
            hold: None,
            last_transcript: Some("Completed transcript.".into()),
            recording_id: 1,
            completed_preview: None,
            status_until: None,
            partial_error: None,
            clipboard,
            copies_pending: VecDeque::new(),
            timer: false,
            foreground: null_mut(),
        }
    }

    #[test]
    fn move_preview_shows_localized_sample_and_handles_reset_and_done() {
        for (locale, title, reset, done) in [
            (
                Locale::English,
                "Drag this preview anywhere. It will appear here next time.",
                "RESET POSITION",
                "DONE",
            ),
            (
                Locale::SimplifiedChinese,
                "拖动预览条到任意位置，下次会显示在这里",
                "重置位置",
                "完成",
            ),
        ] {
            let directory = tempfile::tempdir().unwrap();
            let mut app = preview_test_app(directory.path(), Clipboard::test_sink().0);
            app.locale = locale;
            app.show_move_preview();
            let default = window_bounds(app.pill).unwrap();
            app.preview_anchor = Some((0.0, 0.0));
            assert!(app.save_preview_anchor());
            app.show_move_preview();
            let moved = window_bounds(app.pill).unwrap();
            let left = window_bounds(app.copy_shortcut).unwrap();
            let right = window_bounds(app.preview_shortcut).unwrap();
            assert_eq!((left.left, right.right), (moved.left, moved.right));
            assert_eq!(left.top, right.top);
            let work =
                monitor_work_area(unsafe { MonitorFromWindow(app.pill, MONITOR_DEFAULTTONEAREST) })
                    .unwrap();
            assert_eq!((moved.left, left.top), (work.left, work.top));
            let text = |hwnd| {
                let mut units = [0; 256];
                let count = unsafe { GetWindowTextW(hwnd, units.as_mut_ptr(), units.len() as i32) };
                String::from_utf16_lossy(&units[..count as usize])
            };
            let sample = text(app.pill);
            assert_eq!(sample.lines().next(), Some(title));
            assert_eq!(sample.lines().count(), 3, "{sample}");
            assert_eq!(text(app.copy_shortcut), reset);
            assert_eq!(text(app.preview_shortcut), done);
            assert!(app.status_until.is_none());

            let click_button = |app: &mut App, hwnd| unsafe {
                SendMessageW(hwnd, WM_LBUTTONDOWN, 0, 10);
                SendMessageW(hwnd, WM_LBUTTONUP, 0, 10);
                let mut action = MSG::default();
                assert_ne!(
                    PeekMessageW(
                        &mut action,
                        app.hwnd,
                        PREVIEW_ACTION,
                        PREVIEW_ACTION,
                        PM_REMOVE
                    ),
                    0
                );
                assert_eq!(action.lParam, hwnd as LPARAM);
                app.activate_preview_shortcut(action.wParam as isize);
            };
            let [reset_button, done_button] = [app.copy_shortcut, app.preview_shortcut];
            click_button(&mut app, reset_button);
            assert!(app.move_preview);
            assert!(
                Config::load(app.path.clone())
                    .tray_preview_anchor()
                    .is_none()
            );
            let restored = window_bounds(app.pill).unwrap();
            assert_eq!((restored.left, restored.top), (default.left, default.top));
            click_button(&mut app, done_button);
            assert!(!app.move_preview);
            assert!(
                [app.pill, reset_button, done_button]
                    .into_iter()
                    .all(|hwnd| unsafe { IsWindowVisible(hwnd) } == 0)
            );
        }
    }

    #[test]
    fn preview_shortcut_closes_completed_preview() {
        let directory = tempfile::tempdir().unwrap();
        let (clipboard, writes, _feedback) = Clipboard::test_sink();
        let mut app = preview_test_app(directory.path(), clipboard);
        let windows = [app.pill, app.preview_shortcut, app.copy_shortcut];
        for (badge, english, chinese) in [
            (PreviewBadge::Copied, "COPIED ×", "已复制 ×"),
            (PreviewBadge::CopyFailed, "COPY FAILED ×", "复制失败 ×"),
        ] {
            assert_eq!(badge.label(None, Locale::English), english);
            assert_eq!(badge.label(None, Locale::SimplifiedChinese), chinese);
            app.completed_preview = Some(badge);
            app.status_until = Some(Instant::now() + COMPLETED_PREVIEW_TIME);
            app.indicator("Completed transcript.", Some(badge));
            assert!(
                windows
                    .iter()
                    .all(|&hwnd| unsafe { IsWindowVisible(hwnd) } != 0)
            );

            app.activate_preview_shortcut(PreviewBadge::Dismiss as isize);
            assert_eq!(app.completed_preview, Some(badge));
            app.activate_preview_shortcut(badge as isize);
            assert!(app.completed_preview.is_none());
            assert!(app.status_until.is_none());
            assert!(
                windows
                    .iter()
                    .all(|&hwnd| unsafe { IsWindowVisible(hwnd) } == 0)
            );
            assert_eq!(
                app.last_transcript.as_deref(),
                Some("Completed transcript.")
            );
            assert!(matches!(writes.try_recv(), Err(TryRecvError::Empty)));
        }
    }

    #[test]
    fn stalled_transcription_can_be_cancelled_until_text_changes() {
        for hotkey in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let (clipboard, writes, _feedback) = Clipboard::test_sink();
            let mut app = preview_test_app(directory.path(), clipboard);
            let (session, send) = Session::test_channel();
            let last = Instant::now() - TRANSCRIPTION_STALL;
            app.recording = Some(Recording {
                session,
                started_at: last,
                can_stop: true,
                listening: true,
                quiet: false,
                reconnecting: false,
                phase: Phase::Transcribing(last),
                end_period: false,
                cleanup: false,
                cleanup_error: None,
                transcript: String::new(),
                restored: false,
            });
            let recording = app.recording.as_mut().unwrap();
            assert!(!recording.update_cancel_window(last + Duration::from_millis(4999)));
            send.send(Update::Finishing).unwrap();
            app.tick();
            assert_eq!(
                app.recording.as_ref().unwrap().preview_badge(),
                PreviewBadge::HoldCancel
            );

            send.send(Update::Transcript("Partial text".into()))
                .unwrap();
            app.tick();
            app.activate_preview_shortcut(PreviewBadge::HoldCancel as isize);
            let recording = app.recording.as_mut().unwrap();
            assert_eq!(recording.preview_badge(), PreviewBadge::Transcribing);
            recording.phase = Phase::Transcribing(last);
            send.send(Update::Transcript("Partial text".into()))
                .unwrap();
            app.tick();
            assert_eq!(
                unsafe { GetWindowLongPtrW(app.preview_shortcut, GWLP_USERDATA) },
                PreviewBadge::HoldCancel as isize
            );
            let (tap, hold) = if hotkey {
                let input = || HoldInput::Hotkey(Hotkey::default().key);
                (input(), input())
            } else {
                (HoldInput::Button, HoldInput::Button)
            };
            let pressed = Instant::now();
            app.begin_hold(tap, pressed);
            let released = app.hold.unwrap();
            app.finish_hold(released, pressed + ABORT_HOLD - Duration::from_millis(1));
            assert!(app.recording.as_ref().unwrap().phase == Phase::Stalled);
            app.begin_hold(hold, pressed);
            let held = app.hold.unwrap();
            app.finish_hold(held, pressed + ABORT_HOLD);
            assert!(app.recording.is_none());
            assert!(send.send(Update::Done).is_err());
            assert!(matches!(writes.try_recv(), Err(TryRecvError::Empty)));
            assert_eq!(app.history_pending, 1);
        }
    }

    #[test]
    fn restore_is_offered_until_a_restored_dictation_finishes() {
        for locale in [Locale::English, Locale::SimplifiedChinese] {
            let directory = tempfile::tempdir().unwrap();
            let (clipboard, _writes, _feedback) = Clipboard::test_sink();
            let mut app = preview_test_app(directory.path(), clipboard);
            app.locale = locale;
            let start = |app: &mut App, phase| {
                let (session, send) = Session::test_channel();
                app.recording = Some(Recording {
                    session,
                    started_at: Instant::now(),
                    can_stop: true,
                    listening: true,
                    quiet: false,
                    reconnecting: false,
                    phase,
                    end_period: false,
                    cleanup: false,
                    cleanup_error: None,
                    transcript: String::new(),
                    restored: false,
                });
                app.recording_status();
                send
            };
            let visible = |hwnd| unsafe { IsWindowVisible(hwnd) } != 0;

            // An ending with no message at all is still kept.
            let send = start(&mut app, Phase::Recording);
            assert!(!visible(app.restore_shortcut));
            app.recording
                .as_ref()
                .unwrap()
                .session
                .kept()
                .test_leave("Old");
            drop(send);
            app.tick();
            assert!(app.recording.is_none());
            assert!(app.previous.is_some());

            for hotkey in ["Ctrl+Shift+/", "Ctrl+Shift+Alt+Win+Space"] {
                app.binding = Some(Binding {
                    id: 1,
                    hotkey: hotkey.parse().unwrap(),
                });
                app.recording = None;
                app.hide();
                let _send = start(&mut app, Phase::Recording);
                assert!(visible(app.restore_shortcut));
                let restore = window_bounds(app.restore_shortcut).unwrap();
                let stop = window_bounds(app.preview_shortcut).unwrap();
                assert!(restore.right < stop.left, "{hotkey}");
                if hotkey == "Ctrl+Shift+/" {
                    assert!(visible(app.copy_shortcut));
                }
                if visible(app.copy_shortcut) {
                    assert!(window_bounds(app.copy_shortcut).unwrap().right < restore.left);
                }
            }

            app.activate_preview_shortcut(PreviewBadge::Restore as isize);
            let recording = app.recording.as_mut().unwrap();
            assert_eq!(recording.session.kept().test_shown(), "Old");
            recording.started_at = Instant::now();
            assert!(recording.finish_requested(Instant::now()));
            app.recording_status();
            assert!(!visible(app.restore_shortcut));

            // Giving up on the slow transcription keeps it, even when the
            // worker hands it over later.
            let kept = app.recording.as_ref().unwrap().session.kept();
            app.cancel_recording("test");
            app.previous = None;
            let _send = start(&mut app, Phase::Recording);
            assert!(!visible(app.restore_shortcut));
            kept.test_leave("Late");
            app.tick();
            assert!(visible(app.restore_shortcut));

            // Discarding while recording does not touch the previous one.
            app.cancel_recording("test");
            assert!(app.previous.is_some());
            let send = start(&mut app, Phase::Recording);
            app.activate_preview_shortcut(PreviewBadge::Restore as isize);
            send.send(Update::Transcript("Late and new".into()))
                .unwrap();
            send.send(Update::Done).unwrap();
            app.tick();
            assert!(app.previous.is_none());
            assert_eq!(app.last_transcript.as_deref(), Some("Late and new"));
        }
    }

    #[test]
    fn dictation_aborts_early_and_copies_the_final_revision_once() {
        let (session, send) = Session::test_channel();
        let now = Instant::now();
        let mut recording = Recording {
            session,
            started_at: now,
            can_stop: false,
            listening: false,
            quiet: false,
            reconnecting: false,
            phase: Phase::Recording,
            end_period: false,
            cleanup: false,
            cleanup_error: None,
            transcript: String::new(),
            restored: false,
        };
        assert_eq!(
            recording.status(Locale::English),
            "Starting microphone… · Press again to discard"
        );
        assert_eq!(recording.preview_badge(), PreviewBadge::Cancel);
        let early = now + CANCEL_WINDOW - Duration::from_millis(1);
        assert!(!recording.update_cancel_window(early));
        assert!(!recording.finish_requested(early));
        assert!(recording.phase == Phase::Recording);
        recording.listening = true;
        recording.transcript = "Meet Wednesday.".into();
        assert!(recording.previewing());
        assert_eq!(recording.status(Locale::English), "Meet Wednesday.");
        assert!(recording.update_cancel_window(early));
        assert!(recording.can_stop);
        assert_eq!(recording.preview_badge(), PreviewBadge::Stop);
        assert!(!recording.update_cancel_window(early));
        recording.transcript.clear();
        assert_eq!(
            recording.status(Locale::English),
            "Listening… · Waiting for transcript"
        );
        recording.quiet = true;
        assert_eq!(
            recording.status(Locale::English),
            "Listening… · Microphone is quiet"
        );
        assert_eq!(recording.preview_badge(), PreviewBadge::Stop);
        recording.reconnecting = true;
        assert_eq!(
            recording.status(Locale::English),
            "Reconnecting… · Recording continues"
        );
        assert_eq!(recording.preview_badge(), PreviewBadge::Stop);
        recording.transcript = "Meet Wednesday.".into();
        assert_eq!(recording.status(Locale::English), "Meet Wednesday.");
        assert_eq!(
            recording
                .preview_badge()
                .label(Some(Hotkey::default()), Locale::English),
            "STOP & COPY · CTRL+SHIFT+/"
        );
        let (clipboard, writes, feedback) = Clipboard::test_sink();
        let directory = tempfile::tempdir().unwrap();
        let mut app = App {
            locale: Locale::English,
            hwnd: null_mut(),
            pill: null_mut(),
            preview_shortcut: null_mut(),
            copy_shortcut: null_mut(),
            restore_shortcut: null_mut(),
            previous: None,
            waiting: None,
            pill_font: None,
            preview_anchor: None,
            preview_drag: None,
            preview_monitor: None,
            preview_content: None,
            move_preview: false,
            icon: NOTIFYICONDATAW::default(),
            path: directory.path().join("config/dflow.toml"),
            history: History::new(directory.path().join("history")),
            history_pending: 0,
            binding: None,
            recording: Some(recording),
            hold: None,
            last_transcript: Some("Prior transcript.".into()),
            recording_id: 1,
            completed_preview: None,
            status_until: None,
            partial_error: None,
            clipboard,
            copies_pending: VecDeque::new(),
            timer: false,
            foreground: null_mut(),
        };
        app.activate_preview_shortcut(PreviewBadge::CopyLast as isize);
        assert_eq!(writes.try_recv().unwrap().text, "Prior transcript.");
        feedback.send(ClipboardFeedback::Copied(17)).unwrap();

        let press = Instant::now();
        app.recording.as_mut().unwrap().started_at = press - (early - now);
        app.begin_hold(HoldInput::Button, press);
        assert!(app.recording.as_ref().unwrap().phase == Phase::Recording);
        app.activate_preview_shortcut(PreviewBadge::Holding as isize);
        assert_eq!(
            app.recording.as_ref().unwrap().preview_badge(),
            PreviewBadge::Transcribing
        );
        send.send(Update::Transcript("Meet Tuesday.".into()))
            .unwrap();
        app.tick();
        assert_eq!(app.recording.as_ref().unwrap().transcript, "Meet Tuesday.");
        assert!(app.status_until.is_none());
        assert!(matches!(writes.try_recv(), Err(TryRecvError::Empty)));

        let final_transcript = "Meet Tuesday.\nBring the notes.";
        send.send(Update::Transcript(final_transcript.into()))
            .unwrap();
        send.send(Update::Cleaning).unwrap();
        send.send(Update::Cleaned("Late cleanup output.".into()))
            .unwrap();
        app.tick();
        assert_eq!(
            app.recording
                .as_ref()
                .unwrap()
                .preview_badge()
                .label(Some(Hotkey::default()), Locale::English),
            "SKIP CLEANUP · CTRL+SHIFT+/"
        );
        assert_eq!(writes.try_recv().unwrap().text, final_transcript);
        let before_final = Instant::now();
        app.dictation_key_pressed();
        assert_eq!(writes.try_recv().unwrap().text, final_transcript);
        assert_eq!(app.last_transcript.as_deref(), Some(final_transcript));
        assert_eq!(app.completed_preview, Some(PreviewBadge::Copying));
        let deadline = app.status_until.unwrap();
        assert!(deadline >= before_final + COMPLETED_PREVIEW_TIME);
        assert!(deadline <= Instant::now() + COMPLETED_PREVIEW_TIME);
        app.copy_feedback(CopyOrigin::Final(0), ClipboardFeedback::Failed);
        feedback.send(ClipboardFeedback::Copied(29)).unwrap();
        app.tick();
        assert_eq!(app.completed_preview, Some(PreviewBadge::Copying));
        feedback.send(ClipboardFeedback::Copied(29)).unwrap();
        app.tick();
        assert_eq!(app.completed_preview, Some(PreviewBadge::Copied));
        assert!(app.status_until.unwrap() >= deadline);
        assert!(matches!(writes.try_recv(), Err(TryRecvError::Empty)));
        app.copy_feedback(CopyOrigin::Final(1), ClipboardFeedback::Failed);
        assert_eq!(app.completed_preview, Some(PreviewBadge::CopyFailed));
        assert!(app.status_until.unwrap() >= deadline);
        app.status_until = Some(Instant::now());
        app.tick();
        assert!(app.completed_preview.is_none());
        app.copy_feedback(CopyOrigin::Final(1), ClipboardFeedback::Copied(29));
        assert!(app.status_until.is_none());

        let (session, _send) = Session::test_channel();
        app.recording = Some(Recording {
            session,
            started_at: now,
            can_stop: true,
            listening: true,
            quiet: false,
            reconnecting: false,
            phase: Phase::Recording,
            end_period: false,
            cleanup: false,
            cleanup_error: None,
            transcript: "This recording will be discarded.".into(),
            restored: false,
        });
        app.begin_hold(HoldInput::Hotkey(Hotkey::default().key), now);
        app.tick_hold(now + ABORT_HOLD);
        assert!(app.hold.is_none());
        assert!(app.recording.is_none());
        assert_eq!(app.last_transcript.as_deref(), Some(final_transcript));
        assert!(matches!(writes.try_recv(), Err(TryRecvError::Empty)));
    }

    #[test]
    fn tray_saves_cleaned_partial_and_cancelled_text_and_reports_partial_copy_failure() {
        enum Ending {
            Finished(Update),
            SkipCleanup,
            Cancelled,
            RestartFailed,
        }

        for (ending, end_period, cleanup, transcript, expected_history) in [
            (
                Ending::Finished(Update::Done),
                false,
                false,
                "hello world",
                Some("hello world"),
            ),
            (
                Ending::Finished(Update::Done),
                true,
                false,
                "hello world",
                Some("hello world."),
            ),
            (
                Ending::Finished(Update::Done),
                true,
                false,
                "你好",
                Some("你好。"),
            ),
            (
                Ending::Finished(Update::Done),
                true,
                false,
                "How are you?",
                Some("How are you?"),
            ),
            (
                Ending::Finished(Update::Cleaned("Cleaned text".into())),
                true,
                true,
                "Raw text",
                Some("Cleaned text"),
            ),
            (
                Ending::Finished(Update::CleanupFailed("Cleanup timed out.".into())),
                true,
                true,
                "Raw text",
                Some("Raw text."),
            ),
            (
                Ending::SkipCleanup,
                true,
                true,
                "Raw text",
                Some("Raw text."),
            ),
            (
                Ending::Finished(Update::Failed("Connection failed.".into())),
                true,
                true,
                "Partial text",
                Some("Partial text."),
            ),
            (
                Ending::Cancelled,
                true,
                false,
                "Cancelled text",
                Some("Cancelled text"),
            ),
            (
                Ending::RestartFailed,
                false,
                false,
                "Text before restart.",
                Some("Text before restart."),
            ),
            (
                Ending::Finished(Update::Failed("Connection failed.".into())),
                true,
                false,
                "  ",
                None,
            ),
        ] {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path();
            let hwnd = create_preview_test_owner();
            let pill = create_pill(hwnd);
            assert!(!pill.is_null());
            let (clipboard, writes, feedback) = Clipboard::test_sink();
            let (session, send) = Session::test_channel();
            let mut app = App {
                locale: Locale::English,
                hwnd,
                pill,
                preview_shortcut: null_mut(),
                copy_shortcut: null_mut(),
                restore_shortcut: null_mut(),
                previous: None,
                waiting: None,
                pill_font: None,
                preview_anchor: None,
                preview_drag: None,
                preview_monitor: None,
                preview_content: None,
                move_preview: false,
                icon: NOTIFYICONDATAW::default(),
                path: root.join("config/dflow.toml"),
                history: History::new(root.join("unused")),
                history_pending: 0,
                binding: None,
                recording: Some(Recording {
                    session,
                    started_at: Instant::now(),
                    can_stop: true,
                    listening: true,
                    quiet: false,
                    reconnecting: false,
                    phase: Phase::Recording,
                    end_period: false,
                    cleanup: false,
                    cleanup_error: None,
                    transcript: String::new(),
                    restored: false,
                }),
                hold: None,
                last_transcript: None,
                recording_id: 1,
                completed_preview: None,
                status_until: None,
                partial_error: None,
                clipboard,
                copies_pending: VecDeque::new(),
                timer: false,
                foreground: null_mut(),
            };
            let pill_text = || {
                let mut text = [0; 256];
                let length = unsafe { GetWindowTextW(pill, text.as_mut_ptr(), text.len() as i32) };
                String::from_utf16_lossy(&text[..length as usize])
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            send.send(Update::RecordingOptions {
                end_period,
                cleanup,
            })
            .unwrap();
            send.send(Update::Transcript(transcript.into())).unwrap();
            app.tick();
            if matches!(ending, Ending::Finished(Update::Done)) {
                assert_eq!(
                    app.recording.as_ref().unwrap().status(app.locale),
                    transcript
                );
                app.toggle(Instant::now());
                assert_eq!(
                    app.recording.as_ref().unwrap().status(app.locale),
                    expected_history.unwrap()
                );
                send.send(Update::Transcript("An intermediate revision".into()))
                    .unwrap();
                app.tick();
                assert_eq!(
                    app.recording.as_ref().unwrap().status(app.locale),
                    if end_period {
                        "An intermediate revision."
                    } else {
                        "An intermediate revision"
                    }
                );
                send.send(Update::Transcript(transcript.into())).unwrap();
            }
            if matches!(
                ending,
                Ending::Finished(Update::Cleaned(_) | Update::CleanupFailed(_))
                    | Ending::SkipCleanup
            ) {
                send.send(Update::Cleaning).unwrap();
                app.tick();
                assert_eq!(writes.try_recv().unwrap().text, transcript);
                assert_eq!(
                    app.recording.as_ref().unwrap().status(app.locale),
                    transcript
                );
            }
            let before = Instant::now();
            let failed = matches!(ending, Ending::Finished(Update::Failed(_)));
            let cancelled = matches!(ending, Ending::Cancelled | Ending::RestartFailed);
            match ending {
                Ending::Finished(update) => {
                    send.send(update).unwrap();
                    app.tick();
                }
                Ending::SkipCleanup => {
                    app.activate_preview_shortcut(PreviewBadge::SkipCleanup as isize)
                }
                Ending::Cancelled => app.cancel_recording("test"),
                Ending::RestartFailed => {
                    app.restart_failed(&io::Error::other("Spawn failed."));
                    assert!(app.recording.is_none());
                    assert!(pill_text().contains("Could not restart DFlow. Spawn failed."));
                }
            }
            if failed {
                let until = app.status_until.unwrap();
                assert!(until >= before + FAILURE_NOTICE_TIME);
                assert!(until <= Instant::now() + FAILURE_NOTICE_TIME);
                if let Some(text) = expected_history {
                    assert_eq!(writes.try_recv().unwrap().text, text);
                    assert_eq!(app.last_transcript.as_deref(), Some(text));
                    assert!(
                        pill_text().contains("Partial transcript copied and saved to history.")
                    );
                    app.copy_feedback(CopyOrigin::Partial(0), ClipboardFeedback::Failed);
                    assert!(pill_text().contains("Partial transcript copied"));
                    feedback.send(ClipboardFeedback::Failed).unwrap();
                    app.tick();
                    assert!(pill_text().contains("Connection failed."));
                    assert!(pill_text().contains(
                        "Could not copy the partial transcript. It is in history and the tray menu."
                    ));
                } else {
                    assert!(writes.try_recv().is_err());
                }
            } else if cancelled {
                assert!(writes.try_recv().is_err());
            } else {
                assert_eq!(writes.try_recv().unwrap().text, expected_history.unwrap());
            }
            assert!(
                app.history
                    .finish()
                    .into_iter()
                    .all(|(_, result)| result.is_ok())
            );
            let history = root.join("history");
            if let Some(text) = expected_history {
                let files = std::fs::read_dir(history)
                    .unwrap()
                    .collect::<Result<Vec<_>, _>>()
                    .unwrap();
                assert_eq!(files.len(), 1);
                assert_eq!(std::fs::read_to_string(files[0].path()).unwrap(), text);
            } else {
                assert!(!history.exists());
            }
            assert!(!root.join("unused").exists());
        }
    }
}
