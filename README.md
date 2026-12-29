# TinyMacro

A small macro recorder for games on Windows. Record keyboard and mouse, replay it, and re-record only the part that went wrong.

![TinyMacro](assets/preview.png)

## Features

- Split a recording into segments and redo any one of them
- Play everything, one segment, or from a segment onwards
- Loop a set number of times or forever, with a pause between runs
- Playback speed
- Mouse as raw movement (camera control) or screen coordinates
- Plain-text `.macro` files you can edit by hand
- Written in Rust, UI in [GPUI](https://www.gpui.rs/) by the creators of Zed

## Download

Get `tinymacro.exe` from [Releases](https://github.com/ix1le/TinyMacro/releases). No installer.

The exe is not code-signed, so Windows SmartScreen may warn you on first launch: **More info → Run anyway**.

## Usage

| Key | Action |
|-----|--------|
| `F8` | Start / stop recording |
| `F9` | Start a new segment while recording |
| `F10` | Start / stop playback |

Hotkeys can be changed in Settings, including combos like `Ctrl+F8`.

The Record and Play buttons count down before starting, so you have time to switch to the game. Hotkeys start immediately.

**Only** plays one segment once. **From** starts at the selected segment and counts that pass toward the repeat limit. Later passes play the full macro.

TinyMacro restores the current draft on launch. If a new recording would replace unsaved changes, choose which recording to keep after it finishes. Before opening another macro, TinyMacro asks what to do with unsaved changes. If the file changed on disk, save a copy or reopen it.

## Macro format

```
repeat 0                  # 0 = forever
interval 0.5              # pause between runs, in minutes
interval_from_start no    # yes = count the pause from the start of a run

[segment "Segment 1"]  pause_before 0
at 0.0 hold w 2.5         # hold W for 2.5 s
at 0.5 hold lshift 1      # Shift while W is still held
at 3.0 hold mouse_left 0.05
at 3.5 wheel -120         # one notch down

at 4.0 mouse_path rel     # raw mouse movement
    0.2  +150  0          # take 0.2 s to move 150 right
    0.3  0     -40        # then 0.3 s to move 40 up
end

[segment "Segment 2"]  pause_before 1.5
at 0.0 mouse_path abs     # screen coordinates
    0.0  960  540         # jump to this point
end
at 0.1 down mouse_left
at 0.1 mouse_path abs
    0.0  960  540
    0.4  1200 300         # glide here in 0.4 s
end
at 0.5 up mouse_left
```

**Time** is in seconds. `at` counts from the start of the segment. Full runs include `pause_before` on the first segment and `pause_after` on the last, even with `interval 0`. **From** skips the initial wait. **Only** skips both surrounding pauses.

**Actions**

| Action | Meaning |
|--------|---------|
| `hold <key> <seconds>` | Press, wait, release |
| `down <mouse button>` / `up <mouse button>` | Press or release at this point in the recorded sequence |
| `wheel <amount>` | Scroll; `120` is one notch up, `-120` one notch down |
| `mouse_path rel` … `end` | Each line is `seconds x y`: an offset from the previous position |
| `mouse_path abs` … `end` | Each line is `seconds x y`: a point on the screen |

**Keys**

- Letters, digits, `f1`–`f12`
- `esc` `tab` `enter` `space` `backspace` `capslock`
- `lshift` `rshift` `lctrl` `rctrl` `lalt` `ralt` `lwin` `rwin` `menu`
- `up` `down` `left` `right` `home` `end` `pageup` `pagedown` `insert` `delete`
- `minus` `equals` `lbracket` `rbracket` `semicolon` `quote` `grave` `backslash` `comma` `period` `slash`
- `num0`–`num9` `numdot` `numenter` `numplus` `numminus` `nummul` `numdiv` `numlock`
- `printscreen` `scrolllock`
- `mouse_left` `mouse_right` `mouse_middle` `mouse_x1` `mouse_x2`
- Any other key by scan code: `sc_56`, or `sc_e0_1c` for extended keys

## Good to know

- Windows pointer speed and acceleration can affect relative movement in apps that use the desktop cursor. Choose **Screen coordinates** for precise desktop clicks.
- Screen coordinates mode does not rescale: a macro recorded at one resolution will miss on another
- If the game runs as administrator, run TinyMacro as administrator too
- Some anti-cheats block or ban simulated input. Check the game's rules first

Settings and macros are stored in `%APPDATA%\TinyMacro`.

## Build

You need a recent stable Rust, MSVC Build Tools and the Windows SDK.

```
cargo build --release
```

The result is `target\release\tinymacro.exe`.

Windows only. It has not been tested on Linux and will not build there.
