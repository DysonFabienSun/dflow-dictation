use crate::{
    overlay::*,
    paint::{BarFont, Style},
    ruler::{self, LevelHistory, Sweep, Transition},
    settings,
};
use dflow::{
    audio::{Kept, Session, Unfinished, Update},
    clipboard::{Clipboard, ClipboardFeedback},
    config::{Config, Settings},
    history::{History, Operation},
    hotkey::Hotkey,
    locale::{APP_NAME, Locale},
    log,
    transcript::{end_with_period, remove_fillers},
    update::{UpdateService, Version},
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    io,
    path::{Path, PathBuf},
    process::Command,
    ptr::{null, null_mut},
    rc::Rc,
    sync::mpsc::{self, TryRecvError},
    time::{Duration, Instant},
};
use unicode_width::UnicodeWidthStr;
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::{
        LibraryLoader::GetModuleHandleW,
        Threading::{CreateMutexW, GetCurrentThreadId},
    },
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
const MENU_CLOSED: u32 = WM_APP + 11;
const MENU_COMMAND: u32 = WM_APP + 12;
const RELEASE_MENU: u32 = WM_APP + 13;
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
const TRANSCRIPTION_STALL: Duration = Duration::from_secs(5);
const CANCEL_WINDOW: Duration = Duration::from_millis(1250);
/// How long an interrupted dictation can still be restored.
const RESTORE_WINDOW: Duration = Duration::from_secs(60 * 60);
const TICK_MS: u32 = 30;
const SHORT_NOTICE_TIME: Duration = Duration::from_secs(2);
const TIMER: usize = 1;
const SETTINGS: u32 = 1;
const CANCEL: u32 = 2;
const COPY: u32 = 3;
const EXIT: u32 = 4;
const RESTART: u32 = 6;
const MOVE_PREVIEW: u32 = 7;
const DICTIONARY: u32 = 8;

thread_local! {
    // Windows can run a second message pump inside a Settings control
    // (for example, the standard Edit menu). Lend it the outer loop's
    // single owner only for the duration of native dispatch.
    static NATIVE_DISPATCH: Cell<Option<NativeDispatch>> = const { Cell::new(None) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}

struct NativeDispatch {
    app: Box<App>,
    tray_requested: bool,
}

/// The form and the tray share one set of native registrations. A replacement
/// is reserved before writing the file but cannot stop the current recording.
#[derive(Default)]
pub(super) struct Shortcuts {
    pub active: Cell<Option<Binding>>,
    pub reserved: Cell<Option<Binding>>,
}

impl Shortcuts {
    pub fn activate_reserved(&self, hwnd: HWND) {
        if let Some(next) = self.reserved.take()
            && let Some(old) = self.active.replace(Some(next))
        {
            unsafe { UnregisterHotKey(hwnd, old.id) };
        }
    }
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
    remove_fillers: bool,
    // Progress and stop timing follow recognition, even when every word is hidden.
    source: String,
    filtered: Option<String>,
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
    badge: PreviewBadge,
}

impl DictationHold {
    fn shown(&self) -> bool {
        self.started_at.elapsed() >= HOLD_SHOWN
    }
}

enum CopyOrigin {
    Manual,
    Final(u64),
    Partial(u64),
}

impl Recording {
    fn new(session: Session, started_at: Instant) -> Self {
        Self {
            session,
            started_at,
            can_stop: false,
            listening: false,
            quiet: false,
            reconnecting: false,
            phase: Phase::Recording,
            end_period: false,
            remove_fillers: true,
            source: String::new(),
            filtered: None,
            restored: false,
        }
    }

    fn revise(&mut self, source: String) {
        self.filtered = self.remove_fillers.then(|| remove_fillers(&source));
        self.source = source;
    }

    fn transcript(&self) -> &str {
        self.filtered.as_deref().unwrap_or(&self.source)
    }

    fn final_text(&self) -> String {
        if self.end_period {
            end_with_period(self.transcript())
        } else {
            self.transcript().to_owned()
        }
    }

    fn update_cancel_window(&mut self, now: Instant) -> bool {
        if matches!(self.phase, Phase::Transcribing(last) if now.saturating_duration_since(last) >= TRANSCRIPTION_STALL)
        {
            self.phase = Phase::Stalled;
            return true;
        }
        if self.phase == Phase::Recording
            && !self.can_stop
            && (self.has_source()
                || now.saturating_duration_since(self.started_at) >= CANCEL_WINDOW)
        {
            self.can_stop = true;
            return true;
        }
        false
    }

    fn finish_requested(&mut self, now: Instant) -> bool {
        if !self.has_source()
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

    fn has_source(&self) -> bool {
        !self.source.trim().is_empty()
    }

    fn preview_badge(&self) -> Option<PreviewBadge> {
        Some(match self.phase {
            Phase::Transcribing(_) => return None,
            Phase::Recording if self.can_stop => PreviewBadge::Stop,
            Phase::Recording => PreviewBadge::Cancel,
            Phase::Stalled => PreviewBadge::HoldCancel,
        })
    }

    fn bar_content(&self, locale: Locale, hold: Option<DictationHold>) -> PreviewContent {
        let state = match self.phase {
            Phase::Transcribing(_) => BarState::Transcribing,
            Phase::Stalled => BarState::Stalled,
            Phase::Recording if self.reconnecting => BarState::Reconnecting,
            Phase::Recording if self.restored => BarState::Restored,
            Phase::Recording if self.quiet => BarState::Quiet,
            Phase::Recording if !self.listening && !self.has_source() => BarState::Starting,
            Phase::Recording if !self.can_stop => BarState::ListeningEarly,
            Phase::Recording => BarState::Listening,
        };
        let hint = self.transcript().trim().is_empty();
        let text = if hint {
            state.hint(locale).into()
        } else if self.phase.transcribing() {
            self.final_text()
        } else {
            self.transcript().to_owned()
        };
        // The pressed button stays as it was until the press ends.
        let badge = hold.map(|hold| hold.badge).or_else(|| self.preview_badge());
        PreviewContent {
            state: if hold.is_some_and(|hold| hold.shown()) {
                BarState::Holding
            } else {
                state
            },
            text,
            hint,
            system: if hint {
                SystemText::All
            } else {
                SystemText::None
            },
            badge,
        }
    }
}

/// A modeless popup outlives TrackPopupMenu. Windows identifies both its
/// dismissal and its command by HMENU when MNS_NOTIFYBYPOS is set.
struct TrayMenu {
    handle: HMENU,
    recording: Option<u64>,
    obsolete: bool,
    closed: bool,
    reopen: bool,
}

impl Drop for TrayMenu {
    fn drop(&mut self) {
        unsafe { DestroyMenu(self.handle) };
    }
}

// A modeless popup inherits the hidden owner's non-topmost band. Raise
// just this popup above the recording bar, leaving other dialogs alone.
unsafe extern "system" fn raise_popup(hwnd: HWND, handle: LPARAM) -> i32 {
    let mut info = MENUBARINFO {
        cbSize: size_of::<MENUBARINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMenuBarInfo(hwnd, OBJID_CLIENT, 0, &mut info) } != 0
        && info.hMenu == handle as HMENU
    {
        unsafe {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER,
            );
        }
        return 0;
    }
    1
}

struct App {
    settings: Option<settings::Window>,
    menu: Option<TrayMenu>,
    dictionary: Option<mpsc::Receiver<Result<Settings, String>>>,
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
    preview_anchor: Option<(f64, f64)>,
    preview_drag: Option<PreviewDrag>,
    preview_monitor: Option<HMONITOR>,
    preview_content: Option<PreviewContent>,
    level_history: LevelHistory,
    reduce_motion: bool,
    /// The light on the marks, while DFlow is working.
    sweep: Cell<Option<Sweep>>,
    transition: RefCell<Transition>,
    move_preview: bool,
    icon: NOTIFYICONDATAW,
    path: PathBuf,
    history: History,
    history_pending: usize,
    shortcuts: Rc<Shortcuts>,
    reload_settings: bool,
    recording: Option<Recording>,
    hold: Option<DictationHold>,
    last_transcript: Option<String>,
    recording_id: u64,
    completed_preview: Option<BarState>,
    status_until: Option<Instant>,
    error_duration: Duration,
    partial_error: Option<String>,
    clipboard: Clipboard,
    updates: UpdateService,
    update_hover: UpdateHover,
    copies_pending: VecDeque<CopyOrigin>,
    timer: bool,
    /// Foreground window at the last tick; a change re-raises the overlay.
    foreground: HWND,
}

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

pub(super) fn open_release(owner: HWND, version: Version) {
    unsafe {
        ShellExecuteW(
            owner,
            null(),
            wide(&version.release_url()).as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        );
    }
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
        preview_anchor: config.tray_preview_anchor(),
        preview_drag: None,
        preview_monitor: None,
        preview_content: None,
        level_history: LevelHistory::default(),
        reduce_motion: config.tray_reduce_motion().unwrap_or(false),
        sweep: Cell::new(None),
        transition: RefCell::default(),
        move_preview: false,
        path: config.path.clone(),
        history: History::new(history_directory(&config.path).unwrap_or_default()),
        history_pending: 0,
        shortcuts: Rc::default(),
        reload_settings: false,
        recording: None,
        hold: None,
        last_transcript: None,
        recording_id: 0,
        completed_preview: None,
        status_until: None,
        error_duration: FAILURE_NOTICE_TIME,
        partial_error: None,
        clipboard: Clipboard::new(),
        updates: UpdateService::new(
            config.path.clone(),
            locale,
            config.tray_check_updates() == Ok(true),
        ),
        update_hover: UpdateHover::default(),
        copies_pending: VecDeque::new(),
        settings: None,
        menu: None,
        dictionary: None,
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
        Ok(binding) => app.shortcuts.active.set(Some(binding)),
        Err(error) => app.error_notice_for(&error, SHORT_NOTICE_TIME),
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
        match settings::ask_consent(
            hwnd,
            config.settings.proxy.clone(),
            locale,
            crate::dialog_ui::Theme::Graphite,
        ) {
            Ok(Some((enabled, proxy))) => {
                let mut choice = config.settings.clone();
                choice.cloud_dictation = Some(enabled);
                choice.proxy = proxy;
                match config.save(choice) {
                    Ok(()) if enabled => {
                        if settings::wizard(
                            hwnd,
                            &config.path,
                            app.shortcuts.clone(),
                            locale,
                            &app.updates,
                        ) {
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
        app.reduce_motion = config.tray_reduce_motion().unwrap_or(false);
    }
    if let Some(error) = config.error.as_deref() {
        app.error_notice_for(error, SHORT_NOTICE_TIME);
    } else if config.settings.cloud_dictation == Some(true)
        && let Some(binding) = app.shortcuts.active.get()
    {
        match config.tray_launch_preview() {
            Ok(true) => app.show_launch_preview(binding.hotkey),
            Ok(false) => {}
            Err(error) => app.error_notice_for(&error, SHORT_NOTICE_TIME),
        }
    }
    app.sync_timer();

    let mut app = Box::new(app);
    let mut msg = MSG::default();
    loop {
        match unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } {
            -1 => return Err(last_error()),
            0 => break,
            _ => {}
        }
        let restart;
        (app, restart) = app.dispatch(&mut msg);
        if restart {
            app.settings.take();
            app.shortcuts.activate_reserved(hwnd);
            let error = match std::env::current_exe() {
                Ok(exe) => {
                    let binding = app.shortcuts.active.take();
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
                                app.shortcuts.active.set(
                                    Binding::register(hwnd, binding.hotkey, binding.id, locale)
                                        .ok(),
                                );
                            }
                            error
                        }
                    }
                }
                Err(error) => error,
            };
            app.restart_failed(&error);
        }
        app.sync_timer();
    }
    Ok(())
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY | WM_TIMER | OPEN_MENU => {
            // Normal delivery is consumed by App::dispatch. Only messages
            // dispatched by a nested Windows loop reach this procedure.
            if let Some(mut dispatch) = NATIVE_DISPATCH.take() {
                let app = &mut dispatch.app;
                if hwnd == app.hwnd && !settings::modal_active() {
                    let recording = app.active_recording();
                    match msg {
                        WM_HOTKEY => app.hotkey(wp),
                        WM_TIMER if wp == TIMER => app.tick(),
                        OPEN_MENU => dispatch.tray_requested = true,
                        _ => {}
                    }
                    app.sync_timer();
                    // Let outer dispatch apply registration and control changes
                    // on a session boundary before accepting more input.
                    if dispatch.tray_requested || recording != app.active_recording() {
                        unsafe {
                            EndMenu();
                        }
                    }
                }
                NATIVE_DISPATCH.set(Some(dispatch));
            }
            0
        }
        WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            0
        }
        WM_UNINITMENUPOPUP => {
            unsafe { PostMessageW(hwnd, MENU_CLOSED, wp, 0) };
            0
        }
        WM_MENUCOMMAND => {
            // Sent directly instead of posted to the outer loop.
            unsafe { PostMessageW(hwnd, MENU_COMMAND, wp, lp) };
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
                if !settings::activate_modal() {
                    unsafe {
                        PostMessageW(hwnd, OPEN_MENU, 0, 0);
                    }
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
    fn hotkey(&mut self, id: WPARAM) {
        if self
            .shortcuts
            .active
            .get()
            .is_some_and(|binding| id == binding.id as usize)
            && (self.recording.is_some()
                || !self
                    .settings
                    .as_ref()
                    .is_some_and(settings::Window::testing))
        {
            self.dictation_key_pressed();
        }
    }

    fn dispatch(mut self: Box<Self>, msg: &mut MSG) -> (Box<Self>, bool) {
        if msg.hwnd == self.hwnd {
            if self.handle_preview_drag(msg) {
                return (self, false);
            }
            match msg.message {
                WM_HOTKEY => self.hotkey(msg.wParam),
                PREVIEW_HOLD if msg.lParam as HWND == self.preview_shortcut => {
                    self.begin_button_hold();
                }
                PREVIEW_ACTION
                    if msg.lParam as HWND == self.preview_shortcut
                        || msg.lParam as HWND == self.copy_shortcut
                        || msg.lParam as HWND == self.restore_shortcut =>
                {
                    self.activate_preview_shortcut(msg.wParam as isize);
                }
                PREVIEW_UPDATE if msg.lParam as HWND == self.pill => self.activate_update(),
                WM_TIMER if msg.wParam == TIMER => {
                    self.tick();
                    // A dictionary dialog must only start from the outer loop.
                    self.poll_dictionary();
                }
                OPEN_MENU => self.open_menu(),
                MENU_CLOSED => self.menu_closed(msg.wParam as HMENU),
                RELEASE_MENU => self.release_menu(msg.wParam as HMENU),
                id @ (WM_MENUCOMMAND | MENU_COMMAND | RESTART_APP) => {
                    if id == RESTART_APP
                        || self.menu_command(msg.lParam as HMENU, msg.wParam as u32)
                    {
                        return (self, true);
                    }
                }
                RESTORE_ICON => {
                    self.dismiss_menu();
                    self.add_icon();
                }
                _ => unsafe {
                    TranslateMessage(msg);
                    DispatchMessageW(msg);
                },
            }
        } else {
            let dialog = self.settings.as_ref().map(settings::Window::hwnd);
            // No borrow of App or Window crosses native dispatch. A callback
            // takes the box out before doing any work, so further reentry
            // cannot borrow it or consume the same gesture twice.
            NATIVE_DISPATCH.set(Some(NativeDispatch {
                app: self,
                tray_requested: false,
            }));
            if !dialog.is_some_and(|hwnd| unsafe { IsDialogMessageW(hwnd, msg) != 0 }) {
                unsafe {
                    TranslateMessage(msg);
                    DispatchMessageW(msg);
                }
            }
            let dispatch = NATIVE_DISPATCH.take().unwrap();
            self = dispatch.app;
            if dispatch.tray_requested {
                self.open_menu();
            }
        }
        let restart = self.sync_settings();
        (self, restart)
    }

    fn sync_settings(&mut self) -> bool {
        let mut restart = false;
        if let Some(window) = &self.settings {
            window.sync_recording(self.recording.as_ref().map(|r| &r.session));
            if window.hwnd().is_null() {
                restart = window.restart();
                self.settings.take();
                self.reload_settings = true;
            }
        }
        if self.recording.is_none() && self.reload_settings {
            self.reload_settings = false;
            self.shortcuts.activate_reserved(self.hwnd);
            self.reduce_motion = Config::load_for(self.path.clone(), Some(self.locale))
                .tray_reduce_motion()
                .unwrap_or(false);
            if let Some(content) = &self.preview_content {
                self.update_ruler(content, Instant::now());
            }
            self.set_tooltip();
            unsafe {
                Shell_NotifyIconW(NIM_MODIFY, &self.icon);
            }
        }
        restart
    }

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
        let label = if let Some(binding) = self.shortcuts.active.get() {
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
        if self.recording.is_none() {
            self.toggle(now);
            return;
        }
        if let Some(hold) = self.hold {
            // MOD_NOREPEAT means another hotkey message follows a release.
            if matches!(hold.input, HoldInput::Hotkey(_)) {
                self.finish_hold(hold, now);
            }
            return;
        }
        let Some(binding) = self.shortcuts.active.get() else {
            return;
        };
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
        if self.hold.is_none()
            && let Some(badge) = self
                .recording
                .as_ref()
                .filter(|r| r.phase.holdable())
                .and_then(Recording::preview_badge)
        {
            self.hold = Some(DictationHold {
                started_at: now,
                input,
                badge,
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
            self.dictionary = None;
            self.recording_id += 1;
            self.level_history = LevelHistory::default();
            self.recording = Some(Recording::new(
                Session::start_from_config(self.path.clone(), self.locale),
                at,
            ));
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
            BarState::StartupTip,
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
            BarState::MovePreview,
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

    fn activate_update(&self) {
        if let Some(version) = displayed_update(self.pill)
            && self.updates.notice() == Some(version)
            && let Some(content) = self
                .preview_content
                .as_ref()
                .filter(|content| allows_update(content))
        {
            self.updates.dismiss_notice(version);
            self.update_ruler(content, Instant::now());
            open_release(self.hwnd, version);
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
            self.save_history(recording.transcript());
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
        let hold_appears = self.hold.is_some_and(|hold| hold.shown())
            && self
                .preview_content
                .as_ref()
                .is_some_and(|content| content.state != BarState::Holding);
        let mut redraw = hold_appears || self.collect_waiting() && self.recording.is_some();
        while let Some(recording) = &mut self.recording {
            match recording.session.updates.try_recv() {
                Ok(Update::RecordingOptions {
                    end_period,
                    remove_fillers,
                }) => {
                    recording.end_period = end_period;
                    recording.remove_fillers = remove_fillers;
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
                    if recording.source != text {
                        if recording.phase.transcribing() {
                            self.hold = None;
                            recording.phase = Phase::Transcribing(now);
                        }
                        recording.revise(text);
                        redraw = true;
                    }
                }
                Ok(Update::Done) => self.finish_recording(),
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
        let holding_update = self.update_hover.poll(update_hover(self.pill), now);
        if !holding_update
            && !self.preview_drag.as_ref().is_some_and(|drag| drag.moved)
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
        let now = Instant::now();
        if let Some(recording) = &self.recording
            && recording.phase == Phase::Recording
        {
            let clock = |level: &LevelHistory| level.elapsed().map(|time| ruler::clock(time).len());
            let before = clock(&self.level_history);
            self.level_history.push(now, recording.session.level());
            // Another digit moves the buttons beside the clock.
            if clock(&self.level_history) != before {
                self.recording_status();
            }
        }
        if let Some(content) = &self.preview_content {
            self.update_ruler(content, now);
        }
        self.keep_overlay_on_top();
    }

    /// Other topmost windows (the taskbar, the Alt+Tab switcher, an always-on-top
    /// app) can end up above the overlay when focus moves. Re-raise it once per
    /// foreground change rather than every tick so it does not fight the shell.
    fn keep_overlay_on_top(&mut self) {
        let foreground = unsafe { GetForegroundWindow() };
        if self.menu.is_some() || foreground == self.foreground {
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

    /// The time beside the state, while a recording is on show.
    fn clock(&self, state: BarState) -> Option<String> {
        let elapsed = self.level_history.elapsed().filter(|_| state.timed())?;
        Some(ruler::clock(elapsed))
    }

    fn update_ruler(&self, content: &PreviewContent, now: Instant) {
        if self.pill.is_null() {
            return;
        }
        let state = content.state;
        let pulse = match self.status_until {
            Some(until) if state == BarState::Copied => {
                let left = until.saturating_duration_since(now);
                copied_pulse(COMPLETED_PREVIEW_TIME.saturating_sub(left))
            }
            _ => 0.0,
        };
        let buttons = [self.copy_shortcut, self.restore_shortcut];
        set_pulse(self.pill, &buttons, pulse);
        if state == BarState::Notice {
            return;
        }
        let restored = self
            .recording
            .as_ref()
            .is_some_and(|recording| recording.restored && recording.phase == Phase::Recording);
        let Some(bar) = window_bounds(self.pill) else {
            return;
        };
        let dpi = (unsafe { GetWindowLongPtrW(self.pill, GWLP_USERDATA) } as i32)
            .abs()
            .max(96);
        let button = self.preview_shortcut;
        let right = window_bounds(button)
            .filter(|_| unsafe { IsWindowVisible(button) } != 0)
            .map_or(bar.right - scale_preview(1, dpi), |button| button.left)
            - bar.left;
        let count = mark_count(right, dpi);
        let progress = if state == BarState::Holding {
            self.hold.map_or(0.0, |hold| {
                let held = now.saturating_duration_since(hold.started_at + HOLD_SHOWN);
                held.as_secs_f32() / (ABORT_HOLD - HOLD_SHOWN).as_secs_f32()
            })
        } else if let Some(duration) = state.countdown() {
            let duration = if state == BarState::Error {
                self.error_duration
            } else {
                duration
            };
            self.status_until.map_or(1.0, |until| {
                until.saturating_duration_since(now).as_secs_f32() / duration.as_secs_f32()
            })
        } else if state.sweeps() {
            let sweep = self.sweep.get().unwrap_or(Sweep::start(now));
            let sweep = sweep.advance(now, count);
            self.sweep.set(Some(sweep));
            sweep.center()
        } else {
            0.0
        };
        if !state.sweeps() {
            self.sweep.set(None);
        }
        let mut row = ruler::marks(
            count,
            state,
            &self.level_history,
            now,
            restored,
            progress,
            self.reduce_motion,
        );
        let mut particles = Vec::new();
        let mut glow = 0.0;
        if state.hears() {
            // The newest sound is beside the light.
            row.reverse();
            if !self.reduce_motion {
                particles = ruler::emit(&self.level_history, now, &mut row);
            }
        }
        if state.recording() && !self.reduce_motion {
            glow = self.level_history.at(now);
        }
        if !self.reduce_motion {
            let shown = || current_marks(self.pill);
            row = self.transition.borrow_mut().ease(state, now, shown, row);
        }
        let positioned =
            |hwnd| window_bounds(hwnd).filter(|_| unsafe { IsWindowVisible(hwnd) } != 0);
        let clock = self.clock(state);
        let restore = positioned(self.restore_shortcut);
        let limit =
            positioned(self.copy_shortcut).map_or(bar.right, |button| button.left) - bar.left;
        let dc = unsafe { GetDC(self.pill) };
        let title = state_cell_width(dc, state, self.locale, dpi, clock.as_deref());
        let free = (
            restore.map_or(title, |button| button.right - bar.left),
            limit,
        );
        let update = if allows_update(content) {
            let title_end =
                title + scale_preview(1, dpi) - scale_preview(PREVIEW_SIDE_PADDING, dpi);
            let limit = restore.map_or(limit, |button| limit.min(button.left - bar.left));
            self.updates
                .notice()
                .and_then(|version| update_bubble(dc, dpi, self.locale, version, title_end, limit))
        } else {
            None
        };
        unsafe { ReleaseDC(self.pill, dc) };
        // The colon blinks once a second while recording.
        let blinks = state.recording() && !self.reduce_motion;
        let lit = !blinks
            || self
                .level_history
                .elapsed()
                .is_none_or(|time| time.subsec_millis() < 500);
        set_ruler(
            self.pill,
            Ruler {
                right,
                free,
                marks: row,
                particles,
                glow,
                clock: clock.map(|clock| (clock, lit)),
                update,
            },
        );
    }

    fn finish_recording(&mut self) {
        let Some(recording) = self.recording.take() else {
            return;
        };
        self.hold = None;
        if recording.restored {
            self.previous = None;
        }
        let transcript = recording.final_text();
        drop(recording);
        if transcript.trim().is_empty() {
            self.notice_for(
                self.locale.text("No speech detected.", "未检测到语音"),
                Duration::from_secs(1),
            );
            return;
        }
        // The bar keeps its working state until the text is on the clipboard.
        let state = BarState::Transcribing;
        self.completed_preview = Some(state);
        self.show_bar(PreviewContent {
            state,
            hint: false,
            system: SystemText::None,
            text: transcript.clone(),
            badge: Some(PreviewBadge::Copied),
        });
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
        if self.recording.is_some() {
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
                self.dictation_error(&format!("{error}\n{hint}"));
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
                let state = if copied {
                    BarState::Copied
                } else {
                    BarState::CopyFailed
                };
                self.completed_preview = Some(state);
                self.status_until = Some(Instant::now() + COMPLETED_PREVIEW_TIME);
                if let Some(mut content) = self.preview_content.take() {
                    content.state = state;
                    content.badge = Some(badge);

                    self.show_bar(content);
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
            recording.filter(|recording| !recording.transcript().trim().is_empty())
        {
            let hint = self.locale.text(
                "Partial transcript copied and saved to history.",
                "部分听写结果已复制并保存到历史记录",
            );
            self.partial_error = Some(error.into());
            self.dictation_error(format!("{error}\n{hint}\n{restore_hint}").trim_end());
            let transcript = recording.final_text();
            self.save_history(&transcript);
            self.last_transcript = Some(transcript);
            self.copy_last_transcript(CopyOrigin::Partial(self.recording_id));
        } else {
            self.dictation_error(format!("{error}\n{restore_hint}").trim_end());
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

    fn active_recording(&self) -> Option<u64> {
        self.recording.as_ref().map(|_| self.recording_id)
    }

    fn can_open_dictionary(&self) -> bool {
        self.recording.is_none()
            && !self
                .settings
                .as_ref()
                .is_some_and(settings::Window::testing)
    }

    fn open_menu(&mut self) {
        if let Some(menu) = &mut self.menu {
            // Explorer can report a single click twice. Only queue a reopen
            // when the previous popup has already gone away.
            menu.reopen |= menu.closed || menu.obsolete;
            return;
        }
        // A fresh tray interaction supersedes a pending dictionary open.
        self.dictionary = None;
        let handle = unsafe { CreatePopupMenu() };
        if handle.is_null() {
            return;
        }
        let menu = TrayMenu {
            handle,
            recording: self.active_recording(),
            obsolete: false,
            closed: false,
            reopen: false,
        };
        let info = MENUINFO {
            cbSize: size_of::<MENUINFO>() as u32,
            fMask: MIM_STYLE,
            dwStyle: MNS_MODELESS | MNS_NOTIFYBYPOS,
            ..Default::default()
        };
        if unsafe { SetMenuInfo(handle, &info) } == 0 {
            return;
        }
        for (id, label, enabled) in [
            (
                COPY,
                self.locale.text("Copy last transcript", "复制上次听写结果"),
                self.last_transcript.is_some() && self.copies_pending.is_empty(),
            ),
            (
                CANCEL,
                self.locale.text("Cancel recording", "取消录音"),
                self.recording.is_some(),
            ),
            (0, "", false),
            (SETTINGS, self.locale.text("Settings", "设置"), true),
            (
                MOVE_PREVIEW,
                self.locale.text("Move preview", "移动预览条"),
                self.recording.is_none(),
            ),
            (
                DICTIONARY,
                settings::dictionary_label(self.locale),
                self.can_open_dictionary(),
            ),
            (0, "", false),
            (
                RESTART,
                self.locale.text("Restart DFlow", "重启 DFlow"),
                true,
            ),
            (EXIT, self.locale.text("Exit", "退出"), true),
        ] {
            let added = unsafe {
                if id == 0 {
                    AppendMenuW(handle, MF_SEPARATOR, 0, null())
                } else {
                    AppendMenuW(
                        handle,
                        MF_STRING | if enabled { 0 } else { MF_GRAYED },
                        id as usize,
                        wide(label).as_ptr(),
                    )
                }
            };
            if added == 0 {
                return;
            }
        }
        let mut cursor = POINT::default();
        unsafe {
            GetCursorPos(&mut cursor);
            SetForegroundWindow(self.hwnd);
            if TrackPopupMenu(
                handle,
                TPM_RIGHTBUTTON,
                cursor.x,
                cursor.y,
                0,
                self.hwnd,
                null(),
            ) != 0
            {
                self.menu = Some(menu);
                EnumThreadWindows(GetCurrentThreadId(), Some(raise_popup), handle as LPARAM);
            }
        }
    }

    fn dismiss_menu(&mut self) {
        if let Some(menu) = &mut self.menu {
            if !menu.closed && !menu.obsolete {
                unsafe { EndMenu() };
            }
            menu.obsolete = true;
        }
    }

    fn menu_closed(&mut self, handle: HMENU) {
        if let Some(menu) = &mut self.menu
            && menu.handle == handle
            && !menu.closed
        {
            menu.closed = true;
            // WM_UNINITMENUPOPUP is sent before Windows posts WM_MENUCOMMAND.
            // Give the command one queue turn to consume the handle. Escape
            // and outside clicks have no command, so release it then.
            if unsafe { PostMessageW(self.hwnd, RELEASE_MENU, handle as WPARAM, 0) } == 0 {
                self.release_menu(handle);
            }
        }
    }

    fn release_menu(&mut self, handle: HMENU) {
        if let Some(menu) = self
            .menu
            .take_if(|menu| menu.handle == handle && menu.closed)
        {
            let reopen = menu.reopen;
            drop(menu);
            if reopen {
                self.open_menu();
            }
        }
    }

    fn menu_command(&mut self, handle: HMENU, index: u32) -> bool {
        let Some(menu) = &self.menu else { return false };
        if menu.handle != handle
            || !menu.closed
            || menu.obsolete
            || menu.recording != self.active_recording()
            || unsafe { GetMenuState(handle, index, MF_BYPOSITION) }
                & (MF_GRAYED | MF_DISABLED | MF_SEPARATOR)
                != 0
        {
            return false;
        }
        let command = unsafe { GetMenuItemID(handle, index as i32) };
        self.menu.take();
        match command {
            SETTINGS | DICTIONARY if command == SETTINGS || self.can_open_dictionary() => {
                if self.recording.is_none()
                    && (self.move_preview
                        || !self.preview_shortcut.is_null()
                            && unsafe {
                                GetWindowLongPtrW(self.preview_shortcut, GWLP_USERDATA)
                                    == PreviewBadge::Dismiss as isize
                                    && IsWindowVisible(self.preview_shortcut) != 0
                            })
                {
                    self.hide();
                }
                if command == DICTIONARY {
                    let (send, receive) = mpsc::channel();
                    self.dictionary = Some(receive);
                    let path = self.path.clone();
                    let locale = self.locale;
                    std::thread::spawn(move || {
                        let _ = send.send(settings::saved_dictionary_settings(path, locale));
                    });
                    return false;
                }
                if let Some(window) = &self.settings {
                    window.activate();
                } else {
                    match settings::Window::open(
                        self.hwnd,
                        &self.path,
                        self.shortcuts.clone(),
                        self.locale,
                        &self.updates,
                    ) {
                        Ok(window) => self.settings = Some(window),
                        Err(error) => {
                            let hint = self.locale.text("Could not open settings.", "无法打开设置");
                            self.settings_error(&format!("{hint} {error}"));
                        }
                    }
                }
            }
            MOVE_PREVIEW if self.recording.is_none() => self.show_move_preview(),
            CANCEL if self.recording.is_some() => self.cancel_recording("tray menu"),
            COPY if self.copies_pending.is_empty() => self.copy_last_transcript(CopyOrigin::Manual),
            RESTART => return true,
            EXIT => unsafe {
                PostQuitMessage(0);
            },
            _ => {}
        }
        false
    }

    fn poll_dictionary(&mut self) {
        let Some(pending) = &self.dictionary else {
            return;
        };
        let result = match pending.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(self
                .locale
                .text(
                    "Could not read settings. Try opening the Voice Dictionary again.",
                    "无法读取设置，请重新打开听写词典",
                )
                .into()),
            Ok(result) => result,
        };
        self.dictionary = None;
        if self.can_open_dictionary()
            && let Err(error) = result.and_then(|settings| {
                settings::open_dictionary(self.hwnd, self.path.clone(), settings, self.locale)
            })
        {
            self.error_notice(&error);
        }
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
        if self
            .menu
            .as_ref()
            .is_some_and(|menu| menu.recording != self.active_recording())
        {
            self.dismiss_menu();
        }
        let needed = self.dictionary.is_some()
            || self.recording.is_some()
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
        let width = (pill.right - pill.left).min(work.right - work.left);
        let height = pill.bottom - pill.top;
        let (left, top) = place_bar(work, width, height, Some(anchor), dpi as i32);
        place_preview_window(self.pill, left, top, width, height, self.menu.is_none());
        for (hwnd, bounds) in shortcuts.into_iter().zip(buttons) {
            if let Some(bounds) = bounds {
                place_preview_window(
                    hwnd,
                    bounds.left + left - pill.left,
                    bounds.top + top - pill.top,
                    bounds.right - bounds.left,
                    bounds.bottom - bounds.top,
                    self.menu.is_none(),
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
        let now = Instant::now();
        let expired =
            !self.update_hover.holds(now) && self.status_until.is_some_and(|until| until <= now);
        if self.save_preview_anchor() && expired {
            self.hide();
        }
    }

    fn save_preview_anchor(&mut self) -> bool {
        let result = if let Some(window) = &self.settings {
            window.save_preview_anchor(self.preview_anchor)
        } else {
            let mut config = Config::load_for(self.path.clone(), Some(self.locale));
            config
                .save_preview_anchor(self.preview_anchor)
                .map_err(|error| error.restart_message(&config))
        };
        if let Err(error) = result {
            self.settings_error(&error);
            return false;
        }
        true
    }

    fn indicator(&mut self, text: &str, state: BarState, badge: Option<PreviewBadge>) {
        let system = match state {
            BarState::Notice | BarState::Error | BarState::StartupTip => SystemText::All,
            BarState::MovePreview => SystemText::FirstLine,
            _ => SystemText::None,
        };
        self.show_bar(PreviewContent {
            state,
            hint: false,
            system,
            text: text.to_owned(),
            badge,
        });
    }

    fn show_bar(&mut self, content: PreviewContent) {
        if !allows_update(&content) {
            self.update_hover = UpdateHover::default();
        }
        if content.badge != Some(PreviewBadge::MoveDone)
            && std::mem::take(&mut self.move_preview)
            && !self.preview_drag.as_ref().is_some_and(|drag| drag.moved)
        {
            self.preview_monitor = None;
        }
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
            state,
            hint,
            system,
        } = *content;
        let text = text.as_str();
        let preview = state != BarState::Notice;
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
        let width = (if preview {
            560
        } else if text.lines().any(|line| line.width() > 26) {
            480
        } else {
            224
        }) * dpi
            / 96;
        let width = width.min(work.right - work.left);
        let rendered;
        let mut italic = 0;
        let (text, height) = if preview {
            let content_width = (width - 2 * scale_preview(1 + PREVIEW_SIDE_PADDING, dpi)).max(1);
            // Startup keeps the title in the window text for accessibility.
            let (title, body) = if state == BarState::StartupTip {
                let (title, body) = text.split_once('\n').unwrap_or(("", text));
                (Some(title), body)
            } else {
                (None, text)
            };
            let mut rows = Vec::new();
            for (from_dflow, paragraph) in system.paragraphs(body) {
                let wrapped = self.fit_preview(paragraph, from_dflow, content_width, dpi);
                for row in wrapped.lines() {
                    italic |= u16::from(from_dflow) << rows.len().min(15);
                    rows.push(row.to_owned());
                }
            }
            let wrapped = rows.join("\r\n");
            let height = bar_height(rows.len().max(1) as i32, dpi);
            rendered = if let Some(title) = title {
                format!("{title}\r\n{wrapped}")
            } else {
                wrapped
            };
            (rendered.as_str(), height)
        } else {
            (
                text,
                scale_preview(if text.contains('\n') { 68 } else { 36 }, dpi),
            )
        };
        let (left, top) = place_bar(work, width, height, self.preview_anchor, dpi);
        set_bar_style(self.pill, state, self.locale, hint, italic);
        unsafe {
            SetWindowLongPtrW(
                self.pill,
                GWLP_USERDATA,
                if preview { dpi } else { -dpi } as isize,
            );
        }
        if set_preview_text(self.pill, &wide(text)) {
            unsafe { InvalidateRect(self.pill, null(), 0) };
        }
        place_preview_window(self.pill, left, top, width, height, self.menu.is_none());
        let bar = RECT {
            left,
            top,
            right: left + width,
            bottom: top + height,
        };
        self.layout_bar_buttons(state, badge, bar, dpi);
        self.update_ruler(content, Instant::now());
    }

    fn layout_bar_buttons(
        &self,
        state: BarState,
        main_badge: Option<PreviewBadge>,
        bar: RECT,
        dpi: i32,
    ) {
        let hotkey = self.shortcuts.active.get().map(|binding| binding.hotkey);
        let side_badge = if state == BarState::MovePreview {
            Some(PreviewBadge::MoveReset)
        } else if state != BarState::Notice && self.last_transcript.is_some() {
            Some(PreviewBadge::CopyLast)
        } else {
            None
        };
        let restore_badge = self.can_restore().then_some(PreviewBadge::Restore);
        let dc = unsafe { GetDC(self.pill) };
        if dc.is_null() {
            return;
        }
        let [main_width, side_width, restore_width] =
            [main_badge, side_badge, restore_badge].map(|badge| {
                badge.map_or(0, |badge| {
                    measure_button(dc, badge, &badge.label(hotkey, self.locale), dpi)
                })
            });
        let clock = self.clock(state);
        let restore_offset = state_cell_width(dc, state, self.locale, dpi, clock.as_deref());
        unsafe { ReleaseDC(self.pill, dc) };
        let edge = scale_preview(1, dpi);
        let head = bar.top + edge;
        let foot = bar.bottom - edge - scale_preview(STRIP_HEIGHT, dpi);
        let right = bar.right - edge;
        let restore_left = bar.left + edge + restore_offset;
        // The state and the side buttons share the top strip. The main button
        // sits in the bottom strip, after the voice marks.
        for (hwnd, badge, position) in [
            (
                self.preview_shortcut,
                main_badge,
                (right - main_width, foot, main_width),
            ),
            (
                self.copy_shortcut,
                side_badge,
                (right - side_width, head, side_width),
            ),
            (
                self.restore_shortcut,
                restore_badge,
                (restore_left, head, restore_width),
            ),
        ] {
            if hwnd.is_null() {
                continue;
            }
            if let Some(badge) = badge {
                self.position_preview_shortcut(hwnd, badge, position, dpi);
            } else {
                self.hide_preview_shortcut(hwnd);
            }
        }
    }

    fn position_preview_shortcut(
        &self,
        hwnd: HWND,
        badge: PreviewBadge,
        (left, top, width): (i32, i32, i32),
        dpi: i32,
    ) {
        let hotkey = self.shortcuts.active.get().map(|binding| binding.hotkey);
        let label = wide(&badge.label(hotkey, self.locale));
        let height = scale_preview(STRIP_HEIGHT, dpi);
        unsafe {
            let visible = IsWindowVisible(hwnd) != 0;
            let badge_changed = GetWindowLongPtrW(hwnd, GWLP_USERDATA) != badge as isize;
            if badge_changed || !visible {
                if GetCapture() == hwnd {
                    ReleaseCapture();
                }
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, badge as isize);
            }
            let label_changed = set_preview_text(hwnd, &label);
            if !visible || GetCapture() != hwnd {
                place_preview_window(hwnd, left, top, width, height, self.menu.is_none());
            }
            if badge_changed || label_changed {
                InvalidateRect(hwnd, null(), 0);
            }
        }
    }

    fn recording_status(&mut self) {
        if let Some(recording) = &self.recording {
            self.show_bar(recording.bar_content(self.locale, self.hold));
        }
    }

    fn fit_preview(&self, text: &str, italic: bool, width: i32, dpi: i32) -> String {
        let dc = unsafe { GetDC(self.pill) };
        if dc.is_null() {
            return transcript_preview(text, |line| line.width() as i32 * 14 * dpi / 96 <= width);
        }
        let font = BarFont::new(
            dpi,
            TEXT_SIZE,
            if italic {
                Style::Italic
            } else {
                Style::Regular
            },
        );
        let rendered = transcript_preview(text, |line| font.width(dc, line) <= width);
        unsafe { ReleaseDC(self.pill, dc) };
        rendered
    }

    fn notice(&mut self, text: &str) {
        self.notice_for(text, SHORT_NOTICE_TIME);
    }

    fn notice_for(&mut self, text: &str, duration: Duration) {
        self.completed_preview = None;
        self.indicator(text, BarState::Notice, None);
        self.status_until = Some(Instant::now() + duration);
    }

    fn settings_error(&mut self, text: &str) {
        if self.recording.is_none() {
            self.error_notice(text);
            return;
        }
        // An open/position error must not replace the live bar and its Stop button.
        let mut notice = self.icon;
        notice.uFlags = NIF_INFO;
        notice.dwInfoFlags = NIIF_WARNING;
        for (slot, unit) in notice.szInfo.iter_mut().zip(text.encode_utf16()) {
            *slot = unit;
        }
        notice.szInfo[notice.szInfo.len() - 1] = 0;
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &notice);
        }
    }

    fn error_notice(&mut self, text: &str) {
        self.error_notice_for(text, FAILURE_NOTICE_TIME);
    }

    fn error_notice_for(&mut self, text: &str, duration: Duration) {
        self.completed_preview = None;
        self.error_duration = duration;
        self.status_until = Some(Instant::now() + duration);
        self.indicator(text, BarState::Error, Some(PreviewBadge::ErrorDismiss));
    }

    fn dictation_error(&mut self, text: &str) {
        self.completed_preview = None;
        self.show_bar(PreviewContent {
            state: BarState::DictationFailed,
            hint: false,
            system: SystemText::All,
            text: text.to_owned(),
            badge: Some(PreviewBadge::ErrorDismiss),
        });
        self.status_until = Some(Instant::now() + FAILURE_NOTICE_TIME);
    }

    fn hide(&mut self) {
        self.update_hover = UpdateHover::default();
        self.hold = None;
        self.status_until = None;
        self.completed_preview = None;
        self.preview_monitor = None;
        self.preview_content = None;
        self.transition.get_mut().reset();
        if self.recording.is_none() {
            self.level_history = LevelHistory::default();
        }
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
        self.dismiss_menu();
        self.settings.take();
        self.shortcuts.activate_reserved(self.hwnd);
        self.recording.take();
        unsafe {
            if let Some(binding) = self.shortcuts.active.get() {
                UnregisterHotKey(self.hwnd, binding.id);
            }
            Shell_NotifyIconW(NIM_DELETE, &self.icon);
            DestroyWindow(self.pill);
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
            SetWindowTextW(shortcut, wide("Stop & copy\tCtrl+Shift+/").as_ptr());
            SetWindowPos(
                shortcut,
                null_mut(),
                0,
                0,
                width,
                STRIP_HEIGHT,
                SWP_NOZORDER,
            );
            let screen = GetDC(null_mut());
            let dc = CreateCompatibleDC(screen);
            let bitmap = CreateCompatibleBitmap(screen, width, STRIP_HEIGHT);
            let previous = SelectObject(dc, bitmap);
            SendMessageW(shortcut, WM_PRINTCLIENT, dc as WPARAM, 0);
            SetWindowLongPtrW(shortcut, GWLP_USERDATA, PreviewBadge::Stop as isize);
            SetWindowTextW(shortcut, wide("Stop & copy\tCtrl+Shift+/").as_ptr());
            SendMessageW(shortcut, WM_PRINTCLIENT, dc as WPARAM, 0);
            let background = GetPixel(dc, 0, 0);
            let mut ink =
                (0..width).filter(|&x| (0..STRIP_HEIGHT).any(|y| GetPixel(dc, x, y) != background));
            let first = ink.next().unwrap();
            let last = ink.next_back().unwrap();
            assert!((first + last - width).abs() <= 4);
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
            SetWindowLongPtrW(shortcut, GWLP_USERDATA, -1);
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
                preview_anchor: None,
                preview_drag: None,
                preview_monitor: None,
                preview_content: None,
                level_history: LevelHistory::default(),
                reduce_motion: false,
                sweep: Cell::new(None),
                transition: RefCell::default(),
                move_preview: false,
                icon: NOTIFYICONDATAW::default(),
                path: directory.path().join("config/dflow.toml"),
                updates: UpdateService::new(
                    directory.path().join("config/dflow.toml"),
                    Locale::English,
                    true,
                ),
                history: History::new(directory.path().join("history")),
                history_pending: 0,
                shortcuts: Rc::new(Shortcuts {
                    active: Cell::new(Some(Binding { id: 1, hotkey })),
                    ..Default::default()
                }),
                reload_settings: false,
                recording: None,
                hold: None,
                last_transcript: None,
                recording_id: 0,
                completed_preview: None,
                status_until: None,
                error_duration: FAILURE_NOTICE_TIME,
                partial_error: None,
                clipboard,
                copies_pending: VecDeque::new(),
                settings: None,
                menu: None,
                dictionary: None,
                timer: false,
                foreground: null_mut(),
                update_hover: UpdateHover::default(),
            };
            let launch = Instant::now();
            app.show_launch_preview(hotkey);
            assert!(app.status_until.unwrap() >= launch + LAUNCH_PREVIEW_TIME);
            assert!(app.status_until.unwrap() <= Instant::now() + LAUNCH_PREVIEW_TIME);
            assert_eq!(
                GetWindowLongPtrW(shortcut, GWLP_USERDATA),
                PreviewBadge::Dismiss as isize
            );
            let mut title = [0; 256];
            let length = GetWindowTextW(pill, title.as_mut_ptr(), title.len() as i32);
            assert_eq!(
                String::from_utf16_lossy(&title[..length as usize]),
                "Welcome to DFlow :O\r\nPress Ctrl+Shift+F2 to dictate. Press again to copy your transcript."
            );
            let (lit, count) = ruler_lit(pill);
            assert_eq!(lit, count);
            app.status_until = Some(Instant::now() + Duration::from_secs(2));
            app.tick();
            assert!((1..count / 2).contains(&ruler_lit(pill).0));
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
            assert_eq!(app.preview_content.as_ref().unwrap().state, BarState::Error);
            let (lit, count) = ruler_lit(pill);
            assert!(lit >= count - 1);
            app.error_notice_for("Startup failed.", SHORT_NOTICE_TIME);
            assert!(app.status_until.unwrap() <= Instant::now() + SHORT_NOTICE_TIME);
            let (lit, count) = ruler_lit(pill);
            assert!(lit >= count - 1);
            app.activate_preview_shortcut(PreviewBadge::ErrorDismiss as isize);
            assert_eq!(IsWindowVisible(pill), 0);
            assert_eq!(IsWindowVisible(shortcut), 0);

            assert_eq!(IsWindowVisible(app.copy_shortcut), 0);
            app.last_transcript = Some("Previous transcript.".into());
            let (session, updates) = Session::test_channel();
            app.recording = Some(Recording::new(session, Instant::now()));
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
            assert_eq!(
                app.preview_content.as_ref().unwrap().state,
                BarState::Starting
            );
            updates.send(Update::Live).unwrap();
            updates.send(Update::QuietInput(true)).unwrap();
            app.tick();
            assert_eq!(app.preview_content.as_ref().unwrap().state, BarState::Quiet);
            updates.send(Update::Reconnecting(true)).unwrap();
            app.tick();
            assert_eq!(
                app.preview_content.as_ref().unwrap().state,
                BarState::Reconnecting
            );
            assert_eq!(
                GetWindowLongPtrW(shortcut, GWLP_USERDATA),
                PreviewBadge::Cancel as isize
            );
            app.begin_hold(HoldInput::Button, Instant::now());
            // A tap to stop is too short to show as a hold.
            assert_eq!(
                app.preview_content.as_ref().unwrap().state,
                BarState::Reconnecting
            );
            app.hold.as_mut().unwrap().started_at -= HOLD_SHOWN;
            app.recording_status();
            assert_eq!(
                app.preview_content.as_ref().unwrap().state,
                BarState::Holding
            );
            assert_eq!(
                GetWindowLongPtrW(shortcut, GWLP_USERDATA),
                PreviewBadge::Cancel as isize
            );
            app.hold = None;
            app.recording_status();
            assert_eq!(
                app.preview_content.as_ref().unwrap().state,
                BarState::Reconnecting
            );
            updates.send(Update::Reconnecting(false)).unwrap();
            updates.send(Update::QuietInput(false)).unwrap();
            app.tick();
            assert_eq!(
                app.preview_content.as_ref().unwrap().state,
                BarState::ListeningEarly
            );
            assert_eq!(bounds(pill), initial_body);
            for transcript in ["First words.", "The current transcript."] {
                app.recording.as_mut().unwrap().revise(transcript.into());
                app.recording_status();
                assert_eq!(bounds(pill), initial_body);
                assert_eq!(bounds(app.copy_shortcut), initial_copy);
            }
            let (mut copy, mut stop) = (RECT::default(), RECT::default());
            assert_ne!(GetWindowRect(app.copy_shortcut, &mut copy), 0);
            assert_ne!(GetWindowRect(shortcut, &mut stop), 0);
            let (preview_left, preview_top, preview_right, _) = initial_body;
            assert!(copy.left > preview_left && stop.right < preview_right);
            assert!(copy.top > preview_top && copy.bottom < stop.top);
            assert_eq!(IsWindowVisible(app.copy_shortcut), 1);
            updates.send(Update::Finishing).unwrap();
            app.tick();
            updates.send(Update::Done).unwrap();
            app.tick();
            assert_eq!(app.completed_preview, Some(BarState::Transcribing));
            assert_eq!(
                GetWindowLongPtrW(app.copy_shortcut, GWLP_USERDATA),
                PreviewBadge::CopyLast as isize
            );
            feedback.send(ClipboardFeedback::Copied(1)).unwrap();
            app.tick();
            assert_eq!(app.completed_preview, Some(BarState::Copied));
            let length = GetWindowTextW(shortcut, title.as_mut_ptr(), title.len() as i32);
            assert_eq!(
                String::from_utf16_lossy(&title[..length as usize]),
                "Dismiss"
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

            app.indicator("A short transcript.", BarState::Transcribing, None);
            assert_eq!(IsWindowVisible(shortcut), 0);

            app.locale = Locale::SimplifiedChinese;
            app.show_launch_preview(hotkey);
            let length = GetWindowTextW(pill, title.as_mut_ptr(), title.len() as i32);
            assert_eq!(
                String::from_utf16_lossy(&title[..length as usize]),
                "欢迎使用 DFlow :O\r\n按 Ctrl+Shift+F2 开始听写，再按一次停止并复制"
            );
            let mut widths = Vec::new();
            for dpi in [96, 144] {
                SetWindowLongPtrW(pill, GWLP_USERDATA, dpi as isize);
                let bar = RECT {
                    left: 0,
                    top: 100,
                    right: scale_preview(560, dpi),
                    bottom: 100 + bar_height(1, dpi),
                };
                app.layout_bar_buttons(BarState::Listening, Some(PreviewBadge::Stop), bar, dpi);
                let length = GetWindowTextW(shortcut, title.as_mut_ptr(), title.len() as i32);
                assert_eq!(
                    String::from_utf16_lossy(&title[..length as usize]),
                    "停止并复制\tCtrl+Shift+F2"
                );
                let area = window_bounds(shortcut).unwrap();
                widths.push(area.right - area.left);
            }
            assert!(widths[0] > 0 && widths[1] > widths[0]);
        }
    }

    #[test]
    fn dragging_the_preview_moves_both_buttons_and_saves_only_on_release() {
        let directory = tempfile::tempdir().unwrap();
        let mut app = preview_test_app(directory.path(), Clipboard::test_sink().0);
        app.indicator(
            "Completed transcript.",
            BarState::Copied,
            Some(PreviewBadge::Copied),
        );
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
            preview_anchor: None,
            preview_drag: None,
            preview_monitor: None,
            preview_content: None,
            level_history: LevelHistory::default(),
            reduce_motion: false,
            sweep: Cell::new(None),
            transition: RefCell::default(),
            move_preview: false,
            icon: NOTIFYICONDATAW::default(),
            path: directory.join("config/dflow.toml"),
            updates: UpdateService::new(directory.join("config/dflow.toml"), Locale::English, true),
            history: History::new(directory.join("history")),
            history_pending: 0,
            shortcuts: Rc::default(),
            reload_settings: false,
            recording: None,
            hold: None,
            last_transcript: Some("Completed transcript.".into()),
            recording_id: 1,
            completed_preview: None,
            status_until: None,
            error_duration: FAILURE_NOTICE_TIME,
            partial_error: None,
            clipboard,
            copies_pending: VecDeque::new(),
            settings: None,
            menu: None,
            dictionary: None,
            timer: false,
            foreground: null_mut(),
            update_hover: UpdateHover::default(),
        }
    }

    #[test]
    fn nested_dispatch_ticks_the_preview_and_stops_the_current_recording() {
        // Simulate the two messages a native menu dispatches to the tray
        // owner while normal dispatch is inside a Settings control.
        unsafe extern "system" fn nested(
            hwnd: HWND,
            msg: u32,
            wp: WPARAM,
            lp: LPARAM,
            id: usize,
            owner: usize,
        ) -> LRESULT {
            if msg == WM_APP {
                unsafe {
                    RemoveWindowSubclass(hwnd, Some(nested), id);
                    window_proc(owner as HWND, WM_TIMER, TIMER, 0);
                    window_proc(owner as HWND, WM_HOTKEY, 1, 0);
                }
                return 0;
            }
            unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
        }
        let directory = tempfile::tempdir().unwrap();
        let (clipboard, writes, _feedback) = Clipboard::test_sink();
        let mut app = Box::new(preview_test_app(directory.path(), clipboard));
        let (session, updates) = Session::test_channel();
        app.recording = Some(Recording::new(session, Instant::now()));
        app.shortcuts.active.set(Some(Binding {
            id: 1,
            hotkey: Hotkey {
                modifiers: 0,
                key: 0,
            },
        }));
        updates.send(Update::Transcript("Ready".into())).unwrap();
        assert_ne!(
            unsafe { SetWindowSubclass(app.pill, Some(nested), 1, app.hwnd as usize) },
            0
        );
        let mut message = MSG {
            hwnd: app.pill,
            message: WM_APP,
            ..Default::default()
        };
        let (app, restart) = app.dispatch(&mut message);
        app.shortcuts.active.set(None);
        assert!(!restart && writes.try_recv().is_err());
        let recording = app.recording.as_ref().unwrap();
        assert!(recording.phase.transcribing());
        assert_eq!(recording.transcript(), "Ready");
        assert_eq!(app.preview_content.as_ref().unwrap().text, "Ready");
        assert!(NATIVE_DISPATCH.take().is_none());
    }

    #[test]
    fn tray_commands_are_bound_to_one_popup_and_recording() {
        let directory = tempfile::tempdir().unwrap();
        let (clipboard, writes, _feedback) = Clipboard::test_sink();
        let mut app = preview_test_app(directory.path(), clipboard);
        let handle = unsafe { CreatePopupMenu() };
        assert!(!handle.is_null());
        for id in [CANCEL, COPY, SETTINGS, MOVE_PREVIEW, DICTIONARY] {
            assert_ne!(
                unsafe { AppendMenuW(handle, MF_STRING, id as usize, wide("row").as_ptr()) },
                0
            );
        }
        app.menu = Some(TrayMenu {
            handle,
            recording: Some(1),
            obsolete: false,
            closed: true,
            reopen: false,
        });
        let (session, _updates) = Session::test_channel();
        app.recording = Some(Recording::new(session, Instant::now()));
        app.recording_id = 2;
        for index in 0..5 {
            assert!(!app.menu_command(handle, index));
        }
        assert!(app.recording.is_some() && app.menu.is_some() && !app.move_preview);
        assert!(writes.try_recv().is_err());
        app.menu.as_mut().unwrap().recording = Some(2);
        app.copies_pending.push_back(CopyOrigin::Manual);
        assert!(!app.menu_command(handle, 1));
        assert!(writes.try_recv().is_err());
        assert_eq!(app.copies_pending.len(), 1);
        assert_eq!(unsafe { IsMenu(handle) }, 0);
        assert!(!app.menu_command(handle, 0));
        assert!(app.recording.is_some());
    }

    #[test]
    fn same_height_transcript_updates_repaint_the_bar() {
        let directory = tempfile::tempdir().unwrap();
        let mut app = preview_test_app(directory.path(), Clipboard::test_sink().0);
        let (session, updates) = Session::test_channel();
        let mut recording = Recording::new(session, Instant::now());
        recording.can_stop = true;
        recording.listening = true;
        recording.revise("First words".into());
        app.recording = Some(recording);
        app.recording_status();
        let edges = |r: RECT| (r.left, r.top, r.right, r.bottom);
        let bounds = edges(window_bounds(app.pill).unwrap());
        unsafe {
            UpdateWindow(app.pill);
            assert_eq!(GetUpdateRect(app.pill, null_mut(), 0), 0);
        }
        for text in ["First words appear", "First words appear while talking"] {
            updates.send(Update::Transcript(text.into())).unwrap();
            app.tick();
            assert_eq!(edges(window_bounds(app.pill).unwrap()), bounds);
            unsafe {
                let mut dirty = RECT::default();
                let mut client = RECT::default();
                assert_ne!(GetUpdateRect(app.pill, &mut dirty, 0), 0, "{text}");
                assert_ne!(GetClientRect(app.pill, &mut client), 0);
                assert_eq!(edges(dirty), edges(client), "{text}");
                UpdateWindow(app.pill);
                assert_eq!(GetUpdateRect(app.pill, null_mut(), 0), 0);
            }
        }
    }

    #[test]
    fn cancel_button_hold_survives_the_timeout_and_first_words() {
        for first_words in [false, true] {
            for long_hold in [false, true] {
                let directory = tempfile::tempdir().unwrap();
                let mut app = preview_test_app(directory.path(), Clipboard::test_sink().0);
                let (session, updates) = Session::test_channel();
                let press = Instant::now() - Duration::from_millis(200);
                let elapsed_at_press = if first_words { 0 } else { 1150 };
                app.recording = Some(Recording {
                    listening: true,
                    ..Recording::new(session, press - Duration::from_millis(elapsed_at_press))
                });
                app.recording_status();
                let button = app.preview_shortcut;
                unsafe { SendMessageW(button, WM_LBUTTONDOWN, 0, 10) };
                assert_eq!(unsafe { GetCapture() }, button);
                app.begin_hold(HoldInput::Button, press);
                if first_words {
                    updates
                        .send(Update::Transcript("First words.".into()))
                        .unwrap();
                }
                app.tick();
                app.tick();
                assert!(app.recording.as_ref().unwrap().can_stop);
                assert_eq!(
                    unsafe { GetCapture() },
                    button,
                    "first words: {first_words}"
                );
                assert!(app.hold.is_some());
                assert_eq!(
                    app.preview_content.as_ref().unwrap().badge,
                    Some(PreviewBadge::Cancel)
                );
                if long_hold {
                    app.hold.as_mut().unwrap().started_at = Instant::now() - ABORT_HOLD;
                }
                let mut action = MSG::default();
                unsafe {
                    SendMessageW(button, WM_LBUTTONUP, 0, 10);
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
                }
                assert_eq!(action.wParam, PreviewBadge::Cancel as usize);
                app.activate_preview_shortcut(action.wParam as isize);
                assert!(app.hold.is_none());
                if first_words && !long_hold {
                    assert!(matches!(
                        app.recording.as_ref().unwrap().phase,
                        Phase::Transcribing(_)
                    ));
                } else {
                    assert!(app.recording.is_none());
                }
            }
        }
    }

    #[test]
    fn move_preview_shows_localized_sample_and_handles_reset_and_done() {
        for (locale, title, reset, done) in [
            (
                Locale::English,
                "Drag this preview anywhere. It will appear here next time.",
                "Reset position",
                "Done",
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
            assert!(left.left > moved.left && right.right < moved.right);
            assert!(left.bottom < right.top);
            let work =
                monitor_work_area(unsafe { MonitorFromWindow(app.pill, MONITOR_DEFAULTTONEAREST) })
                    .unwrap();
            assert_eq!((moved.left, moved.top), (work.left, work.top));
            assert!(left.top > moved.top);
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
        for (state, badge, english, chinese) in [
            (BarState::Copied, PreviewBadge::Copied, "Dismiss", "关闭"),
            (
                BarState::CopyFailed,
                PreviewBadge::CopyFailed,
                "Dismiss",
                "关闭",
            ),
        ] {
            assert_eq!(badge.label(None, Locale::English), english);
            assert_eq!(badge.label(None, Locale::SimplifiedChinese), chinese);
            app.completed_preview = Some(state);
            app.status_until = Some(Instant::now() + COMPLETED_PREVIEW_TIME);
            app.indicator("Completed transcript.", state, Some(badge));
            assert!(
                windows
                    .iter()
                    .all(|&hwnd| unsafe { IsWindowVisible(hwnd) } != 0)
            );

            app.activate_preview_shortcut(PreviewBadge::Dismiss as isize);
            assert_eq!(app.completed_preview, Some(state));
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
    fn returning_stall_shortcut_keeps_the_preview_below_the_menu() {
        let directory = tempfile::tempdir().unwrap();
        let mut app = preview_test_app(directory.path(), Clipboard::test_sink().0);
        let (session, updates) = Session::test_channel();
        let last = Instant::now() - TRANSCRIPTION_STALL;
        app.recording = Some(Recording {
            phase: Phase::Transcribing(last),
            ..Recording::new(session, last)
        });
        app.recording_status();

        // A hidden topmost window marks the popup's place without tracking
        // a real menu or taking foreground focus from the desktop.
        let popup = create_preview_test_owner();
        assert!(!popup.is_null());
        raise_topmost(popup);
        app.menu = Some(TrayMenu {
            handle: unsafe { CreatePopupMenu() },
            recording: app.active_recording(),
            obsolete: false,
            closed: false,
            reopen: false,
        });
        let below_popup = |hwnd| unsafe {
            let mut above = GetWindow(hwnd, GW_HWNDPREV);
            while !above.is_null() && above != popup {
                above = GetWindow(above, GW_HWNDPREV);
            }
            above == popup
        };
        app.tick();
        assert_ne!(unsafe { IsWindowVisible(app.preview_shortcut) }, 0);
        assert!(
            [app.pill, app.preview_shortcut, app.copy_shortcut]
                .into_iter()
                .all(below_popup)
        );
        updates.send(Update::Transcript("Resumed".into())).unwrap();
        app.tick();
        assert_eq!(unsafe { IsWindowVisible(app.preview_shortcut) }, 0);
        assert!(below_popup(app.pill) && below_popup(app.copy_shortcut));
        app.menu.take();
        unsafe { DestroyWindow(popup) };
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
                can_stop: true,
                listening: true,
                phase: Phase::Transcribing(last),
                ..Recording::new(session, last)
            });
            let recording = app.recording.as_mut().unwrap();
            assert!(!recording.update_cancel_window(last + Duration::from_millis(4999)));
            send.send(Update::Finishing).unwrap();
            app.tick();
            assert_eq!(
                app.recording.as_ref().unwrap().preview_badge(),
                Some(PreviewBadge::HoldCancel)
            );

            send.send(Update::Transcript("Partial text".into()))
                .unwrap();
            app.tick();
            app.activate_preview_shortcut(PreviewBadge::HoldCancel as isize);
            let recording = app.recording.as_mut().unwrap();
            assert_eq!(recording.preview_badge(), None);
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
                    can_stop: true,
                    listening: true,
                    phase,
                    ..Recording::new(session, Instant::now())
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

            app.last_transcript = Some("Previous result".into());
            for hotkey in ["Ctrl+Shift+/", "Ctrl+Shift+Alt+Win+Space"] {
                app.shortcuts.active.set(Some(Binding {
                    id: 1,
                    hotkey: hotkey.parse().unwrap(),
                }));
                app.recording = None;
                app.hide();
                let _send = start(&mut app, Phase::Recording);
                assert!(visible(app.restore_shortcut));
                let bar = window_bounds(app.pill).unwrap();
                let restore = window_bounds(app.restore_shortcut).unwrap();
                let stop = window_bounds(app.preview_shortcut).unwrap();
                let copy = window_bounds(app.copy_shortcut).unwrap();
                let dpi = unsafe { GetWindowLongPtrW(app.pill, GWLP_USERDATA) } as i32;
                let dc = unsafe { GetDC(app.pill) };
                let label = state_cell_width(
                    dc,
                    BarState::Listening,
                    locale,
                    dpi,
                    app.clock(BarState::Listening).as_deref(),
                );
                unsafe { ReleaseDC(app.pill, dc) };
                assert_eq!(bar.left + scale_preview(1, dpi) + label, restore.left);
                assert!(restore.right < copy.left, "{hotkey}, {locale:?}");
                assert!(copy.bottom < stop.top, "{hotkey}, {locale:?}");
                assert!(ruler_lit(app.pill).1 > 20, "{hotkey}, {locale:?}");
                for button in [restore, copy, stop] {
                    assert!(button.top > bar.top && button.bottom < bar.bottom);
                    assert!(button.left > bar.left && button.right < bar.right);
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
        let mut recording = Recording::new(session, now);
        assert_eq!(
            recording.bar_content(Locale::English, None).text,
            "Press again to discard"
        );
        assert_eq!(recording.preview_badge(), Some(PreviewBadge::Cancel));
        let early = now + CANCEL_WINDOW - Duration::from_millis(1);
        assert!(!recording.update_cancel_window(early));
        assert!(!recording.finish_requested(early));
        assert!(recording.phase == Phase::Recording);
        recording.listening = true;
        recording.revise("Meet Wednesday.".into());
        assert!(recording.has_source());
        assert_eq!(
            recording.bar_content(Locale::English, None).text,
            "Meet Wednesday."
        );
        assert!(recording.update_cancel_window(early));
        assert!(recording.can_stop);
        assert_eq!(recording.preview_badge(), Some(PreviewBadge::Stop));
        assert!(!recording.update_cancel_window(early));
        recording.revise(String::new());
        assert_eq!(
            recording.bar_content(Locale::English, None).text,
            "Waiting for transcript"
        );
        recording.quiet = true;
        assert_eq!(
            recording.bar_content(Locale::English, None).text,
            "Microphone is quiet"
        );
        assert_eq!(recording.preview_badge(), Some(PreviewBadge::Stop));
        recording.reconnecting = true;
        assert_eq!(
            recording.bar_content(Locale::English, None).text,
            "Recording continues"
        );
        assert_eq!(recording.preview_badge(), Some(PreviewBadge::Stop));
        recording.revise("Meet Wednesday.".into());
        assert_eq!(
            recording.bar_content(Locale::English, None).text,
            "Meet Wednesday."
        );
        assert_eq!(
            recording
                .preview_badge()
                .unwrap()
                .label(Some(Hotkey::default()), Locale::English),
            "Stop & copy\tCtrl+Shift+/"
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
            preview_anchor: None,
            preview_drag: None,
            preview_monitor: None,
            preview_content: None,
            level_history: LevelHistory::default(),
            reduce_motion: false,
            sweep: Cell::new(None),
            transition: RefCell::default(),
            move_preview: false,
            icon: NOTIFYICONDATAW::default(),
            path: directory.path().join("config/dflow.toml"),
            updates: UpdateService::new(
                directory.path().join("config/dflow.toml"),
                Locale::English,
                true,
            ),
            history: History::new(directory.path().join("history")),
            history_pending: 0,
            shortcuts: Rc::default(),
            reload_settings: false,
            recording: Some(recording),
            hold: None,
            last_transcript: Some("Prior transcript.".into()),
            recording_id: 1,
            completed_preview: None,
            status_until: None,
            error_duration: FAILURE_NOTICE_TIME,
            partial_error: None,
            clipboard,
            copies_pending: VecDeque::new(),
            settings: None,
            menu: None,
            dictionary: None,
            timer: false,
            foreground: null_mut(),
            update_hover: UpdateHover::default(),
        };
        app.activate_preview_shortcut(PreviewBadge::CopyLast as isize);
        assert_eq!(writes.try_recv().unwrap().text, "Prior transcript.");
        feedback.send(ClipboardFeedback::Copied(17)).unwrap();

        let press = Instant::now();
        app.recording.as_mut().unwrap().started_at = press - (early - now);
        app.begin_hold(HoldInput::Button, press);
        assert!(app.recording.as_ref().unwrap().phase == Phase::Recording);
        app.activate_preview_shortcut(PreviewBadge::Stop as isize);
        assert_eq!(app.recording.as_ref().unwrap().preview_badge(), None);
        send.send(Update::Transcript("Meet Tuesday.".into()))
            .unwrap();
        app.tick();
        assert_eq!(
            app.recording.as_ref().unwrap().transcript(),
            "Meet Tuesday."
        );
        assert!(app.status_until.is_none());
        assert!(matches!(writes.try_recv(), Err(TryRecvError::Empty)));

        let final_transcript = "Meet Tuesday.\nBring the notes.";
        send.send(Update::Transcript(final_transcript.into()))
            .unwrap();
        app.tick();
        assert!(matches!(writes.try_recv(), Err(TryRecvError::Empty)));
        let before_final = Instant::now();
        send.send(Update::Done).unwrap();
        app.tick();
        assert_eq!(writes.try_recv().unwrap().text, final_transcript);
        assert_eq!(app.last_transcript.as_deref(), Some(final_transcript));
        assert_eq!(app.completed_preview, Some(BarState::Transcribing));
        let deadline = app.status_until.unwrap();
        assert!(deadline >= before_final + COMPLETED_PREVIEW_TIME);
        assert!(deadline <= Instant::now() + COMPLETED_PREVIEW_TIME);
        app.copy_feedback(CopyOrigin::Final(0), ClipboardFeedback::Failed);
        assert_eq!(app.completed_preview, Some(BarState::Transcribing));
        feedback.send(ClipboardFeedback::Copied(29)).unwrap();
        app.tick();
        assert_eq!(app.completed_preview, Some(BarState::Copied));
        assert!(app.status_until.unwrap() >= deadline);
        assert!(matches!(writes.try_recv(), Err(TryRecvError::Empty)));
        app.copy_feedback(CopyOrigin::Final(1), ClipboardFeedback::Failed);
        assert_eq!(app.completed_preview, Some(BarState::CopyFailed));
        assert!(app.status_until.unwrap() >= deadline);
        app.status_until = Some(Instant::now());
        app.tick();
        assert!(app.completed_preview.is_none());
        app.copy_feedback(CopyOrigin::Final(1), ClipboardFeedback::Copied(29));
        assert!(app.status_until.is_none());

        let (session, _send) = Session::test_channel();
        let mut recording = Recording::new(session, now);
        recording.can_stop = true;
        recording.listening = true;
        recording.revise("This recording will be discarded.".into());
        app.recording = Some(recording);
        app.begin_hold(HoldInput::Hotkey(Hotkey::default().key), now);
        app.tick_hold(now + ABORT_HOLD);
        assert!(app.hold.is_none());
        assert!(app.recording.is_none());
        assert_eq!(app.last_transcript.as_deref(), Some(final_transcript));
        assert!(matches!(writes.try_recv(), Err(TryRecvError::Empty)));
    }

    #[test]
    fn restored_and_recovered_revisions_use_the_session_options_once() {
        for remove_fillers in [true, false] {
            for end_period in [true, false] {
                let directory = tempfile::tempdir().unwrap();
                let (clipboard, writes, feedback) = Clipboard::test_sink();
                let mut app = preview_test_app(directory.path(), clipboard);
                app.locale = Locale::SimplifiedChinese;
                let kept = Kept::default();
                kept.test_leave("Um, send");
                app.previous = Some((kept.take().unwrap(), Instant::now()));
                let (session, send) = Session::test_channel();
                app.recording = Some(Recording::new(session, Instant::now()));
                send.send(Update::RecordingOptions {
                    end_period,
                    remove_fillers,
                })
                .unwrap();
                send.send(Update::Live).unwrap();
                app.restore_previous();
                let shown = app.recording.as_ref().unwrap().session.kept().test_shown();
                assert_eq!(shown, "Um, send");
                send.send(Update::Transcript(shown)).unwrap();
                app.tick();
                assert_eq!(
                    app.preview_content.as_ref().unwrap().text,
                    if remove_fillers { "Send" } else { "Um, send" }
                );
                send.send(Update::Transcript("Umbrellas arrived".into()))
                    .unwrap();
                app.tick();
                assert_eq!(
                    app.preview_content.as_ref().unwrap().text,
                    "Umbrellas arrived"
                );
                app.toggle(Instant::now());
                // The worker sends a complete revision after each fallback segment.
                let recovered = "Um, send it, uh, today";
                send.send(Update::Transcript(recovered.into())).unwrap();
                app.tick();
                let mut expected = if remove_fillers {
                    "Send it today"
                } else {
                    recovered
                }
                .to_owned();
                if end_period {
                    expected.push('.');
                }
                assert_eq!(app.preview_content.as_ref().unwrap().text, expected);
                assert!(writes.try_recv().is_err());
                send.send(Update::Done).unwrap();
                app.tick();
                assert!(app.previous.is_none());
                assert_eq!(app.last_transcript.as_ref(), Some(&expected));
                assert_eq!(writes.try_recv().unwrap().text, expected);
                assert!(writes.try_recv().is_err());
                feedback
                    .send(ClipboardFeedback::Copied(expected.len()))
                    .unwrap();
                app.tick();
                assert_eq!(app.completed_preview, Some(BarState::Copied));
                app.activate_preview_shortcut(PreviewBadge::CopyLast as isize);
                assert_eq!(writes.try_recv().unwrap().text, expected);
                assert!(writes.try_recv().is_err());
                assert!(
                    app.history
                        .finish()
                        .iter()
                        .all(|(_, status)| status.is_ok())
                );
                let mut files = std::fs::read_dir(directory.path().join("history")).unwrap();
                assert_eq!(
                    std::fs::read_to_string(files.next().unwrap().unwrap().path()).unwrap(),
                    expected
                );
                assert!(files.next().is_none());
            }
        }
    }

    #[test]
    fn hidden_fillers_count_as_progress_without_overwriting_previous_output() {
        let directory = tempfile::tempdir().unwrap();
        let (clipboard, writes, _feedback) = Clipboard::test_sink();
        let mut app = preview_test_app(directory.path(), clipboard);
        let (session, send) = Session::test_channel();
        let start = Instant::now();
        app.recording = Some(Recording::new(session, start));
        send.send(Update::Transcript("Um".into())).unwrap();
        app.tick();
        let recording = app.recording.as_mut().unwrap();
        assert_eq!(recording.preview_badge(), Some(PreviewBadge::Stop));
        assert_eq!(recording.transcript(), "");
        assert!(recording.finish_requested(start));
        recording.phase = Phase::Stalled;
        send.send(Update::Transcript("Um, uh.".into())).unwrap();
        app.tick();
        assert!(matches!(
            app.recording.as_ref().unwrap().phase,
            Phase::Transcribing(_)
        ));
        app.recording.as_mut().unwrap().phase = Phase::Stalled;
        send.send(Update::Transcript("Um, uh.".into())).unwrap();
        app.tick();
        assert!(app.recording.as_ref().unwrap().phase == Phase::Stalled);
        assert_eq!(app.recording.as_ref().unwrap().transcript(), "");
        send.send(Update::Transcript("... ... Uh.".into())).unwrap();
        send.send(Update::Done).unwrap();
        app.tick();
        app.copy_feedback(CopyOrigin::Final(0), ClipboardFeedback::Failed);
        assert_eq!(
            app.preview_content.as_ref().unwrap().text,
            "No speech detected."
        );
        assert_eq!(
            app.last_transcript.as_deref(),
            Some("Completed transcript.")
        );
        assert!(writes.try_recv().is_err());
        assert_eq!(app.history_pending, 0);
        assert!(!directory.path().join("history").exists());
    }

    #[test]
    fn tray_saves_final_partial_and_cancelled_text_and_reports_partial_copy_failure() {
        enum Ending {
            Finished(Update),
            Cancelled,
            RestartFailed,
        }

        for (ending, end_period, transcript, expected_history) in [
            (
                Ending::Finished(Update::Done),
                false,
                "hello world",
                Some("hello world"),
            ),
            (
                Ending::Finished(Update::Done),
                true,
                "hello world",
                Some("hello world."),
            ),
            (Ending::Finished(Update::Done), true, "你好", Some("你好。")),
            (
                Ending::Finished(Update::Done),
                true,
                "How are you?",
                Some("How are you?"),
            ),
            (
                Ending::Finished(Update::Failed("Um, connection failed.".into())),
                true,
                "Um, partial text",
                Some("Partial text."),
            ),
            (
                Ending::Cancelled,
                true,
                "Uh, cancelled text",
                Some("Cancelled text"),
            ),
            (
                Ending::RestartFailed,
                false,
                "Text before restart.",
                Some("Text before restart."),
            ),
            (
                Ending::Finished(Update::Failed("Um, connection failed.".into())),
                true,
                "  ",
                None,
            ),
            (
                Ending::Finished(Update::Failed("Um, connection failed.".into())),
                true,
                "Um, uh.",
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
                preview_anchor: None,
                preview_drag: None,
                preview_monitor: None,
                preview_content: None,
                level_history: LevelHistory::default(),
                reduce_motion: false,
                sweep: Cell::new(None),
                transition: RefCell::default(),
                move_preview: false,
                icon: NOTIFYICONDATAW::default(),
                path: root.join("config/dflow.toml"),
                updates: UpdateService::new(root.join("config/dflow.toml"), Locale::English, true),
                history: History::new(root.join("unused")),
                history_pending: 0,
                shortcuts: Rc::default(),
                reload_settings: false,
                recording: Some(Recording {
                    can_stop: true,
                    listening: true,
                    ..Recording::new(session, Instant::now())
                }),
                hold: None,
                last_transcript: None,
                recording_id: 1,
                completed_preview: None,
                status_until: None,
                error_duration: FAILURE_NOTICE_TIME,
                partial_error: None,
                clipboard,
                copies_pending: VecDeque::new(),
                settings: None,
                menu: None,
                dictionary: None,
                timer: false,
                foreground: null_mut(),
                update_hover: UpdateHover::default(),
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
                remove_fillers: true,
            })
            .unwrap();
            send.send(Update::Transcript(transcript.into())).unwrap();
            app.tick();
            if matches!(ending, Ending::Finished(Update::Done)) {
                assert_eq!(
                    app.recording
                        .as_ref()
                        .unwrap()
                        .bar_content(app.locale, None)
                        .text,
                    transcript
                );
                app.toggle(Instant::now());
                assert_eq!(
                    app.recording
                        .as_ref()
                        .unwrap()
                        .bar_content(app.locale, None)
                        .text,
                    expected_history.unwrap()
                );
                send.send(Update::Transcript("An intermediate revision".into()))
                    .unwrap();
                app.tick();
                assert_eq!(
                    app.recording
                        .as_ref()
                        .unwrap()
                        .bar_content(app.locale, None)
                        .text,
                    if end_period {
                        "An intermediate revision."
                    } else {
                        "An intermediate revision"
                    }
                );
                send.send(Update::Transcript(transcript.into())).unwrap();
            }
            let before = Instant::now();
            let failed = matches!(ending, Ending::Finished(Update::Failed(_)));
            let cancelled = matches!(ending, Ending::Cancelled | Ending::RestartFailed);
            match ending {
                Ending::Finished(update) => {
                    send.send(update).unwrap();
                    app.tick();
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
                    assert!(pill_text().contains("Um, connection failed."));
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
            assert!(matches!(writes.try_recv(), Err(TryRecvError::Empty)));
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
