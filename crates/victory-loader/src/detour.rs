//! A hook on a title function that still calls the function: [`detour`].
//!
//! ```text
//! function:  jmp relay              ; E9 rel32, over its first instructions
//! relay:     jmp [rip+0]; <hook>    ; FF 25 00000000, imm64
//! original:  <the instructions the jump displaced>
//!            jmp [rip+0]; <function + their length>
//! ```
//!
//! The relay and the copy of the displaced instructions lie in a page of
//! ours within reach of a 32-bit jump of the function; the hook may lie
//! anywhere. No register is touched on either way in.
//!
//! shortcut: there is no instruction decoder here. The caller names the
//! displaced bytes: whole instructions, five bytes or more, with no relative
//! branch, no RIP-relative operand, and none that another branch of the
//! function jumps into (for the hooks that use this, the pushes that open a
//! function). They are compared with the image before anything is written,
//! so another build is refused and not broken.

use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::Memory::{
    PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, VirtualProtect,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// `jmp [rip+0]`, followed by the address.
const JUMP: [u8; 6] = [0xFF, 0x25, 0, 0, 0, 0];
const JUMP_LEN: usize = JUMP.len() + 8;
/// The most bytes a detour displaces: a five-byte jump can end inside an
/// instruction of up to fifteen.
pub const MAX_DISPLACED: usize = 19;
const PAGE: usize = 0x1000;

#[derive(Debug, thiserror::Error)]
pub enum DetourError {
    #[error("a detour displaces 5 to {MAX_DISPLACED} bytes, not {0}")]
    Length(usize),
    #[error("the code at {0:#x} is not the code the hook was written for")]
    OtherCode(usize),
    #[error("no free page near {0:#x}")]
    NoRoom(usize),
    #[error("{0:#x} is out of reach of a 32-bit displacement")]
    Reach(usize),
    #[error("the code at {0:#x} cannot be made writable")]
    Protect(usize),
}

/// Whether `bytes` are the first instructions of the code at `target`.
///
/// # Safety
/// `target..target + bytes.len()` is mapped readable.
pub unsafe fn is_code(target: usize, bytes: &[u8]) -> bool {
    // SAFETY: by the contract.
    unsafe { std::slice::from_raw_parts(target as *const u8, bytes.len()) == bytes }
}

/// Puts `hook` in place of the function at `target`, whose first bytes are
/// `displaced`, and stores in `original` what to call for the function as it
/// was (same signature), before the first call can reach the hook. On an
/// error the function is as it was.
///
/// # Safety
/// `target` is the start of a function in mapped code whose first
/// `displaced.len()` bytes are whole instructions as the module says; `hook`
/// has the function's signature and lives as long as the process; no thread
/// is executing those bytes (the write over them is not atomic: detours go
/// in before the title runs).
pub unsafe fn detour(
    target: usize,
    displaced: &[u8],
    hook: usize,
    original: &AtomicUsize,
) -> Result<(), DetourError> {
    let len = displaced.len();
    if !(5..=MAX_DISPLACED).contains(&len) {
        return Err(DetourError::Length(len));
    }
    // SAFETY: mapped code, by the contract.
    if !unsafe { is_code(target, displaced) } {
        return Err(DetourError::OtherCode(target));
    }
    let page = crate::tls::near(target, 0).map_err(|_| DetourError::NoRoom(target))? as usize;
    let (relay, copy) = (page, page + JUMP_LEN);
    let jump =
        i32::try_from(relay as i64 - (target + 5) as i64).map_err(|_| DetourError::Reach(relay))?;

    // SAFETY: our own page, writable now and executable once written; then
    // the function's first bytes, by the contract, made writable for the jump
    // and given their protection back.
    unsafe {
        let code = std::slice::from_raw_parts_mut(page as *mut u8, PAGE);
        let mut at = 0;
        for part in [
            &JUMP[..],
            &(hook as u64).to_le_bytes(),
            displaced,
            &JUMP[..],
            &((target + len) as u64).to_le_bytes(),
        ] {
            code[at..at + part.len()].copy_from_slice(part);
            at += part.len();
        }
        let mut old = 0u32;
        if VirtualProtect(page as *const _, PAGE, PAGE_EXECUTE_READ, &mut old) == 0 {
            return Err(DetourError::Protect(page));
        }
        FlushInstructionCache(GetCurrentProcess(), page as *const _, at);
        original.store(copy, Ordering::Release);

        if VirtualProtect(target as *const _, len, PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return Err(DetourError::Protect(target));
        }
        let entry = std::slice::from_raw_parts_mut(target as *mut u8, len);
        // The jump, and traps over what is left of the last instruction.
        entry[0] = 0xE9;
        entry[1..5].copy_from_slice(&jump.to_le_bytes());
        entry[5..].fill(0xCC);
        VirtualProtect(target as *const _, len, old, &mut old);
        FlushInstructionCache(GetCurrentProcess(), target as *const _, len);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, VirtualAlloc};

    /// `f(x) = x + 5` as `mov rax, rcx; add rax, 5; ret`, in a page of its own.
    fn function() -> usize {
        // SAFETY: a fresh page, which is ours.
        let page = unsafe {
            VirtualAlloc(
                std::ptr::null(),
                PAGE,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_EXECUTE_READWRITE,
            )
        } as usize;
        assert_ne!(page, 0);
        let code = [0x48, 0x89, 0xC8, 0x48, 0x83, 0xC0, 0x05, 0xC3];
        // SAFETY: our page.
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), page as *mut u8, code.len()) };
        page
    }

    static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
    static CALLS: AtomicUsize = AtomicUsize::new(0);

    extern "system" fn hook(x: u64) -> u64 {
        CALLS.fetch_add(1, Ordering::SeqCst);
        // SAFETY: the address the detour stored, of the function as it was.
        let original: extern "system" fn(u64) -> u64 =
            unsafe { std::mem::transmute(ORIGINAL.load(Ordering::Acquire)) };
        original(x) * 2
    }

    #[test]
    fn a_hooked_function_calls_the_hook_which_calls_the_function() {
        let at = function();
        // SAFETY: the function we made.
        let f: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(at) };
        assert_eq!(f(10), 15);
        let displaced = [0x48, 0x89, 0xC8, 0x48, 0x83, 0xC0, 0x05];
        // SAFETY: the function's first two instructions, no thread runs it.
        unsafe { detour(at, &displaced, hook as *const () as usize, &ORIGINAL) }.expect("hooked");
        assert_eq!(f(10), 30, "the hook doubled what the function gave");
        assert_eq!(CALLS.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn other_code_and_odd_lengths_are_refused_and_nothing_is_written() {
        let at = function();
        let other = [0x48, 0x89, 0xC9, 0x48, 0x83, 0xC0, 0x05];
        let original = AtomicUsize::new(0);
        // SAFETY: the function we made, which is only read.
        unsafe {
            assert!(matches!(
                detour(at, &other, hook as *const () as usize, &original),
                Err(DetourError::OtherCode(_))
            ));
            assert!(matches!(
                detour(at, &other[..4], hook as *const () as usize, &original),
                Err(DetourError::Length(4))
            ));
            assert!(matches!(
                detour(at, &[0; 20], hook as *const () as usize, &original),
                Err(DetourError::Length(20))
            ));
            assert!(is_code(at, &[0x48, 0x89, 0xC8]), "left as it was");
        }
        assert_eq!(original.load(Ordering::SeqCst), 0);
    }
}
