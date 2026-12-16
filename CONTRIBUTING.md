# Contributing to Zylunara

Zylunara is a clean-room, native Rust desktop shell for Windows 11
(menu bar, Dock, quick search, file manager), with Indonesian as a
first-class UI language alongside English.

## Clean-room rule (non-negotiable)

- Write original code, strings, icons, and assets. Do **not** copy
  code, assets, text, icons, sounds, or internal structure/names
  from WacOS or any other source-available shell, and do not use
  Apple (or any other vendor's) branding or assets.
- The general concept (a macOS-style menu bar/Dock on Windows) is
  fine; another project's expression of it is not.
- If you are not sure whether something is clean-room safe, ask
  before adding it.

## Ground rules

- **Decisions in core, drawing in platform.** New logic goes in
  `zylunara-core` (zero dependencies, unit-tested) or
  `zylunara-ipc`; the Windows layer measures, draws, and forwards
  input.
- **Indonesian + English together.** Every new UI string needs both
  `id` and `en` entries; the i18n parity test enforces this.
- **Safety first.** No DLL injection or hooks into other apps, no
  silent file overwrite, delete goes to the Recycle Bin behind a
  confirmation whose default is Cancel, permanent delete needs its
  own explicit confirmation, and cloud placeholders must never be
  read in a way that triggers a download.
- **No panics in production code.** No `unwrap`/`expect`/`panic`
  outside tests; handle hostile input (settings files, IPC frames,
  clipboard data) without crashing.
- **Idle means idle.** Timers only run while something animates;
  redraw only what changed. Smoothness and low idle CPU are
  features, not afterthoughts.

## Checks before sending a change

```sh
cargo fmt --all
cargo test -p zylunara-core -p zylunara-ipc
cargo clippy --workspace --all-targets -- -D warnings
```

On Windows, also build and run the shell and Files:

```powershell
cargo build --release -p zylunara -p zylunara-files
cargo run -p zylunara
```

Windows runtime behavior (focus, AppBar, fullscreen, file dialogs)
can only be verified on a real Windows 11 machine — say clearly in
your change description what you did and did not test there.

## License

By contributing, you agree your contribution is licensed under
MIT OR Apache-2.0, matching the workspace license
(`LICENSE-MIT`, `LICENSE-APACHE`).
