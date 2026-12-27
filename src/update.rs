use crate::{codex, config::ProxySettings, locale::Locale};
use reqwest::{StatusCode, header::LOCATION};
use std::{fmt, sync::mpsc, thread, time::Duration};

mod service;
pub use service::UpdateService;

const LATEST: &str = "https://github.com/DysonFabienSun/dflow-dictation/releases/latest";
const TAG_PREFIX: &str = "https://github.com/DysonFabienSun/dflow-dictation/releases/tag/v";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u32, u32, u32);

impl Version {
    fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).expect("numeric Cargo version")
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.strip_prefix('v').unwrap_or(text).split('.');
        let mut number = || {
            let part = parts.next()?;
            if !part.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            part.parse().ok()
        };
        let version = Self(number()?, number()?, number()?);
        parts.next().is_none().then_some(version)
    }

    fn from_location(location: &str) -> Option<Self> {
        let version = location.strip_prefix(TAG_PREFIX)?;
        if version.starts_with('v') {
            return None;
        }
        Self::parse(version)
    }

    pub fn release_url(self) -> String {
        format!("{TAG_PREFIX}{self}")
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

pub type CheckResult = Result<Option<Version>, String>;

fn start(proxy: ProxySettings, locale: Locale) -> mpsc::Receiver<CheckResult> {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let _ = send.send(query(LATEST, Version::current(), &proxy, locale));
    });
    receive
}

fn query(endpoint: &str, current: Version, proxy: &ProxySettings, locale: Locale) -> CheckResult {
    let failed = || error_message(locale).to_owned();
    let response = codex::client(proxy, locale, Duration::from_secs(6))?
        .head(endpoint)
        .send()
        .map_err(|_| failed())?;
    if response.status() != StatusCode::FOUND {
        return Err(failed());
    }
    let version = response
        .headers()
        .get(LOCATION)
        .and_then(|value| value.to_str().ok())
        .and_then(Version::from_location)
        .ok_or_else(failed)?;
    Ok((version > current).then_some(version))
}

pub fn error_message(locale: Locale) -> &'static str {
    locale.text(
        "Could not check for updates. Check your network connection or proxy settings.",
        "无法检查更新，请检查网络连接或代理设置",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };

    fn fake_redirect(location: String) -> (String, thread::JoinHandle<String>) {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/latest", server.local_addr().unwrap());
        let worker = thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(6)))
                .unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).unwrap() == 0 || header == "\r\n" {
                    break;
                }
            }
            write!(
                stream,
                "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .unwrap();
            request
        });
        (url, worker)
    }

    #[test]
    fn redirect_is_compared_numerically_and_builds_the_release_link() {
        let current = Version::parse("v3.9.0").unwrap();
        for (tag, expected) in [
            ("3.10.0", Some(Version(3, 10, 0))),
            ("3.9.0", None),
            ("3.8.9", None),
        ] {
            let (url, server) = fake_redirect(format!("{TAG_PREFIX}{tag}"));
            let result = query(&url, current, &ProxySettings::default(), Locale::English).unwrap();
            assert_eq!(result, expected);
            assert_eq!(server.join().unwrap(), "HEAD /latest HTTP/1.1\r\n");
        }
        assert_eq!(
            Version(3, 10, 0).release_url(),
            "https://github.com/DysonFabienSun/dflow-dictation/releases/tag/v3.10.0"
        );
    }

    #[test]
    fn only_the_expected_https_release_path_and_numeric_tag_are_accepted() {
        for location in [
            format!("{TAG_PREFIX}3.10.0-beta"),
            format!("{TAG_PREFIX}3.10"),
            format!("{TAG_PREFIX}v3.10.0"),
            format!("{TAG_PREFIX}3.10.0?download"),
            format!("{TAG_PREFIX}3.10.0/"),
            TAG_PREFIX.replace("github.com", "example.test") + "3.10.0",
            TAG_PREFIX.replace("dflow-dictation", "another-repo") + "3.10.0",
            TAG_PREFIX.replace("/releases/tag/", "/tree/") + "3.10.0",
            TAG_PREFIX.replace("https://", "http://") + "3.10.0",
        ] {
            let (url, server) = fake_redirect(location);
            assert!(
                query(
                    &url,
                    Version(3, 9, 0),
                    &ProxySettings::default(),
                    Locale::English
                )
                .is_err()
            );
            server.join().unwrap();
        }
    }

    #[test]
    fn check_uses_the_configured_proxy() {
        let (url, server) = fake_redirect(format!("{TAG_PREFIX}3.10.0"));
        let proxy = ProxySettings {
            url: url.parse().unwrap(),
            enabled: true,
        };
        let target = "http://updates.invalid/latest";
        assert_eq!(
            query(target, Version(3, 9, 0), &proxy, Locale::English).unwrap(),
            Some(Version(3, 10, 0))
        );
        assert_eq!(
            server.join().unwrap(),
            format!("HEAD {target} HTTP/1.1\r\n")
        );
    }
}
