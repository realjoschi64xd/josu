//! A switch that holds background work (library scans and rating) while the
//! player needs the CPU. Workers call [`wait`] between maps, so work already
//! started on a map finishes first.

use std::sync::{Condvar, Mutex};

static PAUSED: Mutex<bool> = Mutex::new(false);
static CHANGED: Condvar = Condvar::new();

/// Hold or release all background work.
pub fn set(paused: bool) {
    let mut p = PAUSED.lock().unwrap_or_else(|e| e.into_inner());
    if *p != paused {
        *p = paused;
        CHANGED.notify_all();
    }
}

/// Block while paused.
pub fn wait() {
    let mut p = PAUSED.lock().unwrap_or_else(|e| e.into_inner());
    while *p {
        p = CHANGED.wait(p).unwrap_or_else(|e| e.into_inner());
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn holds_and_releases() {
        super::set(true);
        let (tx, rx) = mpsc::channel();
        let h = std::thread::spawn(move || {
            super::wait();
            tx.send(()).unwrap();
        });
        assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
        super::set(false);
        assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok());
        h.join().unwrap();
    }
}
