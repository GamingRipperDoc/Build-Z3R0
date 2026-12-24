//! XTaskQueue and XAsync: the runtime's callback queues and async-call
//! blocks, served as the task-queue provider's object from `QueryApiImpl`.
//!
//! As documented for the public API: a queue has a work port and a
//! completion port, each dispatched manually (the title calls dispatch),
//! on a thread pool, serialised on one thread, or immediately on the
//! submitting thread. A null queue handle means the process queue. An
//! async block's system area holds its status and result size, so both
//! stay readable after our state for the call is gone.
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use super::xgameruntime::{Guid, HRESULT, Interface, Methods, Object, S_OK, add_ref, missing};

/// The task-queue provider; it is also the interface id titles ask for.
pub const PROVIDER: Guid = Guid {
    data1: 0x073b_7dcb,
    data2: 0x1fcf,
    data3: 0x4030,
    data4: [0x94, 0xbe, 0xe3, 0xc9, 0xeb, 0x62, 0x34, 0x28],
};

pub const E_PENDING: HRESULT = 0x8000_000A_u32 as i32;
pub const E_ABORT: HRESULT = 0x8000_4004_u32 as i32;
pub const E_NOTIMPL: HRESULT = 0x8000_4001_u32 as i32;
pub const E_INVALIDARG: HRESULT = 0x8007_0057_u32 as i32;
pub const E_NOT_SUFFICIENT_BUFFER: HRESULT = 0x8007_007A_u32 as i32;
pub const E_ILLEGAL_METHOD_CALL: HRESULT = 0x8000_000E_u32 as i32;

const WORK: u32 = 0;
const COMPLETION: u32 = 1;
const INFINITE: u32 = u32::MAX;

type Callback = extern "system" fn(*mut c_void, bool);
type MonitorCallback = extern "system" fn(*mut c_void, *const Queue, u32);
type TerminatedCallback = extern "system" fn(*mut c_void);
type CompletionRoutine = extern "system" fn(*mut AsyncBlock);
type Provider = extern "system" fn(u32, *const ProviderData) -> HRESULT;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Manual,
    ThreadPool,
    Serialized,
    Immediate,
}

impl Mode {
    fn from_raw(mode: u32) -> Option<Mode> {
        [
            Mode::Manual,
            Mode::ThreadPool,
            Mode::Serialized,
            Mode::Immediate,
        ]
        .get(mode as usize)
        .copied()
    }
}

/// What a task runs.
#[derive(Clone, Copy)]
enum Run {
    Callback(Callback),
    /// A call's completion routine; the context is its block.
    Routine(CompletionRoutine),
    /// A call's scheduled work; the context is its block, this its id.
    Work(u64),
}

/// A title callback and its context (an address, so tasks can cross threads).
/// It owns nothing: one that never runs leaves nothing behind.
#[derive(Clone, Copy)]
struct Task {
    context: usize,
    run: Run,
    /// The queue it was submitted to, by [`Queue::id`]; queues share ports.
    queue: u64,
}

impl Task {
    fn new(context: *mut c_void, run: Run) -> Task {
        Task {
            context: context as usize,
            run,
            queue: 0,
        }
    }

    fn run(self, canceled: bool) {
        match self.run {
            Run::Callback(callback) => callback(self.context as *mut c_void, canceled),
            Run::Routine(routine) => routine(self.context as *mut AsyncBlock),
            Run::Work(id) => work(self.context as *mut AsyncBlock, id, canceled),
        }
    }
}

struct Port {
    mode: Mode,
    tasks: Mutex<VecDeque<Task>>,
    ready: Condvar,
}

impl Port {
    fn new(mode: Mode) -> Arc<Port> {
        let port = Arc::new(Port {
            mode,
            tasks: Mutex::default(),
            ready: Condvar::new(),
        });
        if mode == Mode::Serialized {
            // The worker ends once it holds the last reference (every queue
            // using the port is closed) and nothing is left to run.
            let worker = port.clone();
            std::thread::spawn(move || {
                loop {
                    match worker.take(1000, || false) {
                        Some(task) => task.run(false),
                        None if Arc::strong_count(&worker) == 1 => break,
                        None => {}
                    }
                }
            });
        }
        port
    }

    /// Whether it took the task: a queue that has `ended` leaves none here, as
    /// other queues may have the port too. Checked under the lock termination
    /// drains, so the task is refused here or canceled there.
    fn submit(&self, task: Task, ended: impl Fn() -> bool) -> bool {
        match self.mode {
            Mode::Immediate => task.run(false),
            Mode::ThreadPool if ended() => return false,
            Mode::ThreadPool => POOL.submit(task),
            Mode::Manual | Mode::Serialized => {
                let mut tasks = lock(&self.tasks);
                if ended() {
                    return false;
                }
                tasks.push_back(task);
                self.ready.notify_one();
            }
        }
        true
    }

    /// The next queued task, waiting up to `timeout_ms`; none once `ended`
    /// (checked whenever the port is woken), whatever other queues have here.
    fn take(&self, timeout_ms: u32, ended: impl Fn() -> bool) -> Option<Task> {
        let waiting = |t: &mut VecDeque<Task>| t.is_empty() && !ended();
        let tasks = lock(&self.tasks);
        let mut tasks = if timeout_ms == INFINITE {
            self.ready
                .wait_while(tasks, waiting)
                .unwrap_or_else(|e| e.into_inner())
        } else {
            let timeout = Duration::from_millis(timeout_ms.into());
            self.ready
                .wait_timeout_while(tasks, timeout, waiting)
                .unwrap_or_else(|e| e.into_inner())
                .0
        };
        if ended() { None } else { tasks.pop_front() }
    }
}

/// The thread pool behind thread-pool ports: idle workers are reused, and a
/// new one starts whenever more tasks wait than workers idle, so a callback
/// that blocks on another never starves it. Workers stay for reuse.
struct Pool {
    /// Queued tasks and the number of idle workers.
    state: Mutex<(VecDeque<Task>, usize)>,
    ready: Condvar,
}

static POOL: Pool = Pool {
    state: Mutex::new((VecDeque::new(), 0)),
    ready: Condvar::new(),
};

impl Pool {
    fn submit(&'static self, task: Task) {
        let mut state = lock(&self.state);
        state.0.push_back(task);
        if state.0.len() > state.1 {
            std::thread::spawn(move || self.work());
        } else {
            self.ready.notify_one();
        }
    }

    fn work(&self) {
        let mut state = lock(&self.state);
        loop {
            while state.0.is_empty() {
                state.1 += 1;
                state = self.ready.wait(state).unwrap_or_else(|e| e.into_inner());
                state.1 -= 1;
            }
            let task = state.0.pop_front();
            drop(state);
            if let Some(task) = task {
                task.run(false);
            }
            state = lock(&self.state);
        }
    }
}

/// A queue handle is `Arc::into_raw` of this; duplicating and closing a
/// handle add and drop a reference.
pub struct Queue {
    id: u64,
    ports: [Arc<Port>; 2],
    monitors: Mutex<Vec<(u64, usize, usize)>>,
    terminated: AtomicBool,
    /// Delayed callbacks still waiting out their delay, in submission
    /// order: terminating the queue cancels them with the queued ones.
    delayed: Mutex<BTreeMap<u64, Task>>,
}

impl Queue {
    fn new(ports: [Arc<Port>; 2]) -> Arc<Queue> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Arc::new(Queue {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            ports,
            monitors: Mutex::default(),
            terminated: AtomicBool::new(false),
            delayed: Mutex::default(),
        })
    }

    fn submit(self: &Arc<Self>, port: u32, delay_ms: u32, task: Task) -> HRESULT {
        static NEXT_DELAYED: AtomicU64 = AtomicU64::new(0);
        if port > COMPLETION {
            return E_INVALIDARG;
        }
        if self.terminated.load(Ordering::Acquire) {
            return E_ABORT;
        }
        let task = Task { queue: self.id, ..task };
        if delay_ms == 0 {
            return if self.deliver(port, task) { S_OK } else { E_ABORT };
        }
        let id = NEXT_DELAYED.fetch_add(1, Ordering::Relaxed);
        {
            // Checked again under the lock termination drains: the callback
            // is either canceled with the others or refused.
            let mut delayed = lock(&self.delayed);
            if self.terminated.load(Ordering::Acquire) {
                return E_ABORT;
            }
            delayed.insert(id, task);
        }
        let queue = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(delay_ms.into()));
            // Gone if the queue was terminated meanwhile, which canceled it.
            // Handed over under the lock termination drains last: a task the
            // port refuses stays here for it, canceled before the queue's end
            // is told.
            let mut delayed = lock(&queue.delayed);
            let Some(&task) = delayed.get(&id) else {
                return;
            };
            let to = &queue.ports[port as usize];
            let ended = || queue.terminated.load(Ordering::Acquire);
            if to.mode == Mode::Immediate {
                if ended() {
                    return;
                }
                // (It runs in here: not under the lock.)
                delayed.remove(&id);
                drop(delayed);
                task.run(false);
            } else if to.submit(task, ended) {
                delayed.remove(&id);
                drop(delayed);
            } else {
                return;
            }
            queue.tell_monitors(port);
        });
        S_OK
    }

    /// False, the task left alone, if the queue was terminated meanwhile.
    fn deliver(self: &Arc<Self>, port: u32, task: Task) -> bool {
        if !self.ports[port as usize].submit(task, || self.terminated.load(Ordering::Acquire)) {
            return false;
        }
        self.tell_monitors(port);
        true
    }

    fn tell_monitors(self: &Arc<Self>, port: u32) {
        // Copied out: a monitor may unregister itself.
        let monitors = lock(&self.monitors).clone();
        for (_, context, callback) in monitors {
            // SAFETY: stored from a `MonitorCallback` in `register_monitor`.
            let callback: MonitorCallback = unsafe { std::mem::transmute(callback) };
            callback(context as *mut c_void, Arc::as_ptr(self), port);
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The process queue: `None` until first used (then a thread-pool queue),
/// `Some(None)` once the title clears it.
static PROCESS_QUEUE: Mutex<Option<Option<Arc<Queue>>>> = Mutex::new(None);

fn process_queue() -> Option<Arc<Queue>> {
    lock(&PROCESS_QUEUE)
        .get_or_insert_with(|| {
            Some(Queue::new([
                Port::new(Mode::ThreadPool),
                Port::new(Mode::ThreadPool),
            ]))
        })
        .clone()
}

/// A new reference to the queue behind `handle` (null: the process queue).
fn queue(handle: *const Queue) -> Option<Arc<Queue>> {
    if handle.is_null() {
        return process_queue();
    }
    // SAFETY: a handle we returned, which the title has not closed.
    unsafe {
        Arc::increment_strong_count(handle);
        Some(Arc::from_raw(handle))
    }
}

pub fn XTaskQueueCreate(work: u32, completion: u32, out: *mut *const Queue) -> HRESULT {
    let (Some(work), Some(completion)) = (Mode::from_raw(work), Mode::from_raw(completion)) else {
        return E_INVALIDARG;
    };
    if out.is_null() {
        return E_INVALIDARG;
    }
    let queue = Queue::new([Port::new(work), Port::new(completion)]);
    // SAFETY: checked non-null; the title passes room for a handle.
    unsafe { out.write(Arc::into_raw(queue)) };
    S_OK
}

/// A port handle points at the port, which its queue keeps alive.
pub fn XTaskQueueGetPort(handle: *const Queue, port: u32, out: *mut *const c_void) -> HRESULT {
    let Some(queue) = queue(handle) else {
        return E_INVALIDARG;
    };
    if port > COMPLETION || out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: checked non-null.
    unsafe { out.write(Arc::as_ptr(&queue.ports[port as usize]).cast()) };
    S_OK
}

pub fn XTaskQueueCreateComposite(
    work: *const c_void,
    completion: *const c_void,
    out: *mut *const Queue,
) -> HRESULT {
    if work.is_null() || completion.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    let port = |p: *const c_void| {
        // SAFETY: a port handle from `XTaskQueueGetPort`, whose queue is open.
        unsafe {
            Arc::increment_strong_count(p.cast::<Port>());
            Arc::from_raw(p.cast::<Port>())
        }
    };
    let queue = Queue::new([port(work), port(completion)]);
    // SAFETY: checked non-null.
    unsafe { out.write(Arc::into_raw(queue)) };
    S_OK
}

pub fn XTaskQueueDuplicateHandle(handle: *const Queue, out: *mut *const Queue) -> HRESULT {
    match queue(handle) {
        Some(queue) if !out.is_null() => {
            // SAFETY: checked non-null.
            unsafe { out.write(Arc::into_raw(queue)) };
            S_OK
        }
        _ => E_INVALIDARG,
    }
}

pub fn XTaskQueueCloseHandle(handle: *const Queue) {
    if !handle.is_null() {
        // SAFETY: a handle we returned; this drops its reference.
        unsafe { Arc::decrement_strong_count(handle) };
    }
}

/// Runs one queued callback of a manual port; false if none came in time,
/// or none can come: the queue was terminated (which ends a wait under way,
/// as a dispatcher thread's loop expects).
pub fn XTaskQueueDispatch(handle: *const Queue, port: u32, timeout_ms: u32) -> bool {
    let Some(queue) = queue(handle) else {
        return false;
    };
    let Some(port) = queue.ports.get(port as usize) else {
        return false;
    };
    if port.mode != Mode::Manual {
        return false;
    }
    match port.take(timeout_ms, || queue.terminated.load(Ordering::Acquire)) {
        Some(task) => {
            task.run(false);
            true
        }
        None => false,
    }
}

pub fn XTaskQueueSubmitDelayedCallback(
    handle: *const Queue,
    port: u32,
    delay_ms: u32,
    context: *mut c_void,
    callback: Option<Callback>,
) -> HRESULT {
    match (queue(handle), callback) {
        (Some(queue), Some(callback)) => {
            queue.submit(port, delay_ms, Task::new(context, Run::Callback(callback)))
        }
        _ => E_INVALIDARG,
    }
}

/// Cancels what is still queued or waiting out a delay (callbacks see
/// `canceled`), refuses new work, then calls `callback`.
/// shortcut: a callback already running is not waited for, whatever `wait`
/// says, and `callback` may come before it returns (the console's comes after).
/// Count the ones running when a title is seen to free what they use here.
pub fn XTaskQueueTerminate(
    handle: *const Queue,
    _wait: bool,
    context: *mut c_void,
    callback: Option<TerminatedCallback>,
) -> HRESULT {
    let Some(queue) = queue(handle) else {
        return E_INVALIDARG;
    };
    queue.terminated.store(true, Ordering::Release);
    for port in &queue.ports {
        // Only this queue's: a composite queue shares its ports.
        let pending: VecDeque<Task> = {
            let mut tasks = lock(&port.tasks);
            let (ours, others) = std::mem::take(&mut *tasks).into_iter().partition(|t| t.queue == queue.id);
            *tasks = others;
            ours
        };
        // Dispatches waiting on this queue end: nothing more will come.
        // (Those of other queues on the port see theirs is open and wait
        // on.) After the lock above, so none misses both flag and wake.
        port.ready.notify_all();
        for task in pending {
            task.run(true);
        }
    }
    let delayed = std::mem::take(&mut *lock(&queue.delayed));
    for task in delayed.into_values() {
        task.run(true);
    }
    if let Some(callback) = callback {
        callback(context);
    }
    S_OK
}

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

pub fn XTaskQueueRegisterMonitor(
    handle: *const Queue,
    context: *mut c_void,
    callback: Option<MonitorCallback>,
    token: *mut u64,
) -> HRESULT {
    let (Some(queue), Some(callback)) = (queue(handle), callback) else {
        return E_INVALIDARG;
    };
    if token.is_null() {
        return E_INVALIDARG;
    }
    let id = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
    lock(&queue.monitors).push((id, context as usize, callback as usize));
    // SAFETY: checked non-null.
    unsafe { token.write(id) };
    S_OK
}

pub fn XTaskQueueUnregisterMonitor(handle: *const Queue, token: u64) {
    if let Some(queue) = queue(handle) {
        lock(&queue.monitors).retain(|m| m.0 != token);
    }
}

/// A new handle to the process queue, if there is one.
pub fn XTaskQueueGetCurrentProcessTaskQueue(out: *mut *const Queue) -> bool {
    let found = process_queue();
    if !out.is_null() {
        // SAFETY: checked non-null.
        unsafe { out.write(found.clone().map_or(std::ptr::null(), Arc::into_raw)) };
    }
    found.is_some()
}

pub fn XTaskQueueSetCurrentProcessTaskQueue(handle: *const Queue) {
    let new = if handle.is_null() {
        None
    } else {
        queue(handle)
    };
    *lock(&PROCESS_QUEUE) = Some(new);
}

/// An async block: what the title fills in, then the system area.
#[repr(C)]
pub struct AsyncBlock {
    pub queue: *const Queue,
    pub context: *mut c_void,
    pub callback: Option<CompletionRoutine>,
    /// Ours: [unused, status, result size, unused].
    pub internal: [usize; 4],
}

#[repr(C)]
pub struct ProviderData {
    pub block: *mut AsyncBlock,
    pub buffer_size: usize,
    pub buffer: *mut c_void,
    pub context: *mut c_void,
}

const OP_BEGIN: u32 = 0;
const OP_DO_WORK: u32 = 1;
const OP_GET_RESULT: u32 = 2;
const OP_CANCEL: u32 = 3;
const OP_CLEANUP: u32 = 4;

/// One call in flight, until its result is taken or it fails.
struct Call {
    /// Never used again, as a block's address is.
    id: u64,
    provider: Provider,
    context: usize,
    identity: usize,
    /// Held from the start: the title may close its handle meanwhile.
    queue: Option<Arc<Queue>>,
    /// The title's block.
    block: usize,
    /// The provider's, a copy: the title may free its own or begin another call
    /// on it once the status is out, with the provider still at work.
    own: usize,
    state: Mutex<State>,
    finished: Condvar,
}

#[derive(Default)]
struct State {
    /// The status is out.
    done: bool,
    /// The provider was asked to cancel.
    canceled: bool,
    /// No result is left to take: the provider's cleanup is due.
    over: bool,
    /// Operations the provider is in.
    inside: u32,
    /// We ended the call, not its provider.
    aborted: bool,
}

impl Call {
    fn own(&self) -> *mut AsyncBlock {
        self.own as *mut AsyncBlock
    }

    /// Has the provider do `op`, if the call is still open to it. Its cleanup
    /// comes after every other operation: once the call is over, the last one
    /// out has it done.
    fn ask(&self, op: u32, size: usize, buffer: *mut c_void) -> Option<HRESULT> {
        let mut state = lock(&self.state);
        if state.over || op == OP_CANCEL && (state.done || std::mem::replace(&mut state.canceled, true)) {
            return None;
        }
        state.inside += 1;
        drop(state);
        let hr = self.provider(op, size, buffer);
        let mut state = lock(&self.state);
        state.inside -= 1;
        self.clean_up(state);
        Some(hr)
    }

    /// The cleanup, if it is due and nobody is in the provider. Unlocked, as
    /// the provider may call back into us or wait for a waiter.
    fn clean_up(&self, state: MutexGuard<State>) {
        let due = state.over && state.inside == 0;
        drop(state);
        if due {
            self.provider(OP_CLEANUP, 0, std::ptr::null_mut());
        }
    }

    fn provider(&self, op: u32, size: usize, buffer: *mut c_void) -> HRESULT {
        let data = ProviderData {
            block: self.own(),
            buffer_size: size,
            buffer,
            context: self.context as *mut c_void,
        };
        (self.provider)(op, &data)
    }

    /// Takes the call out of `calls`, unless its block holds another by now.
    fn leave(&self, calls: &mut HashMap<usize, Arc<Call>>) {
        for at in [self.block, self.own] {
            if calls.get(&at).is_some_and(|call| call.id == self.id) {
                calls.remove(&at);
            }
        }
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        // shortcut: the block of a call we ended stays for good (56 bytes). A
        // thread of its provider's may still end the call by that address,
        // which must not be another's by then.
        if !lock(&self.state).aborted {
            // SAFETY: boxed in `begin_call`, and nobody has the call any more.
            drop(unsafe { Box::from_raw(self.own()) });
        }
    }
}

/// Calls by block address, the title's and the provider's.
static CALLS: LazyLock<Mutex<HashMap<usize, Arc<Call>>>> = LazyLock::new(Default::default);

fn call(block: *mut AsyncBlock) -> Option<Arc<Call>> {
    lock(&CALLS).get(&(block as usize)).cloned()
}

/// The call on `block` if there is one, with its status and result size: the
/// call's own, as the title's block may hold the next one's any moment.
fn look(block: *mut AsyncBlock) -> (Option<Arc<Call>>, HRESULT, usize) {
    let call = call(block);
    let from = call.as_ref().map_or(block, |call| call.own());
    let hr = status(from);
    (call, hr, words(from).1.load(Ordering::Acquire))
}

/// The block's status and result-size words.
fn words(block: *mut AsyncBlock) -> (&'static AtomicUsize, &'static AtomicUsize) {
    // SAFETY: a block outlives its call; its system area is ours.
    unsafe {
        let internal = std::ptr::addr_of_mut!((*block).internal).cast::<AtomicUsize>();
        (&*internal.add(1), &*internal.add(2))
    }
}

fn status(block: *mut AsyncBlock) -> HRESULT {
    words(block).0.load(Ordering::Acquire) as u32 as i32
}

/// Whether the block's system area is all zero, as in a block not yet used.
fn zeroed(block: *mut AsyncBlock) -> bool {
    // SAFETY: the title's block, whose system area is ours to read.
    unsafe { std::ptr::addr_of!((*block).internal).read_volatile() == [0; 4] }
}

/// Files a new call under both its blocks and ends the calls left behind there
/// (see [`begin_call`]; a freed title block may be where the provider's is now).
/// In that order, as their cleanup may begin a call too: it is refused then.
fn file(call: &Arc<Call>) {
    let left = {
        let mut calls = lock(&CALLS);
        [call.block, call.own].map(|at| calls.insert(at, call.clone()))
    };
    for left in left.into_iter().flatten() {
        release(&left);
    }
}

/// Ends a call whose result was taken or left behind.
fn release(call: &Call) {
    call.leave(&mut lock(&CALLS));
    let mut state = lock(&call.state);
    if !std::mem::replace(&mut state.over, true) {
        call.clean_up(state);
    }
}

pub fn XAsyncBegin(
    block: *mut AsyncBlock,
    context: *mut c_void,
    identity: *const c_void,
    _identity_name: *const u8,
    provider: Option<Provider>,
) -> HRESULT {
    let begun = provider.ok_or(E_INVALIDARG).and_then(|p| begin_call(block, context, identity, p));
    begun.map_or_else(|hr| hr, |_| S_OK)
}

/// [`XAsyncBegin`]; the call it began. Whoever ends it later must name it: by
/// then the block may hold another.
fn begin_call(
    block: *mut AsyncBlock,
    context: *mut c_void,
    identity: *const c_void,
    provider: Provider,
) -> Result<Arc<Call>, HRESULT> {
    if block.is_null() {
        return Err(E_INVALIDARG);
    }
    if let Some(left) = call(block) {
        // Calls are filed by block address, and one that succeeded stays
        // filed until its result is taken. A title that never takes it and
        // frees the block may get the same address for its next one, which
        // it zeroes as every new block must be; the block of a result left
        // behind never reads zero (it holds the result's size). So this is
        // a new block, and the call left behind ends below. A call in flight
        // keeps its address, and a block still holding a result is in use.
        let over = lock(&left.state).done;
        if !(over && zeroed(block)) {
            return Err(E_INVALIDARG);
        }
    }
    let (status, size) = words(block);
    status.store(E_PENDING as u32 as usize, Ordering::Release);
    size.store(0, Ordering::Release);
    // SAFETY: the caller's block, valid for the call.
    let mut own = unsafe { block.read() };
    let queue = queue(own.queue);
    own.queue = queue.as_ref().map_or(std::ptr::null(), Arc::as_ptr);
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let call = Arc::new(Call {
        id: NEXT.fetch_add(1, Ordering::Relaxed),
        provider,
        context: context as usize,
        identity: identity as usize,
        queue,
        block: block as usize,
        own: Box::into_raw(Box::new(own)) as usize,
        state: Mutex::default(),
        finished: Condvar::new(),
    });
    file(&call);
    // A failed begin fails the call, so the completion routine still runs.
    if let Some(hr) = call.ask(OP_BEGIN, 0, std::ptr::null_mut()).filter(|hr| *hr < 0) {
        complete_call(&call, hr, 0);
    }
    Ok(call)
}

/// Queues the provider's `DoWork` on the block's work port. The work
/// belongs to the call that scheduled it, and names it by id: when it runs,
/// that call may be over and the block may hold another. (Holding the call,
/// it would keep it, its queue and so itself for good if it never runs.)
pub fn XAsyncSchedule(block: *mut AsyncBlock, delay_ms: u32) -> HRESULT {
    if block.is_null() {
        return E_INVALIDARG;
    }
    let Some(call) = call(block) else {
        return E_INVALIDARG;
    };
    let Some(queue) = &call.queue else {
        return E_INVALIDARG;
    };
    queue.submit(WORK, delay_ms, Task::new(block.cast(), Run::Work(call.id)))
}

/// Has the provider do the work call `id` scheduled, if that call is still
/// the one on `block`.
fn work(block: *mut AsyncBlock, id: u64, canceled: bool) {
    let Some(call) = call(block).filter(|call| call.id == id) else {
        return;
    };
    if canceled {
        abort(&call);
    } else if let Some(hr) = call.ask(OP_DO_WORK, 0, std::ptr::null_mut()) {
        complete_call(&call, hr, 0);
    }
}

/// Records the result (the first one wins), wakes waiters and queues the
/// completion routine on the block's completion port.
pub fn XAsyncComplete(block: *mut AsyncBlock, result: HRESULT, required_size: usize) {
    if let Some(call) = call(block) {
        complete_call(&call, result, required_size);
    }
}

/// [`XAsyncComplete`] for `call`, which may be over; whether this ended it. Our
/// own completions name the call they belong to, not the block: if the
/// provider already completed it, the title may have begun another call on
/// the block, which a second complete by block would end.
fn complete_call(call: &Call, result: HRESULT, required_size: usize) -> bool {
    if result == E_PENDING {
        return false;
    }
    let mut state = lock(&call.state);
    if state.done {
        return false;
    }
    // Read before the provider cleans up, which may change its block.
    // SAFETY: the call's own block.
    let routine = unsafe { (*call.own()).callback };
    // With nothing to fetch the call is over. It leaves the calls in one step
    // with its status, or a waiter in between finds neither.
    state.over = result < 0 || required_size == 0;
    {
        let mut calls = lock(&CALLS);
        if state.over {
            call.leave(&mut calls);
        }
        // The title's last: with the status out it may free it or use it again.
        for block in [call.own, call.block] {
            let (status, size) = words(block as *mut AsyncBlock);
            size.store(required_size, Ordering::Release);
            status.store(result as u32 as usize, Ordering::Release);
        }
    }
    state.done = true;
    call.finished.notify_all();
    // The waiters are let go first, as the provider may wait for one.
    call.clean_up(state);
    if let Some(routine) = routine {
        let task = Task::new(call.block as *mut c_void, Run::Routine(routine));
        match &call.queue {
            Some(queue) if queue.submit(COMPLETION, 0, task) == S_OK => {}
            _ => task.run(true),
        }
    }
    true
}

/// Ends `call` for its provider, which may still be at work.
fn abort(call: &Call) {
    if complete_call(call, E_ABORT, 0) {
        lock(&call.state).aborted = true;
    }
}

pub fn XAsyncGetStatus(block: *mut AsyncBlock, wait: bool) -> HRESULT {
    if block.is_null() {
        return E_INVALIDARG;
    }
    if wait && let Some(call) = call(block) {
        let state = lock(&call.state);
        drop(call.finished.wait_while(state, |state| !state.done));
        return status(call.own());
    }
    status(block)
}

pub fn XAsyncGetResultSize(block: *mut AsyncBlock, out: *mut usize) -> HRESULT {
    if block.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    let (_, hr, size) = look(block);
    // Any nonnegative completion carries a result, not just S_OK: S_FALSE
    // is a success code too and a provider may return data with it.
    if hr >= 0 {
        // SAFETY: checked non-null.
        unsafe { out.write(size) };
    }
    hr
}

/// Asks the provider to cancel; the call fails with `E_ABORT` unless the
/// provider completed it first. A completed call is left alone.
pub fn XAsyncCancel(block: *mut AsyncBlock) {
    if let Some(call) = call(block)
        && call.ask(OP_CANCEL, 0, std::ptr::null_mut()).is_some()
    {
        abort(&call);
    }
}

/// Has the provider write the result into `buffer`, then ends the call.
pub fn XAsyncGetResult(
    block: *mut AsyncBlock,
    identity: *const c_void,
    buffer_size: usize,
    buffer: *mut c_void,
    used: *mut usize,
) -> HRESULT {
    if block.is_null() {
        return E_INVALIDARG;
    }
    let (call, hr, size) = look(block);
    if hr < 0 || size == 0 {
        if hr >= 0 && !used.is_null() {
            // SAFETY: checked non-null.
            unsafe { used.write(0) };
        }
        return hr;
    }
    let Some(call) = call else {
        return E_ILLEGAL_METHOD_CALL;
    };
    if call.identity != identity as usize {
        return E_INVALIDARG;
    }
    if buffer_size < size || buffer.is_null() {
        return E_NOT_SUFFICIENT_BUFFER;
    }
    let Some(hr) = call.ask(OP_GET_RESULT, buffer_size, buffer) else {
        return E_ILLEGAL_METHOD_CALL;
    };
    if !used.is_null() {
        // SAFETY: checked non-null.
        unsafe { used.write(size) };
    }
    release(&call);
    hr
}

/// Starts a call on `block` that is already over: it completes with `hr`
/// and no result data, through the block's completion port as usual.
pub fn finished(block: *mut AsyncBlock, identity: *const c_void, hr: HRESULT) -> HRESULT {
    finished_with(
        block,
        identity,
        if hr < 0 { Err(hr) } else { Ok(Vec::new()) },
    )
}

/// Like [`finished`], with the bytes `XAsyncGetResult` hands out for
/// `identity` (an error has none).
pub fn finished_with(
    block: *mut AsyncBlock,
    identity: *const c_void,
    result: Result<Vec<u8>, HRESULT>,
) -> HRESULT {
    type Data = Result<Vec<u8>, HRESULT>;
    extern "system" fn provider(op: u32, data: *const ProviderData) -> HRESULT {
        // SAFETY: the runtime passes valid provider data; the context is the
        // boxed result until cleanup frees it.
        let data = unsafe { &*data };
        let result = data.context.cast::<Data>();
        match op {
            // SAFETY: boxed in `finished_with`; nothing runs after cleanup.
            OP_CLEANUP => drop(unsafe { Box::from_raw(result) }),
            OP_BEGIN => {
                // SAFETY: as above. Copied out: completing may clean up.
                let (hr, len) = match unsafe { &*result } {
                    Ok(bytes) => (S_OK, bytes.len()),
                    Err(hr) => (*hr, 0),
                };
                XAsyncComplete(data.block, hr, len);
            }
            // SAFETY: as above; the runtime checked the buffer's size.
            OP_GET_RESULT => unsafe {
                if let Ok(bytes) = &*result {
                    data.buffer
                        .cast::<u8>()
                        .copy_from(bytes.as_ptr(), bytes.len());
                }
            },
            _ => {}
        }
        S_OK
    }
    let context = Box::into_raw(Box::new(result));
    let hr = XAsyncBegin(
        block,
        context.cast(),
        identity,
        std::ptr::null(),
        Some(provider),
    );
    if hr < 0 {
        // Refused before the call existed, so no cleanup will come.
        // SAFETY: still ours.
        drop(unsafe { Box::from_raw(context) });
    }
    hr
}

/// Like [`finished_with`], but the result comes from `work`, run on a
/// thread of ours; the call stays pending until it returns (a dialog, say).
pub fn pending_with(
    block: *mut AsyncBlock,
    identity: *const c_void,
    work: impl FnOnce() -> Result<Vec<u8>, HRESULT> + Send + 'static,
) -> HRESULT {
    /// The result, once the work is done.
    type Data = Mutex<Vec<u8>>;
    extern "system" fn provider(op: u32, data: *const ProviderData) -> HRESULT {
        // SAFETY: the runtime passes valid provider data; the context is the
        // shared state, a reference to it held until cleanup.
        let data = unsafe { &*data };
        let state = data.context.cast_const().cast::<Data>();
        match op {
            // SAFETY: shared in `pending_with`; nothing runs after cleanup.
            OP_CLEANUP => drop(unsafe { Arc::from_raw(state) }),
            // SAFETY: as above; the runtime checked the buffer's size.
            OP_GET_RESULT => unsafe {
                let bytes = lock(&*state);
                data.buffer.cast::<u8>().copy_from(bytes.as_ptr(), bytes.len());
            },
            _ => {}
        }
        S_OK
    }
    // The thread has a reference of its own: a canceled call is cleaned up
    // while the work still runs.
    let state: Arc<Data> = Arc::default();
    let context = Arc::into_raw(state.clone());
    match begin_call(block, context.cast_mut().cast(), identity, provider) {
        Ok(call) => {
            std::thread::spawn(move || {
                let (hr, len) = match work() {
                    Ok(bytes) => {
                        let len = bytes.len();
                        *lock(&state) = bytes;
                        (S_OK, len)
                    }
                    Err(hr) => (hr, 0),
                };
                complete_call(&call, hr, len);
            });
            S_OK
        }
        Err(hr) => {
            // SAFETY: refused before the call existed; still ours.
            drop(unsafe { Arc::from_raw(context) });
            hr
        }
    }
}

/// The result of a call begun with [`finished_with`] for `identity`, as a
/// `T` written through `out`.
pub fn result<T>(block: *mut AsyncBlock, identity: *const c_void, out: *mut T) -> HRESULT {
    XAsyncGetResult(
        block,
        identity,
        size_of::<T>(),
        out.cast(),
        std::ptr::null_mut(),
    )
}

/// The bytes of a value, for [`finished_with`].
pub fn bytes<T: Copy>(value: T) -> Vec<u8> {
    // SAFETY: a `Copy` value is plain data; padding bytes are never read.
    unsafe { std::slice::from_raw_parts((&raw const value).cast::<u8>(), size_of::<T>()) }.to_vec()
}

type Work = extern "system" fn(*mut AsyncBlock) -> HRESULT;

/// Runs `work` on the block's work port as an async call of its own; its
/// return value is the call's result.
pub fn XAsyncRun(block: *mut AsyncBlock, work: Option<Work>) -> HRESULT {
    extern "system" fn provider(op: u32, data: *const ProviderData) -> HRESULT {
        // SAFETY: the runtime passes valid provider data.
        let data = unsafe { &*data };
        match op {
            OP_BEGIN => XAsyncSchedule(data.block, 0),
            OP_DO_WORK => {
                // SAFETY: the context is the `Work` given to `XAsyncRun`.
                let work = unsafe { std::mem::transmute::<*mut c_void, Work>(data.context) };
                work(data.block)
            }
            _ => S_OK,
        }
    }
    let Some(work) = work else {
        return E_INVALIDARG;
    };
    let identity = XAsyncRun as *const c_void;
    XAsyncBegin(
        block,
        work as *mut c_void,
        identity,
        std::ptr::null(),
        Some(provider),
    )
}

// The object `QueryApiImpl` returns. Each method takes the object first,
// then the API's arguments; slot offsets as titles call them.

pub static OBJECT: Object = Object::new("task queue", &VTABLE);

/// Its interface id is the provider's.
pub const INTERFACES: &[Interface] = &[(PROVIDER, PROVIDER, &OBJECT)];

type This = *const Object;
extern "system" fn m_get_status(_: This, b: *mut AsyncBlock, wait: u8) -> HRESULT {
    XAsyncGetStatus(b, wait != 0)
}
extern "system" fn m_get_result_size(_: This, b: *mut AsyncBlock, out: *mut usize) -> HRESULT {
    XAsyncGetResultSize(b, out)
}
extern "system" fn m_cancel(_: This, b: *mut AsyncBlock) {
    XAsyncCancel(b)
}
extern "system" fn m_run(_: This, b: *mut AsyncBlock, work: Option<Work>) -> HRESULT {
    XAsyncRun(b, work)
}
extern "system" fn m_begin(
    _: This,
    b: *mut AsyncBlock,
    context: *mut c_void,
    identity: *const c_void,
    name: *const u8,
    provider: Option<Provider>,
) -> HRESULT {
    XAsyncBegin(b, context, identity, name, provider)
}
extern "system" fn m_schedule(_: This, b: *mut AsyncBlock, delay: u32) -> HRESULT {
    XAsyncSchedule(b, delay)
}
extern "system" fn m_complete(_: This, b: *mut AsyncBlock, hr: HRESULT, size: usize) {
    XAsyncComplete(b, hr, size)
}
extern "system" fn m_get_result(
    _: This,
    b: *mut AsyncBlock,
    identity: *const c_void,
    size: usize,
    buffer: *mut c_void,
    used: *mut usize,
) -> HRESULT {
    XAsyncGetResult(b, identity, size, buffer, used)
}
extern "system" fn m_create(
    _: This,
    work: u32,
    completion: u32,
    out: *mut *const Queue,
) -> HRESULT {
    XTaskQueueCreate(work, completion, out)
}
extern "system" fn m_create_composite(
    _: This,
    work: *const c_void,
    completion: *const c_void,
    out: *mut *const Queue,
) -> HRESULT {
    XTaskQueueCreateComposite(work, completion, out)
}
extern "system" fn m_get_port(
    _: This,
    q: *const Queue,
    port: u32,
    out: *mut *const c_void,
) -> HRESULT {
    XTaskQueueGetPort(q, port, out)
}
extern "system" fn m_duplicate(_: This, q: *const Queue, out: *mut *const Queue) -> HRESULT {
    XTaskQueueDuplicateHandle(q, out)
}
extern "system" fn m_dispatch(_: This, q: *const Queue, port: u32, timeout: u32) -> bool {
    XTaskQueueDispatch(q, port, timeout)
}
extern "system" fn m_close(_: This, q: *const Queue) {
    XTaskQueueCloseHandle(q)
}
extern "system" fn m_submit(
    _: This,
    q: *const Queue,
    port: u32,
    context: *mut c_void,
    callback: Option<Callback>,
) -> HRESULT {
    XTaskQueueSubmitDelayedCallback(q, port, 0, context, callback)
}
extern "system" fn m_submit_delayed(
    _: This,
    q: *const Queue,
    port: u32,
    delay: u32,
    context: *mut c_void,
    callback: Option<Callback>,
) -> HRESULT {
    XTaskQueueSubmitDelayedCallback(q, port, delay, context, callback)
}
extern "system" fn m_terminate(
    _: This,
    q: *const Queue,
    wait: u8,
    context: *mut c_void,
    callback: Option<TerminatedCallback>,
) -> HRESULT {
    XTaskQueueTerminate(q, wait != 0, context, callback)
}
extern "system" fn m_register_monitor(
    _: This,
    q: *const Queue,
    context: *mut c_void,
    callback: Option<MonitorCallback>,
    token: *mut u64,
) -> HRESULT {
    XTaskQueueRegisterMonitor(q, context, callback, token)
}
extern "system" fn m_unregister_monitor(_: This, q: *const Queue, token: u64) {
    XTaskQueueUnregisterMonitor(q, token)
}
extern "system" fn m_get_process_queue(_: This, out: *mut *const Queue) -> bool {
    XTaskQueueGetCurrentProcessTaskQueue(out)
}
extern "system" fn m_set_process_queue(_: This, q: *const Queue) {
    XTaskQueueSetCurrentProcessTaskQueue(q)
}
/// The runtime's debug check that the caller is not a time-critical thread,
/// which every runtime call in a title makes first.
extern "system" fn m_check_thread(_: This) {}

static VTABLE: Methods<31> = Methods([
    missing::<0> as *const (),         // 0x00 QueryInterface
    add_ref as *const (),              // 0x08 AddRef
    add_ref as *const (),              // 0x10 Release: the object is static
    m_get_status as *const (),         // 0x18
    m_get_result_size as *const (),    // 0x20
    m_cancel as *const (),             // 0x28
    m_run as *const (),                // 0x30
    m_begin as *const (),              // 0x38
    missing::<8> as *const (),         // 0x40
    m_schedule as *const (),           // 0x48
    m_complete as *const (),           // 0x50
    m_get_result as *const (),         // 0x58
    m_create as *const (),             // 0x60
    m_create_composite as *const (),   // 0x68
    m_get_port as *const (),           // 0x70
    m_duplicate as *const (),          // 0x78
    m_dispatch as *const (),           // 0x80
    m_close as *const (),              // 0x88
    m_submit as *const (),             // 0x90
    m_submit_delayed as *const (),     // 0x98
    missing::<20> as *const (),        // 0xa0 register a wait handle
    missing::<21> as *const (),        // 0xa8 unregister it
    m_terminate as *const (),          // 0xb0
    m_register_monitor as *const (),   // 0xb8
    m_unregister_monitor as *const (), // 0xc0
    m_get_process_queue as *const (),  // 0xc8
    m_set_process_queue as *const (),  // 0xd0
    missing::<27> as *const (),        // 0xd8 thread time-sensitivity
    missing::<28> as *const (),        // 0xe0
    m_check_thread as *const (),       // 0xe8
    missing::<30> as *const (),        // 0xf0
]);

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    fn slot<F: Copy>(offset: usize) -> F {
        crate::modules::xgameruntime::method(&OBJECT, offset)
    }

    static RAN: AtomicU32 = AtomicU32::new(0);
    extern "system" fn count(context: *mut c_void, canceled: bool) {
        RAN.fetch_add(
            if canceled { 100 } else { context as u32 },
            Ordering::SeqCst,
        );
    }

    #[test]
    fn manual_ports_run_callbacks_when_dispatched() {
        type Create = extern "system" fn(This, u32, u32, *mut *const Queue) -> HRESULT;
        type Submit = extern "system" fn(This, *const Queue, u32, *mut c_void, Callback) -> HRESULT;
        type Dispatch = extern "system" fn(This, *const Queue, u32, u32) -> bool;
        type Close = extern "system" fn(This, *const Queue);
        let this: This = &OBJECT;
        let mut q = std::ptr::null();
        assert_eq!(slot::<Create>(0x60)(this, 0, 0, &mut q), S_OK);
        assert_eq!(
            slot::<Submit>(0x90)(this, q, COMPLETION, 5 as *mut c_void, count),
            S_OK
        );
        assert_eq!(RAN.load(Ordering::SeqCst), 0, "manual: nothing runs yet");
        assert!(
            !slot::<Dispatch>(0x80)(this, q, WORK, 0),
            "work port is empty"
        );
        assert!(slot::<Dispatch>(0x80)(this, q, COMPLETION, 0));
        assert_eq!(RAN.load(Ordering::SeqCst), 5);
        assert!(!slot::<Dispatch>(0x80)(this, q, COMPLETION, 0));
        slot::<Close>(0x88)(this, q);
    }

    /// A provider that schedules its work and returns a u64 result.
    extern "system" fn provider(op: u32, data: *const ProviderData) -> HRESULT {
        // SAFETY: the runtime passes valid provider data.
        let data = unsafe { &*data };
        match op {
            OP_BEGIN => XAsyncSchedule(data.block, 0),
            OP_DO_WORK => {
                XAsyncComplete(data.block, S_OK, 8);
                S_OK
            }
            OP_GET_RESULT => {
                // SAFETY: at least 8 bytes, checked by the runtime.
                unsafe { data.buffer.cast::<u64>().write(data.context as u64) };
                S_OK
            }
            _ => S_OK,
        }
    }

    static COMPLETED: AtomicU32 = AtomicU32::new(0);
    extern "system" fn completed(_: *mut AsyncBlock) {
        COMPLETED.fetch_add(1, Ordering::SeqCst);
    }

    /// A title that never takes a call's result and frees its block: the
    /// next block allocated at that address (zeroed, as a new block must
    /// be) begins a call like any other.
    #[test]
    fn a_new_block_where_a_result_was_left_begins_a_call() {
        static CLEANED: AtomicU32 = AtomicU32::new(0);
        /// Completes at once with one byte to fetch; counts its cleanups.
        extern "system" fn left(op: u32, data: *const ProviderData) -> HRESULT {
            match op {
                // SAFETY: the runtime passes valid provider data.
                OP_BEGIN => XAsyncComplete(unsafe { (*data).block }, S_OK, 1),
                OP_CLEANUP => drop(CLEANED.fetch_add(1, Ordering::SeqCst)),
                _ => {}
            }
            S_OK
        }
        /// Never completes by itself.
        extern "system" fn idle(_: u32, _: *const ProviderData) -> HRESULT {
            S_OK
        }
        let fresh = || AsyncBlock {
            queue: std::ptr::null(),
            context: std::ptr::null_mut(),
            callback: None,
            internal: [0; 4],
        };
        let (none, identity) = (std::ptr::null_mut(), 0x1e as *const c_void);
        let begin = |block: &mut AsyncBlock, provider: Provider| {
            XAsyncBegin(block, none, identity, std::ptr::null(), Some(provider))
        };

        let mut block = fresh();
        assert_eq!(begin(&mut block, left), S_OK);
        assert_eq!(XAsyncGetStatus(&mut block, false), S_OK);
        // The block as the call left it is still that call's.
        assert_eq!(begin(&mut block, left), E_INVALIDARG);
        assert_eq!(CLEANED.load(Ordering::SeqCst), 0);

        // Freed with its result never taken, and a new block in its place.
        block = fresh();
        assert_eq!(finished_with(&mut block, identity, Ok(vec![9])), S_OK);
        assert_eq!(CLEANED.load(Ordering::SeqCst), 1, "the call left behind");
        let mut value = 0u8;
        assert_eq!(result(&mut block, identity, &mut value), S_OK);
        assert_eq!(value, 9);
        assert!(call(&mut block).is_none());

        // A call still in flight keeps its address, whatever the block holds.
        let mut block = fresh();
        assert_eq!(begin(&mut block, idle), S_OK);
        block = fresh();
        assert_eq!(begin(&mut block, left), E_INVALIDARG);
        XAsyncComplete(&mut block, E_ABORT, 0);
        assert!(call(&mut block).is_none());
    }

    fn idle_block() -> AsyncBlock {
        AsyncBlock {
            queue: std::ptr::null(),
            context: std::ptr::null_mut(),
            callback: None,
            internal: [0; 4],
        }
    }

    /// A wait that begins while a call without a result is ending.
    #[test]
    fn a_wait_during_the_cleanup_sees_the_status() {
        static SEEN: AtomicU32 = AtomicU32::new(1);
        extern "system" fn waited_on(op: u32, data: *const ProviderData) -> HRESULT {
            // SAFETY: the runtime passes valid provider data.
            let block = unsafe { (*data).context } as usize; // the title's block
            match op {
                OP_BEGIN => XAsyncComplete(block as *mut AsyncBlock, S_OK, 0),
                OP_CLEANUP => {
                    let wait = std::thread::spawn(move || XAsyncGetStatus(block as *mut AsyncBlock, true));
                    SEEN.store(wait.join().unwrap() as u32, Ordering::SeqCst);
                }
                _ => {}
            }
            S_OK
        }
        let mut block = idle_block();
        let at = &raw mut block;
        assert_eq!(begin(at, at.cast(), waited_on), S_OK);
        assert_eq!(SEEN.load(Ordering::SeqCst) as HRESULT, S_OK);
    }

    /// A wait begun before the call ended is let go before the provider cleans
    /// up, which may wait for the waiting thread.
    #[test]
    fn a_cleanup_may_wait_for_a_thread_that_waits_on_the_call() {
        type Waiter = (Mutex<std::sync::mpsc::Receiver<HRESULT>>, AtomicU32);
        extern "system" fn joins(op: u32, data: *const ProviderData) -> HRESULT {
            if op == OP_CLEANUP {
                // SAFETY: the runtime passes valid provider data; the context
                // is the `Waiter` below, which outlives the call.
                let (waiter, seen) = unsafe { &*(*data).context.cast::<Waiter>() };
                let hr = lock(waiter).recv_timeout(Duration::from_secs(2));
                seen.store(hr.map_or(2, |hr| hr as u32), Ordering::SeqCst);
            }
            S_OK
        }
        let (say, hear) = std::sync::mpsc::channel();
        let waiter: Waiter = (Mutex::new(hear), AtomicU32::new(1));
        let mut block = idle_block();
        let at = &raw mut block as usize;
        assert_eq!(begin(at as *mut AsyncBlock, (&raw const waiter).cast_mut().cast(), joins), S_OK);
        let held = call(at as *mut AsyncBlock).unwrap();
        let thread = std::thread::spawn(move || say.send(XAsyncGetStatus(at as *mut AsyncBlock, true)));
        // Ours, the two in `CALLS`, and the waiting thread's.
        while Arc::strong_count(&held) < 4 {
            std::thread::yield_now();
        }
        XAsyncComplete(at as *mut AsyncBlock, S_OK, 0);
        assert_eq!(waiter.1.load(Ordering::SeqCst) as HRESULT, S_OK);
        thread.join().unwrap().unwrap();
    }

    /// The title may close the queue once the call has begun, and use the block
    /// for its next one once the status is out: this one's routine still runs,
    /// and not the next's, and the provider cleans up with the block as it was,
    /// its queue open.
    #[test]
    fn a_call_ends_with_the_queue_and_the_routine_it_had() {
        static RUNS: AtomicU32 = AtomicU32::new(0);
        extern "system" fn ours(_: *mut AsyncBlock) {
            RUNS.fetch_add(1, Ordering::SeqCst);
        }
        extern "system" fn next(_: *mut AsyncBlock) {
            RUNS.fetch_add(100, Ordering::SeqCst);
        }
        type Seen = (std::sync::Weak<Queue>, AtomicBool, *mut AsyncBlock);
        extern "system" fn moves_on(op: u32, data: *const ProviderData) -> HRESULT {
            if op == OP_CLEANUP {
                // SAFETY: the runtime passes valid provider data; the context is
                // the `Seen` below, which outlives the call, as the block does.
                let (own, seen) = unsafe { (&mut *(*data).block, &*(*data).context.cast::<Seen>()) };
                // SAFETY: as above.
                let block = unsafe { &mut *seen.2 };
                block.queue = std::ptr::null();
                block.callback = Some(next);
                block.context = std::ptr::null_mut();
                let as_it_was = own.context as usize == 7 && own.queue == seen.0.as_ptr();
                let done = status(own) == S_OK;
                own.callback = Some(next);
                seen.1.store(as_it_was && done && seen.0.strong_count() > 0, Ordering::SeqCst);
            }
            S_OK
        }
        for callback in [Some(ours as CompletionRoutine), None] {
            let (mut a, mut b) = (std::ptr::null(), std::ptr::null());
            assert_eq!(XTaskQueueCreate(0, 0, &mut a), S_OK);
            // Another queue on its ports, to run what comes there.
            let mut ports = [std::ptr::null(); 2];
            for (i, port) in ports.iter_mut().enumerate() {
                assert_eq!(XTaskQueueGetPort(a, i as u32, port), S_OK);
            }
            assert_eq!(XTaskQueueCreateComposite(ports[0], ports[1], &mut b), S_OK);
            let mut block = AsyncBlock { queue: a, callback, context: 7 as *mut c_void, ..idle_block() };
            let at = &raw mut block;
            let seen: Seen = (Arc::downgrade(&queue(a).unwrap()), AtomicBool::new(false), at);
            assert_eq!(begin(at, (&raw const seen).cast_mut().cast(), moves_on), S_OK);
            XTaskQueueCloseHandle(a);
            assert!(seen.0.strong_count() > 0, "the call holds its queue");
            XAsyncComplete(at, S_OK, 0);
            assert!(seen.1.load(Ordering::SeqCst), "the queue is held, and the cleanup's block is a copy");
            assert_eq!(XTaskQueueDispatch(b, COMPLETION, 0), callback.is_some());
            assert_eq!(RUNS.load(Ordering::SeqCst), 1);
            XTaskQueueCloseHandle(b);
        }
    }

    /// What a [`held`] provider is told and tells: it stops inside the
    /// operation `stop` until `go` lets it, and notes what it is asked, the end
    /// of `stop` as 10 more.
    struct Held {
        stop: u32,
        inside: std::sync::mpsc::Sender<usize>,
        go: Mutex<std::sync::mpsc::Receiver<()>>,
        asked: Mutex<Vec<u32>>,
        /// On its way out of `stop` it completes the block it was given.
        completes: bool,
    }

    extern "system" fn held(op: u32, data: *const ProviderData) -> HRESULT {
        // SAFETY: the runtime passes valid provider data; the context is the
        // test's `Held`, which outlives the call.
        let (block, held) = unsafe { ((*data).block, &*(*data).context.cast::<Held>()) };
        lock(&held.asked).push(op);
        if op == held.stop {
            held.inside.send(block as usize).unwrap();
            let _ = lock(&held.go).recv_timeout(Duration::from_secs(5)); // an error: the test failed
            if held.completes {
                XAsyncComplete(block, S_OK, 0);
            }
            lock(&held.asked).push(10 + op);
        }
        if op == OP_DO_WORK { E_PENDING } else { S_OK }
    }

    /// Begins a call on `block` whose provider stops in `stop`, has it get there
    /// on a thread of its own, does `meanwhile` with the provider's block, then
    /// lets it go on. Returns what the provider was asked before that and in all.
    fn while_inside(
        block: *mut AsyncBlock,
        stop: u32,
        completes: bool,
        meanwhile: impl FnOnce(*mut AsyncBlock),
    ) -> (Vec<u32>, Vec<u32>) {
        let (inside, reached) = std::sync::mpsc::channel();
        let (go, wait) = std::sync::mpsc::channel();
        let context = Held { stop, inside, go: Mutex::new(wait), asked: Mutex::default(), completes };
        assert_eq!(begin(block, (&raw const context).cast_mut().cast(), held), S_OK);
        // SAFETY: the test's block.
        let queue = unsafe { (*block).queue };
        assert_eq!(XAsyncSchedule(block, 0), S_OK);
        let (at, queue) = (block as usize, queue as usize);
        let held_by = &context;
        let before = std::thread::scope(move |scope| {
            let go = go;
            scope.spawn(move || match stop {
                OP_DO_WORK => assert!(XTaskQueueDispatch(queue as *const Queue, WORK, 0)),
                _ => XAsyncCancel(at as *mut AsyncBlock),
            });
            let own = reached.recv_timeout(Duration::from_secs(10)).unwrap() as *mut AsyncBlock;
            meanwhile(own);
            let before = lock(&held_by.asked).clone();
            go.send(()).unwrap();
            before
        });
        let all = lock(&held_by.asked).clone();
        (before, all)
    }

    /// The provider's context lives until nobody is in the provider: a call that
    /// ends meanwhile is cleaned up by the last one out, once.
    #[test]
    fn the_cleanup_waits_for_whoever_is_in_the_provider() {
        let mut q = std::ptr::null();
        assert_eq!(XTaskQueueCreate(0, 3, &mut q), S_OK);
        let new = || AsyncBlock { queue: q, ..idle_block() };

        let mut block = new();
        let at = &raw mut block;
        let (before, all) = while_inside(at, OP_DO_WORK, false, |_| {
            XAsyncCancel(at);
            assert_eq!(XAsyncGetStatus(at, true), E_ABORT);
        });
        assert_eq!(before, [OP_BEGIN, OP_DO_WORK, OP_CANCEL]);
        assert_eq!(all, [OP_BEGIN, OP_DO_WORK, OP_CANCEL, 10 + OP_DO_WORK, OP_CLEANUP]);

        // Ended by the provider while a cancel is in it. The work it had queued
        // finds nothing to do.
        let mut block = new();
        let at = &raw mut block;
        let (before, all) = while_inside(at, OP_CANCEL, false, |own| {
            XAsyncComplete(own, S_OK, 0);
            assert_eq!(XAsyncGetStatus(at, true), S_OK);
            assert!(XTaskQueueDispatch(q, WORK, 0));
            XAsyncCancel(at);
        });
        assert_eq!(before, [OP_BEGIN, OP_CANCEL]);
        assert_eq!(all, [OP_BEGIN, OP_CANCEL, 10 + OP_CANCEL, OP_CLEANUP]);

        // A second cancel meanwhile is not passed on, and leaves the end of the
        // call to the first.
        let mut block = new();
        let at = &raw mut block;
        let (before, all) = while_inside(at, OP_CANCEL, false, |own| {
            XAsyncCancel(own);
            assert_eq!(XAsyncGetStatus(at, false), E_PENDING);
        });
        assert_eq!(before, [OP_BEGIN, OP_CANCEL]);
        assert_eq!(all, [OP_BEGIN, OP_CANCEL, 10 + OP_CANCEL, OP_CLEANUP]);
        assert_eq!(XAsyncGetStatus(at, true), E_ABORT);
        assert!(XTaskQueueDispatch(q, WORK, 0), "its work, which has nothing to do");

        // Its result taken while the work that ended it is still running.
        let mut block = new();
        let at = &raw mut block;
        let (before, all) = while_inside(at, OP_DO_WORK, false, |own| {
            XAsyncComplete(own, S_OK, 1);
            let mut byte = 0u8;
            assert_eq!(result(at, std::ptr::null(), &mut byte), S_OK);
        });
        assert_eq!(before, [OP_BEGIN, OP_DO_WORK, OP_GET_RESULT]);
        assert_eq!(all, [OP_BEGIN, OP_DO_WORK, OP_GET_RESULT, 10 + OP_DO_WORK, OP_CLEANUP]);
        XTaskQueueCloseHandle(q);
    }

    /// A canceled call's provider still at work completes the block it was
    /// given, not the title's next call on the same block.
    #[test]
    fn a_canceled_calls_provider_cannot_end_the_next_call() {
        let mut q = std::ptr::null();
        assert_eq!(XTaskQueueCreate(0, 3, &mut q), S_OK);
        let reuse = Reuse::default();
        let mut block = reused_block(q, &reuse);
        let at = &raw mut block;
        let mut own = at;
        while_inside(at, OP_DO_WORK, true, |given| {
            own = given;
            XAsyncCancel(at); // its routine begins the next call
            assert!(reuse.next_begun.load(Ordering::SeqCst));
        });
        assert_ne!(own, at);
        assert_eq!(XAsyncGetStatus(at, false), E_PENDING);
        XAsyncCancel(at);
        assert_eq!(XAsyncGetStatus(at, false), E_ABORT);
        XTaskQueueCloseHandle(q);
    }

    /// Nor any other call, however late it does (from a thread of its own, say)
    /// and whether the title or the end of its queue ended its call.
    #[test]
    fn a_provider_that_comes_too_late_ends_no_call() {
        /// Notes its block; never completes by itself.
        extern "system" fn notes(_: u32, data: *const ProviderData) -> HRESULT {
            // SAFETY: the runtime passes valid provider data; the context is the
            // test's note.
            unsafe { (*(*data).context.cast::<AtomicUsize>()).store((*data).block as usize, Ordering::SeqCst) };
            S_OK
        }
        for terminate in [false, true] {
            let mut late = Vec::new();
            for _ in 0..50 {
                let mut q = std::ptr::null();
                assert_eq!(XTaskQueueCreate(0, 0, &mut q), S_OK);
                let own = AtomicUsize::new(0);
                let mut block = AsyncBlock { queue: q, ..idle_block() };
                assert_eq!(begin(&mut block, (&raw const own).cast_mut().cast(), notes), S_OK);
                assert_eq!(XAsyncSchedule(&mut block, 0), S_OK);
                if terminate {
                    assert_eq!(XTaskQueueTerminate(q, true, std::ptr::null_mut(), None), S_OK);
                } else {
                    XAsyncCancel(&mut block);
                }
                assert_eq!(XAsyncGetStatus(&mut block, false), E_ABORT);
                XTaskQueueCloseHandle(q);
                late.push(own.into_inner());
            }
            let own = AtomicUsize::new(0);
            let mut others: Vec<_> = (0..500).map(|_| idle_block()).collect();
            for other in &mut others {
                assert_eq!(begin(other, (&raw const own).cast_mut().cast(), notes), S_OK);
            }
            for own in late {
                // By address, as a call of ours that took it would be found.
                assert!(call(own as *mut AsyncBlock).is_none(), "a late provider's address is another call's");
            }
            for other in &mut others {
                XAsyncCancel(other);
            }
        }
    }

    /// A payload that was there before the call's queued work ran can still be
    /// taken after it.
    #[test]
    fn a_result_waits_for_its_taker_whatever_runs_meanwhile() {
        let mut q = std::ptr::null();
        assert_eq!(XTaskQueueCreate(0, 3, &mut q), S_OK);
        let (inside, _reached) = std::sync::mpsc::channel();
        let (_go, wait) = std::sync::mpsc::channel();
        let never = u32::MAX;
        let context = Held { stop: never, inside, go: Mutex::new(wait), asked: Mutex::default(), completes: false };
        let mut block = AsyncBlock { queue: q, ..idle_block() };
        assert_eq!(begin(&mut block, (&raw const context).cast_mut().cast(), held), S_OK);
        assert_eq!(XAsyncSchedule(&mut block, 0), S_OK);
        XAsyncComplete(&mut block, S_OK, 1);
        assert!(XTaskQueueDispatch(q, WORK, 0));
        XAsyncCancel(&mut block);
        let mut byte = 0u8;
        assert_eq!(result(&mut block, std::ptr::null(), &mut byte), S_OK);
        assert_eq!(*lock(&context.asked), [OP_BEGIN, OP_DO_WORK, OP_GET_RESULT, OP_CLEANUP]);
        XTaskQueueCloseHandle(q);
    }

    /// Two threads that take one result are both in the provider: the first one
    /// out leaves the cleanup to the second.
    #[test]
    fn the_cleanup_waits_for_every_taker_of_a_result() {
        let (inside, reached) = std::sync::mpsc::channel();
        let (go, wait) = std::sync::mpsc::channel();
        let (out, taken) = std::sync::mpsc::channel();
        let context =
            Held { stop: OP_GET_RESULT, inside, go: Mutex::new(wait), asked: Mutex::default(), completes: false };
        let mut block = idle_block();
        assert_eq!(begin(&mut block, (&raw const context).cast_mut().cast(), held), S_OK);
        XAsyncComplete(&mut block, S_OK, 1);
        let (at, soon) = (&raw mut block as usize, Duration::from_secs(10));
        let asked = &context.asked;
        std::thread::scope(move |scope| {
            let go = go;
            for _ in 0..2 {
                let out = out.clone();
                scope.spawn(move || {
                    let hr = result(at as *mut AsyncBlock, std::ptr::null(), &mut 0u8);
                    let _ = out.send(hr);
                });
                reached.recv_timeout(soon).unwrap();
            }
            let both = [OP_BEGIN, OP_GET_RESULT, OP_GET_RESULT, 10 + OP_GET_RESULT, 10 + OP_GET_RESULT, OP_CLEANUP];
            let at = at as *mut AsyncBlock;
            for asked_by_then in [&both[..4], &both] {
                go.send(()).unwrap();
                assert_eq!(taken.recv_timeout(soon).unwrap(), S_OK);
                assert_eq!(*lock(asked), asked_by_then);
                // The first one out ended the call. The next one on the block
                // is not the second's to end.
                match call(at) {
                    None => assert_eq!(begin(at, std::ptr::null_mut(), ends_itself), S_OK),
                    Some(_) => XAsyncCancel(at),
                }
            }
            assert_eq!(XAsyncGetStatus(at, false), E_ABORT);
        });
    }

    /// A title's block freed with its result never taken, where the provider's
    /// block of the next call then is: the call left behind ends.
    #[test]
    fn a_result_left_where_a_providers_block_comes_is_cleaned_up() {
        static CLEANED: AtomicU32 = AtomicU32::new(0);
        extern "system" fn left(op: u32, _: *const ProviderData) -> HRESULT {
            CLEANED.fetch_add((op == OP_CLEANUP) as u32, Ordering::SeqCst);
            S_OK
        }
        let (mut old, mut new) = (idle_block(), idle_block());
        assert_eq!(begin(&mut old, std::ptr::null_mut(), left), S_OK);
        XAsyncComplete(&mut old, S_OK, 1);
        assert_eq!(begin(&mut new, std::ptr::null_mut(), ends_itself), S_OK);
        // The heap's part, played here: the old one is filed where the new one's
        // block has come, before that is filed.
        let (behind, next) = (call(&mut old).unwrap(), call(&mut new).unwrap());
        {
            let mut calls = lock(&CALLS);
            next.leave(&mut calls);
            calls.insert(next.own, behind);
        }
        file(&next);
        assert_eq!(CLEANED.load(Ordering::SeqCst), 1);
        for block in [next.block, next.own] {
            assert_eq!(call(block as *mut AsyncBlock).map(|call| call.id), Some(next.id));
        }
        assert_eq!(XAsyncGetStatus(&mut new, false), E_PENDING);
        XAsyncCancel(&mut new);
    }

    /// The cleanup of a result left behind tries to begin a call on the block:
    /// the title's, which it is making room for, has it already.
    #[test]
    fn a_cleanup_cannot_take_the_block_from_the_next_call() {
        static BEGUN: AtomicU32 = AtomicU32::new(0);
        extern "system" fn begins(op: u32, data: *const ProviderData) -> HRESULT {
            if op == OP_CLEANUP {
                // SAFETY: the runtime passes valid provider data; the context is
                // the title's block.
                let block = unsafe { (*data).context }.cast();
                BEGUN.store(begin(block, std::ptr::null_mut(), ends_itself) as u32, Ordering::SeqCst);
            }
            S_OK
        }
        let mut block = idle_block();
        let at = &raw mut block;
        assert_eq!(begin(at, at.cast(), begins), S_OK);
        XAsyncComplete(at, S_OK, 1);
        block = idle_block(); // a new one in its place
        assert_eq!(begin(&mut block, std::ptr::null_mut(), ends_itself), S_OK);
        assert_eq!(BEGUN.load(Ordering::SeqCst) as HRESULT, E_INVALIDARG);
        assert_eq!(XAsyncGetStatus(&mut block, false), E_PENDING);
        XAsyncCancel(&mut block);
        assert_eq!(XAsyncGetStatus(&mut block, false), E_ABORT);
    }

    /// A result's size is its call's, whatever the title's block holds by now.
    #[test]
    fn a_result_keeps_its_size() {
        extern "system" fn idle(_: u32, _: *const ProviderData) -> HRESULT {
            S_OK
        }
        let mut block = idle_block();
        assert_eq!(begin(&mut block, std::ptr::null_mut(), idle), S_OK);
        XAsyncComplete(&mut block, S_OK, 8);
        words(&mut block).1.store(1, Ordering::SeqCst);
        let mut size = 0;
        assert_eq!(XAsyncGetResultSize(&mut block, &mut size), S_OK);
        assert_eq!(size, 8);
        assert_eq!(result(&mut block, std::ptr::null(), &mut 0u8), E_NOT_SUFFICIENT_BUFFER);
        assert_eq!(result(&mut block, std::ptr::null(), &mut 0u64), S_OK);
    }

    /// The routine may begin the next call on the block before a waiter of this
    /// one has got to read its status.
    #[test]
    fn a_waiter_returns_the_status_of_its_own_call() {
        for _ in 0..300 {
            let mut q = std::ptr::null();
            assert_eq!(XTaskQueueCreate(0, 3, &mut q), S_OK);
            let reuse = Reuse::default();
            let mut block = reused_block(q, &reuse);
            let at = &raw mut block as usize;
            assert_eq!(begin(at as *mut AsyncBlock, std::ptr::null_mut(), ends_itself), S_OK);
            let held = call(at as *mut AsyncBlock).unwrap();
            let waiter = std::thread::spawn(move || XAsyncGetStatus(at as *mut AsyncBlock, true));
            // Ours, the two in `CALLS`, and the waiting thread's.
            while Arc::strong_count(&held) < 4 {
                std::thread::yield_now();
            }
            XAsyncComplete(at as *mut AsyncBlock, S_OK, 0);
            assert!(reuse.next_begun.load(Ordering::SeqCst));
            assert_eq!(waiter.join().unwrap(), S_OK);
            XAsyncCancel(at as *mut AsyncBlock);
            XTaskQueueCloseHandle(q);
        }
    }

    /// A call that is over before its provider's `BEGIN` has returned is cleaned
    /// up after that.
    #[test]
    fn a_call_that_ends_in_its_begin_is_cleaned_up_after_it() {
        extern "system" fn at_once(op: u32, data: *const ProviderData) -> HRESULT {
            // SAFETY: the runtime passes valid provider data; the context is the
            // list below.
            let (block, asked) = unsafe { ((*data).block, &*(*data).context.cast::<Mutex<Vec<u32>>>()) };
            lock(asked).push(op);
            if op == OP_BEGIN {
                XAsyncComplete(block, S_OK, 0);
                lock(asked).push(10);
            }
            S_OK
        }
        let asked = Mutex::new(Vec::<u32>::new());
        let mut block = idle_block();
        assert_eq!(begin(&mut block, (&raw const asked).cast_mut().cast(), at_once), S_OK);
        assert_eq!(*lock(&asked), [OP_BEGIN, 10, OP_CLEANUP]);
    }

    /// Work queued where nobody dispatches any more, of a call that is over,
    /// keeps neither the call nor its queue.
    #[test]
    fn work_that_never_runs_lets_go_of_its_queue() {
        extern "system" fn idle(_: u32, _: *const ProviderData) -> HRESULT {
            S_OK
        }
        extern "system" fn routine(_: *mut AsyncBlock) {}
        for delay_ms in [0, 1] {
            let mut handle = std::ptr::null();
            assert_eq!(XTaskQueueCreate(0, 0, &mut handle), S_OK);
            let left = Arc::downgrade(&queue(handle).unwrap());
            let mut block = AsyncBlock { queue: handle, callback: Some(routine), ..idle_block() };
            assert_eq!(begin(&mut block, std::ptr::null_mut(), idle), S_OK);
            assert_eq!(XAsyncSchedule(&mut block, delay_ms), S_OK);
            XTaskQueueCloseHandle(handle);
            XAsyncCancel(&mut block);
            assert_eq!(status(&mut block), E_ABORT);
            // (The delay's thread holds the queue until it has delivered.)
            let since = std::time::Instant::now();
            while left.strong_count() > 0 {
                assert!(since.elapsed().as_secs() < 10, "the queue is still held");
                std::thread::yield_now();
            }
        }
    }

    /// A canceled call's work (a dialog still open) ends after the title has
    /// begun another call on the block.
    #[test]
    fn work_that_outlives_its_canceled_call_leaves_the_next_alone() {
        extern "system" fn idle(_: u32, _: *const ProviderData) -> HRESULT {
            S_OK
        }
        /// Says when the thread lets go of its work's result.
        struct Ended(std::sync::mpsc::Sender<()>);
        impl Drop for Ended {
            fn drop(&mut self) {
                let _ = self.0.send(());
            }
        }
        for result in [Err(E_INVALIDARG), Ok(vec![7])] {
            let (close, closed) = std::sync::mpsc::channel::<()>();
            let (ended, end) = std::sync::mpsc::channel();
            let mut block = idle_block();
            let work = move || {
                thread_local!(static LAST: std::cell::RefCell<Option<Ended>> = const { std::cell::RefCell::new(None) });
                LAST.set(Some(Ended(ended)));
                closed.recv().unwrap();
                result
            };
            assert_eq!(pending_with(&mut block, 0x1f as *const c_void, work), S_OK);
            XAsyncCancel(&mut block);
            assert_eq!(XAsyncGetStatus(&mut block, true), E_ABORT);
            assert_eq!(begin(&mut block, std::ptr::null_mut(), idle), S_OK);
            close.send(()).unwrap();
            end.recv().unwrap(); // the thread is over
            assert_eq!(XAsyncGetStatus(&mut block, false), E_PENDING);
            XAsyncComplete(&mut block, E_ABORT, 0);
        }
    }

    /// Terminating a composite queue leaves the callbacks of the queue whose
    /// ports it uses, and ends its own.
    #[test]
    fn terminating_a_queue_keeps_the_callbacks_of_others_on_its_ports() {
        static RUNS: Mutex<Vec<(usize, bool)>> = Mutex::new(Vec::new());
        extern "system" fn note(context: *mut c_void, canceled: bool) {
            lock(&RUNS).push((context as usize, canceled));
        }
        let (mut a, mut b) = (std::ptr::null(), std::ptr::null());
        assert_eq!(XTaskQueueCreate(0, 0, &mut a), S_OK);
        let mut ports = [std::ptr::null(); 2];
        for (i, port) in ports.iter_mut().enumerate() {
            assert_eq!(XTaskQueueGetPort(a, i as u32, port), S_OK);
        }
        assert_eq!(XTaskQueueCreateComposite(ports[0], ports[1], &mut b), S_OK);
        for (queue, context) in [(a, 1), (b, 2), (a, 3)] {
            assert_eq!(XTaskQueueSubmitDelayedCallback(queue, WORK, 0, context as *mut c_void, Some(note)), S_OK);
        }
        assert_eq!(XTaskQueueTerminate(b, true, std::ptr::null_mut(), None), S_OK);
        assert_eq!(*lock(&RUNS), [(2, true)]);
        assert!(!XTaskQueueDispatch(b, WORK, 0), "over, whatever its port holds");
        while XTaskQueueDispatch(a, WORK, 0) {}
        assert_eq!(*lock(&RUNS), [(2, true), (1, false), (3, false)]);
        XTaskQueueCloseHandle(b);
        XTaskQueueCloseHandle(a);
    }

    /// A callback on its way to a port when its queue is terminated does not
    /// land there, where another queue on the port would run it: it is canceled,
    /// and before the title hears that the queue has ended.
    #[test]
    fn a_terminated_queue_leaves_nothing_on_its_ports() {
        static HEARD: Mutex<Vec<&str>> = Mutex::new(Vec::new());
        extern "system" fn note(_: *mut c_void, canceled: bool) {
            lock(&HEARD).push(if canceled { "canceled" } else { "run" });
        }
        extern "system" fn ended(_: *mut c_void) {
            lock(&HEARD).push("ended");
        }
        let mut handle = std::ptr::null();
        assert_eq!(XTaskQueueCreate(0, 0, &mut handle), S_OK);
        let queue = queue(handle).unwrap();
        let tasks = lock(&queue.ports[WORK as usize].tasks);
        assert_eq!(XTaskQueueSubmitDelayedCallback(handle, WORK, 1, std::ptr::null_mut(), Some(note)), S_OK);
        let since = std::time::Instant::now();
        let until = |there: &dyn Fn() -> bool| {
            while !there() {
                assert!(since.elapsed().as_secs() < 10, "it never came to that");
                std::thread::yield_now();
            }
        };
        // Its delay is over, and it waits for the port above.
        until(&|| matches!(queue.delayed.try_lock(), Err(std::sync::TryLockError::WouldBlock)));
        let at = handle as usize;
        let end = std::thread::spawn(move || {
            XTaskQueueTerminate(at as *const Queue, true, std::ptr::null_mut(), Some(ended))
        });
        until(&|| queue.terminated.load(Ordering::Acquire));
        drop(tasks);
        assert_eq!(end.join().unwrap(), S_OK);
        assert_eq!(*lock(&HEARD), ["canceled", "ended"]);
        assert!(lock(&queue.ports[WORK as usize].tasks).is_empty());
        XTaskQueueCloseHandle(handle);
    }

    #[test]
    fn async_calls_complete_and_return_results() {
        let mut q = std::ptr::null();
        // Work on a thread pool, completion dispatched by hand.
        assert_eq!(XTaskQueueCreate(1, 0, &mut q), S_OK);
        let mut block = AsyncBlock {
            queue: q,
            context: std::ptr::null_mut(),
            callback: Some(completed),
            internal: [0; 4],
        };
        let identity = 0x1d as *const c_void;
        assert_eq!(
            XAsyncBegin(
                &mut block,
                42 as *mut c_void,
                identity,
                std::ptr::null(),
                Some(provider)
            ),
            S_OK
        );
        assert_eq!(XAsyncGetStatus(&mut block, true), S_OK);
        let mut size = 0;
        assert_eq!(XAsyncGetResultSize(&mut block, &mut size), S_OK);
        assert_eq!(size, 8);
        assert_eq!(COMPLETED.load(Ordering::SeqCst), 0, "completion is manual");
        assert!(XTaskQueueDispatch(q, COMPLETION, INFINITE));
        assert_eq!(COMPLETED.load(Ordering::SeqCst), 1);

        let mut value = 0u64;
        let mut small = 0u32;
        let out = (&mut small as *mut u32).cast();
        assert_eq!(
            XAsyncGetResult(&mut block, identity, 4, out, std::ptr::null_mut()),
            E_NOT_SUFFICIENT_BUFFER
        );
        let out = (&mut value as *mut u64).cast();
        let mut used = 0;
        assert_eq!(
            XAsyncGetResult(&mut block, identity, 8, out, &mut used),
            S_OK
        );
        assert_eq!((value, used), (42, 8));
        assert!(call(&mut block).is_none(), "the call ends with its result");
        XTaskQueueCloseHandle(q);
    }

    /// What a test sees of a block that a title reuses: its completion
    /// routine begins the next call on the same block.
    #[derive(Default)]
    struct Reuse {
        completions: AtomicU32,
        next_begun: AtomicBool,
        next_worked: AtomicBool,
    }

    /// A block whose completion routine is [`begin_next`].
    fn reused_block(queue: *const Queue, reuse: &Reuse) -> AsyncBlock {
        AsyncBlock {
            queue,
            context: std::ptr::from_ref(reuse).cast_mut().cast(),
            callback: Some(begin_next),
            internal: [0; 4],
        }
    }

    /// Begins a call without an identity.
    fn begin(block: *mut AsyncBlock, context: *mut c_void, provider: Provider) -> HRESULT {
        let none = std::ptr::null();
        XAsyncBegin(block, context, none, none.cast(), Some(provider))
    }

    /// Begins the next call on the block the first time a call completes,
    /// as a title that keeps one block for repeated calls does.
    extern "system" fn begin_next(block: *mut AsyncBlock) {
        // SAFETY: the block is from `reused_block`, its `Reuse` still alive.
        let context = unsafe { (*block).context };
        // SAFETY: as above.
        let reuse = unsafe { &*context.cast::<Reuse>() };
        if reuse.completions.fetch_add(1, Ordering::SeqCst) == 0 {
            let hr = begin(block, context, next_call);
            reuse.next_begun.store(hr == S_OK, Ordering::SeqCst);
        }
    }

    /// The next call's provider: it never ends on its own, and notes being
    /// asked to work.
    extern "system" fn next_call(op: u32, data: *const ProviderData) -> HRESULT {
        // SAFETY: the runtime passes valid provider data; its context is
        // the test's `Reuse`.
        let reuse = unsafe { &*(*data).context.cast::<Reuse>() };
        if op == OP_DO_WORK {
            reuse.next_worked.store(true, Ordering::SeqCst);
            return E_PENDING;
        }
        S_OK
    }

    /// A provider that ends its call itself, in `DoWork` and on cancel, then
    /// returns `S_OK`, as providers do.
    extern "system" fn ends_itself(op: u32, data: *const ProviderData) -> HRESULT {
        // SAFETY: the runtime passes valid provider data.
        let block = unsafe { (*data).block };
        match op {
            OP_DO_WORK => XAsyncComplete(block, S_OK, 0),
            OP_CANCEL => XAsyncComplete(block, E_ABORT, 0),
            _ => {}
        }
        S_OK
    }

    #[test]
    fn a_finished_calls_work_result_leaves_the_next_call_alone() {
        let mut q = std::ptr::null();
        // Work dispatched by hand; completion routines run where the call
        // completes, inside the provider's `DoWork`.
        assert_eq!(XTaskQueueCreate(0, 3, &mut q), S_OK);
        let reuse = Reuse::default();
        let mut block = reused_block(q, &reuse);
        assert_eq!(begin(&mut block, std::ptr::null_mut(), ends_itself), S_OK);
        assert_eq!(XAsyncSchedule(&mut block, 0), S_OK);
        assert!(XTaskQueueDispatch(q, WORK, 0));
        assert!(reuse.next_begun.load(Ordering::SeqCst));
        assert_eq!(XAsyncGetStatus(&mut block, false), E_PENDING);
        assert_eq!(reuse.completions.load(Ordering::SeqCst), 1);

        XAsyncCancel(&mut block);
        assert_eq!(XAsyncGetStatus(&mut block, false), E_ABORT);
        XTaskQueueCloseHandle(q);
    }

    #[test]
    fn a_canceled_call_leaves_the_next_call_alone() {
        let mut q = std::ptr::null();
        assert_eq!(XTaskQueueCreate(0, 3, &mut q), S_OK);
        let reuse = Reuse::default();
        let mut block = reused_block(q, &reuse);
        assert_eq!(begin(&mut block, std::ptr::null_mut(), ends_itself), S_OK);
        assert_eq!(XAsyncSchedule(&mut block, 0), S_OK);
        // The provider ends the call on cancel, before its work has run.
        XAsyncCancel(&mut block);
        assert!(reuse.next_begun.load(Ordering::SeqCst));
        assert_eq!(XAsyncGetStatus(&mut block, false), E_PENDING);
        // The canceled call's work is still queued; it runs nothing now.
        assert!(XTaskQueueDispatch(q, WORK, 0));
        assert!(!reuse.next_worked.load(Ordering::SeqCst));
        assert_eq!(XAsyncGetStatus(&mut block, false), E_PENDING);
        assert_eq!(reuse.completions.load(Ordering::SeqCst), 1);

        XAsyncCancel(&mut block);
        assert_eq!(XAsyncGetStatus(&mut block, false), E_ABORT);
        XTaskQueueCloseHandle(q);
    }

    #[test]
    fn a_nonnegative_completion_still_returns_its_payload() {
        const S_FALSE: HRESULT = 1;
        extern "system" fn provider(op: u32, data: *const ProviderData) -> HRESULT {
            // SAFETY: the runtime passes valid provider data.
            let data = unsafe { &*data };
            match op {
                OP_BEGIN => XAsyncSchedule(data.block, 0),
                OP_DO_WORK => {
                    XAsyncComplete(data.block, S_FALSE, 8);
                    S_OK
                }
                OP_GET_RESULT => {
                    // SAFETY: the caller checked eight bytes.
                    unsafe { data.buffer.cast::<u64>().write(0x1234) };
                    S_OK
                }
                _ => S_OK,
            }
        }
        let mut q = std::ptr::null();
        assert_eq!(XTaskQueueCreate(0, 0, &mut q), S_OK);
        let mut block = AsyncBlock {
            queue: q,
            context: std::ptr::null_mut(),
            callback: None,
            internal: [0; 4],
        };
        let identity = 0x77 as *const c_void;
        assert_eq!(
            XAsyncBegin(&mut block, std::ptr::null_mut(), identity, std::ptr::null(), Some(provider)),
            S_OK
        );
        assert!(XTaskQueueDispatch(q, WORK, 0));
        assert_eq!(XAsyncGetStatus(&mut block, false), S_FALSE);
        let mut size = 0;
        assert_eq!(XAsyncGetResultSize(&mut block, &mut size), S_FALSE);
        assert_eq!(size, 8);
        let mut value = 0u64;
        let mut used = 0;
        assert_eq!(
            XAsyncGetResult(&mut block, identity, 8, (&mut value as *mut u64).cast(), &mut used),
            S_OK
        );
        assert_eq!((value, used), (0x1234, 8));
        assert!(call(&raw mut block).is_none(), "the call ends with its result");
        XTaskQueueCloseHandle(q);
    }

    #[test]
    fn canceling_a_completed_call_leaves_it_alone() {
        static CANCELS: AtomicU32 = AtomicU32::new(0);
        extern "system" fn provider(op: u32, data: *const ProviderData) -> HRESULT {
            // SAFETY: the runtime passes valid provider data.
            let data = unsafe { &*data };
            match op {
                OP_BEGIN => {
                    XAsyncComplete(data.block, S_OK, 1);
                    S_OK
                }
                OP_CANCEL => {
                    CANCELS.fetch_add(1, Ordering::SeqCst);
                    S_OK
                }
                OP_GET_RESULT => {
                    // SAFETY: the runtime checked one byte.
                    unsafe { data.buffer.cast::<u8>().write(0x5a) };
                    S_OK
                }
                _ => S_OK,
            }
        }
        let mut q = std::ptr::null();
        assert_eq!(XTaskQueueCreate(0, 0, &mut q), S_OK);
        let mut block = AsyncBlock {
            queue: q,
            context: std::ptr::null_mut(),
            callback: None,
            internal: [0; 4],
        };
        let identity = 0x78 as *const c_void;
        assert_eq!(
            XAsyncBegin(
                &mut block,
                std::ptr::null_mut(),
                identity,
                std::ptr::null(),
                Some(provider),
            ),
            S_OK
        );
        assert_eq!(XAsyncGetStatus(&mut block, false), S_OK);
        XAsyncCancel(&mut block);
        assert_eq!(CANCELS.load(Ordering::SeqCst), 0);
        assert_eq!(XAsyncGetStatus(&mut block, false), S_OK);
        let mut byte = 0u8;
        let mut used = 0;
        assert_eq!(
            XAsyncGetResult(
                &mut block,
                identity,
                1,
                (&mut byte as *mut u8).cast(),
                &mut used,
            ),
            S_OK
        );
        assert_eq!((byte, used), (0x5a, 1));
        XTaskQueueCloseHandle(q);
    }

    #[test]
    fn run_returns_the_work_result() {
        extern "system" fn work(_: *mut AsyncBlock) -> HRESULT {
            E_ABORT
        }
        let mut block = AsyncBlock {
            queue: std::ptr::null(),
            context: std::ptr::null_mut(),
            callback: None,
            internal: [0; 4],
        };
        assert_eq!(
            slot::<extern "system" fn(This, *mut AsyncBlock, Option<Work>) -> HRESULT>(0x30)(
                &OBJECT,
                &mut block,
                Some(work)
            ),
            S_OK
        );
        assert_eq!(XAsyncGetStatus(&mut block, true), E_ABORT);
    }

    #[test]
    fn pool_callbacks_may_wait_for_each_other() {
        static SECOND: AtomicBool = AtomicBool::new(false);
        static FIRST: AtomicBool = AtomicBool::new(false);
        extern "system" fn waits(_: *mut c_void, _: bool) {
            let start = std::time::Instant::now();
            while !SECOND.load(Ordering::SeqCst) && start.elapsed().as_secs() < 5 {
                std::thread::yield_now();
            }
            FIRST.store(SECOND.load(Ordering::SeqCst), Ordering::SeqCst);
        }
        extern "system" fn releases(_: *mut c_void, _: bool) {
            SECOND.store(true, Ordering::SeqCst);
        }
        let mut q = std::ptr::null();
        assert_eq!(XTaskQueueCreate(1, 1, &mut q), S_OK);
        let none = std::ptr::null_mut();
        assert_eq!(
            XTaskQueueSubmitDelayedCallback(q, WORK, 0, none, Some(waits)),
            S_OK
        );
        assert_eq!(
            XTaskQueueSubmitDelayedCallback(q, WORK, 0, none, Some(releases)),
            S_OK
        );
        let start = std::time::Instant::now();
        while !FIRST.load(Ordering::SeqCst) && start.elapsed().as_secs() < 10 {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(FIRST.load(Ordering::SeqCst));
        XTaskQueueCloseHandle(q);
    }

    /// A dispatcher thread's loop, `while (XTaskQueueDispatch(queue, port,
    /// INFINITE));`, ends when its queue is terminated: nothing can be
    /// submitted to it any more, so nothing else would ever wake it.
    #[test]
    fn terminate_ends_a_waiting_dispatch() {
        static RAN: AtomicU32 = AtomicU32::new(0);
        extern "system" fn ran(_: *mut c_void, _: bool) {
            RAN.fetch_add(1, Ordering::SeqCst);
        }
        /// Dispatches `queue`'s work until a dispatch returns false, then
        /// says so.
        fn dispatcher(queue: *const Queue) -> std::sync::mpsc::Receiver<()> {
            let (done, ended) = std::sync::mpsc::channel();
            let queue = queue as usize;
            std::thread::spawn(move || {
                while XTaskQueueDispatch(queue as *const Queue, WORK, INFINITE) {}
                let _ = done.send(());
            });
            ended
        }
        let run_one = |queue, total| {
            let none = std::ptr::null_mut();
            assert_eq!(
                XTaskQueueSubmitDelayedCallback(queue, WORK, 0, none, Some(ran)),
                S_OK
            );
            for _ in 0..500 {
                if RAN.load(Ordering::SeqCst) == total {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("callback {total} did not run");
        };
        let (long, short) = (Duration::from_secs(5), Duration::from_millis(200));
        let none = std::ptr::null_mut();

        // Two queues on the same manual ports.
        let (mut a, mut b) = (std::ptr::null(), std::ptr::null());
        assert_eq!(XTaskQueueCreate(0, 0, &mut a), S_OK);
        let (mut work, mut completion) = (std::ptr::null(), std::ptr::null());
        assert_eq!(XTaskQueueGetPort(a, WORK, &mut work), S_OK);
        assert_eq!(XTaskQueueGetPort(a, COMPLETION, &mut completion), S_OK);
        assert_eq!(XTaskQueueCreateComposite(work, completion, &mut b), S_OK);

        let ended = dispatcher(a);
        run_one(a, 1);
        // The other queue's end is not this one's: the wait goes on and
        // still runs what comes in.
        assert_eq!(XTaskQueueTerminate(b, false, none, None), S_OK);
        assert!(
            ended.recv_timeout(short).is_err(),
            "ended with another queue"
        );
        run_one(a, 2);
        // Its own queue's end is.
        assert_eq!(XTaskQueueTerminate(a, false, none, None), S_OK);
        assert!(
            ended.recv_timeout(long).is_ok(),
            "still waiting on a terminated queue"
        );
        // And a dispatch that starts after the end returns at once.
        assert!(!XTaskQueueDispatch(a, WORK, INFINITE));
        XTaskQueueCloseHandle(a);
        XTaskQueueCloseHandle(b);
    }

    #[test]
    fn terminate_cancels_what_is_queued() {
        static TERMINATED: AtomicBool = AtomicBool::new(false);
        extern "system" fn terminated(_: *mut c_void) {
            TERMINATED.store(true, Ordering::SeqCst);
        }
        extern "system" fn note(context: *mut c_void, canceled: bool) {
            // SAFETY: the test passes a pointer to its flag.
            unsafe { *context.cast::<bool>() = canceled };
        }
        let mut q = std::ptr::null();
        assert_eq!(XTaskQueueCreate(0, 0, &mut q), S_OK);
        let mut canceled = false;
        let flag = (&mut canceled as *mut bool).cast();
        assert_eq!(
            XTaskQueueSubmitDelayedCallback(q, WORK, 0, flag, Some(note)),
            S_OK
        );
        assert_eq!(
            XTaskQueueTerminate(q, true, std::ptr::null_mut(), Some(terminated)),
            S_OK
        );
        assert!(canceled && TERMINATED.load(Ordering::SeqCst));
        assert_eq!(
            XTaskQueueSubmitDelayedCallback(q, WORK, 0, flag, Some(note)),
            E_ABORT
        );
        XTaskQueueCloseHandle(q);
    }

    #[test]
    fn terminate_cancels_delayed_callbacks() {
        static EVENTS: Mutex<Vec<&str>> = Mutex::new(Vec::new());
        extern "system" fn delayed(_: *mut c_void, canceled: bool) {
            lock(&EVENTS).push(if canceled { "canceled" } else { "ran" });
        }
        extern "system" fn terminated(_: *mut c_void) {
            lock(&EVENTS).push("terminated");
        }
        let mut q = std::ptr::null();
        assert_eq!(XTaskQueueCreate(1, 1, &mut q), S_OK);
        let none = std::ptr::null_mut();
        let hr = XTaskQueueSubmitDelayedCallback(q, WORK, 50, none, Some(delayed));
        assert_eq!(hr, S_OK);
        assert_eq!(XTaskQueueTerminate(q, true, none, Some(terminated)), S_OK);
        assert_eq!(*lock(&EVENTS), ["canceled", "terminated"]);
        // Its delay passes without it running.
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(*lock(&EVENTS), ["canceled", "terminated"]);
        XTaskQueueCloseHandle(q);
    }
}
