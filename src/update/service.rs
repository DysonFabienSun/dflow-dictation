use super::{CheckResult, LATEST, Version, query, start};
use crate::{
    config::{Config, ProxySettings},
    locale::Locale,
    log,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

const FIRST_CHECK: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_secs(60 * 60);
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Clone, Default, Deserialize, Serialize)]
struct Cache {
    last_attempt_ms: Option<i64>,
    latest: Option<String>,
    clicked: Option<String>,
}

impl Cache {
    fn load(path: &Path) -> Self {
        let Some(cache) = fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
        else {
            return Self::default();
        };
        if [&cache.latest, &cache.clicked]
            .into_iter()
            .flatten()
            .any(|value| Version::parse(value).is_none())
        {
            return Self::default();
        }
        cache
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        let directory = path
            .parent()
            .ok_or_else(|| io::Error::other("missing cache directory"))?;
        fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(&mut file, self)?;
        file.write_all(b"\n")?;
        file.as_file().sync_all()?;
        file.persist(path).map_err(|error| error.error)?;
        Ok(())
    }

    fn due(&self, now_ms: i64) -> bool {
        self.last_attempt_ms
            .is_none_or(|last| last > now_ms || now_ms.saturating_sub(last) >= DAY_MS)
    }

    fn latest(&self) -> Option<Version> {
        Version::parse(self.latest.as_deref()?).filter(|version| *version > Version::current())
    }

    fn remember(&mut self, candidate: Option<Version>) {
        if let Some(version) = candidate
            && self.latest().is_none_or(|latest| version > latest)
        {
            self.latest = Some(version.to_string());
        }
    }
}

#[derive(Default)]
struct State {
    cache: Cache,
    enabled: bool,
}

impl State {
    fn notice(&self) -> Option<Version> {
        let latest = self.enabled.then(|| self.cache.latest()).flatten()?;
        (self.cache.clicked.as_deref().and_then(Version::parse) != Some(latest)).then_some(latest)
    }
}

#[derive(Clone)]
pub struct UpdateService {
    state: Arc<Mutex<State>>,
    persist: mpsc::Sender<()>,
}

impl UpdateService {
    pub fn new(settings: PathBuf, locale: Locale, enabled: bool) -> Self {
        let state = Arc::new(Mutex::new(State {
            enabled,
            ..State::default()
        }));
        let (persist, requests) = mpsc::channel();
        let worker_state = Arc::clone(&state);
        thread::spawn(move || worker(&settings, locale, &worker_state, requests));
        Self { state, persist }
    }

    pub fn latest(&self) -> Option<Version> {
        self.state.lock().unwrap().cache.latest()
    }

    pub fn notice(&self) -> Option<Version> {
        self.state.lock().unwrap().notice()
    }

    pub fn dismiss_notice(&self, version: Version) {
        self.state.lock().unwrap().cache.clicked = Some(version.to_string());
        let _ = self.persist.send(());
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.state.lock().unwrap().enabled = enabled;
    }

    pub fn check_manually(
        &self,
        proxy: ProxySettings,
        locale: Locale,
    ) -> mpsc::Receiver<CheckResult> {
        self.mark_manual_attempt(Utc::now().timestamp_millis());
        start(proxy, locale)
    }

    fn mark_manual_attempt(&self, started_ms: i64) {
        self.state.lock().unwrap().cache.last_attempt_ms = Some(started_ms);
        let _ = self.persist.send(());
    }

    pub fn record_manual(&self, result: &CheckResult) {
        if let Ok(Some(version)) = result {
            self.state.lock().unwrap().cache.remember(Some(*version));
            let _ = self.persist.send(());
        }
    }
}

fn can_check(config: &Config, cache: &Cache, now_ms: i64) -> bool {
    config.settings.cloud_dictation.is_some()
        && config.tray_check_updates() == Ok(true)
        && cache.due(now_ms)
}

fn save_cache(path: &Path, state: &Mutex<State>) {
    let cache = state.lock().unwrap().cache.clone();
    if cache.save(path).is_err() {
        log::update_cache_save_failed();
    }
}

fn worker(settings: &Path, locale: Locale, state: &Mutex<State>, requests: mpsc::Receiver<()>) {
    let Some(root) = settings.parent().and_then(Path::parent) else {
        return;
    };
    let path = root.join("cache").join("update.json");
    let mut deadline = Instant::now() + FIRST_CHECK;
    let mut saved = Cache::load(&path);
    {
        let mut shared = state.lock().unwrap();
        saved.last_attempt_ms = saved.last_attempt_ms.max(shared.cache.last_attempt_ms);
        saved.remember(shared.cache.latest());
        saved.clicked = shared.cache.clicked.take().or(saved.clicked);
        shared.cache = saved;
    }

    loop {
        if Instant::now() < deadline {
            match requests.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(()) => {
                    save_cache(&path, state);
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        deadline = Instant::now() + POLL_INTERVAL;
        let config = Config::load_for(settings.to_path_buf(), Some(locale));
        let now_ms = Utc::now().timestamp_millis();
        {
            let mut shared = state.lock().unwrap();
            shared.enabled = config.tray_check_updates() == Ok(true);
            if !can_check(&config, &shared.cache, now_ms) {
                continue;
            }
            shared.cache.last_attempt_ms = Some(now_ms);
        }
        save_cache(&path, state);
        match query(LATEST, Version::current(), &config.settings.proxy, locale) {
            Ok(version) => state.lock().unwrap().cache.remember(version),
            Err(_) => log::update_check_failed(),
        }
        save_cache(&path, state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daily_check_requires_consent_preference_and_twenty_four_hours() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("dflow.toml");
        let mut config = Config::load(path.clone());
        let cache = Cache {
            last_attempt_ms: Some(1000),
            ..Cache::default()
        };
        let next_day = 1000 + DAY_MS;
        assert!(!can_check(&config, &cache, next_day));
        config.settings.cloud_dictation = Some(false);
        assert!(!can_check(&config, &cache, next_day - 1));
        assert!(can_check(&config, &cache, next_day));
        assert!(can_check(&config, &Cache::default(), 0));
        fs::write(&path, "[tray]\ncheck_updates = false\n").unwrap();
        let mut config = Config::load(path);
        config.settings.cloud_dictation = Some(true);
        assert!(!can_check(&config, &cache, next_day));
    }

    #[test]
    fn a_clock_correction_makes_a_future_attempt_due() {
        let cache = Cache {
            last_attempt_ms: Some(1000),
            ..Cache::default()
        };
        assert!(cache.due(999));
        assert!(!cache.due(1000));
    }

    #[test]
    fn cache_round_trips_and_a_broken_file_is_due_immediately() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("cache/update.json");
        let version = Version::parse("999.1.0").unwrap();
        assert!(Cache::load(&path).due(0));
        Cache {
            last_attempt_ms: Some(1000),
            latest: Some(version.to_string()),
            clicked: None,
        }
        .save(&path)
        .unwrap();
        let mut loaded = Cache::load(&path);
        assert_eq!(loaded.latest(), Some(version));
        assert!(!loaded.due(1000 + DAY_MS - 1));
        loaded.clicked = Some(version.to_string());
        loaded.save(&path).unwrap();
        let state = State {
            cache: Cache::load(&path),
            enabled: true,
        };
        assert_eq!(state.cache.clicked, Some(version.to_string()));
        assert_eq!(state.notice(), None);
        fs::write(&path, "invalid").unwrap();
        assert!(Cache::load(&path).due(0));
    }

    #[test]
    fn completed_manual_check_is_saved_by_the_worker() {
        let directory = tempfile::tempdir().unwrap();
        let config = directory.path().join("config/dflow.toml");
        let path = directory.path().join("cache/update.json");
        let updates = UpdateService::new(config, Locale::English, false);
        let version = Version::parse("999.2.0").unwrap();
        let started_ms = Utc::now().timestamp_millis();
        updates.mark_manual_attempt(started_ms);
        assert!(!updates.state.lock().unwrap().cache.due(started_ms));
        updates.record_manual(&Ok(Some(version)));
        assert_eq!(updates.latest(), Some(version));
        assert_eq!(updates.notice(), None);
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let saved = Cache::load(&path);
            if saved.latest() == Some(version) {
                assert!(!saved.due(Utc::now().timestamp_millis()));
                break;
            }
            assert!(
                Instant::now() < deadline,
                "manual update result was not saved"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn clicking_a_notice_hides_only_that_release() {
        let directory = tempfile::tempdir().unwrap();
        let updates = UpdateService::new(
            directory.path().join("config/dflow.toml"),
            Locale::English,
            true,
        );
        let old = Version::parse("999.1.0").unwrap();
        let new = Version::parse("999.2.0").unwrap();
        updates.record_manual(&Ok(Some(old)));
        assert_eq!(updates.notice(), Some(old));
        updates.record_manual(&Err("request failed".into()));
        updates.record_manual(&Ok(None));
        assert_eq!(updates.notice(), Some(old));
        updates.dismiss_notice(old);
        assert_eq!(updates.notice(), None);
        updates.record_manual(&Ok(Some(new)));
        assert_eq!(updates.notice(), Some(new));
        updates.set_enabled(false);
        assert_eq!(updates.notice(), None);
        assert_eq!(updates.latest(), Some(new));
    }
}
