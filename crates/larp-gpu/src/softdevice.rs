//! Tests on Windows' software device, one at a time in the program: every test that runs by default and
//! makes a device on it holds [`one`] from before the device to after its last object. D3D12 gives a
//! process one device an adapter, so tests at once share it, and the test program has ended in
//! `d3d10warp.dll` with an access violation while several did.

use std::sync::{Mutex, MutexGuard};

static ONE: Mutex<()> = Mutex::new(());

/// The software device is the caller's until this goes: named first in a test, it goes last.
pub(crate) fn one() -> MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

/// A device on the AMD card, for a check on the card: Direct3D's own first adapter may be the processor's graphics.
/// None there: the first adapter's.
#[cfg(test)]
pub(crate) fn card() -> windows::Win32::Graphics::Direct3D12::ID3D12Device {
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    use windows::Win32::Graphics::Direct3D12::{D3D12CreateDevice, ID3D12Device};
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIFactory6};
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: plain queries and creations.
    unsafe {
        let factory: IDXGIFactory6 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
        let amd = (0..).map_while(|n| factory.EnumAdapters1(n).ok()).find(|a| a.GetDesc1().is_ok_and(|d| d.VendorId == 0x1002));
        match amd {
            Some(adapter) => {
                let name = adapter.GetDesc1().map(|d| String::from_utf16_lossy(&d.Description)).unwrap_or_default();
                println!("on {}", name.trim_end_matches('\0'));
                D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device)
            }
            None => D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device),
        }
        .expect("a device");
    }
    device.expect("a device")
}

/// The debug layer for the devices made from now on, where `LARP_D3D12_DEBUG` asks for it (as the host's own is).
#[cfg(test)]
pub(crate) fn layer() {
    use windows::Win32::Graphics::Direct3D12::{D3D12GetDebugInterface, ID3D12Debug};
    if std::env::var_os("LARP_D3D12_DEBUG").is_none() {
        return;
    }
    let mut debug: Option<ID3D12Debug> = None;
    // SAFETY: a plain query, before the caller's device.
    unsafe {
        D3D12GetDebugInterface(&mut debug).expect("the debug layer");
        debug.expect("the debug layer").EnableDebugLayer();
    }
}

/// The debug layer's warnings and worse kept of `device`; none without the layer. All are printed, and forgotten there.
/// Two are left out of the answer, as they are about no use of anything: that a newer call asks for the device's features
/// (989), and that a buffer's first state is always the common one (1328).
#[cfg(test)]
pub(crate) fn said(device: &windows::Win32::Graphics::Direct3D12::ID3D12Device) -> Vec<String> {
    use windows::Win32::Graphics::Direct3D12::{D3D12_MESSAGE, D3D12_MESSAGE_SEVERITY_WARNING, ID3D12InfoQueue};
    use windows::core::Interface;
    let Ok(info) = device.cast::<ID3D12InfoQueue>() else {
        assert!(std::env::var_os("LARP_D3D12_DEBUG").is_none(), "asked for, and there is no debug layer");
        return Vec::new();
    };
    // SAFETY: each message is read into a buffer of the size the layer said, on 8 bytes.
    unsafe {
        let all = info.GetNumStoredMessages();
        let said: Vec<String> = (0..all)
            .filter_map(|i| {
                let mut len = 0;
                info.GetMessage(i, None, &mut len).ok()?;
                let mut bytes = vec![0u64; len.div_ceil(8)];
                let m = bytes.as_mut_ptr().cast::<D3D12_MESSAGE>();
                info.GetMessage(i, Some(m), &mut len).ok()?;
                let m = &*m;
                (m.Severity.0 <= D3D12_MESSAGE_SEVERITY_WARNING.0)
                    .then(|| format!("{}: {}", m.ID.0, std::ffi::CStr::from_ptr(m.pDescription.cast()).to_string_lossy()))
            })
            .collect();
        let dropped = info.GetNumMessagesDiscardedByMessageCountLimit();
        println!("debug layer: {all} messages kept, {dropped} not kept, {} warnings or worse", said.len());
        said.iter().for_each(|s| println!("    {s}"));
        info.ClearStoredMessages();
        said.into_iter().filter(|s| !s.starts_with("989: ") && !s.starts_with("1328: ")).collect()
    }
}

/// The name of the card `device` is on.
#[cfg(test)]
pub(crate) fn name(device: &windows::Win32::Graphics::Direct3D12::ID3D12Device) -> String {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4};
    // SAFETY: plain queries.
    unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
        let adapter: IDXGIAdapter1 = factory.EnumAdapterByLuid(device.GetAdapterLuid()).expect("an adapter");
        let desc = adapter.GetDesc1().expect("a description");
        String::from_utf16_lossy(&desc.Description).trim_end_matches('\0').to_owned()
    }
}
