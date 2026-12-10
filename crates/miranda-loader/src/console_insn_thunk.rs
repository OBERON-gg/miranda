//! The title's SSE4a `insertq` / `extrq` with immediate field bytes, run as native code: the
//! first time one faults, its 6 to 8 bytes become `jmp rel32` to a thunk that does the same bit
//! field with SSE2 and jumps back, so that it never faults again. Emulated, each pass is a trip
//! into Windows and back through every vectored handler (about 1,800 a second in play, run of
//! 2026-12-10).
//!
//! What the thunk computes is what [`decode::insertq`] / [`decode::extrq`] do (the emulator
//! stays the reference, and the tests compare the two): the low quadword changes, the high one
//! is zeroed, every other register, the flags and the stack pointer come out as they went in.
//! The register forms (3 to 5 bytes, the length and index in a register) are too short for a
//! jump and stay emulated.

use super::{ConsoleOnly, STUBS, STUBS_LEN, decode, jump, near, patch};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Whether those instructions are replaced the first time they fault. On by default (three
/// runs: about 1,750 faults a second down to 0-1, no crash); `MIRANDA_PATCH_INSERTQ=0`
/// emulates each time, as before.
pub(super) fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MIRANDA_PATCH_INSERTQ").is_none_or(|v| v != "0"))
}

/// An immediate-form field instruction: the length and index bytes as the instruction has
/// them (the emulator reads their low six bits).
#[derive(Clone, Copy, Debug)]
struct Field {
    insert: bool,
    dst: u8,
    src: u8,
    len: u8,
    idx: u8,
}

impl Field {
    fn of(what: ConsoleOnly) -> Option<Self> {
        match what {
            ConsoleOnly::Extrq {
                dst,
                src: None,
                len,
                idx,
            } => Some(Self {
                insert: false,
                dst,
                src: dst,
                len,
                idx,
            }),
            ConsoleOnly::Insertq {
                dst,
                src,
                reg: false,
                len,
                idx,
            } => Some(Self {
                insert: true,
                dst,
                src,
                len,
                idx,
            }),
            _ => None,
        }
    }
}

/// `[REX] ` for the registers `reg` (ModRM.reg) and `rm` (ModRM.rm or the base), if one is
/// needed.
fn rex(reg: u8, rm: u8) -> Option<u8> {
    let v = 0x40 | (reg >> 3) << 2 | rm >> 3;
    (v != 0x40).then_some(v)
}

/// `prefix 0F op /r` between two XMM registers.
fn op_rr(out: &mut Vec<u8>, prefix: u8, op: u8, reg: u8, rm: u8) {
    out.push(prefix);
    out.extend(rex(reg, rm));
    out.extend([0x0f, op, 0xc0 | (reg & 7) << 3 | (rm & 7)]);
}

/// `prefix 0F op /r` with the memory operand `[rsp]`.
fn op_rsp(out: &mut Vec<u8>, prefix: u8, op: u8, reg: u8) {
    out.push(prefix);
    out.extend(rex(reg, 0));
    out.extend([0x0f, op, (reg & 7) << 3 | 4, 0x24]);
}

/// `66 0F op /r` with the memory operand at `at` in the same body (rip-relative).
fn op_const(out: &mut Vec<u8>, op: u8, reg: u8, at: usize) {
    out.push(0x66);
    out.extend(rex(reg, 0));
    out.extend([0x0f, op, (reg & 7) << 3 | 5]);
    let disp = at as i64 - (out.len() as i64 + 4);
    out.extend((disp as i32).to_le_bytes());
}

/// `66 0F 73 /ext ib`: a shift of both quadwords by an immediate (`ext` 2 right, 6 left).
fn shift(out: &mut Vec<u8>, ext: u8, reg: u8, count: u8) {
    out.push(0x66);
    out.extend(rex(0, reg));
    out.extend([0x0f, 0x73, 0xc0 | ext << 3 | (reg & 7), count]);
}

const MOVDQU_LOAD: (u8, u8) = (0xf3, 0x6f);
const MOVDQU_STORE: (u8, u8) = (0xf3, 0x7f);

/// The thunk for `f` at `stub`, which jumps to `back` at its end, and the offset in it where
/// the code starts (the 16-byte constants come first, so that `pand` may read them).
fn thunk(stub: usize, back: usize, f: Field) -> Option<(Vec<u8>, usize)> {
    // Both constants come from the emulator: the low `len` bits, and the field's place cleared.
    let ones = decode::extrq(u64::MAX, f.len, 0);
    let mut out = Vec::with_capacity(96);
    out.extend(u128::from(ones).to_le_bytes());
    if f.insert {
        out.extend(u128::from(!decode::insertq(0, u64::MAX, f.len, f.idx)).to_le_bytes());
    }
    let entry = out.len();
    let idx = f.idx & 63;
    if f.insert {
        // A scratch register that is neither: spilled below the stack pointer, which is moved
        // first (nothing below it is the thread's own, and `lea` leaves the flags alone).
        let t = (0..16).find(|&t| t != f.dst && t != f.src)?;
        out.extend([0x48, 0x8d, 0x64, 0x24, 0xf0]); // lea rsp, [rsp - 16]
        op_rsp(&mut out, MOVDQU_STORE.0, MOVDQU_STORE.1, t);
        op_rr(&mut out, 0x66, 0x6f, t, f.src); // movdqa t, src
        op_const(&mut out, 0xdb, t, 0); // pand t, [the low `len` bits]
        if idx != 0 {
            shift(&mut out, 6, t, idx); // psllq t, idx
        }
        op_const(&mut out, 0xdb, f.dst, 16); // pand dst, [all but the field]
        op_rr(&mut out, 0x66, 0xeb, f.dst, t); // por dst, t
        op_rr(&mut out, 0xf3, 0x7e, f.dst, f.dst); // movq dst, dst: the high quadword is zero
        op_rsp(&mut out, MOVDQU_LOAD.0, MOVDQU_LOAD.1, t);
        out.extend([0x48, 0x8d, 0x64, 0x24, 0x10]); // lea rsp, [rsp + 16]
    } else {
        if idx != 0 {
            shift(&mut out, 2, f.dst, idx); // psrlq dst, idx
        }
        if ones != u64::MAX {
            op_const(&mut out, 0xdb, f.dst, 0); // pand dst, [the low `len` bits]
        }
        op_rr(&mut out, 0xf3, 0x7e, f.dst, f.dst); // movq dst, dst
    }
    out.extend(jump(stub + out.len(), back)?);
    Some((out, entry))
}

/// Memory for `make`'s body within reach of a jump from `at`, in the regions of
/// [`STUBS`] (made executable and writable once, never changed back: other threads run the
/// thunks already in them); the body is written and the address of its entry returned.
/// `make(stub)` is the body for a place and the offset in it where it is entered.
fn place(at: usize, make: impl Fn(usize) -> Option<(Vec<u8>, usize)>) -> Option<usize> {
    let mut stubs = STUBS.lock().unwrap_or_else(|e| e.into_inner());
    let mut found = None;
    for (i, &(place, used)) in stubs.iter().enumerate() {
        let stub = place + used;
        let Some((body, entry)) =
            make(stub).filter(|(b, _)| used < STUBS_LEN && b.len() <= STUBS_LEN - used)
        else {
            continue;
        };
        if jump(at, stub + entry).is_some() {
            found = Some((i, stub, body, entry));
            break;
        }
    }
    if found.is_none() {
        let place = near(at)?;
        stubs.push((place, 0));
        let (body, entry) = make(place)?;
        found = Some((stubs.len() - 1, place, body, entry));
    }
    let (i, stub, body, entry) = found?;
    jump(at, stub + entry)?;
    // SAFETY: inside memory made for it, which no thread runs yet.
    unsafe { std::ptr::copy_nonoverlapping(body.as_ptr(), stub as *mut u8, body.len()) };
    stubs[i].1 += body.len().next_multiple_of(16);
    Some(stub + entry)
}

/// The same jump in `N` bytes, the rest `int3` (never run: the thunk jumps back past them).
fn swap<const N: usize>(at: usize, code: &[u8], to: [u8; 5]) -> bool {
    let Ok(was) = <[u8; N]>::try_from(code) else {
        return false;
    };
    let mut new = [0xcc; N];
    new[..5].copy_from_slice(&to);
    // SAFETY: the title's code, where the instruction just faulted, in memory that stays
    // mapped; the thunk does what the instruction does.
    unsafe { patch(at, was, new) }
}

/// Places replaced, and places that could not be (not within one aligned 16 bytes, no memory
/// in reach): those stay emulated.
static REPLACED: AtomicU64 = AtomicU64::new(0);
static LEFT: AtomicU64 = AtomicU64::new(0);

/// Places that could not be replaced: not tried again at each fault.
static REFUSED: Mutex<Vec<usize>> = Mutex::new(Vec::new());
/// One thread at a time makes a thunk: two that fault at one place make one.
static REPLACING: Mutex<()> = Mutex::new(());

/// The work of [`replace`] for a place not tried before.
fn try_replace(at: usize, code: &[u8], f: Field) -> bool {
    // One store of the aligned 16 bytes changes it whole, so it has to lie in them.
    if !(6..=8).contains(&code.len()) || (at & 15) + code.len() > 16 {
        return false;
    }
    let back = at + code.len();
    let Some(entry) = place(at, |stub| thunk(stub, back, f)) else {
        return false;
    };
    let Some(to) = jump(at, entry) else {
        return false;
    };
    match code.len() {
        6 => swap::<6>(at, code, to),
        7 => swap::<7>(at, code, to),
        _ => swap::<8>(at, code, to),
    }
}

/// Replaces the instruction `what` at `at`, whose bytes are `code`, by a jump to a thunk:
/// whether it did. A place that did not, or that another thread replaced, is not made again.
///
/// # Safety
/// `at` is in the title's code, which stays mapped, and `code` is what decoded to `what`
/// there.
pub(super) unsafe fn replace(at: usize, code: &[u8], what: ConsoleOnly) -> bool {
    let Some(f) = Field::of(what) else {
        return false;
    };
    let _one = REPLACING.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: the instruction's bytes are readable (it just faulted there).
    let now = unsafe { std::slice::from_raw_parts(at as *const u8, code.len()) };
    let mut refused = REFUSED.lock().unwrap_or_else(|e| e.into_inner());
    if now != code || refused.contains(&at) {
        return false;
    }
    let done = try_replace(at, code, f);
    let (replaced, left) = if done {
        (REPLACED.fetch_add(1, Relaxed) + 1, LEFT.load(Relaxed))
    } else {
        if refused.len() < 1024 {
            refused.push(at);
        }
        (REPLACED.load(Relaxed), LEFT.fetch_add(1, Relaxed) + 1)
    };
    tracing::info!(
        at = format_args!("{at:#x}"),
        bytes = format_args!("{code:02x?}"),
        done,
        replaced,
        left_emulated = left,
        "insertq / extrq place: native thunk made (replaced and left emulated so far)"
    );
    done
}

/// Whether the bytes at `rip` are a jump into one of our thunk regions: a place another
/// thread replaced between this thread's fault and its reading the bytes, which then runs
/// again from the start (and, now a jump, no longer faults).
pub(super) fn is_replaced(rip: usize, code: &[u8]) -> bool {
    let [0xe9, a, b, c, d, ..] = *code else {
        return false;
    };
    let to = rip as i64 + 5 + i64::from(i32::from_le_bytes([a, b, c, d]));
    let stubs = STUBS.lock().unwrap_or_else(|e| e.into_inner());
    stubs
        .iter()
        .any(|&(place, _)| (place as i64..(place + STUBS_LEN) as i64).contains(&to))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console_insn::{CONTINUE_EXECUTION, emulate};
    use windows_sys::Win32::System::Diagnostics::Debug::CONTEXT;
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc,
    };

    /// The registers a test code block takes and gives back (sixteen XMM, then what it
    /// leaves alone), in the layout the block's machine code uses.
    #[repr(C)]
    #[derive(Clone, Copy, PartialEq, Debug, Default)]
    struct Io {
        xmm: [[u64; 2]; 16],
        flags: u64,
        rsp: u64,
        r8: u64,
        r9: u64,
        r10: u64,
        r11: u64,
    }

    /// The flags a thunk must leave as they are (the arithmetic ones and the direction).
    const FLAGS: u64 = 0xcd5;
    const R9: u64 = 0x0909_0909_0909_0909;
    const R10: u64 = 0x1010_1010_1010_1010;
    const R11: u64 = 0x1111_1111_1111_1111;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
        }
        /// Often an edge value: zero, all ones, a single bit, a run of bits.
        fn quad(&mut self) -> u64 {
            match self.next() % 8 {
                0 => 0,
                1 => u64::MAX,
                2 => 1 << (self.next() % 64),
                3 => !(1 << (self.next() % 64)),
                4 => u64::MAX >> (self.next() % 64),
                _ => self.next(),
            }
        }
    }

    /// `mov` / `movdqu` forms with a 32-bit displacement: `op reg, [base + disp]`.
    fn xmm_mem(out: &mut Vec<u8>, op: u8, reg: u8, base: u8, disp: u32) {
        out.push(0xf3);
        out.extend(rex(reg, 0));
        out.extend([0x0f, op, 0x80 | (reg & 7) << 3 | base]);
        if base == 4 {
            out.push(0x24);
        }
        out.extend(disp.to_le_bytes());
    }

    /// The code before an instruction: saves the callee-saved XMM registers, sets the flags
    /// and the registers from `rcx`' [`Io`].
    fn prologue() -> Vec<u8> {
        let mut c = vec![0x48, 0x81, 0xec, 168, 0, 0, 0]; // sub rsp, 168
        for i in 0..10u8 {
            xmm_mem(&mut c, 0x7f, 6 + i, 4, 16 * u32::from(i));
        }
        c.extend([0x49, 0x89, 0xe0]); // mov r8, rsp
        c.extend([0xff, 0xb1, 0x00, 0x01, 0x00, 0x00]); // push qword [rcx + 256]
        c.push(0x9d); // popfq
        for (op, v) in [(0xb9, R9), (0xba, R10), (0xbb, R11)] {
            c.extend([0x49, op]); // mov r9 / r10 / r11, imm64
            c.extend(v.to_le_bytes());
        }
        for i in 0..16u8 {
            xmm_mem(&mut c, 0x6f, i, 1, 16 * u32::from(i));
        }
        c
    }

    /// The code after it: gives what it finds in an [`Io`] at `rdx`, restores the registers.
    fn epilogue() -> Vec<u8> {
        let mut c = vec![0x9c, 0x58]; // pushfq; pop rax
        c.extend([0x48, 0x89, 0x82, 0x00, 0x01, 0x00, 0x00]); // mov [rdx + 256], rax
        c.extend([0x48, 0x89, 0xa2, 0x08, 0x01, 0x00, 0x00]); // mov [rdx + 264], rsp
        c.extend([0x4c, 0x89, 0x82, 0x10, 0x01, 0x00, 0x00]); // mov [rdx + 272], r8
        c.extend([0x4c, 0x89, 0x8a, 0x18, 0x01, 0x00, 0x00]); // mov [rdx + 280], r9
        c.extend([0x4c, 0x89, 0x92, 0x20, 0x01, 0x00, 0x00]); // mov [rdx + 288], r10
        c.extend([0x4c, 0x89, 0x9a, 0x28, 0x01, 0x00, 0x00]); // mov [rdx + 296], r11
        for i in 0..16u8 {
            xmm_mem(&mut c, 0x7f, i, 2, 16 * u32::from(i));
        }
        for i in 0..10u8 {
            xmm_mem(&mut c, 0x6f, 6 + i, 4, 16 * u32::from(i));
        }
        c.extend([0x48, 0x81, 0xc4, 168, 0, 0, 0, 0xc3]); // add rsp, 168; ret
        c
    }

    fn page() -> usize {
        // SAFETY: memory of our own (not freed: the next test gets another address, so that a
        // place refused at one is not mistaken for the same place in another).
        let page = unsafe {
            VirtualAlloc(
                std::ptr::null(),
                4096,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_EXECUTE_READWRITE,
            )
        } as usize;
        assert_ne!(page, 0);
        page
    }

    fn input(rng: &mut Rng) -> Io {
        let mut io = Io::default();
        for x in &mut io.xmm {
            *x = [rng.quad(), rng.quad()];
        }
        io.flags = rng.next() & FLAGS;
        io
    }

    /// Runs the code at `code` over `io`.
    ///
    /// # Safety
    /// `code` was made by [`prologue`] and [`epilogue`] around code that does not fault.
    unsafe fn run(code: usize, io: &Io) -> Io {
        let mut out = Io::default();
        // SAFETY: as the caller says; the block keeps the registers of the calling convention.
        unsafe {
            let f: extern "system" fn(*const Io, *mut Io) = std::mem::transmute(code);
            f(io, &mut out);
        }
        out
    }

    /// What the emulator makes of `insn` over `io`.
    fn emulated(insn: &[u8], io: &Io) -> [[u64; 2]; 16] {
        let mut bytes = [0u8; 32];
        bytes[..insn.len()].copy_from_slice(insn);
        // SAFETY: plain data.
        let mut ctx: CONTEXT = unsafe { std::mem::zeroed() };
        ctx.Rip = bytes.as_ptr() as u64;
        // SAFETY: the context's XMM registers.
        let x = unsafe { &mut ctx.Anonymous.FltSave.XmmRegisters };
        for (r, v) in x.iter_mut().zip(io.xmm) {
            (r.Low, r.High) = (v[0], v[1] as i64);
        }
        // SAFETY: the bytes are readable and decode to an instruction.
        assert_eq!(unsafe { emulate(&mut ctx) }, CONTINUE_EXECUTION);
        assert_eq!(ctx.Rip, bytes.as_ptr() as u64 + insn.len() as u64);
        // SAFETY: as above.
        let x = unsafe { &ctx.Anonymous.FltSave.XmmRegisters };
        std::array::from_fn(|i| [x[i].Low, x[i].High as u64])
    }

    /// The instruction bytes for `f`, with `extra` prefixes the decoder ignores in front.
    fn bytes(f: Field, extra: usize) -> Vec<u8> {
        let mut b = vec![0x2e; extra];
        if f.insert {
            b.push(0xf2);
            b.extend(rex(f.dst, f.src));
            b.extend([
                0x0f,
                0x78,
                0xc0 | (f.dst & 7) << 3 | (f.src & 7),
                f.len,
                f.idx,
            ]);
        } else {
            b.push(0x66);
            b.extend(rex(0, f.dst));
            b.extend([0x0f, 0x78, 0xc0 | (f.dst & 7), f.len, f.idx]);
        }
        b
    }

    fn field(rng: &mut Rng) -> Field {
        let (dst, src) = ((rng.next() % 16) as u8, (rng.next() % 16) as u8);
        // Lengths and indexes as bytes: those over 63 use their low six bits, 0 is 64, and
        // field past bit 63 is whatever the emulator makes of it.
        let (len, idx) = match rng.next() % 4 {
            0 => ((rng.next() % 256) as u8, (rng.next() % 256) as u8),
            1 => (0, (rng.next() % 64) as u8),
            _ => ((rng.next() % 65) as u8, (rng.next() % 64) as u8),
        };
        Field {
            insert: !rng.next().is_multiple_of(3),
            dst,
            src: if rng.next().is_multiple_of(6) {
                dst
            } else {
                src
            },
            len,
            idx,
        }
    }

    fn check(io: &Io, out: &Io, want: &[[u64; 2]; 16], what: &str) {
        assert_eq!(&out.xmm, want, "{what}");
        assert_eq!(out.flags & FLAGS, io.flags, "flags: {what}");
        assert_eq!(out.rsp, out.r8, "stack pointer: {what}");
        assert_eq!(
            (out.r9, out.r10, out.r11),
            (R9, R10, R11),
            "registers: {what}"
        );
    }

    /// The thunk of every register pair and field, against the emulator, on edge and random
    /// values: every XMM register, the flags, the stack pointer and the registers it must not
    /// touch.
    #[test]
    fn the_thunk_does_what_the_emulation_does() {
        let page = page();
        let (pro, epi) = (prologue(), epilogue());
        let after = page + pro.len() + 5;
        let stub = page + 2048;
        // SAFETY: our own page, which no other thread uses.
        unsafe {
            std::ptr::copy_nonoverlapping(pro.as_ptr(), page as *mut u8, pro.len());
            std::ptr::copy_nonoverlapping(epi.as_ptr(), after as *mut u8, epi.len());
        }
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        for case in 0..30_000 {
            let f = field(&mut rng);
            let io = input(&mut rng);
            let (body, entry) = thunk(stub, after, f).expect("in reach");
            assert!(body.len() <= 128 && entry % 16 == 0, "{f:?}");
            // SAFETY: the thunk goes in the second half of the page; the block jumps to it.
            let out = unsafe {
                std::ptr::copy_nonoverlapping(body.as_ptr(), stub as *mut u8, body.len());
                let to = jump(page + pro.len(), stub + entry).unwrap();
                std::ptr::copy_nonoverlapping(to.as_ptr(), (page + pro.len()) as *mut u8, 5);
                run(page, &io)
            };
            let want = emulated(&bytes(f, 0), &io);
            check(&io, &out, &want, &format!("case {case}: {f:?}"));
        }
    }

    /// From the fault to the replaced instruction: the places are replaced where the bytes
    /// lie in their aligned sixteen, the code runs as the emulation does, and a thread that
    /// reads a replaced place as it faulted on it goes on at the jump.
    #[test]
    fn a_place_is_replaced_and_runs_natively() {
        let mut rng = Rng(0x0123_4567_89ab_cdef);
        let mut made = 0;
        for case in 0..400 {
            let f = field(&mut rng);
            let extra = (rng.next() % 3) as usize;
            let insn = bytes(f, extra);
            let (page, pro, epi) = (page(), prologue(), epilogue());
            // The place the instruction starts at, in its sixteen bytes or across them.
            let want_at = (rng.next() % 16) as usize;
            let mut code = pro.clone();
            while (page + code.len()) & 15 != want_at {
                code.push(0x90);
            }
            let at = page + code.len();
            code.extend(&insn);
            code.extend(&epi);
            // SAFETY: our own page.
            unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), page as *mut u8, code.len()) };
            let what = decode::decode(&insn).unwrap().0;
            assert_eq!(decode::decode(&insn).unwrap().1, insn.len());
            let fits = insn.len() <= 8 && (at & 15) + insn.len() <= 16;
            // SAFETY: the instruction's bytes, in our page; never run before they are replaced.
            let done = unsafe { replace(at, &insn, what) };
            assert_eq!(done, fits, "case {case}: {f:?} at {at:#x}");
            // SAFETY: as above.
            let now = unsafe { std::slice::from_raw_parts(at as *const u8, insn.len()) };
            if !done {
                assert_eq!(now, insn, "left alone");
                // (and not tried again)
                assert!(!unsafe { replace(at, &insn, what) });
                continue;
            }
            made += 1;
            assert_eq!(now[0], 0xe9);
            assert!(now[5..].iter().all(|&b| b == 0xcc));
            assert!(is_replaced(at, now));
            // The other thread, reading the bytes after it faulted: not a thing to emulate.
            let mut ctx: CONTEXT = unsafe { std::mem::zeroed() };
            ctx.Rip = at as u64;
            // SAFETY: the bytes are readable.
            assert_eq!(unsafe { emulate(&mut ctx) }, CONTINUE_EXECUTION);
            assert_eq!(ctx.Rip, at as u64, "runs again from the jump");
            // Another thread that faulted on the same place finds it done.
            assert!(!unsafe { replace(at, &insn, what) });
            let io = input(&mut rng);
            // SAFETY: the block's code, with the place now a jump to a thunk.
            let out = unsafe { run(page, &io) };
            check(
                &io,
                &out,
                &emulated(&insn, &io),
                &format!("case {case}: {f:?} at {at:#x}"),
            );
        }
        assert!(made > 100, "{made} places replaced");
    }

    #[test]
    fn only_the_immediate_forms_are_replaced() {
        let page = page();
        let reg_form = [0xf2, 0x0f, 0x79, 0xc1];
        // SAFETY: our own page.
        unsafe { std::ptr::copy_nonoverlapping(reg_form.as_ptr(), page as *mut u8, 4) };
        let what = decode::decode(&reg_form).unwrap().0;
        // SAFETY: the bytes are in our page.
        assert!(!unsafe { replace(page, &reg_form, what) });
        assert!(Field::of(ConsoleOnly::Clzero).is_none());
        assert!(
            thunk(
                0x1000,
                0x9000_0000_0000,
                Field {
                    insert: false,
                    dst: 0,
                    src: 0,
                    len: 4,
                    idx: 4
                }
            )
            .is_none(),
            "out of reach"
        );
    }
}
