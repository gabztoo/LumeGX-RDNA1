//! Command signatures: device +0x148 `CreateCommandSignature(desc, root, iid, out)`, the title's
//! one-argument signatures for `ExecuteIndirect` ([`crate::rec::indirect`]).
//!
//! The title makes five in 0x142478440, each `{stride, 1, &arg, 0}` with no root signature: `qword_1475E75D8` draw
//! (stride 16, type 0), `qword_1475E75E0` indexed draw (20, type 1), `qword_1475E75E8` a console-only type 105 (12
//! bytes; the console's "dispatch single"), `qword_1475E75F0` dispatch (12, type 2) and `qword_1475E75F8` mesh
//! dispatch (12, type 10). Every one is made (the title keeps them all). Type 105 comes with flags 0 (its descriptor
//! is written as one 64-bit word): a dispatch by groups. What runs in place and what is refused:
//! [`crate::rec::indirect`].

use lgx_gpu_common::object::{self, COMMAND_SIGNATURE as KIND, answer, guid, hand_out, missing_table, release_boxed};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_INDIRECT_ARGUMENT_DESC, D3D12_INDIRECT_ARGUMENT_TYPE,
    D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH, D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH_MESH, D3D12_INDIRECT_ARGUMENT_TYPE_DRAW,
    D3D12_INDIRECT_ARGUMENT_TYPE_DRAW_INDEXED,
};

use super::{
    E_INVALIDARG, HRESULT, IID_DEVICE_CHILD, IID_OBJECT, IID_PAGEABLE, IID_UNKNOWN, Iid, Object, Table, This,
    d3d12_object, is_ours, once, parent_device, put,
};

/// `ID3D12CommandSignature`.
pub const IID: Iid = guid(0xc36a797c, 0xec80, 0x4f0a, [0x89, 0x85, 0xa7, 0xb2, 0x47, 0x50, 0x82, 0xd1]);
const IIDS: [Iid; 5] = [IID, IID_PAGEABLE, IID_DEVICE_CHILD, IID_OBJECT, IID_UNKNOWN];

/// IUnknown 3, object 4, device child 1, room.
pub const SLOTS: usize = 16;

/// What a signature's one argument is, for the layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Draw,
    DrawIndexed,
    /// Through the dispatch records kernel (T9).
    Dispatch,
    /// Through the mesh records kernel (T9).
    DispatchMesh,
    /// No host form: the console's type 105 counted in threads, a state-changing argument, or more than one argument.
    Other(i32),
}

/// The console's single dispatch argument: a 12-byte record of x, y, z groups, as `DISPATCH`, unless its flags (the
/// argument's first word after the type) carry [`IN_THREADS`].
pub(crate) const DISPATCH_SINGLE: i32 = 105;
/// The single dispatch counts threads, not groups: no host form yet.
const IN_THREADS: u32 = 0x20;

impl Form {
    fn of(arg: &D3D12_INDIRECT_ARGUMENT_DESC) -> Form {
        match arg.Type {
            D3D12_INDIRECT_ARGUMENT_TYPE_DRAW => Form::Draw,
            D3D12_INDIRECT_ARGUMENT_TYPE_DRAW_INDEXED => Form::DrawIndexed,
            D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH => Form::Dispatch,
            D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH_MESH => Form::DispatchMesh,
            D3D12_INDIRECT_ARGUMENT_TYPE(DISPATCH_SINGLE) => {
                // SAFETY: every member of the union starts with a 32-bit word; read as the console's flags.
                let flags = unsafe { arg.Anonymous.Constant.RootParameterIndex };
                if flags & IN_THREADS == 0 {
                    Form::Dispatch
                } else {
                    once!(warn, flags, "lgx: a single dispatch signature counted in threads has no host form");
                    Form::Other(DISPATCH_SINGLE)
                }
            }
            other => Form::Other(other.0),
        }
    }

    /// Bytes of one argument record of this form.
    pub fn size(self) -> u64 {
        match self {
            Form::Draw => 16,
            Form::DrawIndexed => 20,
            Form::Dispatch | Form::DispatchMesh | Form::Other(_) => 12,
        }
    }
}

#[repr(C)]
pub struct Signature {
    obj: Object,
    pub stride: u32,
    pub form: Form,
}

/// The signature behind `this`, if it is one of ours.
pub fn signature(this: This) -> Option<&'static Signature> {
    // SAFETY: ours by its table; the title holds the object while a list uses it.
    is_ours(this, &TABLE).then(|| unsafe { &*this.cast::<Signature>() })
}

/// The title's `D3D12_COMMAND_SIGNATURE_DESC`.
#[repr(C)]
pub struct Desc {
    pub stride: u32,
    pub count: u32,
    pub args: *const D3D12_INDIRECT_ARGUMENT_DESC,
    pub node_mask: u32,
}

/// Device +0x148 `CreateCommandSignature(desc, root, iid, out)`.
pub(crate) extern "system" fn create(_: This, desc: *const Desc, _root: This, iid: *const Iid, out: *mut This) -> HRESULT {
    put(out, std::ptr::null());
    // SAFETY: the title's description, valid for this call.
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    if desc.count == 0 || desc.args.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: `count` argument descriptions (D3D12).
    let args = unsafe { std::slice::from_raw_parts(desc.args, desc.count as usize) };
    let form = if args.len() == 1 { Form::of(&args[0]) } else { Form::Other(-(args.len() as i32)) };
    if let Form::Other(ty) = form {
        once!(info, "lgx: a command signature with no host form (type {ty}); its indirect calls are refused");
    }
    let s = Box::new(Signature { obj: Object::new(&TABLE), stride: desc.stride, form });
    hand_out(KIND, s, iid, &IIDS, out)
}

extern "system" fn query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    answer(KIND, iid, object::is(iid, &IIDS).then_some(this), out)
}

extern "system" fn release(this: This) -> u32 {
    release_boxed::<Signature>(this)
}

static TABLE: Table<SLOTS> = {
    let mut f = d3d12_object(missing_table::<KIND, SLOTS>());
    f[0] = query as *const ();
    f[2] = release as *const ();
    f[7] = parent_device as *const (); // 0x38
    Table(f)
};
pub(crate) fn table() -> &'static Table<SLOTS> { &TABLE } // the slot coverage

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::{D3D12_INDIRECT_ARGUMENT_DESC_0, D3D12_INDIRECT_ARGUMENT_DESC_0_1};

    fn arg(ty: i32, flags: u32) -> D3D12_INDIRECT_ARGUMENT_DESC {
        D3D12_INDIRECT_ARGUMENT_DESC {
            Type: D3D12_INDIRECT_ARGUMENT_TYPE(ty),
            Anonymous: D3D12_INDIRECT_ARGUMENT_DESC_0 {
                Constant: D3D12_INDIRECT_ARGUMENT_DESC_0_1 { RootParameterIndex: flags, DestOffsetIn32BitValues: 0, Num32BitValuesToSet: 0 },
            },
        }
    }

    #[test]
    fn the_console_single_dispatch_is_a_dispatch_unless_counted_in_threads() {
        assert_eq!(Form::of(&arg(105, 0)), Form::Dispatch);
        assert_eq!(Form::of(&arg(105, IN_THREADS)), Form::Other(105));
        assert_eq!(Form::of(&arg(D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH.0, 0)), Form::Dispatch);
        assert_eq!(Form::Dispatch.size(), 12);
    }
}
