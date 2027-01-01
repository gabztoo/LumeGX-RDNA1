//! Recording a plan into a prologue command buffer, and what is owed after ().
//!
//! [`record_with`] walks a [`recorder::Plan`](super::recorder::Plan) over a [`Sink`] (the card, or a mock in tests):
//! layouts (UNDEFINED to GENERAL), uploads, memory barriers, copies, and the shows to make once submitted. Images stay
//! GENERAL, so every barrier is a memory dependency only.
//!
//! **Batching.** Consecutive `Upload` steps into one image are one sink call; the card sink makes one
//! `vkCmdCopyBufferToImage` per staging buffer among them with all their regions. The plan puts all
//! uploads before any copy, so a batch never reaches across a `Copy`; a different image ends it.
//!
//! **Leave-out**: an upload or copy the sink did not record marks its destination left out; so does a copy whose
//! source is left out. A `Shows` of a left-out texture is dropped (counted, warned) and never reaches the views.
//! [`Recorded::submitted`] makes a left-out texture permanently unwritten (never shown, kept or given); a
//! [`Recorded`] dropped unsubmitted forgets the layouts and the left-out marks it made, takes the shows back, and
//! **requeues its ops at the front** of the model's queue, legal because the prologue lock orders the takes.
//!
//! **Staging lifetime:** the uploads (and so their staging slices) go into [`Sent`], which the caller holds until the
//! submission's point retires (`sub.rs` frees staging through `retire_on`; step 7 hands `Sent` to it).
//!
//! The shows are made by the caller with `views::make_shows` (after `views::Views::first_shows`, step 7).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use ash::vk;

use super::image::{Shown, StreamImage, Texture};
use super::model::{CopyRange, Op, Streamed};
use super::recorder::{self, Plan, Step};
use super::stage::{From, StreamUpload, copy_regions};

/// What the recorder asks of the card for each step.
pub trait Sink<T, U> {
    /// Gives `texture` its layout (its image is placed now if it was not). False: it has no image.
    fn init(&mut self, texture: &Arc<T>) -> bool;
    /// All the layouts of this recording are given.
    fn init_done(&mut self) {}
    /// Records the uploads `ups`, consecutive and all into `into`. True if every one was recorded.
    fn upload(&mut self, into: &Arc<T>, ups: &[&U]) -> bool;
    /// Records the copy of the levels `range` from `from` into `into`. True if every level was copied.
    fn copy(&mut self, from: &Arc<T>, into: &Arc<T>, range: &CopyRange) -> bool;
    /// A memory dependency from every write so far to every read and write after.
    fn barrier(&mut self);
}

/// A show to make once its recording is submitted.
pub struct Show<T> {
    /// Monotonic: a show older than the last one made for its handle is stale.
    pub order: u64,
    pub handle: u64,
    pub first: u32,
    pub texture: Arc<T>,
}

static NEXT_SHOW: AtomicU64 = AtomicU64::new(0);

impl<T> Show<T> {
    /// A show made now, after every show recorded so far: `texture`'s writes are on the card already.
    pub fn now(handle: u64, first: u32, texture: Arc<T>) -> Show<T> {
        Show { order: NEXT_SHOW.fetch_add(1, Relaxed) + 1, handle, first, texture }
    }
}

/// Uploads (batches) recorded.
pub static UPLOADS: AtomicU64 = AtomicU64::new(0);
/// Upload ops folded into those batches.
pub static UPLOAD_OPS: AtomicU64 = AtomicU64::new(0);
pub static COPIES: AtomicU64 = AtomicU64::new(0);
/// Uploads and copies the sink did not record.
pub static NOT_RECORDED: AtomicU64 = AtomicU64::new(0);
/// Shows dropped because their texture was left out.
pub static UNSHOWN: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct Tally {
    uploads: u64,
    upload_ops: u64,
    copies: u64,
    not_recorded: u64,
    unshown: u64,
}

/// A recording made and not yet submitted.
#[must_use = "the shows are made with Recorded::submitted"]
pub struct Recorded<'m, T: Texture, U> {
    ops: Vec<Op<T, U>>,
    shows: Vec<Show<T>>,
    textures: Vec<Arc<T>>,
    inited: Vec<u32>,
    unwritten: Vec<Arc<T>>,
    tally: Tally,
    model: &'m Streamed<T, U>,
}

/// What the ops hold until the card is done with their submission: textures (their images), and the uploads (their
/// staging).
#[must_use = "what the ops hold is kept until the card is done with their submission"]
pub struct Sent<T, U> {
    _textures: Vec<Arc<T>>,
    _uploads: Vec<U>,
}

impl<T, U> Default for Sent<T, U> {
    fn default() -> Self {
        Sent { _textures: Vec::new(), _uploads: Vec::new() }
    }
}

impl<T: Texture, U> Recorded<'_, T, U> {
    /// The recording is submitted: counts, layouts stay given, left-out textures become unwritten, the shows go
    /// `Recorded` to `Submitted`. The caller makes the shows, and keeps `Sent` until the point retires.
    pub fn submitted(mut self) -> (Sent<T, U>, Vec<Show<T>>) {
        let shows = std::mem::take(&mut self.shows);
        let t = std::mem::take(&mut self.tally);
        UPLOADS.fetch_add(t.uploads, Relaxed);
        UPLOAD_OPS.fetch_add(t.upload_ops, Relaxed);
        COPIES.fetch_add(t.copies, Relaxed);
        NOT_RECORDED.fetch_add(t.not_recorded, Relaxed);
        UNSHOWN.fetch_add(t.unshown, Relaxed);
        for s in &shows {
            s.texture.state().move_shown(Shown::Recorded, Shown::Submitted);
        }
        self.inited.clear();
        for texture in std::mem::take(&mut self.unwritten) {
            texture.state().mark_unwritten();
        }
        let uploads = std::mem::take(&mut self.ops)
            .into_iter()
            .filter_map(|op| match op {
                Op::Upload { upload, .. } => Some(upload),
                _ => None,
            })
            .collect();
        (Sent { _textures: std::mem::take(&mut self.textures), _uploads: uploads }, shows)
    }

    /// The shows this recording will make (before it is submitted).
    pub fn shows(&self) -> &[Show<T>] {
        &self.shows
    }
}

impl<T: Texture, U> Drop for Recorded<'_, T, U> {
    fn drop(&mut self) {
        for s in &self.shows {
            s.texture.state().move_shown(Shown::Recorded, Shown::No);
        }
        for &i in &self.inited {
            self.textures[i as usize].state().forget_init();
        }
        for texture in &self.unwritten {
            texture.state().forget_unwritten();
        }
        self.model.requeue(std::mem::take(&mut self.ops));
    }
}

/// Records `ops` through `sink`, in the order of their plan.
pub fn record_with<'m, T: Texture, U, S: Sink<T, U>>(model: &'m Streamed<T, U>, sink: &mut S, ops: Vec<Op<T, U>>) -> Recorded<'m, T, U> {
    let Plan { steps, inited, textures } = recorder::plan(&ops, |t| t.state().take_init());
    let mut unwritten: Vec<Arc<T>> = Vec::new();
    let mut shows = Vec::new();
    let mut tally = Tally::default();
    let mut leave_out = |t: &Arc<T>| {
        if t.state().take_unwritten() {
            unwritten.push(t.clone());
        }
    };
    {
        let mut batch: Vec<&U> = Vec::new();
        let mut k = 0;
        while k < steps.len() {
            match steps[k] {
                Step::Init => {
                    for &i in &inited {
                        if !sink.init(&textures[i as usize]) {
                            leave_out(&textures[i as usize]);
                        }
                    }
                    sink.init_done();
                }
                Step::Upload(i) => {
                    let Op::Upload { into, upload } = &ops[i as usize] else { unreachable!("an Upload step names an Upload op") };
                    batch.clear();
                    batch.push(upload);
                    while let Some(&Step::Upload(j)) = steps.get(k + 1) {
                        match &ops[j as usize] {
                            Op::Upload { into: next, upload } if Arc::ptr_eq(into, next) => batch.push(upload),
                            _ => break,
                        }
                        k += 1;
                    }
                    if sink.upload(into, &batch) {
                        tally.uploads += 1;
                        tally.upload_ops += batch.len() as u64;
                    } else {
                        tally.not_recorded += batch.len() as u64;
                        leave_out(into);
                    }
                }
                Step::Barrier => sink.barrier(),
                Step::Copy(i) => {
                    let Op::Copy { from, into, range } = &ops[i as usize] else { unreachable!("a Copy step names a Copy op") };
                    let whole = sink.copy(from, into, range);
                    if whole {
                        tally.copies += 1;
                    } else {
                        tally.not_recorded += 1;
                    }
                    if !whole || from.state().left_out() {
                        leave_out(into);
                    }
                }
                Step::Shows(i) => {
                    let Op::Shows { handle, first, texture } = &ops[i as usize] else { unreachable!("a Shows step names a Shows op") };
                    if texture.state().left_out() {
                        tally.unshown += 1;
                        tracing::warn!(
                            handle = format_args!("{handle:#x}"),
                            first,
                            texture = texture.id(),
                            "lgx stream: a show left out: an upload or a copy into its texture was not recorded"
                        );
                    } else {
                        shows.push(Show::now(*handle, *first, texture.clone()));
                    }
                }
            }
            k += 1;
        }
    }
    for s in &shows {
        s.texture.state().move_shown(Shown::No, Shown::Recorded);
    }
    Recorded { ops, shows, textures, inited, unwritten, tally, model }
}

/// The card's sink: records into the prologue's command buffer `cb`.
pub struct VkSink<'a> {
    d: &'a ash::Device,
    cb: vk::CommandBuffer,
    regions: Vec<vk::BufferImageCopy>,
    /// New images, until all their layouts are made in one barrier call.
    inits: Vec<(vk::Image, vk::ImageAspectFlags)>,
    /// What the card is to untile, until the uploads end: all in as few passes as its scratch memory allows. And how
    /// many textures' it is.
    tiled: (Vec<lgx_vk::untile::Piece>, u64),
}

impl<'a> VkSink<'a> {
    pub fn new(d: &'a ash::Device, cb: vk::CommandBuffer) -> Self {
        VkSink { d, cb, regions: Vec::new(), inits: Vec::new(), tiled: (Vec::new(), 0) }
    }

    /// Records what waits to be untiled. (The reads' bytes are the card's to see from the submission on.)
    fn untile(&mut self) {
        let (mut pieces, textures) = std::mem::take(&mut self.tiled);
        if let Some(untiler) = crate::tex::untile::untiler().filter(|_| !pieces.is_empty()) {
            crate::tex::untile::record(untiler, self.cb, textures, &mut pieces);
            crate::rec::trail::note_other(self.cb, "stream untiled (textures, pieces)", textures, pieces.len() as u64);
        }
    }

    fn all_commands_barrier(&self) {
        lgx_vk::submit::barrier(
            self.d,
            self.cb,
            vk::PipelineStageFlags2::ALL_COMMANDS,
            vk::AccessFlags2::MEMORY_WRITE,
            vk::PipelineStageFlags2::ALL_COMMANDS,
            vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE,
        );
    }
}

impl Sink<StreamImage, StreamUpload> for VkSink<'_> {
    fn init(&mut self, texture: &Arc<StreamImage>) -> bool {
        let Some(img) = texture.card() else { return false };
        self.inits.push((img.image, img.aspect()));
        true
    }

    fn init_done(&mut self) {
        lgx_vk::submit::new_images(self.d, self.cb, self.inits.drain(..));
    }

    fn upload(&mut self, into: &Arc<StreamImage>, ups: &[&StreamUpload]) -> bool {
        let Some(img) = into.card() else { return false };
        let mut rows = Vec::with_capacity(ups.len());
        let before = self.tiled.0.len();
        for up in ups {
            match &up.from {
                From::Rows { staging, regions } => rows.push((staging.buffer, regions)),
                From::Tiled { pieces, .. } => self.tiled.0.extend_from_slice(pieces),
            }
        }
        self.tiled.1 += u64::from(self.tiled.0.len() > before);
        // One copy per staging buffer among the batch (the ring's slices share one), all their regions in it.
        for of_buffer in rows.chunk_by(|a, b| a.0 == b.0) {
            let buffer = of_buffer[0].0;
            self.regions.clear();
            of_buffer.iter().for_each(|r| self.regions.extend_from_slice(r.1));
            // SAFETY: a recording command buffer; the buffer holds the regions' bytes (the ops hold their staging
            // until the submission retires); the image is in GENERAL (the plan's Init) and lives (the ops hold it).
            unsafe { self.d.cmd_copy_buffer_to_image(self.cb, buffer, img.image, vk::ImageLayout::GENERAL, &self.regions) };
            crate::rec::trail::note_other(self.cb, "stream upload (image, regions)", ash::vk::Handle::as_raw(img.image), self.regions.len() as u64);
        }
        true
    }

    fn copy(&mut self, from: &Arc<StreamImage>, into: &Arc<StreamImage>, range: &CopyRange) -> bool {
        let (Some(src), Some(dst)) = (from.card(), into.card()) else { return false };
        let Some(shape) = into.shape() else { return false };
        let (regions, whole) = copy_regions(range, (from.first(), src.mips), (into.first(), dst.mips), &shape);
        if regions.is_empty() {
            return false;
        }
        // SAFETY: a recording command buffer; both images live (the ops hold them) and are in GENERAL.
        unsafe { self.d.cmd_copy_image(self.cb, src.image, vk::ImageLayout::GENERAL, dst.image, vk::ImageLayout::GENERAL, &regions) };
        crate::rec::trail::note_other(self.cb, "stream copy (image, regions)", ash::vk::Handle::as_raw(dst.image), regions.len() as u64);
        whole
    }

    fn barrier(&mut self) {
        // (Every upload of a plan comes before its first barrier.)
        self.untile();
        self.all_commands_barrier();
    }
}

/// Records the ops taken from the model into prologue `cb`. The caller submits, then
/// [`Recorded::submitted`], keeps its [`Sent`] until the submission's point retires, and makes the shows.
pub fn record<'m>(model: &'m Streamed<StreamImage, StreamUpload>, d: &ash::Device, cb: vk::CommandBuffer, ops: Vec<Op<StreamImage, StreamUpload>>) -> Recorded<'m, StreamImage, StreamUpload> {
    record_with(model, &mut VkSink::new(d, cb), ops)
}

#[cfg(test)]
mod tests {
    use super::super::image::TexState;
    use super::*;

    struct Tex {
        id: u64,
        state: TexState,
    }

    impl Texture for Tex {
        fn state(&self) -> &TexState {
            &self.state
        }

        fn id(&self) -> u64 {
            self.id
        }
    }

    type Model = Streamed<Tex, u64>;

    fn t(id: u64) -> Arc<Tex> {
        Arc::new(Tex { id, state: TexState::default() })
    }

    fn up(into: &Arc<Tex>, tag: u64) -> Op<Tex, u64> {
        Op::Upload { into: into.clone(), upload: tag }
    }

    fn copy(from: &Arc<Tex>, into: &Arc<Tex>) -> Op<Tex, u64> {
        Op::Copy { from: from.clone(), into: into.clone(), range: CopyRange { levels: 2..4, slices: 1 } }
    }

    fn shows(handle: u64, tex: &Arc<Tex>) -> Op<Tex, u64> {
        Op::Shows { handle, first: 0, texture: tex.clone() }
    }

    /// A sink that logs the calls in order, and refuses what it is told to.
    #[derive(Default)]
    struct Log {
        calls: Vec<String>,
        refuse_upload_into: Vec<u64>,
        refuse_copy_into: Vec<u64>,
        no_image: Vec<u64>,
    }

    impl Sink<Tex, u64> for Log {
        fn init(&mut self, texture: &Arc<Tex>) -> bool {
            self.calls.push(format!("init {}", texture.id));
            !self.no_image.contains(&texture.id)
        }

        fn init_done(&mut self) {
            self.calls.push("init_done".into());
        }

        fn upload(&mut self, into: &Arc<Tex>, ups: &[&u64]) -> bool {
            self.calls.push(format!("upload {} {:?}", into.id, ups));
            !self.refuse_upload_into.contains(&into.id)
        }

        fn copy(&mut self, from: &Arc<Tex>, into: &Arc<Tex>, range: &CopyRange) -> bool {
            self.calls.push(format!("copy {}>{} {:?}", from.id, into.id, range.levels));
            !self.refuse_copy_into.contains(&into.id)
        }

        fn barrier(&mut self) {
            self.calls.push("barrier".into());
        }
    }

    /// Two streamed textures through the card's sink in one recording, one untiled by the card from the block its read
    /// landed in, one by the CPU: each level of both reads back as the rows the CPU makes.
    #[test]
    fn a_read_goes_up_from_where_it_landed() {
        use super::super::{readback, spare, stage};
        use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};
        let Some(card) = crate::tex::on_card::Card::get() else { return eprintln!("skipped: no Vulkan card") };
        let desc = |first: u32| D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 512 >> first,
            Height: 256 >> first,
            DepthOrArraySize: 3,
            MipLevels: 8 - first as u16,
            Format: DXGI_FORMAT_BC7_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        // The title's texture has 8 levels; the image begins at its level 1.
        let l = crate::tex::image::console_layout(&desc(0)).unwrap().planes[0].layout.clone();
        let tiled: Vec<u8> = (0..l.size).map(|i| (i.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 56) as u8).collect();
        let block = spare::STORE.take_card(tiled.len()).expect("memory the card reads");
        // SAFETY: the block holds at least so many bytes, and nothing else uses it.
        unsafe { std::ptr::copy_nonoverlapping(tiled.as_ptr(), block.at(), tiled.len()) };
        let images = [StreamImage::new(desc(1), 1), StreamImage::new(desc(1), 1)];
        let shape = images[0].shape().unwrap();
        let cut = stage::cut_tiled(&l, 0, &shape, (1, 8), 0, l.size, block.card().unwrap(), images[0].card().unwrap().image).expect("a mode the card reads");
        assert_eq!(cut.done.len(), 7 * 3);
        let shelf = super::super::buffers::Memory::of_block(block, tiled.len());
        let ups = [
            StreamUpload { from: From::Tiled { _memory: shelf, pieces: cut.pieces }, bytes: 0 },
            stage::cut(&l, 0, &shape, 1, (1, 8), 0, &tiled).unwrap().upload.unwrap(),
        ];
        card.run(|cb| {
            let mut sink = VkSink::new(&card.host.dev.raw, cb);
            assert!(images.iter().all(|i| sink.init(i)));
            sink.init_done();
            assert!(images.iter().zip(&ups).all(|(i, up)| sink.upload(i, &[up])));
            sink.barrier();
            assert!(sink.tiled.0.is_empty());
        });
        for level in 1..8 {
            for slice in 0..3 {
                let plain = readback::plain_layout(&l, 0, 1, level, slice).unwrap();
                let mut want = vec![0; plain.size as usize];
                l.detile(&tiled, level, slice, &mut want, plain.row_pitch as usize, plain.slice_pitch as usize).unwrap();
                for (n, image) in images.iter().enumerate() {
                    assert!(readback::copy_level(image, &plain).unwrap() == want, "image {n} level {level} slice {slice}");
                }
            }
        }
    }

    /// Plan to commands: a growth, in the order the plan gives, the uploads one batch.
    #[test]
    fn a_growth_is_recorded_as_layout_batched_uploads_barrier_copy_barrier() {
        let m = Model::default();
        let (old, new) = (t(1), t(2));
        old.state.take_init();
        let mut log = Log::default();
        let rec = record_with(&m, &mut log, vec![up(&new, 10), up(&new, 11), copy(&old, &new), shows(7, &new)]);
        assert_eq!(log.calls, ["init 2", "init_done", "upload 2 [10, 11]", "barrier", "copy 1>2 2..4", "barrier"]);
        assert_eq!(rec.shows().len(), 1);
        assert_eq!((rec.shows()[0].handle, rec.shows()[0].texture.id), (7, 2));
        assert_eq!(new.state.shown(), Shown::Recorded);
        let (_sent, shows) = rec.submitted();
        assert_eq!(shows.len(), 1);
        assert_eq!(new.state.shown(), Shown::Submitted);
        assert!(!m.queued(), "a submitted recording gives nothing back");
    }

    /// Batching merges consecutive uploads into one image, and stops at another image.
    #[test]
    fn uploads_batch_per_image_and_never_across_another_image_or_a_copy() {
        let m = Model::default();
        let (a, b, c) = (t(1), t(2), t(3));
        let mut log = Log::default();
        let rec = record_with(&m, &mut log, vec![up(&a, 1), up(&a, 2), up(&b, 3), up(&a, 4), copy(&a, &c), shows(1, &c)]);
        let uploads: Vec<_> = log.calls.iter().filter(|c| c.starts_with("upload")).cloned().collect();
        assert_eq!(uploads, ["upload 1 [1, 2]", "upload 2 [3]", "upload 1 [4]"]);
        let pos = |s: &str| log.calls.iter().position(|c| c == s).expect("called");
        assert!(pos("upload 1 [4]") < pos("barrier") && pos("barrier") < pos("copy 1>3 2..4"), "the copy is its own step after a barrier");
        drop(rec);
    }

    #[test]
    fn two_handles_interleaved_record_in_the_plans_order_and_show_in_queue_order() {
        let m = Model::default();
        let (a1, a2, b1, b2) = (t(1), t(2), t(3), t(4));
        a1.state.take_init();
        b1.state.take_init();
        let mut log = Log::default();
        let rec = record_with(&m, &mut log, vec![up(&a2, 1), up(&b2, 2), copy(&a1, &a2), shows(10, &a2), copy(&b1, &b2), shows(20, &b2)]);
        assert_eq!(log.calls, ["init 2", "init 4", "init_done", "upload 2 [1]", "upload 4 [2]", "barrier", "copy 1>2 2..4", "copy 3>4 2..4", "barrier"]);
        let orders: Vec<_> = rec.shows().iter().map(|s| (s.handle, s.order)).collect();
        assert_eq!(orders[0].0, 10);
        assert_eq!(orders[1].0, 20);
        assert!(orders[0].1 < orders[1].1, "show orders are monotonic");
    }

    /// An upload not recorded leaves its texture out: the show is dropped, a copy from it leaves the next out, and a
    /// submitted recording makes it unwritten for good.
    #[test]
    fn a_texture_an_upload_was_left_out_of_is_not_shown_and_its_copies_leave_out_theirs() {
        let m = Model::default();
        let (a, b) = (t(1), t(2));
        let mut log = Log { refuse_upload_into: vec![1], ..Log::default() };
        let rec = record_with(&m, &mut log, vec![up(&a, 1), shows(1, &a), copy(&a, &b), shows(2, &b)]);
        assert!(rec.shows().is_empty(), "both shows left out: a by its upload, b by the copy from a");
        assert!(a.state.left_out() && b.state.left_out());
        assert!(!a.state.unwritten(), "until submitted it is only left out of this recording");
        let before = UNSHOWN.load(Relaxed);
        let (_sent, shows) = rec.submitted();
        assert!(shows.is_empty());
        assert!(a.state.unwritten() && b.state.unwritten());
        assert!(UNSHOWN.load(Relaxed) >= before + 2);
        assert_eq!(a.state.shown(), Shown::No);
    }

    #[test]
    fn a_texture_with_no_image_is_left_out_at_its_layout() {
        let m = Model::default();
        let a = t(1);
        let mut log = Log { no_image: vec![1], ..Log::default() };
        let rec = record_with(&m, &mut log, vec![shows(1, &a)]);
        assert!(rec.shows().is_empty());
        assert!(a.state.left_out());
    }

    /// A recording dropped unsubmitted gives everything back: ops at the front in order, layouts forgotten, left-out
    /// marks forgotten, shows back to not shown.
    #[test]
    fn a_recording_let_go_unsubmitted_requeues_its_ops_ahead_of_those_queued_since() {
        let m = Model::default();
        let (a, b) = (t(1), t(2));
        let mut log = Log { refuse_upload_into: vec![1], ..Log::default() };
        let rec = record_with(&m, &mut log, vec![up(&a, 1), up(&b, 2), shows(5, &b), shows(6, &a)]);
        assert_eq!(rec.shows().len(), 1);
        assert_eq!(b.state.shown(), Shown::Recorded);
        assert!(a.state.left_out());
        // An op queued while the recording was made.
        m.requeue(vec![shows(9, &b)]);
        drop(rec);
        assert_eq!(b.state.shown(), Shown::No);
        assert!(!a.state.left_out(), "the left-out mark of an unsubmitted recording is forgotten");
        assert!(a.state.take_init() && b.state.take_init(), "its layouts were forgotten");
        let back = m.take();
        let names: Vec<_> = back
            .iter()
            .map(|op| match op {
                Op::Upload { upload, .. } => format!("U{upload}"),
                Op::Copy { .. } => "C".into(),
                Op::Shows { handle, .. } => format!("S{handle}"),
            })
            .collect();
        assert_eq!(names, ["U1", "U2", "S5", "S6", "S9"], "the recording's ops, in order, ahead of the later one");
    }

    #[test]
    fn a_submitted_recording_does_not_give_the_layout_again() {
        let m = Model::default();
        let a = t(1);
        let mut log = Log::default();
        let rec = record_with(&m, &mut log, vec![up(&a, 1), shows(1, &a)]);
        let _ = rec.submitted();
        let mut log = Log::default();
        let _rec = record_with(&m, &mut log, vec![up(&a, 2), shows(1, &a)]);
        assert_eq!(log.calls, ["upload 1 [2]", "barrier"], "no init: the texture has its layout");
    }
}
