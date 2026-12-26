//! Where every thread is: `VICTORY_STACKS=<seconds>[,<seconds>...]` prints
//! each thread's unwound stack as `module+rva` that many seconds after
//! [`dump_stacks_on_schedule`], to find what a title waits on.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows_sys::Wdk::System::Threading::{
    NtQueryInformationThread, ThreadBasicInformation, ThreadQuerySetWin32StartAddress,
};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, LocalFree};
use windows_sys::Win32::System::Diagnostics::Debug::{
    CONTEXT, CONTEXT_FULL_AMD64, GetThreadContext, ReadProcessMemory,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, GetThreadDescription, OpenThread,
    ResumeThread, SuspendThread, THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION, THREAD_SUSPEND_RESUME,
};

use crate::crash::{Aligned16, MAX_FRAMES, locate, unwind_into};

/// Reads `VICTORY_STACKS` and, if set, starts a thread that prints every
/// thread's stack at each listed time (seconds from now).
pub fn dump_stacks_on_schedule() {
    let Ok(list) = std::env::var("VICTORY_STACKS") else {
        return;
    };
    let times = schedule(&list);
    let start = std::time::Instant::now();
    std::thread::spawn(move || {
        for at in times {
            std::thread::sleep(at.saturating_sub(start.elapsed()));
            dump_stacks();
        }
    });
}

/// The times in a `VICTORY_STACKS` list (seconds, comma-separated), in
/// order. Negative times are now; times no `Duration` holds (`inf`, `NaN`,
/// `1e20`) are left out instead of panicking the dump thread.
fn schedule(list: &str) -> Vec<std::time::Duration> {
    let mut times: Vec<_> = list
        .split(',')
        .filter_map(|t| t.trim().parse::<f64>().ok())
        .filter(|t| !t.is_nan())
        .filter_map(|t| std::time::Duration::try_from_secs_f64(t.max(0.0)).ok())
        .collect();
    times.sort();
    times
}

/// `THREAD_BASIC_INFORMATION` (ntddk).
#[repr(C)]
struct BasicInfo {
    exit_status: i32,
    teb: *const usize,
    client_id: [usize; 2],
    affinity: usize,
    priority: i32,
    base_priority: i32,
}

/// The ids of this process's threads but the caller's.
pub(crate) fn other_threads() -> Vec<u32> {
    // SAFETY: plain queries and a snapshot of this process's threads.
    let (me, process, snapshot) = unsafe {
        (
            GetCurrentThreadId(),
            GetCurrentProcessId(),
            CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0),
        )
    };
    if snapshot == INVALID_HANDLE_VALUE {
        return Vec::new();
    }
    let mut ids = Vec::new();
    // SAFETY: zeroed is a valid THREADENTRY32; its size is set before use.
    let mut entry: THREADENTRY32 = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<THREADENTRY32>() as u32;
    // SAFETY: `snapshot` is open; `entry` is sized.
    let mut more = unsafe { Thread32First(snapshot, &mut entry) } != 0;
    while more {
        if entry.th32OwnerProcessID == process && entry.th32ThreadID != me {
            ids.push(entry.th32ThreadID);
        }
        // SAFETY: as above.
        more = unsafe { Thread32Next(snapshot, &mut entry) } != 0;
    }
    // SAFETY: we opened it.
    unsafe { CloseHandle(snapshot) };
    ids
}

/// Prints every other thread's stack to stderr. Each thread is suspended
/// only while a [`Reader`] reads it.
pub fn dump_stacks() {
    let ids = other_threads();
    let mut reader = Reader::new();
    eprintln!("VIctory: stacks of {} threads", ids.len());
    for id in ids {
        // SAFETY: opens a thread of our own process.
        let thread = unsafe {
            OpenThread(
                THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION,
                0,
                id,
            )
        };
        if thread.is_null() {
            continue;
        }
        let (frames, (priority, base, affinity)) = reader.frames_of(thread);
        eprintln!(
            "  thread {id} \"{}\" start {} priority {priority} (base {base}) affinity {affinity:#x}",
            name_of(thread),
            locate(start_of(thread))
        );
        for (i, pc) in frames.into_iter().enumerate() {
            eprintln!("    #{i:<2} {}", locate(pc as usize));
        }
        // SAFETY: we opened it.
        unsafe { CloseHandle(thread) };
    }
}

/// How much of a stack a [`Reader`] has room for at first. (It makes more for a thread that
/// uses more: a frame cut in two would be unwound past the copy's end.)
const STACK_BYTES: usize = 1 << 20;
/// No room is made for more than this: then only the place the thread stands at is told.
const MOST_BYTES: usize = 64 << 20;
/// Zeroes behind a copied stack: a frame that would reach past its end finds no caller there.
const PAST_BYTES: usize = 16 << 10;

/// Reads the stacks of other threads. A thread stands still while its stack
/// is copied and the copy unwound. The unwinder waits for the lock of
/// Windows' function tables, which the thread may have been stopped with (it
/// was loading a library): then neither would ever go on. So a helper lets a
/// thread go that is held for over a second, and the unwinder goes on with
/// the copy. (Not let go at once: what the thread runs could then be freed
/// while its unwind data is read.)
// shortcut: of a thread the helper let go that can still happen, if it leaves
// and frees a library of its last frames in the 20 us the unwinder has left.
pub(crate) struct Reader {
    copy: Vec<u128>,
    reads: u64,
    held: Arc<Held>,
}

/// The thread a [`Reader`] holds, and for which of its reads: 0 for none,
/// [`Held::GOING`] while it is let go.
#[derive(Default)]
struct Held {
    read: AtomicU64,
    thread: AtomicPtr<c_void>,
    /// The helper runs.
    watched: AtomicBool,
}

impl Held {
    const GOING: u64 = u64::MAX;

    /// Lets the thread held for `read` go. It goes once, whoever of the reader
    /// and its helper comes first, and is gone when this returns.
    fn let_go(&self, read: u64) {
        if self.read.compare_exchange(read, Self::GOING, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            // SAFETY: suspended for `read`; the handle is open, as the reader
            // returns to its caller only after this.
            unsafe { ResumeThread(self.thread.load(Ordering::Relaxed)) };
            self.read.store(0, Ordering::Release);
        } else {
            while self.read.load(Ordering::Acquire) == Self::GOING {
                std::thread::yield_now();
            }
        }
    }
}

impl Reader {
    pub(crate) fn new() -> Self {
        let held = Arc::new(Held::default());
        let of = Arc::downgrade(&held);
        let watched = held.clone();
        let (runs, running) = std::sync::mpsc::channel();
        let helper = std::thread::Builder::new().name("victory-stacks".into()).spawn(move || {
            watched.watched.store(true, Ordering::Release);
            drop(watched);
            runs.send(()).ok();
            let mut last = 0;
            while let Some(held) = of.upgrade() {
                let read = held.read.load(Ordering::Acquire);
                if read != 0 && read == last {
                    held.let_go(read);
                }
                last = read;
                drop(held);
                std::thread::sleep(Duration::from_secs(1));
            }
        });
        // A thread starts under the loader's lock, so the helper must run
        // before a thread is stopped with it. (Where it does not: `read`.)
        if helper.is_ok() {
            running.recv_timeout(Duration::from_secs(1)).ok();
        }
        Self { copy: vec![0; (STACK_BYTES + PAST_BYTES) / 16], reads: 0, held }
    }

    /// The thread's frames, its current and base scheduling priority (0-31)
    /// and its affinity.
    pub(crate) fn frames_of(&mut self, thread: HANDLE) -> (Vec<u64>, (i32, i32, usize)) {
        self.read(thread, unwind_into)
    }

    fn read(
        &mut self,
        thread: HANDLE,
        unwind: impl Fn(CONTEXT, usize, usize, &mut Vec<u64>),
    ) -> (Vec<u64>, (i32, i32, usize)) {
        // Two readers (a hang report and a profile) could stop each other for good.
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let mut frames = Vec::with_capacity(MAX_FRAMES);
        let mut info: BasicInfo = BasicInfo {
            exit_status: 0,
            teb: std::ptr::null(),
            client_id: [0; 2],
            affinity: 0,
            priority: 0,
            base_priority: 0,
        };
        // SAFETY: zeroed is a valid CONTEXT.
        let mut context = Aligned16(unsafe { std::mem::zeroed() });
        for last in [false, false, true] {
            context.0.ContextFlags = CONTEXT_FULL_AMD64;
            // Suspended first: a running thread may exit and free its TEB between
            // the query and the read below.
            // SAFETY: a thread of this process that is not this one.
            if unsafe { SuspendThread(thread) } == u32::MAX {
                return (frames, (0, 0, 0));
            }
            // Until it is let go, nothing here allocates or takes a lock the
            // thread could hold, besides the unwinder's own.
            // SAFETY: writes `info`, whose layout and size are the system's, and
            // the aligned context.
            let known = unsafe {
                NtQueryInformationThread(
                    thread,
                    ThreadBasicInformation,
                    (&raw mut info).cast(),
                    size_of::<BasicInfo>() as u32,
                    std::ptr::null_mut(),
                ) == 0
                    && !info.teb.is_null()
                    && GetThreadContext(thread, &mut context.0) != 0
            };
            let (mut stack, mut uses) = ((0, 0), 0);
            if known {
                // The TEB's NT_TIB holds the stack base at +8 and the limit at
                // +0x10. (Read only now: `SuspendThread` can return before the
                // thread stands still.)
                // SAFETY: the thread stands still, so its TEB stays.
                let (high, limit) = unsafe { (info.teb.add(1).read(), info.teb.add(2).read()) };
                uses = high.saturating_sub(context.0.Rsp as usize & !15);
                stack = self.copy_stack(&mut context.0, limit, high);
            }
            // Only now can the helper let the thread go: up to here nothing waits
            // for a lock, and the thread had to stand still.
            self.reads += 1;
            self.held.thread.store(thread, Ordering::Relaxed);
            self.held.read.store(self.reads, Ordering::Release);
            if !last && uses > self.room() && uses <= MOST_BYTES {
                self.held.let_go(self.reads);
                // (With room to spare: the thread goes on meanwhile.)
                self.copy = vec![0; (uses + STACK_BYTES) / 16];
                continue;
            }
            if known {
                // Without a helper it goes before the unwinder can wait for it.
                // (No helper runs while the loader's lock is held, and then
                // nobody else frees a library.)
                if !self.held.watched.load(Ordering::Acquire) {
                    self.held.let_go(self.reads);
                }
                unwind(context.0, stack.0, stack.1, &mut frames);
            }
            self.held.let_go(self.reads);
            break;
        }
        (frames, (info.priority, info.base_priority, info.affinity))
    }

    /// How long a stack can be copied.
    fn room(&self) -> usize {
        size_of_val(&self.copy[..]) - PAST_BYTES
    }

    /// Copies the stack `limit..high` of a thread stopped in `context`, from
    /// its lowest frame up, and points the context and what the stack holds
    /// of pointers into itself to the copy. Returns where the copy begins and
    /// ends: nowhere, if the thread is not on that stack, or it cannot be read
    /// or is more than there is room for.
    fn copy_stack(&mut self, context: &mut CONTEXT, limit: usize, high: usize) -> (usize, usize) {
        let from = context.Rsp as usize & !15;
        // Below the limit is a function that has just taken its frame and not
        // written to it yet, so that the stack has not grown to it. Such a
        // frame is under a page: a function that takes more touches it first.
        let unwritten = limit.saturating_sub(from);
        if unwritten >= 0x1000 || from.max(limit) >= high || high - from > self.room() {
            return (0, 0);
        }
        let len = high - from;
        self.copy[..unwritten.div_ceil(16)].fill(0);
        self.copy[len / 16..][..PAST_BYTES / 16].fill(0);
        let to = self.copy.as_mut_ptr() as usize;
        // SAFETY: into our buffer; fails where a plain copy would fault.
        let copied = unsafe {
            ReadProcessMemory(
                GetCurrentProcess(),
                (from + unwritten) as *const c_void,
                (to + unwritten) as *mut c_void,
                len - unwritten,
                std::ptr::null_mut(),
            )
        };
        if copied == 0 {
            return (0, 0);
        }
        let moved = |at: &mut u64| {
            if (from..=from + len).contains(&(*at as usize)) {
                *at = *at - from as u64 + to as u64;
            }
        };
        // SAFETY: the buffer's first `len` bytes, as words.
        unsafe { std::slice::from_raw_parts_mut(to as *mut u64, len / 8) }.iter_mut().for_each(moved);
        // The registers a function gives back to its caller, and may keep its
        // frame's place in.
        let c = context;
        [&mut c.Rsp, &mut c.Rbp, &mut c.Rbx, &mut c.Rsi, &mut c.Rdi, &mut c.R12, &mut c.R13, &mut c.R14, &mut c.R15]
            .into_iter()
            .for_each(moved);
        (to, to + len)
    }
}

pub(crate) fn start_of(thread: HANDLE) -> usize {
    let mut start = 0usize;
    // SAFETY: writes one pointer-sized start address.
    unsafe {
        NtQueryInformationThread(
            thread,
            ThreadQuerySetWin32StartAddress,
            (&raw mut start).cast(),
            size_of::<usize>() as u32,
            std::ptr::null_mut(),
        )
    };
    start
}

pub(crate) fn name_of(thread: HANDLE) -> String {
    let mut name = std::ptr::null_mut();
    // SAFETY: the system allocates the string; we free it with LocalFree.
    unsafe {
        if GetThreadDescription(thread, &mut name) < 0 || name.is_null() {
            return String::new();
        }
        let len = (0..).take_while(|&i| *name.add(i) != 0).count();
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(name, len));
        LocalFree(name.cast::<c_void>());
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stack of our own to copy: two pages, the second of which is not there.
    fn page() -> usize {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        // SAFETY: new memory, kept for the test's life.
        unsafe {
            let at = VirtualAlloc(std::ptr::null(), 0x2000, MEM_RESERVE, PAGE_READWRITE);
            assert!(!VirtualAlloc(at, 0x1000, MEM_COMMIT, PAGE_READWRITE).is_null());
            at as usize
        }
    }

    #[test]
    fn a_copied_stack_points_to_itself() {
        let (mut reader, limit) = (Reader::new(), page());
        let high = limit + 0x1000;
        // SAFETY: zeroed is a valid CONTEXT; the page is ours.
        let mut context: CONTEXT = unsafe {
            ((limit + 0xf08) as *mut usize).write(limit + 0xf80);
            ((limit + 0xf10) as *mut usize).write(limit + 0x80);
            std::mem::zeroed()
        };
        (context.Rsp, context.Rbp) = (limit as u64 + 0xf08, high as u64);
        let (low, end) = reader.copy_stack(&mut context, limit, high);
        assert_eq!(end - low, 0x100);
        assert_eq!((context.Rsp as usize, context.Rbp as usize), (low + 8, end));
        // SAFETY: inside the copy.
        let at = |offset| unsafe { ((low + offset) as *const usize).read() };
        assert_eq!(at(8), low + 0x80, "into the copied part");
        assert_eq!(at(0x10), limit + 0x80, "below it: left as it is");
    }

    #[test]
    fn a_frame_not_written_to_yet_is_part_of_the_stack() {
        let (mut reader, limit) = (Reader::new(), page());
        let high = limit + 0x1000;
        reader.copy.fill(u128::MAX);
        // SAFETY: zeroed is a valid CONTEXT.
        let mut context: CONTEXT = unsafe { std::mem::zeroed() };
        let mut copied = |rsp: usize, high| {
            context.Rsp = rsp as u64;
            let (low, end) = reader.copy_stack(&mut context, limit, high);
            (end - low, reader.copy[0])
        };
        assert_eq!(copied(limit - 0x90, high), (0x1090, 0));
        assert_eq!(copied(limit - 0x1000, high).0, 0, "a page or more: not a new frame");
        assert_eq!(copied(high, high).0, 0, "not on this stack");
        assert_eq!(copied(limit + 0x800, high + 0x1000).0, 0, "not all of it can be read");
        assert_eq!(copied(limit, limit + STACK_BYTES + 16).0, 0, "more than there is room for");
    }

    /// The stack ends in the middle of the frame of the function the thread is in, and the
    /// copy before it was longer.
    #[test]
    fn a_frame_past_the_end_of_the_stack_has_no_caller() {
        let (mut reader, limit) = (Reader::new(), page());
        let high = limit + 0x1000;
        // SAFETY: zeroed is a valid CONTEXT; takes the place we are at, in a function with a frame.
        let mut context = Aligned16(unsafe { std::mem::zeroed() });
        unsafe { windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureContext(&mut context.0) };
        let here = context.0.Rip;
        reader.copy.fill(u128::from(here) << 64 | u128::from(here));
        (context.0.Rsp, context.0.Rbp) = (high as u64 - 16, high as u64 - 16);
        let (low, end) = reader.copy_stack(&mut context.0, limit, high);
        assert_eq!(end - low, 16);
        let mut frames = Vec::with_capacity(MAX_FRAMES);
        unwind_into(context.0, low, end, &mut frames);
        assert_eq!(frames, [here]);
    }

    /// The thread is stopped holding a lock that the unwinder waits for.
    #[test]
    fn a_thread_that_holds_what_the_unwinder_needs_is_let_go() {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        static STOPPED: AtomicBool = AtomicBool::new(false);
        let (tx, rx) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let _held = LOCK.lock().unwrap();
            // SAFETY: plain query.
            tx.send(unsafe { GetCurrentThreadId() }).unwrap();
            while !STOPPED.load(Ordering::Acquire) {
                std::hint::spin_loop();
            }
        });
        let thread = open(rx.recv().unwrap());
        let mut reader = Reader::new();
        let (frames, _) = reader.read(thread, |context, low, high, frames| {
            STOPPED.store(true, Ordering::Release);
            drop(LOCK.lock().unwrap());
            unwind_into(context, low, high, frames);
        });
        holder.join().unwrap();
        assert!(ends_at_the_start(&frames), "{frames:x?}");
        assert_eq!(reader.held.read.load(Ordering::Acquire), 0);
        // SAFETY: opened above.
        unsafe { CloseHandle(thread) };
    }

    /// Two threads that read each other's stack without pause.
    #[test]
    fn two_readers_do_not_stop_each_other() {
        let ids: [_; 2] = std::array::from_fn(|_| std::sync::mpsc::channel());
        let [(to_a, a), (to_b, b)] = ids;
        let read = |mine: std::sync::mpsc::Sender<u32>, other: std::sync::mpsc::Receiver<u32>| {
            std::thread::spawn(move || {
                // SAFETY: plain query.
                mine.send(unsafe { GetCurrentThreadId() }).unwrap();
                let thread = open(other.recv().unwrap());
                let mut reader = Reader::new();
                for _ in 0..2_000 {
                    reader.frames_of(thread);
                }
                // SAFETY: opened above.
                unsafe { CloseHandle(thread) };
            })
        };
        let threads = [read(to_a, b), read(to_b, a)];
        let start = std::time::Instant::now();
        while !threads.iter().all(|t| t.is_finished()) {
            assert!(start.elapsed().as_secs() < 30, "both stand still");
            std::thread::sleep(Duration::from_millis(10));
        }
        threads.into_iter().for_each(|t| t.join().unwrap());
    }

    /// Without a helper a thread goes on before the unwinder is asked anything.
    #[test]
    fn a_thread_nobody_watches_is_let_go_first() {
        let (thread, stop, parked) = parked(0);
        let mut reader = Reader::new();
        reader.held.watched.store(false, Ordering::Release);
        let held = reader.held.clone();
        let (frames, _) = reader.read(thread, |context, low, high, frames| {
            assert_eq!(held.read.load(Ordering::Acquire), 0, "still held");
            unwind_into(context, low, high, frames);
        });
        assert!(ends_at_the_start(&frames), "{frames:x?}");
        drop(stop);
        parked.join().unwrap();
        // SAFETY: opened by `parked`.
        unsafe { CloseHandle(thread) };
    }

    /// A frame of 2 MB between where the thread stands and where it began.
    #[test]
    fn a_stack_larger_than_the_room_for_it_is_read_whole() {
        let (thread, stop, parked) = parked(2 << 20);
        let mut reader = Reader::new();
        let (frames, _) = reader.frames_of(thread);
        assert!(size_of_val(&reader.copy[..]) > 2 << 20);
        assert!(ends_at_the_start(&frames), "{frames:x?}");
        drop(stop);
        parked.join().unwrap();
        // SAFETY: opened by `parked`.
        unsafe { CloseHandle(thread) };
    }

    /// A thread that waits until the sender is dropped, with `bytes` of its stack in use.
    fn parked(bytes: usize) -> (HANDLE, std::sync::mpsc::Sender<()>, std::thread::JoinHandle<()>) {
        fn wait(bytes: usize, tx: &std::sync::mpsc::Sender<u32>, stop: &std::sync::mpsc::Receiver<()>) {
            let mut room = [0u8; 256 << 10];
            std::hint::black_box(&mut room);
            if bytes > room.len() {
                wait(bytes - room.len(), tx, stop);
            } else {
                // SAFETY: plain query.
                tx.send(unsafe { GetCurrentThreadId() }).unwrap();
                stop.recv().ok();
            }
            std::hint::black_box(&mut room);
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let (stop, stopped) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new().stack_size(8 << 20).spawn(move || wait(bytes, &tx, &stopped));
        (open(rx.recv().unwrap()), stop, thread.unwrap())
    }

    fn open(id: u32) -> HANDLE {
        // SAFETY: a thread of this process.
        let thread =
            unsafe { OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION, 0, id) };
        assert!(!thread.is_null());
        thread
    }

    /// Whether the frames go up to where Windows starts a thread.
    fn ends_at_the_start(frames: &[u64]) -> bool {
        frames.len() >= 3 && locate(*frames.last().unwrap() as usize).starts_with("ntdll.dll+")
    }

    #[test]
    fn another_threads_stack_unwinds_to_its_start() {
        let (tx, rx) = std::sync::mpsc::channel();
        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
        let parked = std::thread::spawn(move || {
            // SAFETY: plain query.
            tx.send(unsafe { GetCurrentThreadId() }).unwrap();
            stop_rx.recv().ok();
        });
        let id = rx.recv().unwrap();
        let thread = open(id);
        let (frames, _) = Reader::new().frames_of(thread);
        // Waiting in the kernel or on its way there, several frames down from
        // the thread start.
        assert!(ends_at_the_start(&frames), "{frames:x?}");
        assert!(start_of(thread) != 0);
        // SAFETY: opened above.
        unsafe { CloseHandle(thread) };
        dump_stacks();
        stop_tx.send(()).unwrap();
        parked.join().unwrap();
    }

    /// Times no `Duration` holds are left out instead of panicking the dump
    /// thread (`from_secs_f64` panicked on `inf`); the rest come in order.
    #[test]
    fn schedules_skip_times_out_of_range() {
        let secs = |list| {
            schedule(list)
                .iter()
                .map(|d| d.as_secs_f64())
                .collect::<Vec<_>>()
        };
        assert_eq!(secs("30, 5,x,-2,inf,NaN,1e20"), [0.0, 5.0, 30.0]);
        assert!(schedule("").is_empty());
    }

    /// A stress of its own (`--ignored`): threads that load and free a library without pause hold the lock the
    /// unwinder asks for again and again; each is stopped and read many times.
    #[test]
    #[ignore = "a stress run of some seconds"]
    fn threads_that_load_libraries_are_read_too() {
        use windows_sys::Win32::Foundation::FreeLibrary;
        use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;
        static STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let (tx, rx) = std::sync::mpsc::channel();
        let threads: Vec<_> = ["version.dll", "dbghelp.dll", "winmm.dll", "cabinet.dll"]
            .map(|name| {
                let tx = tx.clone();
                std::thread::spawn(move || {
                    // SAFETY: plain query.
                    tx.send(unsafe { GetCurrentThreadId() }).unwrap();
                    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
                    while !STOP.load(std::sync::atomic::Ordering::Relaxed) {
                        // SAFETY: a system library, freed as often as loaded.
                        unsafe { FreeLibrary(LoadLibraryW(wide.as_ptr())) };
                    }
                })
            })
            .into_iter()
            .collect();
        let mut reader = Reader::new();
        let handles: Vec<_> = (0..threads.len()).map(|_| open(rx.recv().unwrap())).collect();
        let start = std::time::Instant::now();
        let (mut reads, mut short, mut slow, mut time) = (0u32, 0u32, 0u32, std::time::Duration::ZERO);
        while start.elapsed().as_secs() < 5 {
            for &thread in &handles {
                let at = std::time::Instant::now();
                let (frames, _) = reader.frames_of(thread);
                let took = at.elapsed();
                reads += 1;
                short += u32::from(!ends_at_the_start(&frames));
                slow += u32::from(took.as_millis() > 500);
                time += took;
            }
        }
        eprintln!("{reads} reads, {short} short, {slow} let go, {:.1} us each", time.as_secs_f64() * 1e6 / f64::from(reads));
        STOP.store(true, std::sync::atomic::Ordering::Relaxed);
        for t in threads {
            t.join().unwrap();
        }
        assert!(reads > 100);
    }
}
