//! A swapchain on a window the test creates (as on the title's window); a few frames cleared and presented.

use ash::vk;
use lgx_vk::Device;
use lgx_vk::present::Swapchain;
use lgx_vk::submit::Submitter;
use std::sync::Arc;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

unsafe extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, m, w, l) }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

#[test]
fn present_to_a_window() {
    let Some(dev) = Device::shared() else { return };
    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let class = wide("lgx-vk-test");
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinst, lpszClassName: class.as_ptr(), ..std::mem::zeroed() };
        RegisterClassW(&wc);
        let title = wide("lgx-vk present test");
        let hwnd = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), WS_OVERLAPPEDWINDOW | WS_VISIBLE, 100, 100, 640, 360, std::ptr::null_mut(), std::ptr::null_mut(), hinst, std::ptr::null());
        assert!(!hwnd.is_null());
        let sub = Arc::new(Submitter::new(&dev).unwrap());
        let mut sc = Swapchain::new(&dev, hinst as isize, hwnd as isize, (640, 360), true).unwrap();
        println!("swapchain {:?} {:?}, {} images", sc.format, sc.extent, sc.images.len());
        let range = vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 };
        for f in 0..30 {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&msg);
            }
            let bb = sc.acquire().unwrap();
            let c = sub.begin().unwrap();
            sc.begin_image(c.cb, bb.image, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
            let t = f as f32 / 30.0;
            dev.raw.cmd_clear_color_image(c.cb, bb.image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &vk::ClearColorValue { float32: [t, 0.2, 1.0 - t, 1.0] }, &[range]);
            sc.end_image(c.cb, &bb, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
            sub.submit(c, &[bb.acquired], &[bb.rendered]).unwrap();
            sc.present(&bb).unwrap();
        }
        sc.recreate((800, 450)).unwrap();
        let bb = sc.acquire().unwrap();
        let c = sub.begin().unwrap();
        sc.begin_image(c.cb, bb.image, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
        sc.end_image(c.cb, &bb, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
        let v = sub.submit(c, &[bb.acquired], &[bb.rendered]).unwrap();
        sc.present(&bb).unwrap();
        assert!(sub.timeline.wait(v, 5_000_000_000));
        drop(sc);
        DestroyWindow(hwnd);
    }
}
