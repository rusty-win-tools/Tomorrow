<p align="center"><img src="docs/images/banner.svg" width="100%" alt="Rusty Tomorrow: Remember tasks when a device, network or project returns"></p>
<h1 align="center"><img src="docs/images/icon.svg" width="40" height="40" align="middle" alt=""> Rusty Tomorrow</h1>
<p align="center">
  <a href="https://github.com/rusty-win-tools/Tomorrow/actions/workflows/windows.yml"><img src="https://github.com/rusty-win-tools/Tomorrow/actions/workflows/windows.yml/badge.svg?branch=main" alt="Windows CI and release"></a>
  <a href="https://github.com/rusty-win-tools/Tomorrow/actions/workflows/security.yml"><img src="https://github.com/rusty-win-tools/Tomorrow/actions/workflows/security.yml/badge.svg?branch=main" alt="Repository security"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>
<p align="center"><a href="#windows-downloads">Install</a> &middot; <a href="#set-a-reminder">Set a reminder</a> &middot; <a href="#startup-and-privacy">Privacy</a> &middot; <a href="#build">Build</a> &middot; <a href="https://github.com/rusty-win-tools/Tomorrow/blob/main/docs/images/icon.ico?raw=true">Windows icon</a></p>

Tomorrow shows a local reminder when a device arrives, a project folder opens in File Explorer, or Windows connects to a network. It can also remind you to check an external backup or show unfinished tasks from a project you choose. These are **state transitions**, not scheduled alarms.

## Windows downloads

Choose the download that matches **Settings > System > About > System type**. No GitHub account is required.

| Your PC | Installer | Portable |
| --- | --- | --- |
| Intel or AMD (x64) | [Install x64](https://github.com/rusty-win-tools/Tomorrow/releases/latest/download/Tomorrow-windows-x64.msi) | [x64 ZIP](https://github.com/rusty-win-tools/Tomorrow/releases/latest/download/Tomorrow-windows-x64.zip) |
| Windows on Arm (ARM64) | [Install ARM64](https://github.com/rusty-win-tools/Tomorrow/releases/latest/download/Tomorrow-windows-arm64.msi) | [ARM64 ZIP](https://github.com/rusty-win-tools/Tomorrow/releases/latest/download/Tomorrow-windows-arm64.zip) |

- **Installer:** Close the app before updating. Run the MSI, then open **Rusty Tomorrow** from Start. It installs for your account only. Uninstall in **Settings > Apps** without removing your data or portable copies.
- **Portable:** Extract the **entire ZIP** into a new folder and run `Tomorrow.exe`. Keep `rusty-tomorrow-engine.exe`, the runtime, resources and subfolders together.

Both formats contain the WinUI 3 app, its local Rust engine, .NET and the Windows App SDK.
`Tomorrow.exe` alone is not a portable copy. To check the download in PowerShell, run
`Get-FileHash .\Tomorrow-windows-x64.msi -Algorithm SHA256`, replacing the filename with your MSI or ZIP.
Compare the hash with the entry in [SHA256SUMS.txt](https://github.com/rusty-win-tools/Tomorrow/releases/latest/download/SHA256SUMS.txt) from the same release.

## Set a reminder

1. Select **New reminder** and enter a message. Choose a target from the live Windows list or enter it directly. **Live now** also lets you start from an existing context.
2. Save. The first successful check is a baseline: something already present must disappear and return. Failed checks are shown and do not count as a disconnect. Minimize Tomorrow to keep watching; closing it stops monitoring.
3. A matching change restores a minimized window, flashes the taskbar and requests the Windows information sound. The **Alerts** page retains unhandled reminders. Sound and taskbar behavior depend on Windows.
4. **Snooze** resurfaces an alert after 10 minutes or one hour. Ordinary reminders can return even if the context has gone away; backup and project reviews wait for the matching context to be present after the timer ends. **Rearm** waits for a new arrival. **Dismiss** pauses the rule until you rearm it. Double-click a reminder to edit, or right-click for actions. Editing only the text preserves the state; changing the target rearms it. Deletion requires confirmation.

**Shortcuts:** Ctrl+N compose · Ctrl+Enter save · Ctrl+F find/filter · F5 recheck Windows · Ctrl+B toggle sidebar. Drop a folder to start a draft. The sidebar switches themes.

## Verify an external backup

1. Connect the backup drive. Choose **New reminder → Backup drive** or **Live now → Backup drive**. Select the mounted volume by its current drive letter and Windows volume ID. Set **Review every** to 1–365 days (default 30), customize the reminder if useful and save.
2. The first review is due on the next reconnection. **Reminders** shows the last verification and when the next one is due. Becoming due while continuously connected is not an arrival. Reconnecting before the due time does not alert.
3. Review the latest result in your backup software and test a restore yourself. With the same volume connected, select **Mark verified…** and confirm. Tomorrow records the current time and rearms the review. This also works from the selected reminder if you already checked it before the first alert. Snoozing or rearming never counts as verification.

Tomorrow uses only Windows mount and storage metadata for this feature. It does **not** inspect backup contents, handle credentials, run backups or certify recoverability. A review follows the volume GUID on this PC, not a drive letter or name. A different disk reusing the letter won't match. Reformatting or repartitioning can change the GUID; select the new volume to start fresh. Changing just the interval retains your last check. Multiple volumes on a disk are separate targets.

## Return to unfinished Markdown tasks

1. Choose **New reminder → Markdown tasks**. Browse to a local project subfolder or select it from **Live now**. Dropping a folder starts an ordinary folder draft; switch to **Markdown tasks** to keep that path. Check **Allow read-only Markdown scans in this folder** and save. Changing the path requires fresh consent. Ordinary **Folder** reminders never scan files.
2. Leave the exact project folder in Explorer and return after a check. Tomorrow scans once on that return, not on each poll or edit. An unfinished list item such as `- [ ] Compare the designs` appears in **Alerts** with the relative filename and line. Checked items and fenced code examples are ignored. An empty result does not raise an alert. One rule per project groups all matches; repeated observations and open alerts don't generate duplicate prompts.
3. Select a source link, review the path and line, and confirm to open the file in **Windows Notepad**. The link rechecks scope and the task before opening; it does not automatically jump to the line. The adjacent copy button copies the full `path:line` for another editor. Tomorrow never changes a checkbox or writes to your notes.
4. After editing in your own editor, choose **Recheck tasks** to update the alert without a new prompt. A complete check finding no unfinished tasks clears it; an incomplete check keeps it available for retry. **Rearm** requests another check on the next return, even for unchanged tasks. **Dismiss** stops future checks until rearmed; delete the reminder to remove the opt-in. Active alerts are reread after restart, and snoozed projects are rescanned when the snooze expires with the folder open.

Scans run on a background thread and read UTF-8 `.md` and `.markdown` files. Task previews use up to 280 characters of the checkbox line. Limits per scan: six subfolder levels, 128 directories, 4,096 entries, 128 notes, 256 KiB per note, 4 MiB total including ignore rules, 100 tasks and a three-second cooperative time budget. An individual Windows I/O call can take longer. The reminder reports skipped items, scan limits or errors; use a narrower project if necessary.

Local `.gitignore`, `.ignore` and `.tomorrowignore` patterns apply from the chosen folder down, including nested rules and negations. No parent or global configuration is read. Unreadable or invalid ignore files block that subtree (limits: 32 KiB, 512 lines, 1,024 bytes per line). Hidden, system, offline and dot-prefixed entries, generated directories such as `node_modules`, `target`, `dist`, `build`, `vendor`, `bin`, `obj` and `__pycache__`, files with multiple hard links, and reparse points such as symlinks and junctions are skipped. Drive roots, network shares and roots reached through links are unsupported.

## What counts as a match?

| Trigger | Windows signal and limitations |
| --- | --- |
| Device | Configuration Manager's **present** Plug and Play device instance IDs. Names are for display only. Use the full instance ID. Devices without serials can have port-specific IDs. A paired or virtual device that Windows always reports present cannot generate a new arrival. |
| Folder | The exact, case-insensitive absolute path reported by Explorer's Shell Windows automation interface. Browse, drop or type the folder. Subfolders, editing a file, another application opening the directory, and virtual shell views do not count. Only windows/tabs exposed by Explorer are visible. Aliases, junctions and alternate path spellings are not resolved. |
| Network | Windows Network List Manager connected profiles, including wired networks. Select a live office profile to match its GUID, even if its name changes. Typing a profile name instead matches any profile of that name, case-insensitively, not a substring. A profile name is not proof of trust. No Internet access test is used. |
| Backup drive | A mounted removable volume, or a fixed disk Windows reports as USB, with a drive letter and a volume GUID. If missing, check that it is mounted, unlocked and reported as removable or USB; some controllers do not expose a usable bus type. |
| Markdown tasks | The same exact Explorer-folder transition as **Folder**, followed by a scoped scan of the selected local project. Opening an editor or just changing a file does not trigger it. |

Only armed ordinary rules, unpaused reviews and the currently inspected source are sampled, about every two seconds per source, on background threads. Brief transitions between checks, arrivals while closed, and openings of additional windows for a folder already present can be missed. Monitoring resumes with a fresh baseline at launch. Saved alerts and snoozes survive restarts.

## Startup and privacy

**Settings → Start at sign-in** is off by default. Choose **Enable** and confirm to opt in. At sign-in, Tomorrow minimizes when it recognizes a startup launch unless alerts are waiting. Closing it still stops monitoring.

- **Microsoft Store (MSIX):** Tomorrow uses the Windows startup task for this package, not the Run registry key. Turn it off in Tomorrow or use **Windows Settings → Apps → Startup**. If you turn it off in Windows or Task Manager, only you can re-enable it there. Select **Recheck** in Tomorrow after changing it in Windows. A policy-controlled setting is read-only.
- **Portable:** Confirmation adds a quoted `--startup` command for this executable under your `Software\Microsoft\Windows\CurrentVersion\Run` key as `Rusty Tomorrow`. Turn it off before moving or deleting the executable. Tomorrow refuses to replace or remove another command with the same name. Windows policy or Startup Apps settings can prevent launch.

Plaintext data stays under `%LOCALAPPDATA%\Rusty\Tomorrow.WinUI`. Ordinary rules keep the original `reminders.json` format. Backup and Markdown rules, selected identities, verification dates and alert states use `reviews.json`; older builds ignore this separate file, so switching back does not erase these reviews. Create a new reminder to switch between ordinary rules and reviews. Writes are staged locally. Malformed data or a detected external change blocks replacement; check the files and restart.

Tomorrow keeps unselected live lists, discovered note locations and task previews only in memory. If you choose to copy a location or open a note, Windows clipboard history or Notepad may retain it according to your settings. Markdown discovery is opt-in and local. Tomorrow does not send the data to a cloud service or use telemetry, accounts, Windows Task Scheduler or a background service.

## App updates

**App updates > Check for updates** compares this copy with the latest stable release on GitHub.
Turn on **Check automatically** for daily checks while the app is open and an in-app notice for each new version.
Checks are optional and off by default. They request only this app's public release address, never upload
your files or install anything. Check preferences and results are saved locally.

## Worksets and offline guide

Open **Worksets** from the sidebar or press **Ctrl+Alt+J**. Search page names,
saved worksets and the built-in guide. Press Enter to open the first matching page.
Choose **Build**, add pages in the order you use them, rearrange the steps and
save a named workset. Reopen it under **Saved** and choose a step to go there.
Press **Ctrl+Alt+J** again to pick up at the next step. A step changes the view;
it never automatically runs a command. Up to 24 worksets are stored locally in
`worksets.txt` alongside appearance settings.

## WinUI 3 and local builds

The Windows downloads use WinUI 3 and a local Rust engine. Settings and
Worksets live in `%LOCALAPPDATA%\Rusty\Tomorrow.WinUI`, separate from the classic app.

For a framework-dependent build, use the .NET 10 SDK, Windows App Runtime 2, stable Rust
for MSVC, Visual C++ tools and the Windows SDK:

```powershell
dotnet build .\winui\RustyTomorrow.csproj -c Release -r win-x64 -p:Platform=x64
cargo test --locked --release --manifest-path .\winui\engine\Cargo.toml
```

Open `Tomorrow.exe` in the build output. Keep `rusty-tomorrow-engine.exe` and
the other output files beside it. Press **Ctrl+Alt+J** for Worksets and help.

For a self-contained build, run `.\release.ps1` from the repository root.
It checks the Rust engine, publishes the WinUI project and verifies the ZIP
under `dist`. The root Cargo project also contains the classic interface.
GitHub Actions builds x64 and ARM64, checks the installers against the ZIPs,
and publishes both formats and checksums only for the PR merge at the tip of `main`.

## Build

Use Windows 10/11, current stable Rust MSVC, MSVC build tools and the Windows SDK. Dependencies include the vendored `pulse_ui`/eframe UI, `windows`, `windows-sys`, `winreg`, `serde`, `rfd`, `chrono`, `ignore`, `pulldown-cmark`, `tempfile` and `winresource`.

```powershell
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
.\release.ps1
```

The release script supports x64 and ARM64 (`-Architecture arm64` with the corresponding Rust target and MSVC tools). Tests supply isolated Windows-state samples and project-local data directories; they do not change device, network or sign-in settings.

### Build the Windows installer

From the repository root in PowerShell 7.3 or later, with the .NET 10 SDK:

```powershell
.\release.ps1 -Architecture x64
.\installer\build.ps1 -Architecture x64
```

Use `arm64` in both commands for Windows on Arm. The installer script restores WiX 5.0.2
in a temporary folder and checks every installed file against the ZIP before writing
the MSI to `dist`.
