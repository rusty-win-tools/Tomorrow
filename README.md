# Rusty Tomorrow

![Rusty Tomorrow](docs/images/banner.svg)

[Download Tomorrow for Windows](https://github.com/rusty-win-tools/Tomorrow/releases/latest)

Tomorrow shows a local reminder when a device arrives, a project folder opens in File Explorer, or Windows connects to a network. These are **state transitions**, not scheduled alarms.

## Set a reminder

1. Select **New reminder** and enter a message. Choose a target from the live Windows list or enter it directly. **Live now** also lets you start from an existing context.
2. Save. The first successful check is a baseline: something already present must disappear and return. Failed checks are shown and do not count as a disconnect. Minimize Tomorrow to keep watching; closing it stops monitoring.
3. A matching change restores a minimized window, flashes the taskbar and requests the Windows information sound. The **Alerts** page retains unhandled reminders. Sound and taskbar behavior depend on Windows.
4. **Snooze** resurfaces that alert after 10 minutes or one hour, even if the context has gone away. **Rearm** waits for a new arrival. **Dismiss** pauses the rule until you rearm it. Double-click a reminder to edit, or right-click for actions. Editing only the text preserves the state; changing the target rearms it. Deletion requires confirmation.

**Shortcuts:** Ctrl+N compose · Ctrl+Enter save · Ctrl+F find/filter · F5 recheck Windows · Ctrl+B toggle sidebar. Drop a folder to start a draft. The sidebar switches themes.

## What counts as a match?

| Trigger | Windows signal and limitations |
| --- | --- |
| Device | Configuration Manager's **present** Plug and Play device instance IDs. Names are for display only. Use the full instance ID. Devices without serials can have port-specific IDs. A paired or virtual device that Windows always reports present cannot generate a new arrival. |
| Folder | The exact, case-insensitive absolute path reported by Explorer's Shell Windows automation interface. Browse, drop or type the folder. Subfolders, editing a file, another application opening the directory, and virtual shell views do not count. Only windows/tabs exposed by Explorer are visible. Aliases, junctions and alternate path spellings are not resolved. |
| Network | Windows Network List Manager connected profiles, including wired networks. Select a live office profile to match its GUID, even if its name changes. Typing a profile name instead matches any profile of that name, case-insensitively, not a substring. A profile name is not proof of trust. No Internet access test is used. |

Only armed rule types and the currently inspected source are sampled, about every two seconds per source, on background threads. Brief transitions between checks, arrivals while closed, and openings of additional windows for a folder already present can be missed. Monitoring resumes with a fresh baseline at launch. Saved alerts and snoozes survive restarts.

## Startup and privacy

**Settings → Start at sign-in** is optional. Confirmation adds a quoted `--startup` command for this executable under the current user's `Software\Microsoft\Windows\CurrentVersion\Run` key as `Rusty Tomorrow`. It starts minimized unless alerts are waiting. Turn it off before moving or deleting the executable. Tomorrow refuses to replace or remove another command with the same name. Windows policy or Startup Apps settings can prevent launch.

Plaintext reminders, selected identities and alert state stay in `%LOCALAPPDATA%\Tomorrow\reminders.json`. Writes are staged locally. Malformed data or a detected external change blocks replacement; check the file and restart. Unselected live lists are held only in memory. No content scanning, cloud service, telemetry, account, scheduled task or background service is needed.

## Build

Use Windows 10/11, current stable Rust MSVC, MSVC build tools and the Windows SDK. Dependencies include the vendored `pulse_ui`/eframe UI, `windows`, `windows-sys`, `winreg`, `serde`, `rfd`, `chrono`, `tempfile` and `winresource`.

```powershell
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
.\release.ps1
```

The release script supports x64 and ARM64 (`-Architecture arm64` with the corresponding Rust target and MSVC tools). Tests supply isolated Windows-state samples and project-local data directories; they do not change device, network or sign-in settings.
