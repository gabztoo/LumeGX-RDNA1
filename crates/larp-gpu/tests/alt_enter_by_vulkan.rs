//! Alt+Enter in the title's window where the Vulkan layer shows the picture, which no swap chain of D3D12 tells of it.
//! (A process of its own: one window of a run is the one shown in.)

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

unsafe extern "system" fn procedure(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if larp_gpu::alt_enter(hwnd.0, message, wparam.0, lparam.0) {
        return LRESULT(0);
    }
    // SAFETY: the system's own answer to its own message.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

#[test]
fn alt_enter_covers_the_monitor_and_goes_back() {
    // SAFETY: a window of this thread and plain calls on it.
    unsafe {
        let class = w!("alt-enter-by-vulkan");
        let made = WNDCLASSEXW { cbSize: size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(procedure), lpszClassName: class, ..Default::default() };
        assert_ne!(RegisterClassExW(&made), 0);
        let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), class, w!("test"), WS_OVERLAPPEDWINDOW, 40, 40, 400, 300, None, None, None, None).unwrap();
        let size = || {
            let mut r = RECT::default();
            GetWindowRect(hwnd, &mut r).unwrap();
            [r.right - r.left, r.bottom - r.top]
        };
        let press = || {
            SendMessageW(hwnd, WM_SYSKEYDOWN, Some(WPARAM(0x0D)), Some(LPARAM(1 << 29)));
        };
        press();
        assert_eq!(size(), [400, 300], "not before the window is known to show the picture");
        larp_gpu::shown_by_vulkan(hwnd.0 as usize);
        press();
        assert!(size()[0] > 400 && size()[1] > 300, "{:?}", size());
        assert_eq!(GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_CAPTION.0, 0);
        press();
        assert_eq!(size(), [400, 300]);
        assert_eq!(GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_CAPTION.0, WS_CAPTION.0);
        DestroyWindow(hwnd).unwrap();
    }
}
