use super::{
    dialog_ui::{self, Column, Dot, Layout, Role, Theme, Voice, relayout, set_text as set},
    overlay::BarState,
    paint::Glyph,
    ruler::{self, LevelHistory},
    tray::{Binding, Shortcuts, instance, message, open_release, wide},
};
use dflow::{
    audio,
    config::{Config, ProxySettings, SaveError, Settings, TraySettings, parse_proxy_url},
    dictionary::Change,
    hotkey::Hotkey,
    locale::{APP_NAME, Language, Locale},
    setup::{self, NetworkCheck, NetworkTarget, Setup},
    update::{self, UpdateService, Version},
};
use std::{
    cell::{Cell, RefCell},
    io,
    path::{Path, PathBuf},
    ptr::null_mut,
    rc::Rc,
    sync::mpsc,
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, HWND, LPARAM, LRESULT, WPARAM},
    System::Registry::*,
    UI::{
        HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
        Input::KeyboardAndMouse::{
            EnableWindow, GetKeyState, IsWindowEnabled, SetFocus, UnregisterHotKey, VK_CONTROL,
            VK_ESCAPE, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU,
            VK_RSHIFT, VK_RWIN, VK_SHIFT,
        },
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

const HOTKEY: i32 = 101;
const DEVICE: i32 = 102;
const AUTH: i32 = 103;
const PROXY_ON: i32 = 104;
const PROXY_URL: i32 = 105;
const STARTUP: i32 = 106;
const LAUNCH_PREVIEW: i32 = 107;
const LANGUAGE: i32 = 108;
const CONSENT: i32 = 109;
const TEST: i32 = 111;
const DICTIONARY: i32 = 112;
const TEST_RESULT: i32 = 113;
const CHECK_PROXY: i32 = 114;
const CHECK_CHATGPT: i32 = 115;
const NETWORK_STATUS: i32 = 116;
const RESTART_NOW: i32 = 117;
const END_PERIOD: i32 = 118;
const REMOVE_FILLERS: i32 = 122;
const REDUCE_MOTION: i32 = 119;
const CHECK_UPDATE: i32 = 120;
const AUTO_UPDATE: i32 = 121;
const HOTKEY_LABEL: i32 = 201;
const DEVICE_LABEL: i32 = 202;
const AUTH_LABEL: i32 = 203;
const LANGUAGE_LABEL: i32 = 204;
const RESTART_HINT: i32 = 205;
const DICTATION_GROUP: i32 = 206;
const CONSENT_STATUS: i32 = 207;
const LOGIN_STATUS: i32 = 208;
const GENERAL_GROUP: i32 = 210;
const TRANSCRIPT_GROUP: i32 = 211;
const CONNECTION_GROUP: i32 = 212;
const LOGIN_STATE: i32 = 213;
const CONSENT_LABEL: i32 = 214;
const DICTIONARY_LABEL: i32 = 215;
const VERSION_LABEL: i32 = 216;
const UPDATE_STATUS: i32 = 217;
/// What the layouts need to know, for `dialog_ui::set_flags`.
const CLOUD_ON: u32 = 1;
const SIGNED_IN: u32 = 2;
const LOGIN_ERROR: u32 = 4;
const TEST_FAILED: u32 = 8;
const NETWORK_FAILED: u32 = 16;
const UPDATE_FAILED: u32 = 32;
const TIMER_MS: u32 = 30;
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "DFlow";
const LEGACY_RUN_NAME: &str = "DFlow Tray";

struct Dialog {
    owner: HWND,
    config: Config,
    shortcuts: Rc<Shortcuts>,
    recording: bool,
    reading: bool,
    save_pending: bool,
    hotkey: Hotkey,
    /// The registered shortcut, released while a new one is captured so that
    /// pressing it reaches the dialog instead of starting dictation.
    suspended: Option<Binding>,
    command: String,
    startup: Option<String>,
    devices: Vec<Option<String>>,
    scan: Option<mpsc::Receiver<Result<Vec<audio::InputDevice>, String>>>,
    setup: Setup,
    network: NetworkCheck,
    updates: UpdateService,
    update: UpdateState,
    wizard: bool,
    level: LevelHistory,
}

#[derive(Default)]
enum UpdateState {
    #[default]
    Idle,
    Checking(mpsc::Receiver<update::CheckResult>),
    Current,
    Available(Version),
    Failed(String),
}

impl UpdateState {
    fn completed(result: update::CheckResult) -> Self {
        match result {
            Ok(Some(version)) => Self::Available(version),
            Ok(None) => Self::Current,
            Err(error) => Self::Failed(error),
        }
    }

    fn poll(&mut self, locale: Locale, updates: &UpdateService) -> bool {
        let Self::Checking(receiver) = self else {
            return false;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Disconnected) => Err(update::error_message(locale).into()),
            Err(mpsc::TryRecvError::Empty) => return false,
        };
        updates.record_manual(&result);
        *self = Self::completed(result);
        true
    }
}

fn arrange_settings(hwnd: HWND, layout: &mut Layout) {
    let on = |flag| layout.flags & flag != 0;
    let (cloud, signed_in, login_error) = (on(CLOUD_ON), on(SIGNED_IN), on(LOGIN_ERROR));
    let (test_failed, network_failed, update_failed) =
        (on(TEST_FAILED), on(NETWORK_FAILED), on(UPDATE_FAILED));
    let shown = |id| !dialog_ui::text(hwnd, id).is_empty();

    let dot = if cloud { Dot::On } else { Dot::None };
    layout.section(
        DICTATION_GROUP,
        Glyph::Dictation,
        Some((CONSENT_STATUS, dot)),
    );
    layout.labelled(HOTKEY_LABEL, HOTKEY, Role::Shortcut);
    layout.gap();
    layout.labelled(DEVICE_LABEL, DEVICE, Role::Combo);
    layout.voice();
    layout.gap();
    layout.label(CONSENT_LABEL);
    layout.buttons(CONSENT, TEST, false);
    if shown(TEST_RESULT) {
        layout.gap();
        let role = if test_failed {
            Role::OutputError
        } else {
            Role::Output
        };
        layout.note(TEST_RESULT, role, Column::Fields);
    }
    if !cloud {
        layout.gap();
        let role = if login_error { Role::Error } else { Role::Note };
        layout.note(LOGIN_STATUS, role, Column::Labels);
    }
    layout.end_section();

    layout.section(TRANSCRIPT_GROUP, Glyph::Transcript, None);
    layout.checks(&[END_PERIOD, REMOVE_FILLERS]);
    layout.gap();
    layout.labelled(DICTIONARY_LABEL, DICTIONARY, Role::Button);
    layout.end_section();

    let status = shown(LOGIN_STATE).then_some((
        LOGIN_STATE,
        match (signed_in, login_error) {
            (_, true) => Dot::Error,
            (true, _) => Dot::On,
            _ => Dot::None,
        },
    ));
    layout.section(CONNECTION_GROUP, Glyph::Connection, status);
    layout.labelled(AUTH_LABEL, AUTH, Role::Edit);
    if cloud && login_error {
        layout.space(4);
        layout.note(LOGIN_STATUS, Role::Error, Column::Fields);
    }
    layout.gap();
    layout.checked_field(PROXY_ON, PROXY_URL, Role::Edit);
    layout.gap();
    layout.buttons(CHECK_PROXY, CHECK_CHATGPT, true);
    if shown(NETWORK_STATUS) {
        layout.gap();
        let role = if network_failed {
            Role::Error
        } else {
            Role::Note
        };
        layout.note(NETWORK_STATUS, role, Column::Labels);
    }
    layout.end_section();

    layout.section(GENERAL_GROUP, Glyph::General, None);
    layout.labelled(LANGUAGE_LABEL, LANGUAGE, Role::Combo);
    let restart = shown(RESTART_HINT);
    if restart {
        layout.space(4);
        layout.note(RESTART_HINT, Role::Note, Column::Fields);
    }
    layout.gap();
    layout.checked_field(STARTUP, LAUNCH_PREVIEW, Role::Check);
    layout.gap();
    layout.checked_field(REDUCE_MOTION, AUTO_UPDATE, Role::Check);
    if shown(UPDATE_STATUS) {
        layout.space(3);
        let role = if update_failed {
            Role::Error
        } else {
            Role::Note
        };
        layout.note(UPDATE_STATUS, role, Column::Labels);
    }
    layout.end_section();
    let buttons = [
        (RESTART_NOW, Role::Footer),
        (IDCANCEL, Role::Footer),
        (IDOK, Role::Save),
    ];
    layout.version_footer(
        VERSION_LABEL,
        CHECK_UPDATE,
        &buttons[usize::from(!restart)..],
    );
}

/// The callbacks see only this stable allocation. The outer loop owns the
/// window until WM_NCDESTROY, even when a command closes it synchronously.
pub(super) struct Window {
    state: Box<WindowState>,
}

struct WindowState {
    hwnd: Cell<HWND>,
    dialog: RefCell<Dialog>,
    restart: Cell<bool>,
}

impl Window {
    fn new(dialog: Dialog) -> Self {
        Self {
            state: Box::new(WindowState {
                hwnd: Cell::new(null_mut()),
                dialog: RefCell::new(dialog),
                restart: Cell::new(false),
            }),
        }
    }

    pub(super) fn open(
        owner: HWND,
        path: &Path,
        shortcuts: Rc<Shortcuts>,
        locale: Locale,
        updates: &UpdateService,
    ) -> Result<Self, String> {
        let dialog = Dialog::new(owner, path, shortcuts, locale, false, updates)?;
        let window = Self::create(dialog)?;
        window.activate();
        Ok(window)
    }

    fn create(dialog: Dialog) -> Result<Self, String> {
        let window = Self::new(dialog);
        // An unowned top-level window participates in Alt+Tab independently
        // of the hidden tray tool window. Its own dialogs remain owned.
        let hwnd = unsafe {
            CreateDialogParamW(
                instance(),
                100usize as *const u16,
                null_mut(),
                Some(dialog_proc),
                window.param(),
            )
        };
        if hwnd.is_null() {
            return Err(io::Error::last_os_error().to_string());
        }
        Ok(window)
    }

    fn param(&self) -> LPARAM {
        std::ptr::from_ref(&*self.state) as LPARAM
    }

    pub(super) fn hwnd(&self) -> HWND {
        self.state.hwnd.get()
    }

    pub(super) fn activate(&self) {
        let hwnd = self.hwnd();
        unsafe {
            ShowWindow(
                hwnd,
                if IsIconic(hwnd) != 0 {
                    SW_RESTORE
                } else {
                    SW_SHOW
                },
            );
            let target = if IsWindowEnabled(hwnd) == 0 {
                GetLastActivePopup(hwnd)
            } else {
                hwnd
            };
            SetForegroundWindow(target);
        }
    }

    pub(super) fn sync_recording(&self, session: Option<&audio::Session>) {
        let hwnd = self.hwnd();
        if hwnd.is_null() {
            return;
        }
        let mut dialog = self.state.dialog.borrow_mut();
        if dialog.recording != session.is_some() {
            dialog.recording = session.is_some();
            dialog.refresh_controls(hwnd);
        }
        dialog.reading = session.is_some_and(audio::Session::reading_settings);
        if dialog.save_pending && !dialog.reading {
            dialog.defer_save(hwnd, false);
            drop(dialog);
            // Complete only this live form's request, before a later Start.
            unsafe {
                SendMessageW(hwnd, WM_COMMAND, IDOK as WPARAM, 0);
            }
        }
    }

    pub(super) fn testing(&self) -> bool {
        self.state
            .dialog
            .try_borrow()
            .map_or(true, |dialog| dialog.setup.testing())
    }

    pub(super) fn save_preview_anchor(&self, anchor: Option<(f64, f64)>) -> Result<(), String> {
        let mut dialog = self.state.dialog.borrow_mut();
        dialog
            .config
            .save_preview_anchor(anchor)
            .map_err(|error| error.restart_message(&dialog.config))
    }

    pub(super) fn restart(&self) -> bool {
        self.state.restart.get()
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        if !self.hwnd().is_null() {
            unsafe { DestroyWindow(self.hwnd()) };
        }
    }
}

pub(super) fn wizard(
    owner: HWND,
    path: &Path,
    shortcuts: Rc<Shortcuts>,
    locale: Locale,
    updates: &UpdateService,
) -> bool {
    let result = (|| {
        let window = Window::new(Dialog::new(owner, path, shortcuts, locale, true, updates)?);
        let result = unsafe {
            DialogBoxParamW(
                instance(),
                100usize as *const u16,
                owner,
                Some(dialog_proc),
                window.param(),
            )
        };
        if result == -1 {
            return Err(io::Error::last_os_error().to_string());
        }
        Ok(result == RESTART_NOW as isize)
    })();
    result.unwrap_or_else(|error| {
        let hint = locale.text("Could not open settings.", "无法打开设置");
        message(owner, &format!("{hint} {error}"));
        false
    })
}

fn taskbar_identity(hwnd: HWND) {
    unsafe {
        SetWindowLongW(
            hwnd,
            GWL_EXSTYLE,
            GetWindowLongW(hwnd, GWL_EXSTYLE) | WS_EX_APPWINDOW as i32,
        );
        SetWindowLongW(
            hwnd,
            GWL_STYLE,
            GetWindowLongW(hwnd, GWL_STYLE) | WS_MINIMIZEBOX as i32,
        );
        let dpi = GetDpiForWindow(hwnd);
        for (kind, width, height) in [
            (ICON_BIG, SM_CXICON, SM_CYICON),
            (ICON_SMALL, SM_CXSMICON, SM_CYSMICON),
        ] {
            let icon = LoadImageW(
                instance(),
                std::ptr::without_provenance(1),
                IMAGE_ICON,
                GetSystemMetricsForDpi(width, dpi),
                GetSystemMetricsForDpi(height, dpi),
                LR_SHARED,
            );
            SendMessageW(hwnd, WM_SETICON, kind as WPARAM, icon as LPARAM);
        }
    }
}

unsafe extern "system" fn dialog_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    if msg == WM_INITDIALOG {
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, lp) };
    }
    let data = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    if data == 0 {
        return 0;
    }
    let window = unsafe { &*(data as *const WindowState) };
    if msg == WM_NCDESTROY {
        window.hwnd.set(null_mut());
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
        return 0;
    }
    // Setting text, focus or enabled state can synchronously notify us again.
    // Never hand a nested notification a second reference to the form.
    let Ok(mut state) = window.dialog.try_borrow_mut() else {
        return 0;
    };
    match msg {
        WM_INITDIALOG => {
            unsafe {
                SetWindowSubclass(
                    GetDlgItem(hwnd, HOTKEY),
                    Some(hotkey_proc),
                    1,
                    data as usize,
                );
            }
            dialog_ui::attach(hwnd, arrange_settings, Theme::Graphite);
            window.hwnd.set(hwnd);
            if !state.wizard {
                taskbar_identity(hwnd);
            }
            state.populate(hwnd);
            dialog_ui::show(hwnd);
            1
        }
        WM_TIMER => {
            let state = &mut *state;
            if let Some(scan) = &state.scan {
                match scan.try_recv() {
                    Ok(devices) => {
                        state.scan = None;
                        state.set_devices(hwnd, devices);
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        state.scan = None;
                        let error = state
                            .config
                            .locale
                            .text("Microphone scan ended unexpectedly.", "麦克风搜索意外中断");
                        state.set_devices(hwnd, Err(error.into()));
                    }
                    Err(mpsc::TryRecvError::Empty) => {}
                }
            }
            if state.setup.poll(state.config.locale) {
                state.refresh_setup(hwnd);
            }
            if state.network.poll(state.config.locale) {
                state.refresh_network(hwnd);
            }
            let finished = state.update.poll(state.config.locale, &state.updates);
            if state.sync_saved_update() || finished {
                state.refresh_update(hwnd);
                state.arrange(hwnd);
            }
            state.refresh_level(hwnd);
            1
        }
        WM_CLOSE | WM_COMMAND if unsafe { IsWindowEnabled(hwnd) } == 0 => 1,
        WM_CLOSE => {
            drop(state);
            unsafe { SendMessageW(hwnd, WM_COMMAND, IDCANCEL as WPARAM, 0) };
            1
        }
        WM_DESTROY => {
            state.end_capture(hwnd, None);
            0
        }
        WM_COMMAND => match (wp & 0xffff) as i32 {
            id if !state.available(id) => 1,
            LANGUAGE if (wp >> 16) as u32 == CBN_SELCHANGE => {
                state.refresh_restart_hint(hwnd);
                1
            }
            HOTKEY if (wp >> 16) as u32 == BN_CLICKED => {
                state.start_capture(hwnd);
                1
            }
            CHECK_PROXY | CHECK_CHATGPT => {
                let state = &mut *state;
                start_check(
                    hwnd,
                    &mut state.network,
                    (wp & 0xffff) as i32,
                    state.config.locale,
                );
                state.arrange(hwnd);
                1
            }
            CHECK_UPDATE if (wp >> 16) as u32 == BN_CLICKED => {
                state.check_update(hwnd);
                1
            }
            CONSENT | TEST | DICTIONARY => {
                let result = match (wp & 0xffff) as i32 {
                    CONSENT => {
                        let enabled = state.config.settings.cloud_dictation == Some(true);
                        let locale = state.config.locale;
                        let proxy = state.config.settings.proxy.clone();
                        drop(state);
                        let choice = if enabled {
                            Ok(Some((false, None)))
                        } else {
                            let proxy = read_proxy(hwnd, locale).unwrap_or(proxy);
                            ask_consent(hwnd, proxy, locale, Theme::Warm)
                                .map(|result| result.map(|(enabled, proxy)| (enabled, Some(proxy))))
                        };
                        choice.and_then(|choice| {
                            if let Some((enabled, proxy)) = choice {
                                window
                                    .dialog
                                    .borrow_mut()
                                    .save_consent(hwnd, enabled, proxy)?;
                            }
                            Ok(())
                        })
                    }
                    TEST => {
                        let result = state.test(hwnd);
                        drop(state);
                        result
                    }
                    DICTIONARY => {
                        let path = state.config.path.clone();
                        let locale = state.config.locale;
                        let settings = state.current_dictation_settings(hwnd);
                        drop(state);
                        settings.and_then(|settings| open_dictionary(hwnd, path, settings, locale))
                    }
                    _ => unreachable!(),
                };
                if let Err(error) = result {
                    window.dialog.borrow_mut().show_error(hwnd, error);
                }
                1
            }
            IDOK if state.reading => {
                state.defer_save(hwnd, true);
                1
            }
            id @ (IDCANCEL | IDOK | RESTART_NOW) => {
                if id != IDCANCEL
                    && let Err(error) = state.save(hwnd)
                {
                    if state.wizard {
                        drop(state);
                        message(hwnd, &error);
                    } else {
                        state.show_error(hwnd, error);
                    }
                    return 1;
                }
                let wizard = state.wizard;
                drop(state);
                window.restart.set(id == RESTART_NOW);
                unsafe {
                    if wizard {
                        EndDialog(hwnd, if id == IDCANCEL { 0 } else { id as isize });
                    } else {
                        DestroyWindow(hwnd);
                    }
                }
                1
            }
            _ => 0,
        },
        _ => 0,
    }
}

impl Dialog {
    fn new(
        owner: HWND,
        path: &Path,
        shortcuts: Rc<Shortcuts>,
        locale: Locale,
        wizard: bool,
        updates: &UpdateService,
    ) -> Result<Self, String> {
        let command = startup_command().map_err(|error| error.to_string())?;
        let startup = read_startup().map_err(|error| error.to_string())?;
        let (send, scan) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(audio::devices(locale));
        });
        Ok(Dialog {
            owner,
            config: Config::load_for(path.to_path_buf(), Some(locale)),
            shortcuts,
            recording: false,
            reading: false,
            save_pending: false,
            hotkey: Hotkey::default(),
            suspended: None,
            command,
            startup,
            devices: Vec::new(),
            scan: Some(scan),
            setup: Setup::default(),
            network: NetworkCheck::default(),
            updates: updates.clone(),
            update: UpdateState::default(),
            wizard,
            level: LevelHistory::default(),
        })
    }

    fn populate(&mut self, hwnd: HWND) {
        let locale = self.config.locale;
        let title = if self.wizard {
            locale.text("Dictation setup", "听写设置").to_owned()
        } else {
            format!("{APP_NAME}{}", locale.text(" Settings", " 设置"))
        };
        unsafe { SetWindowTextW(hwnd, wide(&title).as_ptr()) };
        for (id, name) in [
            (
                HOTKEY_LABEL,
                locale.text("Dictation shortcut", "听写快捷键"),
            ),
            (DEVICE_LABEL, locale.text("Microphone", "麦克风")),
            (AUTH_LABEL, locale.text("Codex auth file", "Codex 登录文件")),
            (PROXY_ON, locale.text("Use network proxy", "使用网络代理")),
            (STARTUP, locale.text("Start with Windows", "开机自启动")),
            (
                LAUNCH_PREVIEW,
                locale.text("Show startup tip", "启动时显示提示"),
            ),
            (
                LANGUAGE_LABEL,
                locale.text("Interface language", "界面语言"),
            ),
            (RESTART_HINT, ""),
            (RESTART_NOW, locale.text("Restart now", "立即重启")),
            (GENERAL_GROUP, locale.text("General", "常规")),
            (
                AUTO_UPDATE,
                locale.text("Check for updates automatically", "自动检查更新"),
            ),
            (REDUCE_MOTION, locale.text("Reduce motion", "减少动态效果")),
            (DICTATION_GROUP, locale.text("Dictation", "听写")),
            (TRANSCRIPT_GROUP, locale.text("Transcript", "听写结果")),
            (CONNECTION_GROUP, locale.text("Connection", "网络与登录")),
            (
                END_PERIOD,
                locale.text("Add a period at the end", "在听写结果末尾添加句号"),
            ),
            (
                REMOVE_FILLERS,
                locale.text("Remove “um” and “uh”", "过滤“um”和“uh”"),
            ),
            (CONSENT_LABEL, locale.text("Cloud dictation", "云端听写")),
            (
                DICTIONARY_LABEL,
                locale.text("Voice dictionary", "听写词典"),
            ),
            (dialog_ui::CLOSE, locale.text("Close", "关闭")),
            (DICTIONARY, dictionary_label(locale)),
            (IDOK, locale.text("Save", "保存")),
            (IDCANCEL, locale.text("Cancel", "取消")),
        ] {
            set(hwnd, id, name);
        }
        set(
            hwnd,
            VERSION_LABEL,
            &format!(
                "{} {}",
                locale.text("Version", "版本"),
                env!("DFLOW_VERSION")
            ),
        );
        check(
            hwnd,
            AUTO_UPDATE,
            self.config.tray_check_updates() == Ok(true),
        );
        self.sync_saved_update();
        self.refresh_update(hwnd);
        for (index, language) in Language::OPTIONS.into_iter().enumerate() {
            add_combo_item(hwnd, LANGUAGE, language.label(locale));
            if language == self.config.settings.language {
                unsafe { SendDlgItemMessageW(hwnd, LANGUAGE, CB_SETCURSEL, index, 0) };
            }
        }

        self.hotkey = self.config.tray_hotkey().unwrap_or_else(|_| {
            self.shortcuts
                .active
                .get()
                .map(|b| b.hotkey)
                .unwrap_or_default()
        });
        set(hwnd, HOTKEY, &self.hotkey.to_string());
        let settings = &self.config.settings;
        if let Some(path) = &settings.auth_path {
            set(hwnd, AUTH, &path.to_string_lossy());
        }
        set(hwnd, PROXY_URL, settings.proxy.url.as_str());
        check(hwnd, PROXY_ON, settings.proxy.enabled);
        label_network_buttons(hwnd, locale);
        self.refresh_network(hwnd);
        check(hwnd, END_PERIOD, settings.end_period);
        check(hwnd, REMOVE_FILLERS, settings.remove_fillers);
        check(
            hwnd,
            STARTUP,
            self.startup.as_deref() == Some(&self.command),
        );
        check(
            hwnd,
            LAUNCH_PREVIEW,
            self.config.tray_launch_preview().unwrap_or(true),
        );
        check(
            hwnd,
            REDUCE_MOTION,
            self.config.tray_reduce_motion().unwrap_or(false),
        );
        self.set_devices(hwnd, Ok(Vec::new()));
        self.check_login();
        self.refresh_setup(hwnd);
        unsafe {
            SetTimer(hwnd, 1, TIMER_MS, None);
        }
    }

    /// Passes the state to the layout and runs it.
    fn arrange(&self, hwnd: HWND) {
        let failed = self.setup.signed_in == Some(false) || self.config.error.is_some();
        let flags = [
            (self.config.settings.cloud_dictation == Some(true), CLOUD_ON),
            (self.setup.signed_in == Some(true), SIGNED_IN),
            (failed, LOGIN_ERROR),
            (self.setup.test_failed, TEST_FAILED),
            (self.network.failed, NETWORK_FAILED),
            (matches!(self.update, UpdateState::Failed(_)), UPDATE_FAILED),
        ];
        let flags = flags
            .into_iter()
            .filter(|(on, _)| *on)
            .fold(0, |bits, (_, bit)| bits | bit);
        dialog_ui::set_flags(hwnd, flags);
        relayout(hwnd);
    }

    /// Moves the voice marks during a test. The microphone is off otherwise.
    fn refresh_level(&mut self, hwnd: HWND) {
        let now = Instant::now();
        let state = if let Some(level) = self.setup.level() {
            self.level.push(now, level);
            BarState::Listening
        } else {
            self.level = LevelHistory::default();
            BarState::Starting
        };
        let still = self.config.tray_reduce_motion().unwrap_or(false);
        let count = dialog_ui::mark_count(hwnd);
        let mut voice = Voice {
            marks: ruler::marks(count, state, &self.level, now, false, 0.0, still),
            lit: state.recording(),
            ..Default::default()
        };
        if voice.lit {
            voice.marks.reverse();
            if !still {
                voice.particles = ruler::emit(&self.level, now, &mut voice.marks);
                voice.glow = self.level.at(now);
            }
        }
        dialog_ui::set_voice(hwnd, voice);
    }

    fn check_login(&mut self) {
        if self.config.settings.cloud_dictation == Some(true) {
            self.setup
                .check_login(self.config.settings.clone(), self.config.locale);
        }
    }

    fn refresh_network(&self, hwnd: HWND) {
        let locale = self.config.locale;
        let hint = if self.config.settings.cloud_dictation == Some(true) {
            ""
        } else {
            setup::availability_hint(locale)
        };
        render_network(hwnd, &self.network, hint);
        self.arrange(hwnd);
    }

    fn check_update(&mut self, hwnd: HWND) {
        let locale = self.config.locale;
        match self.update {
            UpdateState::Checking(_) => return,
            UpdateState::Available(version) => {
                open_release(hwnd, version);
                return;
            }
            _ => {}
        }
        let proxy = if checked(hwnd, PROXY_ON) {
            read_proxy(hwnd, locale)
        } else {
            Ok(ProxySettings::default())
        };
        self.update = match proxy {
            Ok(proxy) => UpdateState::Checking(self.updates.check_manually(proxy, locale)),
            Err(error) => UpdateState::Failed(error),
        };
        self.refresh_update(hwnd);
        self.arrange(hwnd);
    }

    fn sync_saved_update(&mut self) -> bool {
        let Some(latest) = self.updates.latest() else {
            return false;
        };
        match self.update {
            UpdateState::Idle => {}
            UpdateState::Available(shown) if latest > shown => {}
            _ => return false,
        }
        self.update = UpdateState::Available(latest);
        true
    }

    fn refresh_update(&self, hwnd: HWND) {
        let locale = self.config.locale;
        let label = match self.update {
            UpdateState::Checking(_) => locale.text("Checking…", "正在检查…").into(),
            UpdateState::Available(version) => {
                format!("{} DFlow {version}", locale.text("Get", "获取"))
            }
            _ => locale.text("Check for updates", "检查更新").into(),
        };
        let status = match &self.update {
            UpdateState::Current => locale.text("DFlow is up to date.", "DFlow 已是最新版本"),
            UpdateState::Failed(error) => error,
            _ => "",
        };
        set(hwnd, CHECK_UPDATE, &label);
        enable(
            hwnd,
            CHECK_UPDATE,
            !matches!(self.update, UpdateState::Checking(_)),
        );
        set(hwnd, UPDATE_STATUS, status);
    }

    fn refresh_setup(&self, hwnd: HWND) {
        let locale = self.config.locale;
        let enabled = self.config.settings.cloud_dictation == Some(true);
        set(
            hwnd,
            CONSENT,
            if enabled {
                locale.text("Disable", "关闭")
            } else {
                locale.text("Enable", "启用")
            },
        );
        set(
            hwnd,
            CONSENT_STATUS,
            if enabled {
                locale.text("Cloud dictation on", "云端听写已启用")
            } else {
                locale.text("Cloud dictation off", "云端听写未启用")
            },
        );
        set(
            hwnd,
            LOGIN_STATUS,
            if let Some(error) = &self.config.error {
                error
            } else if enabled {
                &self.setup.login
            } else {
                setup::consent_text(locale)
            },
        );
        let failed = self.setup.signed_in == Some(false) || self.config.error.is_some();
        set(
            hwnd,
            LOGIN_STATE,
            match (enabled, failed) {
                (false, _) => "",
                (true, true) => locale.text("Not signed in", "未登录"),
                (true, false) => self.setup.login.trim_end_matches('.'),
            },
        );
        set(
            hwnd,
            TEST,
            if self.setup.testing() {
                locale.text("Stop test recording", "停止测试录音")
            } else {
                locale.text("Test dictation", "测试听写功能")
            },
        );
        set(hwnd, TEST_RESULT, &self.setup.test_result);
        self.refresh_controls(hwnd);
        self.arrange(hwnd);
    }

    fn show_error(&mut self, hwnd: HWND, error: String) {
        // A MessageBox would pump a nested loop, losing tray Stop and timer
        // messages. Keep the error visible through later login refreshes.
        self.setup.test_failed = true;
        self.setup.test_result = error;
        set(hwnd, TEST_RESULT, &self.setup.test_result);
        self.arrange(hwnd);
    }

    fn available(&self, id: i32) -> bool {
        let testing = self.setup.testing();
        let enabled = self.config.settings.cloud_dictation == Some(true);
        match id {
            TEST => {
                !self.recording
                    && enabled
                    && !self.setup.stopping()
                    && (!self.setup.busy() || testing)
            }
            DICTIONARY => !self.recording && enabled && !self.setup.busy(),
            HOTKEY | CONSENT | RESTART_NOW => !self.recording && !testing,
            IDOK => !testing && !self.save_pending,
            _ => true,
        }
    }

    fn refresh_controls(&self, hwnd: HWND) {
        for id in [TEST, DICTIONARY, HOTKEY, CONSENT, RESTART_NOW, IDOK] {
            enable(hwnd, id, self.available(id));
        }
    }

    fn save_consent(
        &mut self,
        hwnd: HWND,
        enabled: bool,
        proxy: Option<ProxySettings>,
    ) -> Result<(), String> {
        let mut settings = self.config.settings.clone();
        settings.cloud_dictation = Some(enabled);
        if let Some(proxy) = &proxy {
            settings.proxy = proxy.clone();
        }
        self.config
            .save(settings)
            .map_err(|error| error.restart_message(&self.config))?;
        if let Some(proxy) = proxy {
            set(hwnd, PROXY_URL, proxy.url.as_str());
            check(hwnd, PROXY_ON, proxy.enabled);
        }
        self.setup = Setup::default();
        self.check_login();
        self.refresh_setup(hwnd);
        self.refresh_network(hwnd);
        Ok(())
    }

    fn current_dictation_settings(&self, hwnd: HWND) -> Result<Settings, String> {
        let locale = self.config.locale;
        let current = Config::load_for(self.config.path.clone(), Some(locale));
        if let Some(error) = current.error {
            return Err(error);
        }
        current.settings.require_dictation(locale)?;
        self.dictation_settings(hwnd, current.settings)
    }

    fn test(&mut self, hwnd: HWND) -> Result<(), String> {
        let settings = if self.setup.testing() {
            self.config.settings.clone()
        } else {
            self.current_dictation_settings(hwnd)?
        };
        self.setup.test(settings, self.config.locale);
        self.refresh_setup(hwnd);
        Ok(())
    }

    fn set_devices(&mut self, hwnd: HWND, devices: Result<Vec<audio::InputDevice>, String>) {
        let selected = self
            .selected_device(hwnd)
            .unwrap_or(&self.config.settings.device)
            .clone();
        let locale = self.config.locale;
        let mut items = vec![(None, locale.text("System default", "系统默认").to_owned())];
        if let Ok(devices) = devices {
            items.extend(
                devices
                    .into_iter()
                    .map(|device| (Some(device.id), device.label)),
            );
        }
        if let Some(id) = selected
            .as_ref()
            .filter(|id| !items.iter().any(|(key, _)| key.as_ref() == Some(*id)))
        {
            items.push((
                Some(id.clone()),
                locale
                    .text("Saved microphone (unavailable)", "所选麦克风（不可用）")
                    .to_owned(),
            ));
        }
        unsafe {
            SendDlgItemMessageW(hwnd, DEVICE, CB_RESETCONTENT, 0, 0);
        }
        self.devices.clear();
        for (id, label) in items {
            add_combo_item(hwnd, DEVICE, &label);
            self.devices.push(id);
        }
        let index = self
            .devices
            .iter()
            .position(|id| *id == selected)
            .unwrap_or_default();
        unsafe {
            SendDlgItemMessageW(hwnd, DEVICE, CB_SETCURSEL, index, 0);
        }
    }

    fn selected_device(&self, hwnd: HWND) -> Option<&Option<String>> {
        let index = unsafe { SendDlgItemMessageW(hwnd, DEVICE, CB_GETCURSEL, 0, 0) };
        self.devices.get(index as usize)
    }

    fn selected_language(&self, hwnd: HWND) -> Option<Language> {
        let index = unsafe { SendDlgItemMessageW(hwnd, LANGUAGE, CB_GETCURSEL, 0, 0) };
        Language::OPTIONS.get(index as usize).copied()
    }

    fn refresh_restart_hint(&self, hwnd: HWND) {
        let changed = self
            .selected_language(hwnd)
            .is_some_and(|language| language != self.config.settings.language);
        set(
            hwnd,
            RESTART_HINT,
            if changed {
                self.config.locale.language_changed()
            } else {
                ""
            },
        );
        unsafe {
            ShowWindow(
                GetDlgItem(hwnd, RESTART_NOW),
                if changed { SW_SHOW } else { SW_HIDE },
            );
        }
        relayout(hwnd);
    }

    fn capturing(&self) -> bool {
        self.suspended.is_some()
    }

    fn start_capture(&mut self, hwnd: HWND) {
        if self.capturing() {
            return;
        }
        // Keep a placeholder so capture state survives an unregistered shortcut.
        let binding = self.shortcuts.active.take().unwrap_or(Binding {
            id: 0,
            hotkey: self.hotkey,
        });
        if binding.id != 0 {
            unsafe { UnregisterHotKey(self.owner, binding.id) };
        }
        self.suspended = Some(binding);
        set(
            hwnd,
            HOTKEY,
            self.config.locale.text(
                "Press a shortcut… (Esc to cancel)",
                "请按下快捷键…（Esc 取消）",
            ),
        );
    }

    /// Handles a key press while capturing. Returns true when capture ended.
    fn capture_key(&mut self, hwnd: HWND, key: u32) -> bool {
        let modifiers = held_modifiers();
        if key == u32::from(VK_ESCAPE) {
            self.end_capture(hwnd, None);
            return true;
        }
        let locale = self.config.locale;
        if is_modifier(key) {
            if modifiers != 0 {
                set(
                    hwnd,
                    HOTKEY,
                    &format!("{}…", Hotkey::modifier_prefix(modifiers)),
                );
            }
            return false;
        }
        if let Some(hotkey) = Hotkey::from_key(modifiers, key) {
            self.end_capture(hwnd, Some(hotkey));
            return true;
        }
        let hint = if modifiers == 0 {
            locale.text(
                "Hold Ctrl, Shift, Alt or Win as well",
                "请同时按住 Ctrl、Shift、Alt 或 Win",
            )
        } else {
            locale.text("That key cannot be used", "不支持此按键")
        };
        set(hwnd, HOTKEY, hint);
        false
    }

    fn end_capture(&mut self, hwnd: HWND, hotkey: Option<Hotkey>) {
        let Some(previous) = self.suspended.take() else {
            return;
        };
        if previous.id != 0 {
            self.shortcuts.active.set(
                Binding::register(self.owner, previous.hotkey, previous.id, self.config.locale)
                    .ok(),
            );
        }
        if let Some(hotkey) = hotkey {
            self.hotkey = hotkey;
        }
        set(hwnd, HOTKEY, &self.hotkey.to_string());
    }

    // Freeze just the draft while the start worker finishes its first read.
    // Cancel and the tray (including Stop) still work. Closing drops the request.
    fn defer_save(&mut self, hwnd: HWND, pending: bool) {
        self.save_pending = pending;
        for id in [
            DEVICE,
            AUTH,
            PROXY_ON,
            PROXY_URL,
            STARTUP,
            LAUNCH_PREVIEW,
            LANGUAGE,
            END_PERIOD,
            REMOVE_FILLERS,
            REDUCE_MOTION,
            AUTO_UPDATE,
        ] {
            enable(hwnd, id, !pending);
        }
        self.refresh_controls(hwnd);
    }

    fn save(&mut self, hwnd: HWND) -> Result<(), String> {
        let locale = self.config.locale;
        self.end_capture(hwnd, None);
        let hotkey = self.hotkey;
        let mut settings = self.dictation_settings(hwnd, self.config.settings.clone())?;
        if let Some(language) = self.selected_language(hwnd) {
            settings.language = language;
        }
        settings.end_period = checked(hwnd, END_PERIOD);
        settings.remove_fillers = checked(hwnd, REMOVE_FILLERS);

        let active = self.shortcuts.active.get();
        let reserved = self.shortcuts.reserved.get();
        let registered = [active, reserved];
        let existing = registered
            .into_iter()
            .flatten()
            .find(|b| b.hotkey == hotkey);
        let next = match existing {
            Some(binding) => binding,
            None => {
                let id = (1..=3)
                    .find(|id| !registered.into_iter().flatten().any(|b| b.id == *id))
                    .unwrap();
                Binding::register(self.owner, hotkey, id, locale)?
            }
        };
        let result = self.save_changes(
            settings,
            checked(hwnd, STARTUP),
            TraySettings {
                hotkey,
                show_launch_preview: checked(hwnd, LAUNCH_PREVIEW),
                reduce_motion: checked(hwnd, REDUCE_MOTION),
                check_updates: checked(hwnd, AUTO_UPDATE),
            },
        );
        if let Err(error) = result {
            if existing.is_none() {
                unsafe {
                    UnregisterHotKey(self.owner, next.id);
                }
            }
            return Err(error);
        }
        if let Some(old) = reserved
            && old.id != next.id
        {
            unsafe {
                UnregisterHotKey(self.owner, old.id);
            }
        }
        self.shortcuts
            .reserved
            .set(Some(next).filter(|b| active.is_none_or(|a| b.id != a.id)));
        if !self.recording {
            self.shortcuts.activate_reserved(self.owner);
        }
        Ok(())
    }

    fn dictation_settings(&self, hwnd: HWND, mut settings: Settings) -> Result<Settings, String> {
        let locale = self.config.locale;
        if let Some(device) = self.selected_device(hwnd) {
            settings.device = device.clone();
        }
        let auth = get(hwnd, AUTH);
        settings.auth_path = (!auth.trim().is_empty()).then(|| PathBuf::from(auth.trim()));
        if settings
            .auth_path
            .as_ref()
            .is_some_and(|path| !path.is_absolute())
        {
            return Err(locale.text("Enter an absolute Codex auth-file path, or leave it blank for automatic discovery.", "请输入 Codex 登录文件的绝对路径，留空则自动查找").into());
        }
        settings.proxy = read_proxy(hwnd, locale)?;
        Ok(settings)
    }

    fn save_changes(
        &mut self,
        settings: Settings,
        startup: bool,
        tray: TraySettings,
    ) -> Result<(), String> {
        let locale = self.config.locale;
        let desired = if startup {
            Some(self.command.as_str())
        } else {
            self.startup
                .as_deref()
                .filter(|command| *command != self.command)
        };
        let changed = desired != self.startup.as_deref();
        if changed {
            write_startup(desired).map_err(|error| {
                let hint = locale.text(
                    "Could not change Start with Windows.",
                    "无法修改开机自启动设置",
                );
                format!("{hint} {error}")
            })?;
        }
        let check_updates = tray.check_updates;
        if let Err(error) = self.config.save_tray(settings, tray) {
            let message = match error {
                SaveError::ChangedOnDisk => locale
                    .text(
                        "Settings changed on disk. Close and reopen this dialog before saving.",
                        "设置已被修改，请关闭并重新打开此窗口后再保存",
                    )
                    .into(),
                SaveError::Message(message) => message,
            };
            if changed && let Err(restore) = write_startup(self.startup.as_deref()) {
                let hint = locale.text(
                    "Could not restore Start with Windows.",
                    "无法恢复开机自启动设置",
                );
                return Err(format!("{message}\n{hint} {restore}"));
            }
            return Err(message);
        }
        self.updates.set_enabled(check_updates);
        Ok(())
    }
}

thread_local! {
    static MODAL_OWNER: Cell<HWND> = const { Cell::new(null_mut()) };
}

// Consent and dictionary are idle-only modal tasks. The outer dispatch is
// paused until they return, so a direct tray callback must raise the child.
pub(super) fn modal_active() -> bool {
    !MODAL_OWNER.get().is_null()
}

pub(super) fn activate_modal() -> bool {
    let owner = MODAL_OWNER.get();
    if owner.is_null() {
        return false;
    }
    unsafe {
        SetForegroundWindow(GetLastActivePopup(owner));
    }
    true
}

fn modal(owner: HWND, resource: usize, proc: DLGPROC, data: LPARAM) -> isize {
    let previous = MODAL_OWNER.replace(owner);
    let result = unsafe { DialogBoxParamW(instance(), resource as *const u16, owner, proc, data) };
    MODAL_OWNER.set(previous);
    result
}

struct ConsentDialog {
    theme: Theme,
    locale: Locale,
    proxy: ProxySettings,
    network: NetworkCheck,
}

fn arrange_consent(_: HWND, layout: &mut Layout) {
    let failed = layout.flags & NETWORK_FAILED != 0;
    layout.section(DICTATION_GROUP, Glyph::Dictation, None);
    layout.note(201, Role::Note, Column::Labels);
    layout.end_section();
    layout.section(CONNECTION_GROUP, Glyph::Connection, None);
    layout.checked_field(PROXY_ON, PROXY_URL, Role::Edit);
    layout.gap();
    layout.buttons(CHECK_PROXY, CHECK_CHATGPT, true);
    layout.gap();
    let role = if failed { Role::Error } else { Role::Note };
    if !layout.note(NETWORK_STATUS, role, Column::Labels) {
        layout.note(202, Role::Note, Column::Labels);
    }
    layout.end_section();
    layout.footer(&[], &[(IDNO, Role::Footer), (IDYES, Role::Footer)]);
}

fn arrange_network(hwnd: HWND, network: &NetworkCheck) {
    let flags = if network.failed { NETWORK_FAILED } else { 0 };
    dialog_ui::set_flags(hwnd, flags);
    relayout(hwnd);
}

pub fn ask_consent(
    owner: HWND,
    proxy: ProxySettings,
    locale: Locale,
    theme: Theme,
) -> Result<Option<(bool, ProxySettings)>, String> {
    let dialog = RefCell::new(ConsentDialog {
        theme,
        locale,
        proxy,
        network: NetworkCheck::default(),
    });
    let result = modal(
        owner,
        101,
        Some(consent_proc),
        std::ptr::from_ref(&dialog) as LPARAM,
    );
    match result as i32 {
        IDYES | IDNO => Ok(Some((result == IDYES as isize, dialog.into_inner().proxy))),
        -1 => Err(io::Error::last_os_error().to_string()),
        _ => Ok(None),
    }
}

unsafe extern "system" fn consent_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    if msg == WM_INITDIALOG {
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, lp) };
    }
    let data = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<ConsentDialog>;
    if data.is_null() {
        return 0;
    }
    let Ok(mut guard) = (unsafe { &*data }).try_borrow_mut() else {
        return 0;
    };
    let state = &mut *guard;
    let locale = state.locale;
    match msg {
        WM_INITDIALOG => {
            dialog_ui::attach(hwnd, arrange_consent, state.theme);
            unsafe {
                SetWindowTextW(
                    hwnd,
                    wide(locale.text("Dictation setup", "听写设置")).as_ptr(),
                )
            };
            set(hwnd, DICTATION_GROUP, locale.text("Dictation", "听写"));
            set(
                hwnd,
                CONNECTION_GROUP,
                locale.text("Connection", "网络与登录"),
            );
            set(hwnd, dialog_ui::CLOSE, locale.text("Close", "关闭"));
            set(hwnd, 201, setup::consent_text(locale));
            set(hwnd, 202, setup::availability_hint(locale));
            set(
                hwnd,
                PROXY_ON,
                locale.text("Use network proxy", "使用网络代理"),
            );
            set(hwnd, PROXY_URL, state.proxy.url.as_str());
            check(hwnd, PROXY_ON, state.proxy.enabled);
            label_network_buttons(hwnd, locale);
            set(
                hwnd,
                IDYES,
                locale.text("Enable cloud dictation", "启用云端听写"),
            );
            set(
                hwnd,
                IDNO,
                locale.text("Continue without dictation", "继续使用，暂不启用听写"),
            );
            dialog_ui::show(hwnd);
            unsafe {
                SetFocus(GetDlgItem(hwnd, IDNO));
                SetTimer(hwnd, 1, 50, None);
            }
            0
        }
        WM_TIMER => {
            if state.network.poll(locale) {
                render_network(hwnd, &state.network, "");
                arrange_network(hwnd, &state.network);
            }
            1
        }
        WM_COMMAND => match (wp & 0xffff) as i32 {
            CHECK_PROXY | CHECK_CHATGPT => {
                start_check(hwnd, &mut state.network, (wp & 0xffff) as i32, locale);
                arrange_network(hwnd, &state.network);
                1
            }
            id @ (IDYES | IDNO) => {
                match read_proxy(hwnd, locale) {
                    Ok(proxy) => state.proxy = proxy,
                    Err(error) if id == IDYES => {
                        set(hwnd, NETWORK_STATUS, &error);
                        state.network.failed = true;
                        arrange_network(hwnd, &state.network);
                        return 1;
                    }
                    Err(_) => {}
                }
                unsafe { EndDialog(hwnd, id as isize) };
                1
            }
            IDCANCEL => {
                unsafe { EndDialog(hwnd, IDCANCEL as isize) };
                1
            }
            _ => 0,
        },
        _ => 0,
    }
}

fn read_proxy(hwnd: HWND, locale: Locale) -> Result<ProxySettings, String> {
    Ok(ProxySettings {
        url: parse_proxy_url(&get(hwnd, PROXY_URL), locale)?,
        enabled: checked(hwnd, PROXY_ON),
    })
}

fn label_network_buttons(hwnd: HWND, locale: Locale) {
    set(hwnd, CHECK_PROXY, NetworkTarget::Proxy.label(locale));
    set(hwnd, CHECK_CHATGPT, NetworkTarget::ChatGpt.label(locale));
}

fn start_check(hwnd: HWND, check: &mut NetworkCheck, command: i32, locale: Locale) {
    let target = if command == CHECK_PROXY {
        NetworkTarget::Proxy
    } else {
        NetworkTarget::ChatGpt
    };
    let proxy = if command == CHECK_CHATGPT && !checked(hwnd, PROXY_ON) {
        Ok(ProxySettings::default())
    } else {
        read_proxy(hwnd, locale)
    };
    match proxy {
        Ok(proxy) => {
            check.start(proxy, target, locale);
            render_network(hwnd, check, "");
        }
        Err(error) => {
            check.failed = true;
            set(hwnd, NETWORK_STATUS, &error);
        }
    }
}

fn render_network(hwnd: HWND, check: &NetworkCheck, hint: &str) {
    let status = if check.status.is_empty() {
        hint
    } else {
        &check.status
    };
    set(hwnd, NETWORK_STATUS, status);
    enable(hwnd, CHECK_PROXY, !check.checking());
    enable(hwnd, CHECK_CHATGPT, !check.checking());
}

pub(super) fn dictionary_label(locale: Locale) -> &'static str {
    locale.text("ChatGPT Voice Dictionary…", "ChatGPT 听写词典…")
}

pub(super) fn saved_dictionary_settings(path: PathBuf, locale: Locale) -> Result<Settings, String> {
    let config = Config::load_for(path, Some(locale));
    if config.error.is_some() {
        return Err(locale.text(
            "Could not load the Voice Dictionary settings. Check config/dflow.toml and try again.",
            "无法加载听写词典设置，请检查 config/dflow.toml 后重试",
        ).into());
    }
    config.settings.require_dictation(locale).map_err(|_| {
        locale.text(
            "To use the Voice Dictionary, enable cloud dictation in Settings.",
            "请在设置中启用云端听写，再打开听写词典",
        )
    })?;
    Ok(config.settings)
}

struct DictionaryDialog {
    path: PathBuf,
    settings: Settings,
    locale: Locale,
    setup: Setup,
}

const WORDS: i32 = 101;
const WORD: i32 = 102;
const ADD: i32 = 103;
const REMOVE: i32 = 104;
const RELOAD: i32 = 105;
const DICTIONARY_STATUS: i32 = 202;

fn arrange_dictionary(_: HWND, layout: &mut Layout) {
    layout.space(12);
    layout.note(201, Role::Note, Column::Labels);
    layout.gap();
    layout.list(WORDS, 194);
    layout.gap();
    layout.edit_and_button(WORD, ADD);
    layout.gap();
    layout.note(DICTIONARY_STATUS, Role::Note, Column::Labels);
    layout.end_section();
    layout.footer(&[REMOVE, RELOAD], &[(IDCANCEL, Role::Footer)]);
}

pub(super) fn open_dictionary(
    owner: HWND,
    path: PathBuf,
    settings: Settings,
    locale: Locale,
) -> Result<(), String> {
    let dialog = RefCell::new(DictionaryDialog {
        path,
        settings,
        locale,
        setup: Setup::default(),
    });
    let result = modal(
        owner,
        102,
        Some(dictionary_proc),
        std::ptr::from_ref(&dialog) as LPARAM,
    );
    if result == -1 {
        Err(locale
            .text(
                "Could not open the Voice Dictionary. Try again from Settings.",
                "无法打开听写词典，请在设置中重试",
            )
            .into())
    } else {
        Ok(())
    }
}

unsafe extern "system" fn dictionary_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    if msg == WM_INITDIALOG {
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, lp) };
    }
    let data =
        unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<DictionaryDialog>;
    if data.is_null() {
        return 0;
    }
    let Ok(mut guard) = (unsafe { &*data }).try_borrow_mut() else {
        return 0;
    };
    let state = &mut *guard;
    match msg {
        WM_INITDIALOG => {
            let locale = state.locale;
            dialog_ui::attach(hwnd, arrange_dictionary, Theme::Warm);
            set(hwnd, dialog_ui::CLOSE, locale.text("Close", "关闭"));
            unsafe {
                SetWindowTextW(
                    hwnd,
                    wide(locale.text("ChatGPT Voice Dictionary", "ChatGPT 听写词典")).as_ptr(),
                );
                SetTimer(hwnd, 1, 50, None);
            }
            set(hwnd, 201, setup::dictionary_disclosure(locale));
            set(hwnd, ADD, locale.text("Add", "添加"));
            set(hwnd, REMOVE, locale.text("Remove selected", "移除所选词条"));
            set(hwnd, RELOAD, locale.text("Reload", "重新加载"));
            set(hwnd, IDCANCEL, locale.text("Close", "关闭"));
            state.request(hwnd, None);
            dialog_ui::show(hwnd);
            1
        }
        WM_TIMER => {
            if state.setup.poll(state.locale) {
                state.refresh(hwnd);
            }
            1
        }
        WM_COMMAND => {
            match (wp & 0xffff) as i32 {
                IDCANCEL => {
                    unsafe { EndDialog(hwnd, 0) };
                }
                RELOAD => state.request(hwnd, None),
                ADD => state.request(hwnd, Some(Change::Add(get(hwnd, WORD)))),
                REMOVE => {
                    let selected = unsafe { SendDlgItemMessageW(hwnd, WORDS, LB_GETCURSEL, 0, 0) };
                    let entry = state
                        .setup
                        .dictionary
                        .as_ref()
                        .and_then(|dictionary| dictionary.words.get(selected as usize));
                    if let Some(entry) = entry {
                        state.request(hwnd, Some(Change::Remove(entry.id.clone())));
                    }
                }
                _ => return 0,
            }
            1
        }
        _ => 0,
    }
}

impl DictionaryDialog {
    fn request(&mut self, hwnd: HWND, change: Option<Change>) {
        let path = self.path.clone();
        let locale = self.locale;
        // Keep the entry path's auth file and proxy, but check the saved
        // consent again on the worker before every operation.
        self.setup
            .dictionary_if(self.settings.clone(), locale, change, move || {
                saved_dictionary_settings(path, locale).map(|_| ())
            });
        self.refresh(hwnd);
    }

    fn refresh(&self, hwnd: HWND) {
        unsafe { SendDlgItemMessageW(hwnd, WORDS, LB_RESETCONTENT, 0, 0) };
        let mut status = self.setup.dictionary_status.clone();
        let ready = self.setup.dictionary.is_some();
        if let Some(dictionary) = &self.setup.dictionary {
            for entry in &dictionary.words {
                unsafe {
                    SendDlgItemMessageW(
                        hwnd,
                        WORDS,
                        LB_ADDSTRING,
                        0,
                        wide(&entry.text).as_ptr() as LPARAM,
                    )
                };
            }
            status.push_str(
                &self
                    .locale
                    .text(
                        " · Up to {count} characters per entry",
                        " · 每个词条最多 {count} 个字符",
                    )
                    .replace("{count}", &dictionary.max_entry_utf16_units.to_string()),
            );
        }
        set(hwnd, DICTIONARY_STATUS, &status);
        enable(hwnd, ADD, ready);
        enable(hwnd, REMOVE, ready);
        enable(hwnd, RELOAD, !self.setup.busy());
        relayout(hwnd);
    }
}

fn held_modifiers() -> u32 {
    let down = |key: u16| unsafe { GetKeyState(i32::from(key)) } < 0;
    [
        (VK_CONTROL, 2),
        (VK_SHIFT, 4),
        (VK_MENU, 1),
        (VK_LWIN, 8),
        (VK_RWIN, 8),
    ]
    .into_iter()
    .filter(|(key, _)| down(*key))
    .fold(0, |bits, (_, bit)| bits | bit)
}

fn is_modifier(key: u32) -> bool {
    [
        VK_SHIFT,
        VK_CONTROL,
        VK_MENU,
        VK_LSHIFT,
        VK_RSHIFT,
        VK_LCONTROL,
        VK_RCONTROL,
        VK_LMENU,
        VK_RMENU,
        VK_LWIN,
        VK_RWIN,
    ]
    .into_iter()
    .any(|modifier| u32::from(modifier) == key)
}

/// Subclass of the shortcut button: while capturing, it takes every key
/// (Tab, Esc, Alt combinations) so the dialog does not act on them.
unsafe extern "system" fn hotkey_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    let window = unsafe { &*(data as *const WindowState) };
    let parent = unsafe { GetParent(hwnd) };
    if let Ok(mut dialog) = window.dialog.try_borrow_mut()
        && dialog.capturing()
    {
        match msg {
            WM_GETDLGCODE => return DLGC_WANTALLKEYS as LRESULT,
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                dialog.capture_key(parent, wp as u32);
                return 0;
            }
            WM_KEYUP | WM_SYSKEYUP => {
                if is_modifier(wp as u32) {
                    // Refresh the modifier preview as keys are released.
                    dialog.capture_key(parent, wp as u32);
                }
                return 0;
            }
            WM_CHAR | WM_SYSCHAR | WM_DEADCHAR | WM_SYSDEADCHAR => return 0,
            WM_KILLFOCUS => dialog.end_capture(parent, None),
            _ => {}
        }
    }
    if msg == WM_NCDESTROY {
        unsafe { RemoveWindowSubclass(hwnd, Some(hotkey_proc), id) };
    }
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}

fn enable(hwnd: HWND, id: i32, enabled: bool) {
    unsafe { EnableWindow(GetDlgItem(hwnd, id), enabled.into()) };
}

fn add_combo_item(hwnd: HWND, id: i32, label: &str) {
    unsafe { SendDlgItemMessageW(hwnd, id, CB_ADDSTRING, 0, wide(label).as_ptr() as LPARAM) };
}

fn get(hwnd: HWND, id: i32) -> String {
    let mut data = vec![0; 32768];
    let len = unsafe { GetDlgItemTextW(hwnd, id, data.as_mut_ptr(), data.len() as i32) };
    String::from_utf16_lossy(&data[..len as usize])
}
fn check(hwnd: HWND, id: i32, enabled: bool) {
    unsafe {
        SendDlgItemMessageW(hwnd, id, BM_SETCHECK, usize::from(enabled), 0);
    }
}
fn checked(hwnd: HWND, id: i32) -> bool {
    unsafe { SendDlgItemMessageW(hwnd, id, BM_GETCHECK, 0, 0) != 0 }
}

fn startup_command() -> io::Result<String> {
    let exe = std::env::current_exe()?;
    Ok(format!("\"{}\"", exe.display()))
}

#[derive(Debug, PartialEq, Eq)]
enum StartupMigration {
    Keep,
    Write,
    DeleteLegacy,
}

fn startup_migration(legacy_present: bool, write_succeeded: Option<bool>) -> StartupMigration {
    match (legacy_present, write_succeeded) {
        (true, None) => StartupMigration::Write,
        (true, Some(true)) => StartupMigration::DeleteLegacy,
        _ => StartupMigration::Keep,
    }
}

pub(super) fn migrate_startup() {
    let mut size = 0;
    let legacy_present = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(RUN_KEY).as_ptr(),
            wide(LEGACY_RUN_NAME).as_ptr(),
            RRF_RT_ANY | RRF_NOEXPAND,
            null_mut(),
            null_mut(),
            &mut size,
        ) == 0
    };
    if startup_migration(legacy_present, None) != StartupMigration::Write {
        return;
    }
    let written = startup_command().and_then(|command| write_startup(Some(&command)));
    if startup_migration(legacy_present, Some(written.is_ok())) == StartupMigration::DeleteLegacy {
        delete_startup(LEGACY_RUN_NAME);
    }
}

fn delete_startup(name: &str) -> u32 {
    unsafe {
        RegDeleteKeyValueW(
            HKEY_CURRENT_USER,
            wide(RUN_KEY).as_ptr(),
            wide(name).as_ptr(),
        )
    }
}

fn read_startup() -> io::Result<Option<String>> {
    let mut data = [0u16; 1024];
    let mut size = size_of_val(&data) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(RUN_KEY).as_ptr(),
            wide(RUN_NAME).as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            data.as_mut_ptr().cast(),
            &mut size,
        )
    };
    match status {
        0 => Ok(Some(
            String::from_utf16_lossy(&data[..size as usize / 2])
                .trim_end_matches('\0')
                .to_owned(),
        )),
        ERROR_FILE_NOT_FOUND => Ok(None),
        error => Err(io::Error::from_raw_os_error(error as i32)),
    }
}

fn write_startup(command: Option<&str>) -> io::Result<()> {
    let (key, name) = (wide(RUN_KEY), wide(RUN_NAME));
    let status = if let Some(command) = command {
        let data = wide(command);
        if data.len() > 261 {
            return Err(io::Error::other(
                "The executable path is too long for Windows startup.",
            ));
        }
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                data.as_ptr().cast(),
                size_of_val(data.as_slice()) as u32,
            )
        }
    } else {
        delete_startup(RUN_NAME)
    };
    match status {
        0 => Ok(()),
        ERROR_FILE_NOT_FOUND if command.is_none() => Ok(()),
        error => Err(io::Error::from_raw_os_error(error as i32)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_migration_leaves_an_absent_legacy_value_alone() {
        assert_eq!(startup_migration(false, None), StartupMigration::Keep);
    }

    #[test]
    fn startup_migration_deletes_the_legacy_value_after_a_successful_write() {
        assert_eq!(startup_migration(true, None), StartupMigration::Write);
        assert_eq!(
            startup_migration(true, Some(true)),
            StartupMigration::DeleteLegacy
        );
    }

    #[test]
    fn startup_migration_keeps_the_legacy_value_after_a_failed_write() {
        assert_eq!(startup_migration(true, Some(false)), StartupMigration::Keep);
    }

    #[test]
    fn tray_dictionary_requires_current_saved_consent_and_uses_the_running_locale() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("dflow.toml");
        for locale in [Locale::English, Locale::SimplifiedChinese] {
            let load = || saved_dictionary_settings(path.clone(), locale);
            for input in ["", "[transcription]\ncloud_dictation = false", "[invalid"] {
                std::fs::write(&path, input).unwrap();
                let error = load().err().unwrap();
                assert!(error.contains(locale.text("Voice Dictionary", "听写词典")));
                assert!(error.contains(if input == "[invalid" {
                    "config/dflow.toml"
                } else {
                    locale.text("Settings", "设置")
                }));
                assert_eq!(std::fs::read_to_string(&path).unwrap(), input);
            }
            std::fs::write(&path, "[transcription]\ncloud_dictation = true\n[proxy]\nenabled = true\nurl = 'http://127.0.0.1:12345'").unwrap();
            let saved = load().unwrap();
            assert!(saved.proxy.enabled);
            assert_eq!(saved.proxy.url.port(), Some(12345));
        }
    }

    #[test]
    fn microphone_scan_preserves_system_default_selected_during_scan() {
        let root = tempfile::tempdir().unwrap();
        let (_, scan) = mpsc::channel();
        let mut dialog = Dialog {
            owner: null_mut(),
            config: Config::load(root.path().join("dflow.toml")),
            shortcuts: Rc::default(),
            recording: false,
            reading: false,
            save_pending: false,
            hotkey: Hotkey::default(),
            suspended: None,
            command: String::new(),
            startup: None,
            devices: Vec::new(),
            scan: Some(scan),
            setup: Setup::default(),
            network: NetworkCheck::default(),
            updates: UpdateService::new(
                root.path().join("config/dflow.toml"),
                Locale::English,
                true,
            ),
            update: UpdateState::default(),
            wizard: false,
            level: LevelHistory::default(),
        };
        dialog.config.settings.device = Some("saved".into());
        let hwnd =
            unsafe { CreateDialogParamW(instance(), 100usize as *const u16, null_mut(), None, 0) };
        assert!(!hwnd.is_null());
        dialog.set_devices(hwnd, Ok(Vec::new()));
        assert_eq!(dialog.selected_device(hwnd), Some(&Some("saved".into())));

        unsafe { SendDlgItemMessageW(hwnd, DEVICE, CB_SETCURSEL, 0, 0) };
        dialog.set_devices(
            hwnd,
            Ok(vec![audio::InputDevice {
                id: "saved".into(),
                label: "Saved microphone".into(),
            }]),
        );
        assert_eq!(dialog.selected_device(hwnd), Some(&None));
        unsafe { DestroyWindow(hwnd) };
    }

    fn assert_general(hwnd: HWND, dpi: i32, restart: bool, checking: bool) {
        use windows_sys::Win32::Foundation::RECT;
        let rect = |id| unsafe {
            let mut bounds = RECT::default();
            assert_ne!(GetWindowRect(GetDlgItem(hwnd, id), &mut bounds), 0);
            bounds
        };
        let language = rect(LANGUAGE);
        let row = language.bottom - language.top;
        let start = rect(STARTUP);
        let motion = rect(REDUCE_MOTION);
        let left = rect(LANGUAGE_LABEL).left;
        for (first, second) in [(start, rect(LAUNCH_PREVIEW)), (motion, rect(AUTO_UPDATE))] {
            assert_eq!((first.left, second.left), (left, language.left));
            assert_eq!((first.top, first.bottom), (second.top, second.bottom));
            assert_eq!(first.bottom - first.top, row);
        }
        if restart {
            let hint = rect(RESTART_HINT);
            assert!(language.bottom <= hint.top && hint.bottom <= start.top);
            assert_eq!(hint.left, language.left);
        } else {
            assert_eq!(start.top - language.top, motion.top - start.top);
        }
        let spacing = match (dpi, row) {
            (96, 28) => 36,
            (144, 42) => 54,
            (96, 25) => 29,
            (144, 38) => 44,
            _ => panic!("Unexpected row height {row} at {dpi} dpi"),
        };
        assert_eq!(motion.top - start.top, spacing);
        if !get(hwnd, UPDATE_STATUS).is_empty() {
            let status = rect(UPDATE_STATUS);
            assert_eq!(status.left, left);
            assert!(status.top >= motion.bottom && status.bottom <= rect(VERSION_LABEL).top);
        }
        let version = rect(VERSION_LABEL);
        let check = rect(CHECK_UPDATE);
        assert_eq!(version.left, left);
        assert_eq!(version.right, check.left);
        assert_eq!((version.top, check.top), (rect(IDOK).top, rect(IDOK).top));
        let mut order = vec![
            LANGUAGE,
            STARTUP,
            LAUNCH_PREVIEW,
            REDUCE_MOTION,
            AUTO_UPDATE,
        ];
        if !checking {
            order.push(CHECK_UPDATE);
        }
        if restart {
            order.push(RESTART_NOW);
        }
        order.extend([IDCANCEL, IDOK]);
        for ids in order.windows(2) {
            unsafe {
                let (from, to) = (GetDlgItem(hwnd, ids[0]), GetDlgItem(hwnd, ids[1]));
                assert_eq!(GetNextDlgTabItem(hwnd, from, 0), to, "Tab {ids:?}");
                assert_eq!(GetNextDlgTabItem(hwnd, to, 1), from, "Shift+Tab {ids:?}");
            }
        }
        dialog_ui::assert_layout(hwnd);
    }

    #[test]
    fn settings_dialog_displays_and_saves_the_shared_language() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("dflow.toml");
        std::fs::write(&path, "[ui]\nlanguage = \"zh-CN\"\n").unwrap();
        let (_, scan) = mpsc::channel();
        let dialog = Dialog {
            owner: null_mut(),
            config: Config::load(path.clone()),
            shortcuts: Rc::new(Shortcuts {
                active: Cell::new(Some(Binding {
                    id: 1,
                    hotkey: Hotkey::default(),
                })),
                ..Default::default()
            }),
            recording: false,
            reading: false,
            save_pending: false,
            hotkey: Hotkey::default(),
            suspended: None,
            command: String::new(),
            startup: None,
            devices: Vec::new(),
            scan: Some(scan),
            setup: Setup::default(),
            network: NetworkCheck::default(),
            updates: UpdateService::new(
                directory.path().join("config/dflow.toml"),
                Locale::English,
                true,
            ),
            update: UpdateState::default(),
            wizard: false,
            level: LevelHistory::default(),
        };
        let window = Window::create(dialog).unwrap();
        let hwnd = window.hwnd();
        assert_ne!(
            unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_APPWINDOW,
            0
        );
        dialog_ui::assert_layout(hwnd);
        assert_eq!(get(hwnd, LANGUAGE_LABEL), "界面语言");
        assert_eq!(get(hwnd, STARTUP), "开机自启动");
        assert_eq!(get(hwnd, PROXY_ON), "使用网络代理");
        assert_eq!(get(hwnd, LAUNCH_PREVIEW), "启动时显示提示");
        assert_eq!(get(hwnd, REDUCE_MOTION), "减少动态效果");
        assert_eq!(get(hwnd, AUTO_UPDATE), "自动检查更新");
        assert!(checked(hwnd, AUTO_UPDATE));
        assert!(!checked(hwnd, REDUCE_MOTION));
        dialog_ui::assert_layout(hwnd);
        assert_eq!(get(hwnd, END_PERIOD), "在听写结果末尾添加句号");
        assert!(!checked(hwnd, END_PERIOD));
        assert_eq!(get(hwnd, REMOVE_FILLERS), "过滤“um”和“uh”");
        assert!(checked(hwnd, REMOVE_FILLERS));
        assert_eq!(
            unsafe { GetNextDlgTabItem(hwnd, GetDlgItem(hwnd, END_PERIOD), 0) },
            unsafe { GetDlgItem(hwnd, REMOVE_FILLERS) }
        );
        assert_ne!(
            unsafe {
                windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(GetDlgItem(
                    hwnd, END_PERIOD,
                ))
            },
            0
        );
        assert_eq!(get(hwnd, RESTART_HINT), "");
        assert_eq!(
            unsafe { SendDlgItemMessageW(hwnd, LANGUAGE, CB_GETCURSEL, 0, 0) },
            2
        );

        let select_language = |index| unsafe {
            SendDlgItemMessageW(hwnd, LANGUAGE, CB_SETCURSEL, index, 0);
            SendMessageW(
                hwnd,
                WM_COMMAND,
                (CBN_SELCHANGE as usize) << 16 | LANGUAGE as usize,
                0,
            );
        };
        let restart_shown = || unsafe {
            GetWindowLongW(GetDlgItem(hwnd, RESTART_NOW), GWL_STYLE) as u32 & WS_VISIBLE != 0
        };
        assert!(!restart_shown());
        dialog_ui::set_dpi(hwnd, 96);
        assert_general(hwnd, 96, false, false);
        select_language(1);
        assert_eq!(get(hwnd, RESTART_HINT), "界面语言将在重启后生效");
        assert_eq!(get(hwnd, RESTART_NOW), "立即重启");
        assert!(restart_shown());
        assert_general(hwnd, 96, true, false);
        let (session, _updates) = audio::Session::test_channel();
        window.sync_recording(Some(&session));
        for id in [HOTKEY, CONSENT, RESTART_NOW] {
            assert_eq!(unsafe { IsWindowEnabled(GetDlgItem(hwnd, id)) }, 0);
            unsafe {
                SendMessageW(hwnd, WM_COMMAND, id as WPARAM, 0);
            }
        }
        assert_eq!(window.hwnd(), hwnd);
        assert!(!window.state.dialog.borrow().capturing());
        assert_ne!(unsafe { IsWindowEnabled(GetDlgItem(hwnd, IDOK)) }, 0);
        window.sync_recording(None);
        assert_ne!(unsafe { IsWindowEnabled(GetDlgItem(hwnd, RESTART_NOW)) }, 0);
        select_language(2);
        assert_eq!(get(hwnd, RESTART_HINT), "");
        assert!(!restart_shown());
        select_language(1);
        unsafe { SendDlgItemMessageW(hwnd, REMOVE_FILLERS, BM_CLICK, 0, 0) };
        assert!(!checked(hwnd, REMOVE_FILLERS));
        assert!(Config::load(path.clone()).settings.remove_fillers);
        unsafe { SendDlgItemMessageW(hwnd, END_PERIOD, BM_CLICK, 0, 0) };
        assert!(checked(hwnd, END_PERIOD));
        unsafe { SendDlgItemMessageW(hwnd, REDUCE_MOTION, BM_CLICK, 0, 0) };
        assert!(checked(hwnd, REDUCE_MOTION));
        unsafe {
            SendDlgItemMessageW(hwnd, AUTO_UPDATE, BM_CLICK, 0, 0);
            SendDlgItemMessageW(hwnd, LAUNCH_PREVIEW, BM_CLICK, 0, 0);
        }
        let saved = Config::load(path.clone());
        assert_eq!(saved.tray_launch_preview(), Ok(true));
        assert_eq!(saved.tray_check_updates(), Ok(true));
        assert_eq!(saved.tray_reduce_motion(), Ok(false));
        let mut dialog = window.state.dialog.borrow_mut();
        dialog.save(hwnd).unwrap();
        assert_eq!(dialog.config.locale, Locale::SimplifiedChinese);
        dialog.config = Config::load(path);
        assert!(dialog.config.settings.end_period);
        assert!(!dialog.config.settings.remove_fillers);
        dialog.populate(hwnd);
        assert_eq!(get(hwnd, LANGUAGE_LABEL), "Interface language");
        assert_eq!(get(hwnd, STARTUP), "Start with Windows");
        assert_eq!(get(hwnd, REDUCE_MOTION), "Reduce motion");
        assert_eq!(get(hwnd, AUTO_UPDATE), "Check for updates automatically");
        assert!(!checked(hwnd, AUTO_UPDATE));
        assert!(!checked(hwnd, LAUNCH_PREVIEW));
        assert!(checked(hwnd, REDUCE_MOTION));
        dialog_ui::assert_layout(hwnd);
        assert_eq!(get(hwnd, END_PERIOD), "Add a period at the end");
        assert_eq!(get(hwnd, REMOVE_FILLERS), "Remove “um” and “uh”");
        assert!(!checked(hwnd, REMOVE_FILLERS));
        assert!(checked(hwnd, END_PERIOD));
        drop(dialog);
        unsafe {
            SendMessageW(hwnd, WM_CLOSE, 0, 0);
        }
        assert!(window.hwnd().is_null());
    }

    #[test]
    fn update_states_fit_settings_in_both_languages() {
        for locale in [Locale::English, Locale::SimplifiedChinese] {
            let directory = tempfile::tempdir().unwrap();
            let mut dialog = Dialog {
                owner: null_mut(),
                config: Config::load_for(directory.path().join("dflow.toml"), Some(locale)),
                shortcuts: Rc::default(),
                recording: false,
                reading: false,
                save_pending: false,
                hotkey: Hotkey::default(),
                suspended: None,
                command: String::new(),
                startup: None,
                devices: Vec::new(),
                scan: None,
                setup: Setup::default(),
                network: NetworkCheck::default(),
                updates: UpdateService::new(
                    directory.path().join("config/dflow.toml"),
                    locale,
                    true,
                ),
                update: UpdateState::Idle,
                wizard: false,
                level: LevelHistory::default(),
            };
            let hwnd = unsafe {
                CreateDialogParamW(instance(), 100usize as *const u16, null_mut(), None, 0)
            };
            assert!(!hwnd.is_null());
            dialog_ui::attach(hwnd, arrange_settings, Theme::Graphite);
            dialog.populate(hwnd);
            assert_eq!(
                get(hwnd, VERSION_LABEL),
                format!(
                    "{} {}",
                    locale.text("Version", "版本"),
                    env!("DFLOW_VERSION")
                )
            );

            for dpi in [96, 144] {
                dialog_ui::set_dpi(hwnd, dpi);
                let (send, receive) = mpsc::channel();
                for (state, button, status, enabled) in [
                    (
                        UpdateState::Idle,
                        locale.text("Check for updates", "检查更新"),
                        "",
                        true,
                    ),
                    (
                        UpdateState::Checking(receive),
                        locale.text("Checking…", "正在检查…"),
                        "",
                        false,
                    ),
                    (
                        UpdateState::completed(Ok(None)),
                        locale.text("Check for updates", "检查更新"),
                        locale.text("DFlow is up to date.", "DFlow 已是最新版本"),
                        true,
                    ),
                    (
                        UpdateState::completed(Ok(Version::parse("3.2.0"))),
                        locale.text("Get DFlow 3.2.0", "获取 DFlow 3.2.0"),
                        "",
                        true,
                    ),
                    (
                        UpdateState::completed(Err(update::error_message(locale).into())),
                        locale.text("Check for updates", "检查更新"),
                        update::error_message(locale),
                        true,
                    ),
                ] {
                    dialog.update = state;
                    dialog.refresh_update(hwnd);
                    dialog.arrange(hwnd);
                    assert_eq!(get(hwnd, CHECK_UPDATE), button);
                    assert_eq!(get(hwnd, UPDATE_STATUS), status);
                    let button = unsafe { GetDlgItem(hwnd, CHECK_UPDATE) };
                    let enabled_on_screen = unsafe {
                        windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(button)
                    };
                    assert_eq!(enabled_on_screen != 0, enabled);
                    dialog_ui::assert_update_action(button, dpi, enabled);
                    for restart in [false, true] {
                        let language = if restart { 1 } else { 0 };
                        unsafe { SendDlgItemMessageW(hwnd, LANGUAGE, CB_SETCURSEL, language, 0) };
                        dialog.refresh_restart_hint(hwnd);
                        assert_general(hwnd, dpi, restart, !enabled);
                    }
                }
                drop(send);
            }
            unsafe { DestroyWindow(hwnd) };
        }
    }
}
