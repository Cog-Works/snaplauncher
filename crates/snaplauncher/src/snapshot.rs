//! One disk writer. Each file gets one pending snapshot and an independent
//! error status. A burst cannot extend the first update's deadline.
use std::{
    cell::RefCell,
    io,
    sync::{Arc, Condvar, Mutex},
    thread::{self, JoinHandle},
    time::Duration,
};

use snap_core::{clipboard::History, frecency::Frecency};

const WRITE_INTERVAL: Duration = Duration::from_millis(300);

pub enum Snapshot {
    Clipboard(History),
    Frecency(Frecency),
}

#[derive(Default)]
struct State {
    pending: [Option<Snapshot>; 2],
    closing: bool,
}

impl State {
    fn idle(&self) -> bool {
        self.pending.iter().all(Option::is_none)
    }
}

pub struct SnapshotSaver {
    state: Arc<(Mutex<State>, Condvar)>,
    worker: RefCell<Option<JoinHandle<Result<(), String>>>>,
}

impl SnapshotSaver {
    pub fn spawn(
        save: impl Fn(&Snapshot) -> io::Result<()> + Send + 'static,
        report: impl Fn(String) + Send + 'static,
    ) -> Self {
        let state = Arc::new((Mutex::new(State::default()), Condvar::new()));
        let shared = state.clone();
        let worker = thread::spawn(move || {
            let (lock, changed) = &*shared;
            let mut errors = [None, None];
            loop {
                let guard = lock.lock().map_err(|_| "Save worker interrupted")?;
                let guard = changed
                    .wait_while(guard, |s| s.idle() && !s.closing)
                    .map_err(|_| "Save worker interrupted")?;
                let (mut guard, _) = changed
                    .wait_timeout_while(guard, WRITE_INTERVAL, |s| !s.closing)
                    .map_err(|_| "Save worker interrupted")?;
                let batch = std::mem::take(&mut guard.pending);
                let closing = guard.closing;
                drop(guard);

                for (pending, error) in batch.into_iter().zip(&mut errors) {
                    let Some(snapshot) = pending else { continue };
                    let label = match snapshot {
                        Snapshot::Clipboard(_) => "clipboard",
                        Snapshot::Frecency(_) => "frecency",
                    };
                    *error = save(&snapshot).err().map(|e| format!("Save {label}: {e}"));
                    if !closing && let Some(message) = error {
                        report(message.clone());
                    }
                }
                if closing {
                    return match errors {
                        [None, None] => Ok(()),
                        [Some(e), None] | [None, Some(e)] => Err(e),
                        [Some(a), Some(b)] => Err(format!("{a}\n{b}")),
                    };
                }
            }
        });
        Self {
            state,
            worker: RefCell::new(Some(worker)),
        }
    }

    pub fn save(&self, snapshot: Snapshot) -> Result<(), String> {
        let (lock, changed) = &*self.state;
        let mut state = lock.lock().map_err(|_| "Save worker interrupted")?;
        if state.closing {
            return Err("Save worker stopped".into());
        }
        let idle = state.idle();
        let slot = match snapshot {
            Snapshot::Clipboard(_) => 0,
            Snapshot::Frecency(_) => 1,
        };
        let previous = state.pending[slot].replace(snapshot);
        drop(state);
        if idle {
            changed.notify_one();
        }
        drop(previous);
        Ok(())
    }

    pub fn close(&self) -> Result<(), String> {
        let Some(worker) = self.worker.borrow_mut().take() else {
            return Ok(());
        };
        let (lock, changed) = &*self.state;
        lock.lock().map_err(|_| "Save worker interrupted")?.closing = true;
        changed.notify_one();
        worker.join().map_err(|_| "Save worker interrupted")?
    }
}

impl Drop for SnapshotSaver {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn history(at: u64) -> Snapshot {
        let mut clips = History::default();
        clips.push("example", at, 1);
        Snapshot::Clipboard(clips)
    }

    #[test]
    fn shutdown_persists_latest_state_even_during_an_earlier_write() {
        let (writes, saved) = mpsc::channel();
        let (resume, gate) = mpsc::channel();
        let saver = SnapshotSaver::spawn(
            move |snapshot| {
                let Snapshot::Clipboard(clips) = snapshot else {
                    panic!("unexpected snapshot")
                };
                let at = clips.iter().next().unwrap().at;
                writes.send(at).unwrap();
                if at == 1 {
                    gate.recv_timeout(Duration::from_secs(3)).unwrap();
                }
                Ok(())
            },
            |error| panic!("{error}"),
        );
        saver.save(history(1)).unwrap();
        assert_eq!(saved.recv_timeout(Duration::from_secs(3)).unwrap(), 1);
        saver.save(history(2)).unwrap();
        saver.save(history(3)).unwrap();
        resume.send(()).unwrap();
        saver.close().unwrap();
        assert_eq!(saved.into_iter().collect::<Vec<_>>(), [3]);
    }

    #[test]
    fn shutdown_flushes_both_files_without_hiding_an_earlier_failure() {
        let (tx, rx) = mpsc::channel();
        let saver = SnapshotSaver::spawn(
            move |snapshot| match snapshot {
                Snapshot::Clipboard(_) => Err(io::Error::other("disk full")),
                Snapshot::Frecency(state) => {
                    tx.send(state.score("app", 1)).unwrap();
                    Ok(())
                }
            },
            |_| {},
        );
        saver.save(history(1)).unwrap();
        let mut state = Frecency::default();
        state.record("app", 1);
        saver.save(Snapshot::Frecency(state)).unwrap();
        assert_eq!(saver.close().unwrap_err(), "Save clipboard: disk full");
        assert!(rx.try_recv().unwrap() > 0.0);
    }
}
