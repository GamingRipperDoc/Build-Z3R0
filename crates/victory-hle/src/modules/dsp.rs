//! The console's audio DSP (`chad.dll`): streams that convolve blocks of
//! float samples with an impulse response (reverb), or run other block
//! transforms, on a coprocessor.
//!
//! A title connects once with a memory block for the DSP, activates
//! streams, and submits one command per block (gains, an input and an
//! output buffer). Activation hands back a status block whose second word is
//! the ticket of the last completed command and whose fourth is its result;
//! the title checks it one block later and treats a late command as an
//! overrun. Commands complete when submitted here.
//!
//! Mono convolutions of 1024-frame blocks, the only kind the title has been
//! seen to use, are computed here ([`convolve`]): reverb, and the speakers in
//! the world (TVs, phone calls), whose sound goes through the DSP alone.
//! `VICTORY_DSP_CONVOLVE=0` turns that off.
// shortcut: stereo and 512-frame convolutions and the other block transforms
// are not computed; their outputs are zeros, or their input with
// `VICTORY_DSP_DRY` ([`Dry`]).
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::ffi::c_void;
use std::sync::Mutex;

use super::xasync::E_INVALIDARG;
use super::xgameruntime::{HRESULT, S_OK};
use crate::{HleModule, hle_export};

mod convolve;

const E_POINTER: HRESULT = 0x8000_4003_u32 as i32;
const E_OUTOFMEMORY: HRESULT = 0x8007_000E_u32 as i32;

const CONVOLUTION: u32 = 1;
/// Option bits that need a stereo stream, and one convolution refuses.
const STEREO_OPTIONS: u32 = 2 | 8;
const NOT_FOR_CONVOLUTION: u32 = 4;

/// The blocks a computed convolution takes: 1024 mono frames.
const CONVOLVED_FRAMES: usize = 0x400;

/// Whether mono convolutions are computed (`VICTORY_DSP_CONVOLVE=0`: not).
fn convolve_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_DSP_CONVOLVE").is_none_or(|v| v != "0"))
}

/// What the computed convolutions are scaled by: `VICTORY_DSP_GAIN`, else 2.
/// The hardware's own scaling is not known. With the textbook 1/2048 of the
/// inverse FFT, TVs and phone calls sounded quiet next to the rest of the
/// mix; twice that sounded right by ear (upstream, 27 November).
const GAIN: f32 = 2.0;

fn gain() -> f32 {
    static SET: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *SET.get_or_init(|| parse_gain(std::env::var("VICTORY_DSP_GAIN").ok().as_deref()))
}

/// A finite number, else [`GAIN`].
fn parse_gain(value: Option<&str>) -> f32 {
    value
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|g| g.is_finite())
        .unwrap_or(GAIN)
}

/// The most floats a response may hold on a connection whose longest
/// response is `ir_seconds` (at 48 kHz): a block of 2048 per 1024 samples,
/// plus the window before the first, one for rounding and the schedule block.
fn ir_limit(ir_seconds: u32) -> usize {
    (ir_seconds as usize * 48_000 / CONVOLVED_FRAMES + 3) * 2 * CONVOLVED_FRAMES
}

pub struct Dsp {
    max_streams: u32,
    /// The longest response the title said it would give, in seconds.
    ir_seconds: u32,
    active: Mutex<u32>,
}

/// What activation describes.
#[repr(C, packed)]
pub struct StreamDesc {
    kind: u32,
    options: u32,
    frames: u32,
    channels: u32,
    ir_floats: u32,
    ir: *const f32,
}

/// The status block a stream's owner polls.
#[repr(C)]
pub struct Status {
    submitted: u32,
    completed: u32,
    reserved: u32,
    result: HRESULT,
}

pub struct Stream {
    dsp: *mut Dsp,
    /// What it does: 1 a convolution, else another block transform.
    kind: u32,
    frames: u32,
    channels: u32,
    status: Box<Status>,
    /// Set for a stream whose convolution is computed.
    convolver: Option<convolve::Convolver>,
}

/// What a submitted block's output is where its transform is not computed
/// (see [`convolve`] for those that are): silence, or (`VICTORY_DSP_DRY`)
/// its input unchanged, as an impulse response of one would give.
///
/// 2026-12-03, an in-world session: voices heard over a radio or a phone were
/// silent while the rest of the sound played. A voice coloured that way is
/// the stream's own output (an insert), not a send beside a dry one as
/// reverb is, so silence loses the voice; passed through, it is heard,
/// without its colouring. Those streams are mono 1024-frame convolutions,
/// computed since; this switch reaches only the streams that are not.
/// `VICTORY_DSP_DRY=1`: every stream; `=conv`: convolutions only (reverb
/// sends then come back doubled, louder); unset or `0`: silence.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Dry {
    Silence,
    Convolutions,
    All,
}

impl Dry {
    fn from_switch(value: Option<&str>) -> Dry {
        match value.map(str::trim) {
            Some("1") => Dry::All,
            Some("conv") => Dry::Convolutions,
            _ => Dry::Silence,
        }
    }

    fn passes(self, kind: u32) -> bool {
        match self {
            Dry::Silence => false,
            Dry::Convolutions => kind == CONVOLUTION,
            Dry::All => true,
        }
    }
}

fn dry() -> Dry {
    static DRY: std::sync::OnceLock<Dry> = std::sync::OnceLock::new();
    *DRY.get_or_init(|| {
        let dry = Dry::from_switch(std::env::var("VICTORY_DSP_DRY").ok().as_deref());
        if dry != Dry::Silence {
            tracing::info!(
                ?dry,
                "audio DSP outputs not computed pass their input through (VICTORY_DSP_DRY)"
            );
        }
        dry
    })
}

/// The kinds of stream the title has activated (kind, options, frames,
/// channels): each is logged once, so a release build's log says which the
/// title uses, and when.
static SEEN: Mutex<Vec<(u32, u32, u32, u32)>> = Mutex::new(Vec::new());

/// One block of work.
#[repr(C)]
pub struct Command {
    gains: [f32; 2],
    input: *const f32,
    output: *mut f32,
    reserved: u64,
}

pub extern "system" fn XDspConnectWithMaximumStreamLimit(
    base: *mut c_void,
    base_length: u32,
    ir_seconds: u32,
    max_streams: u32,
    max_channels: u32,
    out: *mut *mut Dsp,
) -> HRESULT {
    if base.is_null()
        || !(0x1_0000..=0x1F40_0000).contains(&base_length)
        || ir_seconds > 0x80
        || max_streams > 0x100
        || max_channels > 2
    {
        return E_INVALIDARG;
    }
    if out.is_null() {
        return E_POINTER;
    }
    tracing::info!(
        base_length,
        ir_seconds,
        max_streams,
        max_channels,
        "audio DSP connected"
    );
    let dsp = Box::new(Dsp {
        max_streams,
        ir_seconds,
        active: Mutex::new(0),
    });
    // SAFETY: checked non-null.
    unsafe { out.write(Box::into_raw(dsp)) };
    S_OK
}

pub extern "system" fn XDspDisconnect(dsp: *mut Dsp) -> HRESULT {
    if dsp.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: made by `XDspConnectWithMaximumStreamLimit`; disconnected
    // once, after its streams.
    drop(unsafe { Box::from_raw(dsp) });
    S_OK
}

fn valid(desc: &StreamDesc) -> bool {
    let (kind, options, frames, channels) = (desc.kind, desc.options, desc.frames, desc.channels);
    let shape = if kind == CONVOLUTION {
        (1..=2).contains(&channels)
            && matches!(frames, 0x200 | 0x400)
            && options & NOT_FOR_CONVOLUTION == 0
    } else {
        channels == 1 && matches!(frames, 0x200 | 0x400 | 0x800)
    };
    shape && (options & STEREO_OPTIONS == 0 || channels == 2)
}

/// The convolver a stream gets: a mono 1024-frame convolution whose response
/// is in the known layout and within the connection's limit. `Err` when
/// there is no memory for it.
fn convolver(
    dsp: &Dsp,
    desc: &StreamDesc,
) -> Result<Option<convolve::Convolver>, std::collections::TryReserveError> {
    let (kind, frames, channels, ir, ir_floats) = (
        desc.kind,
        desc.frames,
        desc.channels,
        desc.ir,
        desc.ir_floats,
    );
    if !convolve_on()
        || kind != CONVOLUTION
        || channels != 1
        || frames as usize != CONVOLVED_FRAMES
        || ir.is_null()
    {
        return Ok(None);
    }
    let made = if ir_floats as usize <= ir_limit(dsp.ir_seconds) {
        // SAFETY: the title's description says the response holds this many floats.
        convolve::Convolver::new(unsafe { std::slice::from_raw_parts(ir, ir_floats as usize) })?
    } else {
        None
    };
    if made.is_none() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            tracing::warn!(
                ir_floats,
                ir_seconds = dsp.ir_seconds,
                "audio DSP: a mono convolution's response is not in the known layout or is \
                 over the connection's limit; its output is not computed"
            );
        });
    }
    Ok(made)
}

pub extern "system" fn XDspActivate(
    dsp: *mut Dsp,
    desc: *const StreamDesc,
    status: *mut *const Status,
    stream: *mut *mut Stream,
) -> HRESULT {
    if status.is_null() || stream.is_null() {
        return E_POINTER;
    }
    if dsp.is_null() || desc.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: checked non-null; the title passes its description.
    let desc = unsafe { &*desc };
    if !valid(desc) {
        return E_INVALIDARG;
    }
    // SAFETY: a connection from `XDspConnectWithMaximumStreamLimit`.
    let connection = unsafe { &*dsp };
    // The stream's place first, before its response is read.
    {
        let mut active = connection.active.lock().unwrap_or_else(|e| e.into_inner());
        if *active >= connection.max_streams {
            return E_OUTOFMEMORY;
        }
        *active += 1;
    }
    let Ok(convolver) = convolver(connection, desc) else {
        *connection.active.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        return E_OUTOFMEMORY;
    };
    let computed = convolver.is_some();
    // (Copied out: the description is packed.)
    let (kind, options, frames, channels, ir_floats) = (
        desc.kind,
        desc.options,
        desc.frames,
        desc.channels,
        desc.ir_floats,
    );
    tracing::debug!(
        kind,
        options,
        frames,
        channels,
        ir_floats,
        computed,
        "audio DSP stream activated"
    );
    {
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        if !seen.contains(&(kind, options, frames, channels)) {
            seen.push((kind, options, frames, channels));
            tracing::info!(
                kind,
                options,
                frames,
                channels,
                ir_floats,
                computed,
                dry = !computed && dry().passes(kind),
                "audio DSP: a new kind of stream activated"
            );
        }
    }
    let new = Box::new(Stream {
        dsp,
        kind,
        frames,
        channels,
        status: Box::new(Status {
            submitted: 0,
            completed: 0,
            reserved: 0,
            result: S_OK,
        }),
        convolver,
    });
    // SAFETY: checked non-null.
    unsafe {
        status.write(&*new.status);
        stream.write(Box::into_raw(new));
    }
    S_OK
}

pub extern "system" fn XDspDeactivate(stream: *mut Stream) -> HRESULT {
    if stream.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: made by `XDspActivate`; deactivated once.
    let stream = unsafe { Box::from_raw(stream) };
    // SAFETY: the connection outlives its streams.
    let dsp = unsafe { &*stream.dsp };
    *dsp.active.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
    S_OK
}

/// Completes the command at once: its output block is the convolution where
/// it is computed, else silence, or its input with `VICTORY_DSP_DRY`
/// ([`Dry`]).
pub extern "system" fn XDspSubmitCommand(
    stream: *mut Stream,
    command: *const Command,
    ticket: *mut u32,
) -> HRESULT {
    if stream.is_null() || command.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: a stream from `XDspActivate`, the title's command.
    let (stream, command) = unsafe { (&mut *stream, &*command) };
    if let Some(convolver) = stream.convolver.as_mut() {
        // Blocks of our own on both sides: the title may give one buffer for
        // input and output, or overlapping ones, or an output not yet
        // written. A missing input is silence and a missing output is
        // thrown away, so that every command moves the stream on one block.
        let mut input = [0f32; CONVOLVED_FRAMES];
        if !command.input.is_null() {
            // SAFETY: the title's input buffer holds one block of the stream
            // (mono, 1024 frames); ours is another.
            unsafe {
                std::ptr::copy_nonoverlapping(command.input, input.as_mut_ptr(), CONVOLVED_FRAMES);
            }
        }
        let mut output = [0f32; CONVOLVED_FRAMES];
        convolver.process(&input, &mut output, command.gains[0] * gain());
        if !command.output.is_null() {
            // SAFETY: the title's output buffer holds one block of the stream.
            unsafe {
                std::ptr::copy_nonoverlapping(output.as_ptr(), command.output, CONVOLVED_FRAMES);
            }
        }
    } else if !command.output.is_null() {
        let samples = (stream.frames * stream.channels) as usize;
        let pass = dry().passes(stream.kind) && !command.input.is_null();
        if !pass {
            // SAFETY: the title's output buffer holds one block of the stream.
            unsafe { std::ptr::write_bytes(command.output, 0, samples) };
        } else if command.input != command.output.cast_const() {
            // SAFETY: the title's input and output buffers each hold one block
            // of the stream (`copy` allows them to overlap).
            unsafe { std::ptr::copy(command.input, command.output, samples) };
        }
        // (Passed through in place: the block is its own input already.)
    }
    // The status block is read by title code on other threads: reached
    // through a raw pointer only, and `completed` published last with release
    // ordering, so a thread that sees the ticket (with an acquiring read, as
    // every load on x86-64 is) sees the output block too. `result` stays the
    // S_OK it was made with: every command here succeeds, and rewriting it
    // would race a reader of the ticket before.
    let status: *mut Status = &raw mut *stream.status;
    // SAFETY: the stream's own status block, alive with the stream; only this
    // function writes it, the title only reads it.
    let next = unsafe {
        let next = (&raw const (*status).submitted)
            .read_volatile()
            .wrapping_add(1);
        (&raw mut (*status).submitted).write_volatile(next);
        std::sync::atomic::AtomicU32::from_ptr(&raw mut (*status).completed)
            .store(next, std::sync::atomic::Ordering::Release);
        next
    };
    if !ticket.is_null() {
        // SAFETY: optional out parameter.
        unsafe { ticket.write(next) };
    }
    S_OK
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "dsp",
        dlls: &["chad.dll"],
        exports: vec![
            hle_export!(XDspConnectWithMaximumStreamLimit),
            hle_export!(XDspDisconnect),
            hle_export!(XDspActivate),
            hle_export!(XDspDeactivate),
            hle_export!(XDspSubmitCommand),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn convolution_stream_as_the_title_drives_it() {
        let mut base = vec![0u8; 0x10_0000];
        let mut dsp = std::ptr::null_mut();
        assert_eq!(
            XDspConnectWithMaximumStreamLimit(
                base.as_mut_ptr().cast(),
                0x10_0000,
                24,
                0x80,
                1,
                &mut dsp
            ),
            S_OK
        );
        let ir = vec![0f32; 0x800];
        // Stereo convolution with option 2, as the title asks for.
        let desc = StreamDesc {
            kind: CONVOLUTION,
            options: 2,
            frames: 0x400,
            channels: 2,
            ir_floats: 0x800,
            ir: ir.as_ptr(),
        };
        let (mut status, mut stream) = (std::ptr::null(), std::ptr::null_mut());
        assert_eq!(XDspActivate(dsp, &desc, &mut status, &mut stream), S_OK);
        let mut output = vec![1f32; 0x800];
        let input = vec![0.5f32; 0x800];
        let command = Command {
            gains: [1.0, 1.0],
            input: input.as_ptr(),
            output: output.as_mut_ptr(),
            reserved: 0,
        };
        let mut ticket = 0;
        assert_eq!(XDspSubmitCommand(stream, &command, &mut ticket), S_OK);
        // SAFETY: the stream's status block.
        let (completed, result) = unsafe { ((*status).completed, (*status).result) };
        assert_eq!((completed, result), (ticket, S_OK));
        assert!(output.iter().all(|&s| s == 0.0));
        assert_eq!(XDspDeactivate(stream), S_OK);

        // Mono streams refuse stereo options; transforms are mono only.
        let bad = StreamDesc {
            channels: 1,
            ..desc
        };
        assert_eq!(
            XDspActivate(dsp, &bad, &mut status, &mut stream),
            E_INVALIDARG
        );
        let transform = StreamDesc {
            kind: 2,
            options: 0,
            channels: 1,
            ir_floats: 0,
            ir: std::ptr::null(),
            ..desc
        };
        assert_eq!(
            XDspActivate(dsp, &transform, &mut status, &mut stream),
            S_OK
        );
        assert_eq!(XDspDeactivate(stream), S_OK);
        assert_eq!(XDspDisconnect(dsp), S_OK);
    }

    #[test]
    fn dry_passes_the_kinds_its_switch_names() {
        assert_eq!(Dry::from_switch(None), Dry::Silence);
        assert_eq!(Dry::from_switch(Some("0")), Dry::Silence);
        assert_eq!(Dry::from_switch(Some(" 1 ")), Dry::All);
        assert_eq!(Dry::from_switch(Some("conv")), Dry::Convolutions);
        assert!(!Dry::Silence.passes(CONVOLUTION));
        assert!(Dry::Convolutions.passes(CONVOLUTION) && !Dry::Convolutions.passes(2));
        assert!(Dry::All.passes(CONVOLUTION) && Dry::All.passes(2));
    }

    #[test]
    fn a_gain_switch_must_be_a_finite_number() {
        assert_eq!(parse_gain(None), GAIN);
        assert_eq!(parse_gain(Some(" 3.5 ")), 3.5);
        assert_eq!(parse_gain(Some("0")), 0.0);
        assert_eq!(parse_gain(Some("NaN")), GAIN);
        assert_eq!(parse_gain(Some("inf")), GAIN);
        assert_eq!(parse_gain(Some("loud")), GAIN);
    }

    /// A connection of `max_streams`, its longest response `ir_seconds`; the
    /// memory block is returned to outlive it.
    fn connect(ir_seconds: u32, max_streams: u32) -> (Vec<u8>, *mut Dsp) {
        let mut base = vec![0u8; 0x10_0000];
        let mut dsp = std::ptr::null_mut();
        assert_eq!(
            XDspConnectWithMaximumStreamLimit(
                base.as_mut_ptr().cast(),
                0x10_0000,
                ir_seconds,
                max_streams,
                1,
                &mut dsp
            ),
            S_OK
        );
        (base, dsp)
    }

    /// A mono 1024-frame convolution with the response `ir` (hardware layout).
    fn mono(dsp: *mut Dsp, ir: &[f32]) -> (*const Status, *mut Stream) {
        let desc = StreamDesc {
            kind: CONVOLUTION,
            options: 0,
            frames: 0x400,
            channels: 1,
            ir_floats: ir.len() as u32,
            ir: ir.as_ptr(),
        };
        let (mut status, mut stream) = (std::ptr::null(), std::ptr::null_mut());
        assert_eq!(XDspActivate(dsp, &desc, &mut status, &mut stream), S_OK);
        (status, stream)
    }

    /// Submits one block; its ticket.
    fn submit(stream: *mut Stream, input: *const f32, output: *mut f32) -> u32 {
        let command = Command {
            gains: [1.0, 1.0],
            input,
            output,
            reserved: 0,
        };
        let mut ticket = 0;
        assert_eq!(XDspSubmitCommand(stream, &command, &mut ticket), S_OK);
        ticket
    }

    /// The reported silence: a voice through a mono convolution came back as
    /// zeros. With `VICTORY_DSP_CONVOLVE=0` (as before) this fails on its
    /// first non-zero sample.
    #[test]
    fn a_mono_convolution_is_computed() {
        let (_base, dsp) = connect(24, 0x80);
        // A response of one sample, 0.5, two samples late.
        let ir = convolve::layout(&[0.0, 0.0, 0.5]);
        let (status, stream) = mono(dsp, &ir);
        let input: Vec<f32> = (0..0x400).map(|i| (i % 7) as f32 / 7.0).collect();
        let mut output = vec![0f32; 0x400];
        let ticket = submit(stream, input.as_ptr(), output.as_mut_ptr());
        // SAFETY: the stream's status block.
        assert_eq!(unsafe { (*status).completed }, ticket);
        // A sample that cannot be zero: input 3 (3/7) times 0.5 times the gain.
        let want = input[3] * 0.5 * gain();
        assert!(want != 0.0, "VICTORY_DSP_GAIN is 0");
        assert!(
            output[5] != 0.0,
            "sample 5 is silent: {} vs {want}",
            output[5]
        );
        assert!(
            (output[5] - want).abs() < 1e-4,
            "sample 5: {} vs {want}",
            output[5]
        );
        for n in 2..0x400 {
            let want = input[n - 2] * 0.5 * gain();
            assert!(
                (output[n] - want).abs() < 1e-4,
                "sample {n}: {} vs {want}",
                output[n]
            );
        }
        assert_eq!(XDspDeactivate(stream), S_OK);
        assert_eq!(XDspDisconnect(dsp), S_OK);
    }

    /// One buffer for input and output gives what two separate ones give.
    #[test]
    fn a_convolution_in_place_matches_separate_buffers() {
        let (_base, dsp) = connect(24, 0x80);
        let ir = convolve::layout(&[0.25, 0.0, -0.5, 1.0]);
        let (_, apart) = mono(dsp, &ir);
        let (_, in_place) = mono(dsp, &ir);
        let input: Vec<f32> = (0..0x400)
            .map(|i| ((i * 13 % 29) as f32 - 14.0) / 20.0)
            .collect();
        let mut output = vec![0f32; 0x400];
        let mut block = input.clone();
        for _ in 0..3 {
            submit(apart, input.as_ptr(), output.as_mut_ptr());
            block.copy_from_slice(&input);
            submit(in_place, block.as_ptr(), block.as_mut_ptr());
            assert_eq!(block, output);
        }
        assert!(output.iter().any(|&s| s != 0.0));
        assert_eq!(XDspDeactivate(apart), S_OK);
        assert_eq!(XDspDeactivate(in_place), S_OK);
        assert_eq!(XDspDisconnect(dsp), S_OK);
    }

    /// A command without an input, or without an output, still moves the
    /// stream on one block: an impulse into a response one block late comes
    /// out on the next ticket, not later.
    #[test]
    fn commands_without_a_buffer_still_take_a_block() {
        let (_base, dsp) = connect(24, 0x80);
        let mut late = vec![0f32; 0x401];
        late[0x400] = 1.0;
        let ir = convolve::layout(&late);
        let mut impulse = vec![0f32; 0x400];
        impulse[0] = 1.0;
        let silence = vec![0f32; 0x400];
        let mut output = vec![9f32; 0x400];
        // The layout keeps no Nyquist bin, so a response sample in the middle
        // of a window comes out 1/2048 of it short, and every sample of the
        // block off by as much (here 2/2048 at gain 2): an error of the
        // hardware's own layout, as upstream's test allows (2e-3).
        let close = |s: f32, want: f32| (s - want).abs() < 2e-3;

        // No input on the second ticket: the impulse comes out there.
        let (_, stream) = mono(dsp, &ir);
        submit(stream, impulse.as_ptr(), output.as_mut_ptr());
        assert!(output.iter().all(|&s| close(s, 0.0)));
        submit(stream, std::ptr::null(), output.as_mut_ptr());
        assert!(close(output[0], gain()), "{} vs {}", output[0], gain());
        assert!(output[1..].iter().all(|&s| close(s, 0.0)));
        submit(stream, silence.as_ptr(), output.as_mut_ptr());
        assert!(output.iter().all(|&s| close(s, 0.0)));
        assert_eq!(XDspDeactivate(stream), S_OK);

        // No output on the second ticket: the impulse is thrown away there,
        // and the third is silent.
        let (_, stream) = mono(dsp, &ir);
        submit(stream, impulse.as_ptr(), output.as_mut_ptr());
        assert_eq!(submit(stream, silence.as_ptr(), std::ptr::null_mut()), 2);
        output.fill(9.0);
        submit(stream, silence.as_ptr(), output.as_mut_ptr());
        assert!(output.iter().all(|&s| close(s, 0.0)));
        assert_eq!(XDspDeactivate(stream), S_OK);
        assert_eq!(XDspDisconnect(dsp), S_OK);
    }

    #[test]
    fn a_full_connection_refuses_a_stream() {
        let (_base, dsp) = connect(24, 1);
        let ir = convolve::layout(&[1.0]);
        let (_, stream) = mono(dsp, &ir);
        let desc = StreamDesc {
            kind: CONVOLUTION,
            options: 0,
            frames: 0x400,
            channels: 1,
            ir_floats: ir.len() as u32,
            ir: ir.as_ptr(),
        };
        let (mut status, mut other) = (std::ptr::null(), std::ptr::null_mut());
        assert_eq!(
            XDspActivate(dsp, &desc, &mut status, &mut other),
            E_OUTOFMEMORY
        );
        // SAFETY: the connection made above.
        assert_eq!(*unsafe { &*dsp }.active.lock().unwrap(), 1);
        assert_eq!(XDspDeactivate(stream), S_OK);
        assert_eq!(XDspDisconnect(dsp), S_OK);
    }

    /// A response longer than the connection said it would give is not
    /// computed: the stream is there, its output silence.
    #[test]
    fn a_response_over_the_limit_is_not_computed() {
        let (_base, dsp) = connect(1, 0x80);
        assert_eq!(ir_limit(1), 100_352);
        // 50 blocks of data in the layout's length (no schedule block).
        let ir = vec![0.1f32; 50 * 0x800];
        let (_, stream) = mono(dsp, &ir);
        // SAFETY: the stream made above.
        assert!(unsafe { &*stream }.convolver.is_none());
        let input = vec![0.5f32; 0x400];
        let mut output = vec![1f32; 0x400];
        submit(stream, input.as_ptr(), output.as_mut_ptr());
        // Silence, or the input itself where `VICTORY_DSP_DRY` passes it.
        let want = if dry().passes(CONVOLUTION) { 0.5 } else { 0.0 };
        assert!(output.iter().all(|&s| s == want), "not {want}");
        assert_eq!(XDspDeactivate(stream), S_OK);
        // Within the limit, the same data is computed.
        let ir = vec![0.1f32; 49 * 0x800];
        let (_, stream) = mono(dsp, &ir);
        // SAFETY: the stream made above.
        assert_eq!(unsafe { &*stream }.convolver.is_some(), convolve_on());
        assert_eq!(XDspDeactivate(stream), S_OK);
        assert_eq!(XDspDisconnect(dsp), S_OK);
    }
}
