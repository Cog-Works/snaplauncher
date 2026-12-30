# SnapLauncher

A keyboard launcher for Windows. Press `Alt+Space`, type a few letters, press `Enter`.

![Clipboard history with a preview of the selected clip](docs/clipboard.png)

## What it does

- **Apps, commands and windows:** finds them as you type and ranks what you use most first.
- **Files:** searches Desktop, Documents, Downloads, Pictures, Music and Videos, or the folders you choose.
- **Calculator:** math, percentages and unit conversions, such as `15% of 80` or `10 km to mi`.
- **Clipboard history:** search, pin and paste the text you copied. It stays on your PC, and skips what password managers mark as private.
- **Snippets:** paste saved text, with `{date}`, `{time}`, `{datetime}` and `{clipboard}` filled in.
- **Window placement:** halves, thirds, corners, maximize, center and next display.
- **Web searches and quicklinks:** Google, DuckDuckGo and GitHub to start with, plus your own.
- **Scripts:** `.ps1`, `.bat`, `.cmd`, `.py`, `.js` and `.exe` files in the scripts folder show up as commands.

![A calculation with its result](docs/calculator.png)

## Install

Download the setup from [Releases](https://github.com/Cog-Works/snaplauncher/releases). It needs 64-bit Windows 10 or later and installs for your user only. The blur behind the window needs Windows 11; without it the background is solid.

The setup isn't code-signed, so Windows may warn you before running it.

## Keys

| Key | Action |
|---|---|
| `Alt+Space` | Open or close SnapLauncher |
| `Enter` | Run the selected item's first action |
| `Ctrl+Enter` | Run its second action |
| `Ctrl+K` | Show all its actions |
| `Up` / `Down`, `Page Up` / `Page Down` | Move through the list |
| `Esc` | Clear the search, go back, then close |

If another app already uses `Alt+Space`, open Settings from the tray icon and choose a different shortcut.

## Settings

Run **Open Settings**, or use the tray icon. You can change the shortcut, theme, accent, background, transparency, launch at login and clipboard history. Changes apply right away.

![The settings window](docs/settings.png)

Snippets, quicklinks, web searches, aliases and search folders are in `%APPDATA%\SnapLauncher\config.json`. Run **Edit Config File** to open it, and **Reload** after changing it:

```json
{
  "snippets": [{ "name": "Sign-off", "text": "Best regards,\nSam" }],
  "quicklinks": [{ "name": "Issues", "target": "https://github.com/search?type=issues&q={query}" }],
  "aliases": [{ "alias": "np", "title": "Notepad" }],
  "file_roots": ["D:\\Projects"]
}
```

## Speed

Measured against [Switchblade](https://github.com/anomalyco/switchblade), another native launcher, on the same PC. Lower is better, and the best result is in bold.

| | SnapLauncher | Switchblade 0.1.17 |
|---|---:|---:|
| Hotkey to window on screen | **9.7 ms** | 11.3 ms |
| Key press to updated results | 7.1 ms | **5.9 ms** |
| `Esc` to closed | 8.4 ms | 8.2 ms |
| Launch to first window | 260 ms | 260 ms |
| Memory after use | **26 MB** | 40 MB |
| Dedicated GPU memory | **18 MB** | 72 MB |

<details>
<summary>How this was measured</summary>

- Ryzen 7 9800X3D, GeForce RTX 5080, one 174 Hz display at 100% scaling, December 2026. SnapLauncher was an optimized MSVC build of the 0.2.0 code.
- Opening, typing and closing are averages of 80, 320 and 80 simulated key presses per app, each to the first changed frame that Windows' Desktop Duplication reported. One frame lasts 5.7 ms.
- The two apps took turns, over the same plain window.
- Launch times are rounded averages of 8 runs for SnapLauncher and 6 for Switchblade. Switchblade started in its isolated developer mode.
- Memory is the private working set. Both figures changed between runs: Switchblade's was between 40 and 116 MB over the session.
- Search quality, file indexing and battery use weren't compared. These are our own measurements on one PC, so yours will differ.

</details>

## Build

With [Rust](https://rustup.rs) on Windows:

```sh
cargo run -p snaplauncher
cargo test -- --test-threads=1
```

Quit any running SnapLauncher first: only one can run, and some tests need its place. The tests also use the clipboard.

`packaging/release.sh` builds the setup on Linux. It needs `jq`, `makensis` and the MinGW-w64 toolchain.

| Crate | What it holds |
|---|---|
| `snap-core` | Search, ranking, calculator and config, without any Windows code |
| `snap-win` | Everything that talks to Windows |
| `snaplauncher` | The app and its interface, on [zgx](https://crates.io/crates/zgx) |

The interface uses the Geist fonts, under the [SIL Open Font License](crates/snaplauncher/fonts/OFL.txt).
