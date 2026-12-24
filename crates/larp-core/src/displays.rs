//! The display devices of this PC as Windows' device list has them. A DLL beside the game can
//! change what DXGI tells of a card (its maker, number and name, so that a game offers DLSS); it
//! does not change this list.

/// The display devices plugged in now, as Windows names them (`PCI\VEN_10DE&DEV_2484&…`), or
/// `None` when Windows cannot list them. Unlike the registry's class keys, which keep an entry
/// for every card a PC has had, this holds only the devices present, laptops' render-only cards
/// included.
#[cfg(windows)]
pub fn present() -> Option<Vec<String>> {
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        CM_GETIDLIST_FILTER_CLASS, CM_GETIDLIST_FILTER_PRESENT, CM_Get_Device_ID_List_SizeW, CM_Get_Device_ID_ListW, CR_BUFFER_SMALL,
        CR_SUCCESS,
    };
    let class = windows_sys::core::w!("{4d36e968-e325-11ce-bfc1-08002be10318}");
    let flags = CM_GETIDLIST_FILTER_CLASS | CM_GETIDLIST_FILTER_PRESENT;
    // A device can arrive between the two calls: then the list is a little longer; ask again.
    for _ in 0..3 {
        let mut len = 0u32;
        // SAFETY: a terminated class name; `len` receives the list's length in characters.
        if unsafe { CM_Get_Device_ID_List_SizeW(&mut len, class, flags) } != CR_SUCCESS {
            return None;
        }
        let mut buf = vec![0u16; len as usize + 1];
        // SAFETY: a buffer of `buf.len()` characters.
        match unsafe { CM_Get_Device_ID_ListW(class, buf.as_mut_ptr(), buf.len() as u32, flags) } {
            CR_SUCCESS => return Some(buf.split(|&c| c == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy).collect()),
            CR_BUFFER_SMALL => continue,
            _ => return None,
        }
    }
    None
}

#[cfg(not(windows))]
pub fn present() -> Option<Vec<String>> {
    None
}

/// A device name of NVIDIA's (PCI vendor 10DE).
pub fn is_nvidia(id: &str) -> bool {
    id.to_ascii_uppercase().contains("VEN_10DE")
}

/// Whether the card DXGI tells of as `told` (its vendor and device ids) is an NVIDIA card that is
/// in the PC: one of `present` ([`present`]) has the same ids. Without `told`, whether any NVIDIA
/// card is there; without a list, what DXGI says.
pub fn is_nvidia_card(told: Option<(u32, u32)>, present: Option<&[String]>) -> bool {
    let present = present.filter(|ids| ids.iter().any(|id| id.to_ascii_uppercase().contains("VEN_")));
    match (told, present) {
        (Some((vendor, _)), None) => vendor == 0x10de,
        (Some((vendor, device)), Some(ids)) => {
            let card = format!("VEN_{vendor:04X}&DEV_{device:04X}");
            vendor == 0x10de && ids.iter().any(|id| id.to_ascii_uppercase().contains(&card))
        }
        (None, Some(ids)) => ids.iter().any(|id| is_nvidia(id)),
        (None, None) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvidia_by_pci_vendor_only() {
        assert!(is_nvidia(r"PCI\VEN_10DE&DEV_2484&SUBSYS_146B10DE&REV_A1\4&1A2B3C4D&0&0008"));
        assert!(is_nvidia(r"pci\ven_10de&dev_1f08"));
        // AMD (an RX 5500 XT), Intel and Microsoft's basic display driver.
        assert!(!is_nvidia(r"PCI\VEN_1002&DEV_7340&SUBSYS_0B0E1002&REV_C5\6&2D5F1E3&0&00000019"));
        assert!(!is_nvidia(r"PCI\VEN_8086&DEV_9BC5&SUBSYS_86941043&REV_05\3&11583659&0&10"));
        assert!(!is_nvidia(r"ROOT\BasicDisplay\0000"));
    }

    #[test]
    fn an_nvidia_card_is_one_the_pc_has() {
        let radeon = [r"PCI\VEN_1002&DEV_731F&SUBSYS_57011682&REV_C1\6&2D5F1E3&0&00000019".to_owned()];
        let geforce = [r"pci\ven_10de&dev_2484&subsys_146b10de&rev_a1\4&1a2b3c4d&0&0008".to_owned()];
        let both = [radeon[0].clone(), geforce[0].clone()];
        let card = |told, present: &[String]| is_nvidia_card(told, Some(present));
        assert!(card(Some((0x10de, 0x2484)), &geforce) && card(Some((0x10de, 0x2484)), &both));
        assert!(!card(Some((0x1002, 0x731f)), &radeon));
        // A Radeon told as NVIDIA's: under its own number, or as another card altogether.
        assert!(!card(Some((0x10de, 0x731f)), &radeon) && !card(Some((0x10de, 0x2684)), &radeon));
        // The Radeon of a PC with both, and so told.
        assert!(!card(Some((0x1002, 0x731f)), &both) && !card(Some((0x10de, 0x731f)), &both));
        // DXGI silent; no list; neither.
        assert!(card(None, &geforce) && !card(None, &radeon));
        for none in [None, Some(&[][..])] {
            assert!(is_nvidia_card(Some((0x10de, 0x2484)), none));
            assert!(!is_nvidia_card(Some((0x1002, 0x731f)), none) && !is_nvidia_card(None, none));
        }
    }
}
