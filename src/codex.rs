use crate::{
    config::{ProxySettings, Settings},
    locale::Locale,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{
    blocking::{Client, multipart},
    redirect,
};
use serde_json::Value;
use std::{
    env, fs,
    io::Read,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const ENDPOINT: &str = "https://chatgpt.com/backend-api/transcribe";
const ACCOUNT_CLAIM: &str = "https://api.openai.com/auth";
const RECOVERY_TIMEOUT: Duration = Duration::from_secs(120);

pub(crate) fn find_codex() -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    for dir in env::split_paths(&path).filter(|dir| dir.is_absolute()) {
        let executable = dir.join(if cfg!(windows) { "codex.exe" } else { "codex" });
        if executable.is_file() {
            return Some(executable);
        }
        #[cfg(windows)]
        {
            let (arch, target) = if cfg!(target_arch = "aarch64") {
                ("arm64", "aarch64-pc-windows-msvc")
            } else {
                ("x64", "x86_64-pc-windows-msvc")
            };
            let npm = dir.join("node_modules/@openai");
            let package = format!("codex-win32-{arch}/vendor/{target}/bin/codex.exe");
            for root in [npm.join("codex/node_modules/@openai"), npm] {
                let executable = root.join(&package);
                if executable.is_file() {
                    return Some(executable);
                }
            }
        }
    }
    None
}

pub(crate) struct Login {
    pub access_token: String,
    pub account_id: Option<String>,
    expiry: Option<u64>,
}

pub fn login_status(settings: &Settings, locale: Locale) -> Result<&'static str, String> {
    let login = settings_login(settings, locale)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    if login.expiry.is_some_and(|expiry| expiry <= now) {
        Ok(locale.text(
            "ChatGPT login may have expired. Run codex login to renew it.",
            "ChatGPT 登录可能已过期，请运行 codex login 重新登录",
        ))
    } else {
        Ok(locale.text("ChatGPT login found.", "已登录 ChatGPT"))
    }
}

pub(crate) fn settings_login(settings: &Settings, locale: Locale) -> Result<Login, String> {
    settings.require_dictation(locale)?;
    read_login(&settings.auth_file(locale)?, locale)
}

fn read_login(path: &Path, locale: Locale) -> Result<Login, String> {
    let file = fs::read(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            locale
                .text(
                    "Codex login file not found. Run codex login or set the auth file in Settings.",
                    "找不到 Codex 登录文件，请运行 codex login 或在设置中指定路径",
                )
                .to_owned()
        } else {
            locale
                .text(
                    "Could not read the Codex login file. Check its permissions and path.",
                    "无法读取 Codex 登录文件，请检查路径和文件权限",
                )
                .to_owned()
        }
    })?;
    let auth: Value = serde_json::from_slice(&file).map_err(|_| {
        locale.text(
            "Invalid Codex login file. Run codex login.",
            "Codex 登录文件无效，请运行 codex login",
        )
    })?;
    let tokens = &auth["tokens"];
    let token = nonempty(&tokens["access_token"]).ok_or_else(|| {
        locale
            .text(
                "A ChatGPT sign-in is required. Run codex login with your ChatGPT account.",
                "需要登录 ChatGPT，请运行 codex login 并使用 ChatGPT 账号登录",
            )
            .to_owned()
    })?;
    let claims = jwt_claims(token);
    let id_claims = nonempty(&tokens["id_token"]).map_or(Value::Null, jwt_claims);
    let account_id = nonempty(&tokens["account_id"])
        .or_else(|| nonempty(&claims[ACCOUNT_CLAIM]["chatgpt_account_id"]))
        .or_else(|| nonempty(&id_claims[ACCOUNT_CLAIM]["chatgpt_account_id"]));
    Ok(Login {
        access_token: token.to_owned(),
        account_id: account_id.map(str::to_owned),
        expiry: claims["exp"].as_u64(),
    })
}

fn jwt_claims(token: &str) -> Value {
    token
        .split('.')
        .nth(1)
        .and_then(|payload| URL_SAFE_NO_PAD.decode(payload).ok())
        .and_then(|data| serde_json::from_slice(&data).ok())
        .unwrap_or(Value::Null)
}

fn nonempty(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.trim().is_empty())
}

pub trait Transcriber {
    fn transcribe(&mut self, wav: Vec<u8>) -> Result<String, String>;

    fn transcribe_with_retry(&mut self, wav: Vec<u8>) -> Result<String, TranscriptionError> {
        self.transcribe(wav).map_err(TranscriptionError::permanent)
    }
}

#[derive(Debug)]
pub struct TranscriptionError {
    pub message: String,
    pub retryable: bool,
    pub authorization: bool,
    /// What happened, for the log. Never includes server or config text.
    pub(crate) cause: String,
}

impl TranscriptionError {
    pub(crate) fn permanent(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: false,
            authorization: false,
            cause: "request could not be completed".into(),
        }
    }
}

pub struct Codex {
    client: Client,
    settings: Settings,
    locale: Locale,
}

impl Codex {
    pub fn new(settings: Settings, locale: Locale) -> Result<Self, String> {
        Self::with_client_builder(settings, locale, client)
    }

    fn with_client_builder(
        settings: Settings,
        locale: Locale,
        build: impl FnOnce(&ProxySettings, Locale, Duration) -> Result<Client, String>,
    ) -> Result<Self, String> {
        settings.require_dictation(locale)?;
        let client = build(&settings.proxy, locale, RECOVERY_TIMEOUT)?;
        Ok(Self {
            client,
            settings,
            locale,
        })
    }
}

pub(crate) fn client(
    proxy: &ProxySettings,
    locale: Locale,
    timeout: Duration,
) -> Result<Client, String> {
    let mut builder = Client::builder()
        .no_proxy()
        .user_agent(concat!("DFlow/", env!("CARGO_PKG_VERSION")))
        .redirect(redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(timeout);
    if proxy.enabled {
        builder = builder.proxy(reqwest::Proxy::all(proxy.url.as_str()).map_err(|_| {
            locale.text(
                "Invalid proxy configuration. Check the proxy in Settings.",
                "代理配置无效，请检查网络代理设置",
            )
        })?);
    }
    let client = builder.build().map_err(|_| {
        locale.text(
            "Could not initialize the HTTPS client.",
            "无法初始化 HTTPS 客户端",
        )
    })?;
    Ok(client)
}

pub(crate) fn connection_error(proxied: bool, locale: Locale) -> &'static str {
    if proxied {
        locale.text(
            "Could not reach Codex transcription. Check the proxy in Settings and your connection.",
            "无法连接 ChatGPT 转写服务，请检查网络连接和代理设置",
        )
    } else {
        locale.text(
            "Could not reach Codex transcription. Check your connection.",
            "无法连接 ChatGPT 转写服务，请检查网络连接",
        )
    }
}

pub(crate) fn http_error(status: u16, locale: Locale) -> String {
    match status {
        401 => locale
            .text(
                "Codex rejected the login. Run codex login and try again.",
                "登录信息无效，请运行 codex login 后重试",
            )
            .into(),
        403 => locale
            .text(
                "Codex denied transcription. Check ChatGPT access and your connection.",
                "转写请求被拒绝，请检查 ChatGPT 访问权限和网络连接",
            )
            .into(),
        429 => locale
            .text(
                "Codex transcription is rate limited. Try again in a moment.",
                "转写请求过于频繁，请稍后重试",
            )
            .into(),
        _ => match locale {
            Locale::English => format!("Codex transcription failed (HTTP {status})."),
            Locale::SimplifiedChinese => format!("转写失败（HTTP {status}）"),
        },
    }
}

impl Transcriber for Codex {
    fn transcribe(&mut self, wav: Vec<u8>) -> Result<String, String> {
        self.transcribe_with_retry(wav)
            .map_err(|error| error.message)
    }

    fn transcribe_with_retry(&mut self, wav: Vec<u8>) -> Result<String, TranscriptionError> {
        let locale = self.locale;
        let login =
            settings_login(&self.settings, locale).map_err(|message| TranscriptionError {
                authorization: true,
                cause: "login unavailable".into(),
                ..TranscriptionError::permanent(message)
            })?;
        let part = multipart::Part::bytes(wav)
            .file_name("in.wav")
            .mime_str("audio/wav")
            .map_err(|_| {
                TranscriptionError::permanent(
                    locale.text("Could not prepare the WAV upload.", "无法准备 WAV 音频上传"),
                )
            })?;
        let mut request = self
            .client
            .post(ENDPOINT)
            .bearer_auth(login.access_token)
            .header("originator", "dflow")
            .multipart(multipart::Form::new().part("file", part));
        if let Some(account_id) = login.account_id {
            request = request.header("chatgpt-account-id", account_id);
        }
        let response = request.send().map_err(|error| {
            let message = if error.is_timeout() {
                locale.text(
                    "Codex transcription timed out. Try again.",
                    "转写请求超时，请重试",
                )
            } else {
                connection_error(self.settings.proxy.enabled, locale)
            };
            TranscriptionError {
                cause: if error.is_timeout() {
                    "timed out".into()
                } else if error.is_connect() {
                    "could not connect".into()
                } else {
                    "connection lost".into()
                },
                retryable: error.is_timeout()
                    || error.is_connect()
                    || error.is_body()
                    || error.is_request(),
                ..TranscriptionError::permanent(message)
            }
        })?;
        let status = response.status().as_u16();
        if status != 200 {
            return Err(TranscriptionError {
                retryable: matches!(status, 408 | 429 | 500..=599),
                authorization: matches!(status, 401 | 403),
                cause: format!("HTTP {status}"),
                ..TranscriptionError::permanent(http_error(status, locale))
            });
        }
        let result: Value = serde_json::from_reader(response.take(1024 * 1024)).map_err(|_| {
            TranscriptionError::permanent(locale.text(
                "Codex returned an invalid transcription response.",
                "转写服务返回了无效的响应",
            ))
        })?;
        result["text"].as_str().map(str::to_owned).ok_or_else(|| {
            TranscriptionError::permanent(locale.text(
                "Codex response did not contain a transcript.",
                "转写服务未返回转写结果",
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
    };

    #[test]
    fn shared_client_sends_dflow_user_agent() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let headers: Vec<_> = BufReader::new(&stream)
                .lines()
                .map(Result::unwrap)
                .take_while(|line| !line.is_empty())
                .collect();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .unwrap();
            headers
        });
        client(
            &ProxySettings::default(),
            Locale::English,
            Duration::from_secs(5),
        )
        .unwrap()
        .get(format!("http://{address}"))
        .send()
        .unwrap()
        .error_for_status()
        .unwrap();

        let headers = server.join().unwrap();
        assert!(headers.iter().any(|line| {
            line.split_once(": ").is_some_and(|(name, value)| {
                name.eq_ignore_ascii_case("user-agent")
                    && value == concat!("DFlow/", env!("CARGO_PKG_VERSION"))
            })
        }));
    }

    #[test]
    fn recovery_client_allows_two_minutes_for_the_upload_and_response() {
        let settings = Settings {
            cloud_dictation: Some(true),
            ..Settings::default()
        };
        let provider =
            Codex::with_client_builder(settings, Locale::English, |proxy, locale, timeout| {
                assert_eq!(timeout, Duration::from_secs(120));
                client(proxy, locale, timeout)
            });
        assert!(provider.is_ok());
    }
}
