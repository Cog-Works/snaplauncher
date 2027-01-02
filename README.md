# SnapLauncher

A keyboard launcher for Windows. Press `Alt+Space`, type a few letters, press `Enter`.

![Clipboard history with a preview of a copied image](docs/clipboard.png)

## What it does

- **Apps, commands and windows:** finds them as you type and ranks what you use most first. Windows Settings pages show up too. Window actions include **Minimize**, **Always on Top**, **Full Screen**, **Move to Display** and **End Task** for an app that has frozen. A **Processes** view lists running processes and can end any of them.
- **Files:** searches Desktop, Documents, Downloads, Pictures, Music and Videos, or the folders you choose, keeping up with changes live and skipping excluded folders. Results also appear in the main search. Actions include **Open With**, **Copy to Folder…**, **Move to Folder…**, **Compress to ZIP**, **Delete** (to the Recycle Bin) and **Run as Administrator**. Narrow a file search with `*.pdf`, `ext:docx`, `size:>=2mb`, `modified:7d` and `in:Projects`, and preview text files before opening them.
- **Browser and recent files:** Chrome, Edge, Brave and Chromium bookmarks, open tabs and history, plus recent documents, show up in the main search.
- **Calculator:** math, percentages, units, dates, variables and currencies, such as `15% of 80`, `10 km to mi`, `x = 12 + 3`, `days until 25 dec`, `today + 45 days`, `50 usd to inr`, `1 usd to btc`, `50 usd to inr on 2024-01-02` or `255 to hex`. It also has bitwise and base conversions and a **Calculator History** view.
- **Clipboard history:** search, pin, edit and paste the text, images and files you copied, up to 200 MB of images plus pinned ones. Undo removes with `Ctrl+Z` or **Restore Deleted Clips**. It skips what password managers mark as private and apps you list, and can clear what it copied after a set time.
- **Emoji and symbols:** search by name and paste, with skin-tone choices under `Ctrl+K`.
- **Snippets:** paste saved text, with `{date}`, `{time}`, `{datetime}` and `{clipboard}` filled in. `{prompt:Label}` asks for a value when pasting, `{prompt:Label?}` makes it optional, and `{|}` sets where the cursor lands.
- **Pins:** choose **Pin to Top** in `Ctrl+K` on any app, command, file or snippet to keep it at the top of the empty launcher.
- **Window placement:** halves, thirds, corners, maximize, center and next display.
- **Window layouts and macros:** **Save Window Layout** remembers the positions and sizes of the open windows; typing the layout's name and pressing `Enter` moves them back. Macros in `config.json` chain **open**, **url**, **script**, **paste** and **wait** steps under a name and keywords.
- **Web searches and quicklinks:** Google, DuckDuckGo and GitHub to start with, plus your own.
- **Scripts and plugins:** `.ps1`, `.bat`, `.cmd`, `.py`, `.js` and `.exe` scripts ask for input (up to ten arguments), stream output while running, can time out, and run silently in the background. Scripts and plugin commands can also be defined in `config.json` and plugin manifests.
- **Your own shortcuts:** select an app, command, script or quicklink, press `Ctrl+K` and choose **Set Shortcut…**. If Windows refuses a shortcut because another app uses it, Settings shows a **Try Again** button.
- **Processes:** a **Processes** view shows running apps and background processes with memory use. **End Process** stops them.
- **System controls:** **Brightness Up/Down**, **Wi-Fi**, **Bluetooth**, **Night Light** and **Display Off**, plus `volume 40` and `brightness 60` for an exact level, media keys (**Play/Pause**, **Next Track**, **Previous Track**, **Stop Media**), **Mute Microphone**, **Next Audio Output**, saved Wi-Fi profiles (**Connect to Wi-Fi "name"**), power modes (**Power Saver**, **Balanced**, **High Performance**) and virtual desktops (**Left**, **Right**, **New**, **Close**). Night Light falls back to its Settings page when Windows has no stored Night Light state yet. Brightness applies to the monitor under the cursor.
- **Timers and notes:** `timer 5m Tea` and `remind 10m Stand up` count down and notify you when they finish; the **Timers** view lists and cancels them. **Add Quick Note** saves short notes that stay searchable, copyable and deletable from **Quick Notes**.
- **Tools:** text transforms right in the search box (`upper:`, `lower:`, `title:`, `trim:`, `json:`, `urlenc:`, `urldec:`, `b64enc:`, `b64dec:`, `sha256:`, `sha1:`, `md5:`), a password generator (`password` or `password 24`), **Color Picker**, **Screenshot Region**, **Screenshot Window**, **Screenshot Full Screen**, **OCR Clipboard Image** (extracts text from a copied picture and copies it) and **Annotate Clipboard Image** (opens it in Paint).
- **Accessibility:** **Reduced motion** turns off non-essential animations and **High contrast** uses a high-contrast palette, both under **Settings** > **Accessibility**.
- **Localization:** English, Spanish, German and French are built in, and custom language packs are supported (see **Languages** below).

![250 US dollars converted to euros, with the date of the rate](docs/calculator.png)

## Install

Download the setup from [Releases](https://github.com/Cog-Works/snaplauncher/releases). It needs 64-bit Windows 10 or later and installs for your user only. The blur behind the window needs Windows 11; without it the background is solid.

The setup opens a small SnapLauncher-styled window that checks what is already installed. On a fresh PC it offers **Install**. If an older version is installed it says **Update SnapLauncher**, shows the version it is updating from and the **What's new** notes for the new version, then updates with one click. Reinstalling the current version offers **Reinstall**; if a newer version is already installed, setup leaves it alone. Your settings, scripts and clipboard history are kept either way. The same silent switches as before (`/VERYSILENT`, `/SILENT`, `/DIR=`, and so on) still work for winget, Scoop and scripted installs.

The setup is code-signed when the build has signing credentials (see **Build** below); otherwise Windows may warn you before running it.

For a portable copy, put `portable.txt` (or an empty `portable` folder) next to `snaplauncher.exe`, or start it with `--portable`. SnapLauncher then keeps its settings, clipboard history, notes and timers in a `data` folder beside the executable instead of `%APPDATA%\SnapLauncher`.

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

## Command line and links

`snaplauncher.exe` passes these to the running launcher, so they work from a terminal, a shortcut or a script:

| Argument | Does |
|---|---|
| `--show` | Open SnapLauncher |
| `--search <query>` | Open it with the query typed |
| `--run <name>` | Run the app, command, script or quicklink with that name |
| `--open <target>` | Open a path or URL |
| `--settings` | Open Settings |
| `--quit` | Quit SnapLauncher |

The same actions work as `snaplauncher://` links: `snaplauncher://show`, `snaplauncher://settings`, `snaplauncher://search?q=...`, `snaplauncher://run?name=...` and `snaplauncher://open?target=...`. The setup registers the `snaplauncher://` protocol for your user.

## Settings

Run **Open Settings**, or use the tray icon. You can change the shortcut, theme, accent (including Windows' own accent or any color), frosted glass, transparency, background color, text size and font, a light/dark schedule, window size and which display the launcher opens on, launch at login, clipboard history (including files, images, clear-after time and skipped apps), and edit snippets, quicklinks, aliases, web searches, search folders, excluded folders and clipboard skipped apps. Changes apply right away, except window size, display, text size and custom font files, which take effect after restart. You can also export, import and reset settings, and sync through a folder. **Accessibility** turns off non-essential motion and forces a high-contrast palette. **Sync** encrypts shared files with a passphrase and keeps a chosen number of backup copies. **Online** sets the update channel (Stable or Beta) and policy (Notify, Automatic or Manual), checks for updates right away with **Check Now**, and rolls back to the previous version after an update.

![The settings window, with shortcuts and appearance](docs/settings.png)

Everything else is in `%APPDATA%\SnapLauncher\config.json`. Run **Edit Config File** to open it, and **Reload** after changing it:

```json
{
  "snippets": [{ "name": "Sign-off", "text": "Best regards,\n{prompt:Name}{|}" }],
  "quicklinks": [{ "name": "Issues", "target": "https://github.com/search?type=issues&q={query}" }],
  "aliases": [{ "alias": "np", "title": "Notepad" }],
  "web_searches": [{ "name": "Google", "target": "https://www.google.com/search?q={query}" }],
  "file_roots": ["D:\\Projects"],
  "file_excludes": ["D:\\Projects\\node_modules"],
  "pinned": ["app:shell:AppsFolder\\Notepad"],
  "clipboard": { "clear_after_seconds": 30, "excluded_apps": ["keepass.exe"] },
  "window": { "width": 750.0, "height": 480.0, "display": "cursor" },
  "appearance": { "font": "C:\\Windows\\Fonts\\segoeui.ttf", "font_scale": 1.0 },
  "accessibility": { "reduced_motion": false, "high_contrast": false },
  "online": { "updates": true, "currency": true, "channel": "stable", "update_policy": "notify" },
  "sync": { "folder": "D:\\OneDrive\\SnapLauncher", "clipboard": false, "encrypted": false },
  "backup_rotation": 3,
  "window_presets": [{ "name": "Work", "windows": [{ "exe": "Notepad.exe", "x": 100, "y": 100, "width": 800, "height": 600 }] }],
  "macros": [{ "name": "Morning", "keywords": ["start"], "steps": [
    { "action": "open", "value": "D:\\Work", "wait_ms": 0 },
    { "action": "url", "value": "https://example.com", "wait_ms": 0 }
  ] }]
}
```

`update_policy` can be `notify`, `automatic` or `manual`. `online.channel` is `stable` or `beta`. A macro step's `action` is `open`, `url`, `script`, `paste` or `wait`, and `wait_ms` delays that step. Each saved window in a layout preset carries its executable name, title, position and size.

### Scripts with input and output

Comments at the top of a script say what it's called, what it asks for (up to ten arguments), whether to show its output, its timeout and icon or keywords:

```powershell
# @snap.title Look Up Host
# @snap.argument1 {"placeholder": "Host name"}
# @snap.argument2 {"placeholder": "Server", "optional": true}
# @snap.mode fullOutput
# @snap.timeout 30
# @snap.keywords dns, lookup
param([string]$Name, [string]$Server)
Resolve-DnsName $Name
```

Raycast's `@raycast.` names work too. Modes are `fullOutput`, `compact`, `inline`, `silent` and `background` (runs without showing a window). Without one, a script runs silently.

An argument can be a JSON object with `placeholder`, `optional`, `type` and, for `select`, `options`. Types are `text`, `file`, `folder`, `select`, `checkbox` and `date`; a plain string works as a placeholder. `@snap.notify` (or `@snap.notify true`) shows a notification with the exit code when the script finishes.

Script output lines can ask SnapLauncher to act: `::copy::text`, `::open::https://example.com`, `::notify::Title::Body` and `::chain::Another Script`.

Scripts can also be defined in `config.json` under `custom_scripts`: each has `name`, `path`, optional `arguments`, `keywords`, `icon` (an emoji or a file path), `output`, `background`, `working_dir`, `environment` and `timeout_seconds`.

### Plugins

A plugin is a folder in `%APPDATA%\SnapLauncher\plugins\<name>\` with a `plugin.json`:

```json
{
  "name": "My Tools",
  "version": "1.0.0",
  "description": "Commands from a folder",
  "update_url": "https://example.com/my-tools.zip",
  "permissions": ["notify"],
  "commands": [
    { "name": "Look Up Host", "path": "lookup.ps1", "output": true, "notify": true,
      "arguments": [{ "placeholder": "Host name", "type": "text" },
                    { "placeholder": "Record", "type": "select", "options": ["A", "AAAA"] }],
      "keywords": ["dns"] }
  ]
}
```

Plugin commands are added to search with the plugin name as a keyword. Relative paths in commands resolve against the plugin folder. Commands take the same typed `arguments` as scripts and can set `notify`, `background`, `working_dir`, `environment`, `timeout_seconds` and the `::copy::`, `::open::`, `::notify::` and `::chain::` output lines.

Use **Install Plugin** to install from a `.zip` URL, a local `.zip` or an unpacked folder. **Update Plugins** checks each installed plugin's `update_url` and replaces it when `version` is newer. Installing shows any `permissions` the plugin lists.

### Sync and backup

Set a **Sync folder** in Settings (for example a OneDrive or Dropbox folder) to keep settings, usage and optionally clipboard history in sync across PCs. SnapLauncher pushes changes as they happen and picks up newer files while it runs. When two PCs change the same data, lists such as snippets, quicklinks, aliases, scripts, shortcuts and window layouts are merged by name, and clipboard history and usage are merged too, so neither side is overwritten. Turn on **Encrypt sync files** and set a passphrase to encrypt every synchronized file; the passphrase stays on each PC and is never synced. **Backup copies to keep** controls how many rotating local backups stay in the data folder. **Sync Now** syncs immediately. **Export Settings…** and **Import Settings…** save or restore settings, clipboard history and usage as one JSON backup. **Reset Settings…** restores defaults.

### Languages

English, Español, Deutsch and Français are built in. Choose one in **Settings**, under **General**, then restart SnapLauncher to apply it.

For another language, save a JSON file at `%APPDATA%\SnapLauncher\languages\<code>.json` that maps English interface text to your own:

```json
{
  "Settings": "Nastavení",
  "Open": "Otevřít"
}
```

Set `"language"` to that `<code>` in `%APPDATA%\SnapLauncher\config.json`, then restart. Text not listed in the file stays in English.

## What goes online

Both of these can be turned off in Settings, under **Online**:

- **Updates:** once a day it asks GitHub for the latest version, sending its own version number. On the **Stable** channel it follows the latest release; on **Beta** it also considers prereleases. When a new version exists, the update row says **Update SnapLauncher to {version}** and shows that release's changelog in the preview panel. **Download and Install** runs the setup only after the download matches the release's SHA-256 checksum. The update policy **Notify** waits for you, **Automatic** downloads, verifies and installs by itself, and **Manual** never checks on its own; press **Check Now** in Settings to ask. After an update, **Roll Back Previous Version** (or **Roll back to {version}** in Settings) restores the copy saved before it. The update row and rollback command appear only when a newer version or saved previous version exists.
- **Currency rates:** after you type a conversion, it fetches the European Central Bank's daily rates from [frankfurter.dev](https://frankfurter.dev) (and cryptocurrency prices from CoinGecko for coin conversions), at most every 12 hours. What you typed isn't sent.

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

To build the installer, run `pwsh -File packaging/release.ps1` on 64-bit Windows with Rust MSVC and PowerShell 7.4+. The script downloads and verifies a pinned Inno Setup compiler when one isn't on `PATH`, reads the current version's section from `CHANGELOG.md`, compiles the Inno Setup installer, and builds the SnapLauncher setup window (`crates/setup`) with that installer embedded inside it. It then installs the setup silently into a temporary folder, checks that the packaged launcher opens with a fresh profile, and uninstalls it. Run the check from an account without SnapLauncher installed, running or set to launch at login (or pass `-SkipSetupTest` while developing).

Set `SIGN_PFX_BASE64` (a base64-encoded PKCS#12 code-signing certificate) and `SIGN_PFX_PASSWORD` to sign both `snaplauncher.exe` and the setup with `signtool` and an RFC 3161 timestamp; both signatures are verified, and a signing failure stops the build. Without those variables the script warns and builds an unsigned copy. The script also renders three winget manifest files and a Scoop manifest into `target/x86_64-pc-windows-msvc/dist/winget` and `dist/scoop`, and the release workflow uploads them as artifacts.

| Crate | What it holds |
|---|---|
| `snap-core` | Search, ranking, calculator and config, without any Windows code |
| `snap-win` | Everything that talks to Windows |
| `snaplauncher` | The app and its interface, on [zgx](https://crates.io/crates/zgx) |
| `snaplauncher-setup` | The branded setup window that embeds and runs the Inno Setup installer |

The interface uses the Geist font, under the [SIL Open Font License](crates/snaplauncher/fonts/OFL.txt).
