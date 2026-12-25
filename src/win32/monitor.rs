use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    DISPLAY_DEVICEW, EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR,
    MONITOR_DEFAULTTONEAREST, MONITORINFOEXW, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
use windows::core::{BOOL, PCWSTR};

use crate::layout::PixelRect;
use crate::win32::from_wide_null;

/// Snapshot of an active physical monitor, its stable hardware ID, work area, and DPI scaling.
/// Replaces PowerToys' heavy WMI (`IWbemLocator`) monitor identification with pure GDI/User32 APIs.
#[derive(Debug, Clone)]
pub struct MonitorSnapshot {
    pub hmonitor: isize,
    pub index_1based: usize,
    pub device_id: String,
    pub display_name: String,
    pub full_rect: PixelRect,
    pub work_rect: PixelRect,
    pub dpi: u32,
    pub dpi_scale: f32,
    pub is_primary: bool,
}

impl MonitorSnapshot {
    #[inline]
    pub fn is_vertical(&self) -> bool {
        self.full_rect.height() > self.full_rect.width()
    }

    #[inline]
    pub fn dpi_percent(&self) -> u32 {
        (self.dpi_scale * 100.0).round() as u32
    }
}

pub fn enumerate_monitors() -> Vec<MonitorSnapshot> {
    let mut handles: Vec<HMONITOR> = Vec::new();
    let ptr = (&mut handles as *mut Vec<HMONITOR>) as isize;

    // SAFETY: `ptr` points to the stack-local `Vec<HMONITOR>` which lives strictly for the
    // synchronous duration of `EnumDisplayMonitors`. The callback never unwinds or stores `ptr`.
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(enum_monitors_proc), LPARAM(ptr));
    }

    let mut snapshots: Vec<MonitorSnapshot> = handles
        .into_iter()
        .filter_map(query_monitor_snapshot)
        .collect();

    // Stable user-facing ordering: primary first, then left-to-right, top-to-bottom.
    snapshots.sort_by_key(|m| (!m.is_primary, m.full_rect.left, m.full_rect.top));
    for (idx, m) in snapshots.iter_mut().enumerate() {
        m.index_1based = idx + 1;
    }
    snapshots
}

unsafe extern "system" fn enum_monitors_proc(
    hmon: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    // SAFETY: `lparam` was passed directly from `enumerate_monitors` as a valid `&mut Vec<HMONITOR>`.
    let list = unsafe { &mut *(lparam.0 as *mut Vec<HMONITOR>) };
    list.push(hmon);
    BOOL(1)
}

fn query_monitor_snapshot(hmon: HMONITOR) -> Option<MonitorSnapshot> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;

    // SAFETY: `info` is properly initialized with `cbSize = size_of::<MONITORINFOEXW>()` and is
    // layout-compatible with `MONITORINFO` at offset 0 as required by `GetMonitorInfoW`.
    let ok = unsafe { GetMonitorInfoW(hmon, &mut info.monitorInfo) }.as_bool();
    if !ok {
        return None;
    }

    let gdi_name = from_wide_null(&info.szDevice);
    let device_id = stable_device_id(&info.szDevice).unwrap_or_else(|| gdi_name.clone());

    let mut dpi_x: u32 = 96;
    let mut dpi_y: u32 = 96;
    // SAFETY: Valid `HMONITOR` returned synchronously by `EnumDisplayMonitors`, valid out pointers.
    let dpi_res = unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    let dpi = if dpi_res.is_ok() && dpi_x > 0 {
        dpi_x
    } else {
        96
    };

    let full = info.monitorInfo.rcMonitor;
    let work = info.monitorInfo.rcWork;

    Some(MonitorSnapshot {
        hmonitor: hmon.0 as isize,
        index_1based: 1,
        device_id,
        display_name: gdi_name,
        full_rect: PixelRect::new(full.left, full.top, full.right, full.bottom),
        work_rect: PixelRect::new(work.left, work.top, work.right, work.bottom),
        dpi,
        dpi_scale: dpi as f32 / 96.0,
        is_primary: (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0,
    })
}

fn stable_device_id(sz_device: &[u16]) -> Option<String> {
    let mut dev = DISPLAY_DEVICEW {
        cb: size_of::<DISPLAY_DEVICEW>() as u32,
        ..Default::default()
    };
    // SAFETY: `sz_device` is null-terminated from `MONITORINFOEXW::szDevice`, and `dev.cb` is set.
    // Passing `EDD_GET_DEVICE_INTERFACE_NAME` (`1`) yields a unique persistent monitor path.
    let ok = unsafe {
        EnumDisplayDevicesW(
            PCWSTR(sz_device.as_ptr()),
            0,
            &mut dev,
            1, // EDD_GET_DEVICE_INTERFACE_NAME
        )
    }
    .as_bool();

    if ok {
        let id = from_wide_null(&dev.DeviceID);
        if !id.is_empty() {
            return Some(id);
        }
    }
    None
}

pub fn monitor_from_point(x: i32, y: i32) -> isize {
    // SAFETY: Pure query with no pointers or ownership transfer.
    let hmon = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
    hmon.0 as isize
}

pub fn monitor_from_window(hwnd: HWND) -> isize {
    // SAFETY: Pure query with `MONITOR_DEFAULTTONEAREST`; returns a valid handle even if window is offscreen.
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    hmon.0 as isize
}
