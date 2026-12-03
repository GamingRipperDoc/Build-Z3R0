# Texture relocation: a plan (not built)

Written 2026-12-03 from a reading of the code; nothing of it is built yet
except where step 0 says so.

## Why

Past the opening the card's memory stands at 14.3-14.7 GB against a budget
of 14.0 GB. Texture blocks (64 MiB placed heaps, `pool.rs`) hold 5.2-5.4 GB,
of which 0.9-1.6 GB is free, and 7-14 blocks are under a quarter full (11-67
MB used in 450-900 MB of blocks). A block is given back only when it is
empty, and every texture in it stays while any descriptor slot shows it: a
drain of idle copies found 9,422 and could let go of 44. Residency priorities
(sparse blocks at Windows' lowest) are the cheap step already in.

## What the code does now

- New pieces go to the fullest block with room, in its tightest hole.
- A texture's piece goes back when its last reference does (a `Reclaim`
  object as private data), after a 2.5 s rest; an empty block goes back
  beyond the spares kept (2 under pressure).
- Each host descriptor slot holds a reference to what it shows; a slot that
  is replaced retires the old one. There is no map from a texture to the
  slots that show it, except by address for placed views (`Spans`).
- A slot is not remade on its own when a texture's card copy changes; the
  forced remake exists for textures that grew levels (`RESHOWN_AFTER`,
  `texture_views_remade`), and `want_level` already swaps a card copy for a
  new one and keeps the old a while (`REPLACED`).
- What the card may still read is let go only after every submission begun
  or queued has finished, plus a lag (`retire`).

## The plan

Move by uploading again from title memory, not by a copy on the card: the
machinery for that exists, and a card copy would need new state tracking and
could lose an upload recorded earlier.

0. **Census (diagnostics):** per sparse block, the bytes that could move
   (copy unchanged from title memory, not written by the card, not tiled, no
   twin), those that could not, and those held only by slots of textures the
   title already let go. If the last part is most of it, moving textures
   does not empty the blocks.
1. **Draining blocks (`pool.rs`):** under pressure, blocks under a quarter
   full, and only when the other blocks have room for twice what they hold,
   take no new pieces (a last resort before a new block); one that empties
   goes back first. About 60 lines, no risk on the card. Ship first, measure.
2. **Relocate (`resource.rs`):** a few textures at a time (at most 32 MB in
   flight), the old copy kept as `REPLACED` is, the new one made in another
   block and uploaded as a texture that grew is.
3. **Uploads (`texture.rs`):** where `grown` is taken, `relocated` too.
4. **Slots (`descriptor/host.rs`):** once the upload's submission has
   finished, the slots that show the old copy are made again with the new
   one, each checked under its lock; the old copy is retired.

Switch: `VICTORY_RELOCATE=0/1`. A log line: candidates, MB moved, blocks
draining and given back, slots remade, aborts by reason.

## How to tell it works

Unattended A/B runs with the switch. The blocks under a quarter full fall to
2 or fewer, blocks given back rise, the card's memory drops by 0.3-0.8 GB,
textures waiting for a place do not grow, the 1% lows do not change, and no
fault or black texture appears.

## Size

Steps 1-4: about 450-600 lines and tests, 2 days of code and 2-3 of runs.
Smaller blocks for late allocations would limit later waste; a placed heap
cannot be made smaller.

## Step 0 measured (2026-12-03, one run, hardware ray tracing on)

Past the scene change: 73 blocks, 1.4 GB of them free; the card at 14.7 GB
against a budget of 14.0 GB. 10-19 blocks under a quarter full (some empty)
hold 32-108 MB in all; of that, 0-24 MB is no live title texture's copy
(mostly 0) and 23-108 MB could move (typically 98-100 % of what they hold).
So stale slots are not what keeps the blocks: moving 40-110 MB of textures
could empty blocks worth about 0.6-1.2 GB, enough to bring the card under
its budget.

## Not known

Whether the card can read a slot half-written while it is made again (the
layer already rewrites live slots); how fast new pieces fill a draining
block's room elsewhere.
