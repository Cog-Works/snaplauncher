//! Batch bursts without extending the deadline on every update. A slow disk
//! can hold at most one pending snapshot in addition to the one being written.
use std::{
    cell::RefCell,
    io,
    sync::{Arc, Condvar, Mutex},
    thread::{self, JoinHandle},
    time::Duration,
};

const WRITE_INTERVAL: Duration = Duration::from_millis(300);

struct State<T> {
    pending: Option<T>,
    closing: bool,
}

pub struct SnapshotSaver<T> {
    state: Arc<(Mutex<State<T>>, Condvar)>,
    worker: RefCell<Option<JoinHandle<Result<(), String>>>>,
}

impl<T> SnapshotSaver<T> {
    pub fn spawn(
        label: &'static str,
        save: impl Fn(&T) -> io::Result<()> + Send + 'static,
        report: impl Fn(String) + Send + 'static,
    ) -> Self
    where
        T: Send + 'static,
    {
        let state = Arc::new((
            Mutex::new(State {
                pending: None,
                closing: false,
            }),
            Condvar::new(),
        ));
        let shared = state.clone();
        let worker = thread::spawn(move || {
            let (lock, changed) = &*shared;
            let mut last_write = Ok(());
            loop {
                let Ok(guard) = lock.lock() else {
                    return Err(format!("Save {label}: worker interrupted"));
                };
                let guard = changed
                    .wait_while(guard, |s| s.pending.is_none() && !s.closing)
                    .map_err(|_| format!("Save {label}: worker interrupted"))?;
                let (mut guard, _) = changed
                    .wait_timeout_while(guard, WRITE_INTERVAL, |s| !s.closing)
                    .map_err(|_| format!("Save {label}: worker interrupted"))?;
                let Some(latest) = guard.pending.take() else {
                    return last_write;
                };
                let closing = guard.closing;
                drop(guard);
                last_write = save(&latest).map_err(|e| format!("Save {label}: {e}"));
                if closing {
                    return last_write;
                }
                if let Err(error) = &last_write {
                    report(error.clone());
                }
            }
        });
        Self {
            state,
            worker: RefCell::new(Some(worker)),
        }
    }

    pub fn save(&self, snapshot: T) -> Result<(), String> {
        let (lock, changed) = &*self.state;
        let mut state = lock.lock().map_err(|_| "Save worker interrupted")?;
        if state.closing {
            return Err("Save worker stopped".into());
        }
        let previous = state.pending.replace(snapshot);
        drop(state);
        if previous.is_none() {
            changed.notify_one();
        }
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

impl<T> Drop for SnapshotSaver<T> {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn shutdown_persists_latest_state_even_during_an_earlier_write() {
        let (writes, saved) = mpsc::channel();
        let (resume, gate) = mpsc::channel();
        let saver = SnapshotSaver::spawn(
            "test",
            move |v: &u32| {
                writes.send(*v).unwrap();
                if *v == 1 {
                    gate.recv_timeout(Duration::from_secs(3)).unwrap();
                }
                Ok(())
            },
            |error| panic!("{error}"),
        );
        saver.save(1).unwrap();
        assert_eq!(saved.recv_timeout(Duration::from_secs(3)).unwrap(), 1);
        saver.save(2).unwrap();
        saver.save(3).unwrap();
        resume.send(()).unwrap();
        saver.close().unwrap();
        assert_eq!(saved.into_iter().collect::<Vec<_>>(), [3]);
    }

    #[test]
    fn shutdown_surfaces_the_last_write_error() {
        let saver = SnapshotSaver::spawn(
            "history",
            |_: &u32| Err(io::Error::other("disk full")),
            |_| {},
        );
        saver.save(1).unwrap();
        assert_eq!(saver.close().unwrap_err(), "Save history: disk full");
    }
}
