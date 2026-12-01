# Unified-memory dependence: design, evidence and status (g6-vt4 branch, 2026-11-29 23:00 local)

> **Where this file comes from (note added in this repository, 30 November 2026).**
> This is the status report of another branch of the same code (`g6-vt4`),
> written on another PC: an NVIDIA RTX 4070 SUPER with 12 GB under Windows 11.
> It is kept here as a reference and is unchanged below this note. None of its
> numbers were measured on this repository's PC (Windows 10, Radeon RX 9070 XT
> with 16 GB), and the patches and tools it names are not in this repository.
>
> How it maps to this repository:
>
> | In this file | Here |
> |---|---|
> | Failure mode 1, the 21 MB buffer sent up and fetched back every frame (§5) | Seen on the Radeon too, in a diagnostics run of 28 November 2026: the same buffer copied whole twice a frame (42 MB, 2.0 to 3.0 ms), 21.05 MB up and 21.04 MB fetched. Its memory was not write-watched; by its address it is a block of the host heap, which is what `XMemAllocDefault` hands out. |
> | `VICTORY_WATCH_XMEM_ALLOC` (§9) | Written anew here (`crates/victory-hle/src/modules/xmem.rs`), on by default; `0` turns it off, a number is the smallest block in KiB. **Built, not measured yet.** |
> | `VICTORY_CARD_OWNED`, `VICTORY_CARD_RESERVE_BUDGETS`, `VICTORY_PAGE_PRINTS`, `VICTORY_LAZY_ALIAS`, `VICTORY_CONSTANT_COPIES` | Not in this repository. |
> | `VICTORY_WINDOWS_BAR_MB` (GPU upload heaps, §1 and §7) | In the code, off. Needs Windows 11 by Microsoft's documentation; not tried on Windows 10. |
> | `VICTORY_INPLACE` (§1, never measured there) | Measured here, with `-UnifiedMemory` (`VICTORY_PORT_CONSTANTS`) and the page pool in place: see "Unified memory" in the README. |
> | The 8 GB question (§4) | Not looked at here: this PC's card has 16 GB. |

## 0. Read this first: what this file is and is not

- The request assumes our branch has **already removed** unified-memory allocations and has a patch to prove it. **It does not.** No removal has been done, and there is no removal patch to cherry-pick.
- What does exist is listed below:
  - the memory model the branch runs today;
  - the measured copy-traffic work done so far ("copy redesign, step 1");
  - one unmeasured in-place probe;
  - the paired runs behind each decision.
- Every requested item we cannot back with code or a run is marked **NOT DONE** rather than written as a design.
- Hardware for every number here:
  - RTX 4070 SUPER **12 GB**, Ryzen 9 5950X, Windows 11 24H2, ReBAR on.
  - **No run was made on an 8 GB card.**
- Base:
  - Repository: the VIctory fork worktree `work/victory-vt4`, HEAD `da7fdfc` (upstream Vice-Tay merge, "g6-vt3").
  - Everything since is uncommitted (§6).

### How the branch handles the console's unified memory today
VIctory does **not** use true unified/coherent memory for title data. The console's single pool is emulated:

1. **Title memory stays in PC memory.**
   - The title's GPU allocations are ordinary reservations made by the runtime (`victory-hle` `xmem`), with OS write watching (`MEM_WRITE_WATCH`) where possible.
   - Physical-page views can't be write-watched. These get read-only guard pages plus a vectored exception handler (`crates/victory-gpu/src/watch.rs`).
2. **Host copies.** A title buffer a draw uses gets a persistent host buffer on first use (`crates/victory-gpu/src/shadow.rs`).
   - Before each submission, the 64 KiB pages the title wrote since the last copy are brought up to date.
   - A title GPU address maps to the same offset in its copy.
3. **Write-back.** Ranges that shaders write go back into title memory after the submission completes (`Shadow::gpu_writes`; `crates/victory-gpu/src/land.rs`).
4. **Raw 40-bit addresses.** Shader reads of title memory through raw addresses (ray-tracing structure builder) go through a page **directory** plus arenas (`crates/victory-gpu/src/memory.rs`).
5. **True one-memory route (probe only).** `crates/victory-gpu/src/inplace.rs` uses `OpenExistingHeapFromAddress(1)` / `OpenExistingHeapFromFileMapping`.
   - Switch `VICTORY_INPLACE`, **off by default, never measured in game**.

So the CPU-visible allocations that shaders read directly are the ones a "remove unified memory" effort would target. They are host-copy CPU sides in shared custom heaps, the BAR windows, and the in-place probe heaps. Those are the sites below.

## 1. Per-site replacement design (current allocation per site; replacements NOT DONE)

| Site (code) | What it holds | Allocation today | Copy direction | Sync | Lifetime |
|---|---|---|---|---|---|
| `Host::shared_buffer` (`host.rs` ~12790) | host copies of title memory **that shaders write** | `D3D12_HEAP_TYPE_CUSTOM`, `CPU_PAGE_PROPERTY_WRITE_BACK`, `MEMORY_POOL_L0` (system memory), `ALLOW_UNORDERED_ACCESS`, persistently mapped | CPU → (shader reads in place over PCIe); shader writes → landed into title memory after the fence | landing waits for the submission's fence (`Host::relay_land`) | as long as the title buffer |
| card copies of title buffers (`shadow.rs`, `VICTORY_CARD_BUFFERS_MB=1536`, `..._MIN_KB=64`) | buffers ≥ 64 KiB read by shaders | `D3D12_HEAP_TYPE_DEFAULT` (device-local) + CPU side in PC memory | CPU side → card by copy commands each submission (dirty pages only) | copies recorded ahead of the submission's lists; send snapshot (`host/send.rs`, `VICTORY_SEND_OWN`) | as long as the buffer, within the 1,536 MB cap |
| windows outside buffers (`shadow.rs` `window_card_for`, `VICTORY_CARD_WINDOWS_MB=1024`) | title memory not in any buffer object | `DEFAULT` card side + CPU side in PC memory | as above | as above | under the cap and an occupancy limit (80 % of budget; 97 % with its budget reserved) |
| BAR windows (`shadow.rs` `window_mapped_for`, `VICTORY_WINDOWS_BAR_MB`, **default 0 = unused**) | same, filled by the CPU straight into VRAM | `D3D12_HEAP_TYPE_GPU_UPLOAD` (resizable BAR) | CPU writes over the bus; no copy | none needed for CPU-only writes; a shader write would need a bus readback (none declared) | while ≥ 1/5 of the budget is free |
| `VICTORY_CARD_OWNED=<bytes>` (`shadow.rs` `card_owned`, own change, **opt-in**) | a buffer the title's CPU never reads back | device-local only; no CPU side refreshed; landing skipped | none per frame (kept on the card) | write watch must cover it, else refused | buffer lifetime |
| arenas (`memory.rs`) | 64 KiB pages outside buffers that shaders reach by raw address | arena memory of ours + a copy on the card | CPU → card per refreshed page; faults read back once a frame | the directory's card copy is refreshed with title memory | for the run |
| in-place heaps (`inplace.rs`, **off**) | title memory opened as a D3D12 heap | custom heap in PC memory (write-back, L0), shared/cross-adapter, 64 KiB aligned | none (shaders read/write title bytes over PCIe) | the title can't free/protect opened pages while the heap lives | while opened |
| indirect argument buffers (`indirect.rs` ~758) | draw/dispatch arguments | custom `WRITE_BACK`, `L0` | CPU → shader reads over PCIe | per submission | per list |

- **Which become upload / custom host / device-local in a removal: NOT DECIDED, NOT DONE.**
- The direction measured so far is fewer CPU-side copies and more device-local, card-owned data (§10).
- That raises committed device memory, which the request rules out for an 8 GB card. See §4.

## 2. Title-visible address contract
- The title computes and stores 40-bit GPU addresses inside its own memory (descriptors, root constants, indirect args, ray-tracing structures).
- These are console virtual addresses. The branch never shows the title a host address.
- **Remapping in use:**
  - an address inside a title buffer is the same offset in that buffer's host copy (`shadow.rs`);
  - an address outside buffers is resolved per 64 KiB page through the `memory.rs` directory (copy number + byte offset), which shaders read;
  - descriptor heaps are translated slot by slot (`descriptor/host.rs`).
- **Which allocations the title caches, compares or passes back: NOT CATALOGUED.**
  - Known case: the title shows one physical page at several addresses and writes through one while the card reads through another. `watch.rs` (`cover`, `open`, `views_mapped`) treats all views of a page as one.

## 3. Coherence contract (what is explicit today)
| What | How it is made coherent | Where |
|---|---|---|
| title CPU writes to buffers | write-watch dirty bits per 4 KiB (guards per 64 KiB on physical views), read and cleared at each refresh before a submission | `watch.rs`, `shadow.rs` refresh |
| bytes a submission reads | snapshot at submission preparation, so a later refresh can't change an earlier submission's data | `host/send.rs` (`VICTORY_SEND_OWN`, on) |
| shader writes to title memory | landed after the submission's fence, merged 32 bytes at a time, on worker threads; written through our own view of the same pages | `land.rs` (`VICTORY_LAND`, `VICTORY_LAND_BESIDE`, on) |
| our own writes to guarded pages | told to the watch at one address, counted at all views | `watch.rs` `writing`, `landed_beside`, `wrote` |
| raw-address shader reads | directory refreshed with title memory; missing pages recorded as faults, read back once a frame (a lost access that frame) | `memory.rs` |
| descriptor heap changes | per-heap change journal; dynamic table slots that run out wait for flights to land | `descriptor/host.rs`, `draw.rs` `dynamic_or_settle` |

- **Timestamp/query writes: NOT EXAMINED** for this file. No coherence rule is written down for them.
- **Constant buffers:** the gap census found 335 constant buffers a frame left null because they're unaligned.
  - `VICTORY_CONSTANT_COPIES=1` fixes that for about −1 FPS with no visible change, so it's off.

## 4. Residency and pinning policy (today)
- Texture host copies:
  - always up to `min(2 GiB, budget/4)`;
  - beyond that, only while this process uses < 90 % of the OS VRAM budget (`resource.rs` `room_percent`, `VICTORY_TEXTURE_ROOM_PERCENT` 50–97).
- Card windows: up to 80 % of the budget (97 % with the budget reserved, `VICTORY_CARD_RESERVE_BUDGETS=1`).
- `MakeResident` / `EnqueueMakeResident` are used at a few creation sites (`host.rs` ~411, `indirect.rs` ~1987, `host/title_stock.rs`). There is **no general evict policy**; Windows' own budget handling decides.
- **Headroom evidence is against an 8 GB card, not for it:**
  - the panel's VRAM line read **12,219 MB used against a 10,206 MB budget** (Series X + DLSS Quality 4K, run `dlss4k-20261129-210327`, 21:04);
  - 10,672 / 10,144 and 11,102 / 10,246 at two points of one Series X run at 50 % render scale (`scale05-20261129-203522`).
- A cap test made it worse: `VICTORY_TEXTURE_BUDGET_MB=7000` gave 17.09 FPS, 1 % low 2.12, against base 19.63–20.77 / 3.27–4.08 (§10).
- Conclusion: **no evidence the branch fits 8 GB**, and the one cap tried hurt.

## 5. Known failure modes (all seen on this branch; how each was handled)
1. **Echo of a 21 MB buffer:** 21 MB up and 21 MB back every frame, about 40 % of bus traffic.
   - Landing wrote title memory but not the copy's CPU side, so the next refresh saw a change and re-sent it.
   - Fixed by write watching the title's `XMemAlloc` memory (0.00 MB up) and, opt-in, keeping it on the card (`VICTORY_CARD_OWNED`).
2. **Stale read across submissions.**
   - Refreshes for later submissions overwrote CPU sides before the card copied them for an earlier one.
   - Fixed by the per-submission snapshot (`host/send.rs`).
3. **Lazy page mapping read stale data:** wrong face colours.
   - Textures read through a not-yet-mapped lazy page were never taken again.
   - Not fixed. Lazy mapping is **off** (`VICTORY_LAZY_ALIAS=0`). With ReBAR on it was no faster anyway: 18.63 / 5.50 vs 18.80 / 6.56.
4. **Tile mappings into a heap opened from an address remove the device** (`inplace.rs` probe).
   - Rule: never map tiles into such a heap.
   - Opening also locks the pages, after which the title's `VirtualFree` / `VirtualProtect` fail with error 87.
5. **Device removed: a buffer dropped while a list sent ahead still copied from it.**
   - Fixed by retiring replaced buffers after the submissions in flight (`host::retire_resource`).
6. **Compute-only textures started from the wrong contents** (yellow faces).
   - Root cause: `ClearUnorderedAccessViewUint` was never implemented.
   - Fixed by implementing it in the recorder (`list/thin.rs`).
7. **Software echo detection was slower than the echo:**
   - page compare reading card-mapped memory: 16.6 vs 18.8 FPS;
   - per-page fingerprints hashing 42 MB a frame (11 ms): 16.65 vs 19.37.
   - Both reverted or off.
8. **Descriptor ordering:**
   - dynamic table slots that run out wait for flights;
   - counters on our routes show **0 refused, 0 dropped** (peak 18,676 tables a frame).

## 6. Implementation artifacts
- **No removal patch exists.** What exists (nothing committed; base HEAD `da7fdfc`):
  - `outputs/part49/full-source-menu8-complete.patch`: the whole uncommitted tree as one binary-safe diff, 89 files including 15 new ones, 933 KB.
    - Made with a temporary index; the earlier `full-source-*.patch` files made with `git diff` **miss new files**.
  - `outputs/part49/memory-only-subset.patch`: the memory files only (`xmem.rs` write watch on `XMemAlloc`; `watch.rs`; `shadow.rs` card-owned, page prints, echo work), 833 lines.
    - **Not verified to apply or build alone on `da7fdfc`.**
- Build: `cargo build --profile diag -p victory --features diagnostics` with `CARGO_TARGET_DIR` set per build (newest: `work/target-g6-vt4-menu7`, exe `victory-menu8.exe`).
- Upstream credit inside the subset: the `XMemAlloc` write watch follows upstream PR #321 (Frederico Dietrich).

## 7. Adapter requirements and fallbacks (as the code behaves)
| Feature | Used for | Without it |
|---|---|---|
| `D3D12_HEAP_TYPE_GPU_UPLOAD` (resizable BAR, driver support) | BAR windows (default off); ReBAR gave about +1 FPS overall (18.80 FPS, 1 % low 6.56) | logged once; card windows + copies instead |
| custom heaps, `WRITE_BACK` + `L0` | shader-written host copies, indirect args | required (no fallback written) |
| OS write watch (`MEM_WRITE_WATCH`) | dirty tracking | guard pages + vectored handler (slower; 3–3.7 ms a frame more on the submit thread with the 21 MB buffer unwatched) |
| tiled resources tier 2 | `VICTORY_LEVELS_ON_DEMAND` (off) | stays off |
| `ID3D12Device13` (`OpenExistingHeapFromAddress1`) | in-place probe (off) | the address form or file mapping, or nothing |

## 8. Sizing data (12 GB card; from logs and the panel)
- List upload pool: 69 slots, **553,648,128 bytes** claimed (log line "allocations claimed for list uploads"); in use 54 of 69 on the panel.
- Per frame, boat route (panel, Series X 50 % / DLSS):
  - copies to the card 61–74 MB (18–21 ms);
  - back from the card 12.4–16.8 MB (12–15 ms);
  - texture uploads 27–37 MB (1–2 ms).
- Landing before the threaded merge (run record-1): about 1,500 pieces of 64 KiB, **98 MB a frame**, 58–60 ms of a 104 ms frame on one thread.
- Raw-address memory: 6.6 GB of title memory in 4 MiB windows (run light-1); 8 GB in 256 KiB windows (light-2).
- Caps: card buffers 1,536 MB; card windows 1,024 MB (2,048 under test); BAR windows 0; texture floor `min(2 GiB, budget/4)`.
- Trimming thresholds: texture copies stop at 90 % of the budget, windows at 80 %.
- Process RAM: 48–52 GB resident in long sessions. The cause was NVIDIA's own D3D shader cache files mapped whole (the 32 GB file put 23.5 GB in RAM). The title itself used 6.4 GB.

## 9. Configuration
- Memory switches and their state:
  - `VICTORY_WATCH_XMEM_ALLOC` (now on by default);
  - `VICTORY_CARD_OWNED` (opt-in);
  - `VICTORY_CARD_BUFFERS_MB=1536`, `VICTORY_CARD_WINDOWS_MB=1024`, `VICTORY_CARD_BUFFERS_MIN_KB=64`, `VICTORY_CARD_RESERVE_BUDGETS=1`;
  - `VICTORY_WINDOWS_BAR_MB` (0);
  - `VICTORY_SEND_OWN`, `VICTORY_LAND`, `VICTORY_LAND_BESIDE` (on);
  - `VICTORY_PAGE_PRINTS`, `VICTORY_INPLACE`, `VICTORY_LAZY_ALIAS` (off);
  - `VICTORY_TEXTURE_ROOM_PERCENT` (90).
- **Disclosure:** the production launcher is **not** unchanged.
  - The owner chose to run `VICTORY_CARD_OWNED=21045760` and the write watch there, after the paired runs in §10.
  - `VICTORY_CARD_WINDOWS_MB=2048` is **not** in the launcher; its repeat run is pending.

## 10. Validation material
**Protocol:**
- Route and input:
  - the same saved game (boat save);
  - the same scripted controller input from the same start time;
  - the same build per pair, and the same switches except the one tested.
- Caches:
  - warm shader caches prepared with the run's own switches (the cache key hashes the translator switches);
  - no builds or other heavy work during a run.
- Duration: 180–480 s, saved frames every 64th.
- Scoring (`part18-tools/score.py`):
  - frames from the first with ≥ 500 draws;
  - FPS, median, p95/p99 frame time, 1 % low;
  - `SCORE_WINDOW=150` for the last 150 s.
- Comparability:
  - the end frames must show the same route point and no menu (a run once ended in a pause menu and read 23.7 FPS);
  - single runs swing about ±1.5 FPS, so pairs are interleaved (off, on, off, on) or in-run A/B (`VICTORY_AB`).
- VRAM/commit: read from the panel line (used/budget); no per-run commit delta was logged. **Commit deltas: NOT RECORDED.**

**Paired results (2026-11-29, local time):**

| Pair | Off | On | Note |
|---|---|---|---|
| write watch on `XMemAlloc` (00:59–01:15, 4 runs) | 15.33 / 15.49 busy FPS; submit thread 59.7 / 57.2 ms; 21.05 MB up a frame | 15.52 / 16.64; 56.0 / 54.2 ms; **0.00 MB** | 3–3.7 ms a frame off the submit thread |
| card-owned 21 MB (01:31–01:48, 4 runs) | 17.39 / 16.89; worst 5 s 10.7 / 5.6; submit 55.2 / 57.7 ms | 19.06 / ≈19.0; 16.7 / 12.2; 51.5 / 50.2 ms | about +10 %; one on run had the game's menu open, tail excluded |
| page fingerprints (11-28 18:48) | 19.37 | 16.65 | 11 ms of hashing a frame: rejected |
| page compare (11-28 18:30) | 18.8 | 16.6 | card-mapped reads: rejected |
| lazy mapping with ReBAR (11-28) | 18.80 / 1 % low 6.56 | 18.63 / 5.50 | not adopted |
| BAR windows (captured frame) | card lists 29 ms, frame 36 ms | 26 ms, 32 ms | CPU cost unchanged; still default off |

**Old-build settings (22:09–22:37):** Series S + DLSS Performance, about 180 s each; FPS / 1 % low / p99 ms.

| Run | FPS | 1 % low | p99 |
|---|---|---|---|
| base 1 | 19.63 | 3.27 | 174 |
| base 2 | 20.77 | 4.08 | 158 |
| texture budget 7000 MB | 17.09 | 2.12 | 252 |
| async submit | 19.66 | 2.93 | 192 |
| levels on demand | 17.58 | 2.33 | 280 |
| card windows 2048 MB | 19.22 | **5.51** | **128** |

- A key (F1) was pressed by hand in every one of these windows, so they are indicative only.
- The 2048 MB repeat is queued.

## 11. Content confirmation (the hard requirement)
- **This file** contains no game assets, shaders, symbols, saves, logs or frames. It holds only our code paths, switch names and summary numbers.
- **The patches do NOT all meet the requirement, so we can't confirm it for them:**
  - `full-source-menu8-complete.patch` contains **x86 code bytes copied from the title's executable**: `crates/victory-loader/src/submit_merge.rs`, the byte pattern a load-time patch compares and replaces.
  - It also contains a **game shader container digest** and per-instruction offsets (`crates/victory-shader/src/emit/water_tile_slots.rs`), title image offsets, and translated-shader hashes in several files.
  - It includes `docs/gameos-xvd.md`: keyless facts (header fields) about the title package's encrypted OS image. It contains no keys and does no decryption, but it concerns a protected image. **Exclude it from anything shared.**
  - `memory-only-subset.patch` has no code bytes, digests or shader hashes. It does name the game in a few comments and mentions one title buffer offset in a comment. Strip those before sharing.
- **DRM:** nothing in either patch decrypts, bypasses or tampers with protection. The branch runs the title's already-decrypted executable and never touches its encrypted OS image's contents.
