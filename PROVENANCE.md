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

## 1 December 2026: victory-memory-stack and VIctory-xmem

Two more repositories were gone through for what applies to a Radeon under
Windows. Neither shares git history with this one in a form that could be
picked from (one is a series of patches against another base, the other a
tree begun from one commit), so each piece was re-made here by reading it.
The commits are therefore this repository's own, and this table is where
the credit is kept.

| What | Switch | From |
|---|---|---|
| Hang watch: every thread's stack when frames stop | `VICTORY_HANG_WATCH_S` | **skornuta**/[victory-memory-stack](https://github.com/skornuta/victory-memory-stack), patch 0008 |
| Shaders note the textures they read from the view heap; slot eviction lets go of those unread for a minute, and parks their slots | `VICTORY_BINDLESS_FEEDBACK` | **skornuta**/victory-memory-stack, patches 0009 to 0012 |
| A stale frame number does not reset the pipeline wait budget | | **coil111**, `046802d` in [lobomfz/VIctory-xmem](https://github.com/lobomfz/VIctory-xmem) |
| Relocation targets past the RVA space are skipped | | **coil111**, `3be78bb` there |
| Preload leaves out only pipelines the compiler crashed or hung on | | **TreXito**, `0c918f1` there |
| Texture pool: tightest free range; resting pieces are not room | `VICTORY_POOL_LOWEST_FIT`, `VICTORY_TEXTURE_ROOM_RESTING` | **k-qno1**, `ce61ce3` there |
| BC7 dictionary read 32 indices an entry | `VICTORY_BC7_DICTIONARY` | **psy**, `b73c5c5` there |
| A check of documented switches against the code | `cargo xtask switches` | **lobomfz**/VIctory-xmem, `xtask/src/switches.rs` |
| The Linux scripts, the vkd3d patch and the Wine patch in `linux/` | | **lobomfz**/VIctory-xmem and its contributors; `linux/README.md` says what was changed |

What was changed on the way:

- **From victory-memory-stack only what this tree lacked.** Its slot
  eviction, allocator trims and budget packing were here already, by way
  of trustno1-coder's tree. Its detiling on the card, its memory log and
  its compare in pieces were not taken (the README says why).
- **The feedback's switch changes nothing while it is off.** In the patches
  the shader cache's key changes for everyone; here it changes only while
  the switch is on, as for hardware ray tracing. The flag for unordered
  access at every stage was not taken: this tree found earlier that the
  validator refuses it for views taken only from the heap.
- **VIctory-xmem's own way was not taken**: a patched RADV that maps the
  title's memory into the card, and the Rust code that drives it. It
  cannot work with AMD's Windows driver. Nor were its files that hold
  hashes of the title's shaders, addresses in its executable or its
  names.
- **The texture pool's two changes are on**, with a switch each for the
  way before. The BC7 reading is off: nothing here can tell which reading
  is right without real textures.

A note on licences: victory-memory-stack carries no licence file of its
own (its author removed it on 27 November 2026). Its patches are changes
to this GPL-3.0 code line and name the commits of the author's public fork
they were taken from; what was re-made from them here is under GPL-3.0
like the rest. VIctory-xmem is GPL-3.0-or-later.

## 7 December 2026: larp and ReVIctory

Neither shares history with this tree, so each piece was re-made here by
reading it. All three are off unless their switch is set.

| What | Switch | From |
|---|---|---|
| A 32-bit GPU wait compares its value under the title's mask | `VICTORY_WAIT_MASK` | [larp](https://github.com/larpcity/larp) (was `gamingwithhomie/larp`), `7f6b7a3` |
| Detours of title functions that stay callable, and the two sites of the title's ray-tracing structure memory (offsets and a hash of the displaced bytes, never the bytes), observed only | `VICTORY_HW_RT_TITLE_MEMORY=observe` | larp, `larp-loader/src/detour.rs` and its hook table at `459db13` |
| Idle format-copy buffers let go | `VICTORY_TRIM_THROUGH`, until 25 December 2026: all copies go through one buffer since | [ReTerryDavis/ReVIctory](https://github.com/ReTerryDavis/ReVIctory), `a64e958` |

What was changed on the way: the detour table holds a hash of the displaced
bytes, not the bytes (docs/asset-policy.md); each detour call takes its own
relay pages and puts everything back, or stops before the title runs, if a
step fails. larp hands the title its own buffers at the two memory
functions; here the hooks only record what the title holds. larp is
GPL-3.0-or-later, ReVIctory GPL-3.0.

The ports were done with Claude Code (Anthropic's AI coding assistant) on
the repository owner's PC at their direction.
