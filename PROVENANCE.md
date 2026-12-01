# Where the ported work came from

On 30 November 2026 a set of changes was brought into this repository from
[Leslie-d-a/VIctory-NVIDIA-HWRT](https://github.com/Leslie-d-a/VIctory-NVIDIA-HWRT)
(branch `hwrt`, at `aa41c03a`) and from the tree it is based on,
[trustno1-coder/VIctory-NVIDIA](https://github.com/trustno1-coder/VIctory-NVIDIA)
(at `63b902fe`). Most of that work is other people's. This file says whose,
so the credit stays with them and each piece can be traced back.

Everything in this lineage is GPL-3.0, from Marvisak/VIctory's first commit
on; each piece was public under that licence when it was taken. No game
files are in this repository.

The commits keep their original authors; each ported commit's message ends
with the hash it was taken from. That fork's own `PROVENANCE.md` lists its
sources in more detail than this one and is the reference for them.

## What was brought over

| What | Switch | From |
|---|---|---|
| A cap on table entries of views no resource releases | `VICTORY_OWNERLESS_VIEWS` | trustno1-coder/VIctory-NVIDIA `89fd9361` |
| A parallel compare's first cut saturates at its span's start | | **Sinan Mutlu**, `78e99b92` |
| The texture a placed view aliases is pinned while the copy uses it | | **CuteBooty**, `74d6f240` |
| Physical page numbers given out again before they pass the title's 21 bits | | **illuminatedfellow**, `108a8971` (a port of avatarmanz/VIctory-7900XTX#316) |
| Memory by address: no arena storm, its room reserved at the start | `VICTORY_LOW_EARLY_MB` | **Yorivel**, `30b979ee` |
| The long-session memory work: slot eviction, allocator trim, pooled preludes, budget packing, small buffers made ahead; PlayStation pads; the F1 menu saving at once | `VICTORY_SLOT_EVICT`, `VICTORY_ALLOCATOR_TRIM`, `VICTORY_PRELUDE_POOL`, `VICTORY_BUDGET_PACK`, `VICTORY_BUFFERS_AHEAD`, `VICTORY_VRAM_BUDGET_MB` | **trustno1-coder**, `64d4931b` and `63b902fe`; the slot eviction after **skornuta**/victory-memory-stack |
| Pooled scratch and read-back buffers, frame-preparation allocations, shadow lock contention | `VICTORY_UAV_POOL`, `VICTORY_READBACK_POOL` | PRs #850 by **t90**, #884 and #876 by **Starchaser1024**, collected in Leslie-d-a `c28d8b3d` |
| A build with Microsoft's mimalloc | `--features mimalloc` | the idea from **TaynanGT**/Vice-Tay; Leslie-d-a `923488a0` |
| Retired resources batched per thread, placement of threads on a two-die processor, the F3 frame panel | `VICTORY_RETIRE_BATCH`, `VICTORY_CRITICAL_LLC`, `VICTORY_WORKER_LLC`, `VICTORY_OTHER_LLC` | Leslie-d-a `b1073846`; the panel from **Biskwit**/VIctory-reloaded |
| The next submission prepared while the last is sent | `VICTORY_SUBMIT_SPLIT`, `VICTORY_OFF_LINE` | PR #1066 by **yeedgrthfgv**, Leslie-d-a `0f953c09` |
| Write faults ask about one page; two sift switches | `VICTORY_PAGE_ASK`, `VICTORY_FRONT_SIFT`, `VICTORY_FLUSH_SIFT` | **KyleS98**/VIctory-Neo `0fb1e38`; **101Leafy** `4e42a1d8`, `c2aaf907`; Leslie-d-a `be761f7c` |
| Two allocation cuts | | **tiadiff**/VIctory-NVIDIA-LowStutter `e1701ebe`, Leslie-d-a `e74aa92d` |
| Descriptor slots: no reference taken again for what a slot holds; per-thread shape numbers; one lock per copy | | Leslie-d-a `88c8006b`, `05054212`, `810679f6` |
| Guarded textures nothing wrote hashed every n-th frame | `VICTORY_TEXTURE_HASH_EVERY` | Leslie-d-a `d7a926de` |
| The title's BVH walks lifted to DXR `RayQuery` in the translator | `VICTORY_HW_RT` | **dakisback2**/[VIctory-Nvidia-Linux](https://github.com/dakisback2/VIctory-Nvidia-Linux) `85b0b11b` and `5485daf7`, by way of Leslie-d-a `570a7f7c`, `61e389e0`, `a204fb3b` |
| Hardware DXR 1.1 ray tracing: the title's structure builder calls become acceleration structures; structures no longer used are let go | `VICTORY_HW_RT`, `VICTORY_HW_RT_REFIT`, `VICTORY_HW_RT_EVICT`, `VICTORY_HW_RT_IDLE_S` | **dakisback2** `ecc49d5b`, `72f8316a`; Leslie-d-a `61e389e0`, `9863dfd6`, `5f55bca8`, `93d25392` (the last after ideas of **maren-halv**/VIctory-DXR) |

## What was changed on the way

- **The translator was not replaced.** That fork carries dakisback2's
  translator whole, a different line of the same code that lacks this
  tree's later fixes, among them the ones the Radeon driver needs. Here
  only the ray-query lifting was taken and set on top of this tree's
  translator, so lifted programs go through the same handle code as all
  others. Not taken: the lowering for cards with 32-lane waves (a Radeon
  reports 64), its NaN guard, and its early depth test for every program.
- **The loader hooks were left out** (`VICTORY_RENDER_SCALE`,
  `VICTORY_OWN_UPSCALER`, `VICTORY_NO_WATCHDOG`): their file holds bytes of
  the title's executable at fixed addresses.
- **Hardware ray tracing has one place that decides it is on:** asked for
  and supported by the card. Asked for on a card without DXR 1.1 it
  changes nothing and says so once. Its operations go through this tree's
  list mechanism in place of an operation of their own.
- **The game's name** was taken out of comments and test names, as in the
  rest of this tree.
- Conflicts with this tree's own work (the page pool in place, AMD FSR, the
  write watch on `XMemAllocDefault`, the budget code) were resolved keeping
  both; each ported commit's message says what was adapted.

The port was done with Claude Code (Anthropic's AI coding assistant) on the
repository owner's PC at their direction.
