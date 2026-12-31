# SnapLauncher

A keyboard launcher for Windows. Press `Alt+Space`, type a few letters, press `Enter`.

![Clipboard history with a preview of a copied image](docs/clipboard.png)

## What it does

- **Apps, commands and windows:** finds them as you type and ranks what you use most first. Windows Settings pages show up too, and a window's actions include **End Task** for an app that has frozen.
- **Files:** searches Desktop, Documents, Downloads, Pictures, Music and Videos, or the folders you choose.
- **Calculator:** math, percentages, units, dates and currencies, such as `15% of 80`, `10 km to mi`, `days until 25 dec`, `today + 45 days` or `50 usd to inr`.
- **Clipboard history:** search, pin and paste the text and images you copied. It stays on your PC, and skips what password managers mark as private. Images take up to 200 MB, plus pinned ones.
- **Emoji and symbols:** search by name and paste.
- **Snippets:** paste saved text, with `{date}`, `{time}`, `{datetime}` and `{clipboard}` filled in.
- **Window placement:** halves, thirds, corners, maximize, center and next display.
- **Web searches and quicklinks:** Google, DuckDuckGo and GitHub to start with, plus your own.
- **Scripts:** `.ps1`, `.bat`, `.cmd`, `.py`, `.js` and `.exe` files in the scripts folder show up as commands. They can ask for input and show their output.
- **Your own shortcuts:** select an app, command, script or quicklink, press `Ctrl+K` and choose **Set Shortcut…**.

![250 US dollars converted to euros, with the date of the rate](docs/calculator.png)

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

Run **Open Settings**, or use the tray icon. You can change the shortcut, theme, accent (including Windows' own accent or any color), frosted glass, transparency, the corner dots and glow and their color, launch at login and clipboard history, and edit snippets, quicklinks and aliases. Changes apply right away.

![The settings window, with shortcuts and appearance](docs/settings.png)

Web searches and search folders are only in `%APPDATA%\SnapLauncher\config.json`, with everything else. Run **Edit Config File** to open it, and **Reload** after changing it:

```json
{
  "snippets": [{ "name": "Sign-off", "text": "Best regards,\nSam" }],
  "quicklinks": [{ "name": "Issues", "target": "https://github.com/search?type=issues&q={query}" }],
  "aliases": [{ "alias": "np", "title": "Notepad" }],
  "file_roots": ["D:\\Projects"]
}
```

### Scripts with input and output

Comments at the top of a script say what it's called, what it asks for (up to three arguments) and whether to show its output:

```powershell
# @snap.title Look Up Host
# @snap.argument1 {"placeholder": "Host name"}
# @snap.argument2 {"placeholder": "Server", "optional": true}
# @snap.mode fullOutput
param([string]$Name, [string]$Server)
Resolve-DnsName $Name
```

Raycast's `@raycast.` names work too. Without `fullOutput`, `compact` or `inline`, a script runs without showing anything.

## What goes online

Both of these can be turned off in Settings, under **Online**:

- **Updates:** once a day it asks GitHub for the latest version, sending its own version number. It only tells you about a new one, and never downloads or installs it.
- **Currency rates:** after you type a conversion, it fetches the European Central Bank's daily rates from [frankfurter.dev](https://frankfurter.dev), at most every 12 hours. What you typed isn't sent.

## Speed

On this PC, SnapLauncher opened sooner and used less memory. Switchblade responded sooner to typing and `Esc`. The median differences for all three keyboard actions were smaller than one display refresh (5.7 ms).

**Build caveat:** The executable extracted from the [SnapLauncher 0.2.1 setup](https://github.com/Cog-Works/snaplauncher/releases/tag/v0.2.1) exited before showing a window on this PC (`0xC0000005`), even with a fresh profile. The numbers below are for an MSVC build from the same tag, **not the setup build**. Switchblade is the [0.1.22 Windows x64 release](https://github.com/anomalyco/switchblade/releases/tag/v0.1.22).

| Measurement | SnapLauncher 0.2.1 (MSVC) | Switchblade 0.1.22 |
|---|---:|---:|
| Hotkey to first visible change (median / p95) | 11.2 / 13.9 ms | 13.1 / 15.4 ms |
| Typing to first change in the results area (median / p95) | 8.0 / 11.2 ms | 5.0 / 8.1 ms |
| `Esc` to first visible change (median / p95) | 9.1 / 13.1 ms | 6.7 / 12.5 ms |
| Process start to visible foreground window (median) | 229 ms | 295 ms |
| Private working set after use (runs 1, 2) | 42.9, 23.7 MiB | 185.4, 114.0 MiB |
| Dedicated GPU memory after use (runs 1, 2) | 38.1, 23.9 MiB | 104.3, 104.3 MiB |
| Executable size as tested | 16.91 MiB | 14.67 MiB |

<details>
<summary>How this was measured</summary>

- December 31, 2026. Windows 11 Pro build 26300, Ryzen 7 9800X3D, GeForce RTX 5080 and integrated AMD graphics. One 3440 × 1440 display at 174 Hz and 100% scaling.
- SnapLauncher: `cargo build --locked --profile dist -p snaplauncher` on [tag v0.2.1](https://github.com/Cog-Works/snaplauncher/tree/v0.2.1) with Rust 1.100.1 (`x86_64-pc-windows-msvc`). Both apps used separate test profiles and the same folder of 1,000 empty text files. Switchblade ran with `--dev` to isolate it from the installed copy and skip onboarding and updates.
- The apps took turns over a plain window in this order: SnapLauncher, Switchblade, Switchblade, SnapLauncher. Each run used a new process, two warm-up cycles, then 40 measured cycles. Each cycle opened with `Ctrl+Alt+J`, typed `N` or `C`, pressed Backspace, typed `S` or `W`, pressed Backspace and closed with `Esc`.
- Windows Desktop Duplication timed `SendInput` to the first changed frame in a 300 × 150 pixel region below the search box. That's visual feedback, not the time to finish searching or close completely. Per app: 80 opens, 320 typing or deletion events and 80 closes. The p95 is the 95th percentile by nearest rank.
- Startup was a separate test: eight new processes per app with warm filesystem caches, using `SNAPLAUNCHER_SHOW=1` or `--show`. Memory readings are for the tested process with the panel hidden, two seconds after each run. They varied between runs.
- [Raw samples and executable SHA-256 hashes](docs/benchmark-2026-12-31.json). These tests don't measure search quality, indexing speed or battery use.

</details>

## Build

With [Rust](https://rustup.rs) on Windows:

```sh
cargo run -p snaplauncher
cargo test -- --test-threads=1
```

Quit any running SnapLauncher first: only one can run, and some tests need its place. The tests also use the clipboard.

To build the installer, run `pwsh -File packaging/release.ps1` on 64-bit Windows with Rust MSVC, PowerShell 7.4+, NSIS and 7-Zip. The script extracts the packaged launcher into a temporary directory and checks that it opens with a fresh profile. Quit SnapLauncher first and run the check from an account without SnapLauncher set to launch at login.

| Crate | What it holds |
|---|---|
| `snap-core` | Search, ranking, calculator and config, without any Windows code |
| `snap-win` | Everything that talks to Windows |
| `snaplauncher` | The app and its interface, on [zgx](https://crates.io/crates/zgx) |

The interface uses the Geist font, under the [SIL Open Font License](crates/snaplauncher/fonts/OFL.txt).
