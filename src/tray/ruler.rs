use crate::overlay::BarState;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Mark {
    pub(super) height: f32,
    pub(super) lit: bool,
    pub(super) restored: bool,
}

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
            let (lit, added) = if earlier {
                (true, 0.0)
            } else {
                match state {
                    BarState::ListeningEarly
                    | BarState::Listening
                    | BarState::Restored
                    | BarState::Reconnecting => {
                        let age = MARK_AGE * (count - 1 - i) as u32;
                        (true, LEVEL * average.unwrap_or_else(|| level.at(now - age)))
                    }
                    BarState::Transcribing
                    | BarState::Stalled
                    | BarState::Cleanup
                    | BarState::Copying
                        if reduce_motion =>
                    {
                        (true, 0.0)
                    }
                    BarState::Transcribing
                    | BarState::Stalled
                    | BarState::Cleanup
                    | BarState::Copying => {
                        let center = progress * 1.26 - 0.13;
                        let falloff = (1.0 - (position - center).abs() / 0.13).max(0.0);
                        (
                            falloff > 0.0,
                            4.5 * falloff * falloff * (3.0 - 2.0 * falloff),
                        )
                    }
                    BarState::Copied
                    | BarState::Error
                    | BarState::DictationFailed
                    | BarState::StartupTip
                    | BarState::Holding => (position < progress || progress >= 1.0, 0.0),
                    BarState::CopyFailed => (true, 0.0),
                    _ => (false, 0.0),
                }
            };
            Mark {
                height: BASE + added,
                lit,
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
            assert!((mark.height - BASE - LEVEL / 2.0).abs() < 0.001 && mark.lit);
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
            assert!(first.iter().all(|mark| mark.lit));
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
            assert!((mark.height - BASE - LEVEL / 2.0).abs() < 0.001 && mark.lit);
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
        assert!(later[COUNT - 3].lit);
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
                    .filter(|mark| mark.lit)
                    .count()
            };
            assert!(lit(0.8) > lit(0.4));
            assert_eq!(lit(0.0), 0);
        }
        let hold = row(BarState::Holding, 0.5, false);
        assert!(hold[COUNT / 2 - 1].lit && !hold[COUNT / 2].lit);
        let restored = row(BarState::Restored, 0.0, true);
        assert!(
            restored[..COUNT / 4]
                .iter()
                .all(|mark| mark.lit && mark.restored)
        );
        assert!(
            restored[COUNT / 4..]
                .iter()
                .all(|mark| mark.lit && !mark.restored)
        );
        let sweep = row(BarState::Stalled, 0.5, false);
        assert!(sweep[COUNT / 2].lit && !sweep[0].lit);
        assert!(sweep[COUNT / 2].height > BASE + 4.0);
    }
}
