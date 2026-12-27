use crate::{
    overlay::{BarState, COMPLETED_PREVIEW_TIME, fill, scale_preview},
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
const MARK_AGE: Duration = Duration::from_millis(47);
/// Space from one dot to the next, in 96-dpi pixels, both ways.
pub(super) const DOT_PITCH: i32 = 4;
const HISTORY: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct LevelHistory {
    samples: VecDeque<(Instant, f32)>,
    outline: Outline,
    /// When the first and the latest level came in.
    span: Option<(Instant, Instant)>,
}

/// The loudness of a whole dictation, in at most `LIMIT` steps however long it
/// gets. Holds levels only, never audio.
struct Outline {
    steps: Vec<f32>,
    /// How many samples make a step, and the ones waiting for the next.
    width: u32,
    sum: f32,
    filled: u32,
}

impl Default for Outline {
    fn default() -> Self {
        Self {
            steps: Vec::new(),
            width: 1,
            sum: 0.0,
            filled: 0,
        }
    }
}

impl Outline {
    const LIMIT: usize = 512;

    fn push(&mut self, level: f32) {
        self.sum += level;
        self.filled += 1;
        if self.filled < self.width {
            return;
        }
        self.steps.push(self.sum / self.filled as f32);
        (self.sum, self.filled) = (0.0, 0);
        if self.steps.len() == Self::LIMIT {
            self.steps = self
                .steps
                .chunks(2)
                .map(|pair| pair.iter().sum::<f32>() / pair.len() as f32)
                .collect();
            self.width *= 2;
        }
    }

    /// The outline in `count` columns, stretched to the full height.
    fn columns(&self, count: usize) -> Vec<f32> {
        let steps = self.steps.len();
        if steps == 0 {
            return vec![0.0; count];
        }
        let columns: Vec<f32> = (0..count)
            .map(|i| {
                if steps > count {
                    let part = &self.steps[i * steps / count..(i + 1) * steps / count];
                    return part.iter().sum::<f32>() / part.len() as f32;
                }
                let place = i as f32 * (steps - 1) as f32 / (count - 1).max(1) as f32;
                let (from, to) = (place as usize, (place as usize + 1).min(steps - 1));
                self.steps[from] + (self.steps[to] - self.steps[from]) * place.fract()
            })
            .collect();
        let low = columns.iter().copied().fold(1.0, f32::min);
        let high = columns.iter().copied().fold(0.0, f32::max);
        if high - low < 0.05 {
            return columns;
        }
        columns
            .iter()
            .map(|level| (level - low) / (high - low))
            .collect()
    }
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
        let level = current + (level - current) * mix;
        self.outline.push(level);
        self.span = Some((self.span.map_or(time, |(first, _)| first), time));
        self.samples.push_back((time, level));
        while self
            .samples
            .front()
            .is_some_and(|(first, _)| time.duration_since(*first) > HISTORY)
        {
            self.samples.pop_front();
        }
    }

    /// How long the recording has run. It stays when the recording stops.
    pub(super) fn elapsed(&self) -> Option<Duration> {
        self.span.map(|(first, last)| last - first)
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

    pub(super) fn at(&self, time: Instant) -> f32 {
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
    const MARKS_PER_SECOND: f32 = 67.0;
    /// Marks lit on each side of the middle.
    const REACH: f32 = 15.0;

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

/// A dot on its way from the red light to its place in the display.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Particle {
    /// Its top left corner from that of the light's area, in 96-dpi pixels.
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) light: f32,
}

/// Rows of dots in the bar's display.
pub(super) const ROWS: i32 = 5;
/// Where the display starts, from the left of the light's area.
pub(super) const DISPLAY_LEFT: i32 = 24;
/// The most columns a particle flies past before it lands.
const FLIGHT: i64 = 13;

/// A number from 0 to 1 that is always the same for the same dot.
fn chance(column: i64, row: i32, salt: f64) -> f32 {
    let wave = ((column as f64 * 3.7 + f64::from(row) * 23.1 + salt) * 127.1).sin() * 43758.5;
    (wave - wave.floor()) as f32
}

/// How many columns into the display this dot lands.
fn landing(column: i64, row: i32) -> i64 {
    3 + (chance(column, row, 0.0) * (FLIGHT - 2) as f32) as i64
}

/// The dots in flight, and the display's columns while they fly. The newest
/// sound is at the light and moves right. Every dot leaves the light when its
/// sound is heard, and shows in the display from the column where it lands.
pub(super) fn emit(level: &LevelHistory, now: Instant, marks: &mut [Mark]) -> Vec<Particle> {
    let Some((first, _)) = level.span else {
        return Vec::new();
    };
    let time = now.saturating_duration_since(first).as_secs_f64() / MARK_AGE.as_secs_f64();
    let newest = time.floor() as i64;
    for (index, mark) in marks.iter_mut().enumerate().take(FLIGHT as usize + 1) {
        for row in 0..ROWS {
            if (index as i64) < landing(newest - index as i64, row) {
                mark.hidden |= 1 << row;
            }
        }
    }
    let mut flying = Vec::new();
    for column in (newest - FLIGHT).max(0)..=newest {
        let age = (time - column as f64) as f32;
        let loud = level.at(first + MARK_AGE.mul_f64(column as f64));
        for row in 0..ROWS {
            let light = (1.0 + (ROWS - 1) as f32 * loud - row as f32).clamp(0.0, 1.0);
            let part = age / landing(column, row) as f32;
            if part >= 1.0 || light <= 0.05 {
                continue;
            }
            let from = (11.0, 5.0 + 7.0 * chance(column, row, 1.3));
            let to = (
                (DISPLAY_LEFT + landing(column, row) as i32 * DOT_PITCH) as f32,
                ((ROWS - 1 - row) * DOT_PITCH) as f32,
            );
            let settle = part * part * (3.0 - 2.0 * part);
            let stray = (chance(column, row, 2.9) - 0.5)
                * 16.0
                * (0.12 + loud).min(1.0)
                * (std::f32::consts::PI * part).sin();
            let glint = part.max(chance(column, row, 5.7));
            flying.push(Particle {
                x: from.0 + (to.0 - from.0) * part,
                y: (from.1 + (to.1 - from.1) * settle + stray).clamp(0.0, 16.0),
                light: light * (0.62 + 0.38 * glint),
            });
        }
    }
    flying
}

/// The recording time, such as 0:07, 12:30 or 1:02:03.
pub(super) fn clock(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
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
            _ if self.hears() => 0,
            _ if self.sweeps() => 1,
            Self::Holding => 2,
            Self::Copied | Self::Error | Self::DictationFailed | Self::StartupTip => 3,
            Self::CopyFailed => 4,
            _ => 5,
        }
    }

    /// Whether the marks show the voice as it comes in.
    pub(super) fn hears(self) -> bool {
        matches!(
            self,
            Self::ListeningEarly | Self::Listening | Self::Restored | Self::Reconnecting
        )
    }

    /// Whether DFlow is working on something with no known end.
    pub(super) fn sweeps(self) -> bool {
        matches!(self, Self::Transcribing | Self::Stalled | Self::Cleanup)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Mark {
    pub(super) height: f32,
    /// From 0, unlit, to 1.
    pub(super) light: f32,
    pub(super) restored: bool,
    /// Bit `n` hides row `n`, whose dot has not landed yet.
    pub(super) hidden: u8,
}

impl Mark {
    /// Draws the mark as a column of dots up from `bottom`. A dot the
    /// level only partly reaches is partly lit, which keeps the motion smooth.
    pub(super) fn draw(
        &self,
        dc: HDC,
        left: i32,
        bottom: i32,
        dpi: i32,
        [unlit, color]: [COLORREF; 2],
    ) {
        let size = scale_preview(2, dpi);
        let reach = 1.0 + (self.height - BASE) / LEVEL * (ROWS - 1) as f32;
        for row in 0..ROWS {
            let foot = bottom - row * scale_preview(DOT_PITCH, dpi);
            let light = if self.hidden & (1 << row) == 0 {
                self.light * (reach - row as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let dot = RECT {
                left,
                top: foot - size,
                right: left + size,
                bottom: foot,
            };
            let ink = palette::blend(unlit, color, (light * 100.0).round() as u32);
            fill(dc, dot, ink);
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
    // After a copy, the dictation's own shape rises once from the left.
    let voice = if state == BarState::Copied {
        level.outline.columns(count)
    } else {
        Vec::new()
    };
    let shown_for = (1.0 - progress) * COMPLETED_PREVIEW_TIME.as_secs_f32();
    let risen = |position: f32| {
        let part = ((shown_for - 0.15 * position) / 0.35).clamp(0.0, 1.0);
        if reduce_motion {
            1.0
        } else {
            1.0 - (1.0 - part).powi(3)
        }
    };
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
                BarState::Copied => {
                    let (light, _) = on(position < progress || progress >= 1.0);
                    (light, LEVEL * voice[i] * risen(position))
                }
                BarState::Error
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
                hidden: 0,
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
            ..Default::default()
        };
        let listening = marks(COUNT, BarState::Listening, &level, now, false, 0.0, true);
        for mark in &listening {
            assert!((mark.height - BASE - LEVEL / 2.0).abs() < 0.001 && mark.light == 1.0);
        }
        for state in [BarState::Transcribing, BarState::Stalled, BarState::Cleanup] {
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
        let time = now + MARK_AGE - Duration::from_millis(30);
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
    fn the_whole_dictation_keeps_its_shape_after_a_copy() {
        // An hour that is loud, silent, then loud again.
        let start = Instant::now();
        let mut level = LevelHistory::default();
        for index in 0..120_000 {
            let loud = !(40_000..80_000).contains(&index);
            level.push(
                start + Duration::from_millis(index * 30),
                if loud { 0.3 } else { 0.0 },
            );
        }
        assert!(level.outline.steps.len() < Outline::LIMIT);
        let now = start;
        let row =
            |progress, still| marks(COUNT, BarState::Copied, &level, now, false, progress, still);
        let settled = row(0.7, false);
        assert!(settled[5].height > BASE + LEVEL * 0.9);
        assert!(settled[COUNT / 2].height < BASE + LEVEL * 0.1);
        assert!(settled[COUNT - 5].height > BASE + LEVEL * 0.9);
        // It starts flat, unless motion is reduced.
        assert_eq!(row(1.0, false)[5].height, BASE);
        assert!(row(1.0, true)[5].height > BASE + LEVEL * 0.9);
    }

    #[test]
    fn every_dot_is_either_in_flight_or_in_the_display() {
        let start = Instant::now();
        let mut level = LevelHistory::default();
        for index in 0..100 {
            level.push(start + Duration::from_millis(index * 30), 0.3);
        }
        let now = start + Duration::from_millis(99 * 30);
        let mut row = marks(COUNT, BarState::Listening, &level, now, false, 0.0, false);
        row.reverse();
        let flying = emit(&level, now, &mut row);
        let hidden: u32 = row.iter().map(|mark| mark.hidden.count_ones()).sum();
        assert_eq!(flying.len() as u32, hidden);
        assert!(row[FLIGHT as usize..].iter().all(|mark| mark.hidden == 0));
        for dot in flying {
            let last = (DISPLAY_LEFT + FLIGHT as i32 * DOT_PITCH) as f32;
            assert!((11.0..=last).contains(&dot.x) && (0.0..=16.0).contains(&dot.y));
        }
        assert!(emit(&LevelHistory::default(), now, &mut row).is_empty());
        assert_eq!(level.elapsed(), Some(Duration::from_millis(2970)));
    }

    #[test]
    fn the_clock_grows_with_the_recording() {
        for (seconds, text) in [(7, "0:07"), (754, "12:34"), (3723, "1:02:03")] {
            assert_eq!(clock(Duration::from_secs(seconds)), text);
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
                restored: false,
                hidden: 0,
            };
            60
        ];
        transition.ease(BarState::Listening, start, Vec::new, wave.clone());
        let mut previous = wave;
        for tick in 0..12 {
            let now = start + Duration::from_millis(tick * 30);
            let count = 84;
            let state = BarState::Transcribing;
            let next = marks(count, state, &level, now, false, -Sweep::REACH, false);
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
