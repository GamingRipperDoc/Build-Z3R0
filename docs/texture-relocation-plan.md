# Texture relocation: a plan, and what was built

Written 2026-12-03 from a reading of the code. Step 0 is in (diagnostics);
steps 2-4 are built (`VICTORY_RELOCATE`), on by default with hardware ray
tracing and off without it (see "Built" and "Measured" at the end). Step 1
was not needed.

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

## Built (2026-12-03, `VICTORY_RELOCATE`)

On by default with hardware ray tracing (`VICTORY_HW_RT=1`), where it was
measured; off without it, where it was not. `VICTORY_RELOCATE=1` or `=0`
sets it either way.

Run on the title: see "Measured" at the end.

Changes to the plan:

- Step 1 (draining blocks) is not built: pieces are already cut from the
  fullest block with room (`pool.rs` `fullest`), so a block under a quarter
  full gets a new piece only when no fuller block has a place for it.
- Steps 2-4 need no new upload or slot code. The move is the one
  `want_level` already makes for a copy with too few levels, and its upload
  and the remaking of the slots are the ones that already exist.

How a move goes (`resource.rs` `relocate`, from `let_go_idle`, at most once
a second, before a submission):

1. Only while the card has no room for a new block (`pool::full`) or is
   pressured, and some block holds under a quarter of one. Only placed
   textures (the title keeps them for the run, and none of their views
   waits for a host copy, so taking a copy out blanks no slot).
2. A look at the copies in those blocks: not made level by level, no twin,
   not written by the card, not aliased, filled whole by its last upload, a
   new copy would start at the same level, not being replaced, not read
   through tables (no staging buffer), no list holds it, not asked for in
   the last second. The blocks that hold least first, at most 32 MB a look,
   at most 64 MB out at once.
3. A pool helper (`pool::fits_outside_sparse`) says whether the blocks a
   quarter full or more have a free range for each (as the pool would cut
   them, empty blocks left out). Those without one wait.
4. Every reference to the copy must be its own or a slot at its address in
   the one view heap that the texture pass can make again, at least one of
   them one the pass looks at, and each of those views must read the copy
   from its first level. Then, under the copy's lock, as `want_level`: the
   staging state goes, `grown` is set, the copy is taken out and kept
   aside (`RELOCATED`). The slots keep showing it.
5. Those slots are made due as written now (`HostHeap::texture_slots_relocated`):
   what the queue knew of them, the fingerprint among it, is forgotten.
6. The texture pass asks for the texture (`pass_host_resource`): the new copy
   is made in a block there is (no block is made for it), the pass uploads
   it in its list, and since it is `grown` the slots at its address are made
   again from their views once that submission has finished
   (`levels_changed_after`, `texture_views_remade`). The old copy goes as a
   replaced one does (`REPLACED`, then `retire`); each slot lets go of it as
   it is made again.
7. The old copy is put back (the move undone) if anything but the pass asks
   for the texture first, if no block has a place when the pass comes, or if
   the pass has not come in 10 s.

So a slot never shows a copy whose upload has not run (the remake waits for
the upload's submission), and the old copy lives while a slot or a list
names it (slots keep it, `REPLACED` keeps it a second, `retire` past the
running submissions).

What is still exposed: a title write of another view of the same texture,
between the pass making the new copy and its upload running, shows the new
copy at once. That is how every new copy is shown today (`show_after` and
`show_new_later` are off by default).

The log line, every 5 s with the memory lines when it did anything:
`texture relocation (VICTORY_RELOCATE=1) since the line before: ...`. It
gives copies looked at and movable, taken out (MB), slots made due, made
again (and how many landed in a sparse block after all), put back by
reason, not taken out by reason, and blocks given back.

For the A/B runs: `texture blocks: ... under a quarter` should fall to 2 or
fewer and `given back` rise; in the relocation line "made again" should
track "taken out", "in a block under a quarter full after all" should stay
near 0, and "put back" should stay well under "taken out"; `textures waiting
for a place` should not grow. Watch for black or stale textures and faults.

## Measured (2026-12-03, hardware ray tracing on, release builds)

First try: nothing moved. The look took every copy as not filled whole
before it had looked (`Look::whole` false by default), so the dearer looks
never ran and 1,580 to 2,746 copies a run were passed by as "not by their
kind". Fixed by taking a copy as whole until the look says; the line now
also splits that reason (`KIND_WHY`).

Then three runs each way, alternating, 450 s each, the test save put back
and settled before each:

- Moved: 4,100 to 5,400 copies taken out a run, 3,700 to 3,900 made again
  by the texture pass, 0 to 2 of them back in a block under a quarter full;
  the rest put back because a draw or a write asked first. Blocks given back
  2 to 8 a run (0 without).
- Past the scene change (from 300 s): the card's use 14,042 to 14,251 MB on
  average against 14,450 to 14,534 without; over its budget by -35 to 172
  MB on average against 374 to 459 (at most 839 to 1,058 against 1,007 to
  1,154); 68 to 70 blocks against 73 to 74; the blocks under a quarter full
  hold 24 to 48 MB against 59 to 64.
- Frame rate and lows unchanged: past the scene change 22.3 to 24.0 fps
  against 23.2 to 23.5, 1% low 4.5 to 5.5 against 5.4 to 5.5, 0.1% low 1.2
  to 1.7 against 1.3 to 1.5; the opening alike.
- Not passed by "by their kind" in the end: mostly a last upload from another
  level than the copy's (4,000 to 5,700 looks a run) and a new copy that
  would start at another level (800 to 1,600). Those are what is left to win.
- Pictures of the window at 330, 380 and 430 s (one run each way, kept
  locally): no black or stale textures with the move on, 2,800 copies made
  again by 330 s.
- The card was lost once each way (it stopped responding): the hardware ray
  tracing fault seen without the move too, not this.

So it gives back 0.2 to 0.5 GB, less than the 0.3 to 0.8 hoped for, and the
card still goes over its budget at times.
