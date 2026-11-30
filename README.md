# ramkeeper

Targeted RAM management and small stability helpers for Windows 10/11 (x64), written in Rust.

It was written after studying Mem Reduct and its Rust ports (ideas only, no code copied). It does **not**
claim to make a PC faster by "freeing RAM": the numbers it shows as available memory include reusable
cache, and on a machine that is not short of RAM no memory cleaner gives a measurable speed-up. What it
does instead is stay cheap and safe, and avoid the most harmful defaults of memory cleaners.

## Programs

| Binary | Purpose |
|---|---|
| `ramkeeper.exe` | command line: `stats`, `clean`, `auto`, `tune`, `idle`, `diag`, `timer`, `startup`, `settings`, `import` |
| `ramkeeper-tray.exe` | tray icon with live memory %, "Clean now", tabbed settings window (English / Vietnamese), policy-driven auto cleaning |

## What is different from a typical memory cleaner

- Cleaning runs on a worker thread, never on the UI thread.
- The automatic policy is a pure, unit-tested function (cooldown, load threshold, optional interval,
  purge of the priority-0 standby list only above a size).
- Automatic cleaning never empties every process's working set, never flushes volumes, never purges the whole
  standby list. Instead it can trim only **idle background programs** (never the foreground program or its
  siblings, never a protected list).
- `ramkeeper tune` / the "Optimize for this PC" button size the settings from installed RAM and explain every value.
- `ramkeeper timer` finds programs that hold the system timer at 1 ms and makes Windows ignore their request
  (per process, reversible, `PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION`). Its CPU/battery benefit is **not** proven.
- `ramkeeper diag` runs a fixed set of Sysinternals tools (ClockRes, Autoruns CLI, ListDLLs) only if the file has a
  valid Authenticode signature and you already accepted the tool's license. It never passes `-accepteula`.
- Settings are an INI file (`%APPDATA%\ramkeeper\ramkeeper.ini`), numbers clamped, size-capped when read, decoded from UTF-8,
  UTF-16 or legacy 8-bit files. Writes are atomic, skipped when nothing changed, and keep the previous file as
  `ramkeeper.ini.bak`. A file that exists but cannot be used is reported, never silently replaced by defaults.
  `tune --apply`, the Optimize button and `import` merge into your settings instead of overwriting them, and the tray
  re-reads the file before changing it so a hand edit is not undone by stale memory.
  Compatible keys can be imported from Mem Reduct with `ramkeeper import`.
- **Notifications are rationed.** A balloon after a manual clean is on by default; after an automatic clean it is **off**
  (both are options on the General tab). Automatic balloons are never closer than 10 minutes apart and failures are
  reported at most once per 10 minutes. If automatic cleaning keeps being triggered, the cooldown doubles each time
  (up to 30 minutes) and drops back after 10 quiet minutes, so a loop cannot clean every few minutes.
- **Activity log**: every cleaning appends one line (who started it, which trigger, areas, result, back-off step) to
  `%ProgramData%\ramkeeper\ramkeeper.log` (capped at 64 KiB). `ramkeeper log [--lines N]` shows it; delete the file to remove it.
- The tray notices edits to the settings file within about 10 seconds (and while the Settings window is closed), so
  `tune --apply` or a text editor need no manual Reload.
- **Elevated writes are guarded.** When the tray runs as administrator it will not write the settings file through a junction/link
  planted in `%APPDATA%\ramkeeper`, and it only logs into `%ProgramData%\ramkeeper` if that folder and file are owned by an
  administrator (a folder made by an ordinary program is deleted and recreated; links are removed, never followed). A same-user
  program that swaps a folder between the check and the write can still win that race: the settings folder is the user's by design.
- **Sysinternals tools are pinned to their publisher**: besides a valid Authenticode signature the signer must be exactly
  "Microsoft Corporation", so another validly signed program dropped into the folder is refused.
- The settings window follows the monitor it is on: moving it to a screen with another scale re-lays the controls out
  (`WM_DPICHANGED`) and keeps what you have typed.
- No network code, no auto-updater.

## Settings window, language and start with Windows

- **Settings...** (tray menu) has four tabs: General, Memory areas, Programs, Startup. Focusing or hovering any option shows
  a detailed description of what it does (in the pane at the bottom and as a tooltip). Nothing is saved until **Save**.
- **Language**: English or Vietnamese (Tiếng Việt), or "Auto" which follows the Windows display language or regional format.
  `ramkeeper.exe help` is available in both languages too (`Language=en|vi` in the settings file).
- **Start with Windows (minimized)**: adds a Run entry (`HKCU\...\Run`) that starts `ramkeeper-tray.exe --minimized` at sign-in.
  This needs no administrator rights, but because cleaning needs them Windows shows a UAC prompt at every sign-in.
- **Skip the UAC prompt (optional)**: additionally registers a Task Scheduler task with the highest privileges and no trigger;
  the Run entry then starts that task instead of asking for UAC. Because an elevated task is a privilege-escalation risk if
  the program file can be replaced by an ordinary process, it is **refused unless `ramkeeper-tray.exe` is in a protected folder**:
  under Program Files (located through Windows rather than environment variables) **and** with real access-control lists that let
  only SYSTEM, Administrators and TrustedInstaller change the file, its folder or the folders above it (some installers make their
  own folder writable for everyone, which a location check alone would miss). Creating it needs an elevated process. The task XML is written to a new, unpredictably
  named file that is pinned read-only (no write, delete or rename) and verified before `schtasks` reads it.
  Command line equivalent: `ramkeeper startup --enable [--no-uac] | --disable | --status`.
  To use it, copy both executables to e.g. `C:\Program Files\ramkeeper\`, start the tray from there elevated, open Settings, Startup.

## Build

Needs Rust (stable). The GNU toolchain is enough, no Visual Studio:

```
rustup default stable-x86_64-pc-windows-gnu
cargo test
cargo build --release
```

Icon, version info and manifest are embedded by the small `ramkeeper-res` build helper (no `windres`/`rc.exe`).

## Cleaning needs administrator rights

Run `ramkeeper.exe clean` from an elevated terminal. The tray asks for elevation (UAC) at start; use `--no-elevate` for monitor-only.

## Status and limits

- Tested on one machine (Windows 11 26H2, 23.4 GiB RAM). Auto-clean and idle trimming were not measured under real memory pressure.
- Executables are **not code-signed**; SmartScreen or antivirus may warn. Check the SHA-256 of release files.
- Sysinternals integration verifies the signature but does not pin the publisher name.
- English and Vietnamese for the tray and settings window and for `help`; other command output (tables of numbers) is English only. No hotkey.
- **Run it from a protected folder when you can** (for example `C:\Program Files\ramkeeper\`). The executables import
  `wintrust.dll` (CLI) and `bcryptprimitives.dll`, `comctl32.dll` (tray), which Windows looks for in the program's own folder
  first, and the GNU linker cannot set the "load only from System32" flag that Mem Reduct's MSVC build sets. In a folder ordinary
  programs can write to, an elevated copy could therefore load a planted DLL.
- `diag` refuses to run the Sysinternals tools when the process is elevated and the tools' folder is writable by ordinary
  programs (same planted-DLL risk); run it in a normal terminal or keep the tools under Program Files.
- No state is left behind: the timer flags the tray set are undone when it exits and when a program is removed from the list
  (the CLI's `timer --apply` is explicit and is undone with `timer --revert`). The only persistent items are the settings file
  its `.bak`, the activity log, the Run entry and the optional task, all removable from the Startup tab or with `ramkeeper startup --disable`.
- The elevated task was verified end to end (created from a protected folder, highest privileges, no trigger, removed again).
  The real sign-in sequence (Run entry starts the task) was not exercised across a log-off.

## License

`MIT OR Apache-2.0`: see `LICENSE-MIT` and `LICENSE-APACHE`. The MIT notice names "The ramkeeper authors"; the repository owner should put their own name there.
