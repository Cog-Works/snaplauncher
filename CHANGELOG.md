# Changelog

## 0.7.0

- New SnapLauncher setup window that looks like the app: dark and branded, with the SnapLauncher mark.
- When SnapLauncher is already installed, setup says **Update SnapLauncher**, shows the version it is updating from and **What's new** for the new version, then updates with one click.
- Reinstalling the current version offers **Reinstall**; a newer installed version is left alone. Your settings, scripts and clipboard history stay.

## 0.6.0

- Tools in the search box: text transforms (`upper:`, `lower:`, `title:`, `trim:`, `json:`, `urlenc:`, `urldec:`, `b64enc:`, `b64dec:`, `sha256:`, `sha1:`, `md5:`), a password generator (`password`, `password 24`), **Color Picker**, **Screenshot Region**, **Screenshot Window**, **Screenshot Full Screen**, **OCR Clipboard Image** and **Annotate Clipboard Image**.
- Timers and reminders (`timer 5m Tea`, `remind 10m Stand up`) with notifications when they finish, and Quick Notes you can search, copy and delete.
- System controls: `volume 40` and `brightness 60` for exact levels (brightness applies to the monitor under the cursor), media keys, **Mute Microphone**, **Next Audio Output**, saved Wi-Fi profiles, power modes and virtual desktops.
- Smarter search: Chrome, Edge, Brave and Chromium bookmarks, open tabs and history, recent documents, file filters (`*.pdf`, `ext:`, `size:>=2mb`, `modified:7d`, `in:`) and file previews.
- Window layouts: **Save Window Layout** remembers open windows and restoring by name moves them back. Macros in `config.json` chain open, URL, script, paste and wait steps.
- Plugins: typed arguments (text, file, folder, select, checkbox, date), install from a `.zip` URL or local folder or zip, updates from `update_url` with version checks, permissions shown at install, notifications and script output actions (`::copy::`, `::open::`, `::notify::`, `::chain::`).
- Sync: encrypted sync files with a passphrase, merged settings and history when two PCs change the same data, and rotating local backups.
- Updates: choose the Stable or Beta channel and Notify, Automatic or Manual policy, check right away with **Check Now**, and roll back to the previous version.
- Command line and `snaplauncher://` links: `--show`, `--search`, `--run`, `--open`, `--settings`, `--quit` and matching URIs, registered by the setup.
- Accessibility: reduced motion and a high-contrast palette.
- Portable mode: `portable.txt` or a `portable` folder beside the executable, or the `--portable` switch, keeps settings, clipboard history, notes and timers in `<exe folder>\data`.
- Release builds can be code-signed with `SIGN_PFX_BASE64` and `SIGN_PFX_PASSWORD`; the release script also generates winget and Scoop manifests.

## 0.5.1

- New custom installer built with Inno Setup: dark modern wizard, branded icon, per-user install with a Start Menu shortcut, and a proper uninstall entry in Settings > Apps.
- When SnapLauncher is already installed, setup now offers Update instead of Install, keeps your settings, scripts and clipboard history, and shows the changelog for the new version before updating.
- Upgrading replaces the old NSIS setup and removes its leftover uninstaller and registry entry.
- The in-app update row now says Update and shows the latest release changelog in the preview panel.

## 0.5.0

- Clipboard history for copied files, text editing, restore after delete, clear-after timer, per-app skip list, snippet prompts and cursor placement.
- Live file search with exclusions, content search, recent files, pinning, Open With, Recycle Bin delete, copy/move to folder and ZIP compression.
- Scripts with custom definitions, unlimited arguments, streaming output, timeouts, background mode, and plugin folders with manifests.
- Processes view with End Process, more window actions, launcher size and display options, brightness, Wi-Fi, Bluetooth, Night Light and Display Off commands.
- Calculator variables, programmer conversions, history, historical and cryptocurrency rates, emoji skin tones.
- Settings editors for searches, folders, exclusions and clipboard skip apps; backup import/export/reset, sync, custom font, text scale and light/dark schedule; localized UI.
- Verified in-app update download and install.

## 0.4.0

- Windows Settings pages, End Task, calculator dates, emoji and symbol picker, Settings editors for snippets/quicklinks/aliases, shortcuts for any item, scripts with arguments and output, clipboard images, update checks, and currency conversion.
