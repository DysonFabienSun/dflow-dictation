pub use crate::stream::Unfinished;
use crate::{
    codex::{Codex, Transcriber, TranscriptionError, login_status},
    config::{Config, Settings},
    locale::Locale,
    log::DictationLog,
    stream::{FRAME_SAMPLES, Recording, RecordingUpdate, SAMPLE_RATE, join},
    transcript::clean_text,
};
use cpal::{
    Device, FromSample, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::{
    io::Cursor,
    path::PathBuf,
    sync::{
        Arc, LazyLock, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering},
        mpsc::{self, Receiver, Sender, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

const RECORDING: u8 = 0;
const STOPPING: u8 = 1;
const CANCELLED: u8 = 2;
const WAV_RATE: u32 = 16_000;
const LEVEL_STALE_AFTER: Duration = Duration::from_millis(100);
const QUIET_FOR: Duration = Duration::from_secs(5);
const MIN_AUDIO_PEAK: f32 = 0.001;
static REQUEST_SLOT: Mutex<()> = Mutex::new(());

pub struct InputDevice {
    pub id: String,
    pub label: String,
}

// CPAL 0.17 caches its WASAPI enumerator process-wide, but its COM apartment
// belongs to the first calling thread. Keep that thread alive across sessions
// and Settings refreshes. Only discovery and stream setup run here.
fn with_audio_host<T: Send + 'static>(
    locale: Locale,
    operation: impl FnOnce(&cpal::Host) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    type Job = Box<dyn FnOnce(&cpal::Host) + Send>;
    static JOBS: LazyLock<Sender<Job>> = LazyLock::new(|| {
        let (send, jobs) = mpsc::channel::<Job>();
        thread::spawn(move || {
            let host = cpal::default_host();
            for job in jobs {
                job(&host);
            }
        });
        send
    });

    let unavailable = locale.text("Could not list microphone inputs.", "无法获取麦克风列表");
    let (reply, result) = mpsc::channel();
    JOBS.send(Box::new(move |host| {
        let _ = reply.send(operation(host));
    }))
    .map_err(|_| unavailable)?;
    result.recv().map_err(|_| unavailable)?
}

pub fn devices(locale: Locale) -> Result<Vec<InputDevice>, String> {
    with_audio_host(locale, move |host| list_devices(host, locale))
}

fn list_devices(host: &cpal::Host, locale: Locale) -> Result<Vec<InputDevice>, String> {
    let mut devices: Vec<_> = host
        .input_devices()
        .map_err(|_| {
            locale
                .text("Could not list microphone inputs.", "无法获取麦克风列表")
                .to_owned()
        })?
        .filter_map(|device| {
            Some(InputDevice {
                id: device.id().ok()?.to_string(),
                label: device.description().ok()?.name().to_owned(),
            })
        })
        .collect();
    devices.sort_by(|left, right| {
        left.label
            .to_lowercase()
            .cmp(&right.label.to_lowercase())
            .then_with(|| left.id.cmp(&right.id))
    });
    Ok(devices)
}

#[derive(Debug)]
pub enum Update {
    RecordingOptions {
        end_period: bool,
        remove_fillers: bool,
    },
    Live,
    QuietInput(bool),
    Reconnecting(bool),
    Finishing,
    Transcript(String),
    Done,
    Failed(String),
}

pub struct Session {
    pub updates: Receiver<Update>,
    settings_read: Receiver<()>,
    state: Arc<AtomicU8>,
    level: Arc<AtomicU32>,
    log: DictationLog,
    kept: Kept,
}

/// Where a session leaves its recording. Every ending except success keeps it,
/// so an ending nobody foresaw cannot lose the dictation. It stays in memory.
#[derive(Clone, Default)]
pub struct Kept(Arc<Mutex<Held>>);

#[derive(Default)]
struct Held {
    previous: Option<Unfinished>,
    current: Unfinished,
    /// Text of the current recording as last shown.
    live: String,
    announce: bool,
}

impl Held {
    fn shown(&self) -> String {
        let mut text = self
            .previous
            .as_ref()
            .map_or_else(String::new, |p| p.text());
        join(&mut text, &self.live);
        text
    }

    fn take(&mut self) -> Unfinished {
        let mut whole = self.previous.take().unwrap_or_default();
        whole.append(std::mem::take(&mut self.current));
        whole
    }
}

impl Kept {
    fn held(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes what an ended session left, including any dictation restored into
    /// it. A cancelled session can take a moment to leave its recording.
    pub fn take(&self) -> Option<Unfinished> {
        let mut held = self.held();
        (!held.current.is_empty()).then(|| held.take())
    }

    #[doc(hidden)]
    pub fn test_leave(&self, text: &str) {
        let mut unfinished = Unfinished::default();
        let segment = unfinished.transcript.begin_segment();
        unfinished.transcript.recover(segment, text.into());
        self.held().current = unfinished;
    }

    #[doc(hidden)]
    pub fn test_shown(&self) -> String {
        self.held().shown()
    }
}

/// The recording being completed. Dropping it returns it to `kept`.
struct Draft<'a> {
    whole: Unfinished,
    kept: &'a Kept,
}

impl Drop for Draft<'_> {
    fn drop(&mut self) {
        self.kept.held().current = std::mem::take(&mut self.whole);
    }
}

struct Failure {
    /// Names the failed step for the log. `message` stays out of it because
    /// settings errors can quote the config file.
    step: &'static str,
    message: String,
}

impl Failure {
    fn at(step: &'static str) -> impl Fn(String) -> Self {
        move |message| Self { step, message }
    }
}

impl Session {
    pub fn start(settings: Settings, locale: Locale) -> Self {
        Self::start_with(move || Ok(settings), locale)
    }

    pub fn start_from_config(path: PathBuf, locale: Locale) -> Self {
        Self::start_with(
            move || {
                let config = Config::load_for(path, Some(locale));
                config.error.map_or(Ok(config.settings), Err)
            },
            locale,
        )
    }

    fn start_with(
        settings: impl FnOnce() -> Result<Settings, String> + Send + 'static,
        locale: Locale,
    ) -> Self {
        let (updates, result) = mpsc::channel();
        let (reading, settings_read) = mpsc::channel();
        let state = Arc::new(AtomicU8::new(RECORDING));
        let worker_state = Arc::clone(&state);
        let level = Arc::new(AtomicU32::new(0));
        let worker_level = Arc::clone(&level);
        let log = DictationLog::next();
        log.event(format_args!("starting"));
        let kept = Kept::default();
        let worker_kept = kept.clone();
        thread::spawn(move || {
            let settings = settings().map_err(Failure::at("settings"));
            // Release tray saves even on failure and with default options,
            // which deliberately produce no RecordingOptions update.
            drop(reading);
            if let Err(failure) = settings.and_then(|settings| {
                if settings.end_period || !settings.remove_fillers {
                    send_update(
                        &worker_state,
                        &updates,
                        Update::RecordingOptions {
                            end_period: settings.end_period,
                            remove_fillers: settings.remove_fillers,
                        },
                    );
                }
                record(
                    settings,
                    &worker_state,
                    &updates,
                    locale,
                    log,
                    &worker_kept,
                    &worker_level,
                )
            }) {
                report_failure(&worker_state, &updates, failure, log);
            }
        });
        Self {
            updates: result,
            settings_read,
            state,
            level,
            log,
            kept,
        }
    }

    /// True only until this worker has taken its owned settings snapshot.
    pub fn reading_settings(&self) -> bool {
        matches!(
            self.settings_read.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        )
    }

    /// The most recent microphone block's peak amplitude, from 0 to 1.
    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    /// Continues an earlier dictation: its text comes first, and its missing
    /// audio is transcribed with this recording's when it stops.
    pub fn restore(&self, previous: Unfinished) {
        self.log.event(format_args!("previous dictation restored"));
        let mut held = self.kept.held();
        held.previous = Some(previous);
        held.announce = true;
    }

    pub fn kept(&self) -> Kept {
        self.kept.clone()
    }

    /// Records why the user ended this session before dropping it.
    pub fn log_cancelled(&self, how: &'static str) {
        self.log.event(format_args!("cancelled: {how}"));
    }

    pub fn stop(&self) {
        self.log.event(format_args!("stop requested"));
        let _ =
            self.state
                .compare_exchange(RECORDING, STOPPING, Ordering::AcqRel, Ordering::Acquire);
    }

    #[doc(hidden)]
    pub fn test_channel() -> (Self, Sender<Update>) {
        let (send, updates) = mpsc::channel();
        let state = Arc::new(AtomicU8::new(RECORDING));
        (
            Self {
                updates,
                settings_read: mpsc::channel().1,
                state,
                level: Arc::new(AtomicU32::new(0)),
                log: DictationLog::next(),
                kept: Kept::default(),
            },
            send,
        )
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.state.store(CANCELLED, Ordering::Release);
    }
}

/// Records until stopped and leaves the recording in `kept`. Returns the error
/// if the microphone stopped early.
fn capture(
    settings: &Settings,
    state: &Arc<AtomicU8>,
    updates: &Sender<Update>,
    locale: Locale,
    log: DictationLog,
    kept: &Kept,
    level: &AtomicU32,
) -> Result<Option<&'static str>, Failure> {
    if state.load(Ordering::Acquire) != RECORDING {
        return Ok(None);
    }
    login_status(settings, locale).map_err(Failure::at("login"))?;
    let (samples_tx, samples_rx) = mpsc::sync_channel(48);
    let stream_failed = Arc::new(AtomicBool::new(false));
    let failed = Arc::clone(&stream_failed);
    let device_id = settings.device.clone();
    let (stream, sample_rate) = with_audio_host(locale, move |host| {
        open_microphone(host, device_id.as_deref(), samples_tx, failed, locale)
    })
    .map_err(Failure::at("opening the microphone"))?;

    if state.load(Ordering::Acquire) != RECORDING {
        return Ok(None);
    }
    stream
        .play()
        .map_err(|_| {
            locale
                .text("Could not start the microphone.", "无法启动麦克风")
                .into()
        })
        .map_err(Failure::at("starting the microphone"))?;
    log.event(format_args!("microphone live at {sample_rate} Hz"));
    let _ = updates.send(Update::Live);

    let capture_state = Arc::clone(state);
    let update_state = Arc::clone(state);
    let stream_updates = updates.clone();
    let live_kept = kept.clone();
    let worker_kept = kept.clone();
    let recording = Recording::start(
        settings.clone(),
        locale,
        log,
        move || capture_state.load(Ordering::Acquire) == CANCELLED,
        move |update| {
            // Send while holding the lock so a restore cannot be overtaken by
            // older text.
            let mut held = live_kept.held();
            let update = match update {
                RecordingUpdate::Transcript(text) => {
                    held.live = text;
                    Update::Transcript(held.shown())
                }
                RecordingUpdate::Reconnecting(active) => Update::Reconnecting(active),
            };
            send_update(&update_state, &stream_updates, update);
        },
        move |unfinished| worker_kept.held().current = unfinished,
    );
    let mut pcm = PcmFrames::new(sample_rate);
    let mut monitor = InputMonitor::new(Instant::now());
    let mut capture_error = None;
    while state.load(Ordering::Acquire) == RECORDING && !recording.is_finished() {
        {
            let mut held = kept.held();
            if std::mem::take(&mut held.announce) {
                send_update(state, updates, Update::Transcript(held.shown()));
            }
        }
        if stream_failed.load(Ordering::Acquire) {
            capture_error =
                Some(locale.text("Microphone capture was interrupted.", "麦克风录音已中断"));
            break;
        }
        match samples_rx.recv_timeout(Duration::from_millis(20)) {
            Ok(samples) => {
                check_input(&mut monitor, Instant::now(), &samples, updates, level);
                pcm.push(samples, |frame| recording.audio(frame));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                check_input(&mut monitor, Instant::now(), &[], updates, level)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                capture_error =
                    Some(locale.text("Microphone capture was interrupted.", "麦克风录音已中断"));
                break;
            }
        }
    }
    drop(stream);
    level.store(0, Ordering::Relaxed);
    if state.load(Ordering::Acquire) == CANCELLED {
        return Ok(None);
    }
    if !recording.is_finished() {
        send_update(state, updates, Update::Finishing);
        for samples in samples_rx.try_iter() {
            pcm.push(samples, |frame| recording.audio(frame));
        }
        pcm.finish(|frame| recording.audio(frame));
        recording.stop();
    }
    let error = recording.join().map_err(|_| {
        Failure::at("transcription worker")(
            locale
                .text(
                    "The transcription worker stopped unexpectedly.",
                    "转写任务意外中断",
                )
                .into(),
        )
    })?;
    if let Some(error) = error {
        return Err(Failure::at("connection rejected")(error));
    }
    Ok(capture_error)
}

fn record(
    settings: Settings,
    state: &Arc<AtomicU8>,
    updates: &Sender<Update>,
    locale: Locale,
    log: DictationLog,
    kept: &Kept,
    level: &AtomicU32,
) -> Result<(), Failure> {
    let capture_error = capture(&settings, state, updates, locale, log, kept, level)?;
    let whole = kept.held().take();
    let mut draft = Draft { whole, kept };
    send_update(state, updates, Update::Transcript(draft.whole.text()));
    if !draft.whole.audio.is_empty() && state.load(Ordering::Acquire) != CANCELLED {
        let mut provider =
            Codex::new(settings, locale).map_err(Failure::at("preparing audio recovery"))?;
        recover(
            &mut provider,
            &mut draft.whole,
            state,
            updates,
            locale,
            log,
            [Duration::from_secs(1), Duration::from_secs(3)],
        )
        .map_err(Failure::at("audio recovery"))?;
    }
    if let Some(error) = capture_error {
        return Err(Failure::at("microphone interrupted")(error.into()));
    }
    if state.load(Ordering::Acquire) != CANCELLED {
        draft.whole = Unfinished::default();
        log.event(format_args!("finished"));
        send_update(state, updates, Update::Done);
    }
    Ok(())
}

fn send_update(state: &AtomicU8, updates: &Sender<Update>, update: Update) {
    if state.load(Ordering::Acquire) != CANCELLED {
        let _ = updates.send(update);
    }
}

struct InputMonitor {
    last_audible: Instant,
    last_samples: Instant,
    quiet: bool,
}

impl InputMonitor {
    fn new(now: Instant) -> Self {
        Self {
            last_audible: now,
            last_samples: now,
            quiet: false,
        }
    }

    fn observe(&mut self, now: Instant, peak: f32) -> Option<bool> {
        if peak >= MIN_AUDIO_PEAK {
            self.last_audible = now;
        }
        let quiet = now.duration_since(self.last_audible) >= QUIET_FOR;
        if quiet == self.quiet {
            return None;
        }
        self.quiet = quiet;
        Some(quiet)
    }
}

fn check_input(
    monitor: &mut InputMonitor,
    now: Instant,
    samples: &[f32],
    updates: &Sender<Update>,
    level: &AtomicU32,
) {
    let peak = samples
        .iter()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    if !samples.is_empty() {
        monitor.last_samples = now;
        level.store(peak.min(1.0).to_bits(), Ordering::Relaxed);
    } else if now.duration_since(monitor.last_samples) >= LEVEL_STALE_AFTER {
        level.store(0, Ordering::Relaxed);
    }
    if let Some(quiet) = monitor.observe(now, peak) {
        let _ = updates.send(Update::QuietInput(quiet));
    }
}

fn report_failure(state: &AtomicU8, updates: &Sender<Update>, failure: Failure, log: DictationLog) {
    if state.swap(CANCELLED, Ordering::AcqRel) != CANCELLED {
        log.event(format_args!("failed: {}", failure.step));
        let _ = updates.send(Update::Failed(failure.message));
    }
}

fn recover(
    provider: &mut impl Transcriber,
    result: &mut Unfinished,
    state: &AtomicU8,
    updates: &Sender<Update>,
    locale: Locale,
    log: DictationLog,
    delays: [Duration; 2],
) -> Result<(), String> {
    let mut first_error = None;
    // Audio leaves the list only once its text has arrived.
    let mut position = 0;
    while let Some((index, audio)) = result.audio.get(position) {
        let index = *index;
        if state.load(Ordering::Acquire) == CANCELLED {
            return Ok(());
        }
        // Silence-only audio has no text to recover. Its absence must not
        // replace a partial the streaming service already delivered.
        if audio.iter().all(|&sample| sample == 0) {
            result.audio.remove(position);
            continue;
        }
        let mut resampler = BoxResampler::new(SAMPLE_RATE, WAV_RATE);
        let mut samples =
            Vec::with_capacity(audio.len() * WAV_RATE as usize / SAMPLE_RATE as usize + 1);
        resampler.push(audio.iter().copied().map(f64::from), |sample| {
            samples.push(sample as i16)
        });
        resampler.finish(|sample| samples.push(sample as i16));
        let mut retries = delays.into_iter();
        log.event(format_args!(
            "recovering stream {}, {} s of audio",
            index + 1,
            samples.len() / WAV_RATE as usize
        ));
        loop {
            match request_transcript(provider, samples.iter(), state, locale) {
                Ok(Some(text)) => {
                    log.event(format_args!("recovered stream {}", index + 1));
                    result.transcript.recover(index, text);
                    result.audio.remove(position);
                    send_update(state, updates, Update::Transcript(result.transcript.text()));
                    break;
                }
                Ok(None) => return Ok(()),
                Err(error) => {
                    log.event(format_args!(
                        "could not recover stream {}: {}",
                        index + 1,
                        error.cause
                    ));
                    if error.authorization {
                        return Err(error.message);
                    }
                    if error.retryable
                        && let Some(delay) = retries.next()
                    {
                        let deadline = Instant::now() + delay;
                        while let Some(remaining) = deadline.checked_duration_since(Instant::now())
                        {
                            if state.load(Ordering::Acquire) == CANCELLED {
                                return Ok(());
                            }
                            thread::sleep(remaining.min(Duration::from_millis(25)));
                        }
                    } else {
                        first_error.get_or_insert(error.message);
                        position += 1;
                        break;
                    }
                }
            }
        }
    }
    first_error.map_or(Ok(()), Err)
}

fn request_transcript<'a>(
    provider: &mut impl Transcriber,
    samples: impl Iterator<Item = &'a i16>,
    state: &AtomicU8,
    locale: Locale,
) -> Result<Option<String>, TranscriptionError> {
    if state.load(Ordering::Acquire) == CANCELLED {
        return Ok(None);
    }
    let wav = wav(samples.copied()).map_err(|_| {
        TranscriptionError::permanent(
            locale.text("Could not encode microphone audio.", "无法编码麦克风音频"),
        )
    })?;
    let slot = REQUEST_SLOT.lock().map_err(|_| {
        TranscriptionError::permanent(locale.text(
            "The transcription worker stopped unexpectedly.",
            "转写任务意外中断",
        ))
    })?;
    if state.load(Ordering::Acquire) == CANCELLED {
        return Ok(None);
    }
    let result = provider.transcribe_with_retry(wav);
    drop(slot);
    if state.load(Ordering::Acquire) == CANCELLED {
        return Ok(None);
    }
    result.map(|text| Some(clean_text(&text)))
}

fn open_microphone(
    host: &cpal::Host,
    device_id: Option<&str>,
    samples: SyncSender<Vec<f32>>,
    failed: Arc<AtomicBool>,
    locale: Locale,
) -> Result<(Stream, u32), String> {
    let device = match device_id {
        None => host.default_input_device().ok_or(locale.text(
            "No default microphone. Choose one in Settings.",
            "没有默认麦克风，请在设置中选择",
        ))?,
        Some(id) => {
            let id = id.parse().map_err(|_| {
                locale.text(
                    "Invalid saved microphone ID. Choose one in Settings.",
                    "保存的麦克风 ID 无效，请在设置中重新选择",
                )
            })?;
            host.device_by_id(&id).ok_or(locale.text(
                "The saved microphone is unavailable. Choose one in Settings.",
                "所选麦克风不可用，请在设置中重新选择",
            ))?
        }
    };
    let supported = device.default_input_config().map_err(|_| {
        locale.text("Could not open the selected microphone. Check microphone access or choose another in Settings.", "无法打开所选麦克风，请检查麦克风权限或在设置中选择其他设备")
    })?;
    let format = supported.sample_format();
    let config = supported.config();
    let stream = microphone(&device, &config, format, samples, failed, locale)?;
    Ok((stream, config.sample_rate))
}

fn microphone(
    device: &Device,
    config: &StreamConfig,
    format: SampleFormat,
    samples: SyncSender<Vec<f32>>,
    failed: Arc<AtomicBool>,
    locale: Locale,
) -> Result<Stream, String> {
    let stream = match format {
        SampleFormat::F32 => input::<f32>(device, config, samples, failed),
        SampleFormat::F64 => input::<f64>(device, config, samples, failed),
        SampleFormat::I16 => input::<i16>(device, config, samples, failed),
        SampleFormat::I24 => input::<cpal::I24>(device, config, samples, failed),
        SampleFormat::I32 => input::<i32>(device, config, samples, failed),
        SampleFormat::U8 => input::<u8>(device, config, samples, failed),
        SampleFormat::U16 => input::<u16>(device, config, samples, failed),
        _ => {
            return Err(locale
                .text(
                    "This microphone's sample format is unsupported. Choose another in Settings.",
                    "不支持此麦克风的采样格式，请在设置中选择其他设备",
                )
                .into());
        }
    };
    stream.map_err(|_| {
        locale
            .text(
                "Could not start microphone capture. Check microphone permissions.",
                "无法开始录音，请检查麦克风权限",
            )
            .into()
    })
}

fn input<T: SizedSample>(
    device: &Device,
    config: &StreamConfig,
    samples: SyncSender<Vec<f32>>,
    failed: Arc<AtomicBool>,
) -> Result<Stream, cpal::BuildStreamError>
where
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels);
    let overflow = Arc::clone(&failed);
    device.build_input_stream(
        config,
        move |data: &[T], _| {
            let mono = data
                .chunks_exact(channels)
                .map(|frame| {
                    frame
                        .iter()
                        .map(|sample| sample.to_sample::<f32>())
                        .sum::<f32>()
                        / channels as f32
                })
                .collect();
            if let Err(mpsc::TrySendError::Full(_)) = samples.try_send(mono) {
                overflow.store(true, Ordering::Release);
            }
        },
        move |_| failed.store(true, Ordering::Release),
        None,
    )
}

struct BoxResampler {
    input_rate: u32,
    output_rate: u32,
    weight: u32,
    sum: f64,
}

impl BoxResampler {
    fn new(input_rate: u32, output_rate: u32) -> Self {
        Self {
            input_rate,
            output_rate,
            weight: 0,
            sum: 0.0,
        }
    }

    fn push(&mut self, samples: impl IntoIterator<Item = f64>, mut output: impl FnMut(f64)) {
        // In units of 1/(input_rate * output_rate), a source sample spans
        // output_rate ticks and an output sample spans input_rate ticks.
        for sample in samples {
            let mut remaining = self.output_rate;
            while remaining > 0 {
                let overlap = remaining.min(self.input_rate - self.weight);
                self.weight += overlap;
                self.sum += sample * f64::from(overlap);
                remaining -= overlap;
                if self.weight == self.input_rate {
                    self.finish(&mut output);
                }
            }
        }
    }

    fn finish(&mut self, mut output: impl FnMut(f64)) {
        if self.weight > 0 {
            output(self.sum / f64::from(self.weight));
            self.weight = 0;
            self.sum = 0.0;
        }
    }
}

struct PcmFrames {
    resampler: BoxResampler,
    frame: Vec<i16>,
}

impl PcmFrames {
    fn new(device_rate: u32) -> Self {
        Self {
            resampler: BoxResampler::new(device_rate, SAMPLE_RATE),
            frame: Vec::with_capacity(FRAME_SAMPLES),
        }
    }

    fn push(&mut self, samples: Vec<f32>, mut output: impl FnMut(Vec<i16>)) {
        let frame = &mut self.frame;
        self.resampler
            .push(samples.into_iter().map(f64::from), |sample| {
                frame.push(pcm_sample(sample));
                if frame.len() == FRAME_SAMPLES {
                    output(std::mem::replace(frame, Vec::with_capacity(FRAME_SAMPLES)));
                }
            });
    }

    fn finish(mut self, mut output: impl FnMut(Vec<i16>)) {
        self.resampler
            .finish(|sample| self.frame.push(pcm_sample(sample)));
        if !self.frame.is_empty() {
            output(self.frame);
        }
    }
}

fn pcm_sample(sample: f64) -> i16 {
    (sample.clamp(-1.0, 1.0) * f64::from(i16::MAX)) as i16
}

fn wav(samples: impl IntoIterator<Item = i16>) -> Result<Vec<u8>, hound::Error> {
    let mut bytes = Cursor::new(Vec::new());
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: WAV_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::new(&mut bytes, spec)?;
    for sample in samples {
        writer.write_sample(sample)?;
    }
    writer.finalize()?;
    Ok(bytes.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn repeated_microphone_lookups_outlive_the_calling_threads() {
        let lookup = || {
            thread::spawn(|| {
                with_audio_host(Locale::English, |host| {
                    // Query only, even when a microphone is connected.
                    let _ = host.default_input_device();
                    Ok(thread::current().id())
                })
                .unwrap()
            })
            .join()
            .unwrap()
        };
        let first = lookup();
        let _ = devices(Locale::English);
        assert_eq!(first, lookup());
    }

    #[test]
    fn settings_read_finishes_even_without_a_recording_options_update() {
        for result in [Ok(Settings::default()), Err("unreadable".into())] {
            let (release, wait) = mpsc::channel();
            let session = Session::start_with(
                move || {
                    wait.recv().unwrap();
                    result
                },
                Locale::English,
            );
            assert!(session.reading_settings());
            release.send(()).unwrap();
            assert!(matches!(
                session.updates.recv_timeout(Duration::from_secs(2)),
                Ok(Update::Failed(_))
            ));
            assert!(!session.reading_settings());
        }
    }

    #[test]
    fn recording_checks_consent_before_opening_the_login_file() {
        for cloud_dictation in [None, Some(false)] {
            let settings = Settings {
                auth_path: Some(PathBuf::from("missing-auth.json")),
                cloud_dictation,
                ..Settings::default()
            };
            let session = Session::start(settings, Locale::English);
            assert!(matches!(
                session.updates.recv_timeout(Duration::from_secs(2)).unwrap(),
                Update::Failed(error) if error.contains("Cloud dictation is off")
            ));
        }
    }

    #[test]
    fn explicit_filter_opt_out_is_sent_even_without_a_period() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("dflow.toml");
        std::fs::write(
            &path,
            "[transcription]\ncleanup = true\nremove_fillers = false\n",
        )
        .unwrap();
        let session = Session::start_from_config(path, Locale::English);
        let next = || {
            session
                .updates
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
        };
        assert!(matches!(
            next(),
            Update::RecordingOptions {
                end_period: false,
                remove_fillers: false
            }
        ));
        assert!(
            matches!(next(), Update::Failed(error) if error.contains("Cloud dictation is off"))
        );
    }

    #[test]
    fn missing_login_reports_an_error_in_the_session_language() {
        let directory = tempfile::tempdir().unwrap();
        let settings = Settings {
            cloud_dictation: Some(true),
            auth_path: Some(directory.path().join("auth.json")),
            ..Settings::default()
        };
        for (locale, expected) in [
            (Locale::English, "Codex login file not found"),
            (Locale::SimplifiedChinese, "找不到 Codex 登录文件"),
        ] {
            let session = Session::start(settings.clone(), locale);
            let update = session
                .updates
                .recv_timeout(Duration::from_secs(2))
                .unwrap();
            assert!(matches!(update, Update::Failed(message) if message.starts_with(expected)));
        }
    }

    #[test]
    fn session_level_tracks_loud_and_silent_blocks() {
        let (session, updates) = Session::test_channel();
        let mut monitor = InputMonitor::new(Instant::now());
        assert_eq!(session.level(), 0.0);
        check_input(
            &mut monitor,
            Instant::now(),
            &[0.2, -0.8],
            &updates,
            &session.level,
        );
        assert_eq!(session.level(), 0.8);
        check_input(
            &mut monitor,
            Instant::now(),
            &[0.0; 16],
            &updates,
            &session.level,
        );
        assert_eq!(session.level(), 0.0);
        assert!(session.updates.try_recv().is_err());
    }

    #[test]
    fn session_level_survives_short_gaps_and_expires_after_100_ms() {
        let (session, updates) = Session::test_channel();
        let start = Instant::now();
        let mut monitor = InputMonitor::new(start);
        for ms in [0, 25, 65, 105] {
            let now = start + Duration::from_millis(ms);
            check_input(&mut monitor, now, &[-0.1], &updates, &session.level);
            check_input(
                &mut monitor,
                now + Duration::from_millis(20),
                &[],
                &updates,
                &session.level,
            );
            assert_eq!(session.level(), 0.1);
        }
        check_input(
            &mut monitor,
            start + Duration::from_millis(204),
            &[],
            &updates,
            &session.level,
        );
        assert_eq!(session.level(), 0.1);
        check_input(
            &mut monitor,
            start + Duration::from_millis(205),
            &[],
            &updates,
            &session.level,
        );
        assert_eq!(session.level(), 0.0);
        assert!(session.updates.try_recv().is_err());
        check_input(
            &mut monitor,
            start + Duration::from_millis(105) + QUIET_FOR,
            &[],
            &updates,
            &session.level,
        );
        assert!(matches!(
            session.updates.try_recv(),
            Ok(Update::QuietInput(true))
        ));
    }

    #[test]
    fn warns_for_missing_or_low_input_and_clears_on_recovery() {
        let start = Instant::now();
        let mut missing = InputMonitor::new(start);
        assert_eq!(missing.observe(start + QUIET_FOR, 0.0), Some(true));
        let mut quiet = InputMonitor::new(start);
        assert_eq!(
            quiet.observe(start + QUIET_FOR - Duration::from_millis(1), 0.0001),
            None
        );
        assert_eq!(quiet.observe(start + QUIET_FOR, 0.0001), Some(true));
        assert_eq!(
            quiet.observe(start + QUIET_FOR + Duration::from_millis(20), 0.3),
            Some(false)
        );
        let mut soft = InputMonitor::new(start);
        assert_eq!(soft.observe(start + QUIET_FOR, 0.003), None);
    }

    #[test]
    fn cancellation_keeps_the_request_slot_until_the_backend_returns() {
        struct Blocking {
            entered: Sender<()>,
            release: Receiver<()>,
        }
        impl Transcriber for Blocking {
            fn transcribe(&mut self, _: Vec<u8>) -> Result<String, String> {
                self.entered.send(()).unwrap();
                let _ = self.release.recv();
                Ok("Cancelled text".into())
            }
        }
        struct Next(Sender<()>);
        impl Transcriber for Next {
            fn transcribe(&mut self, _: Vec<u8>) -> Result<String, String> {
                self.0.send(()).unwrap();
                Ok("Next session".into())
            }
        }

        let old_state = Arc::new(AtomicU8::new(RECORDING));
        let (entered, old_request) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let worker_state = Arc::clone(&old_state);
        let old = thread::spawn(move || {
            request_transcript(
                &mut Blocking {
                    entered,
                    release: wait,
                },
                [1].iter(),
                &worker_state,
                Locale::English,
            )
        });
        old_request.recv_timeout(Duration::from_secs(2)).unwrap();
        old_state.store(CANCELLED, Ordering::Release);

        let (entered, new_request) = mpsc::channel();
        let (started, new_worker) = mpsc::channel();
        let new = thread::spawn(move || {
            started.send(()).unwrap();
            request_transcript(
                &mut Next(entered),
                [2].iter(),
                &AtomicU8::new(RECORDING),
                Locale::English,
            )
        });
        new_worker.recv_timeout(Duration::from_secs(2)).unwrap();
        let early = new_request.recv_timeout(Duration::from_millis(100));
        release.send(()).unwrap();
        assert_eq!(old.join().unwrap().unwrap(), None);
        assert_eq!(
            new.join().unwrap().unwrap().as_deref(),
            Some("Next session")
        );
        assert_eq!(early, Err(mpsc::RecvTimeoutError::Timeout));
    }

    struct RecoveryFixture {
        attempts: usize,
        replies: std::collections::VecDeque<Result<String, TranscriptionError>>,
    }

    impl Transcriber for RecoveryFixture {
        fn transcribe(&mut self, _: Vec<u8>) -> Result<String, String> {
            panic!("the fallback must preserve its retry classification");
        }

        fn transcribe_with_retry(&mut self, audio: Vec<u8>) -> Result<String, TranscriptionError> {
            self.attempts += 1;
            let wav = hound::WavReader::new(Cursor::new(audio)).unwrap();
            assert_eq!(wav.spec().sample_rate, WAV_RATE);
            assert_eq!(wav.spec().channels, 1);
            assert_eq!(wav.duration(), WAV_RATE);
            self.replies.pop_front().unwrap()
        }
    }

    fn recovery_result() -> Unfinished {
        let mut transcript = crate::stream::StreamTranscript::default();
        transcript.begin_segment();
        let failed = transcript.begin_segment();
        transcript.begin_segment();
        transcript.recover(0, "Before.".into());
        transcript.recover(failed, "Partial.".into());
        transcript.recover(2, "After.".into());
        Unfinished {
            transcript,
            audio: vec![(failed, Arc::new(vec![500; SAMPLE_RATE as usize]))],
        }
    }

    #[test]
    fn recovery_retries_transient_failures_and_replaces_the_segment_in_place() {
        let mut provider = RecoveryFixture {
            attempts: 0,
            replies: [
                Err(TranscriptionError {
                    retryable: true,
                    ..TranscriptionError::permanent("timeout")
                }),
                Ok("Um, recovered.".into()),
            ]
            .into(),
        };
        let (updates, received) = mpsc::channel();
        let state = AtomicU8::new(STOPPING);
        let mut result = recovery_result();
        recover(
            &mut provider,
            &mut result,
            &state,
            &updates,
            Locale::English,
            DictationLog::next(),
            [Duration::ZERO; 2],
        )
        .unwrap();
        assert_eq!(provider.attempts, 2);
        assert!(result.audio.is_empty());
        assert!(
            matches!(received.try_recv(), Ok(Update::Transcript(text)) if text == "Before. Um, recovered. After.")
        );
    }

    #[test]
    fn recovery_does_not_retry_unauthorized_and_keeps_the_earlier_transcript() {
        let mut provider = RecoveryFixture {
            attempts: 0,
            replies: [Err(TranscriptionError {
                authorization: true,
                ..TranscriptionError::permanent(crate::codex::http_error(401, Locale::English))
            })]
            .into(),
        };
        let (updates, received) = mpsc::channel();
        let state = AtomicU8::new(STOPPING);
        let mut result = recovery_result();
        updates
            .send(Update::Transcript(result.transcript.text()))
            .unwrap();
        let error = recover(
            &mut provider,
            &mut result,
            &state,
            &updates,
            Locale::English,
            DictationLog::next(),
            [Duration::ZERO; 2],
        )
        .unwrap_err();
        report_failure(
            &state,
            &updates,
            Failure::at("audio recovery")(error),
            DictationLog::next(),
        );
        assert_eq!(provider.attempts, 1);
        assert_eq!(result.audio.len(), 1);
        assert!(
            matches!(received.try_recv(), Ok(Update::Transcript(text)) if text == "Before. Partial. After.")
        );
        assert!(
            matches!(received.try_recv(), Ok(Update::Failed(error)) if error.contains("Run codex login"))
        );
    }

    #[test]
    fn restored_dictation_comes_first_and_both_gaps_are_recovered_in_place() {
        let kept = Kept::default();
        kept.held().previous = Some(recovery_result());
        kept.held().live = "Now".into();
        assert_eq!(kept.held().shown(), "Before. Partial. After. Now");
        assert!(kept.take().is_none());

        kept.held().current = recovery_result();
        let whole = kept.held().take();
        let mut draft = Draft { whole, kept: &kept };
        let mut provider = RecoveryFixture {
            attempts: 0,
            replies: [
                Ok("Old gap.".into()),
                Err(TranscriptionError::permanent("invalid")),
            ]
            .into(),
        };
        let (updates, _received) = mpsc::channel();
        recover(
            &mut provider,
            &mut draft.whole,
            &AtomicU8::new(STOPPING),
            &updates,
            Locale::English,
            DictationLog::next(),
            [Duration::ZERO; 2],
        )
        .unwrap_err();
        drop(draft);

        let left = kept.take().unwrap();
        assert_eq!(
            left.text(),
            "Before. Old gap. After. Before. Partial. After."
        );
        assert_eq!(left.audio.len(), 1);
        assert_eq!(left.audio[0].0, 4);
        assert!(kept.take().is_none());
    }

    #[test]
    fn device_resampling_keeps_frame_size_and_duration_across_irregular_callbacks() {
        let mut pcm = PcmFrames::new(44_100);
        let mut sizes = Vec::new();
        for size in [413, 4_411, 20_000, 19_276] {
            pcm.push(vec![0.5; size], |frame| {
                assert!(frame.iter().all(|&sample| sample == 16_383));
                sizes.push(frame.len());
            });
        }
        pcm.finish(|frame| sizes.push(frame.len()));
        assert_eq!(sizes.iter().sum::<usize>(), SAMPLE_RATE as usize);
        assert_eq!(sizes[..sizes.len() - 1], [FRAME_SAMPLES; 23]);
    }
}
