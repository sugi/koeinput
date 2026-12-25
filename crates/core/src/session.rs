use crate::SAMPLE_RATE;
use crate::config::Config;
use crate::postprocess::{PostProcessor, end_sentence, join_segments};
use crate::recognizer::{Recognizer, RecognizerError};
use crate::vad::{Segment, Vad};
use std::sync::Arc;

const PAD: usize = 1600;

/// Audio kept before and after a chunk of the final text, and the silence added behind it.
/// Models drop the first or last words of a chunk when speech touches its edge.
const FINAL_LEAD: usize = 4800;
const FINAL_TRAIL: usize = 8000;
const FINAL_SILENCE: usize = 8000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Starting,
    Recording,
    Finalizing,
    Done,
    Cancelled,
    Error,
}

impl State {
    pub fn as_str(&self) -> &'static str {
        match self {
            State::Starting => "starting",
            State::Recording => "recording",
            State::Finalizing => "finalizing",
            State::Done => "done",
            State::Cancelled => "cancelled",
            State::Error => "error",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    State(State),
    Partial(String),
    Final(String),
    Error { code: String, message: String },
}

#[derive(Debug, Clone, Copy)]
pub struct SessionConfig {
    pub partial_interval: usize,
    pub tail: usize,
    pub min_length: usize,
    pub max_length: usize,
    /// Most audio of the final text decoded whole, chunk by chunk from the last one; 0 = off.
    pub final_full_max: usize,
    /// Silence between speech segments that starts a new chunk of the final text; 0 = never split.
    pub final_split_silence: usize,
}

impl SessionConfig {
    pub fn from_config(c: &Config) -> Self {
        let ms = |v: u64| (v as usize) * SAMPLE_RATE as usize / 1000;
        Self {
            partial_interval: ms(c.partial_interval_ms),
            tail: ms(c.tail_ms),
            min_length: ms(c.min_length_ms),
            max_length: ms(c.max_length_ms),
            final_full_max: ms(c.final_full_max_ms),
            final_split_silence: ms(c.final_split_silence_ms),
        }
    }
}

pub struct Session {
    cfg: SessionConfig,
    rec: Arc<dyn Recognizer>,
    final_rec: Option<Arc<dyn Recognizer>>,
    vad: Box<dyn Vad>,
    post: Arc<PostProcessor>,
    audio: Vec<f32>,
    fixed: Vec<(Segment, String)>,
    last_partial: String,
    next_tick: usize,
    stop_at: Option<usize>,
    len_at_stop: Option<usize>,
    state: State,
}

impl Session {
    pub fn new(
        cfg: SessionConfig,
        rec: Arc<dyn Recognizer>,
        vad: Box<dyn Vad>,
        post: Arc<PostProcessor>,
    ) -> Self {
        Self {
            cfg,
            rec,
            final_rec: None,
            vad,
            post,
            audio: Vec::new(),
            fixed: Vec::new(),
            last_partial: String::new(),
            next_tick: cfg.partial_interval,
            stop_at: None,
            len_at_stop: None,
            state: State::Starting,
        }
    }

    /// Decodes each chunk of the final text; partials and the segment-join fallback keep using the main recognizer.
    pub fn with_final_recognizer(mut self, rec: Option<Arc<dyn Recognizer>>) -> Self {
        self.final_rec = rec;
        self
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn is_finished(&self) -> bool {
        matches!(self.state, State::Done | State::Cancelled | State::Error)
    }

    pub fn wants_audio(&self) -> bool {
        !self.is_finished() && self.stop_at.is_none_or(|t| self.audio.len() < t)
    }

    /// Pass all audio received since the previous call in one push; at most one partial decode happens per call.
    pub fn push(&mut self, samples: &[f32]) -> Vec<Event> {
        let mut ev = Vec::new();
        if self.is_finished() || samples.is_empty() {
            return ev;
        }
        if self.state == State::Starting {
            self.state = State::Recording;
            ev.push(Event::State(State::Recording));
        }
        self.audio.extend_from_slice(samples);
        self.vad.accept(samples);
        if let Err(e) = self.fix_finished() {
            return self.fail(ev, e);
        }
        if self.audio.len() >= self.cfg.max_length {
            if self.stop_at.is_none() {
                self.state = State::Finalizing;
                ev.push(Event::State(State::Finalizing));
            }
            ev.extend(self.finalize());
            return ev;
        }
        if let Some(t) = self.stop_at {
            if self.audio.len() >= t {
                ev.extend(self.finalize());
            }
            return ev;
        }
        if self.audio.len() >= self.next_tick {
            self.next_tick = self.audio.len() + self.cfg.partial_interval;
            match self.partial_text() {
                Ok(text) if !text.is_empty() && text != self.last_partial => {
                    self.last_partial = text.clone();
                    ev.push(Event::Partial(text));
                }
                Ok(_) => {}
                Err(e) => return self.fail(ev, e),
            }
        }
        ev
    }

    pub fn stop(&mut self) -> Vec<Event> {
        if self.is_finished() || self.stop_at.is_some() {
            return Vec::new();
        }
        self.state = State::Finalizing;
        let mut ev = vec![Event::State(State::Finalizing)];
        self.len_at_stop = Some(self.audio.len());
        if self.audio.is_empty() || self.cfg.tail == 0 {
            ev.extend(self.finalize());
        } else {
            self.stop_at = Some(self.audio.len() + self.cfg.tail);
        }
        ev
    }

    pub fn end_of_audio(&mut self) -> Vec<Event> {
        if self.is_finished() {
            return Vec::new();
        }
        let mut ev = Vec::new();
        if self.state != State::Finalizing {
            self.state = State::Finalizing;
            ev.push(Event::State(State::Finalizing));
        }
        ev.extend(self.finalize());
        ev
    }

    pub fn cancel(&mut self) -> Vec<Event> {
        if self.is_finished() {
            return Vec::new();
        }
        self.state = State::Cancelled;
        vec![Event::State(State::Cancelled)]
    }

    pub fn abort(&mut self) -> bool {
        if self.is_finished() {
            return false;
        }
        self.state = State::Error;
        true
    }

    fn decode(&self, seg: Segment) -> Result<String, RecognizerError> {
        let s = seg.start.saturating_sub(PAD);
        let e = (seg.end + PAD).min(self.audio.len());
        self.rec.decode(&self.audio[s..e])
    }

    /// Decodes one chunk of the final text. Its margins stay between `after` and `before`,
    /// the speech of the neighbouring chunks.
    fn decode_chunk(
        &self,
        span: Segment,
        after: usize,
        before: usize,
    ) -> Result<String, RecognizerError> {
        let s = span.start.saturating_sub(FINAL_LEAD).max(after);
        let e = (span.end + FINAL_TRAIL).min(before);
        let mut samples = Vec::with_capacity(e - s + FINAL_SILENCE);
        samples.extend_from_slice(&self.audio[s..e]);
        samples.resize(e - s + FINAL_SILENCE, 0.0);
        self.final_rec
            .as_deref()
            .unwrap_or(&*self.rec)
            .decode(&samples)
    }

    fn fix_finished(&mut self) -> Result<(), RecognizerError> {
        for seg in self.vad.pop_finished() {
            let t = self.decode(seg)?;
            self.fixed.push((seg, t));
        }
        Ok(())
    }

    /// Raw texts of the final text's chunks: runs of segments without a split silence between them.
    fn final_chunks(&mut self) -> Result<Vec<String>, RecognizerError> {
        let rest = self.vad.finish();
        let segs: Vec<(Segment, Option<&str>)> = self
            .fixed
            .iter()
            .map(|(seg, t)| (*seg, Some(t.as_str())))
            .chain(rest.into_iter().map(|seg| (seg, None)))
            .collect();
        let split = self.cfg.final_split_silence;
        let chunks: Vec<_> = segs
            .chunk_by(|(a, _), (b, _)| split == 0 || b.start.saturating_sub(a.end) < split)
            .collect();
        let last = chunks.len().saturating_sub(1);
        let spans: Vec<Segment> = chunks
            .iter()
            .enumerate()
            .map(|(i, chunk)| Segment {
                start: chunk[0].0.start,
                end: if i == last {
                    self.audio.len()
                } else {
                    chunk[chunk.len() - 1].0.end
                },
            })
            .collect();
        let whole = self.decoded_whole(&spans);
        chunks
            .iter()
            .zip(whole)
            .enumerate()
            .map(|(i, (chunk, whole))| {
                if whole {
                    let after = if i == 0 { 0 } else { spans[i - 1].end };
                    let before = spans.get(i + 1).map_or(self.audio.len(), |s| s.start);
                    self.decode_chunk(spans[i], after, before)
                } else {
                    self.join_chunk(chunk)
                }
            })
            .collect()
    }

    /// From the last chunk back, each chunk that still fits in what is left of `final_full_max`
    /// is decoded whole, so the decode time at stop stays bounded for long recordings.
    fn decoded_whole(&self, spans: &[Segment]) -> Vec<bool> {
        let mut budget = self.cfg.final_full_max;
        let mut whole = vec![false; spans.len()];
        for (w, span) in whole.iter_mut().zip(spans).rev() {
            let len = span.end.saturating_sub(span.start);
            if budget > 0 && len <= budget {
                *w = true;
                budget -= len;
            }
        }
        whole
    }

    fn join_chunk(&self, segs: &[(Segment, Option<&str>)]) -> Result<String, RecognizerError> {
        let parts = segs
            .iter()
            .map(|(seg, t)| match t {
                Some(t) => Ok(t.to_string()),
                None => self.decode(*seg),
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(join_segments(&parts))
    }

    fn partial_text(&self) -> Result<String, RecognizerError> {
        let mut parts: Vec<String> = self.fixed.iter().map(|(_, t)| t.clone()).collect();
        if let Some(start) = self.vad.speech_start() {
            parts.push(self.decode(Segment {
                start,
                end: self.audio.len(),
            })?);
        }
        Ok(self.post.apply(&join_segments(&parts)))
    }

    fn finalize(&mut self) -> Vec<Event> {
        let mut ev = Vec::new();
        let chunks = match self.final_chunks() {
            Ok(c) => c,
            Err(e) => return self.fail(ev, e),
        };
        let speech_len = self.len_at_stop.unwrap_or(self.audio.len());
        let text = if speech_len < self.cfg.min_length {
            String::new()
        } else {
            let sentences: Vec<String> = chunks
                .iter()
                .map(|t| end_sentence(&self.post.apply(t)))
                .collect();
            join_segments(&sentences)
        };
        self.state = State::Done;
        ev.push(Event::Final(text));
        ev.push(Event::State(State::Done));
        ev
    }

    fn fail(&mut self, mut ev: Vec<Event>, e: RecognizerError) -> Vec<Event> {
        self.state = State::Error;
        ev.push(Event::Error {
            code: "model".into(),
            message: e.to_string(),
        });
        ev.push(Event::State(State::Error));
        ev
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{FakeRecognizer, FakeVad};
    use std::sync::Mutex;

    const S: usize = 16000;

    fn cfg() -> SessionConfig {
        SessionConfig {
            partial_interval: S / 2,
            tail: S / 4,
            min_length: S / 2,
            max_length: 10 * S,
            final_full_max: 30 * S,
            final_split_silence: 0,
        }
    }

    // Each test segment is filled with a distinct level; the fake maps the mean level to a word.
    fn rec() -> Arc<FakeRecognizer> {
        Arc::new(FakeRecognizer::new(|s| {
            let mean = s.iter().sum::<f32>() / s.len().max(1) as f32;
            Ok(if mean > 0.15 {
                "二".into()
            } else if mean > 0.05 {
                "一".into()
            } else {
                String::new()
            })
        }))
    }

    fn audio(parts: &[(usize, f32)]) -> Vec<f32> {
        parts
            .iter()
            .flat_map(|(n, v)| std::iter::repeat_n(*v, *n))
            .collect()
    }

    fn session(r: Arc<FakeRecognizer>, segs: Vec<Segment>) -> Session {
        Session::new(
            cfg(),
            r,
            Box::new(FakeVad::new(segs, S / 4)),
            Arc::new(PostProcessor::empty()),
        )
    }

    fn finals(ev: &[Event]) -> Vec<String> {
        ev.iter()
            .filter_map(|e| {
                if let Event::Final(t) = e {
                    Some(t.clone())
                } else {
                    None
                }
            })
            .collect()
    }

    #[test]
    fn first_audio_emits_recording_once() {
        let mut s = session(rec(), vec![]);
        assert_eq!(s.push(&[0.0; 320]), vec![Event::State(State::Recording)]);
        assert!(
            !s.push(&[0.0; 320])
                .contains(&Event::State(State::Recording))
        );
    }

    #[test]
    fn partials_follow_audio_time_and_never_queue() {
        let r = rec();
        let mut s = session(
            r.clone(),
            vec![Segment {
                start: 0,
                end: 4 * S,
            }],
        );
        let mut ev = Vec::new();
        for chunk in audio(&[(4 * S, 0.1)]).chunks(320).take(S / 320) {
            ev.extend(s.push(chunk));
        }
        let before = r.calls();
        assert_eq!(before, 2, "decodes in 1 s of audio");
        s.push(&audio(&[(2 * S, 0.1)]));
        assert_eq!(r.calls(), before + 1);
        let partials = ev
            .iter()
            .filter(|e| **e == Event::Partial("一".into()))
            .count();
        assert_eq!(partials, 1);
    }

    #[test]
    fn finished_segments_are_fixed_and_ordered() {
        let mut s = Session::new(
            SessionConfig {
                final_full_max: 0,
                ..cfg()
            },
            rec(),
            Box::new(FakeVad::new(
                vec![
                    Segment { start: 0, end: S },
                    Segment {
                        start: 2 * S,
                        end: 3 * S,
                    },
                ],
                S / 4,
            )),
            Arc::new(PostProcessor::empty()),
        );
        let mut ev = s.push(&audio(&[(S, 0.1), (S, 0.0), (S, 0.2), (S, 0.0)]));
        ev.extend(s.end_of_audio());
        assert_eq!(finals(&ev), vec!["一二。".to_string()]);
        assert_eq!(ev.last(), Some(&Event::State(State::Done)));
    }

    #[test]
    fn stop_waits_for_tail() {
        let mut s = session(
            rec(),
            vec![Segment {
                start: 0,
                end: 2 * S,
            }],
        );
        s.push(&audio(&[(S, 0.1)]));
        let ev = s.stop();
        assert_eq!(ev, vec![Event::State(State::Finalizing)]);
        assert!(s.wants_audio());
        assert!(finals(&s.push(&audio(&[(S / 8, 0.1)]))).is_empty());
        let ev = s.push(&audio(&[(S / 8, 0.1)]));
        assert_eq!(finals(&ev), vec!["一。".to_string()]);
        assert!(!s.wants_audio());
        assert!(s.is_finished());
    }

    #[test]
    fn stop_before_audio_gives_empty_final() {
        let mut s = session(rec(), vec![]);
        let ev = s.stop();
        assert_eq!(
            ev,
            vec![
                Event::State(State::Finalizing),
                Event::Final(String::new()),
                Event::State(State::Done)
            ]
        );
        assert!(s.is_finished());
        assert!(s.push(&[0.1; 320]).is_empty());
    }

    #[test]
    fn short_or_silent_recordings_give_empty_final() {
        let mut s = session(
            rec(),
            vec![Segment {
                start: 0,
                end: S / 4,
            }],
        );
        s.push(&audio(&[(S / 4, 0.1)]));
        assert_eq!(finals(&s.end_of_audio()), vec![String::new()]);
        let mut s = session(rec(), vec![]);
        s.push(&audio(&[(2 * S, 0.0)]));
        assert_eq!(finals(&s.end_of_audio()), vec![String::new()]);
    }

    #[test]
    fn cancel_emits_cancelled_and_no_final() {
        let mut s = session(
            rec(),
            vec![Segment {
                start: 0,
                end: 2 * S,
            }],
        );
        s.push(&audio(&[(S, 0.1)]));
        assert_eq!(s.cancel(), vec![Event::State(State::Cancelled)]);
        assert!(s.end_of_audio().is_empty());
        assert!(s.is_finished());
    }

    #[test]
    fn max_length_finalizes_automatically() {
        let mut s = Session::new(
            SessionConfig {
                max_length: 2 * S,
                ..cfg()
            },
            rec(),
            Box::new(FakeVad::always_speech()),
            Arc::new(PostProcessor::empty()),
        );
        let ev = s.push(&audio(&[(3 * S, 0.1)]));
        assert_eq!(finals(&ev), vec!["一。".to_string()]);
        assert!(s.is_finished());
    }

    #[test]
    fn recognizer_error_ends_session_with_error() {
        let r = Arc::new(FakeRecognizer::new(|_| {
            Err(RecognizerError::Decode("boom".into()))
        }));
        let mut s = session(r, vec![Segment { start: 0, end: S }]);
        let ev = s.push(&audio(&[(2 * S, 0.1)]));
        assert!(
            ev.iter()
                .any(|e| matches!(e, Event::Error { code, .. } if code == "model"))
        );
        assert_eq!(ev.last(), Some(&Event::State(State::Error)));
        assert!(s.is_finished());
    }

    #[test]
    fn abort_marks_finished_without_events() {
        let mut s = session(rec(), vec![]);
        s.push(&[0.1; 320]);
        assert!(s.abort());
        assert!(s.is_finished());
        assert_eq!(s.state(), State::Error);
        assert!(s.end_of_audio().is_empty());

        let mut s = session(rec(), vec![]);
        s.end_of_audio();
        assert_eq!(s.state(), State::Done);
        assert!(!s.abort());
        assert_eq!(s.state(), State::Done);
    }

    #[test]
    fn stop_with_zero_tail_finalizes_immediately() {
        let mut s = Session::new(
            SessionConfig { tail: 0, ..cfg() },
            rec(),
            Box::new(FakeVad::new(vec![Segment { start: 0, end: S }], S / 4)),
            Arc::new(PostProcessor::empty()),
        );
        s.push(&audio(&[(S, 0.1)]));
        let ev = s.stop();
        assert_eq!(finals(&ev), vec!["一。".to_string()]);
        assert_eq!(ev.last(), Some(&Event::State(State::Done)));
        assert!(s.is_finished());
    }

    #[test]
    fn min_length_excludes_tail() {
        let mut s = session(
            rec(),
            vec![Segment {
                start: 0,
                end: 4800,
            }],
        );
        s.push(&audio(&[(4800, 0.1)]));
        s.stop();
        let ev = s.push(&audio(&[(S / 4, 0.1)]));
        assert_eq!(finals(&ev), vec![String::new()]);
    }

    #[test]
    fn final_text_is_post_processed() {
        let post = Arc::new(PostProcessor::new(vec![("一".into(), "壱".into())]));
        let mut s = Session::new(
            cfg(),
            rec(),
            Box::new(FakeVad::new(vec![Segment { start: 0, end: S }], S / 4)),
            post,
        );
        s.push(&audio(&[(2 * S, 0.1)]));
        assert_eq!(finals(&s.end_of_audio()), vec!["壱。".to_string()]);
    }

    fn failing_rec() -> Arc<FakeRecognizer> {
        Arc::new(FakeRecognizer::new(|_| {
            Err(RecognizerError::Decode("boom".into()))
        }))
    }

    fn assert_model_error(ev: &[Event]) {
        let errors = ev
            .iter()
            .filter(|e| matches!(e, Event::Error { code, .. } if code == "model"))
            .count();
        assert_eq!(errors, 1, "{ev:?}");
        assert_eq!(ev.last(), Some(&Event::State(State::Error)), "{ev:?}");
        assert!(finals(ev).is_empty(), "{ev:?}");
    }

    #[test]
    fn recognizer_error_during_finalize() {
        let mut s = session(
            failing_rec(),
            vec![Segment {
                start: 0,
                end: 2 * S,
            }],
        );
        let ev = s.push(&audio(&[(S / 4, 0.1)]));
        assert_eq!(ev, vec![Event::State(State::Recording)]);
        let ev = s.end_of_audio();
        assert_model_error(&ev);
        assert_eq!(s.state(), State::Error);
        assert!(s.is_finished());
    }

    #[test]
    fn recognizer_error_on_partial_tick() {
        let mut s = session(
            failing_rec(),
            vec![Segment {
                start: 0,
                end: 4 * S,
            }],
        );
        let ev = s.push(&audio(&[(S, 0.1)]));
        assert!(!ev.iter().any(|e| matches!(e, Event::Partial(_))), "{ev:?}");
        assert_model_error(&ev);
        assert_eq!(s.state(), State::Error);
        assert!(s.is_finished());
        assert!(s.push(&audio(&[(S, 0.1)])).is_empty());
    }

    #[test]
    fn max_length_reached_during_tail() {
        let mut s = Session::new(
            SessionConfig {
                max_length: S + S / 8,
                ..cfg()
            },
            rec(),
            Box::new(FakeVad::new(vec![Segment { start: 0, end: S }], S / 4)),
            Arc::new(PostProcessor::empty()),
        );
        s.push(&audio(&[(S, 0.1)]));
        assert_eq!(s.stop(), vec![Event::State(State::Finalizing)]);
        assert!(finals(&s.push(&audio(&[(S / 16, 0.1)]))).is_empty());
        let ev = s.push(&audio(&[(S / 16, 0.1)]));
        assert_eq!(
            ev,
            vec![Event::Final("一。".into()), Event::State(State::Done)]
        );
        assert!(s.push(&audio(&[(S, 0.1)])).is_empty());
        assert!(s.end_of_audio().is_empty());
    }

    #[test]
    fn session_config_from_config() {
        let c = Config {
            partial_interval_ms: 500,
            tail_ms: 250,
            min_length_ms: 300,
            max_length_ms: 120_000,
            final_full_max_ms: 30_000,
            final_split_silence_ms: 800,
            ..Config::default()
        };
        let sc = SessionConfig::from_config(&c);
        assert_eq!(sc.partial_interval, 8000);
        assert_eq!(sc.tail, 4000);
        assert_eq!(sc.min_length, 4800);
        assert_eq!(sc.max_length, 1_920_000);
        assert_eq!(sc.final_full_max, 480_000);
        assert_eq!(sc.final_split_silence, 12_800);
    }

    const A: Segment = Segment {
        start: S / 2,
        end: 3 * S / 2,
    };
    // Still open when the recording stops.
    const B: Segment = Segment {
        start: 5 * S / 2,
        end: 5 * S,
    };
    const SPOKEN: usize = 4 * S;
    const END: usize = SPOKEN + S / 4;

    type Spans = Arc<Mutex<Vec<(usize, usize)>>>;

    // Sample i holds the value i, so the fake can tell which span of the recording it decoded.
    fn positions(range: std::ops::Range<usize>) -> Vec<f32> {
        range.map(|i| i as f32).collect()
    }

    fn span_rec(fail: fn(usize, usize) -> bool) -> (Arc<FakeRecognizer>, Spans) {
        tagged_span_rec("", fail)
    }

    fn tagged_span_rec(
        tag: &'static str,
        fail: fn(usize, usize) -> bool,
    ) -> (Arc<FakeRecognizer>, Spans) {
        let spans = Spans::default();
        let log = spans.clone();
        let r = FakeRecognizer::new(move |s| {
            let spoken = s.iter().rposition(|v| *v != 0.0);
            let (Some(first), Some(last)) = (s.first(), spoken.map(|i| s[i])) else {
                return Ok(String::new());
            };
            let (a, b) = (*first as usize, last as usize + 1);
            log.lock().unwrap().push((a, b));
            if fail(a, b) {
                return Err(RecognizerError::Decode("boom".into()));
            }
            // The filler is removed by post-processing, so the results show it ran.
            Ok(format!("えー{tag}[{a}-{b}]"))
        });
        (Arc::new(r), spans)
    }

    fn never(_: usize, _: usize) -> bool {
        false
    }

    fn text(a: usize, b: usize) -> String {
        format!("[{a}-{b}]")
    }

    fn sentence(a: usize, b: usize) -> String {
        text(a, b) + "。"
    }

    struct Spoken {
        partials: Vec<String>,
        early_spans: Vec<(usize, usize)>,
        after_stop: Vec<Event>,
        final_spans: Vec<(usize, usize)>,
    }

    // Speaks for SPOKEN samples in 0.1 s pushes, stops, then delivers the tail in one push.
    fn speak_and_stop(
        final_full_max: usize,
        segs: Vec<Segment>,
        fail: fn(usize, usize) -> bool,
    ) -> Spoken {
        speak_and_stop_with(
            SessionConfig {
                final_full_max,
                ..cfg()
            },
            segs,
            fail,
            None,
        )
    }

    fn speak_and_stop_with(
        cfg: SessionConfig,
        segs: Vec<Segment>,
        fail: fn(usize, usize) -> bool,
        final_rec: Option<Arc<dyn Recognizer>>,
    ) -> Spoken {
        let (r, spans) = span_rec(fail);
        let mut s = Session::new(
            cfg,
            r,
            Box::new(FakeVad::new(segs, S / 4)),
            Arc::new(PostProcessor::empty()),
        )
        .with_final_recognizer(final_rec);
        let mut ev = Vec::new();
        for chunk in positions(0..SPOKEN).chunks(1600) {
            ev.extend(s.push(chunk));
        }
        let partials = ev
            .iter()
            .filter_map(|e| match e {
                Event::Partial(t) => Some(t.clone()),
                _ => None,
            })
            .collect();
        let early_spans = spans.lock().unwrap().clone();
        let mut after_stop = s.stop();
        after_stop.extend(s.push(&positions(SPOKEN..END)));
        assert!(s.is_finished(), "{after_stop:?}");
        let final_spans = spans.lock().unwrap()[early_spans.len()..].to_vec();
        Spoken {
            partials,
            early_spans,
            after_stop,
            final_spans,
        }
    }

    #[test]
    fn final_decodes_whole_utterance() {
        let run = speak_and_stop(30 * S, vec![A, B], never);
        assert_eq!(run.final_spans, vec![(A.start - FINAL_LEAD, END)]);
        assert_eq!(
            finals(&run.after_stop),
            vec![sentence(A.start - FINAL_LEAD, END)]
        );
        assert_eq!(run.after_stop.last(), Some(&Event::State(State::Done)));
        assert_eq!(
            run.partials.last(),
            Some(&(text(A.start - PAD, A.end + PAD) + &text(B.start - PAD, SPOKEN)))
        );
        assert!(
            run.early_spans
                .iter()
                .all(|&(a, b)| b <= A.end + PAD || a >= B.start - PAD),
            "{:?}",
            run.early_spans
        );
    }

    #[test]
    fn whole_utterance_runs_to_the_end_of_the_recording() {
        let closed = Segment {
            start: 5 * S / 2,
            end: 7 * S / 2,
        };
        let run = speak_and_stop(30 * S, vec![A, closed], never);
        assert!(
            run.early_spans
                .contains(&(closed.start - PAD, closed.end + PAD)),
            "closed before stop: {:?}",
            run.early_spans
        );
        assert_eq!(run.final_spans, vec![(A.start - FINAL_LEAD, END)]);
        assert_eq!(
            finals(&run.after_stop),
            vec![sentence(A.start - FINAL_LEAD, END)]
        );
    }

    #[test]
    fn long_utterance_falls_back_to_segment_join() {
        let span = END - A.start;
        let run = speak_and_stop(span, vec![A, B], never);
        assert_eq!(
            run.final_spans,
            vec![(A.start - FINAL_LEAD, END)],
            "at the limit"
        );

        let run = speak_and_stop(span - 1, vec![A, B], never);
        assert_eq!(run.final_spans, vec![(B.start - PAD, END)]);
        assert_eq!(
            finals(&run.after_stop),
            vec![text(A.start - PAD, A.end + PAD) + &sentence(B.start - PAD, END)]
        );
    }

    #[test]
    fn final_full_disabled_with_zero() {
        let run = speak_and_stop(0, vec![A, B], never);
        assert_eq!(run.final_spans, vec![(B.start - PAD, END)]);
        assert_eq!(
            finals(&run.after_stop),
            vec![text(A.start - PAD, A.end + PAD) + &sentence(B.start - PAD, END)]
        );
    }

    #[test]
    fn whole_utterance_decode_error_reports_model_error() {
        let run = speak_and_stop(30 * S, vec![A, B], |a, b| a <= A.start && b > B.start);
        assert!(
            !run.early_spans
                .iter()
                .any(|&(a, b)| a <= A.start && b > B.start)
        );
        assert_eq!(run.final_spans, vec![(A.start - FINAL_LEAD, END)]);
        assert_model_error(&run.after_stop);
    }

    struct FinalStage {
        run: Spoken,
        calls: usize,
        spans: Vec<(usize, usize)>,
    }

    fn with_final_stage(final_full_max: usize, final_fail: fn(usize, usize) -> bool) -> FinalStage {
        let (f, spans) = tagged_span_rec("F", final_fail);
        let run = speak_and_stop_with(
            SessionConfig {
                final_full_max,
                ..cfg()
            },
            vec![A, B],
            never,
            Some(f.clone()),
        );
        let spans = spans.lock().unwrap().clone();
        FinalStage {
            run,
            calls: f.calls(),
            spans,
        }
    }

    #[test]
    fn final_stage_recognizer_decodes_the_whole_utterance() {
        let fs = with_final_stage(30 * S, never);
        assert_eq!(fs.spans, vec![(A.start - FINAL_LEAD, END)]);
        assert_eq!(
            finals(&fs.run.after_stop),
            vec![format!("F{}", sentence(A.start - FINAL_LEAD, END))]
        );
        assert!(fs.run.final_spans.is_empty(), "{:?}", fs.run.final_spans);
        assert_eq!(
            fs.run.partials.last(),
            Some(&(text(A.start - PAD, A.end + PAD) + &text(B.start - PAD, SPOKEN)))
        );
        assert_eq!(fs.run.after_stop.last(), Some(&Event::State(State::Done)));
    }

    #[test]
    fn over_the_limit_the_main_recognizer_joins_the_segments() {
        let fs = with_final_stage(END - A.start - 1, never);
        assert_eq!(fs.calls, 0, "{:?}", fs.spans);
        assert_eq!(fs.run.final_spans, vec![(B.start - PAD, END)]);
        assert_eq!(
            finals(&fs.run.after_stop),
            vec![text(A.start - PAD, A.end + PAD) + &sentence(B.start - PAD, END)]
        );
        let fs = with_final_stage(0, never);
        assert_eq!(fs.calls, 0, "{:?}", fs.spans);
    }

    #[test]
    fn final_stage_decode_error_reports_model_error() {
        let fs = with_final_stage(30 * S, |_, _| true);
        assert_eq!(fs.calls, 1);
        assert!(fs.run.final_spans.is_empty(), "{:?}", fs.run.final_spans);
        assert_model_error(&fs.run.after_stop);
    }

    #[test]
    fn no_speech_still_gives_empty_final() {
        let run = speak_and_stop(30 * S, vec![], never);
        assert!(run.early_spans.is_empty(), "{:?}", run.early_spans);
        assert!(run.final_spans.is_empty(), "{:?}", run.final_spans);
        assert_eq!(finals(&run.after_stop), vec![String::new()]);
        assert_eq!(run.after_stop.last(), Some(&Event::State(State::Done)));
    }

    const GAP: usize = B.start - A.end;

    fn split_at(final_split_silence: usize) -> SessionConfig {
        SessionConfig {
            final_split_silence,
            ..cfg()
        }
    }

    #[test]
    fn a_shorter_silence_keeps_one_chunk() {
        for split in [GAP + 1, 0] {
            let run = speak_and_stop_with(split_at(split), vec![A, B], never, None);
            assert_eq!(
                run.final_spans,
                vec![(A.start - FINAL_LEAD, END)],
                "split {split}"
            );
            assert_eq!(
                finals(&run.after_stop),
                vec![sentence(A.start - FINAL_LEAD, END)],
                "split {split}"
            );
        }
    }

    #[test]
    fn a_long_enough_silence_starts_a_new_sentence() {
        let run = speak_and_stop_with(split_at(GAP), vec![A, B], never, None);
        assert_eq!(
            run.final_spans,
            vec![
                (A.start - FINAL_LEAD, A.end + FINAL_TRAIL),
                (B.start - FINAL_LEAD, END)
            ]
        );
        assert_eq!(
            finals(&run.after_stop),
            vec![
                sentence(A.start - FINAL_LEAD, A.end + FINAL_TRAIL)
                    + &sentence(B.start - FINAL_LEAD, END)
            ]
        );
        assert_eq!(run.after_stop.last(), Some(&Event::State(State::Done)));
    }

    #[test]
    fn chunk_margins_stop_at_the_neighbouring_speech_and_end_in_silence() {
        let b = Segment {
            start: A.end + FINAL_LEAD / 2,
            ..B
        };
        let lens = Arc::new(Mutex::new(Vec::new()));
        let log = lens.clone();
        let f = FakeRecognizer::new(move |s| {
            let silent = s.iter().rev().take_while(|v| **v == 0.0).count();
            log.lock().unwrap().push((s[0] as usize, s.len(), silent));
            Ok("あ".into())
        });
        let split = split_at(FINAL_LEAD / 2);
        speak_and_stop_with(split, vec![A, b], never, Some(Arc::new(f)));
        assert_eq!(
            *lens.lock().unwrap(),
            vec![
                (
                    A.start - FINAL_LEAD,
                    b.start - (A.start - FINAL_LEAD) + FINAL_SILENCE,
                    FINAL_SILENCE
                ),
                (A.end, END - A.end + FINAL_SILENCE, FINAL_SILENCE),
            ]
        );
    }

    #[test]
    fn a_chunk_over_the_limit_joins_its_segments_and_the_others_still_decode_whole() {
        let c1 = Segment {
            start: 5 * S / 2,
            end: 3 * S,
        };
        // Still open when the recording stops.
        let c2 = Segment {
            start: 13 * S / 4,
            end: 5 * S,
        };
        let cfg = SessionConfig {
            final_full_max: END - c1.start - 1,
            ..split_at(c1.start - A.end)
        };
        assert!(c2.start - c1.end < cfg.final_split_silence);
        assert!(A.end - A.start <= cfg.final_full_max);
        let run = speak_and_stop_with(cfg, vec![A, c1, c2], never, None);
        assert_eq!(
            run.final_spans,
            vec![
                (A.start - FINAL_LEAD, A.end + FINAL_TRAIL),
                (c2.start - PAD, END)
            ]
        );
        assert_eq!(
            finals(&run.after_stop),
            vec![
                sentence(A.start - FINAL_LEAD, A.end + FINAL_TRAIL)
                    + &text(c1.start - PAD, c1.end + PAD)
                    + &sentence(c2.start - PAD, END)
            ]
        );
    }

    #[test]
    fn the_latest_chunks_share_the_whole_decode_limit() {
        let c1 = Segment {
            start: 5 * S / 2,
            end: 3 * S,
        };
        // Still open when the recording stops.
        let c2 = Segment {
            start: 7 * S / 2,
            end: 5 * S,
        };
        let spans = [A.end - A.start, c1.end - c1.start, END - c2.start];
        let latest_two = spans[1] + spans[2];
        assert!(spans.iter().all(|&n| n < latest_two), "each fits alone");
        let run = |final_full_max| {
            let cfg = SessionConfig {
                final_full_max,
                ..split_at(c2.start - c1.end)
            };
            speak_and_stop_with(cfg, vec![A, c1, c2], never, None)
        };
        let whole = |s: Segment| sentence(s.start - FINAL_LEAD, s.end + FINAL_TRAIL);
        let joined = |s: Segment| sentence(s.start - PAD, s.end + PAD);
        let last = sentence(c2.start - FINAL_LEAD, END);

        let fits_all = run(spans.iter().sum());
        assert_eq!(
            fits_all.final_spans,
            vec![
                (A.start - FINAL_LEAD, A.end + FINAL_TRAIL),
                (c1.start - FINAL_LEAD, c1.end + FINAL_TRAIL),
                (c2.start - FINAL_LEAD, END)
            ]
        );
        assert_eq!(
            finals(&fits_all.after_stop),
            vec![whole(A) + &whole(c1) + &last]
        );

        let fits_two = run(latest_two + spans[0] - 1);
        assert_eq!(
            fits_two.final_spans,
            vec![
                (c1.start - FINAL_LEAD, c1.end + FINAL_TRAIL),
                (c2.start - FINAL_LEAD, END)
            ]
        );
        assert_eq!(
            finals(&fits_two.after_stop),
            vec![joined(A) + &whole(c1) + &last]
        );

        let fits_last = run(latest_two - 1);
        assert_eq!(fits_last.final_spans, vec![(c2.start - FINAL_LEAD, END)]);
        assert_eq!(
            finals(&fits_last.after_stop),
            vec![joined(A) + &joined(c1) + &last]
        );
    }

    #[test]
    fn the_final_stage_recognizer_decodes_every_chunk() {
        let (f, spans) = tagged_span_rec("F", never);
        let run = speak_and_stop_with(split_at(GAP), vec![A, B], never, Some(f));
        assert_eq!(
            *spans.lock().unwrap(),
            vec![
                (A.start - FINAL_LEAD, A.end + FINAL_TRAIL),
                (B.start - FINAL_LEAD, END)
            ]
        );
        assert!(run.final_spans.is_empty(), "{:?}", run.final_spans);
        assert_eq!(
            finals(&run.after_stop),
            vec![format!(
                "F{}F{}",
                sentence(A.start - FINAL_LEAD, A.end + FINAL_TRAIL),
                sentence(B.start - FINAL_LEAD, END)
            )]
        );
    }

    #[test]
    fn each_sentence_ends_with_one_mark_and_empty_chunks_are_dropped() {
        let filler = Segment {
            start: S / 4,
            end: 3 * S / 4,
        };
        let question = Segment {
            start: 3 * S / 2,
            end: 9 * S / 4,
        };
        let answer = Segment {
            start: 3 * S,
            end: 5 * S,
        };
        let r = Arc::new(FakeRecognizer::new(|s| {
            let at = s.first().map_or(0, |v| *v as usize);
            Ok(if at < S {
                "えー".into()
            } else if at < 2 * S {
                "そうですか".into()
            } else {
                "はい。".into()
            })
        }));
        let mut s = Session::new(
            split_at(S / 2),
            r,
            Box::new(FakeVad::new(vec![filler, question, answer], S / 4)),
            Arc::new(PostProcessor::empty()),
        );
        s.push(&positions(0..SPOKEN));
        assert_eq!(
            finals(&s.end_of_audio()),
            vec!["そうですか？はい。".to_string()]
        );
    }
}
