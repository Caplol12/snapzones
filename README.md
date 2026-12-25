# SnapZones

Ultra-lightweight, native, open-source Windows window-snapping utility written in Rust and inspired by Microsoft PowerToys FancyZones — designed for zero lag and a minimal idle memory footprint (~5–10 MB RAM).

## Download

- **[`bin/snapzones.exe`](bin/snapzones.exe)** (4.10 MB / `4,299,616` bytes, v0.2.2 — single standalone Windows x64 GUI executable with embedded icon, complete `RT_VERSION` metadata, and `PerMonitorV2` manifest; pure built-in Windows DLLs, unstripped standard release build).
  - SHA-256: `2e6397f8015a04513c82fb46b3987d17c44cd273bd398302d4acd5e13bdf682a`
  - Note: cross-compiled with `x86_64-pc-windows-gnu` and verified via unit tests, Clippy (`-D warnings`), and PE audit. Unsigned `mingw-w64` binaries downloaded from the web can still trigger false positives (e.g. `Trojan:Win32/Wacatac.B!ml`) in Windows Defender — building locally on Windows with MSVC (`x86_64-pc-windows-msvc`) is the recommended way to avoid ML false positives.

## Key Features

- **Native Graphical Window on Launch:** Opens directly into a dark-mode native Win32 + Direct2D main window (`Layouts`, interactive `Grid`/`Canvas` designer, `Settings`, `Active`/`Paused` pill, `Hide to Tray`, and `Exit`). Closing (`×`) hides it to the system tray; pass `--background` (or `--tray`) to start silently in the tray (used automatically by **Start with Windows**).
- **Zero OpenGL / Third-Party UI Dependencies:** Uses native Win32 + `ID2D1HwndRenderTarget` + DirectWrite (`d2d1.dll`, `dwrite.dll`) — no `OPENGL32.dll` driver startup failures on integrated GPUs, VMs, or RDP.
- **Drag-to-Snap Overlay:** Hold `Shift` (configurable) while dragging any eligible window to show crisp anti-aliased Direct2D (`ID2D1DCRenderTarget` + DirectWrite + `UpdateLayeredWindow`) zones with smooth `SmoothStep` fade-in/fade-out transitions and automatic `D2DERR_RECREATE_TARGET` recovery.
- **DWM-Accurate Snapping:** Queries `DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS)` and compensates all 4 invisible Windows 10/11 drop-shadow margins, while respecting non-resizable windows and maximized state.
- **Multi-Zone Spanning:** Hold `Ctrl` alongside your snap modifier, toggle with middle mouse click during drag, or enable automatic boundary-crossing spanning.
- **Restore Original Size on Unsnap:** Tracks DPI-normalized pre-snap rectangles purely in-memory (no `SetPropW` mutation of external windows) and restores automatically when dragged out of a zone or via `Win + Alt + R`.
- **Built-in & Custom Layouts:** Ships with `No layout`, `Focus`, `Columns`, `Rows`, `Grid`, and `Priority Grid` (25% / 50% / 25% basis-point weights using `GRID_MULTIPLIER = 10_000`), plus custom Grid/Canvas creation, duplication, divider dragging, and deletion.
- **Quick Layout Switcher (`Win + Alt + Z`):** Native Direct2D popup with miniature previews of all templates and custom layouts (`1–9`, arrows + `Enter`, click, `Esc`, or focus-loss dismiss).
- **Keyboard Navigation:** `Win + Alt + Left/Right` to cycle zones (optionally across monitors), `Win + Alt + 1..9` to jump directly to a zone, and `Win + Shift + ~` to open/focus SnapZones.
- **Multi-Monitor & Per-Monitor DPI Awareness v2:** Independent active layout per monitor keyed by stable Win32 device interface ID (no WMI overhead).
- **Smart Exclusions, Tray & Diagnostics:** Wildcard exe/class ignore lists, fullscreen game/media detection, hidden top-level coordinator window (receives `TaskbarCreated`, `WM_DISPLAYCHANGE`, and `WM_SETTINGCHANGE`), left-click tray open, KB135788 menu dismissal, `MessageBoxW` error/panic reporting, filtered `config.toml` live reload (ignores `snapzones.log` writes), file logging to `%APPDATA%\SnapZones\snapzones.log`, STA COM initialization, and Start with Windows (`HKCU\...\Run` with `--background`).

## Configuration

Stored in `%APPDATA%\SnapZones\config.toml` and auto-created on first run. Any edits (manual or via the graphical UI) reload automatically without restarting.

## Building on Windows

```powershell
cargo build --release --target x86_64-pc-windows-msvc
```

The release profile compiles with `windows_subsystem = "windows"` (no console flash), `opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, and `strip = false` (keeping symbols and unwinding enabled so unexpected panics display a `MessageBoxW` dialog and log cleanly).

## Cross-Compiling from Linux (GNU)

```bash
cargo build --release --target x86_64-pc-windows-gnu
```

## Architecture

```text
src/
├── main.rs         # DPI v2 init, single-instance focus handoff, --background flag, panic/log setup
├── app.rs          # Event-driven message-loop coordinator (0% idle CPU, strict drop ordering)
├── ui/             # Native Win32 + Direct2D dark-mode main window, designer, and settings
├── layout/         # Pure basis-point Grid/Canvas models, presets, hit-testing, spanning
├── config/         # Unified TOML schema and atomic load/save
├── win32/          # RAII guards (incl. STA COM), monitors, DWM snap, hooks, hotkeys, watcher
├── overlay/        # Direct2D layered renderer, SmoothStep fade animator, Quick Switcher
└── tray/           # Native Shell_NotifyIconW tray icon and context menu
```

## PowerToys FancyZones Reference Adaptations

- `FancyZonesWindowProcessing.cpp` → typed `WindowEligibility` classification enum.
- `WindowUtils.cpp` → all 4 `DWMWA_EXTENDED_FRAME_BOUNDS` margins + in-memory DPI-normalized `RestoreTracker` (replacing `SetPropW`).
- `MonitorUtils.cpp` → `EnumDisplayMonitors` + `EnumDisplayDevicesW` + `GetDpiForMonitor` (replacing COM/WMI).
- `DraggingState.cpp` & `FancyZones.cpp` → drag-only low-level hooks and PID-scoped `EVENT_OBJECT_LOCATIONCHANGE`.
- `Layout.cpp` & `GridLayoutModel.cs` → `10_000` basis-point integer grid math, strict-capture margin guard, overlap tie-breaking, and bounding-box zone spanning.
- `ZonesOverlay.cpp` → `SmoothStep` fade curve over Direct2D `ID2D1DCRenderTarget` + `UpdateLayeredWindow`.

## License

MIT OR Apache-2.0
