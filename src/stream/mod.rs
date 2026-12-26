use crate::transcript::{clean_text, needs_space};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

pub(super) const SAMPLE_RATE: u32 = 24_000;
pub(super) const FRAME_SAMPLES: usize = 1024;
pub(super) use recording::{Recording, RecordingUpdate};

fn start(session_id: &str, segment: usize) -> Value {
    json!({
        "type": "session.start",
        "dictation_session_id": session_id,
        "attempt_id": segment.to_string(),
        "client_capabilities": ["server_stop_requested"],
        "config": {
            "input_audio_format": "pcm16",
            "sample_rate_hz": SAMPLE_RATE,
            "num_channels": 1,
            "max_buffer_size_bytes": 4194304,
            "max_utterance_duration_ms": 30000,
            "session_ttl_ms": 300000,
            "provider_mode": "streaming_sse",
            "transcript_delivery_mode": "segment",
            "vad": {
                "type": "server_vad",
                "threshold": 0.5,
                "prefix_padding_ms": 300,
                "silence_duration_ms": 500
            }
        }
    })
}

fn append(samples: &[i16]) -> Value {
    let bytes: Vec<_> = samples
        .iter()
        .flat_map(|sample| sample.to_le_bytes())
        .collect();
    json!({"type": "audio.append", "audio": STANDARD.encode(bytes)})
}

fn close() -> Value {
    json!({"type": "session.close"})
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum Event {
    #[serde(rename = "session.started")]
    Started,
    #[serde(rename = "session.updated")]
    Updated { session: ServerSession },
    #[serde(rename = "session.stop_requested")]
    StopRequested,
    #[serde(rename = "session.error")]
    Error { fatal: bool },
    #[serde(rename = "transcript.failed")]
    Failed,
    #[serde(rename = "speech.started")]
    SpeechStarted { utterance_id: String },
    #[serde(rename = "speech.stopped")]
    SpeechStopped { utterance_id: String },
    #[serde(rename = "transcript.segment", alias = "transcript.delta")]
    Partial {
        utterance_id: String,
        revision: u64,
        text: String,
    },
    #[serde(rename = "transcript.final")]
    Final {
        utterance_id: String,
        revision: u64,
        text: String,
    },
    #[serde(other)]
    Ignored,
}

#[derive(Deserialize)]
struct ServerSession {
    status: String,
}

impl Event {
    fn closed(&self) -> bool {
        matches!(self, Self::Updated { session } if session.status == "closed")
    }
}

/// What a dictation still holds: its text so far and the audio of the streams
/// that have no final text yet. Clones share the audio.
#[derive(Clone, Default)]
pub struct Unfinished {
    pub(super) transcript: StreamTranscript,
    pub(super) audio: Vec<(usize, Arc<Vec<i16>>)>,
}

impl Unfinished {
    pub(super) fn text(&self) -> String {
        self.transcript.text()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.text().trim().is_empty()
            && self
                .audio
                .iter()
                .all(|(_, audio)| audio.iter().all(|&sample| sample == 0))
    }

    /// Continues this dictation with a later one.
    pub(super) fn append(&mut self, later: Self) {
        let offset = self.transcript.segments.len();
        self.transcript.segments.extend(later.transcript.segments);
        self.audio.extend(
            later
                .audio
                .into_iter()
                .map(|(index, audio)| (index + offset, audio)),
        );
    }
}

#[derive(Clone, Default)]
pub(super) struct StreamTranscript {
    segments: Vec<SegmentText>,
}

#[derive(Clone, Default)]
struct SegmentText {
    utterances: Vec<(String, Utterance)>,
    recovered: Option<String>,
}

#[derive(Clone, Default)]
struct Utterance {
    partial: Option<(u64, String)>,
    final_text: Option<(u64, String)>,
    had_partial_text: bool,
}

impl StreamTranscript {
    pub(super) fn begin_segment(&mut self) -> usize {
        let index = self.segments.len();
        self.segments.push(SegmentText::default());
        index
    }

    fn apply(&mut self, segment: usize, event: &Event) -> bool {
        let (id, revision) = match event {
            Event::SpeechStarted { utterance_id } | Event::SpeechStopped { utterance_id } => {
                (utterance_id, None)
            }
            Event::Partial {
                utterance_id,
                revision,
                text,
            } => (utterance_id, Some((false, *revision, text))),
            Event::Final {
                utterance_id,
                revision,
                text,
            } => (utterance_id, Some((true, *revision, text))),
            _ => return false,
        };
        let segment = &mut self.segments[segment];
        let index = segment.utterances.iter().position(|(known, _)| known == id);
        let index = index.unwrap_or_else(|| {
            let index = segment.utterances.len();
            segment.utterances.push((id.clone(), Utterance::default()));
            index
        });
        let utterance = &mut segment.utterances[index].1;
        let Some((is_final, revision, text)) = revision else {
            return false;
        };
        let slot = if is_final {
            &mut utterance.final_text
        } else if utterance.final_text.is_some() {
            return false;
        } else {
            &mut utterance.partial
        };
        if slot.as_ref().is_some_and(|(known, _)| *known >= revision) {
            return false;
        }
        *slot = Some((revision, text.clone()));
        if !is_final && !text.trim().is_empty() {
            utterance.had_partial_text = true;
        }
        true
    }

    fn has_unfinished_utterances(&self, segment: usize) -> bool {
        self.segments[segment]
            .utterances
            .iter()
            .any(|(_, utterance)| utterance.had_partial_text && utterance.final_text.is_none())
    }

    pub(super) fn recover(&mut self, segment: usize, text: String) {
        let segment = &mut self.segments[segment];
        segment.recovered = Some(text);
        segment.utterances.clear();
    }

    pub(super) fn text(&self) -> String {
        let mut full = String::new();
        for segment in &self.segments {
            if let Some(text) = &segment.recovered {
                join(&mut full, text);
            } else {
                for (_, utterance) in &segment.utterances {
                    if let Some((_, text)) =
                        utterance.final_text.as_ref().or(utterance.partial.as_ref())
                    {
                        join(&mut full, text);
                    }
                }
            }
        }
        clean_text(&full)
    }
}

pub(super) fn join(full: &mut String, part: &str) {
    let part = part.trim();
    if needs_space(full.chars().next_back(), part.chars().next()) {
        full.push(' ');
    }
    full.push_str(part);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(value: Value) -> Event {
        serde_json::from_value(value).unwrap()
    }

    fn transcript(kind: &str, id: &str, revision: u64, text: &str) -> Event {
        event(json!({"type": kind, "utterance_id": id, "revision": revision, "text": text}))
    }

    #[test]
    fn outgoing_messages_use_the_streaming_format() {
        let request = start("dflow-id", 2);
        assert_eq!(request["attempt_id"], "2");
        assert_eq!(request["config"]["sample_rate_hz"], 24_000);
        assert_eq!(append(&[0x201, -1])["audio"], "AQL//w==");
        assert_eq!(close()["type"], "session.close");
    }

    #[test]
    fn stream_keeps_latest_revision_and_prefers_the_final() {
        let mut text = StreamTranscript::default();
        let segment = text.begin_segment();
        assert!(text.apply(segment, &transcript("transcript.delta", "a", 2, " A word")));
        assert!(!text.apply(segment, &transcript("transcript.segment", "a", 1, "A")));
        assert!(text.has_unfinished_utterances(segment));
        assert_eq!(text.text(), "A word");
        assert!(text.apply(segment, &transcript("transcript.final", "a", 3, "A word.")));
        assert!(!text.apply(segment, &transcript("transcript.delta", "a", 4, "Ignore")));
        assert!(!text.has_unfinished_utterances(segment));
        assert_eq!(text.text(), "A word.");
    }

    #[test]
    fn stream_keeps_first_event_order_and_recovers_in_place() {
        let mut text = StreamTranscript::default();
        let first = text.begin_segment();
        let second = text.begin_segment();
        text.apply(
            first,
            &event(json!({"type":"speech.started","utterance_id":"a"})),
        );
        text.apply(first, &transcript("transcript.final", "b", 1, " 世界 "));
        text.apply(first, &transcript("transcript.final", "a", 1, " 你好 "));
        text.apply(second, &transcript("transcript.final", "a", 1, "！"));
        assert_eq!(text.text(), "你好世界！");
        text.recover(first, "再见".into());
        assert_eq!(text.text(), "再见！");
    }

    #[test]
    fn stream_joins_cjk_utterances_without_spaces_at_punctuation() {
        let mut text = StreamTranscript::default();
        let segment = text.begin_segment();
        text.apply(segment, &transcript("transcript.final", "a", 1, "第一句。"));
        text.apply(segment, &transcript("transcript.final", "b", 1, "第二句，"));
        text.apply(
            segment,
            &transcript("transcript.final", "c", 1, "然后 DFlow 继续。"),
        );
        assert_eq!(text.text(), "第一句。第二句，然后 DFlow 继续。");
    }

    #[test]
    fn stream_joins_recovered_cjk_punctuation_to_latin_text() {
        let mut text = StreamTranscript::default();
        let first = text.begin_segment();
        let second = text.begin_segment();
        text.recover(first, "你好：".into());
        text.apply(second, &transcript("transcript.final", "a", 1, "Hello"));
        assert_eq!(text.text(), "你好：Hello");
    }

    #[test]
    fn stream_ignores_noise_and_detects_nested_close_status() {
        let mut text = StreamTranscript::default();
        let segment = text.begin_segment();
        for kind in ["session.updated", "audio.frame_processed", "future.event"] {
            let event = event(json!({"type":kind,"session":{"status":"active"}}));
            assert!(!event.closed());
            assert!(!text.apply(segment, &event));
        }
        assert!(event(json!({"type":"session.updated","session":{"status":"closed"}})).closed());
        assert!(matches!(
            event(json!({"type":"session.error","fatal":true})),
            Event::Error { fatal: true }
        ));
        assert!(text.text().is_empty());
    }
}
mod connection;
mod recording;
mod socket;
