use crate::{
    overlay::{BarState, fill, scale_preview},
    palette,
};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{COLORREF, RECT},
    Graphics::Gdi::HDC,
};

/// Height of a silent mark, and how much a full level adds.
const BASE: f32 = 2.5;
const LEVEL: f32 = 13.5;
const MARK_AGE: Duration = Duration::from_millis(70);
const HISTORY: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct LevelHistory {
    samples: VecDeque<(Instant, f32)>,
}

impl LevelHistory {
    pub(super) fn push(&mut self, time: Instant, peak: f32) {
        let level = ((20.0 * peak.log10() + 50.0) / 40.0).clamp(0.0, 1.0);
        let (previous, current) = self
            .samples
            .back()
            .copied()
            .unwrap_or((time - Duration::from_millis(30), 0.0));
        let tau = if level > current { 0.100 } else { 0.260 };
        let elapsed = time.saturating_duration_since(previous).as_secs_f32();
        let mix = 1.0 - (-elapsed / tau).exp();
        self.samples
            .push_back((time, current + (level - current) * mix));
        while self
            .samples
            .front()
            .is_some_and(|(first, _)| time.duration_since(*first) > HISTORY)
        {
            self.samples.pop_front();
        }
    }

    fn average(&self, now: Instant) -> f32 {
        let interval = Duration::from_millis(1500);
        let start = now - interval;
        let mut previous = (start, self.at(start));
        let mut area = 0.0;
        for &(at, value) in self
            .samples
            .iter()
            .filter(|(at, _)| *at > start && *at <= now)
        {
            area += at.duration_since(previous.0).as_secs_f32() * (previous.1 + value) * 0.5;
            previous = (at, value);
        }
        area += now.duration_since(previous.0).as_secs_f32() * previous.1;
        area / interval.as_secs_f32()
    }

    fn at(&self, time: Instant) -> f32 {
        let after = self.samples.partition_point(|(stamp, _)| *stamp <= time);
        let Some((earlier, low)) = after.checked_sub(1).and_then(|i| self.samples.get(i)) else {
            return 0.0;
        };
        let Some((later, high)) = self.samples.get(after) else {
            return *low;
        };
        let blend = time.duration_since(*earlier).as_secs_f32()
            / later.duration_since(*earlier).as_secs_f32();
        low + (high - low) * blend
    }
}

/// The light that runs along the marks while DFlow works. It keeps its place
/// when the row changes width, and moves at the same speed in every row.
#[derive(Clone, Copy, Debug)]
pub(super) struct Sweep {
    at: Instant,
    /// Its middle, counted in marks from the left.
    center: f32,
}

impl Sweep {
    const MARKS_PER_SECOND: f32 = 45.0;
    /// Marks lit on each side of the middle.
    const REACH: f32 = 10.0;

    pub(super) fn start(now: Instant) -> Self {
        Self {
            at: now,
            center: -Self::REACH,
        }
    }

    pub(super) fn advance(self, now: Instant, count: usize) -> Self {
        // After a stall, carry on from the same place.
        let elapsed = now
            .saturating_duration_since(self.at)
            .as_secs_f32()
            .min(0.1);
        let center = self.center + elapsed * Self::MARKS_PER_SECOND;
        Self {
            at: now,
            center: if center > count as f32 + Self::REACH {
                -Self::REACH
            } else {
                center
            },
        }
    }

    pub(super) fn center(self) -> f32 {
        self.center
    }
}

/// Eases the marks from one kind of animation into the next.
#[derive(Default)]
pub(super) struct Transition {
    kind: Option<u8>,
    from: Vec<Mark>,
    since: Option<Instant>,
}

impl Transition {
    const TIME: f32 = 0.25;

    /// Blends `next` with the marks that `current` returns when the kind of
    /// animation has just changed.
    pub(super) fn ease(
        &mut self,
        state: BarState,
        now: Instant,
        current: impl FnOnce() -> Vec<Mark>,
        mut next: Vec<Mark>,
    ) -> Vec<Mark> {
        let kind = state.animation();
        if self.kind.replace(kind).is_some_and(|before| before != kind) {
            self.from = current();
            self.since = Some(now);
        }
        let Some(since) = self.since else { return next };
        let part = now.saturating_duration_since(since).as_secs_f32() / Self::TIME;
        if part >= 1.0 {
            self.since = None;
            return next;
        }
        let part = part * part * (3.0 - 2.0 * part);
        for (mark, old) in next.iter_mut().zip(&self.from) {
            mark.height = old.height + (mark.height - old.height) * part;
            mark.light = old.light + (mark.light - old.light) * part;
        }
        next
    }

    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }
}

impl BarState {
    /// States with the same number move the marks in the same way.
    fn animation(self) -> u8 {
        match self {
            Self::ListeningEarly | Self::Listening | Self::Restored | Self::Reconnecting => 0,
            _ if self.sweeps() => 1,
            Self::Holding => 2,
            Self::Copied | Self::Error | Self::DictationFailed | Self::StartupTip => 3,
            Self::CopyFailed => 4,
            _ => 5,
        }
    }

    /// Whether DFlow is working on something with no known end.
    pub(super) fn sweeps(self) -> bool {
        matches!(
            self,
            Self::Transcribing | Self::Stalled | Self::Cleanup | Self::Copying
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Mark {
    pub(super) height: f32,
    /// From 0, unlit, to 1.
    pub(super) light: f32,
    pub(super) restored: bool,
}

impl Mark {
    /// Draws the mark up from `bottom`. A partly covered top pixel keeps the
    /// motion smooth.
    pub(super) fn draw(
        &self,
        dc: HDC,
        left: i32,
        bottom: i32,
        dpi: i32,
        ground: COLORREF,
        color: COLORREF,
    ) {
        let height = self.height * dpi as f32 / 96.0;
        let rect = RECT {
            left,
            top: bottom - height as i32,
            right: left + scale_preview(2, dpi),
            bottom,
        };
        fill(dc, rect, color);
        let part = (height.fract() * 100.0).round() as u32;
        if part > 0 {
            let cap = RECT {
                top: rect.top - 1,
                bottom: rect.top,
                ..rect
            };
            fill(dc, cap, palette::blend(ground, color, part));
        }
    }
}

/// `progress` is the share done, or the sweep's middle in marks.
pub(super) fn marks(
    count: usize,
    state: BarState,
    level: &LevelHistory,
    now: Instant,
    restored: bool,
    progress: f32,
    reduce_motion: bool,
) -> Vec<Mark> {
    let average = reduce_motion.then(|| level.average(now));
    (0..count)
        .map(|i| {
            let position = i as f32 / (count - 1).max(1) as f32;
            let earlier = restored && i * 4 < count;
            let on = |lit| (f32::from(u8::from(lit)), 0.0);
            let (light, added) = match state {
                _ if earlier => on(true),
                BarState::ListeningEarly
                | BarState::Listening
                | BarState::Restored
                | BarState::Reconnecting => {
                    let age = MARK_AGE * (count - 1 - i) as u32;
                    (1.0, LEVEL * average.unwrap_or_else(|| level.at(now - age)))
                }
                _ if state.sweeps() && reduce_motion => on(true),
                _ if state.sweeps() => {
                    let near = (1.0 - (i as f32 - progress).abs() / Sweep::REACH).max(0.0);
                    let light = near * near * (3.0 - 2.0 * near);
                    (light, 4.5 * light)
                }
                BarState::Copied
                | BarState::Error
                | BarState::DictationFailed
                | BarState::StartupTip
                | BarState::Holding => on(position < progress || progress >= 1.0),
                BarState::CopyFailed => on(true),
                _ => on(false),
            };
            Mark {
                height: BASE + added,
                light,
                restored: earlier,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const COUNT: usize = 60;

    #[test]
    fn reduced_motion_averages_listening_and_keeps_sweeps_still() {
        let now = Instant::now();
        let level = LevelHistory {
            samples: [
                (now - Duration::from_millis(1500), 0.0),
                (now - Duration::from_millis(750), 1.0),
                (now, 0.0),
            ]
            .into(),
        };
        let listening = marks(COUNT, BarState::Listening, &level, now, false, 0.0, true);
        for mark in &listening {
            assert!((mark.height - BASE - LEVEL / 2.0).abs() < 0.001 && mark.light == 1.0);
        }
        for state in [
            BarState::Transcribing,
            BarState::Stalled,
            BarState::Cleanup,
            BarState::Copying,
        ] {
            let first = marks(COUNT, state, &level, now, false, 0.25, true);
            let second = marks(COUNT, state, &level, now, false, 0.75, true);
            assert_eq!(first, second);
            assert!(first.iter().all(|mark| mark.light == 1.0));
        }
        for state in [BarState::Holding, BarState::Copied] {
            let first = marks(COUNT, state, &level, now, false, 0.25, true);
            let second = marks(COUNT, state, &level, now, false, 0.75, true);
            assert_ne!(first, second);
        }
    }

    #[test]
    fn level_history_stays_flat_and_moves_a_pulse_by_one_mark_per_interval() {
        let now = Instant::now();
        let mut level = LevelHistory::default();
        for age in (0..=170).rev() {
            level
                .samples
                .push_back((now - Duration::from_millis(age * 30), 0.5));
        }
        let steady = marks(COUNT, BarState::Listening, &level, now, false, 0.0, false);
        for mark in &steady {
            assert!((mark.height - BASE - LEVEL / 2.0).abs() < 0.001 && mark.light == 1.0);
        }

        level.samples.clear();
        for (millis, value) in [(60, 0.0), (30, 1.0), (0, 0.0)] {
            level
                .samples
                .push_back((now - Duration::from_millis(millis), value));
        }
        let time = now + Duration::from_millis(40);
        let pulse = marks(COUNT, BarState::Listening, &level, time, false, 0.0, false);
        let later = marks(
            COUNT,
            BarState::Listening,
            &level,
            time + MARK_AGE,
            false,
            0.0,
            false,
        );
        assert!((pulse[COUNT - 2].height - BASE - LEVEL).abs() < 0.001);
        assert_eq!(pulse[COUNT - 2].height, later[COUNT - 3].height);
        assert!(later[COUNT - 3].light == 1.0);
    }

    #[test]
    fn interpolation_moves_marks_by_at_most_a_tenth_of_their_height_per_tick() {
        let start = Instant::now();
        let tick = Duration::from_millis(30);
        let mut history = LevelHistory::default();
        let mut previous = marks(
            COUNT,
            BarState::Listening,
            &history,
            start,
            false,
            0.0,
            false,
        );
        for index in 0..200 {
            let now = start + tick * index;
            history.push(
                now,
                if index < 100 {
                    0.003 + index as f32 * 0.001
                } else {
                    0.0
                },
            );
            let next = marks(COUNT, BarState::Listening, &history, now, false, 0.0, false);
            for (old, new) in previous.iter().zip(&next) {
                assert!((old.height - new.height).abs() < (BASE + LEVEL) / 10.0);
            }
            previous = next;
        }
    }

    #[test]
    fn progress_and_restore_use_the_correct_marks() {
        let level = LevelHistory::default();
        let now = Instant::now();
        let row =
            |state, fraction, restored| marks(COUNT, state, &level, now, restored, fraction, false);
        for state in [
            BarState::Copied,
            BarState::Error,
            BarState::DictationFailed,
            BarState::StartupTip,
        ] {
            let lit = |progress| {
                row(state, progress, false)
                    .iter()
                    .filter(|mark| mark.light == 1.0)
                    .count()
            };
            assert!(lit(0.8) > lit(0.4));
            assert_eq!(lit(0.0), 0);
        }
        let hold = row(BarState::Holding, 0.5, false);
        assert!(hold[COUNT / 2 - 1].light == 1.0 && hold[COUNT / 2].light == 0.0);
        let restored = row(BarState::Restored, 0.0, true);
        assert!(
            restored[..COUNT / 4]
                .iter()
                .all(|mark| mark.light == 1.0 && mark.restored)
        );
        assert!(
            restored[COUNT / 4..]
                .iter()
                .all(|mark| mark.light == 1.0 && !mark.restored)
        );
    }

    #[test]
    fn a_new_animation_starts_from_the_marks_on_screen() {
        let level = LevelHistory::default();
        let start = Instant::now();
        let mut transition = Transition::default();
        let wave = vec![
            Mark {
                height: 14.0,
                light: 1.0,
                restored: false
            };
            60
        ];
        transition.ease(BarState::Listening, start, Vec::new, wave.clone());
        let mut previous = wave;
        for tick in 0..12 {
            let now = start + Duration::from_millis(tick * 30);
            let count = 84;
            let state = BarState::Transcribing;
            let next = marks(count, state, &level, now, false, -10.0, false);
            let shown = previous.clone();
            let row = transition.ease(state, now, || shown, next);
            for (old, new) in previous.iter().zip(&row) {
                assert!((old.height - new.height).abs() < 2.5, "tick {tick}");
                assert!((old.light - new.light).abs() < 0.25, "tick {tick}");
            }
            previous = row;
        }
        assert!(previous.iter().all(|mark| mark.height == BASE));
    }

    #[test]
    fn sweep_moves_softly_and_keeps_its_place_when_the_row_changes_width() {
        let level = LevelHistory::default();
        let start = Instant::now();
        let mut sweep = Sweep::start(start);
        let mut previous: Vec<Mark> = Vec::new();
        let mut brightest = 0.0_f32;
        for tick in 0..200 {
            let now = start + Duration::from_millis(tick * 30);
            // A button appears after a second, and goes after another.
            let count = if (33..66).contains(&tick) { 55 } else { 84 };
            sweep = sweep.advance(now, count);
            let center = sweep.center();
            let row = marks(
                count,
                BarState::Transcribing,
                &level,
                now,
                false,
                center,
                false,
            );
            for (old, new) in previous.iter().zip(&row) {
                assert!((old.light - new.light).abs() < 0.25, "tick {tick}");
                assert!((old.height - new.height).abs() < 1.0, "tick {tick}");
            }
            brightest = row
                .iter()
                .fold(brightest, |most, mark| most.max(mark.light));
            previous = row;
        }
        assert!(brightest > 0.95);
    }
}
