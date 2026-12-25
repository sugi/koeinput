use crate::recognizer::{Recognizer, RecognizerError};
use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

type Text = Result<String, RecognizerError>;

struct Job {
    samples: Vec<f32>,
    done: Sender<Text>,
}

/// Decodes chunks of the final text one after another on its own thread, so the recording and the
/// partial text go on meanwhile. Results are kept by the audio range they were decoded from.
pub struct FinalStage {
    rec: Arc<dyn Recognizer>,
    queue: Option<Sender<Job>>,
    results: Vec<(Range<usize>, Receiver<Text>)>,
    dropped: Arc<AtomicBool>,
}

impl FinalStage {
    pub fn new(rec: Arc<dyn Recognizer>) -> Self {
        Self {
            rec,
            queue: None,
            results: Vec::new(),
            dropped: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn max_samples(&self) -> usize {
        self.rec.max_samples()
    }

    pub fn has(&self, range: &Range<usize>) -> bool {
        self.results.iter().any(|(r, _)| r == range)
    }

    pub fn submit(&mut self, range: Range<usize>, samples: Vec<f32>) {
        let (done, result) = bounded(1);
        let queue = self
            .queue
            .get_or_insert_with(|| start_worker(self.rec.clone(), self.dropped.clone()));
        // A send can only fail after a panic in the worker; `take` reports that.
        let _ = queue.send(Job { samples, done });
        self.results.push((range, result));
    }

    /// Waits for the text of a submitted range.
    pub fn take(&mut self, range: &Range<usize>) -> Text {
        let gone = || RecognizerError::Decode("the final decode stopped".into());
        let i = self
            .results
            .iter()
            .position(|(r, _)| r == range)
            .ok_or_else(gone)?;
        let (_, result) = self.results.swap_remove(i);
        result.recv().unwrap_or_else(|_| Err(gone()))
    }
}

impl Drop for FinalStage {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::Relaxed);
    }
}

fn start_worker(rec: Arc<dyn Recognizer>, dropped: Arc<AtomicBool>) -> Sender<Job> {
    let (tx, rx) = unbounded::<Job>();
    std::thread::Builder::new()
        .name("koeinput-final".into())
        .spawn(move || {
            for job in rx {
                if dropped.load(Ordering::Relaxed) {
                    return;
                }
                let _ = job.done.send(rec.decode(&job.samples));
            }
        })
        .expect("spawn final decode thread");
    tx
}
