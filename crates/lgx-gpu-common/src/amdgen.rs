//! The generation of an AMD card, by its PCI device id rather than by what its driver offers.
//!
//! The RX 6000 workarounds (`LARP_HEAP_NONUNIFORM`, on RX 5000 `LARP_HEAP_FIRST_LANE`) used to follow a
//! driver property alone: an AMD card whose driver offers no byte offset views
//! (`D3D12_OPTIONS22`) was taken for an RX 6000 card. An RX 9070 XT with the March 2026 driver
//! (Adrenalin 26.3.1, 32.0.23033.1002) offers none either, so it got the RX 6000 workarounds
//! (larp-amd #80). The card's device id says the generation whatever the driver: the id ranges
//! below are AMD's discrete Navi chips. An id outside them (an integrated GPU, a card this table
//! does not know) keeps the driver rule.
//!
//! What card it is at all comes from Windows' kernel where that answers ([`card_ids`]): a program
//! beside the game can make DXGI name another.

use windows::Win32::Graphics::Dxgi::DXGI_ADAPTER_DESC1;
use windows_sys::Wdk::Graphics::Direct3D::*;
use windows_sys::Win32::Foundation::LUID;

/// An AMD card generation the device id names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AmdGen {
    /// RX 5000 (Navi 10, 12, 14).
    Rdna1,
    /// RX 6000 (Navi 21, 22, 23, 24).
    Rdna2,
    /// RX 7000 (Navi 31, 32, 33).
    Rdna3,
    /// RX 9000 (Navi 48, 44).
    Rdna4,
}

impl AmdGen {
    /// The name for the log.
    pub fn name(self) -> &'static str {
        match self {
            AmdGen::Rdna1 => "RDNA 1 (RX 5000)",
            AmdGen::Rdna2 => "RDNA 2 (RX 6000)",
            AmdGen::Rdna3 => "RDNA 3 (RX 7000)",
            AmdGen::Rdna4 => "RDNA 4 (RX 9000)",
        }
    }
}

/// The generation of the discrete AMD card with PCI device id `device_id`, if the table knows it.
pub fn generation(device_id: u32) -> Option<AmdGen> {
    match device_id {
        // Navi 10 (0x731f: RX 5700 XT), Navi 14 (0x7340s: RX 5500), Navi 12 (0x7360).
        0x7310..=0x737f => Some(AmdGen::Rdna1),
        // Navi 21 (0x73bf: RX 6800, 6800 XT, 6900 XT; 0x73a5: RX 6950 XT), Navi 22 (0x73df:
        // RX 6700 XT, 6750 XT), Navi 23 (0x73ff, 0x73ef: RX 6600, 6600 XT, 6650 XT), Navi 24
        // (0x743f: RX 6400, 6500 XT).
        0x73a0..=0x73ff | 0x7420..=0x743f => Some(AmdGen::Rdna2),
        // Navi 31 (0x744c: RX 7900 XTX, XT, GRE), Navi 32 (0x747e: RX 7700 XT, 7800 XT),
        // Navi 33 (0x7480: RX 7600, 7600 XT).
        0x7440..=0x749f => Some(AmdGen::Rdna3),
        // Navi 48 (0x7550: RX 9070, 9070 XT), Navi 44 (0x7590: RX 9060 XT).
        0x7500..=0x75ff => Some(AmdGen::Rdna4),
        _ => None,
    }
}

/// The generation of the card with these PCI ids (vendor and device): none for another maker's, whatever its device id.
pub fn of_ids(ids: Option<(u32, u32)>) -> Option<AmdGen> {
    ids.filter(|&(vendor, _)| vendor == 0x1002).and_then(|(_, id)| generation(id))
}

/// Whether the RX 6000 workarounds go on: by the generation where the table knows the card, else
/// (an unknown id, RDNA 1) by the driver rule, no byte offset views.
pub fn rdna2_workarounds(generation: Option<AmdGen>, byte_offset_views: bool) -> bool {
    match generation {
        Some(AmdGen::Rdna2) => true,
        Some(AmdGen::Rdna3 | AmdGen::Rdna4) => false,
        Some(AmdGen::Rdna1) | None => !byte_offset_views,
    }
}

/// Whether the driver is older than those larp-amd is tested with: an RX 7000 or RX 9000 card
/// whose driver offers no byte offset views (every driver of 2026-11 offers them on these cards;
/// the 26.3.1 of #80 does not).
pub fn driver_too_old(generation: Option<AmdGen>, byte_offset_views: bool) -> bool {
    matches!(generation, Some(AmdGen::Rdna3 | AmdGen::Rdna4)) && !byte_offset_views
}

/// The user-mode driver version `IDXGIAdapter::CheckInterfaceSupport` gives, as Windows writes
/// it (32.0.32029.2010).
pub fn driver_version(umd: i64) -> String {
    let v = umd as u64;
    format!("{}.{}.{}.{}", v >> 48, (v >> 32) & 0xffff, (v >> 16) & 0xffff, v & 0xffff)
}

/// The same as a word, "unknown" where the driver told none.
pub fn driver_words(umd: Option<i64>) -> String {
    umd.map_or_else(|| "unknown".to_owned(), driver_version)
}

/// `ids` (vendor and device) with the card's own maker. A DLL beside the game can tell NVIDIA's
/// vendor id for an AMD card, so that a game offers DLSS (a player's RX 5700 XT was 10de:731f):
/// the card then ran without the AMD workarounds, those against lost cards among them. The
/// device id of a Navi card with a Radeon's name says what it is.
pub fn own_vendor(ids: (u32, u32), name: &str) -> (u32, u32) {
    if ids.0 != 0x1002 && generation(ids.1).is_some() && name.contains("Radeon") { (0x1002, ids.1) } else { ids }
}

/// The PCI vendor and device ids of the card behind `luid` as Windows' kernel has them from the
/// bus. `None` if it does not answer, and under Wine, whose answer is no better than DXGI's.
fn kernel_ids(luid: LUID) -> Option<(u32, u32)> {
    if on_wine() {
        return None;
    }
    let mut open = D3DKMT_OPENADAPTERFROMLUID { AdapterLuid: luid, hAdapter: 0 };
    // SAFETY: the structure the call reads and fills in.
    if unsafe { D3DKMTOpenAdapterFromLuid(&mut open) } < 0 {
        return None;
    }
    // (The first physical card of the adapter: `PhysicalAdapterIndex` 0.)
    let mut data = D3DKMT_QUERY_DEVICE_IDS::default();
    let mut q = D3DKMT_QUERYADAPTERINFO {
        hAdapter: open.hAdapter,
        Type: KMTQAITYPE_PHYSICALADAPTERDEVICEIDS,
        pPrivateDriverData: (&raw mut data).cast(),
        PrivateDriverDataSize: size_of::<D3DKMT_QUERY_DEVICE_IDS>() as u32,
    };
    // SAFETY: an open adapter and a structure of the size given.
    let status = unsafe { D3DKMTQueryAdapterInfo(&mut q) };
    // SAFETY: the adapter opened above.
    unsafe { D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: open.hAdapter }) };
    (status >= 0).then_some((data.DeviceIds.VendorID, data.DeviceIds.DeviceID))
}

/// The card's own ids: the kernel's where it named a card, else what DXGI `told`, put right by
/// the card's name where that says enough ([`own_vendor`]).
fn real_ids(told: (u32, u32), name: &str, kernel: Option<(u32, u32)>) -> (u32, u32) {
    match kernel {
        Some(ids) if !matches!(ids.0, 0 | 0xffff | u32::MAX) => ids,
        _ => own_vendor(told, name),
    }
}

/// The PCI vendor and device ids of the card `desc` describes, whatever a program beside the game
/// makes DXGI say. OptiScaler, for one, can name an AMD card "NVIDIA GeForce RTX 4090", number
/// and all, so that a game offers DLSS: the card then ran without any AMD workaround, and with
/// what is made for NVIDIA's. (NVIDIA's own libraries are asked what they can do, not the ids:
/// DLSS taken over by such a program goes on as it is.)
pub fn card_ids(desc: &DXGI_ADAPTER_DESC1) -> (u32, u32) {
    let luid = LUID { LowPart: desc.AdapterLuid.LowPart, HighPart: desc.AdapterLuid.HighPart };
    real_ids((desc.VendorId, desc.DeviceId), &String::from_utf16_lossy(&desc.Description), kernel_ids(luid))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kernels_ids_go_before_what_dxgi_tells() {
        let (spoof, name) = ((0x10de, 0x2684), "NVIDIA GeForce RTX 4090");
        // Number and name both another card's: only the kernel knows.
        assert_eq!(real_ids(spoof, name, Some((0x1002, 0x731f))), (0x1002, 0x731f));
        assert_eq!(real_ids(spoof, name, Some((0x8086, 0xe20b))), (0x8086, 0xe20b));
        // The card it says it is.
        assert_eq!(real_ids(spoof, name, Some(spoof)), spoof);
        // No answer, or one that names no card: as without it.
        for none in [None, Some((0, 0)), Some((0xffff, 0xffff)), Some((u32::MAX, u32::MAX))] {
            assert_eq!(real_ids(spoof, name, none), spoof);
            assert_eq!(real_ids((0x10de, 0x731f), "AMD Radeon RX 5700 XT", none), (0x1002, 0x731f));
        }
    }

    /// Every card of this PC, whose DXGI nothing changes: the kernel answers, and says the same.
    #[test]
    fn the_kernel_names_the_cards_dxgi_names() {
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
        // SAFETY: plain queries.
        let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else { return };
        for desc in (0..).map_while(|n| unsafe { factory.EnumAdapters1(n) }.ok()).filter_map(|a| unsafe { a.GetDesc1() }.ok()) {
            let luid = LUID { LowPart: desc.AdapterLuid.LowPart, HighPart: desc.AdapterLuid.HighPart };
            let kernel = kernel_ids(luid);
            eprintln!("{:04x}:{:04x}, the kernel {kernel:04x?}", desc.VendorId, desc.DeviceId);
            assert_eq!(card_ids(&desc), (desc.VendorId, desc.DeviceId));
        }
        assert_eq!(kernel_ids(LUID { LowPart: 0xdead_beef, HighPart: 0x7777 }), None);
    }

    #[test]
    fn generation_by_device_id() {
        // Cards of the reports.
        assert_eq!(generation(0x7550), Some(AmdGen::Rdna4)); // RX 9070 XT (#80: PCI 1002:7550)
        assert_eq!(generation(0x7590), Some(AmdGen::Rdna4)); // RX 9060 XT
        assert_eq!(generation(0x744c), Some(AmdGen::Rdna3)); // RX 7900 XTX
        assert_eq!(generation(0x747e), Some(AmdGen::Rdna3)); // RX 7800 XT
        assert_eq!(generation(0x7480), Some(AmdGen::Rdna3)); // RX 7600
        assert_eq!(generation(0x73bf), Some(AmdGen::Rdna2)); // RX 6800 XT, 6900 XT
        assert_eq!(generation(0x73a5), Some(AmdGen::Rdna2)); // RX 6950 XT
        assert_eq!(generation(0x73df), Some(AmdGen::Rdna2)); // RX 6700 XT, 6750 XT
        assert_eq!(generation(0x73ff), Some(AmdGen::Rdna2)); // RX 6600 XT
        assert_eq!(generation(0x73ef), Some(AmdGen::Rdna2)); // RX 6650 XT
        assert_eq!(generation(0x743f), Some(AmdGen::Rdna2)); // RX 6500 XT
        assert_eq!(generation(0x731f), Some(AmdGen::Rdna1)); // RX 5700 XT
        // Integrated GPUs and ids the table does not know keep the driver rule.
        assert_eq!(generation(0x15bf), None); // Radeon 780M
        assert_eq!(generation(0x164e), None); // Ryzen 7000 desktop graphics
        assert_eq!(generation(0x7380), None);
        assert_eq!(generation(0x0000), None);
    }

    #[test]
    fn a_radeon_under_another_makers_number_is_a_radeon() {
        assert_eq!(own_vendor((0x10de, 0x731f), " AMD Radeon RX 5700 XT\0"), (0x1002, 0x731f));
        assert_eq!(own_vendor((0x1002, 0x731f), "AMD Radeon RX 5700 XT"), (0x1002, 0x731f));
        // A name or a number alone is not enough.
        assert_eq!(own_vendor((0x10de, 0x2684), "AMD Radeon RX 5700 XT"), (0x10de, 0x2684));
        assert_eq!(own_vendor((0x10de, 0x731f), "NVIDIA GeForce RTX 4090"), (0x10de, 0x731f));
        assert_eq!(own_vendor((0x10de, 0x1b80), "NVIDIA GeForce GTX 1080"), (0x10de, 0x1b80));
    }

    #[test]
    fn rdna2_workarounds_by_card_then_driver() {
        // #80: an RX 9070 XT whose old driver offers no byte offset views keeps them off.
        assert!(!rdna2_workarounds(Some(AmdGen::Rdna4), false));
        assert!(!rdna2_workarounds(Some(AmdGen::Rdna4), true));
        assert!(!rdna2_workarounds(Some(AmdGen::Rdna3), false));
        // An RX 6000 card has them on, whatever its driver offers.
        assert!(rdna2_workarounds(Some(AmdGen::Rdna2), false));
        assert!(rdna2_workarounds(Some(AmdGen::Rdna2), true));
        // Unknown ids and RDNA 1: the driver rule, as before.
        assert!(rdna2_workarounds(None, false));
        assert!(!rdna2_workarounds(None, true));
        assert!(rdna2_workarounds(Some(AmdGen::Rdna1), false));
    }

    #[test]
    fn old_driver_warned_on_rx7000_and_rx9000_only() {
        assert!(driver_too_old(Some(AmdGen::Rdna4), false));
        assert!(driver_too_old(Some(AmdGen::Rdna3), false));
        assert!(!driver_too_old(Some(AmdGen::Rdna4), true));
        assert!(!driver_too_old(Some(AmdGen::Rdna2), false));
        assert!(!driver_too_old(None, false));
    }

    #[test]
    fn driver_version_as_windows_writes_it() {
        let v = |a: u64, b: u64, c: u64, d: u64| (a << 48 | b << 32 | c << 16 | d) as i64;
        assert_eq!(driver_version(v(32, 0, 32029, 2010)), "32.0.32029.2010");
        assert_eq!(driver_version(v(32, 0, 23033, 1002)), "32.0.23033.1002");
        assert_eq!(driver_version(v(32, 0, 21045, 29003)), "32.0.21045.29003");
        assert_eq!(driver_words(Some(v(31, 0, 21925, 1000))), "31.0.21925.1000");
        assert_eq!(driver_words(None), "unknown");
    }
}

pub(crate) fn on_wine() -> bool {
    static WINE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *WINE.get_or_init(|| {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
        // SAFETY: plain lookups in ntdll, always loaded.
        unsafe {
            let ntdll = GetModuleHandleA(c"ntdll.dll".as_ptr().cast());
            !ntdll.is_null() && GetProcAddress(ntdll, c"wine_get_version".as_ptr().cast()).is_some()
        }
    })
}
