//! That a program says how far it goes, and that a dispatch that goes further than what is bound is told of.
use super::*;

fn value(source: &str, text: &str, constants: &[u32]) -> Result<i128, String> {
    let of = |r: u32, s: u32, k: u32| (r == 0 && s == 0).then(|| constants.get(k as usize).copied()).flatten();
    Source::of(source).value(text, &of, Some([5, 2]), 0)
}

#[test]
fn a_reach_is_worked_out_from_the_shaders_own_words() {
    let source = "cbuffer C : register(b0) {\n    uint a; float3 b; // c\n    uint2 c; uint3 d;\n    float e;\n};\nstatic const uint TEN = 10, TWICE = 2 * TEN;   // both\n#define HERE (e & ~31u)\n#ifdef X\nstatic const uint ONE = 1;\n#else\nstatic const uint ONE = 3;\n#endif\n";
    // (`c` begins a row, for `b` filled the first; `d` does not fit behind it.)
    let set: Vec<u32> = (0..12).collect();
    for (text, is) in [
        ("a", 0), ("b", 1), ("c", 4), ("d", 8), ("e", 11), ("TWICE + 4", 24), ("ONE * 4", 12), ("(TEN + 2) / 5 * 4 % 5", 3), ("max(TEN, d) - min(3, 1)", 9), ("d != 0 ? 7 : TEN", 7),
        ("a == 1 || c >= 4 && 0x10 >> 1 == 8", 1), ("(5 & 6 | 8) << 1", 24), ("group_x * group_y", 10), ("defined(TEN) + defined(NONE) * 5", 1), ("~0 & 255", 255),
    ] {
        assert_eq!(value(source, text, &set), Ok(is), "{text}");
    }
    assert_eq!(value(source, "HERE", &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 100]), Ok(96));
    assert!(value(source, "e", &[1]).unwrap_err().contains("never set"));
    assert!(value(source, "nobody * 4", &set).unwrap_err().contains("no name"));
    // Only the side that is chosen is worked out; the other one still has to be written well.
    for (text, is) in [
        ("defined(NOT_THERE) ? NOT_THERE + 32768 * 12 : TEN", 10), ("defined(TEN) ? TEN : NOT_THERE / NOT_THERE", 10), ("defined(NOT_THERE) ? (defined(TEN) ? NOT_THERE : 1) : defined(TEN) ? 5 : nobody", 5),
        ("defined(nobody) && nobody > 3", 0), ("defined(TEN) || nobody > 3", 1), ("a == 0 ? 7 : TEN / a", 7), ("min(defined(nobody) ? nobody : 4, TEN)", 4),
    ] {
        assert_eq!(value(source, text, &set), Ok(is), "{text}");
    }
    assert!(value(source, "defined(TEN) ? NOT_THERE : TEN", &set).unwrap_err().contains("no name"));
    assert!(value(source, "(defined(TEN) ? TEN : nobody) + nobody", &set).is_err(), "asked for again behind the choice");
    for broken in ["defined(TEN) ? TEN : (nobody", "TEN +", "(TEN", "TEN TEN", "min(TEN)", "d ? 1", "TEN / a"] {
        assert!(value(source, broken, &set).is_err(), "{broken}");
    }
}

#[test]
fn a_buffer_and_its_reaches_are_read_from_the_source() {
    let s = Source::of("RWByteAddressBuffer out_words : register(u3, space2); // what for; reach: 12\nStructuredBuffer<uint> few : register(t0);\n// reach out_words in one, two: 8\nTexture2D<float> t : register(t1);\n");
    assert_eq!(s.buffers.len(), 2);
    let b = s.buffer(true, 3, 2).expect("it");
    assert_eq!([s.reach(("one", "one"), b), s.reach(("two_small", "two"), b), s.reach(("three", "three"), b)], [Some(("8", true)), Some(("8", true)), Some(("12", false))]);
    assert_eq!(s.reach(("one", "one"), s.buffer(false, 0, 0).expect("the other")), None);
}

/// Every program of ours, made as the passes make them: each root buffer it uses has its reach said beside the shader.
#[test]
fn every_program_says_how_far_it_goes() {
    crate::screenprobes::compile_all();
    // (Other tests beside this one make a few small ones of their own.)
    let mut unsaid: Vec<String> = all().iter().filter(|p| &*p.text != PLANTED && p.text.len() > 1000).flat_map(|p| p.uses.iter().filter_map(|&u| p.unsaid(u)).collect::<Vec<_>>()).collect();
    unsaid.sort();
    unsaid.dedup();
    assert!(all().len() > 100, "{} programs", all().len());
    assert!(unsaid.is_empty(), "{} of {} programs:\n{}", unsaid.len(), all().len(), unsaid.join("\n"));
}

/// The device, a list on it and what holds it, for what is only recorded.
fn recording() -> (ID3D12Device, ID3D12GraphicsCommandList, ID3D12CommandAllocator) {
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
    // SAFETY: plain creations.
    unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
        let adapter: IDXGIAdapter = factory.EnumWarpAdapter().expect("the software adapter");
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).expect("a device");
        let device = device.expect("a device");
        watch(&device);
        let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
        let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).expect("a list");
        (device, list, alloc)
    }
}
fn a_buffer(device: &ID3D12Device, bytes: u64) -> ID3D12Resource {
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a plain creation.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut made).expect("a buffer") };
    made.expect("a buffer")
}
fn a_program(device: &ID3D12Device, source: &str, entry: windows::core::PCSTR) -> ID3D12PipelineState {
    a_program_with(device, source, entry, None)
}
fn a_program_with(device: &ID3D12Device, source: &str, entry: windows::core::PCSTR, root: Option<&ID3D12RootSignature>) -> ID3D12PipelineState {
    let code = crate::host::compile(source, entry, windows::core::s!("cs_5_1")).expect("it compiles");
    // SAFETY: the program carries its root signature, or is given one, which lives through the call.
    unsafe { device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC { pRootSignature: std::mem::ManuallyDrop::new(root.cloned()), CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() }, ..Default::default() }).expect("a pipeline") }
}

const PLANTED: &str = "
#define RS \"RootConstants(num32BitConstants=2, b0), UAV(u0), UAV(u1)\"
cbuffer C : register(b0) { uint many; uint more; };
RWByteAddressBuffer means : register(u0); // reach: many * 4
RWByteAddressBuffer other : register(u1);
[RootSignature(RS)] [numthreads(64, 1, 1)] void first(uint i : SV_DispatchThreadID) { if (i < many) means.Store(i * 4, i); }
[RootSignature(RS)] [numthreads(64, 1, 1)] void second(uint i : SV_DispatchThreadID) { if (i < more) means.Store((many + i) * 4, i); }
// reach means in second: (many + more) * 4
[RootSignature(RS)] [numthreads(64, 1, 1)] void unsaid(uint i : SV_DispatchThreadID) { if (i < many) other.Store(i * 4, i); }
";

/// The faults there have been, each planted: a buffer too short, a constant never set, another pass's buffer left bound at the same
/// place, a part of the title's memory taken for more than its view names, and a program that says nothing.
#[test]
fn each_fault_there_has_been_is_told() {
    let _one = crate::softdevice::one();
    let (device, list, _alloc) = recording();
    let (first, second, unsaid) = (a_program(&device, PLANTED, windows::core::s!("first")), a_program(&device, PLANTED, windows::core::s!("second")), a_program(&device, PLANTED, windows::core::s!("unsaid")));
    let code = crate::host::compile(PLANTED, windows::core::s!("first"), windows::core::s!("cs_5_1")).expect("it compiles");
    let (long, short) = (a_buffer(&device, 1024), a_buffer(&device, 512));
    let why = || faults(Some(&list)).into_iter().map(|f| format!("{}/{}: {}", f.program, f.buffer, f.why)).collect::<Vec<_>>().join("; ");
    // SAFETY: an open list, which is never run, and live objects.
    unsafe {
        let root: ID3D12RootSignature = device.CreateRootSignature(0, &code).expect("a root signature");
        let (long, short) = (long.GetGPUVirtualAddress(), short.GetGPUVirtualAddress());
        list.SetComputeRootSignature(&root);
        list.SetPipelineState(&first);
        list.SetComputeRootUnorderedAccessView(1, long);
        list.Dispatch(2, 1, 1);
        assert!(why().contains("`many` was never set"));
        list.SetComputeRoot32BitConstants(0, 2, [128u32, 100].as_ptr().cast(), 0);
        list.Dispatch(2, 1, 1);
        assert_eq!(why(), "");
        // The first's own is long enough for the second as well; then another pass binds the title's back, which is not.
        list.SetPipelineState(&second);
        list.Dispatch(2, 1, 1);
        assert_eq!(why(), "");
        list.SetComputeRootUnorderedAccessView(1, short);
        list.SetPipelineState(&first);
        list.Dispatch(2, 1, 1);
        assert_eq!(why(), "");
        list.SetPipelineState(&second);
        list.Dispatch(2, 1, 1);
        assert_eq!(why(), "second/means: goes 912 bytes far (`(many + more) * 4`), and 512 are bound");
        // From the middle of a buffer on there is as much less; and of the title's memory only what its view names.
        list.SetPipelineState(&first);
        list.SetComputeRootUnorderedAccessView(1, long + 768);
        list.Dispatch(2, 1, 1);
        assert!(why().contains("and 256 are bound"));
        list.SetComputeRootUnorderedAccessView(1, told(long, 256));
        list.Dispatch(2, 1, 1);
        assert!(why().contains("and 256 are bound"));
        list.SetPipelineState(&unsaid);
        list.SetComputeRootUnorderedAccessView(2, long);
        list.Dispatch(2, 1, 1);
        assert!(why().contains("`other` has no reach"));
        // One that could not be read, and one that nobody saw being made.
        let known = seen(|s| s.roots.insert(root.as_raw() as usize, None));
        list.Dispatch(2, 1, 1);
        assert!(why().contains("could not be read"));
        seen(|s| s.roots.remove(&(root.as_raw() as usize)));
        list.Dispatch(2, 1, 1);
        assert!(why().contains("nobody saw it"));
        seen(|s| s.roots.insert(root.as_raw() as usize, known.expect("it was known")));
        // Another signature leaves nothing bound.
        let other = crate::host::compile(&PLANTED.replace("num32BitConstants=2", "num32BitConstants=3"), windows::core::s!("first"), windows::core::s!("cs_5_1")).expect("it compiles");
        let other: ID3D12RootSignature = device.CreateRootSignature(0, &other).expect("a root signature");
        list.SetComputeRootSignature(&other);
        list.SetPipelineState(&first);
        list.SetComputeRoot32BitConstants(0, 2, [128u32, 100].as_ptr().cast(), 0);
        list.Dispatch(2, 1, 1);
        assert!(why().contains("nothing is bound"));
        list.Close().expect("closed");
    }
}

/// A pass is recorded with each of its buffers (by name; the bytes it goes) as long as it has to be, then with one of them a word shorter:
/// the first is no fault, each other one is, of that very buffer.
fn held_to(device: &ID3D12Device, list: &ID3D12GraphicsCommandList, buffers: &[(&str, u64)], record: &dyn Fn(&[u64])) {
    for short in std::iter::once(usize::MAX).chain((0..buffers.len()).filter(|&k| buffers[k].1 > 4)) {
        let made: Vec<ID3D12Resource> = buffers.iter().enumerate().map(|(k, b)| a_buffer(device, if k == short { b.1 - 4 } else { b.1 })).collect();
        // SAFETY: live buffers.
        record(&made.iter().map(|b| unsafe { b.GetGPUVirtualAddress() }).collect::<Vec<_>>());
        let told: Vec<String> = faults(Some(list)).into_iter().map(|f| f.buffer).collect();
        let is: Vec<&str> = buffers.get(short).map(|b| b.0).into_iter().collect();
        assert_eq!(told, is, "{buffers:?}, the shorter one: {short}");
        std::mem::forget(made);
    }
}

/// The passes that ask the compiler themselves: the ray tracing builders' (made as they make them), the compare and the fetch of the
/// card's copies, and the fed heap's scatter.
#[test]
fn the_builders_and_the_copies_are_held_to_what_they_say() {
    let _one = crate::softdevice::one();
    let (device, list, _alloc) = recording();
    let rt = |which: &str, constants: &[u32], buffers: &[(&str, u64)]| held_to(&device, &list, buffers, &|at| crate::rt::record_for_test(&device, &list, which, constants, at));
    rt("decode", &[5, 0, 4, 100, 9, 8], &[("ib", 100), ("outb", 36), ("pasts", 12)]);
    rt("positions", &[7, 16, 32, 0], &[("vb", 32 + 32 + 6 * 16 + 8), ("outb", 84), ("broken", 4)]);
    rt("floats", &[7, 16, 8, 1, 5], &[("vb", 8 + 6 * 16 + 12), ("outb", 84), ("held", 24 + 4 * 1024)]);
    rt("instances", &[3, 5, 16, 0], &[("src", 208), ("table", 80), ("copies", 20), ("outb", 192), ("misses", 4), ("arrayb", 12)]);
    rt("triangles", &[4, 2, 0, 1, 6, 12, 9, 8, 2, 4, 1, 16, 64, 4, 0, 0], &[("vb", 116), ("ib", 28), ("tf", 64), ("outb", 12 + 36 * 6), ("pasts", 8)]);
    rt("copy", &[16, 64, 3, 64], &[("pool", 112)]);
    let own = |source: &str, root: ID3D12RootSignature, constants: &[u32], reads: usize, groups: u32, buffers: &[(&str, u64)]| {
        let program = a_program_with(&device, source, windows::core::s!("main"), Some(&root));
        // SAFETY: an open list, which is never run, and live objects.
        held_to(&device, &list, buffers, &|at| unsafe {
            list.SetComputeRootSignature(&root);
            list.SetPipelineState(&program);
            list.SetComputeRoot32BitConstants(0, constants.len() as u32, constants.as_ptr().cast(), 0);
            for (k, at) in at.iter().enumerate() {
                if k < reads { list.SetComputeRootShaderResourceView(k as u32 + 1, *at) } else { list.SetComputeRootUnorderedAccessView(k as u32 + 1, *at) }
            }
            list.Dispatch(groups, 1, 1);
        });
        // (The open list names them.)
        std::mem::forget((root, program));
    };
    let compare = crate::host::card_compare_root_signature(&device).expect("a root signature");
    own(crate::host::CARD_COMPARE_WIDE, compare, &[1, 0, 3 << 16, 2, 8, 2], 1, 2, &[("now", 3 << 16), ("hashes", 48), ("differs", 16)]);
    let fetch = crate::host::card_fetch_root_signature(&device).expect("a root signature");
    own(crate::host::CARD_FETCH, fetch, &[1, 0, 3 << 16, 2, 8, 0, 2, 2], 1, 2, &[("now", 3 << 16), ("differs", 16), ("table", 20), ("fetched", 2 * 65552)]);
    let kinds = [D3D12_ROOT_PARAMETER_TYPE_SRV, D3D12_ROOT_PARAMETER_TYPE_SRV, D3D12_ROOT_PARAMETER_TYPE_UAV];
    let params: Vec<_> = std::iter::once(crate::host::root_param_constants(0, 1)).chain(kinds.into_iter().zip([0, 1, 0]).map(|(k, r)| crate::host::root_param_descriptor(k, r))).collect();
    let scatter = crate::host::root_signature_from_params(&device, &params).expect("a root signature");
    let (some, more) = (a_buffer(&device, 256), a_buffer(&device, 256));
    // SAFETY: as above.
    let (src, dst) = unsafe { (some.GetGPUVirtualAddress(), more.GetGPUVirtualAddress()) };
    // (Where the last two go the runs say.)
    let program = a_program_with(&device, crate::feedscatter::SCATTER, windows::core::s!("main"), Some(&scatter));
    held_to(&device, &list, &[("runs", 64)], &|at| unsafe {
        list.SetComputeRootSignature(&scatter);
        list.SetPipelineState(&program);
        list.SetComputeRoot32BitConstants(0, 1, [1u32].as_ptr().cast(), 0);
        list.SetComputeRootShaderResourceView(1, at[0]);
        list.SetComputeRootShaderResourceView(2, src);
        list.SetComputeRootUnorderedAccessView(3, dst);
        list.Dispatch(3, 1, 1);
    });
}

/// A program of ours that went round every place that would have told of it is a fault, in either form of code; one of the title's is none.
#[test]
fn a_program_nobody_told_of_is_a_fault() {
    let _one = crate::softdevice::one();
    let (device, list, _alloc) = recording();
    // (Not through `crate::host::compile`, which tells; and not the code of another test's.)
    let text = PLANTED.replace("first", "stranger").replace("means.Store(i * 4, i)", "means.Store(i * 4, i ^ 77)");
    let (mut code, mut root) = (None, None);
    // SAFETY: the text lives through the call; the blob's own bytes; an open list, which is never run.
    unsafe {
        use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
        D3DCompile(text.as_ptr().cast(), text.len(), None, None, None, windows::core::s!("stranger"), windows::core::s!("cs_5_1"), 0, 0, &mut code, None).expect("it compiles");
        let code = code.expect("code");
        let bytes = std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize());
        root = root.or(device.CreateRootSignature::<ID3D12RootSignature>(0, bytes).ok());
        let pipe = |bytes: &[u8]| device.CreateComputePipelineState::<ID3D12PipelineState>(&D3D12_COMPUTE_PIPELINE_STATE_DESC { CS: D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() }, ..Default::default() }).expect("a pipeline");
        let stranger = pipe(bytes);
        let own = a_buffer(&device, 1024);
        list.SetComputeRootSignature(root.as_ref());
        list.SetComputeRootUnorderedAccessView(1, own.GetGPUVirtualAddress());
        list.SetComputeRoot32BitConstants(0, 2, [128u32, 0].as_ptr().cast(), 0);
        list.SetPipelineState(&stranger);
        list.Dispatch(1, 1, 1);
        let told = faults(Some(&list));
        assert!(told.len() == 1 && told[0].why.contains("nobody said what it is made of"), "{told:?}");
        compiled(&text, "stranger", "cs_5_1", bytes);
        let known = pipe(bytes);
        list.SetPipelineState(&known);
        list.Dispatch(1, 1, 1);
        assert_eq!(faults(Some(&list)), []);
    }
    // The new form: only what is made as ours, and is not said to be the title's.
    let mut code = BUILT.iter().find(|b| !dxil_uses(b.2).is_empty()).map_or_else(Vec::new, |b| b.2.to_vec());
    if code.is_empty() {
        eprintln!("built without a dxc; the new form is skipped");
        return;
    }
    code.push(0);
    assert!(untold(&code).is_none());
    let _ours = ours();
    assert!(untold(&code).is_some());
    titles(&code);
    assert!(untold(&code).is_none());
}

/// What a list did that nobody asked about is not laid to the next one at its address; a list that is opened again keeps its own.
#[test]
fn a_new_list_has_no_faults_of_the_one_before() {
    let _one = crate::softdevice::one();
    let (_device, list, alloc) = recording();
    let left = |at: *mut c_void| Fault { list: at as usize, program: "another test's".into(), buffer: "b".into(), why: "nobody asked".into() };
    let (own, other) = (list.as_raw(), std::ptr::without_provenance_mut(16));
    seen(|s| s.faults.extend([left(own), left(other)]));
    // SAFETY: an open list with nothing in it, closed and opened again; then taken for one just made.
    unsafe {
        list.Close().expect("closed");
        list.Reset(&alloc, None).expect("open again");
        assert_eq!(faults(Some(&list)), [left(own)]);
        seen(|s| s.faults.push(left(own)));
        begun(own, D3D12_COMMAND_LIST_TYPE_DIRECT, std::ptr::null_mut());
    }
    assert_eq!(faults(Some(&list)), []);
    assert!(seen(|s| { let had = s.faults.len(); s.faults.retain(|f| *f != left(other)); had > s.faults.len() }), "another list's stays");
}

/// A list with a table that was not changed is told of, whichever it is: a copy of the shared one as it was, as a card's driver gives one.
#[test]
fn a_list_nobody_looks_at_is_told_of() {
    let _one = crate::softdevice::one();
    let (_device, list, _alloc) = recording();
    assert!(sees(&list));
    // SAFETY: an object of nothing but a table, which is looked at and not called.
    unsafe {
        let own: Box<ID3D12GraphicsCommandList_Vtbl> = Box::new(std::ptr::read(LISTS.was(list.as_raw())));
        let object: Box<*const ID3D12GraphicsCommandList_Vtbl> = Box::new(&*own);
        let object = std::mem::ManuallyDrop::new(ID3D12GraphicsCommandList::from_raw(std::ptr::from_ref(&*object).cast_mut().cast()));
        assert!(!sees(&object));
    }
}

/// A program that says less than it reads: the choice in its last line reads whatever it says, 4 KB past the end.
const SAYS_LESS: &str = "
#define RS \"UAV(u0), UAV(u1)\"
RWByteAddressBuffer from : register(u0); // reach: 256
RWByteAddressBuffer into : register(u1); // reach: 256
[RootSignature(RS)] [numthreads(64, 1, 1)] void main(uint i : SV_DispatchThreadID) {
    uint far = from.Load(0) + 1;
    into.Store(i * 4, i < far ? 7 : from.Load(i * 4 + 4096 * far));
}
";
#[test]
#[ignore = "a process of its own, which a_program_that_says_less_is_met starts"]
fn one_that_says_less() {
    if std::env::var_os("LARP_ORDER_RUN").is_none() {
        return;
    }
    guard::begin();
    let host = crate::host::host().expect("the software device");
    guard::count_turns(&host.device);
    let program = a_program(&host.device, SAYS_LESS, windows::core::s!("main"));
    let code = crate::host::compile(SAYS_LESS, windows::core::s!("main"), windows::core::s!("cs_5_1")).expect("it compiles");
    let (from, into) = (a_buffer(&host.device, 256), a_buffer(&host.device, 256));
    let list = host.new_list().expect("a list");
    // SAFETY: an open list and live objects, which live until it has run.
    unsafe {
        let root: ID3D12RootSignature = host.device.CreateRootSignature(0, &code).expect("a root signature");
        let l = list.list();
        l.SetComputeRootSignature(&root);
        l.SetPipelineState(&program);
        l.SetComputeRootUnorderedAccessView(0, from.GetGPUVirtualAddress());
        l.SetComputeRootUnorderedAccessView(1, into.GetGPUVirtualAddress());
        l.Dispatch(1, 1, 1);
    }
    list.close();
    host.execute(&[&list]);
    host.finish_for_test();
    assert!(faults(None).is_empty(), "what it says fits");
}
/// What is said may be wrong: memory that ends where a buffer ends meets it.
#[test]
fn a_program_that_says_less_is_met() {
    let _one = crate::softdevice::one();
    let mut run = std::process::Command::new(std::env::current_exe().expect("this program"));
    run.args(["rootbounds::tests::one_that_says_less", "--exact", "--ignored", "--nocapture"]).envs([("LARP_ORDER_RUN", "1"), ("LARP_WARP", "1")]);
    let out = run.output().expect("it runs");
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(86), "{said}");
    assert!(said.contains("GUARD: a program reads at byte") && said.contains("of 256 of our own buffer") && said.contains("main (1 x 1 groups"), "{said}");
}

/// The sources that are the tests' own, or name a root buffer inside a text no program of a player's is made of.
const TESTS_OWN: [&str; 9] = ["rootbounds.rs", "list_objects.rs", "offscreen.rs", "again_tests.rs", "once_tests.rs", "slotcard.rs", "tests.rs", "rootreads.rs", "packbc_tests.rs"];
/// Root buffers of programs that are not looked at, each with what keeps it inside.
const NOT_YET: [(&str, &str, &str); 5] = [
    ("bounds.hlsl", "root_view", "the probe that finds out what a card does past an end"),
    ("bounds.hlsl", "result", "the same"),
    ("nulltiles.hlsl", "root_view", "the probe of tiles with nothing behind them"),
    ("nulltiles.hlsl", "result", "the same"),
    ("packbc.hlsl", "table_lists", "the title's own table of views, at the title's own place"),
];

/// `text` without its test modules, wherever in it they stand.
fn without_tests(text: &str) -> String {
    let mut own = String::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let deep = &line[..line.len() - line.trim_start().len()];
        let starts = line.trim() == "#[cfg(test)]" && lines.peek().is_some_and(|l| l.contains("mod ") && l.ends_with('{'));
        if starts {
            let end = format!("{deep}}}");
            lines.by_ref().find(|l| *l == end);
        } else {
            own.push_str(line);
            own.push('\n');
        }
    }
    own
}
#[test]
fn only_the_test_modules_are_left_out() {
    let text = "a\n#[cfg(test)]\npub(crate) mod t {\n    b\n    }\n}\nc\n#[cfg(test)]\nfn d() {}\n    #[cfg(test)]\n    mod u {\n        e\n    }\nf\n";
    assert_eq!(without_tests(text), "a\nc\n#[cfg(test)]\nfn d() {}\nf\n");
    // The one that hid all the shaders behind it.
    let host = include_str!("../host.rs").replace('\r', "");
    assert!(without_tests(&host).contains("RWStructuredBuffer<uint> fetched : register(u2);"));
}

/// Every source of the crate that is not the tests' own, without its test modules.
fn for_each_source(look: &mut dyn FnMut(&std::path::Path, &str)) {
    let mut open = vec![std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")];
    while let Some(dir) = open.pop() {
        for file in std::fs::read_dir(dir).expect("the sources").flatten().map(|f| f.path()) {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            if file.is_dir() {
                open.push(file);
            } else if [".rs", ".hlsl", ".hlsli"].iter().any(|e| name.ends_with(e)) && !TESTS_OWN.contains(&&*name) {
                let own = without_tests(&std::fs::read_to_string(&file).expect("a source").replace('\r', ""));
                // (A text in a plain string has its line ends written out, and begins behind a quote.)
                look(&file, &own.replace("\\r\\n\\\n", "\n").replace("\\r\\n", "\n").replace("\\r\n", "\n").replace("= \"", "=\n"));
            }
        }
    }
}

/// Every raw or structured buffer our sources name has its reach beside it, whatever program is made of them and whenever.
#[test]
fn every_buffer_in_the_sources_has_its_reach() {
    let (mut found, mut asked, mut without) = (0, 0, Vec::new());
    for_each_source(&mut |file, own| {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        // (Who asks the compiler itself tells of the program: `crate::ours` does for `compile_now` and the pass over the pictures.)
        let (asks, tells) = (own.matches("D3DCompile(\n").count() + own.matches("D3DCompile(source").count(), own.matches("rootbounds::compiled(").count());
        assert_eq!(asks - usize::from(file.ends_with("src/host.rs") || name == "lamppics.rs"), if name == "ours.rs" { 0 } else { tells }, "{name}: a program of ours is compiled, and `crate::rootbounds` is not told");
        asked += asks;
        let source = Source::of(own);
        for b in &source.buffers {
            found += 1;
            if b.reach.is_none() && !source.reaches.iter().any(|r| r.0 == b.name) && !NOT_YET.iter().any(|n| (n.0, n.1) == (&*name, b.name.as_str())) {
                without.push(format!("{name}: {}", b.name));
            }
        }
    });
    assert!(found > 80 && asked >= 7, "{found} buffers, {asked} calls of the compiler");
    assert!(without.is_empty(), "no reach (`// reach: ...` at the buffer, `crate::rootbounds`):\n{}", without.join("\n"));
}

/// The names in `defined(...)` that no text of ours has: who gives them.
const GIVEN: [(&str, &str); 1] = [("LAMP_PICTURES", "`#define` before the probes' text (`screenprobes::source_with`), and `-D` of the rays' own kinds (`build.rs`)")];
/// The names of `reach` that are not known, of either side of a choice and whatever it is that decides it.
fn unknown_names(reach: &str, known: &dyn Fn(&str) -> bool) -> Vec<String> {
    let mut wrong = Vec::new();
    let mut before = "";
    for word in reach.split(|c| !is_name(c)).filter(|w| w.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')) {
        let given = before == "defined" && GIVEN.iter().any(|g| g.0 == word);
        if !["defined", "min", "max", "group_x", "group_y"].contains(&word) && !given && !known(word) {
            wrong.push(word.to_owned());
        }
        before = word;
    }
    wrong
}
#[test]
fn a_misspelt_name_is_told_wherever_it_stands() {
    let known = |w: &str| ["TEN", "a"].contains(&w);
    for (reach, wrong) in [
        ("defined(TEN) ? min(TEN, a) * 4 + 0x1f : group_x * 12u", &[][..]), ("defined(LAMP_PICTURES) ? TEN : a", &[]), ("LAMP_PICTURES + TEN", &["LAMP_PICTURES"]), ("defined(TEM) ? TEN : a", &["TEM"]),
        ("defined(TEN) ? TEN : b", &["b"]), ("a == 0 && c > 1 ? TEN : a", &["c"]),
    ] {
        assert_eq!(unknown_names(reach, &known), wrong, "{reach}");
    }
}
/// Every name in a reach, also on a side that no run chooses, is a constant, a define or a field of the shaders' texts.
#[test]
fn every_name_in_a_reach_is_one_of_the_shaders() {
    // (A file of the rays' or the probes' may name what another one of them has: they are compiled as one text.)
    let together = Source::of(&FILES.iter().map(|f| f.1).collect::<Vec<_>>().join("\n"));
    let has = |s: &Source, w: &str| s.values.contains_key(w) || s.fields.contains_key(w);
    let (mut looked, mut wrong) = (0, Vec::new());
    for_each_source(&mut |file, own| {
        let source = Source::of(own);
        let shader = !file.extension().is_some_and(|e| e == "rs");
        for reach in source.buffers.iter().filter_map(|b| b.reach.as_ref()).chain(source.reaches.iter().map(|r| &r.2)).filter(|r| ![BY_VIEW, BY_RECORDS].contains(&r.as_str())) {
            looked += 1;
            let known = |w: &str| has(&source, w) || (shader && has(&together, w));
            wrong.extend(unknown_names(reach, &known).into_iter().map(|w| format!("{}: `{w}` in `{reach}`", file.display())));
        }
    });
    assert!(looked > 150, "{looked} reaches");
    assert!(wrong.is_empty(), "no such name in the shaders:\n{}", wrong.join("\n"));
}

/// A device's whole life under the watch: a program of ours recorded, run and waited for, and beside it one that does not fit.
fn a_life(device: &ID3D12Device, bytes: u64) {
    watch(device);
    let program = a_program(device, PLANTED, windows::core::s!("first"));
    let code = crate::host::compile(PLANTED, windows::core::s!("first"), windows::core::s!("cs_5_1")).expect("it compiles");
    // SAFETY: live objects of this device, which live until its queue is done.
    unsafe {
        let root: ID3D12RootSignature = device.CreateRootSignature(0, &code).expect("a root signature");
        let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).expect("a queue");
        let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
        let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).expect("a list");
        let own = a_buffer(device, bytes);
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
        for turn in 1..=3u64 {
            list.SetComputeRootSignature(&root);
            list.SetPipelineState(&program);
            list.SetComputeRootUnorderedAccessView(1, own.GetGPUVirtualAddress());
            // (The calls are seen: what does not fit is told, in a list that is open and in one that is never run.)
            let other: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &device.CreateCommandAllocator::<ID3D12CommandAllocator>(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator"), None).expect("a list");
            other.SetComputeRootSignature(&root);
            other.SetPipelineState(&program);
            other.SetComputeRootUnorderedAccessView(1, own.GetGPUVirtualAddress());
            for (l, words, told) in [(&other, bytes / 4 + 1, 1), (&list, bytes / 4, 0)] {
                l.SetComputeRoot32BitConstants(0, 2, [words as u32, 0].as_ptr().cast(), 0);
                l.Dispatch(1, 1, 1);
                assert_eq!(faults(Some(l)).len(), told, "turn {turn}");
            }
            other.Close().expect("closed");
            list.Close().expect("closed");
            queue.ExecuteCommandLists(&[Some(list.cast().expect("a list"))]);
            queue.Signal(&fence, turn).expect("signalled");
            fence.SetEventOnCompletion(turn, windows::Win32::Foundation::HANDLE::default()).expect("done");
            device.GetDeviceRemovedReason().expect("the device stays");
            alloc.Reset().expect("reset");
            list.Reset(&alloc, None).expect("open again");
        }
        list.Close().expect("closed");
    }
}
/// `make` a device, one after another is let go, then two at once on threads of their own.
fn lives(make: &(dyn Fn() -> ID3D12Device + Sync)) {
    for bytes in [256, 1024, 512, 128] {
        a_life(&make(), bytes);
        println!("a device's life is over");
    }
    std::thread::scope(|s| {
        for bytes in [256, 2048] {
            s.spawn(move || (0..4).for_each(|_| a_life(&make(), bytes)));
        }
    });
    println!("and those of two at once");
}
/// The software device for one owner alone: its own factory gives each caller another one, as the benches' on the card.
fn a_software_device() -> ID3D12Device {
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
    // SAFETY: plain creations.
    unsafe {
        let adapter: IDXGIAdapter = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0)).and_then(|f| f.EnumWarpAdapter()).expect("the software adapter");
        let mut factory: Option<ID3D12DeviceFactory> = None;
        D3D12GetInterface(&CLSID_D3D12DeviceFactory, &mut factory).expect("a factory");
        let mut device: Option<ID3D12Device> = None;
        factory.expect("a factory").CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).expect("a device");
        device.expect("a device")
    }
}
/// In a process of its own, which stands still where one of them waits for itself.
#[test]
#[ignore = "a process of its own, which devices_come_and_go starts"]
fn devices_that_come_and_go() {
    if std::env::var_os("LARP_ORDER_RUN").is_some() {
        lives(&a_software_device);
    }
}
#[test]
fn devices_come_and_go() {
    let _one = crate::softdevice::one();
    let mut run = std::process::Command::new(std::env::current_exe().expect("this program"));
    run.args(["rootbounds::tests::devices_that_come_and_go", "--exact", "--ignored", "--nocapture"]).env("LARP_ORDER_RUN", "1");
    let mut run = run.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::inherit()).spawn().expect("it runs");
    let since = std::time::Instant::now();
    let ended = loop {
        if let Some(ended) = run.try_wait().expect("asked") {
            break Some(ended);
        }
        if since.elapsed().as_secs() > 120 {
            let _ = run.kill();
            let _ = run.wait();
            break None;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert!(ended.expect("a second device stands still").success());
}
/// A root signature is read as the system reads it, in each form it is written in.
#[test]
fn a_root_signature_is_read_as_the_system_reads_it() {
    let parts = "RootFlags(0), CBV(b3), RootConstants(num32BitConstants=5, b1, space=2), DescriptorTable(SRV(t0, numDescriptors=4), UAV(u9)), SRV(t7, space=1), UAV(u2, space=3), StaticSampler(s0), RootConstants(num32BitConstants=1, b0)";
    let text = format!("#define RS \"{parts}\"\n[RootSignature(RS)] [numthreads(1, 1, 1)] void main() {{}}\n");
    let is = Root { views: [((false, 7, 1), 3), ((true, 2, 3), 4)].into(), constants: [((1, 2), (1, 5)), ((0, 0), (5, 1))].into() };
    // The newest form, of a description of its own: a sampler has more words there.
    {
        let kind = |kind, register, space| D3D12_ROOT_PARAMETER1 { ParameterType: kind, Anonymous: D3D12_ROOT_PARAMETER1_0 { Descriptor: D3D12_ROOT_DESCRIPTOR1 { ShaderRegister: register, RegisterSpace: space, Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE } }, ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL };
        let count = D3D12_ROOT_PARAMETER1 { ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS, Anonymous: D3D12_ROOT_PARAMETER1_0 { Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 1, RegisterSpace: 2, Num32BitValues: 5 } }, ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL };
        let params = [count, kind(D3D12_ROOT_PARAMETER_TYPE_SRV, 7, 1), kind(D3D12_ROOT_PARAMETER_TYPE_CBV, 3, 0), kind(D3D12_ROOT_PARAMETER_TYPE_UAV, 2, 3)];
        let samplers = [D3D12_STATIC_SAMPLER_DESC1 { Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR, AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP, AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP, AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP, ComparisonFunc: D3D12_COMPARISON_FUNC_ALWAYS, ..Default::default() }];
        let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
            Version: D3D_ROOT_SIGNATURE_VERSION_1_2,
            Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 { Desc_1_2: D3D12_ROOT_SIGNATURE_DESC2 { NumParameters: 4, pParameters: params.as_ptr(), NumStaticSamplers: 1, pStaticSamplers: samplers.as_ptr(), Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE } },
        };
        let mut blob = None;
        // SAFETY: a description of live slices; the blob's own bytes.
        let mut bytes = unsafe {
            D3D12SerializeVersionedRootSignature(&desc, &mut blob, None).expect("written in the form 1.2");
            let blob = blob.expect("written");
            std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()).to_vec()
        };
        let newest = Root { views: [((false, 7, 1), 1), ((true, 2, 3), 3)].into(), constants: [((1, 2), (0, 5))].into() };
        assert_eq!(read_root(&bytes).as_ref(), Some(&newest));
        let version = bytes.windows(4).position(|w| w == b"RTS0" ).and_then(|_| bytes.windows(4).rposition(|w| w == b"RTS0")).expect("its part") + 8;
        assert_eq!(bytes[version..version + 4], [3, 0, 0, 0]);
        for other in [0u8, 4] {
            bytes[version] = other;
            assert_eq!(read_root(&bytes), None, "a version not known here");
        }
    }
    let mut kinds = 0;
    for target in [windows::core::s!("cs_5_0"), windows::core::s!("cs_5_1")] {
        let code = crate::host::compile(&text, windows::core::s!("main"), target).expect("it compiles");
        assert_eq!(read_root(&code).as_ref(), Some(&is));
        // SAFETY: a program with its root signature; a description that lives as long as what gives it.
        unsafe {
            let mut raw = std::ptr::null_mut();
            D3D12CreateVersionedRootSignatureDeserializer(code.as_ptr().cast(), code.len(), &ID3D12VersionedRootSignatureDeserializer::IID, &mut raw).expect("it is read");
            let read = ID3D12VersionedRootSignatureDeserializer::from_raw(raw);
            for version in [D3D_ROOT_SIGNATURE_VERSION_1_0, D3D_ROOT_SIGNATURE_VERSION_1_1] {
                let d = read.GetRootSignatureDescAtVersion(version).expect("in this form");
                let mut blob = None;
                D3D12SerializeVersionedRootSignature(d, &mut blob, None).expect("written");
                let blob = blob.expect("written");
                assert_eq!(read_root(std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize())).as_ref(), Some(&is), "{version:?}");
                kinds += 1;
            }
        }
        for cut in 0..code.len().min(400) {
            let _ = read_root(&code[..cut]);
        }
    }
    assert_eq!(kinds, 4);
}
#[test]
#[ignore = "on the card: --ignored --nocapture devices_come_and_go_on_the_card"]
fn devices_come_and_go_on_the_card() {
    lives(&crate::screenprobes::a_device_of_its_own);
}
