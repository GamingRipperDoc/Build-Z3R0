//! A function of the title's code replaced by one of ours that can still call it as it was.
//!
//! The first `len` bytes of the function (whole instructions, none relative to where they are,
//! checked by their BLAKE3 against a per-build table) are copied into a relay of ours, followed by
//! a jump back to the rest of the function: calling the relay is calling the function as it was.
//! In their place goes a 5-byte jump to the relay's head, which jumps on to the hook. Relays lie in
//! executable memory within reach of a 32-bit jump from the function (`console_insn::near`).
//!
//! Re-implemented after larp's `larp-loader/src/detour.rs` (see PROVENANCE.md): here the table
//! holds a hash of the displaced bytes, not the bytes (docs/asset-policy.md), and they are read
//! from the mapped image. Each call takes its own relay pages, so a page already running relays
//! is never made writable again.

use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::Memory::{
    MEM_RELEASE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, VirtualFree, VirtualProtect,
    VirtualQuery,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// `jmp [rip+0]` and the 8-byte address after it.
const JUMP_ABS: [u8; 6] = [0xFF, 0x25, 0, 0, 0, 0];
const JUMP_ABS_LEN: usize = JUMP_ABS.len() + 8;
/// The most bytes a detour displaces.
const MOST: usize = 16;
/// One relay: the jump to the hook, the displaced bytes, the jump back.
const SLOT: usize = (JUMP_ABS_LEN + MOST + JUMP_ABS_LEN).next_multiple_of(16);
/// How far a relay page may lie from a function and still serve it (`near` places a new one
/// within 0x7000_0000; a 32-bit jump reaches 2 GiB).
const REACH: usize = 0x7000_0000;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DetourError {
    #[error("a detour displaces 5 to {MOST} bytes, not {0}")]
    Length(usize),
    #[error("the code at {0:#x} is not the code the table names")]
    OtherCode(usize),
    #[error("no free memory for code near {0:#x}")]
    NoRoom(usize),
    #[error("the code at {0:#x} cannot be written, sealed or flushed")]
    Protect(usize),
    /// Putting the title's code back, or letting a relay page go, failed: the code may be left
    /// changed. The title must not run.
    #[error("the code at {0:#x} may be left changed: putting it back failed")]
    Indeterminate(usize),
}

/// A function to detour: its address, how many of its first bytes are displaced, their BLAKE3
/// (hex), the hook (same signature) and where to store what to call for the function as it was.
pub struct Site<'a> {
    pub target: usize,
    pub len: usize,
    pub hash: &'a str,
    pub hook: usize,
    pub original: &'a AtomicUsize,
}

/// One site, checked and with its relay written: its displaced bytes, its relay, the jump to put
/// at its entry, and the protection its page had before anything was written.
struct Ready {
    displaced: Vec<u8>,
    relay: usize,
    jump: [u8; 5],
    protection: u32,
}

/// The steps a test can make fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Sealing the relay page of this index.
    Seal,
    /// Writing the entry of this site.
    Write,
    /// Giving the entry's page its protection back after the write.
    Restore,
    /// Putting this site's bytes back.
    PutBack,
    /// Letting the relay page of this index go.
    Release,
}

#[cfg(test)]
static FAULTS: std::sync::Mutex<Vec<(Step, usize)>> = std::sync::Mutex::new(Vec::new());
#[cfg(test)]
static PAGES_MADE: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
fn fault(step: Step, at: usize) -> bool {
    FAULTS.lock().unwrap_or_else(|e| e.into_inner()).contains(&(step, at))
}
#[cfg(not(test))]
fn fault(_: Step, _: usize) -> bool {
    false
}

/// The protection of the page holding `at`.
fn protection(at: usize) -> Option<u32> {
    // SAFETY: a query into a local of the right size.
    unsafe {
        let mut info: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
        let got = VirtualQuery(at as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>());
        (got != 0).then_some(info.Protect)
    }
}

/// Puts each site's hook in place of its function, all or none.
///
/// Every site's bytes are checked and every relay written into pages of this call before any
/// `original` is stored or any entry changes; the pages are then sealed execute-read and flushed.
/// A failure before the first `original` is stored lets the call's pages go. An entry that cannot
/// be written gets, with every entry before it, its bytes and its page's kept protection back;
/// `original`s stay (their relays are kept for the life of the process). On an error, the index of
/// the site that failed; [`DetourError::Indeterminate`] when the code may be left changed.
///
/// # Safety
/// Each `target` is the start of a function in mapped code that stays mapped; its first `len`
/// bytes are whole instructions that no branch targets, with no relative operand or branch; each
/// `hook` has its function's signature and lives as long as the process; no thread runs those
/// bytes while they are written (detours go in before the title runs).
pub unsafe fn detour_all(sites: &[Site<'_>]) -> Result<(), (usize, DetourError)> {
    let mut pages: Vec<(usize, usize, usize)> = Vec::new();
    // SAFETY: by contract.
    let ready = match unsafe { prepare(sites, &mut pages) } {
        Ok(ready) => ready,
        Err((i, e)) => {
            // Nothing points into the call's pages yet: they go.
            for (n, &(page, ..)) in pages.iter().enumerate() {
                // SAFETY: a page of this call from `near`, which nothing refers to.
                if fault(Step::Release, n) || unsafe { VirtualFree(page as *mut _, 0, MEM_RELEASE) } == 0 {
                    return Err((i, DetourError::Indeterminate(page)));
                }
            }
            return Err((i, e));
        }
    };
    for (i, (s, r)) in sites.iter().zip(&ready).enumerate() {
        // Never cleared once stored: it runs the function as it was, from a relay that is kept.
        s.original.store(r.relay + JUMP_ABS_LEN, Ordering::Release);
        let mut entry = r.jump.to_vec();
        entry.resize(s.len, 0xCC); // traps over the rest of the last displaced instruction
        // SAFETY: the function's first bytes, by contract.
        let written = if fault(Step::Write, i) { Err(false) } else { unsafe { write_code(s.target, &entry, r.protection, fault(Step::Restore, i)) } };
        if let Err(changed) = written {
            // This entry is put back only if something of it changed: a page that would not become
            // writable would refuse the put-back too, and its bytes are the title's own.
            for (n, (back, r)) in sites.iter().zip(&ready).enumerate().take(i + usize::from(changed)) {
                // SAFETY: as above; these bytes were there before.
                if fault(Step::PutBack, n) || unsafe { write_code(back.target, &r.displaced, r.protection, false) }.is_err() {
                    tracing::error!(target = format_args!("{:#x}", back.target), "detour: the code could not be put back");
                    return Err((n, DetourError::Indeterminate(back.target)));
                }
            }
            return Err((i, DetourError::Protect(s.target)));
        }
        tracing::debug!(target = format_args!("{:#x}", s.target), relay = format_args!("{:#x}", r.relay), "detour placed");
    }
    Ok(())
}

/// Checks each site and writes its relay into `pages` (page, bytes used, first site using it),
/// fresh from `near` and still writable; then seals and flushes them.
///
/// # Safety
/// As [`detour_all`].
unsafe fn prepare(sites: &[Site<'_>], pages: &mut Vec<(usize, usize, usize)>) -> Result<Vec<Ready>, (usize, DetourError)> {
    let mut ready = Vec::with_capacity(sites.len());
    for (i, s) in sites.iter().enumerate() {
        if !(5..=MOST).contains(&s.len) {
            return Err((i, DetourError::Length(s.len)));
        }
        // shortcut: a site whose bytes cross a page boundary is refused, so one kept protection
        // covers all of them; the title's two sites lie inside one page each.
        if (s.target & 0xFFF) + s.len > 0x1000 {
            return Err((i, DetourError::Protect(s.target)));
        }
        // SAFETY: mapped code, by contract.
        let displaced = unsafe { std::slice::from_raw_parts(s.target as *const u8, s.len) }.to_vec();
        if blake3::hash(&displaced).to_hex().as_str() != s.hash {
            return Err((i, DetourError::OtherCode(s.target)));
        }
        let protection = protection(s.target).ok_or((i, DetourError::Protect(s.target)))?;
        let serves = |&(page, used, _): &(usize, usize, usize)| page.abs_diff(s.target) < REACH && used + SLOT <= crate::console_insn::STUBS_LEN;
        let index = match pages.iter().position(serves) {
            Some(index) => index,
            None => {
                let page = crate::console_insn::near(s.target).ok_or((i, DetourError::NoRoom(s.target)))?;
                #[cfg(test)]
                PAGES_MADE.lock().unwrap_or_else(|e| e.into_inner()).push(page);
                pages.push((page, 0, i));
                pages.len() - 1
            }
        };
        let relay = pages[index].0 + pages[index].1;
        let jump = crate::console_insn::jump(s.target, relay).ok_or((i, DetourError::NoRoom(s.target)))?;
        let mut code = Vec::with_capacity(SLOT);
        code.extend_from_slice(&JUMP_ABS);
        code.extend_from_slice(&(s.hook as u64).to_le_bytes());
        code.extend_from_slice(&displaced);
        code.extend_from_slice(&JUMP_ABS);
        code.extend_from_slice(&((s.target + s.len) as u64).to_le_bytes());
        // SAFETY: a page of this call from `near`, read-write-execute, nothing published in it.
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), relay as *mut u8, code.len()) };
        pages[index].1 += SLOT;
        ready.push(Ready { displaced, relay, jump, protection });
    }
    for (n, &(page, _, first)) in pages.iter().enumerate() {
        let mut old = 0u32;
        // SAFETY: a page of this call, which nothing runs yet.
        let done = unsafe {
            !fault(Step::Seal, n)
                && VirtualProtect(page as *const _, crate::console_insn::STUBS_LEN, PAGE_EXECUTE_READ, &mut old) != 0
                && FlushInstructionCache(GetCurrentProcess(), page as *const _, crate::console_insn::STUBS_LEN) != 0
        };
        if !done {
            return Err((first, DetourError::Protect(page)));
        }
    }
    Ok(ready)
}

/// Writes `code` at `at` and gives its page `protection` back (the one kept from before anything
/// was written, not the one found): `Ok` if every step held, the write made possible, the
/// protection given back (`fail_restore`, tests only, skips it) and the cache flushed.
/// `Err(false)`: nothing changed (the page would not become writable); `Err(true)`: the bytes
/// went in but the protection or the flush did not.
///
/// # Safety
/// `at` is mapped code no thread runs while it is written.
unsafe fn write_code(at: usize, code: &[u8], protection: u32, fail_restore: bool) -> Result<(), bool> {
    let mut old = 0u32;
    // SAFETY: by contract.
    unsafe {
        if VirtualProtect(at as *const _, code.len(), PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return Err(false);
        }
        std::ptr::copy_nonoverlapping(code.as_ptr(), at as *mut u8, code.len());
        let restored = !fail_restore && VirtualProtect(at as *const _, code.len(), protection, &mut old) != 0;
        let flushed = FlushInstructionCache(GetCurrentProcess(), at as *const _, code.len()) != 0;
        if restored && flushed { Ok(()) } else { Err(true) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_FREE, MEM_RESERVE, VirtualAlloc};

    /// `f(x, y)`: `sub rsp,38h; mov dl,1; mov rax,rcx; add rax,rdx; add rsp,38h; ret` (x + 1 with
    /// y = 0), 6 bytes displaced.
    const ADD_ONE: [u8; 17] = [
        0x48, 0x83, 0xEC, 0x38, 0xB2, 0x01, 0x48, 0x89, 0xC8, 0x48, 0x01, 0xD0, 0x48, 0x83, 0xC4, 0x38, 0xC3,
    ];
    /// `g(x)`: `push rdi; sub rsp,30h; mov rax,rcx; add rsp,30h; pop rdi; ret` (x), 5 bytes displaced.
    const SAME: [u8; 15] = [0x57, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x89, 0xC8, 0x48, 0x83, 0xC4, 0x30, 0x5F, 0xC3, 0xCC];

    static ADD_ONE_WAS: AtomicUsize = AtomicUsize::new(0);
    static SAME_WAS: AtomicUsize = AtomicUsize::new(0);

    extern "system" fn add_one_hook(x: u64, y: u64) -> u64 {
        // SAFETY: the relay, with the function's signature.
        let was: extern "system" fn(u64, u64) -> u64 = unsafe { std::mem::transmute(ADD_ONE_WAS.load(Ordering::Acquire)) };
        was(x, y) + 100
    }

    extern "system" fn same_hook(x: u64) -> u64 {
        // SAFETY: as above.
        let was: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(SAME_WAS.load(Ordering::Acquire)) };
        was(x) + 7
    }

    fn hash(code: &[u8]) -> String {
        blake3::hash(code).to_hex().to_string()
    }

    /// The two test functions in a page of our own, sealed execute-read so the kept protection
    /// shows: (page, f, g).
    fn functions() -> (usize, usize, usize) {
        // SAFETY: memory of our own, executable, released by the test.
        let page = unsafe { VirtualAlloc(std::ptr::null(), 0x1000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) } as usize;
        assert_ne!(page, 0);
        let (f, g) = (page, page + 0x100);
        let mut old = 0u32;
        // SAFETY: inside that page.
        unsafe {
            std::ptr::copy_nonoverlapping(ADD_ONE.as_ptr(), f as *mut u8, ADD_ONE.len());
            std::ptr::copy_nonoverlapping(SAME.as_ptr(), g as *mut u8, SAME.len());
            assert_ne!(VirtualProtect(page as *const _, 0x1000, PAGE_EXECUTE_READ, &mut old), 0);
        }
        (page, f, g)
    }

    fn sites<'a>(f: usize, g: usize, hf: &'a str, hg: &'a str, of: &'a AtomicUsize, og: &'a AtomicUsize) -> [Site<'a>; 2] {
        [
            Site { target: f, len: 6, hash: hf, hook: add_one_hook as *const () as usize, original: of },
            Site { target: g, len: 5, hash: hg, hook: same_hook as *const () as usize, original: og },
        ]
    }

    fn faults(set: &[(Step, usize)]) {
        *FAULTS.lock().unwrap() = set.to_vec();
    }

    /// The relay pages the last call made.
    fn made() -> Vec<usize> {
        std::mem::take(&mut *PAGES_MADE.lock().unwrap())
    }

    fn state(at: usize) -> (u32, u32) {
        // SAFETY: a query into a local of the right size.
        unsafe {
            let mut info: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
            assert_ne!(VirtualQuery(at as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()), 0);
            (info.State, info.Protect)
        }
    }

    fn untouched(f: usize, g: usize) {
        // SAFETY: inside the test page.
        unsafe {
            assert_eq!(std::slice::from_raw_parts(f as *const u8, ADD_ONE.len()), ADD_ONE);
            assert_eq!(std::slice::from_raw_parts(g as *const u8, SAME.len()), SAME);
        }
        assert_eq!(state(f).1, PAGE_EXECUTE_READ);
    }

    /// One test, as the hooks read process-wide statics and the injected faults are one list.
    #[test]
    fn detours_go_in_all_or_none_and_the_original_still_runs() {
        let (hf, hg) = (hash(&ADD_ONE[..6]), hash(&SAME[..5]));
        let (page, f, g) = functions();
        // SAFETY: the test functions above, with these signatures.
        let call_f: extern "system" fn(u64, u64) -> u64 = unsafe { std::mem::transmute(f) };
        let call_g: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(g) };
        let (of, og) = (AtomicUsize::new(0), AtomicUsize::new(0));
        made();

        // Refusals before anything changes.
        let mut short = sites(f, g, &hf, &hg, &of, &og);
        short[0].len = 4;
        // SAFETY: the test functions; nothing is written on a refusal.
        assert_eq!(unsafe { detour_all(&short) }, Err((0, DetourError::Length(4))));
        // The second site's check fails after the first site's relay was written: the page goes.
        // (Another test's thread can take its place at once: then once more, here and below.)
        let wrong = hash(&SAME[..4]);
        let gone = (0..100).any(|_| {
            // SAFETY: as above.
            assert_eq!(unsafe { detour_all(&sites(f, g, &hf, &wrong, &of, &og)) }, Err((1, DetourError::OtherCode(g))));
            let pages = made();
            assert_eq!(pages.len(), 1);
            state(pages[0]).0 == MEM_FREE
        });
        assert!(gone);
        // A seal that fails: a refusal, the page goes.
        faults(&[(Step::Seal, 0)]);
        let gone = (0..100).any(|_| {
            // SAFETY: as above.
            let sealed = unsafe { detour_all(&sites(f, g, &hf, &hg, &of, &og)) };
            let pages = made();
            assert_eq!(sealed, Err((0, DetourError::Protect(pages[0]))));
            state(pages[0]).0 == MEM_FREE
        });
        assert!(gone);
        // A page that cannot go: indeterminate.
        faults(&[(Step::Release, 0)]);
        // SAFETY: as above.
        let kept = unsafe { detour_all(&sites(f, g, &hf, &wrong, &of, &og)) };
        assert_eq!(kept, Err((1, DetourError::Indeterminate(made()[0]))));
        faults(&[]);
        assert_eq!((call_f(5, 0), call_g(9)), (6, 9));
        assert_eq!((of.load(Ordering::Relaxed), og.load(Ordering::Relaxed)), (0, 0));
        untouched(f, g);

        // A failure at the second entry puts the first back, its protection the kept one.
        faults(&[(Step::Write, 1)]);
        // SAFETY: as above.
        assert_eq!(unsafe { detour_all(&sites(f, g, &hf, &hg, &of, &og)) }, Err((1, DetourError::Protect(g))));
        assert_eq!((call_f(5, 0), call_g(9)), (6, 9));
        untouched(f, g);
        // A failed first entry write keeps the page: the stored original still runs the function.
        let (of, og) = (AtomicUsize::new(0), AtomicUsize::new(0));
        faults(&[(Step::Write, 0)]);
        // SAFETY: as above.
        assert_eq!(unsafe { detour_all(&sites(f, g, &hf, &hg, &of, &og)) }, Err((0, DetourError::Protect(f))));
        let was = of.load(Ordering::Acquire);
        assert_ne!(was, 0);
        assert_eq!(state(was).1, PAGE_EXECUTE_READ);
        // SAFETY: the relay, with the function's signature.
        let was: extern "system" fn(u64, u64) -> u64 = unsafe { std::mem::transmute(was) };
        assert_eq!(was(5, 0), 6);
        untouched(f, g);
        // A protection not given back at install: a refusal, and the put-back gives it back.
        faults(&[(Step::Restore, 1)]);
        // SAFETY: as above.
        assert_eq!(unsafe { detour_all(&sites(f, g, &hf, &hg, &of, &og)) }, Err((1, DetourError::Protect(g))));
        assert_eq!((call_f(5, 0), call_g(9)), (6, 9));
        untouched(f, g);
        // The second page will not become writable at all, for the put-back either: its entry was
        // never changed, so only the first is put back, and it is a refusal, not indeterminate.
        faults(&[(Step::Write, 1), (Step::PutBack, 1)]);
        // SAFETY: as above.
        assert_eq!(unsafe { detour_all(&sites(f, g, &hf, &hg, &of, &og)) }, Err((1, DetourError::Protect(g))));
        assert_eq!((call_f(5, 0), call_g(9)), (6, 9));
        untouched(f, g);

        // Both placed: the hooks run, and the relays run the functions as they were.
        faults(&[]);
        // SAFETY: the test functions, whose displaced bytes are whole and position-free.
        unsafe { detour_all(&sites(f, g, &hf, &hg, &ADD_ONE_WAS, &SAME_WAS)) }.unwrap();
        assert_eq!((call_f(5, 0), call_g(9)), (106, 16));
        // SAFETY: the relays, with the functions' signatures.
        let was_f: extern "system" fn(u64, u64) -> u64 = unsafe { std::mem::transmute(ADD_ONE_WAS.load(Ordering::Acquire)) };
        // SAFETY: as above.
        let was_g: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(SAME_WAS.load(Ordering::Acquire)) };
        assert_eq!((was_f(5, 0), was_g(9)), (6, 9));
        assert_eq!(state(ADD_ONE_WAS.load(Ordering::Acquire)).1, PAGE_EXECUTE_READ);
        assert_eq!(state(f).1, PAGE_EXECUTE_READ);

        // A put-back that fails, on fresh functions: indeterminate, and the original stays valid.
        let (page2, f2, g2) = functions();
        let (of, og) = (AtomicUsize::new(0), AtomicUsize::new(0));
        faults(&[(Step::Write, 1), (Step::PutBack, 0)]);
        // SAFETY: as above.
        assert_eq!(unsafe { detour_all(&sites(f2, g2, &hf, &hg, &of, &og)) }, Err((0, DetourError::Indeterminate(f2))));
        faults(&[]);
        // SAFETY: the relay, with the function's signature.
        let was: extern "system" fn(u64, u64) -> u64 = unsafe { std::mem::transmute(of.load(Ordering::Acquire)) };
        assert_eq!(was(5, 0), 6);
        // SAFETY: our pages; nothing calls f, g, f2 or g2 after (the relays are kept).
        unsafe {
            VirtualFree(page as *mut _, 0, MEM_RELEASE);
            VirtualFree(page2 as *mut _, 0, MEM_RELEASE);
        }
    }
}
