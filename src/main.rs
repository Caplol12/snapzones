#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
use snapzones::{config, layout};

#[cfg(windows)]
pub mod app;
#[cfg(windows)]
pub mod overlay;
#[cfg(windows)]
pub mod tray;
#[cfg(windows)]
pub mod ui;
#[cfg(windows)]
pub mod win32;

fn main() {
    #[cfg(windows)]
    {
        win32::init_dpi_awareness();
        init_logging();
        install_panic_hook();

        let args: Vec<String> = std::env::args().collect();
        let start_hidden = args.iter().any(|a| a == "--background" || a == "--tray");

        // Single-instance guard: if already running, bring the existing GUI window to front.
        let Some(_instance_mutex) = acquire_single_instance_mutex() else {
            tracing::info!("SnapZones is already running; focusing existing window");
            if !start_hidden {
                win32::notify_existing_instance_show();
            }
            return;
        };

        if let Err(err) = app::SnapZonesApp::run(start_hidden) {
            let msg = format!("{err:#}");
            tracing::error!(error = %msg, "SnapZones failed to start");
            win32::show_error_dialog("SnapZones Failed to Start", &msg);
            std::process::exit(1);
        }
    }

    #[cfg(not(windows))]
    {
        eprintln!("SnapZones is a Windows-only utility. Compile for x86_64-pc-windows-msvc or x86_64-pc-windows-gnu.");
        std::process::exit(1);
    }
}

#[cfg(windows)]
fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let msg = info.to_string();
        tracing::error!(panic = %msg, "Unhandled panic");
        win32::show_error_dialog("SnapZones Unexpected Error", &msg);
    }));
}

#[cfg(windows)]
fn init_logging() {
    use tracing_subscriber::EnvFilter;

    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("snapzones=info"));

    // Log to `%APPDATA%\SnapZones\snapzones.log` since release builds have no console window.
    if let Ok(dir) = config::config_dir() {
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("snapzones.log"))
        {
            let _ = tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_ansi(false)
                .with_writer(std::sync::Mutex::new(file))
                .try_init();
            return;
        }
    }
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}

#[cfg(windows)]
fn acquire_single_instance_mutex() -> Option<win32::guards::OwnedHandle> {
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::core::PCWSTR;

    let name = win32::to_wide_null(win32::SINGLE_INSTANCE_MUTEX_NAME);
    // SAFETY: `name` is null-terminated UTF-16 and lives for the call. Handle is closed via RAII on exit.
    unsafe {
        let handle = CreateMutexW(None, false, PCWSTR(name.as_ptr())).ok()?;
        let guard = win32::guards::OwnedHandle(handle);
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return None;
        }
        Some(guard)
    }
}
