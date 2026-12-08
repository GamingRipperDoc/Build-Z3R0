# `victory optimize`: settings for this PC, on request

Looks at the PC, picks the few settings there is a reason for, writes quality presets and says why. Nothing runs it
by itself, no default changes, and nothing is sent anywhere.

```
victory optimize                      look and print; writes nothing
victory optimize --apply              write into `victory play`'s settings file
victory optimize --undo               take that out again
victory optimize --apply --file <repository>\victory-settings.txt
```

The launcher's **Auto settings** button runs the last form. For the repository's file it writes no setting: the
launcher keeps its own choices, so the report only suggests them. Close the game before `--apply` or `--undo`.

## What it looks at

Graphics card, its memory and driver, ray-tracing support, PC memory, processor threads, Windows build and the
Direct3D runtime beside the program, screen, and whether NVIDIA's or AMD's upscaler files are there. Something it
cannot find out never triggers a rule.

## What it picks

| Setting | When | How sure |
|---|---|---|
| `VICTORY_MENU_RT=off` | no ray-tracing choice saved, hardware ray tracing (`VICTORY_HW_RT=1`) not turned on | measured on a Radeon RX 9070 XT (the title's ray tracing was 35 to 42 % slower there and drew black and garbled surfaces); a guess on any other card. Indoor light is then only an estimate |
| `VICTORY_MENU_CONSOLE=series-s` | under 11 GB of card memory or under 22 GB of PC memory, and no picture setting saved | a guess, never measured |

A setting already saved in the file is never written over. A written line does go over `--profile`, `--series-s` and
`--res` given at a start, as every saved menu choice does.

Left alone, on purpose: gains already on by default; unified memory (not verified, switch it in the F1 menu);
hardware ray tracing (experimental); frame cap, thread counts and texture room (tried, no gain); upscaling and frame
generation (taste).

## Quality presets

`--apply` writes `victory-presets.txt` beside the settings file: `suggested=<name>` and `<name>.<setting>=<value>`
lines for **quality**, **balanced** and **performance**. They are guesses.

An F1 menu with the QUALITY PRESET line reads the file when it opens and sets the picked preset's rows as if changed
by hand. A build without that line only writes the presets down.

## Files, and taking it back

Beside the settings file: `victory-presets.txt`, `victory-auto.txt` (what was written and why) and
`victory-auto.lock`. `--undo` removes the setting lines it wrote (a line you changed since stays), the presets and the
record. Editing the settings file, any F1 menu line or the menu's RESET override it too.

One limit: a line you set by hand to exactly the value the tool wrote cannot be told from the tool's.
