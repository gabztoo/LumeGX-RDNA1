//! The last frames of play as MVFG was given them, written to files, to look at its pictures and to make them again from the
//! same frames: `F11` starts to keep them, `F11` again writes those kept (the last [`MOST`], or what memory and disk hold) to
//! `captures/<when>` beside the program's folder. Of what was before those, [`BURST`] frames in a row of every [`EVERY`] are
//! written as it goes, for up to [`LONGEST`]: all of them are more than a disk takes. Until the first press a look at the key
//! once a frame is all it does.
//!
//! `frames.bin` has the textures one after another as the card lays them out in a buffer; `info.txt` a line of JSON for each
//! frame: which it was (`n`, 0 the first), where its textures are in it, how they are laid out, and everything else a [`crate::mvfg::Frame`] says. Nothing goes
//! anywhere but to that folder.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::host::transition;
use crate::mvfg::Frame;
use crate::overlay::{Band, Panel, Row, Span, Tone};

const KEY: i32 = 0x7A; // F11
/// The most frames kept.
const MOST: usize = 120;
/// The fewest that are kept in turns: the card is done with the oldest of them by then.
const FEWEST: usize = 16;
/// What stays free of the computer's memory, and of the disk.
const MEMORY_LEFT: u64 = 3 << 30;
const DISK_LEFT: u64 = 10 << 30;
/// Of a long recording: so many frames in a row of so many, for so long, while the disk has more than this, and with no more
/// frames than these on their way there (one more is left out).
const BURST: usize = 10;
const EVERY: usize = 40;
const LONGEST: Duration = Duration::from_secs(300);
const LONG_DISK_LEFT: u64 = 20 << 30;
const ON_THEIR_WAY: usize = 12;
const NAMES: [&str; 4] = ["picture", "depth", "vectors", "shown"];

/// A texture's place in a frame's buffer.
#[derive(Clone, Copy)]
struct Part {
    layout: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    format: DXGI_FORMAT,
}

struct Kept {
    buffer: ID3D12Resource,
    size: u64,
    parts: Vec<Part>,
    says: String,
    /// Written also when newer ones take its place.
    long: bool,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Kept {}

/// The files of a recording.
struct Files {
    folder: PathBuf,
    bin: std::fs::File,
    info: std::fs::File,
    at: u64,
    frames: usize,
}

impl Files {
    fn new(folder: &Path) -> Result<Files, String> {
        std::fs::create_dir_all(folder).map_err(|e| format!("its folder: {e}"))?;
        let file = |name| std::fs::File::create(folder.join(name)).map_err(|e| format!("a file: {e}"));
        Ok(Files { folder: folder.to_owned(), bin: file("frames.bin")?, info: file("info.txt")?, at: 0, frames: 0 })
    }

    /// Writes a frame that the card is done with, if that leaves `left` of the disk.
    fn write(&mut self, kept: &Kept, left: u64) -> Result<bool, String> {
        if disk_free(&self.folder) < left + kept.size {
            return Ok(false);
        }
        let failed = |e: std::io::Error| format!("a file: {e}");
        let mut data = std::ptr::null_mut();
        // SAFETY: a readback buffer of that size that the card is done with, unmapped after its last use.
        unsafe {
            kept.buffer.Map(0, None, Some(&raw mut data)).map_err(|e| format!("a frame's memory: {e}"))?;
            let wrote = self.bin.write_all(std::slice::from_raw_parts(data.cast::<u8>(), kept.size as usize));
            kept.buffer.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
            wrote.map_err(failed)?;
        }
        let textures: Vec<String> = kept
            .parts
            .iter()
            .zip(NAMES)
            .map(|(p, name)| {
                let f = &p.layout.Footprint;
                format!("\"{name}\": {{\"at\": {}, \"format\": {}, \"laid_out\": {}, \"width\": {}, \"height\": {}, \"pitch\": {}}}", self.at + p.layout.Offset, p.format.0, f.Format.0, f.Width, f.Height, f.RowPitch)
            })
            .collect();
        self.info.write_all(format!("{{{}, {}}}\n", kept.says, textures.join(", ")).as_bytes()).map_err(failed)?;
        self.at += kept.size;
        self.frames += 1;
        Ok(true)
    }
}

/// What writes the frames of a long recording as it goes.
struct Writer {
    to: Sender<Kept>,
    /// Their buffers, to be used again.
    back: Receiver<ID3D12Resource>,
    waiting: usize,
    spare: Vec<ID3D12Resource>,
    thread: std::thread::JoinHandle<Result<Files, String>>,
}

impl Writer {
    fn new(folder: PathBuf) -> Writer {
        let (to, frames) = channel::<Kept>();
        let (gone, back) = channel();
        let thread = std::thread::spawn(move || {
            let mut files = Files::new(&folder)?;
            let mut more = true;
            for kept in frames {
                more = more && files.write(&kept, LONG_DISK_LEFT)?;
                let _ = gone.send(kept.buffer);
            }
            Ok(files)
        });
        Writer { to, back, waiting: 0, spare: Vec::new(), thread }
    }

    fn look(&mut self) {
        for buffer in self.back.try_iter() {
            self.waiting -= 1;
            self.spare.push(buffer);
        }
    }
}

struct Recording {
    frames: Vec<Kept>,
    /// The oldest, once `frames` grows no more.
    next: usize,
    full: bool,
    since: Instant,
    /// The fence of the last list that wrote to one, and its value then.
    done: Option<(ID3D12Fence, u64)>,
    /// How many there were.
    seen: usize,
    folder: PathBuf,
    writer: Option<Writer>,
    told: u64,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Recording {}

static RECORDING: Mutex<Option<Recording>> = Mutex::new(None);
static SAVING: AtomicBool = AtomicBool::new(false);

/// Whether the key was pressed since the last look, with this program's window in front.
fn pressed() -> bool {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetAsyncKeyState(key: i32) -> i16;
        fn GetForegroundWindow() -> isize;
        fn GetWindowThreadProcessId(window: isize, process: *mut u32) -> u32;
    }
    static DOWN: AtomicBool = AtomicBool::new(false);
    // SAFETY: a plain query of a key. (Its low bit: pressed since the last one, and let go.)
    let state = unsafe { GetAsyncKeyState(KEY) };
    if DOWN.swap(state < 0, Relaxed) || state == 0 {
        return false;
    }
    let mut process = 0;
    // SAFETY: plain queries; `process` outlives the call.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &raw mut process) };
    process == std::process::id()
}

fn tell(tone: Tone, text: &str) {
    let span = Span { column: 1, text: text.to_owned(), tone };
    crate::overlay::show_at_top(Panel { columns: text.chars().count() as u16 + 2, rows: vec![Row { band: Band::Plain, spans: vec![span] }] });
}

fn memory_free() -> u64 {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: the structure outlives the call and has its size.
    if unsafe { GlobalMemoryStatusEx(&mut m) } != 0 { m.ullAvailPhys.min(m.ullAvailPageFile) } else { 0 }
}

fn disk_free(folder: &Path) -> u64 {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    // SAFETY: a string that ends in 0 and a number, both outlive the call.
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(wide.as_ptr(), &raw mut free, std::ptr::null_mut(), std::ptr::null_mut())
    };
    if ok != 0 { free } else { 0 }
}

/// How the textures lie one after another in a buffer, and its size.
fn laid_out(device: &ID3D12Device, textures: &[&ID3D12Resource]) -> (Vec<Part>, u64) {
    let mut end = 0u64;
    let parts = textures
        .iter()
        .map(|texture| {
            let at = end.next_multiple_of(u64::from(D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT));
            let (mut layout, mut bytes) = (D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(), 0);
            // SAFETY: a live texture, and results that outlive the call.
            let desc = unsafe { texture.GetDesc() };
            unsafe { device.GetCopyableFootprints(&desc, 0, 1, at, Some(&raw mut layout), None, None, Some(&raw mut bytes)) };
            end = at + bytes;
            Part { layout, format: desc.Format }
        })
        .collect();
    (parts, end)
}

fn readback(device: &ID3D12Device, size: u64) -> Option<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut made = None;
    // SAFETY: plain creation of a buffer.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut made) }.ok()?;
    made
}

impl Recording {
    fn new(folder: PathBuf) -> Recording {
        Recording { frames: Vec::new(), next: 0, full: false, since: Instant::now(), done: None, seen: 0, folder, writer: None, told: 0 }
    }

    /// Sends the oldest frame to be written, if it is of those, and gives a buffer of `size` to have in its place. (Those few
    /// also come out of [`MEMORY_LEFT`]: where memory is what ended the others there would be none.)
    fn write_oldest(&mut self, device: &ID3D12Device, size: u64) -> Option<ID3D12Resource> {
        let old = &self.frames[self.next];
        if !old.long || old.size != size {
            return None;
        }
        let writer = self.writer.get_or_insert_with(|| Writer::new(self.folder.clone()));
        writer.look();
        if writer.waiting >= ON_THEIR_WAY {
            return None;
        }
        // SAFETY: a plain query of a live buffer.
        writer.spare.retain(|b| unsafe { b.GetDesc() }.Width == size);
        let new = writer.spare.pop().or_else(|| readback(device, size))?;
        let old = &mut self.frames[self.next];
        let buffer = std::mem::replace(&mut old.buffer, new.clone());
        let kept = Kept { buffer, size, parts: std::mem::take(&mut old.parts), says: std::mem::take(&mut old.says), long: true };
        // (Its thread is gone after an error, which `save` tells.)
        if writer.to.send(kept).is_ok() {
            writer.waiting += 1;
        }
        Some(new)
    }

    /// Records the copies of `textures` (in the state of a shader's read outside the pixel stage, and left so) on `list`.
    /// `room`: whether there is memory for a buffer of a size.
    fn keep(&mut self, device: &ID3D12Device, list: &ID3D12GraphicsCommandList, textures: &[&ID3D12Resource], says: String, room: impl Fn(u64) -> bool) -> bool {
        let (parts, size) = laid_out(device, textures);
        self.full |= self.frames.len() >= MOST;
        let new = if self.full { None } else { room(size).then(|| readback(device, size)).flatten() };
        let buffer = if let Some(new) = new {
            new
        } else {
            self.full = true;
            if self.frames.len() < FEWEST {
                return false;
            }
            // (The oldest one's, that the card wrote long ago.)
            let other = self.write_oldest(device, size);
            let old = &self.frames[self.next];
            if let Some(other) = other {
                other
            } else if old.size == size {
                old.buffer.clone()
            } else {
                let Some(new) = readback(device, size) else { return false };
                new
            }
        };
        for (texture, part) in textures.iter().zip(&parts) {
            // SAFETY: an open list; live resources, the buffer kept until the card is done with it, the textures by the caller.
            unsafe {
                list.ResourceBarrier(&[transition(texture, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&buffer),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: part.layout },
                };
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(*texture),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                };
                list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
                list.ResourceBarrier(&[transition(texture, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE)]);
            }
        }
        let long = self.seen % EVERY < BURST && self.since.elapsed() < LONGEST;
        self.seen += 1;
        let kept = Kept { buffer, size, parts, says, long };
        if self.full {
            self.frames[self.next] = kept;
            self.next = (self.next + 1) % self.frames.len();
        } else {
            self.frames.push(kept);
        }
        true
    }

    /// Writes the frames that are left, the oldest first, once the card is done with them; how many there are then.
    fn save(mut self) -> Result<usize, String> {
        let (fence, value) = self.done.take().ok_or("no frame was kept")?;
        let until = Instant::now() + Duration::from_secs(10);
        // SAFETY: a live fence.
        while unsafe { fence.GetCompletedValue() } < value {
            if Instant::now() > until {
                return Err("the card did not finish the frames".to_owned());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        if self.full {
            self.frames.rotate_left(self.next);
        }
        let mut files = match self.writer.take() {
            Some(Writer { to, thread, .. }) => {
                drop(to);
                thread.join().map_err(|_| "its thread broke off".to_owned())??
            }
            None => Files::new(&self.folder)?,
        };
        // (The newest that fit.)
        let mut left = disk_free(&self.folder).saturating_sub(DISK_LEFT);
        let fit = self.frames.iter().rev().take_while(|k| { let fits = k.size <= left; left = left.saturating_sub(k.size); fits }).count();
        for kept in self.frames.drain(..).rev().take(fit).collect::<Vec<_>>().into_iter().rev() {
            files.write(&kept, 0)?;
        }
        if files.frames == 0 { Err("the disk is full".to_owned()) } else { Ok(files.frames) }
    }
}

/// What a frame says beside its textures, as members of a JSON object.
fn said(f: &Frame, n: usize, ms: f64) -> String {
    let phases = f.phases.unwrap_or_default();
    let camera = f.camera.map_or_else(|| "null".to_owned(), |c| format!("{c:?}"));
    format!(
        "\"n\": {n}, \"ms\": {ms:.2}, \"size\": {:?}, \"render\": {:?}, \"vectors_size\": {:?}, \"vectors_scale\": {:?}, \"planes\": {:?}, \"depth_inverted\": {}, \"jitter\": {:?}, \"reset\": {}, \"made\": {}, \"phases\": {phases:?}, \"camera\": {camera}",
        f.size, f.render, f.vectors_size, f.vectors_scale, f.planes, f.depth_inverted, f.jitter, f.reset, f.outputs.len()
    )
    // (Python's json reads these.)
    .replace("inf", "Infinity")
}

/// `captures/<seconds>` in the folder above the program's.
fn folder() -> PathBuf {
    let program = std::env::current_exe().unwrap_or_default();
    let beside = program.parent().and_then(Path::parent).unwrap_or(Path::new(".")).join("captures");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    beside.join(now.to_string())
}

fn save(recording: Recording) {
    SAVING.store(true, Relaxed);
    tell(Tone::Text, "Saving the capture. You can keep playing.");
    std::thread::spawn(move || {
        let folder = recording.folder.clone();
        match recording.save() {
            Ok(frames) => {
                tracing::info!(frames, folder = %folder.display(), "frame capture: saved (F11)");
                tell(Tone::Text, &format!("Capture saved: {frames} frames"));
            }
            Err(why) => {
                tracing::error!("frame capture: not saved: {why}");
                tell(Tone::Text, &format!("Capture not saved: {why}"));
            }
        }
        std::thread::sleep(Duration::from_secs(4));
        crate::overlay::hide_top();
        SAVING.store(false, Relaxed);
    });
}

/// After a frame's generation is recorded on `list`, its textures still in the state they were given in: looks at the key,
/// and keeps the frame while recording.
pub(crate) fn frame(list: &ID3D12GraphicsCommandList, f: &Frame) {
    let mut recording = RECORDING.lock().unwrap_or_else(|e| e.into_inner());
    if pressed() && !SAVING.load(Relaxed) {
        if let Some(done) = recording.take() {
            return save(done);
        }
        *recording = Some(Recording::new(folder()));
        tracing::info!("frame capture: started (F11)");
        tell(Tone::Text, "Recording 0:00. F11 stops and saves");
    }
    let Some(r) = recording.as_mut() else { return };
    let Some(host) = crate::host::host() else { return };
    let mut textures = vec![f.hudless.unwrap_or(f.picture), f.depth, f.vectors];
    if f.hudless.is_some() {
        textures.push(f.picture);
    }
    let so_far = r.since.elapsed();
    if r.told != so_far.as_secs() {
        r.told = so_far.as_secs();
        // (Its own folder is not there before the first frame is written; the first time ever nor is the one they are all in.)
        let text = if r.folder.parent().is_some_and(|all| all.is_dir() && disk_free(all) < LONG_DISK_LEFT) {
            "DISK FULL: only the last seconds are kept. F11 saves them"
        } else if so_far < LONGEST {
            "F11 stops and saves"
        } else {
            "Long enough: F11 saves it"
        };
        tell(Tone::Text, &format!("Recording {}:{:02}. {text}", r.told / 60, r.told % 60));
    }
    let says = said(f, r.seen, so_far.as_secs_f64() * 1000.0);
    if !r.keep(&host.device, list, &textures, says, |size| memory_free() > MEMORY_LEFT + size) {
        // (What was kept is freed once the card is done with it.)
        let old = recording.take();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(5));
            drop(old);
            crate::overlay::hide_top();
        });
        tracing::warn!("frame capture: stopped, too little memory is free");
        tell(Tone::Text, "Not recording: too little memory is free");
    }
}

/// The list of the last [`frame`] was sent: the card is done with it when `fence` is at `value`.
pub(crate) fn sent(fence: &ID3D12Fence, value: u64) {
    if let Some(r) = RECORDING.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        r.done = Some((fence.clone(), value));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;

    /// More frames than there is room for are kept in turns, and written the oldest first, each texture as it was then; and of
    /// those before them the ones of a long recording.
    #[test]
    fn the_last_frames_are_written_in_their_order() {
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain creation.
        if unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.is_err() {
            return;
        }
        let device = device.expect("a device");
        const W: u32 = 70; // (Its rows are not as long as the buffer's.)
        const H: u32 = 9;
        const RAN: usize = 60;
        let texture = |format, clear, flags, value: D3D12_CLEAR_VALUE_0| {
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(W),
                Height: H,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Flags: flags,
                ..Default::default()
            };
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            let clear = D3D12_CLEAR_VALUE { Format: clear, Anonymous: value };
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: plain creation of a texture.
            unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, Some(&clear), &mut made) }.expect("a texture");
            made.expect("a texture")
        };
        let color = D3D12_CLEAR_VALUE_0 { Color: [0.0; 4] };
        let picture = texture(DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, color);
        let vectors = texture(DXGI_FORMAT_R16G16_FLOAT, DXGI_FORMAT_R16G16_FLOAT, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, color);
        let zero = D3D12_CLEAR_VALUE_0 { DepthStencil: D3D12_DEPTH_STENCIL_VALUE { Depth: 0.0, Stencil: 0 } };
        let depth = texture(DXGI_FORMAT_R32_TYPELESS, DXGI_FORMAT_D32_FLOAT, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, zero);
        let folder = std::env::temp_dir().join(format!("larp-shots-{}", std::process::id()));
        let mut recording = Recording::new(folder.clone());
        // SAFETY: lists recorded, closed, run and waited for before anything of them is let go.
        unsafe {
            let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).unwrap();
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            let heap = |kind, n| device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&D3D12_DESCRIPTOR_HEAP_DESC { Type: kind, NumDescriptors: n, ..Default::default() }).unwrap();
            let (colors, depths) = (heap(D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 2), heap(D3D12_DESCRIPTOR_HEAP_TYPE_DSV, 1));
            let first = colors.GetCPUDescriptorHandleForHeapStart();
            let second = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: first.ptr + device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV) as usize };
            let deep = depths.GetCPUDescriptorHandleForHeapStart();
            device.CreateRenderTargetView(&picture, None, first);
            device.CreateRenderTargetView(&vectors, None, second);
            let view = D3D12_DEPTH_STENCIL_VIEW_DESC { Format: DXGI_FORMAT_D32_FLOAT, ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D, ..Default::default() };
            device.CreateDepthStencilView(&depth, Some(&view), deep);
            for i in 0..RAN {
                let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind).unwrap();
                let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, kind, &allocator, None).unwrap();
                let (rest, drawn, written) = (D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_DEPTH_WRITE);
                list.ResourceBarrier(&[transition(&picture, rest, drawn), transition(&vectors, rest, drawn), transition(&depth, rest, written)]);
                list.ClearRenderTargetView(first, &[i as f32 / 255.0, 0.0, 1.0, 1.0], None);
                list.ClearRenderTargetView(second, &[i as f32, -1.0, 0.0, 0.0], None);
                list.ClearDepthStencilView(deep, D3D12_CLEAR_FLAG_DEPTH, i as f32 / 100.0, 0, None);
                list.ResourceBarrier(&[transition(&picture, drawn, rest), transition(&vectors, drawn, rest), transition(&depth, written, rest)]);
                let there = recording.frames.len();
                assert!(recording.keep(&device, &list, &[&picture, &depth, &vectors], format!("\"n\": {i}"), |_| there < FEWEST));
                list.Close().unwrap();
                queue.ExecuteCommandLists(&[Some(windows::core::Interface::cast(&list).unwrap())]);
                queue.Signal(&fence, i as u64 + 1).unwrap();
                recording.done = Some((fence.clone(), i as u64 + 1));
                while fence.GetCompletedValue() < i as u64 + 1 {
                    std::thread::yield_now();
                }
                device.GetDeviceRemovedReason().unwrap();
                // (None is left out for coming too soon.)
                while recording.writer.as_mut().is_some_and(|w| { w.look(); w.waiting > 0 }) {
                    std::thread::yield_now();
                }
            }
        }
        let parts = recording.frames[0].parts.clone();
        let size = recording.frames[0].size as usize;
        let which: Vec<usize> = (0..RAN).filter(|&i| i >= RAN - FEWEST || i % EVERY < BURST).collect();
        assert_eq!(which.len(), 30);
        assert_eq!(recording.save(), Ok(which.len()));
        let (bin, info) = (std::fs::read(folder.join("frames.bin")).unwrap(), std::fs::read_to_string(folder.join("info.txt")).unwrap());
        let _ = std::fs::remove_dir_all(&folder);
        assert_eq!((bin.len(), info.lines().count()), (size * which.len(), which.len()));
        for (k, line) in info.lines().enumerate() {
            let i = which[k];
            assert!(line.starts_with(&format!("{{\"n\": {i}, ")), "{line}");
            let want: [Vec<u8>; 3] = [vec![i as u8, 0, 255, 255], (i as f32 / 100.0).to_le_bytes().to_vec(), vec![]];
            for (part, (want, name)) in parts.iter().zip(want.iter().zip(NAMES)) {
                let at = k * size + part.layout.Offset as usize;
                assert!(line.contains(&format!("\"{name}\": {{\"at\": {at}, ")), "{line}");
                for y in 0..H as usize {
                    let row = &bin[at + y * part.layout.Footprint.RowPitch as usize..][..W as usize * 4];
                    // (The vectors: alike all over, and another than nothing.)
                    let want = if want.is_empty() { &row[..4] } else { want };
                    assert!(row.chunks_exact(4).all(|p| p == want) && row[3] != 0 || i == 0, "{name} of {i}, row {y}");
                }
            }
        }
    }
}
