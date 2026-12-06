//! A first start's frames that lack many pipelines are not shown
//! (`MIRANDA_FIRST_HOLD`: on unless `0`; `0`: off, every frame is shown as
//! before).
//!
//! On a first start nothing is listed to be made early (the pipeline cache's
//! early list is empty or missing, [`super::library::cold_start`]), so the
//! first scene asks for its pipelines when it draws, and its frames lack the
//! draws of those still being made. While at least [`MANY`] host pipelines
//! wait to be made, the title's frames are not shown and the window keeps the
//! last one shown. That ends when fewer wait, and [`MOST`] after the first
//! frame held in all cases, after which no frame is held again.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Host pipelines waiting to be made from which a frame is held.
pub(crate) const MANY: u64 = 64;
/// The longest a run holds frames, from its first frame held.
pub(crate) const MOST: Duration = Duration::from_secs(120);

/// Whether frames may be held (`MIRANDA_FIRST_HOLD`).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| wanted(std::env::var("MIRANDA_FIRST_HOLD").ok().as_deref()))
}

/// [`on`] by the variable's value. Pure, for testing.
fn wanted(value: Option<&str>) -> bool {
    value.is_none_or(|v| v.trim() != "0")
}

/// The line at the start that names the setting.
pub(crate) fn log_setting() {
    tracing::info!(
        on = on(),
        many = MANY,
        most_s = MOST.as_secs(),
        "a first start's frames are held while many pipelines are made (MIRANDA_FIRST_HOLD)"
    );
}

/// What a frame changed, to be logged.
#[derive(Debug, PartialEq)]
pub(crate) enum Change {
    Began {
        waiting: u64,
    },
    Ended {
        held: u64,
        waiting: u64,
        at_limit: bool,
    },
}

/// Whether frames are held, frame by frame. Pure but for the time given.
#[derive(Debug, Default)]
pub(crate) struct Hold {
    since: Option<Instant>,
    holding: bool,
    held: u64,
}

impl Hold {
    const NEW: Hold = Hold {
        since: None,
        holding: false,
        held: 0,
    };

    /// Whether the frame shown `now` is held, on a first start or not
    /// (`cold`), with `waiting` host pipelines waiting to be made.
    pub(crate) fn step(
        &mut self,
        now: Instant,
        cold: bool,
        waiting: u64,
    ) -> (bool, Option<Change>) {
        let within = self
            .since
            .is_none_or(|since| now.saturating_duration_since(since) < MOST);
        let hold = cold && waiting >= MANY && within;
        let change = if hold {
            self.since.get_or_insert(now);
            self.held += 1;
            (!std::mem::replace(&mut self.holding, true)).then_some(Change::Began { waiting })
        } else if std::mem::replace(&mut self.holding, false) {
            Some(Change::Ended {
                held: self.held,
                waiting,
                at_limit: !within,
            })
        } else {
            None
        };
        (hold, change)
    }
}

static HOLD: Mutex<Hold> = Mutex::new(Hold::NEW);

/// Whether the title's frame about to be shown is held: the window keeps
/// the last frame shown.
pub(crate) fn present_held() -> bool {
    if !on() {
        return false;
    }
    let (hold, change) = HOLD.lock().unwrap_or_else(|e| e.into_inner()).step(
        Instant::now(),
        super::library::cold_start(),
        super::make::waiting(),
    );
    match change {
        Some(Change::Began { waiting }) => tracing::info!(
            waiting,
            "first start: the last frame shown stays while the pipelines this place draws with are made (MIRANDA_FIRST_HOLD)"
        ),
        Some(Change::Ended {
            held,
            waiting,
            at_limit,
        }) => {
            tracing::info!(
                held,
                waiting,
                at_limit,
                "first start: frames are shown again"
            )
        }
        None => {}
    }
    hold
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_on_unless_zero() {
        assert!(wanted(None));
        assert!(wanted(Some("1")));
        assert!(wanted(Some("")));
        assert!(!wanted(Some("0")));
        assert!(!wanted(Some(" 0 ")));
    }

    #[test]
    fn only_a_first_start_with_many_waiting_is_held() {
        let t = Instant::now();
        let mut h = Hold::default();
        assert_eq!(h.step(t, false, 5000), (false, None), "not a first start");
        assert_eq!(h.step(t, true, MANY - 1), (false, None), "too few waiting");
        assert_eq!(
            h.step(t, true, MANY),
            (true, Some(Change::Began { waiting: MANY }))
        );
        assert_eq!(h.step(t, true, 900), (true, None), "told once");
    }

    #[test]
    fn it_ends_when_fewer_wait_and_may_begin_again() {
        let t = Instant::now();
        let mut h = Hold::default();
        assert!(h.step(t, true, 200).0);
        assert!(h.step(t + Duration::from_secs(1), true, 100).0);
        let s = |n| t + Duration::from_secs(n);
        assert_eq!(
            h.step(s(2), true, MANY - 1),
            (
                false,
                Some(Change::Ended {
                    held: 2,
                    waiting: MANY - 1,
                    at_limit: false
                })
            )
        );
        assert_eq!(h.step(s(3), true, 0), (false, None));
        assert_eq!(
            h.step(s(4), true, 300),
            (true, Some(Change::Began { waiting: 300 }))
        );
    }

    #[test]
    fn nothing_is_held_past_the_limit_from_the_first_frame_held() {
        let t = Instant::now();
        let mut h = Hold::default();
        assert!(h.step(t, true, 1000).0);
        // A pause in between doesn't move the limit.
        assert!(!h.step(t + Duration::from_secs(50), true, 0).0);
        assert!(h.step(t + Duration::from_secs(100), true, 1000).0);
        assert!(h.step(t + MOST - Duration::from_millis(1), true, 1000).0);
        assert_eq!(
            h.step(t + MOST, true, 1000),
            (
                false,
                Some(Change::Ended {
                    held: 3,
                    waiting: 1000,
                    at_limit: true
                })
            )
        );
        assert_eq!(
            h.step(t + MOST * 5, true, 100_000),
            (false, None),
            "never again in the run"
        );
    }

    #[test]
    fn a_clock_that_goes_back_does_not_end_it_early_or_panic() {
        let t = Instant::now() + Duration::from_secs(10);
        let mut h = Hold::default();
        assert!(h.step(t, true, 1000).0);
        assert!(h.step(t - Duration::from_secs(5), true, 1000).0);
    }
}
