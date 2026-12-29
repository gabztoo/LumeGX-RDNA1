//! The picture made on the card: what the window gets, against what is meant and what it was.

use super::*;
use crate::host::{Host, transition};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

const UHD: Size = [3840, 2160];
const RGBA: DXGI_FORMAT = DXGI_FORMAT_R8G8B8A8_UNORM;

fn made(
    host: &Host,
    heap: D3D12_HEAP_TYPE,
    desc: &D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
) -> ID3D12Resource {
    let heap = D3D12_HEAP_PROPERTIES {
        Type: heap,
        ..Default::default()
    };
    let mut made = None;
    // SAFETY: plain creation.
    unsafe {
        host.device.CreateCommittedResource(
            &heap,
            D3D12_HEAP_FLAG_NONE,
            desc,
            state,
            None,
            &mut made,
        )
    }
    .unwrap();
    made.unwrap()
}

fn texture(host: &Host, [w, h]: Size) -> ID3D12Resource {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(w),
        Height: h,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: RGBA,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        ..Default::default()
    };
    made(
        host,
        D3D12_HEAP_TYPE_DEFAULT,
        &desc,
        D3D12_RESOURCE_STATE_COMMON,
    )
}

/// A texture of `texels`, left in the common state.
fn filled(host: &Host, size: Size, texels: &[[u8; 4]]) -> ID3D12Resource {
    let to = texture(host, size);
    let mut at = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut total = 0;
    // SAFETY: plain queries; the buffer is written inside its rows; the list has run at the end.
    unsafe {
        host.device.GetCopyableFootprints(
            &to.GetDesc(),
            0,
            1,
            0,
            Some(&mut at),
            None,
            None,
            Some(&mut total),
        );
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: total,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let from = made(
            host,
            D3D12_HEAP_TYPE_UPLOAD,
            &desc,
            D3D12_RESOURCE_STATE_GENERIC_READ,
        );
        let mut p = std::ptr::null_mut();
        from.Map(0, None, Some(&mut p)).unwrap();
        for (y, row) in texels.chunks(size[0] as usize).enumerate() {
            let into = p.cast::<u8>().add(y * at.Footprint.RowPitch as usize);
            std::ptr::copy_nonoverlapping(row.as_ptr().cast(), into, row.len() * 4);
        }
        from.Unmap(0, None);
        run(host, |list| {
            let place = |r: &ID3D12Resource, kind, of| D3D12_TEXTURE_COPY_LOCATION {
                // A borrowed pointer: the copy does not release it.
                pResource: std::mem::transmute_copy(r),
                Type: kind,
                Anonymous: of,
            };
            let whole = D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            };
            let rows = D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: at,
            };
            list.CopyTextureRegion(
                &place(&to, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, whole),
                0,
                0,
                0,
                &place(&from, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, rows),
                None,
            );
            list.ResourceBarrier(&[transition(
                &to,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_COMMON,
            )]);
        });
    }
    to
}

/// Records with `record` and waits for the card.
fn run<R>(host: &Host, record: impl FnOnce(&ID3D12GraphicsCommandList) -> R) -> R {
    let list = host.new_list().unwrap();
    let done = record(&list.list());
    list.close();
    host.execute(&[&list]);
    done
}

fn texels(host: &Host, of: &ID3D12Resource) -> Vec<[u8; 4]> {
    let (buffer, at) = run(host, |list| {
        crate::capture::read_back(&host.device, list, of)
    })
    .unwrap();
    let (w, h, pitch) = (
        at.Footprint.Width as usize,
        at.Footprint.Height as usize,
        at.Footprint.RowPitch as usize,
    );
    let mut p = std::ptr::null_mut();
    // SAFETY: a read-back buffer the list wrote and is done with.
    unsafe {
        buffer.Map(0, None, Some(&mut p)).unwrap();
        let out = (0..w * h)
            .map(|i| {
                p.cast::<u8>()
                    .add(i / w * pitch + i % w * 4)
                    .cast::<[u8; 4]>()
                    .read()
            })
            .collect();
        buffer.Unmap(0, None);
        out
    }
}

/// What a present makes: `first`, copied or drawn, and `over` over it.
fn presented(
    host: &Host,
    size: Size,
    first: (&ID3D12Resource, Size),
    over: &ID3D12Resource,
) -> ID3D12Resource {
    let to = texture(host, size);
    run(host, |list| present(host, list, &to, size, first, over));
    to
}

fn present(
    host: &Host,
    list: &ID3D12GraphicsCommandList,
    to: &ID3D12Resource,
    size: Size,
    (first, own): (&ID3D12Resource, Size),
    over: &ID3D12Resource,
) {
    use D3D12_RESOURCE_STATE_COMMON as REST;
    let whole = own == size && crate::planes::aspect_viewport(size).is_none();
    // SAFETY: an open list and live textures, at rest.
    unsafe {
        if whole {
            // (The first plane is in the common state, which a copy takes it from.)
            list.CopyResource(to, first);
            list.ResourceBarrier(&[transition(
                to,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
            )]);
        } else {
            list.ResourceBarrier(&[transition(to, REST, D3D12_RESOURCE_STATE_RENDER_TARGET)]);
            crate::planes::record(host, list, to, size, RGBA, first, RGBA, false);
        }
        crate::planes::record(host, list, to, size, RGBA, over, RGBA, true);
        list.ResourceBarrier(&[transition(to, D3D12_RESOURCE_STATE_RENDER_TARGET, REST)]);
    }
}

/// An interface as the title's: thin strokes of 1 to 5 texels at every distance, slanted ones, a
/// half clear panel, and most of it clear. Its colours hold their alpha already.
fn interface() -> Vec<[u8; 4]> {
    let [w, h] = UHD;
    let mut all = vec![[0u8; 4]; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let (cell, inside) = (x / 97, x % 97);
            let stroke = y % 160 < 110 && inside < 1 + cell % 5;
            let line = x % 211 < 150 && y % 53 < 1 + (y / 53) % 3;
            let slant = (x + y * 3 / 7) % 131 < 3;
            let panel = (1200..2000).contains(&y) && (300..1700).contains(&x);
            all[(y * w + x) as usize] = if stroke || slant {
                [255, 255, 255, 255]
            } else if line {
                [200, 150, 20, 220]
            } else if panel {
                [0, 0, 0, 128]
            } else {
                [0; 4]
            };
        }
    }
    all
}

/// The title's picture: noise, which any scaling smooths.
fn noise([w, h]: Size) -> Vec<[u8; 4]> {
    let mut s = 0x2545_f491_u32;
    (0..w * h)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            let [r, g, b, _] = s.to_le_bytes();
            [r, g, b, 255]
        })
        .collect()
}

/// The largest and the root of the mean square difference, of the colours.
fn apart(a: &[[u8; 4]], b: &[[u8; 4]]) -> (u8, f64) {
    assert_eq!(a.len(), b.len());
    let mut most = 0;
    let mut sum = 0.0;
    for (a, b) in a.iter().zip(b) {
        for c in 0..3 {
            let d = a[c].abs_diff(b[c]);
            most = most.max(d);
            sum += f64::from(d) * f64::from(d);
        }
    }
    (most, (sum / (a.len() * 3) as f64).sqrt())
}

/// For each pixel along an axis of `to`, the texels of `from` and their parts: the mean of a box
/// `wide` texels wide.
fn parts(from: u32, to: u32, wide: f64) -> Vec<Vec<(usize, f64)>> {
    let step = f64::from(from) / f64::from(to);
    (0..to)
        .map(|i| {
            let middle = (f64::from(i) + 0.5) * step;
            let (a, b) = (middle - wide / 2.0, middle + wide / 2.0);
            (a.floor() as i64..b.ceil() as i64)
                .map(|t| {
                    let part = (b.min(t as f64 + 1.0) - a.max(t as f64)).max(0.0) / wide;
                    (t.clamp(0, i64::from(from) - 1) as usize, part)
                })
                .collect()
        })
        .collect()
}

/// `over` scaled down by a box of `wide` texels and laid over `under`, worked out here.
fn laid(
    over: &[[u8; 4]],
    size: Size,
    wide: impl Fn(f64) -> f64,
    under: impl Fn(usize) -> [u8; 4],
) -> Vec<[u8; 4]> {
    let [across, down] = [0, 1].map(|i| {
        parts(
            UHD[i],
            size[i],
            wide(f64::from(UHD[i]) / f64::from(size[i])),
        )
    });
    let mut out = Vec::with_capacity((size[0] * size[1]) as usize);
    for rows in &down {
        for texels in &across {
            let mut sum = [0.0; 4];
            for &(y, v) in rows {
                for &(x, u) in texels {
                    let of = over[y * UHD[0] as usize + x];
                    (0..4).for_each(|c| sum[c] += u * v * f64::from(of[c]));
                }
            }
            let below = under(out.len());
            out.push(std::array::from_fn(|c| {
                (sum[c] + f64::from(below[c]) * (1.0 - sum[3] / 255.0))
                    .round()
                    .min(255.0) as u8
            }));
        }
    }
    out
}

/// Alone: the size chosen is the process's. The new way against the one before, for each window:
/// the title's picture untouched, the interface as meant, and no further from the interface's own
/// strokes than it was.
#[test]
#[ignore = "a test of the card; run alone"]
fn the_picture_at_the_windows_size_is_no_worse_than_the_one_scaled_down() {
    let host = crate::host::host().expect("a host device");
    let over = interface();
    let plane = filled(host, UHD, &over);
    let clear = filled(host, UHD, &vec![[0; 4]; (UHD[0] * UHD[1]) as usize]);
    for size in [
        [1920, 1080],
        [2560, 1440],
        [1600, 900],
        [1366, 768],
        [1280, 720],
    ] {
        let picture = noise(size);
        let first = filled(host, size, &picture);
        // The way before: all of it at 3840 x 2160, then one bilinear sample a pixel (the window
        // manager's; here worked out by its weights).
        choose_for_test(UHD, UHD);
        let before = |over: &ID3D12Resource| {
            let large = texels(host, &presented(host, UHD, (&first, size), over));
            laid(&large, size, |_| 1.0, |_| [0; 4])
        };
        let (old, old_picture) = (before(&plane), before(&clear));
        assert_eq!(choose_for_test(UHD, size), size);
        let new = texels(host, &presented(host, size, (&first, size), &plane));
        let new_picture = texels(host, &presented(host, size, (&first, size), &clear));
        let meant = laid(&over, size, |step| (step - 0.5).max(1.0), |i| picture[i]);
        // Every texel its even part: what the strokes weigh.
        let fair = laid(&over, size, |step| step, |i| picture[i]);
        let (off, title, title_before) = (
            apart(&new, &meant),
            apart(&new_picture, &picture),
            apart(&old_picture, &picture),
        );
        let (error, error_before) = (apart(&new, &fair).1, apart(&old, &fair).1);
        eprintln!(
            "{size:?}: off what is meant by {off:?}; the title's picture by {title:?}, before {title_before:?}; from an \
             even mean {error:.2}, before {error_before:.2}"
        );
        assert!(off.0 <= 2, "{size:?}: {off:?}");
        assert_eq!(title.0, 0);
        assert!(error <= error_before);
        // Frame generation's copy of the interface, scaled once and laid over 1 to 1.
        let ours = texture(host, size);
        run(host, |list| {
            use D3D12_RESOURCE_STATE_RENDER_TARGET as TARGET;
            // SAFETY: an open list and live textures.
            unsafe {
                list.ResourceBarrier(&[transition(&ours, D3D12_RESOURCE_STATE_COMMON, TARGET)])
            };
            assert!(crate::planes::scaled(host, list, &ours, size, &plane, RGBA));
            // SAFETY: as said.
            unsafe {
                list.ResourceBarrier(&[transition(&ours, TARGET, D3D12_RESOURCE_STATE_COMMON)])
            };
        });
        let twice = apart(
            &texels(host, &presented(host, size, (&first, size), &ours)),
            &new,
        );
        assert!(twice.0 <= 2, "{size:?}: {twice:?}");
    }
    // Bars: the picture between them as it is, and black beside it.
    let size = [1920, 1200];
    choose_for_test(UHD, size);
    let first = filled(host, [1920, 1080], &noise([1920, 1080]));
    let all = texels(host, &presented(host, size, (&first, [1920, 1080]), &clear));
    let (bar, rest) = all.split_at(1920 * 60);
    let (middle, below) = rest.split_at(1920 * 1080);
    assert!(bar.iter().chain(below).all(|t| t[..3] == [0; 3]));
    assert_eq!(apart(middle, &noise([1920, 1080])).0, 0);
}

/// The card's time for one present's picture, before and now (waited for, so with some
/// microseconds of the submission): the least of many.
#[test]
#[ignore = "a test of the card; run alone"]
fn what_the_picture_costs() {
    let host = crate::host::host().expect("a host device");
    let plane = filled(host, UHD, &interface());
    let size = [1920, 1080];
    let first = filled(host, size, &noise(size));
    for (name, window, of) in [("before", UHD, UHD), ("now", size, size)] {
        choose_for_test(UHD, window);
        let to = texture(host, of);
        const TIMES: u32 = 20;
        let least = (0..50)
            .map(|_| {
                let start = Instant::now();
                run(host, |list| {
                    for _ in 0..TIMES {
                        present(host, list, &to, of, (&first, size), &plane);
                        // SAFETY: an open list; the texture is at rest.
                        unsafe {
                            list.ResourceBarrier(&[transition(
                                &to,
                                D3D12_RESOURCE_STATE_COMMON,
                                D3D12_RESOURCE_STATE_COPY_DEST,
                            )]);
                            list.ResourceBarrier(&[transition(
                                &to,
                                D3D12_RESOURCE_STATE_COPY_DEST,
                                D3D12_RESOURCE_STATE_COMMON,
                            )]);
                        }
                    }
                });
                start.elapsed()
            })
            .min()
            .unwrap();
        eprintln!(
            "{name}: {:.3} ms a picture",
            least.as_secs_f64() * 1e3 / f64::from(TIMES)
        );
    }
}

/// A start in borderless, by the title's presents into a real window whose thread is busy as in a load: the first swap
/// chain has the borderless window's size and is not resized, and the window is black until then. (The window is there,
/// but not to be seen or clicked.)
#[test]
#[ignore = "needs a desktop (a window that cannot be seen has the focus for some seconds): LARP_WARP=1; run alone"]
fn the_first_swap_chain_has_the_borderless_size() {
    use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Gdi::{COLOR_WINDOW, GetDC, GetPixel, HBRUSH, ReleaseDC};
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::w;
    windows::core::link!("dwmapi.dll" "system" fn DwmSetWindowAttribute(hwnd: HWND, attribute: u32, value: *const i32, bytes: u32) -> windows::core::HRESULT);
    const CHILD: &str = "LARP_TEST_BORDERLESS";
    if std::env::var_os(CHILD).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["picturesize::card::the_first_swap_chain_has_the_borderless_size", "--exact", "--ignored", "--nocapture"])
            .env(CHILD, "1")
            .env("LARP_DISPLAY_MODE", "borderless")
            .env("LARP_BORDERLESS_FIRST", "1")
            .status()
            .unwrap();
        assert!(status.success(), "{status}");
        return;
    }
    extern "system" fn procedure(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if crate::host::alt_enter(hwnd.0, message, wparam.0, lparam.0) {
            return LRESULT(0);
        }
        // SAFETY: the message as it came.
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }
    let host = crate::host::host().expect("a host device");
    let first = crate::resource::HostTexture::for_test(filled(host, [1920, 1080], &noise([1920, 1080])));
    let over = [std::sync::Arc::new(crate::resource::HostTexture::for_test(filled(host, UHD, &interface())))];
    let (send, made) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        // SAFETY: a class and a window of this thread, which takes its messages after a while.
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as usize as *mut _),
                lpszClassName: w!("larp-test-borderless"),
                ..Default::default()
            };
            assert_ne!(RegisterClassW(&class), 0);
            let ex = WS_EX_TRANSPARENT | WS_EX_NOACTIVATE;
            let hwnd = CreateWindowExW(ex, class.lpszClassName, w!("test"), WS_OVERLAPPEDWINDOW, 40, 40, 1000, 600, None, None, None, None).unwrap();
            // Cloaked: composed by Windows, but not on the screen. (One made see-through gets no swap chain.)
            DwmSetWindowAttribute(hwnd, 13, &1i32, 4).ok().unwrap();
            // (As larp-hle marks the title's.)
            SetPropW(hwnd, w!("larp.wndproc"), Some(HANDLE(1 as *mut _))).unwrap();
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = windows::Win32::Graphics::Gdi::UpdateWindow(hwnd);
            send.send(hwnd.0 as usize).unwrap();
            std::thread::sleep(Duration::from_millis(1_000));
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).as_bool() {
                DispatchMessageW(&message);
            }
        }
    });
    let hwnd = HWND(made.recv().unwrap() as *mut _);
    let framed = crate::host::window_pixels(hwnd).unwrap()[0];
    // SAFETY: plain queries of the window's device context, which goes back.
    let pixel = || unsafe {
        let dc = GetDC(Some(hwnd));
        let colour = GetPixel(dc, 200, 200).0;
        ReleaseDC(Some(hwnd), dc);
        colour
    };
    let (before, mut waiting) = (pixel(), Vec::new());
    let (start, mut frame, mut sizes) = (Instant::now(), 0, Vec::new());
    // When the window's size, or whether a picture is shown, changed.
    let (mut made_at, mut steps) = (None, Vec::new());
    while made_at.is_none_or(|at: Instant| at.elapsed() < Duration::from_secs(2)) {
        frame += 1;
        let shown = host.present(&first, &over, frame).is_some();
        let now = crate::host::window_pixels(hwnd).unwrap()[0];
        if steps.last().is_none_or(|s: &(u128, Size, bool)| (s.1, s.2) != (now, shown)) {
            steps.push((start.elapsed().as_millis(), now, shown));
        }
        match host.shown_in() {
            Some((_, chain, size)) => {
                // SAFETY: a plain query. (Not in a window of ours over it.)
                assert_eq!((shown, unsafe { chain.GetHwnd() }.unwrap()), (true, hwnd));
                made_at.get_or_insert_with(Instant::now);
                if sizes.last() != Some(&size) {
                    sizes.push(size);
                }
            }
            None => waiting.push(pixel()),
        }
        assert!(start.elapsed() < Duration::from_secs(30));
        std::thread::sleep(Duration::from_millis(5));
    }
    let [client, monitor] = crate::host::window_pixels(hwnd).unwrap();
    let wants = fitted(UHD, Window { client, seen: seen(client, monitor) }, false).map_or(UHD, |f| f.buffer);
    eprintln!("framed {framed:?}, borderless {client:?} on {monitor:?}; the swap chain's sizes {sizes:?}; steps (ms, client, shown) {steps:?}; {} presents waited, pixel {before:#x} before", waiting.len());
    assert!(client != framed && client[0] == monitor[0]);
    assert_eq!(sizes, [wants], "one size, the last one");
    assert!(before == 0xFF_FFFF && !waiting.is_empty() && waiting.iter().all(|&p| p == 0), "white before, black while it waits");
    crate::presentqueue::shown_out(host);
}

/// The title's presents into a real window that is resized, made borderless and minimised: the
/// swap chain's buffers follow it, and the card stays. With `LARP_FG_PRESENT_QUEUE=1` and frame
/// generation asked for, on the presents' own queue.
#[test]
#[ignore = "needs a card and a desktop (a window for some seconds); run alone"]
fn the_swap_chain_follows_the_window() {
    use windows::Win32::UI::WindowsAndMessaging::*;
    let own_queue = std::env::var("LARP_FG_PRESENT_QUEUE").is_ok_and(|v| v == "1");
    let host = crate::host::host().expect("a host device");
    let still = |r| crate::resource::HostTexture::for_test(r);
    let first = still(filled(host, [1920, 1080], &noise([1920, 1080])));
    let over = [std::sync::Arc::new(still(filled(host, UHD, &interface())))];
    let mut frame = 0;
    let mut presents = |for_ms: u64| {
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(for_ms) {
            frame += 1;
            assert!(
                host.present(&first, &over, frame).is_some(),
                "present {frame}"
            );
            // SAFETY: a plain query.
            unsafe { host.device.GetDeviceRemovedReason() }
                .unwrap_or_else(|e| panic!("present {frame}: {e}"));
        }
        host.shown_in().unwrap()
    };
    let (hwnd, _, _) = presents(100);
    let place = |w: i32, h: i32| {
        // SAFETY: the layer's own window, whose thread takes the messages.
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_POPUP | WS_VISIBLE).0 as isize);
            SetWindowPos(
                hwnd,
                None,
                0,
                0,
                w,
                h,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            )
            .unwrap();
        }
    };
    let check =
        |(_, chain, size): (HWND, windows::Win32::Graphics::Dxgi::IDXGISwapChain3, Size),
         wants: Size| {
            // SAFETY: a plain query.
            let desc = unsafe { chain.GetDesc1() }.unwrap();
            assert_eq!((size, [desc.Width, desc.Height]), (wants, wants));
        };
    for round in 0..2 {
        if round == 1 {
            if !own_queue {
                break;
            }
            crate::dlssfg::offer_for_test();
            assert_eq!(crate::dlssfg::ask(1), 1);
        }
        for (w, h) in [
            (1280, 720),
            (1920, 1080),
            (1600, 900),
            (640, 360),
            (1920, 1200),
        ] {
            place(w, h);
            let [client, monitor] = crate::host::window_pixels(hwnd).unwrap();
            let kept = presents(100).2;
            let wants = fitted(
                UHD,
                Window {
                    client,
                    seen: seen(client, monitor),
                },
                false,
            )
            .map_or(UHD, |f| f.buffer);
            check(presents(800), wants);
            eprintln!(
                "round {round}: asked {w}x{h}, client {client:?} on {monitor:?}: {kept:?}, then {wants:?}"
            );
        }
        // Minimised: as it was.
        let was = host.shown_in().unwrap().2;
        // SAFETY: as said.
        let _ = unsafe { ShowWindow(hwnd, SW_MINIMIZE) };
        check(presents(700), was);
    }
    assert_eq!(crate::presentqueue::own().is_some(), own_queue);
    // The last presents read the pictures, which end here.
    crate::presentqueue::shown_out(host);
}
