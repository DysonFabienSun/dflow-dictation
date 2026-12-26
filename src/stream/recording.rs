use super::{
    Event, FRAME_SAMPLES, SAMPLE_RATE, StreamTranscript, Unfinished,
    socket::{self, Command, Failure, Reply, Service, SessionSocket},
};
use crate::{config::Settings, locale::Locale, log::DictationLog};
use std::{
    sync::{
        Arc,
        mpsc::{self, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const SILENCE_SAMPLES: usize = SAMPLE_RATE as usize / 4;
const POLL: Duration = Duration::from_millis(25);

#[derive(Clone, Copy)]
struct Timings {
    pause_samples: usize,
    rotate_samples: usize,
    backoff: [Duration; 4],
    close: Duration,
}

impl Default for Timings {
    fn default() -> Self {
        Self {
            pause_samples: SAMPLE_RATE as usize * 240,
            rotate_samples: SAMPLE_RATE as usize * 285,
            backoff: [1, 2, 4, 8].map(Duration::from_secs),
            close: Duration::from_secs(15),
        }
    }
}

enum Input {
    Audio(Vec<i16>),
    Stop,
    Socket(usize, Reply),
}

pub(crate) enum RecordingUpdate {
    Transcript(String),
    Reconnecting(bool),
}

pub(crate) struct Recording {
    input: Sender<Input>,
    worker: JoinHandle<Option<String>>,
}

impl Recording {
    pub(crate) fn start(
        settings: Settings,
        locale: Locale,
        log: DictationLog,
        cancelled: impl Fn() -> bool + Send + 'static,
        notify: impl Fn(RecordingUpdate) + Send + 'static,
        keep: impl Fn(Unfinished) + Send + 'static,
    ) -> Self {
        Self::spawn(
            Service::new(settings, locale, log),
            Timings::default(),
            cancelled,
            notify,
            keep,
        )
    }

    fn spawn(
        service: Service,
        timings: Timings,
        cancelled: impl Fn() -> bool + Send + 'static,
        notify: impl Fn(RecordingUpdate) + Send + 'static,
        keep: impl Fn(Unfinished) + Send + 'static,
    ) -> Self {
        let (input, receive) = mpsc::channel();
        let send = input.clone();
        let worker = thread::spawn(move || {
            let mut manager = Manager::new(service, timings, send, Box::new(keep));
            while !cancelled() {
                manager.tick(Instant::now());
                manager.publish(&notify);
                if manager.finished() {
                    return manager.error.take();
                }
                if let Ok(input) = receive.recv_timeout(POLL) {
                    if cancelled() {
                        break;
                    }
                    manager.apply(input);
                }
            }
            None
        });
        Self { input, worker }
    }

    pub(crate) fn audio(&self, samples: Vec<i16>) {
        let _ = self.input.send(Input::Audio(samples));
    }

    pub(crate) fn stop(&self) {
        let _ = self.input.send(Input::Stop);
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.worker.is_finished()
    }

    /// Waits for the worker and returns the error that ended it, if any. The
    /// recording itself always goes to `keep`, even if the worker panics.
    pub(crate) fn join(self) -> thread::Result<Option<String>> {
        self.worker.join()
    }
}

enum State {
    Pending(Instant),
    Connecting,
    Open,
    Closing {
        deadline: Instant,
        append_silence: bool,
        started: bool,
    },
    Successful,
    Failed,
}

struct Segment {
    audio: Vec<i16>,
    socket: Option<SessionSocket>,
    state: State,
}

impl Segment {
    fn send(&self, command: Command) {
        if let Some(socket) = &self.socket {
            let _ = socket.send.send(command);
        }
    }

    fn close(&mut self, deadline: Instant, append_silence: bool) {
        let started = matches!(self.state, State::Open);
        match self.state {
            State::Pending(_) => self.state = State::Failed,
            State::Open | State::Connecting => {
                self.state = State::Closing {
                    deadline,
                    append_silence,
                    started,
                };
                if started {
                    self.send_close(append_silence);
                }
            }
            _ => {}
        }
    }

    fn send_close(&self, append_silence: bool) {
        if append_silence {
            let mut remaining = SILENCE_SAMPLES;
            while remaining > 0 {
                let size = remaining.min(FRAME_SAMPLES);
                self.send(Command::Audio(vec![0; size]));
                remaining -= size;
            }
        }
        self.send(Command::Close);
    }

    fn started(&mut self) {
        if !matches!(
            self.state,
            State::Connecting | State::Closing { started: false, .. }
        ) {
            return;
        }
        for frame in self.audio.chunks(FRAME_SAMPLES) {
            self.send(Command::Audio(frame.to_vec()));
        }
        if let State::Closing {
            started,
            append_silence,
            ..
        } = &mut self.state
        {
            *started = true;
            let append_silence = *append_silence;
            self.send_close(append_silence);
        } else {
            self.state = State::Open;
        }
    }

    fn settle(&mut self, successful: bool) {
        self.socket = None;
        self.state = if successful {
            self.audio = Vec::new();
            State::Successful
        } else {
            State::Failed
        };
    }
}

struct Manager {
    service: Service,
    timings: Timings,
    input: Sender<Input>,
    segments: Vec<Segment>,
    transcript: StreamTranscript,
    stopping: bool,
    /// Whether any stream has started, which shows that the login works.
    accepted: bool,
    error: Option<String>,
    retries: usize,
    published_reconnecting: bool,
    published_text: String,
    transcript_changed: bool,
    keep: Box<dyn Fn(Unfinished) + Send>,
}

/// Hands over the recording however the worker ends, including by a panic.
impl Drop for Manager {
    fn drop(&mut self) {
        let audio = std::mem::take(&mut self.segments)
            .into_iter()
            .enumerate()
            .filter(|(_, segment)| {
                !matches!(segment.state, State::Successful) && !segment.audio.is_empty()
            })
            .map(|(index, segment)| (index, Arc::new(segment.audio)))
            .collect();
        (self.keep)(Unfinished {
            transcript: std::mem::take(&mut self.transcript),
            audio,
        });
    }
}

impl Manager {
    fn new(
        service: Service,
        timings: Timings,
        input: Sender<Input>,
        keep: Box<dyn Fn(Unfinished) + Send>,
    ) -> Self {
        let mut manager = Self {
            service,
            timings,
            input,
            segments: Vec::new(),
            transcript: StreamTranscript::default(),
            stopping: false,
            accepted: false,
            error: None,
            retries: 0,
            published_reconnecting: false,
            published_text: String::new(),
            transcript_changed: false,
            keep,
        };
        manager.next_segment(Instant::now());
        manager
    }

    fn current(&self) -> usize {
        self.segments.len() - 1
    }

    fn next_segment(&mut self, connect_at: Instant) {
        self.transcript.begin_segment();
        self.segments.push(Segment {
            audio: Vec::new(),
            socket: None,
            state: State::Pending(connect_at),
        });
    }

    fn tick(&mut self, now: Instant) {
        for (index, segment) in self.segments.iter_mut().enumerate() {
            match segment.state {
                State::Pending(connect_at) if connect_at <= now => {
                    let mut id = [0; 16];
                    if getrandom::fill(&mut id).is_err() {
                        self.error = Some(
                            self.service
                                .locale
                                .text("Could not start the dictation session.", "无法开始听写会话")
                                .into(),
                        );
                        return;
                    }
                    let id = format!("dflow-{:032x}", u128::from_be_bytes(id));
                    let input = self.input.clone();
                    segment.socket = Some(socket::spawn(
                        self.service.clone(),
                        index,
                        id,
                        move |reply| input.send(Input::Socket(index, reply)).is_ok(),
                    ));
                    segment.state = State::Connecting;
                }
                State::Closing { deadline, .. } if deadline <= now => {
                    self.service.log.event(format_args!(
                        "stream {}: no final text before the close deadline",
                        index + 1
                    ));
                    segment.settle(false);
                }
                _ => {}
            }
        }
    }

    fn apply(&mut self, input: Input) {
        let now = Instant::now();
        match input {
            Input::Audio(samples) if !self.stopping => {
                let mut samples = samples.as_slice();
                while !samples.is_empty() {
                    let segment = self.segments.last_mut().unwrap();
                    let count = samples
                        .len()
                        .min(self.timings.rotate_samples - segment.audio.len());
                    let (frame, rest) = samples.split_at(count);
                    segment.audio.extend_from_slice(frame);
                    if matches!(segment.state, State::Open) {
                        segment.send(Command::Audio(frame.to_vec()));
                    }
                    if segment.audio.len() >= self.timings.rotate_samples {
                        self.rotate(now);
                    }
                    samples = rest;
                }
            }
            Input::Audio(_) => {}
            Input::Stop => {
                self.stopping = true;
                for segment in &mut self.segments {
                    segment.close(now + self.timings.close, true);
                }
            }
            Input::Socket(index, reply) if self.segments[index].socket.is_some() => {
                self.apply_socket(index, reply, now);
            }
            Input::Socket(_, _) => {}
        }
    }

    fn rotate(&mut self, now: Instant) {
        self.segments
            .last_mut()
            .unwrap()
            .close(now + self.timings.close, false);
        self.next_segment(now);
    }

    fn apply_socket(&mut self, index: usize, reply: Reply, now: Instant) {
        let current = index == self.current() && !self.stopping;
        match reply {
            Reply::Failed(Failure::Rejected { message, cause }) => {
                self.log(index, &cause);
                // A refusal after the login has worked is usually temporary: a
                // proxy changed route or Codex is renewing the login file.
                if self.accepted {
                    self.failed(index, current, now);
                } else {
                    self.error = Some(message);
                }
            }
            Reply::Failed(Failure::Retry(cause)) => {
                self.log(index, &cause);
                self.failed(index, current, now);
            }
            Reply::Event(event) => {
                self.transcript_changed |= self.transcript.apply(index, &event);
                match event {
                    Event::Started => {
                        self.log(index, "started");
                        self.accepted = true;
                        self.segments[index].started();
                        if current {
                            self.retries = 0;
                        }
                    }
                    Event::StopRequested if current => self.rotate(now),
                    Event::SpeechStopped { .. }
                        if current
                            && self.segments[index].audio.len() >= self.timings.pause_samples =>
                    {
                        self.rotate(now)
                    }
                    event if event.closed() => {
                        if matches!(
                            self.segments[index].state,
                            State::Closing { started: true, .. }
                        ) && !self.transcript.has_unfinished_utterances(index)
                        {
                            self.segments[index].settle(true);
                        } else {
                            self.log(index, "closed without final text");
                            self.failed(index, current, now);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn log(&self, index: usize, message: &str) {
        self.service
            .log
            .event(format_args!("stream {}: {message}", index + 1));
    }

    fn failed(&mut self, index: usize, current: bool, now: Instant) {
        self.segments[index].settle(false);
        if current {
            let delay = self.timings.backoff[self.retries];
            self.retries = (self.retries + 1).min(self.timings.backoff.len() - 1);
            self.next_segment(now + delay);
        }
    }

    fn publish(&mut self, notify: &impl Fn(RecordingUpdate)) {
        let reconnecting = self.retries != 0;
        if self.published_reconnecting != reconnecting {
            self.published_reconnecting = reconnecting;
            notify(RecordingUpdate::Reconnecting(reconnecting));
        }
        if std::mem::take(&mut self.transcript_changed) {
            let text = self.transcript.text();
            if self.published_text != text {
                self.published_text = text.clone();
                notify(RecordingUpdate::Transcript(text));
            }
        }
    }

    fn finished(&self) -> bool {
        self.error.is_some()
            || (self.stopping && self.segments.iter().all(|segment| segment.socket.is_none()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::{
        fs,
        io::{Read, Write},
        net::{TcpListener, TcpStream},
        sync::atomic::{AtomicBool, Ordering},
        sync::mpsc::Receiver,
    };
    use tungstenite::{
        Message, WebSocket, accept_hdr,
        handshake::server::{Request, Response},
        http::HeaderValue,
    };

    const TOKEN: &str = "fake-secret-sentinel";

    fn fixture() -> (TcpListener, tempfile::TempDir, Service) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let directory = tempfile::tempdir().unwrap();
        let auth_path = directory.path().join("auth.json");
        fs::write(
            &auth_path,
            json!({"tokens":{"access_token":TOKEN}}).to_string(),
        )
        .unwrap();
        let service = Service::new(
            Settings {
                cloud_dictation: Some(true),
                auth_path: Some(auth_path),
                ..Settings::default()
            },
            Locale::English,
            DictationLog::next(),
        )
        .with_endpoint(format!("ws://{}", listener.local_addr().unwrap()));
        (listener, directory, service)
    }

    fn accept(server: &TcpListener, attempt: &str) -> WebSocket<TcpStream> {
        let (tcp, _) = server.accept().unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut socket = accept_hdr(tcp, |_: &Request, mut response: Response| {
            response.headers_mut().insert(
                "Sec-WebSocket-Protocol",
                HeaderValue::from_static("chatgpt-dictation"),
            );
            Ok(response)
        })
        .unwrap();
        let start = read(&mut socket);
        let session_id = start["dictation_session_id"].as_str().unwrap();
        assert_eq!(session_id.len(), 38);
        assert!(session_id.starts_with("dflow-"));
        assert_eq!(start["attempt_id"], attempt);
        send(&mut socket, json!({"type":"session.started"}));
        socket
    }

    fn read(socket: &mut WebSocket<TcpStream>) -> Value {
        serde_json::from_str(socket.read().unwrap().into_text().unwrap().as_str()).unwrap()
    }

    fn send(socket: &mut WebSocket<TcpStream>, event: Value) {
        socket
            .send(Message::Text(event.to_string().into()))
            .unwrap();
    }

    fn transcript(socket: &mut WebSocket<TcpStream>, kind: &str, revision: u64, text: &str) {
        send(
            socket,
            json!({"type":kind,"utterance_id":"utterance","revision":revision,"text":text}),
        );
    }

    fn close(socket: &mut WebSocket<TcpStream>) {
        while read(socket)["type"] != "session.close" {}
        send(
            socket,
            json!({"type":"session.updated","session":{"status":"closed"}}),
        );
    }

    fn start_recording(
        service: Service,
    ) -> (
        Recording,
        Receiver<String>,
        Receiver<bool>,
        Arc<AtomicBool>,
        Receiver<Unfinished>,
    ) {
        let (updates, received) = mpsc::channel();
        let (connections, reconnects) = mpsc::channel();
        let (keep, kept) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let state = Arc::clone(&cancelled);
        let recording = Recording::spawn(
            service,
            Timings {
                pause_samples: FRAME_SAMPLES * 2,
                rotate_samples: FRAME_SAMPLES * 8,
                backoff: [Duration::from_millis(40); 4],
                close: Duration::from_secs(1),
            },
            move || state.load(Ordering::Acquire),
            move |notice| match notice {
                RecordingUpdate::Transcript(text) => {
                    let _ = updates.send(text);
                }
                RecordingUpdate::Reconnecting(reconnecting) => {
                    let _ = connections.send(reconnecting);
                }
            },
            move |unfinished| keep.send(unfinished).unwrap(),
        );
        (recording, received, reconnects, cancelled, kept)
    }

    fn next(received: &Receiver<String>) -> String {
        let text = received.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(!text.contains(TOKEN));
        text
    }

    #[test]
    fn growing_transcript_survives_server_requested_rotation_in_order() {
        let (server, _directory, service) = fixture();
        let (second_started, wait_for_second) = mpsc::channel();
        let fixture = thread::spawn(move || {
            let mut first = accept(&server, "1");
            assert_eq!(read(&mut first)["type"], "audio.append");
            transcript(&mut first, "transcript.segment", 1, "First");
            transcript(&mut first, "transcript.segment", 2, "First words");
            send(&mut first, json!({"type":"session.stop_requested"}));
            let mut second = accept(&server, "2");
            second_started.send(()).unwrap();
            assert_eq!(read(&mut second)["type"], "audio.append");
            transcript(&mut second, "transcript.final", 2, "Second.");
            transcript(&mut first, "transcript.final", 3, "First words.");
            send(
                &mut first,
                json!({"type":"speech.started","utterance_id":"click"}),
            );
            send(
                &mut first,
                json!({"type":"transcript.segment","utterance_id":"click","revision":1,"text":" "}),
            );
            send(
                &mut first,
                json!({"type":"speech.stopped","utterance_id":"click"}),
            );
            close(&mut first);
            close(&mut second);
        });
        let (recording, updates, _, _, kept) = start_recording(service);
        recording.audio(vec![1; FRAME_SAMPLES]);
        assert_eq!(next(&updates), "First");
        assert_eq!(next(&updates), "First words");
        wait_for_second
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
        recording.audio(vec![2; FRAME_SAMPLES]);
        // The closing socket can deliver its final before or after the new socket.
        loop {
            let text = next(&updates);
            if text.ends_with("Second.") {
                break;
            }
            assert_eq!(text, "First words.");
        }
        recording.stop();
        assert!(recording.join().unwrap().is_none());
        let result = kept.recv().unwrap();
        assert_eq!(result.text(), "First words. Second.");
        assert!(result.audio.is_empty());
        fixture.join().unwrap();
    }

    #[test]
    fn a_drop_reconnects_and_keeps_failed_audio() {
        let (server, _directory, service) = fixture();
        let (second_started, wait_for_second) = mpsc::channel();
        let fixture = thread::spawn(move || {
            let mut first = accept(&server, "1");
            assert_eq!(read(&mut first)["type"], "audio.append");
            drop(first);
            let mut second = accept(&server, "2");
            second_started.send(()).unwrap();
            assert_eq!(read(&mut second)["type"], "audio.append");
            transcript(&mut second, "transcript.final", 1, TOKEN);
            close(&mut second);
        });
        let (recording, updates, reconnects, _, kept) = start_recording(service);
        recording.audio(vec![123; FRAME_SAMPLES]);
        wait_for_second
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
        recording.audio(vec![8; FRAME_SAMPLES]);
        assert_eq!(next(&updates), "[redacted]");
        assert!(!recording.is_finished());
        recording.stop();
        assert!(recording.join().unwrap().is_none());
        let result = kept.recv().unwrap();
        assert_eq!(result.audio, vec![(0, Arc::new(vec![123; FRAME_SAMPLES]))]);
        assert_eq!(reconnects.into_iter().collect::<Vec<_>>(), [true, false]);
        fixture.join().unwrap();
    }

    fn reject(server: &TcpListener, status: &str) {
        let (mut tcp, _) = server.accept().unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            tcp.read_exact(&mut byte).unwrap();
            request.push(byte[0]);
        }
        write!(tcp, "HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n").unwrap();
    }

    #[test]
    fn a_rejected_reconnect_keeps_recording_and_a_rejected_start_ends_it() {
        let (server, _directory, service) = fixture();
        let (third_started, wait_for_third) = mpsc::channel();
        let fixture = thread::spawn(move || {
            let mut first = accept(&server, "1");
            assert_eq!(read(&mut first)["type"], "audio.append");
            drop(first);
            reject(&server, "403 Forbidden");
            let mut third = accept(&server, "3");
            third_started.send(()).unwrap();
            assert_eq!(read(&mut third)["type"], "audio.append");
            transcript(&mut third, "transcript.final", 1, "Later.");
            close(&mut third);
        });
        let (recording, updates, _, _, kept) = start_recording(service);
        recording.audio(vec![1; FRAME_SAMPLES]);
        wait_for_third.recv_timeout(Duration::from_secs(3)).unwrap();
        recording.audio(vec![2; FRAME_SAMPLES]);
        assert_eq!(next(&updates), "Later.");
        recording.stop();
        assert!(recording.join().unwrap().is_none());
        let result = kept.recv().unwrap();
        assert_eq!(result.audio, vec![(0, Arc::new(vec![1; FRAME_SAMPLES]))]);
        fixture.join().unwrap();

        let (server, _directory, service) = self::fixture();
        let fixture = thread::spawn(move || reject(&server, "403 Forbidden"));
        let (recording, _, _, _, kept) = start_recording(service);
        recording.audio(vec![3; FRAME_SAMPLES]);
        let error = recording.join().unwrap().unwrap();
        assert!(error.contains("denied transcription"));
        assert!(kept.recv().unwrap().text().is_empty());
        fixture.join().unwrap();
    }

    #[test]
    fn a_worker_panic_still_hands_over_the_recording() {
        let (server, _directory, service) = fixture();
        let fixture = thread::spawn(move || {
            let mut socket = accept(&server, "1");
            assert_eq!(read(&mut socket)["type"], "audio.append");
            transcript(&mut socket, "transcript.final", 1, "Heard.");
            let _ = socket.read();
        });
        let (keep, kept) = mpsc::channel();
        let recording = Recording::spawn(
            service,
            Timings::default(),
            || false,
            |update| {
                if matches!(update, RecordingUpdate::Transcript(_)) {
                    panic!("simulated bug");
                }
            },
            move |unfinished| keep.send(unfinished).unwrap(),
        );
        recording.audio(vec![5; FRAME_SAMPLES]);
        assert!(recording.join().is_err());
        let kept = kept.recv().unwrap();
        assert_eq!(kept.text(), "Heard.");
        assert_eq!(kept.audio, vec![(0, Arc::new(vec![5; FRAME_SAMPLES]))]);
        fixture.join().unwrap();
    }

    #[test]
    fn closed_segment_without_final_is_recoverable() {
        let (server, _directory, service) = fixture();
        let fixture = thread::spawn(move || {
            let mut socket = accept(&server, "1");
            assert_eq!(read(&mut socket)["type"], "audio.append");
            transcript(&mut socket, "transcript.segment", 1, "Partial");
            close(&mut socket);
        });
        let (recording, updates, _, _, kept) = start_recording(service);
        recording.audio(vec![1; FRAME_SAMPLES]);
        assert_eq!(next(&updates), "Partial");
        recording.stop();
        assert!(recording.join().unwrap().is_none());
        let result = kept.recv().unwrap();
        assert_eq!(result.audio, vec![(0, Arc::new(vec![1; FRAME_SAMPLES]))]);
        assert_eq!(result.text(), "Partial");
        fixture.join().unwrap();
    }

    #[test]
    fn cancel_stops_socket_without_session_close_or_later_updates() {
        let (server, _directory, service) = fixture();
        let (started, wait_for_start) = mpsc::channel();
        let fixture = thread::spawn(move || {
            let mut socket = accept(&server, "1");
            started.send(()).unwrap();
            assert_eq!(read(&mut socket)["type"], "audio.append");
            assert!(matches!(
                socket.read(),
                Err(tungstenite::Error::Protocol(
                    tungstenite::error::ProtocolError::ResetWithoutClosingHandshake
                ))
            ));
        });
        let (recording, updates, _, cancelled, kept) = start_recording(service);
        wait_for_start.recv_timeout(Duration::from_secs(3)).unwrap();
        recording.audio(vec![7; FRAME_SAMPLES]);
        thread::sleep(POLL * 4);
        cancelled.store(true, Ordering::Release);
        assert!(recording.join().unwrap().is_none());
        assert_eq!(
            kept.recv().unwrap().audio,
            vec![(0, Arc::new(vec![7; FRAME_SAMPLES]))]
        );
        assert!(matches!(
            updates.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
        fixture.join().unwrap();
    }
}
