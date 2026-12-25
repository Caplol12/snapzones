#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(any(windows, feature = "editor"))]
use snapzones::{config, layout};

#[cfg(feature = "editor")]
pub mod editor;

#[cfg(windows)]
pub mod app;
#[cfg(windows)]
pub mod overlay;
#[cfg(windows)]
pub mod tray;
#[cfg(windows)]
pub mod win32;

fn main() -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        win32::init_dpi_awareness();
        init_logging();

        let args: Vec<String> = std::env::args().collect();
        if args.iter().any(|a| a == "--editor") {
            #[cfg(feature = "editor")]
            {
                return editor::run_editor();
            }
            #[cfg(not(feature = "editor"))]
            {
                tracing::warn!("Binary was built without the `editor` feature");
                return Ok(());
            }
        }

        // Single-instance guard so multiple launches don't fight over global hooks/hotkeys.
        let Some(_instance_mutex) = acquire_single_instance_mutex() else {
            tracing::info!("SnapZones is already running; exiting duplicate instance");
            return Ok(());
        };

        app::SnapZonesApp::run()
    }

    #[cfg(not(windows))]
    {
        anyhow::bail!("SnapZones is a Windows-only utility. Compile for x86_64-pc-windows-msvc or x86_64-pc-windows-gnu.");
    }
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
