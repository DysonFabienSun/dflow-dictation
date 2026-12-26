use super::{Event, append, close, connection, start};
use crate::{codex::settings_login, config::Settings, locale::Locale, log::DictationLog};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};
use tungstenite::{Error, Message};

const ENDPOINT: &str = "wss://chatgpt.com/backend-api/dictation/stream";
const START_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub(super) struct Service {
    pub settings: Settings,
    pub locale: Locale,
    pub log: DictationLog,
    endpoint: String,
}

impl Service {
    pub fn new(settings: Settings, locale: Locale, log: DictationLog) -> Self {
        Self {
            settings,
            locale,
            log,
            endpoint: ENDPOINT.into(),
        }
    }

    #[cfg(test)]
    pub fn with_endpoint(mut self, endpoint: String) -> Self {
        self.endpoint = endpoint;
        self
    }
}

pub(super) enum Failure {
    /// The cause, for the log only.
    Retry(String),
    /// The login was refused or could not be read.
    Rejected { message: String, cause: String },
}

pub(super) enum Command {
    Audio(Vec<i16>),
    Close,
}

pub(super) enum Reply {
    Event(Event),
    Failed(Failure),
}

pub(super) struct SessionSocket {
    pub send: Sender<Command>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for SessionSocket {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

pub(super) fn spawn(
    service: Service,
    segment: usize,
    session_id: String,
    notify: impl Fn(Reply) -> bool + Send + 'static,
) -> SessionSocket {
    let (send, commands) = mpsc::channel();
    let cancelled = Arc::new(AtomicBool::new(false));
    let worker_cancelled = cancelled.clone();
    thread::spawn(move || {
        if let Err(error) = run(
            &service,
            segment,
            &session_id,
            commands,
            &worker_cancelled,
            &notify,
        ) && !worker_cancelled.load(Ordering::Acquire)
        {
            notify(Reply::Failed(error));
        }
    });
    SessionSocket { send, cancelled }
}

fn lost(error: &Error) -> Failure {
    Failure::Retry(format!("connection lost, {}", connection::cause(error)))
}

fn run(
    service: &Service,
    segment: usize,
    session_id: &str,
    commands: Receiver<Command>,
    cancelled: &AtomicBool,
    notify: &impl Fn(Reply) -> bool,
) -> Result<(), Failure> {
    let login =
        settings_login(&service.settings, service.locale).map_err(|message| Failure::Rejected {
            message,
            cause: "login unavailable".into(),
        })?;
    let token = &login.access_token;
    let mut socket = connection::connect(&service.endpoint, &service.settings.proxy, token)
        .map_err(|error| match error {
            connection::ConnectError::Http(status @ (401 | 403)) => Failure::Rejected {
                message: error.message(&service.settings.proxy, service.locale),
                cause: format!("HTTP {status}"),
            },
            connection::ConnectError::Http(status) => Failure::Retry(format!("HTTP {status}")),
            connection::ConnectError::Network(cause) => {
                Failure::Retry(format!("could not connect, {cause}"))
            }
        })?;
    if cancelled.load(Ordering::Acquire) {
        return Ok(());
    }
    socket
        .send(Message::Text(
            start(session_id, segment + 1).to_string().into(),
        ))
        .map_err(|error| lost(&error))?;
    let deadline = Instant::now() + START_TIMEOUT;
    let mut started = false;
    loop {
        if cancelled.load(Ordering::Acquire) {
            return Ok(());
        }
        if !started && Instant::now() >= deadline {
            return Err(Failure::Retry("session did not start in time".into()));
        }
        for command in commands.try_iter().take(16) {
            if cancelled.load(Ordering::Acquire) {
                return Ok(());
            }
            let message = match command {
                Command::Audio(samples) => append(&samples),
                Command::Close => close(),
            };
            socket
                .send(Message::Text(message.to_string().into()))
                .map_err(|error| lost(&error))?;
        }
        let mut event: Event = match socket.read() {
            Ok(Message::Text(text)) => match serde_json::from_str(text.as_str()) {
                Ok(event) => event,
                Err(_) => continue,
            },
            Ok(Message::Close(_)) => {
                return Err(Failure::Retry("server closed the connection".into()));
            }
            Ok(_) => continue,
            Err(Error::Io(error))
                if matches!(
                    error.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) =>
            {
                continue;
            }
            Err(error) => return Err(lost(&error)),
        };
        match &mut event {
            Event::Partial { text, .. } | Event::Final { text, .. } if text.contains(token) => {
                *text = text.replace(token, "[redacted]");
            }
            Event::Started => started = true,
            Event::Failed => return Err(Failure::Retry("server could not transcribe".into())),
            Event::Error { fatal: true } => {
                return Err(Failure::Retry("server reported a fatal error".into()));
            }
            _ => {}
        }
        let closed = event.closed();
        if !cancelled.load(Ordering::Acquire)
            && (closed
                || !matches!(
                    event,
                    Event::Ignored | Event::Updated { .. } | Event::Error { .. }
                ))
            && !notify(Reply::Event(event))
        {
            return Ok(());
        }
        if closed {
            return Ok(());
        }
    }
}
