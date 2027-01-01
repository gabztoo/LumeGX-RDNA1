//! Objects named without a reference count of their own (`LARP_MESH_LENT`).
//!
//! A gathered mesh execution (`crate::draw` `DeferredMesh`) names two pipelines, two root signatures and its argument
//! buffers until its batch is recorded, and the list it is gathered for keeps the same objects until its commands have
//! run (`HostList::keep`). A count up and a count down for each name, on a line all recording threads write, hold nothing
//! the list does not. With the switch on the names are lent: plain pointers, good while the list keeps the objects.

use std::mem::ManuallyDrop;
use std::ops::Deref;

use windows::core::Interface;

/// `LARP_MESH_LENT`: on unless `0`; `turns`.
static SWITCH: larp_core::turns::Switch = larp_core::turns::Switch::new("LARP_MESH_LENT", true);

/// `LARP_KEEP_PLAIN`: on unless `0`; `turns`. What a list keeps is counted through the pointer it was given, without asking
/// the object for another first (`crate::host` `keep_locked`).
static KEEP: larp_core::turns::Switch = larp_core::turns::Switch::new("LARP_KEEP_PLAIN", true);

fn on() -> bool {
    #[cfg(test)]
    if let Some(on) = tests::LENT.get() {
        return on;
    }
    SWITCH.on()
}

pub(crate) fn keep_plain() -> bool {
    KEEP.on()
}

/// An object, with a count of its own or lent.
pub(crate) struct Lent<T: Interface> {
    object: ManuallyDrop<T>,
    counted: bool,
}

impl<T: Interface> Lent<T> {
    /// `object` with a count of its own.
    pub(crate) fn counted(object: &T) -> Lent<T> {
        Lent { object: ManuallyDrop::new(object.clone()), counted: true }
    }

    /// `object` lent, or with a count of its own where the switch is off.
    ///
    /// # Safety
    /// Something else holds `object` for as long as this is dereferenced. (To drop it later is allowed: that touches nothing.)
    pub(crate) unsafe fn lent(object: &T) -> Lent<T> {
        if !on() {
            return Lent::counted(object);
        }
        // SAFETY: an interface is one pointer; the copy is never released ([`Drop`]).
        Lent { object: ManuallyDrop::new(unsafe { std::mem::transmute_copy::<T, T>(object) }), counted: false }
    }
}

impl<T: Interface> Deref for Lent<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.object
    }
}

impl<T: Interface> Drop for Lent<T> {
    fn drop(&mut self) {
        if self.counted {
            // SAFETY: the count taken in [`Lent::counted`], given back once.
            unsafe { ManuallyDrop::drop(&mut self.object) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::*;

    thread_local! {
        /// In place of the switch on this thread.
        pub(super) static LENT: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    }

    /// The counts `object` has now.
    fn counts(object: &ID3D12Resource) -> u32 {
        let raw = object.as_raw();
        // SAFETY: a live COM object: one count up and the same down again, which says what is left.
        unsafe {
            let table = *raw.cast::<*const windows::core::IUnknown_Vtbl>();
            ((*table).AddRef)(raw);
            ((*table).Release)(raw)
        }
    }

    fn buffer(device: &ID3D12Device) -> ID3D12Resource {
        let props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: 256,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut made = None;
        // SAFETY: a plain creation.
        unsafe {
            device
                .CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_GENERIC_READ, None, &mut made)
                .unwrap();
        }
        made.unwrap()
    }

    /// A lent name takes no count and gives none back, a counted one takes one and gives it back; both name the object.
    #[test]
    fn a_lent_name_leaves_the_count_alone() {
        let _one = crate::softdevice::one();
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain creations on the software adapter.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
            let adapter: IDXGIAdapter = factory.EnumWarpAdapter().unwrap();
            D3D12CreateDevice(&adapter, windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0, &mut device).unwrap();
        }
        let object = buffer(&device.unwrap());
        let before = counts(&object);
        LENT.set(Some(true));
        // SAFETY: `object` lives to the end of the test.
        let lent = unsafe { Lent::lent(&object) };
        LENT.set(None);
        assert_eq!((counts(&object), lent.as_raw()), (before, object.as_raw()));
        let counted = Lent::counted(&object);
        assert_eq!((counts(&object), counted.as_raw()), (before + 1, object.as_raw()));
        drop(lent);
        assert_eq!(counts(&object), before + 1);
        drop(counted);
        assert_eq!(counts(&object), before);
    }

    /// What a gathered item names lives while the list keeps it, though the title lets go of it before the batch is
    /// recorded; the list's release lets go of it, once.
    #[test]
    #[ignore = "a host device: LARP_WARP=1, and once with LARP_KEEP_PLAIN=0; run alone"]
    fn the_list_holds_what_an_item_names() {
        LENT.set(Some(true));
        let host = crate::host::host().unwrap();
        let list = host.new_list().unwrap();
        let object = buffer(&host.device);
        let watch = object.clone();
        let alone = counts(&watch);
        // SAFETY: the list keeps it from here to its release, and it is not asked after that.
        let item = unsafe { Lent::lent(&object) };
        LENT.set(None);
        list.keep(&object);
        list.keep(&object);
        assert_eq!(counts(&watch), alone + 1, "one count of the list's, none of the item's");
        drop(object);
        assert_eq!(counts(&watch), alone);
        // SAFETY: a live buffer: the list holds it.
        assert_eq!(unsafe { item.GetGPUVirtualAddress() }, unsafe { watch.GetGPUVirtualAddress() });
        list.close();
        list.release();
        assert_eq!(counts(&watch), alone - 1, "the list let go of it");
        drop(item);
        assert_eq!(counts(&watch), alone - 1, "the item had nothing to give back");
    }
}
