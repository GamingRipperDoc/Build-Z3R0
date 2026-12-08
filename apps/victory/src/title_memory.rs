//! The title's ray-tracing structure memory, observed (`VICTORY_HW_RT_TITLE_MEMORY=observe` with
//! `VICTORY_HW_RT=1`): hooks on the title's two structure-memory functions, the one that takes a
//! block and the one that gives memory back. Both run the title's own function and return its
//! result; the hooks only tell `victory-gpu` what the title holds (`victory_hle::hwrt_title`).
//!
//! After larp's detours of the same two functions (see PROVENANCE.md); larp also hands the
//! title its own buffers there, which this stage does not.

use victory_hle::{hwrt_title, tracing};
use victory_loader::detour::{DetourError, Site, detour_all};

/// Places both hooks in the image mapped at `base` (`size` bytes) of the build whose executable
/// hashes to `hash`, when the switch asks for it; one line says what happened. Both or neither: a
/// refusal leaves the title's code as it was and is `Ok`. An error means the code may be left
/// changed, and the title must not run.
///
/// # Safety
/// The image is mapped at `base` for the life of the process, and none of it has run yet.
pub(super) unsafe fn place(hash: &str, base: usize, size: usize) -> anyhow::Result<()> {
    let Some(value) = hwrt_title::asked() else { return Ok(()) };
    if value != "observe" {
        tracing::info!("title memory   only observe in this build (VICTORY_HW_RT_TITLE_MEMORY=observe): not placed");
        return Ok(());
    }
    let Some(sites) = victory_game::structure_memory(hash) else {
        tracing::info!("title memory   not placed: no sites for this build");
        return Ok(());
    };
    let inside = |rva: usize, len: usize| rva.checked_add(len).is_some_and(|end| end <= size);
    if !(inside(sites.block.rva, sites.block.len) && inside(sites.free.rva, sites.free.len)) {
        tracing::info!("title memory   not placed: a site lies outside the image");
        return Ok(());
    }
    let block_hook: unsafe extern "system" fn(u64) -> u64 = hwrt_title::block_hook;
    let free_hook: unsafe extern "system" fn(u64) -> u64 = hwrt_title::free_hook;
    // SAFETY: the one detour of these two functions, just below: `detour_all` stores each original
    // before it writes the entry leading to its hook.
    let [block_was, free_was] = unsafe { hwrt_title::originals() };
    let placed = [
        Site {
            target: base + sites.block.rva,
            len: sites.block.len,
            hash: sites.block.hash,
            hook: block_hook as usize,
            original: block_was,
        },
        Site {
            target: base + sites.free.rva,
            len: sites.free.len,
            hash: sites.free.hash,
            hook: free_hook as usize,
            original: free_was,
        },
    ];
    const NAMES: [&str; 2] = ["block", "free"];
    // SAFETY: both sites are function entries of this build, checked by their hashes; the hooks
    // have the functions' signatures; nothing of the image has run yet.
    match unsafe { detour_all(&placed) } {
        Ok(()) => {
            hwrt_title::arm();
            tracing::info!("title memory   placed (observe)");
            Ok(())
        }
        Err((i, DetourError::Indeterminate(at))) => anyhow::bail!(
            "title memory: the {} function's code at {at:#x} may be left changed (putting it back failed); \
             stopping before the title runs",
            NAMES[i]
        ),
        Err((i, e)) => {
            tracing::info!("title memory   not placed: the {} function: {e}", NAMES[i]);
            Ok(())
        }
    }
}
