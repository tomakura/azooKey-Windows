use tao::window::Window;
use windows::Win32::{
    Foundation::RECT,
    Graphics::Gdi::{GetMonitorInfoW, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONEAREST},
};

/// The work area of the monitor showing the composition.
pub fn work_area(top: i32, left: i32, bottom: i32, right: i32) -> RECT {
    let monitor = unsafe {
        MonitorFromRect(
            &RECT {
                left,
                top,
                right,
                bottom,
            } as *const _,
            MONITOR_DEFAULTTONEAREST,
        )
    };

    let mut monitor_info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };

    unsafe {
        let _ = GetMonitorInfoW(monitor, &mut monitor_info);
    }
    monitor_info.rcWork
}

pub fn get_candidate_window_position(
    top: i32,
    left: i32,
    bottom: i32,
    right: i32,
    window: &Window,
) -> (f64, f64) {
    let mut x = left - 15;
    let mut y = bottom;
    let work = work_area(top, left, bottom, right);

    // If the bottom of the candidate window is hidden, show it above
    y = if y + window.inner_size().height as i32 > work.bottom {
        top - window.inner_size().height as i32
    } else {
        y
    };

    // If the right of the candidate window is hidden, show it to the left
    x = if x + window.inner_size().width as i32 > work.right {
        work.right - window.inner_size().width as i32
    } else {
        x
    };

    // If the left of the candidate window is hidden, show it to the right
    x = if x < work.left { work.left } else { x };

    (x as f64, y as f64)
}
