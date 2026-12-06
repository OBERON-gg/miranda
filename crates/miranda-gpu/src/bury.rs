//! The thread that drops retired objects (`crate::host`'s `bury`).
//!
//! What is handed to it is done with: no submission names it any more. So
//! dropped later is as safe as dropped now, but what waits holds the card's
//! memory, and so not much later: while more than [`MOST`] objects wait, the
//! caller drops its own, as it did before there was this thread.

use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::Duration;

/// Objects that may wait for the thread: some fifty frames' worth of what a
/// frame retires (some 20,000 slot references).
pub(crate) const MOST: u64 = 1_000_000;

/// How long the process's end waits for the thread ([`finish`]).
const AT_THE_END: Duration = Duration::from_secs(2);

/// A thread that drops what it is sent, in order.
pub(crate) struct Burier<T> {
    /// Gone once [`Burier::finish`] was called: then the caller drops its own.
    sender: Mutex<Option<mpsc::Sender<Vec<T>>>>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    id: std::thread::ThreadId,
    /// Told when the thread has dropped all it was sent and ends.
    ended: Mutex<mpsc::Receiver<()>>,
    /// Objects sent and not dropped yet, and the most there were.
    waiting: Arc<AtomicU64>,
    most_seen: AtomicU64,
    /// How often the caller dropped its own because too many waited.
    inline: AtomicU64,
    most: u64,
}

impl<T: Send + 'static> Burier<T> {
    /// `None`: no thread could be had. (It runs at the priority of any
    /// other: below that it falls behind.)
    pub(crate) fn new(most: u64) -> Option<Burier<T>> {
        let (sender, receiver) = mpsc::channel::<Vec<T>>();
        let (tell, ended) = mpsc::channel();
        let waiting = Arc::new(AtomicU64::new(0));
        let left = waiting.clone();
        let thread = std::thread::Builder::new()
            .name("victory-bury".into())
            .spawn(move || {
                for gone in receiver {
                    let _dropping = crate::timeline::span("retired objects dropped");
                    let n = gone.len() as u64;
                    drop(gone);
                    left.fetch_sub(n, SeqCst);
                }
                let _ = tell.send(());
            })
            .ok()?;
        Some(Burier {
            sender: Mutex::new(Some(sender)),
            id: thread.thread().id(),
            thread: Mutex::new(Some(thread)),
            ended: Mutex::new(ended),
            waiting,
            most_seen: AtomicU64::new(0),
            inline: AtomicU64::new(0),
            most,
        })
    }

    /// Drops `gone` on the thread, or here: if more than the most objects
    /// wait already (so what waits can go past it by one batch), or the
    /// thread is ending.
    pub(crate) fn bury(&self, gone: Vec<T>) {
        let n = gone.len() as u64;
        if self.waiting.load(SeqCst) > self.most {
            let times = self.inline.fetch_add(1, SeqCst) + 1;
            if times == 1 || times.is_multiple_of(1000) {
                tracing::info!(
                    times,
                    waiting = self.waiting.load(SeqCst),
                    most_waiting = self.most_seen.load(SeqCst),
                    "retired objects dropped by the caller: the thread that drops them is behind (MIRANDA_BURY_ASIDE)"
                );
            }
            drop(gone);
            return;
        }
        let unsent = {
            let sender = self.sender.lock().unwrap_or_else(|e| e.into_inner());
            match sender.as_ref() {
                Some(sender) => {
                    // Counted first: the thread takes it off again.
                    let waiting = self.waiting.fetch_add(n, SeqCst) + n;
                    self.most_seen.fetch_max(waiting, SeqCst);
                    sender.send(gone).err().map(|back| {
                        self.waiting.fetch_sub(n, SeqCst);
                        back.0
                    })
                }
                None => Some(gone),
            }
        };
        // (Not under the lock.)
        drop(unsent);
    }

    /// Takes no more, and waits for the thread to drop what it was sent and
    /// to end, `longest` at most; whether it has. What is buried after that
    /// the caller drops. Not waited for on the thread itself.
    ///
    /// Not waited for without a bound: a thread that ends the process after
    /// a device loss may hold a lock that a drop wants.
    pub(crate) fn finish(&self, longest: Duration) -> bool {
        drop(self.sender.lock().unwrap_or_else(|e| e.into_inner()).take());
        if std::thread::current().id() == self.id {
            return false;
        }
        let mut thread = self.thread.lock().unwrap_or_else(|e| e.into_inner());
        if thread.is_none() {
            return true;
        }
        let ended = self.ended.lock().unwrap_or_else(|e| e.into_inner());
        match ended.recv_timeout(longest) {
            Err(mpsc::RecvTimeoutError::Timeout) => false,
            // (Told, or the thread is gone without a word: a drop panicked.)
            told => {
                let whole = thread.take().is_some_and(|thread| thread.join().is_ok());
                whole && told.is_ok()
            }
        }
    }
}

/// Whether retired objects are dropped by a thread of their own
/// (`MIRANDA_BURY_ASIDE=0`: by the thread that finishes a submission, as
/// before; on by default).
pub(crate) fn aside() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MIRANDA_BURY_ASIDE").is_none_or(|v| v != "0"))
}

/// The line at the start that names the setting.
pub(crate) fn log_setting() {
    tracing::info!(
        aside = aside(),
        "retired objects are dropped by a thread of their own (MIRANDA_BURY_ASIDE)"
    );
}

static BURIER: OnceLock<Option<Burier<crate::host::Gone>>> = OnceLock::new();

/// Drops `gone`, on the thread if there is one. Only with [`aside`].
pub(crate) fn bury(gone: Vec<crate::host::Gone>) {
    match BURIER.get_or_init(|| Burier::new(MOST)) {
        Some(burier) => burier.bury(gone),
        None => drop(gone),
    }
}

/// The process is about to end, or the device is lost: what waits for the
/// thread is dropped and the thread joined, if that is done in two seconds.
/// The host's device is released after this if at all (it is never let go
/// while the process lives).
pub(crate) fn finish() {
    if let Some(Some(burier)) = BURIER.get() {
        let waiting = burier.waiting.load(SeqCst);
        let done = burier.finish(AT_THE_END);
        tracing::info!(
            waiting,
            done,
            "the thread that drops retired objects is ended (MIRANDA_BURY_ASIDE)"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// Counts itself when dropped, with the thread it was dropped on; waits
    /// for a word first if it holds a gate.
    struct Object {
        dropped: Arc<Mutex<Vec<(usize, std::thread::ThreadId)>>>,
        number: usize,
        gate: Option<mpsc::Receiver<()>>,
    }

    impl Drop for Object {
        fn drop(&mut self) {
            if let Some(gate) = &self.gate {
                let _ = gate.recv();
            }
            self.dropped
                .lock()
                .unwrap()
                .push((self.number, std::thread::current().id()));
        }
    }

    type Dropped = Arc<Mutex<Vec<(usize, std::thread::ThreadId)>>>;

    fn objects(dropped: &Dropped, numbers: std::ops::Range<usize>) -> Vec<Object> {
        numbers
            .map(|number| Object {
                dropped: dropped.clone(),
                number,
                gate: None,
            })
            .collect()
    }

    const LONG: Duration = Duration::from_secs(30);

    /// All are dropped once, in order, on the thread, and the end waits for
    /// that. What comes after it is dropped by the caller.
    #[test]
    fn what_is_buried_is_dropped_aside_and_drained_at_the_end() {
        let dropped = Dropped::default();
        let burier = Burier::new(MOST).unwrap();
        for batch in 0..100 {
            burier.bury(objects(&dropped, batch * 10..(batch + 1) * 10));
        }
        assert!(burier.finish(LONG));
        assert!(burier.thread.lock().unwrap().is_none(), "joined");
        assert_eq!(burier.waiting.load(SeqCst), 0);
        {
            let dropped = dropped.lock().unwrap();
            assert!(dropped.iter().map(|d| d.0).eq(0..1000));
            assert!(
                dropped
                    .iter()
                    .all(|d| d.1 == burier.id && d.1 != std::thread::current().id())
            );
        }
        burier.bury(objects(&dropped, 1000..1001));
        assert_eq!(
            dropped.lock().unwrap().last(),
            Some(&(1000, std::thread::current().id()))
        );
        assert_eq!(burier.waiting.load(SeqCst), 0);
        assert!(burier.finish(Duration::ZERO), "ended already");
    }

    /// With more than the most waiting the caller drops its own; with just
    /// as many it doesn't.
    #[test]
    fn the_caller_drops_its_own_when_too_many_wait() {
        let dropped = Dropped::default();
        let burier = Burier::new(5).unwrap();
        let (open, gate) = mpsc::channel();
        let mut first = objects(&dropped, 0..5);
        first[0].gate = Some(gate);
        burier.bury(first);
        // Five wait: not more than five.
        burier.bury(objects(&dropped, 5..7));
        assert_eq!(
            (burier.waiting.load(SeqCst), burier.inline.load(SeqCst)),
            (7, 0)
        );
        assert!(dropped.lock().unwrap().is_empty());
        // Seven wait.
        burier.bury(objects(&dropped, 7..9));
        let here = std::thread::current().id();
        assert_eq!(*dropped.lock().unwrap(), [(7, here), (8, here)]);
        assert_eq!(
            (burier.waiting.load(SeqCst), burier.inline.load(SeqCst)),
            (7, 1)
        );
        open.send(()).unwrap();
        assert!(burier.finish(LONG));
        assert!(dropped.lock().unwrap()[2..].iter().map(|d| d.0).eq(0..7));
        assert_eq!(
            (burier.waiting.load(SeqCst), burier.most_seen.load(SeqCst)),
            (0, 7)
        );
    }

    /// The end doesn't wait longer than it may for a drop that can't go on,
    /// and can be asked again.
    #[test]
    fn the_end_is_not_held_up_by_a_drop_that_hangs() {
        let dropped = Dropped::default();
        let burier = Burier::new(MOST).unwrap();
        let (open, gate) = mpsc::channel();
        let mut held = objects(&dropped, 0..2);
        held[0].gate = Some(gate);
        burier.bury(held);
        let began = std::time::Instant::now();
        assert!(!burier.finish(Duration::from_millis(50)));
        assert!(began.elapsed() >= Duration::from_millis(50) && began.elapsed() < LONG);
        assert!(burier.thread.lock().unwrap().is_some(), "not joined");
        open.send(()).unwrap();
        assert!(burier.finish(LONG));
        assert_eq!(dropped.lock().unwrap().len(), 2);
    }

    /// An object whose drop ends the process, as a device loss found there
    /// does, doesn't wait for its own thread; nor is the end stopped by a
    /// drop that panicked.
    #[test]
    fn the_thread_does_not_wait_for_itself_and_a_panic_is_not_waited_for() {
        struct Ends(Arc<OnceLock<Burier<Ends>>>, Arc<AtomicUsize>);
        impl Drop for Ends {
            fn drop(&mut self) {
                let burier = loop {
                    match self.0.get() {
                        Some(burier) => break burier,
                        None => std::thread::yield_now(),
                    }
                };
                self.1.store(1 + usize::from(burier.finish(LONG)), SeqCst);
            }
        }
        let (slot, said) = (Arc::new(OnceLock::new()), Arc::new(AtomicUsize::new(0)));
        assert!(slot.set(Burier::new(MOST).unwrap()).is_ok());
        let burier: &Burier<Ends> = slot.get().unwrap();
        let began = std::time::Instant::now();
        burier.bury(vec![Ends(slot.clone(), said.clone())]);
        assert!(burier.finish(LONG));
        assert!(
            began.elapsed() < LONG && said.load(SeqCst) == 1,
            "it went on at once and said it had not ended"
        );

        struct Panics;
        impl Drop for Panics {
            fn drop(&mut self) {
                panic!("a drop that panics, as this test means it to");
            }
        }
        let burier = Burier::new(MOST).unwrap();
        burier.bury(vec![Panics]);
        assert!(!burier.finish(LONG));
        assert!(burier.thread.lock().unwrap().is_none());
    }

    /// Buried from many threads while the end comes: each is dropped once.
    #[test]
    fn nothing_is_lost_or_dropped_twice_when_the_end_comes_meanwhile() {
        for _ in 0..50 {
            let dropped = Dropped::default();
            let burier = Burier::new(64).unwrap();
            std::thread::scope(|s| {
                for t in 0..4 {
                    let (burier, dropped) = (&burier, &dropped);
                    s.spawn(move || {
                        for k in 0..50 {
                            burier.bury(objects(dropped, (t * 50 + k) * 3..(t * 50 + k + 1) * 3));
                        }
                    });
                }
                s.spawn(|| assert!(burier.finish(LONG)));
            });
            let mut numbers: Vec<usize> = dropped.lock().unwrap().iter().map(|d| d.0).collect();
            numbers.sort_unstable();
            assert!(numbers.into_iter().eq(0..600));
            assert_eq!(burier.waiting.load(SeqCst), 0);
        }
    }
}
