# SnapZones

Ultra-lightweight, native, open-source Windows window-snapping utility written in Rust and inspired by Microsoft PowerToys FancyZones — designed for zero lag and a minimal idle memory footprint (~5–10 MB RAM).

## Download

- **[`bin/snapzones.exe`](bin/snapzones.exe)** (5.1 MB, single standalone Windows x64 GUI executable with embedded icon and `PerMonitorV2` manifest — cross-compiled with `x86_64-pc-windows-gnu`, not yet runtime-tested on a live Windows desktop).

## Key Features

- **Drag-to-Snap Overlay:** Hold `Shift` (configurable) while dragging any eligible window to show crisp anti-aliased Direct2D (`ID2D1DCRenderTarget` + DirectWrite + `UpdateLayeredWindow`) zones with smooth `SmoothStep` fade-in/fade-out transitions.
- **DWM-Accurate Snapping:** Queries `DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS)` and compensates all 4 invisible Windows 10/11 drop-shadow margins, while respecting non-resizable windows and maximized state.
- **Multi-Zone Spanning:** Hold `Ctrl` alongside your snap modifier, toggle with middle mouse click during drag, or enable automatic boundary-crossing spanning.
- **Restore Original Size on Unsnap:** Tracks DPI-normalized pre-snap rectangles purely in-memory (no `SetPropW` mutation of external windows) and restores automatically when dragged out of a zone or via `Win + Alt + R`.
- **Built-in & Custom Layouts:** Ships with `No layout`, `Focus`, `Columns`, `Rows`, `Grid`, and `Priority Grid` (25% / 50% / 25% basis-point weights using `GRID_MULTIPLIER = 10_000`).
- **On-Demand Visual Layout Editor (`Win + Shift + ~`):** Dark-mode editor launched as a separate `--editor` child process of the same single `.exe`, so GPU/UI driver memory is 100% reclaimed by Windows when closed.
- **Quick Layout Switcher (`Win + Alt + Z`):** Native Direct2D popup with miniature previews of all templates and custom layouts (`1–9`, arrows + `Enter`, click, or `Esc`).
- **Keyboard Navigation:** `Win + Alt + Left/Right` to cycle zones (optionally across monitors), `Win + Alt + 1..9` to jump directly to a zone.
- **Multi-Monitor & Per-Monitor DPI Awareness v2:** Independent active layout per monitor keyed by stable Win32 device interface ID (no WMI overhead).
- **Smart Exclusions & Controls:** Wildcard exe/class ignore lists, fullscreen game/media detection, system tray icon with Explorer-restart recovery, Pause/Resume toggle, live `config.toml` reload, theme presets (`Dark`, `MinimalBlueprint`, `Custom` + Windows accent sync), and Start with Windows (`HKCU\...\Run`).

## Configuration

Stored in `%APPDATA%\SnapZones\config.toml` and auto-created on first run. Any edits (manual or via the Layout Editor) reload automatically without restarting.

## Building on Windows

```powershell
# Full binary with on-demand visual Layout Editor (default)
cargo build --release --target x86_64-pc-windows-msvc

# Minimal daemon-only binary without egui/eframe
cargo build --release --no-default-features --target x86_64-pc-windows-msvc
```

The release profile compiles with `windows_subsystem = "windows"` (no console flash), `opt-level = "s"`, `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`, and `strip = true`.

## Cross-Compiling from Linux (GNU)

```bash
cargo build --release --target x86_64-pc-windows-gnu
```

## Architecture

```text
src/
├── main.rs         # DPI v2 init, single-instance mutex, --editor dispatch, file logging
├── app.rs          # Event-driven message-loop coordinator (0% idle CPU)
├── layout/         # Pure basis-point Grid/Canvas models, presets, hit-testing, spanning
├── config/         # Unified TOML schema and atomic load/save
├── win32/          # RAII guards, monitor discovery, DWM snap, PID-scoped hooks, hotkeys, watcher
├── overlay/        # Direct2D layered renderer, SmoothStep fade animator, Quick Switcher
├── tray/           # Native Shell_NotifyIconW tray icon and context menu
└── editor/         # On-demand eframe/egui visual Layout Editor (`--editor`)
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
