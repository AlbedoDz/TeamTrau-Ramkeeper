# ramkeeper

Targeted RAM management and small stability helpers for Windows 10/11 (x64), written in Rust.

It was written after studying Mem Reduct and its Rust ports (ideas only, no code copied). It does **not**
claim to make a PC faster by "freeing RAM": the numbers it shows as available memory include reusable
cache, and on a machine that is not short of RAM no memory cleaner gives a measurable speed-up. What it
does instead is stay cheap and safe, and avoid the most harmful defaults of memory cleaners.

## Programs

| Binary | Purpose |
|---|---|
| `ramkeeper.exe` | command line: `stats`, `clean`, `auto`, `tune`, `idle`, `diag`, `timer`, `settings`, `import` |
| `ramkeeper-tray.exe` | tray icon with live memory %, "Clean now", settings window, policy-driven auto cleaning |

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
- Settings are an INI file (`%APPDATA%\ramkeeper\ramkeeper.ini`), written atomically, size-capped when read, numbers clamped.
  Compatible keys can be imported from Mem Reduct with `ramkeeper import`.
- No network code, no auto-updater.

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
- English only. No hotkey, no localization.

## License

`MIT OR Apache-2.0` is declared in `Cargo.toml`. License texts are still to be added by the repository owner.
