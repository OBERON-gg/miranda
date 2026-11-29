//! Who calls `SetPredication`, which the recorder does not record. A call
//! without a buffer turns predication off: a capture that lacks it lacks no
//! work. Each kind of call is told in the log once, with where it came from,
//! and how many there were now and then. Only with the recorder on.

use std::collections::BTreeMap;
use std::sync::Mutex;

use super::record::lock;

/// Return addresses kept of a call: enough to get out of our own code.
const DEPTH: usize = 12;
/// Kinds of calls told: of those that turn it off, and of those that turn it
/// on, so that the first cannot use up the room of the others.
const KINDS: usize = 16;
/// Presents from one line of counts to the next.
const EVERY: u32 = 600;

/// What tells one kind of call from another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Call {
    /// The innermost first, zeros behind the last.
    stack: [usize; DEPTH],
    /// No buffer: predication is off from here on.
    off: bool,
    operation: i32,
}

struct Calls {
    kinds: Vec<Call>,
    /// Since the last present.
    frame: u32,
    /// Since the last line: presents, calls that turned it off and on, and
    /// how many frames had how many calls.
    presents: u32,
    off: u64,
    on: u64,
    frames: BTreeMap<u32, u32>,
}

/// What a line of counts says.
#[derive(Debug, PartialEq, Eq)]
struct Counts {
    off: u64,
    on: u64,
    frames: BTreeMap<u32, u32>,
}

impl Calls {
    const fn new() -> Calls {
        Calls {
            kinds: Vec::new(),
            frame: 0,
            presents: 0,
            off: 0,
            on: 0,
            frames: BTreeMap::new(),
        }
    }

    /// Counts the call; whether it is to be told.
    fn add(&mut self, call: Call) -> bool {
        self.frame += 1;
        if call.off {
            self.off += 1;
        } else {
            self.on += 1;
        }
        let told = self.kinds.iter().filter(|k| k.off == call.off).count();
        if told >= KINDS || self.kinds.contains(&call) {
            return false;
        }
        self.kinds.push(call);
        true
    }

    /// At a present: the counts, when a line is due.
    fn present(&mut self) -> Option<Counts> {
        *self
            .frames
            .entry(std::mem::take(&mut self.frame))
            .or_default() += 1;
        self.presents += 1;
        if self.presents < EVERY {
            return None;
        }
        self.presents = 0;
        Some(Counts {
            off: std::mem::take(&mut self.off),
            on: std::mem::take(&mut self.on),
            frames: std::mem::take(&mut self.frames),
        })
    }
}

static CALLS: Mutex<Calls> = Mutex::new(Calls::new());

/// `SetPredication` was called, with a buffer or without (`off`).
pub(super) fn called(off: bool, offset: u64, operation: i32) {
    use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
    let mut stack = [0usize; DEPTH];
    // SAFETY: room for `DEPTH` addresses; no hash is asked for.
    unsafe {
        RtlCaptureStackBackTrace(
            1,
            DEPTH as u32,
            stack.as_mut_ptr().cast(),
            std::ptr::null_mut(),
        )
    };
    let call = Call {
        stack,
        off,
        operation,
    };
    let new = lock(&CALLS).add(call);
    if new {
        let from: Vec<String> = stack
            .iter()
            .take_while(|&&a| a != 0)
            .map(|&a| place(a))
            .collect();
        tracing::info!(
            off,
            offset,
            operation,
            from = from.join(" < "),
            "frame recorder: SetPredication was called (each kind of call is told once)"
        );
    }
}

/// At the end of a frame.
pub(super) fn present() {
    let counts = lock(&CALLS).present();
    if let Some(Counts { off, on, frames }) = counts {
        tracing::info!(
            off,
            on,
            frames_by_calls = ?frames,
            "frame recorder: SetPredication calls of the last {EVERY} presents"
        );
    }
}

/// An address as its module's name and the place in it.
fn place(address: usize) -> String {
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        GetModuleFileNameW, GetModuleHandleExW,
    };
    let mut module = std::ptr::null_mut();
    let mut path = [0u16; 260];
    // SAFETY: an address, no name, no reference taken; room for the path.
    unsafe {
        let flags =
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        if GetModuleHandleExW(flags, address as *const u16, &mut module) == 0 {
            return format!("?+{address:#x}");
        }
        let len = GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32) as usize;
        let path = String::from_utf16_lossy(&path[..len]);
        let file = path.rsplit('\\').next().unwrap_or("?");
        format!("{file}+{:#x}", address - module as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(from: usize, off: bool) -> Call {
        let mut stack = [0; DEPTH];
        stack[0] = from;
        Call {
            stack,
            off,
            operation: 0,
        }
    }

    #[test]
    fn each_kind_is_told_once_and_off_calls_leave_room_for_on_calls() {
        let mut calls = Calls::new();
        assert!(calls.add(call(1, true)));
        assert!(!calls.add(call(1, true)));
        // The same place, but on: another kind.
        assert!(calls.add(call(1, false)));
        let told = (2..100).filter(|&from| calls.add(call(from, true))).count();
        assert_eq!(told, KINDS - 1);
        // No room for off calls is left, but there is for on calls.
        assert!(calls.add(call(7, false)));
        // All are counted, told or not.
        assert_eq!((calls.off, calls.on), (100, 2));
    }

    #[test]
    fn counts_come_every_so_often_and_start_anew() {
        let mut calls = Calls::new();
        for n in 0..EVERY {
            if n % 3 == 0 {
                calls.add(call(1, true));
            }
            if n == 5 {
                calls.add(call(2, false));
                calls.add(call(2, true));
            }
            let counts = calls.present();
            if n + 1 < EVERY {
                assert_eq!(counts, None);
            } else {
                let frames = BTreeMap::from([(0, EVERY - EVERY / 3 - 1), (1, EVERY / 3), (2, 1)]);
                let off = u64::from(EVERY / 3) + 1;
                assert_eq!(counts, Some(Counts { off, on: 1, frames }));
            }
        }
        for n in 1..=EVERY {
            let frames = BTreeMap::from([(0, EVERY)]);
            let none = Counts {
                off: 0,
                on: 0,
                frames,
            };
            assert_eq!(calls.present(), (n == EVERY).then_some(none));
        }
    }

    #[test]
    fn an_address_is_named_by_its_module() {
        let here = place(place as *const () as usize);
        assert!(here.contains(".exe+0x"), "{here}");
        assert_eq!(place(16), "?+0x10");
    }
}
