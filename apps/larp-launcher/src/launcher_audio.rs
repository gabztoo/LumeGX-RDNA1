//! LumeGX launcher audio: the intro sound, then the menu song.
//!
//! Cargo.toml:
//!   rodio = { version = "0.23", default-features = false, features = ["playback", "vorbis"] }
//!   opus-pure (the songs and the intro are Opus; rodio's decoders have none for it)
//! (Linux builds also need the ALSA dev package, e.g. libasound2-dev.)
//!
//! Timing, from the first frame of the splash:
//!   0.00 s  intro starts (sun opens at 0.85 s, launcher fades in 2.34 to 2.87 s)
//!   2.34 s  a song starts as the launcher appears: any but those kept from opening
//!   at its end another comes in, picked at random, the end of the one overlapping the start
//!   of the next by the song's `overlap` so there is never a gap.
//! Everything is scheduled on the audio clock, so it does not depend on egui repaints.
//! Songs are streamed from the embedded Opus files, not decoded into memory up front.

use std::io::Cursor;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicI32, AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use opus_pure::{MAX_PACKET_SAMPLES, OggOpusReader, OggPacket, OpusDecoder, Trim};
use rodio::{ChannelCount, Sample, SampleRate, Source};

static INTRO_OGG: &[u8] = include_bytes!("../assets/sound/lumegx_intro_low_glide.opus");

/// What every Opus stream is decoded to.
const RATE: u32 = 48_000;
const CHANNELS: u16 = 2;

/// One menu song, an Ogg Opus file. `overlap` is how much of its ending plays under the start
/// of the next song. One with `opens` false is never the first heard.
pub struct Track {
    pub name: &'static str,
    pub ogg: &'static [u8],
    pub overlap: Duration,
    pub opens: bool,
}

const fn track(name: &'static str, ogg: &'static [u8], opens: bool) -> Track {
    Track { name, ogg, overlap: Duration::from_secs(4), opens }
}

/// The menu's songs: one of them starts right after the intro, and the playlist then picks at
/// random, never the same song twice in a row. (The five before these are still in
/// `assets/sound`.)
pub static TRACKS: &[Track] = &[
    track("Be Positive", include_bytes!("../assets/sound/lumegx_song_be_positive.opus"), true),
    track("Cozi", include_bytes!("../assets/sound/lumegx_song_cozi.opus"), true),
    track("Drift", include_bytes!("../assets/sound/lumegx_song_drift.opus"), true),
    track("Dust", include_bytes!("../assets/sound/lumegx_song_dust.opus"), true),
    track("Midnight", include_bytes!("../assets/sound/lumegx_song_midnight.opus"), true),
    track("Rio", include_bytes!("../assets/sound/lumegx_song_rio.opus"), false),
    track("Worth", include_bytes!("../assets/sound/lumegx_song_worth.opus"), true),
];

/// The song starts as the launcher appears.
const SONG_DELAY: Duration = Duration::from_millis(2340);
const SONG_FADE_IN: Duration = Duration::from_millis(10); // just enough to rule out a click

// ---------------------------------------------------------------- Opus

/// An Ogg Opus file as stereo samples at 48 kHz, decoded a packet at a time as it is asked for:
/// exactly its own length, without the encoder's lead-in or the padding of its last packet.
pub struct Opus {
    reader: OggOpusReader<Cursor<&'static [u8]>>,
    dec: OpusDecoder,
    trim: Trim,
    channels: usize,
    packet: OggPacket,
    block: Vec<f32>,
    out: Vec<f32>,
    at: usize,
}

impl Opus {
    pub fn open(data: &'static [u8]) -> Option<Self> {
        let reader = OggOpusReader::new(Cursor::new(data)).ok()?;
        let channels = usize::from(reader.head().channel_count);
        if !(1..=2).contains(&channels) {
            return None;
        }
        let dec = reader.head().decoder(RATE as i32).ok()?;
        let trim = Trim::new(reader.head(), RATE as i32, channels).ok()?;
        Some(Self { reader, dec, trim, channels, packet: OggPacket::default(), block: vec![0.; MAX_PACKET_SAMPLES * channels], out: Vec::new(), at: 0 })
    }

    /// How many frames it holds: what its last page says, less the lead-in.
    pub fn frames(data: &[u8]) -> Option<usize> {
        let head = data.windows(8).position(|w| w == b"OpusHead")?;
        let skip = u64::from(u16::from_le_bytes(data.get(head + 10..head + 12)?.try_into().ok()?));
        let last = data.windows(4).rposition(|w| w == b"OggS")?;
        let end = u64::from_le_bytes(data.get(last + 6..last + 14)?.try_into().ok()?);
        usize::try_from(end.checked_sub(skip)?).ok()
    }
}

impl Iterator for Opus {
    type Item = Sample;

    fn next(&mut self) -> Option<Sample> {
        while self.at >= self.out.len() {
            if !self.reader.read_packet_into(&mut self.packet).ok()? {
                return None;
            }
            // A packet that does not decode is a moment of the song lost, not the song.
            let Ok(n) = self.dec.decode(&self.packet.data, MAX_PACKET_SAMPLES, &mut self.block) else { continue };
            let kept = &self.block[self.trim.keep_range(&self.packet, n * self.channels)];
            self.out.clear();
            if self.channels == 1 {
                self.out.extend(kept.iter().flat_map(|s| [*s, *s]));
            } else {
                self.out.extend_from_slice(kept);
            }
            self.at = 0;
        }
        self.at += 1;
        Some(self.out[self.at - 1])
    }
}

impl Source for Opus {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> ChannelCount {
        ChannelCount::new(CHANNELS).unwrap()
    }
    fn sample_rate(&self) -> SampleRate {
        SampleRate::new(RATE).unwrap()
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

// ---------------------------------------------------------------- playlist source

struct Voice {
    dec: Opus,
    left: usize,    // samples (not frames) still to play
    overlap: usize, // samples of this song's ending that play under the next song
    whole: usize,   // samples of all of it
}

/// What the window and the songs' thread tell each other: which song plays and how far it is, the
/// songs the shuffle takes from, and a step asked for, to the next song or the one before.
pub struct Desk {
    song: AtomicUsize,
    played: AtomicUsize,
    whole: AtomicUsize,
    /// A bit for each song that is in the shuffle.
    songs: AtomicU32,
    step: AtomicI32,
}

impl Default for Desk {
    fn default() -> Self {
        Self { song: AtomicUsize::new(usize::MAX), played: AtomicUsize::new(0), whole: AtomicUsize::new(0), songs: AtomicU32::new(u32::MAX), step: AtomicI32::new(0) }
    }
}

/// A song asked for by hand comes in over this long, the one it takes over from going out under it.
const STEP_FADE: usize = (RATE as usize / 4) * CHANNELS as usize;

impl Voice {
    fn open(t: &Track) -> Option<Self> {
        let dec = Opus::open(t.ogg)?;
        let left = Opus::frames(t.ogg)? * usize::from(CHANNELS);
        let overlap = ((t.overlap.as_secs_f64() * f64::from(RATE)) as usize * usize::from(CHANNELS)).min(left / 2);
        Some(Self { dec, left, overlap, whole: left })
    }
    fn next_sample(&mut self) -> Sample {
        self.left -= 1;
        self.dec.next().unwrap_or(0.0)
    }
}

/// An endless source: one song that may open, then random songs, with an equal-power crossfade
/// between them.
pub struct Playlist {
    tracks: &'static [Track],
    cur: Option<Voice>,
    next: Option<Voice>,
    last: usize,
    rng: u64,
    desk: Arc<Desk>,
    /// The songs heard, the newest last: the way back.
    heard: Vec<usize>,
    /// Samples since the desk was last looked at and told.
    since: usize,
}

impl Playlist {
    #[cfg(test)]
    pub fn new(tracks: &'static [Track]) -> Option<Self> {
        Self::at(tracks, Arc::default())
    }
    /// The same, at a desk of the window's.
    pub fn at(tracks: &'static [Track], desk: Arc<Desk>) -> Option<Self> {
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
        let mut list = Self { tracks, cur: None, next: None, last: 0, rng: seed | 1, desk, heard: Vec::new(), since: 0 };
        // The first is any of those that may open, of those in the shuffle where there is one.
        let may: Vec<usize> = (0..tracks.len()).filter(|i| tracks[*i].opens).collect();
        let openers: Vec<usize> = Some(may.iter().copied().filter(|i| list.wanted(*i)).collect::<Vec<_>>()).filter(|w| !w.is_empty()).unwrap_or(may);
        list.last = openers.get((list.roll() % openers.len().max(1) as u64) as usize).copied().unwrap_or(0);
        list.cur = Some(Voice::open(tracks.get(list.last)?)?);
        list.heard.push(list.last);
        Some(list)
    }
    /// Whether the shuffle takes song `i`. (With none chosen, it takes them all.)
    fn wanted(&self, i: usize) -> bool {
        let songs = self.desk.songs.load(Relaxed) & ((1u32 << self.tracks.len().min(31)) - 1);
        songs == 0 || songs & (1 << i) != 0
    }

    // xorshift64, good enough for shuffling songs
    fn roll(&mut self) -> u64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        self.rng
    }

    fn pick(&mut self) -> usize {
        // Never the same song twice in a row, unless it is the only one in the shuffle.
        let from: Vec<usize> = (0..self.tracks.len()).filter(|i| *i != self.last && self.wanted(*i)).collect();
        let i = if from.is_empty() { self.last } else { from[(self.roll() % from.len() as u64) as usize] };
        self.heard.push(i);
        if self.heard.len() > 64 {
            self.heard.remove(0);
        }
        i
    }
    /// A step asked for at the desk: on to another song, or back to the one before this. The song that
    /// plays goes out under the one that comes in, over a moment.
    fn step(&mut self, back: bool) {
        let i = if back {
            // (This song, then the one before it; with none before it, this one from its start.)
            let this = self.heard.pop();
            self.heard.pop().or(this).unwrap_or(self.last)
        } else {
            self.pick()
        };
        if back {
            self.heard.push(i);
        }
        self.last = i;
        // (One that was coming in already is what goes out.)
        if let Some(coming) = self.next.take() {
            self.cur = Some(coming);
        }
        match (&mut self.cur, Voice::open(&self.tracks[i])) {
            (Some(cur), Some(new)) => {
                cur.left = cur.left.min(STEP_FADE);
                cur.overlap = cur.left;
                self.next = Some(new);
            }
            (cur, new) => *cur = new,
        }
    }
    /// Now and then: a step asked for is taken, and the desk is told which song plays and how far it is.
    fn look(&mut self) {
        match self.desk.step.swap(0, Relaxed) {
            0 => {}
            way => self.step(way < 0),
        }
        if let Some(v) = self.next.as_ref().or(self.cur.as_ref()) {
            self.desk.song.store(self.last, Relaxed);
            self.desk.whole.store(v.whole / usize::from(CHANNELS), Relaxed);
            self.desk.played.store((v.whole - v.left) / usize::from(CHANNELS), Relaxed);
        }
    }
}

impl Iterator for Playlist {
    type Item = Sample;

    fn next(&mut self) -> Option<Sample> {
        // (Before a sample of the left side: a song that begins at a step has its sides where they belong.)
        if self.since >= 2048 {
            self.since = 0;
            self.look();
        }
        self.since += 1;
        if self.cur.as_ref().is_none_or(|v| v.left == 0) {
            self.cur = self.next.take();
            if self.cur.is_none() {
                let i = self.pick();
                self.last = i;
                self.cur = Voice::open(&self.tracks[i]);
            }
        }
        if self.next.is_none() && self.cur.as_ref().is_some_and(|v| v.left == v.overlap) {
            let i = self.pick();
            self.last = i;
            self.next = Voice::open(&self.tracks[i]);
        }
        let cur = self.cur.as_mut()?;
        let a = cur.next_sample();
        match self.next.as_mut() {
            Some(nx) => {
                // progress through the crossfade, 0 -> 1, equal power
                let p = 1.0 - cur.left as f32 / cur.overlap.max(1) as f32;
                let (g_out, g_in) = ((p * std::f32::consts::FRAC_PI_2).cos(), (p * std::f32::consts::FRAC_PI_2).sin());
                Some(a * g_out + nx.next_sample() * g_in)
            }
            None => Some(a),
        }
    }
}

impl Source for Playlist {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> ChannelCount {
        ChannelCount::new(CHANNELS).unwrap()
    }
    fn sample_rate(&self) -> SampleRate {
        SampleRate::new(RATE).unwrap()
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// What the intro's file is raised by. It must startle nobody whose sound is turned up: what is heard
/// of it, at the level of its own (`intro_gain`), is as loud as the songs it leads into and no louder:
/// never over the loudest of them, and its peaks well under theirs. (The file swells by itself over its
/// first half second.)
const INTRO_GAIN: Sample = 4.0;
/// The New Year's opening's sound begins with the same one, cut 4.4 dB lower.
const YEAR_GAIN: Sample = 1.66;

/// A sound made louder, its peaks held inside what a sample can hold.
struct Raised<S>(S, Sample);

impl<S: Source> Iterator for Raised<S> {
    type Item = Sample;
    fn next(&mut self) -> Option<Sample> {
        self.0.next().map(|v| (v * self.1).clamp(-1.0, 1.0))
    }
}

impl<S: Source> Source for Raised<S> {
    fn current_span_len(&self) -> Option<usize> {
        self.0.current_span_len()
    }
    fn channels(&self) -> ChannelCount {
        self.0.channels()
    }
    fn sample_rate(&self) -> SampleRate {
        self.0.sample_rate()
    }
    fn total_duration(&self) -> Option<Duration> {
        self.0.total_duration()
    }
}

// ---------------------------------------------------------------- launcher audio

/// Where the songs are while the sound device is let go: the one that played, and how far it was.
type Shelf = Arc<Mutex<Option<Playlist>>>;

/// The songs as the device plays them; it gives them back as it goes.
struct Lent {
    list: Option<Playlist>,
    shelf: Shelf,
}

impl Drop for Lent {
    fn drop(&mut self) {
        if let Ok(mut shelf) = self.shelf.lock() {
            *shelf = self.list.take();
        }
    }
}

impl Iterator for Lent {
    type Item = Sample;
    fn next(&mut self) -> Option<Sample> {
        self.list.as_mut()?.next()
    }
}

impl Source for Lent {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> ChannelCount {
        ChannelCount::new(CHANNELS).unwrap()
    }
    fn sample_rate(&self) -> SampleRate {
        SampleRate::new(RATE).unwrap()
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

struct Fade {
    from: f32,
    to: f32,
    start: Instant,
    len: Duration,
}

pub struct LauncherAudio {
    // The device sink must stay alive while anything plays.
    _sink: Option<rodio::MixerDeviceSink>,
    intro: Option<rodio::Player>,
    music: Option<rodio::Player>,
    music_volume: f32,
    fade: Option<Fade>,
    /// Once the music has faded out, the sound device is let go (a game is starting); and it was.
    rest: bool,
    rested: bool,
    /// The music is switched off: with the opening's sound over too, the device is let go, and it was. The songs wait
    /// on the shelf.
    off: bool,
    slept: bool,
    shelf: Shelf,
    desk: Arc<Desk>,
}

impl LauncherAudio {
    /// The song that plays, how far it is and how long, in seconds; switched off, the one it goes on with. None while
    /// nothing plays.
    pub fn now_playing(&self) -> Option<(usize, f32, f32)> {
        if self.music.is_none() && !self.slept {
            return None;
        }
        let i = self.desk.song.load(Relaxed);
        (i < TRACKS.len()).then(|| (i, self.desk.played.load(Relaxed) as f32 / RATE as f32, self.desk.whole.load(Relaxed) as f32 / RATE as f32))
    }
    /// On to another song (`back`: to the one before this).
    pub fn step(&self, back: bool) {
        self.desk.step.store(if back { -1 } else { 1 }, Relaxed);
        // (Nothing plays that would take it.)
        if self.slept && let Ok(mut shelf) = self.shelf.lock() && let Some(list) = shelf.as_mut() {
            list.look();
        }
    }
    /// The songs the shuffle takes from, a bit for each of [`TRACKS`].
    pub fn set_songs(&self, songs: u32) {
        self.desk.songs.store(songs, Relaxed);
    }

    #[cfg(test)]
    pub(crate) fn without_device_for_test() -> Self {
        Self {
            _sink: None,
            intro: None,
            music: None,
            music_volume: 0.,
            fade: None,
            rest: false,
            rested: false,
            off: false,
            slept: false,
            shelf: Shelf::default(),
            desk: Arc::default(),
        }
    }
    /// Call on the splash's first frame. With no audio device, everything stays silent.
    pub fn start(intro_volume: f32, music_volume: f32, songs: u32) -> Self {
        Self::start_with(INTRO_OGG, SONG_DELAY, intro_volume, music_volume, songs)
    }

    /// The same with another opening: its sound, and when the songs come in after it.
    pub fn start_with(intro_ogg: &'static [u8], song_delay: Duration, intro_volume: f32, music_volume: f32, songs: u32) -> Self {
        let desk = Arc::new(Desk::default());
        desk.songs.store(songs, Relaxed);
        let shelf = Shelf::default();
        let silent = Self { _sink: None, intro: None, music: None, music_volume, fade: None, rest: false, rested: false, off: false, slept: false, shelf: shelf.clone(), desk: desk.clone() };
        let Ok(sink) = rodio::DeviceSinkBuilder::open_default_sink() else { return silent };

        let intro = rodio::Player::connect_new(sink.mixer());
        // Opus, or (another opening's) Vorbis.
        intro.set_volume(intro_volume);
        if let Some(src) = Opus::open(intro_ogg) {
            intro.append(Raised(src, INTRO_GAIN));
        } else if let Ok(src) = rodio::Decoder::try_from(Cursor::new(intro_ogg)) {
            intro.append(Raised(src, YEAR_GAIN));
        }

        let music = rodio::Player::connect_new(sink.mixer());
        if let Some(list) = Playlist::at(TRACKS, desk.clone()) {
            music.set_volume(music_volume);
            music.append(Lent { list: Some(list), shelf: shelf.clone() }.fade_in(SONG_FADE_IN).delay(song_delay));
        }

        Self { _sink: Some(sink), intro: Some(intro), music: Some(music), music_volume, fade: None, rest: false, rested: false, off: false, slept: false, shelf, desk }
    }

    /// A long opening was skipped: its sound stops, and the songs start now rather than when it
    /// would have ended, at the level they have (silent if they are off).
    pub fn skip_intro(&mut self) {
        if let Some(i) = &self.intro {
            i.stop();
        }
        let (Some(sink), Some(waiting)) = (&self._sink, &self.music) else { return };
        let volume = waiting.volume();
        waiting.stop();
        let music = rodio::Player::connect_new(sink.mixer());
        if let Some(list) = Playlist::at(TRACKS, self.desk.clone()) {
            music.set_volume(volume);
            music.append(Lent { list: Some(list), shelf: self.shelf.clone() }.fade_in(Duration::from_millis(600)));
        }
        self.music = Some(music);
    }

    /// Fade the music out, e.g. when a game launches. Call `tick` every frame afterwards.
    pub fn fade_out_music(&mut self, secs: f32) {
        if let Some(m) = &self.music {
            self.fade = Some(Fade { from: m.volume(), to: 0.0, start: Instant::now(), len: Duration::from_secs_f32(secs) });
        }
    }

    /// The music fades out and then nothing is left of the sound: the songs stop and the sound
    /// device is let go, for as long as a game runs. `fade_in_music` opens it again.
    pub fn fade_out_and_rest(&mut self, secs: f32) {
        self.rest = true;
        self.fade_out_music(secs);
        if self.fade.is_none() {
            self.let_go();
        }
    }
    fn let_go(&mut self) {
        (self.rest, self.rested, self.fade) = (false, self._sink.is_some(), None);
        (self.music, self.intro, self._sink) = (None, None, None);
        // (Switched off before, the songs go on waiting.)
        if self.rested && let Ok(mut shelf) = self.shelf.lock() {
            *shelf = None;
        }
    }
    /// The music is off, and the device not let go yet: `tick` does it once the opening's sound is over.
    pub fn goes_to_rest(&self) -> bool {
        self.off && self.fade.is_none() && self._sink.is_some()
    }

    /// Bring the music back, e.g. when the player returns to the launcher.
    pub fn fade_in_music(&mut self, secs: f32) {
        (self.rest, self.off) = (false, false);
        // The sound device is opened again, and the songs come from silence: after a game they begin anew; after they
        // were switched off they go on where they were.
        if (self.rested || self.slept) && let Ok(sink) = rodio::DeviceSinkBuilder::open_default_sink() {
            (self.rested, self.slept) = (false, false);
            let music = rodio::Player::connect_new(sink.mixer());
            let waiting = self.shelf.lock().ok().and_then(|mut s| s.take());
            if let Some(list) = waiting.or_else(|| Playlist::at(TRACKS, self.desk.clone())) {
                music.set_volume(0.0);
                music.append(Lent { list: Some(list), shelf: self.shelf.clone() });
            }
            (self.music, self._sink) = (Some(music), Some(sink));
        }
        if let Some(m) = &self.music {
            self.fade = Some(Fade { from: m.volume(), to: self.music_volume, start: Instant::now(), len: Duration::from_secs_f32(secs) });
        }
    }

    /// Advance any running fade. Returns true while a fade still needs repaints.
    pub fn tick(&mut self) -> bool {
        if self.goes_to_rest() && self.intro.as_ref().is_none_or(|i| i.empty()) {
            (self.music, self.intro, self._sink) = (None, None, None);
            self.slept = true;
        }
        let (Some(f), Some(m)) = (&self.fade, &self.music) else { return false };
        let p = (f.start.elapsed().as_secs_f32() / f.len.as_secs_f32().max(1e-3)).min(1.0);
        let g = if f.to < f.from { (p * std::f32::consts::FRAC_PI_2).cos() } else { (p * std::f32::consts::FRAC_PI_2).sin() };
        m.set_volume(f.from.min(f.to) + (f.from - f.to).abs() * g);
        if p >= 1.0 {
            let rest = self.rest && f.to == 0.0;
            self.fade = None;
            if rest {
                self.let_go();
            }
            return false;
        }
        true
    }

    /// The music's level (the footer's slider). Heard at once while the music plays; kept for
    /// the next fade in while it is off.
    pub fn set_music_volume(&mut self, volume: f32, playing: bool) {
        self.music_volume = volume;
        if playing && self.fade.is_none() && let Some(m) = &self.music {
            m.set_volume(volume);
        }
    }

    /// The intro sound's level, while its end still rings.
    pub fn set_intro_volume(&mut self, volume: f32) {
        if let Some(i) = &self.intro {
            i.set_volume(volume);
        }
    }

    /// Music off or back on (the footer's switch): a short fade either way. Off, nothing is played in silence.
    pub fn set_music(&mut self, on: bool) {
        if on { self.fade_in_music(0.6) } else { self.fade_out_music(0.4) }
        self.off = !on;
    }

    /// Music silent from the start (the switch was off): no fade, the songs stay scheduled so
    /// that switching it on brings them in at once.
    pub fn mute_music_now(&mut self) {
        self.off = true;
        if let Some(m) = &self.music {
            m.set_volume(0.0);
        }
        self.fade = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(t: &Track) -> Vec<f32> {
        Opus::open(t.ogg).unwrap().collect()
    }

    /// Switched off, nothing is played; the song waits where it was.
    #[test]
    fn the_songs_come_back_from_the_device_as_they_were() {
        let (desk, shelf) = (Arc::new(Desk::default()), Shelf::default());
        let (mixer, mut device) = rodio::mixer::mixer(ChannelCount::new(CHANNELS).unwrap(), SampleRate::new(RATE).unwrap());
        let music = rodio::Player::connect_new(&mixer);
        music.append(Lent { list: Playlist::at(TRACKS, desk.clone()), shelf: shelf.clone() }.fade_in(SONG_FADE_IN).delay(Duration::from_millis(10)));
        for _ in 0..RATE as usize * 2 {
            device.next();
        }
        let (song, at) = (desk.song.load(Relaxed), desk.played.load(Relaxed));
        assert!(song < TRACKS.len() && at > RATE as usize / 2);
        assert!(shelf.lock().unwrap().is_none());
        drop((music, device, mixer));
        let mut list = shelf.lock().unwrap().take().expect("given back");
        list.look();
        assert_eq!(desk.song.load(Relaxed), song);
        assert!((at..at + 2 * RATE as usize).contains(&desk.played.load(Relaxed)));
        // On to another one meanwhile: it is the one shown, and the one that comes.
        *shelf.lock().unwrap() = Some(list);
        let audio = LauncherAudio { slept: true, shelf, desk: desk.clone(), ..LauncherAudio::without_device_for_test() };
        audio.step(false);
        assert_ne!(audio.now_playing().unwrap().0, song);
        assert!(LauncherAudio::without_device_for_test().now_playing().is_none());
    }

    #[test]
    fn every_track_and_the_intro_decode_to_their_own_length() {
        for t in TRACKS {
            let n = decode(t).len() / 2;
            println!("{}: {} frames", t.name, n);
            assert_eq!(n, Opus::frames(t.ogg).unwrap());
        }
        let intro: Vec<f32> = Opus::open(INTRO_OGG).unwrap().collect();
        assert_eq!(intro.len() / 2, Opus::frames(INTRO_OGG).unwrap());
        assert!(intro.iter().any(|s| s.abs() > 0.01));
    }

    /// As heard with the sound's slider where a new install has it (60 %: the intro at 0.22 of full
    /// at most, the songs at 0.35), the intro is about as loud as the songs: a little over them by its level (it
    /// was raised to be heard), under them by its loudest moment and its peak; it swells in, and nothing of it is
    /// cut off.
    #[test]
    fn the_intro_is_heard_under_the_songs() {
        let db = |v: f32| 20.0 * v.max(1e-9).log10();
        let level = |x: &[f32]| (x.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / x.len() as f64).sqrt() as f32;
        // Its whole level, that of its loudest 400 ms, and its peak, in dB of full.
        let heard = |all: &[f32], gain: f32| {
            let all: Vec<f32> = all.iter().map(|v| v * gain).collect();
            let loud = all.windows(38_400).step_by(9_600).map(level).fold(0f32, f32::max);
            [db(level(&all)), db(loud), db(all.iter().fold(0f32, |m, v| m.max(v.abs())))]
        };
        let intro: Vec<f32> = Raised(Opus::open(INTRO_OGG).unwrap(), INTRO_GAIN).collect();
        let [whole, loud, peak] = heard(&intro, 0.22 * 0.4);
        let other: Vec<f32> = rodio::Decoder::try_from(Cursor::new(lumegx_hero::new_year::INTRO_OGG)).unwrap().collect();
        // (The New Year's opening.)
        let other: Vec<f32> = other.iter().map(|v| v * YEAR_GAIN).collect();
        let other = heard(&other, 0.22 * 0.4);
        println!("new year: level {:.1}, loudest {:.1}, peak {:.1} dB", other[0], other[1], other[2]);
        println!("intro: level {whole:.1}, loudest {loud:.1}, peak {peak:.1} dB");
        // (At the slider's place of a new install.)
        let mut most = [f32::MIN; 2];
        for t in TRACKS {
            let song = heard(&decode(t), 0.35 * 0.4);
            println!("{}: level {:.1}, loudest {:.1}, peak {:.1} dB", t.name, song[0], song[1], song[2]);
            assert!(peak < song[2] - 3.5, "{}: {song:?}", t.name);
            assert!(other[0] < song[0] && other[2] < song[2], "{}: {other:?} {song:?}", t.name);
            most = [most[0].max(song[0]), most[1].max(song[1])];
        }
        // About as loud as the songs: within 3 dB of the loudest of them by its level, and under it by its loudest moment.
        assert!(whole < most[0] + 3. && whole > most[0] - 3. && loud < most[1], "{whole} {loud} {most:?}");
        // So is the New Year's, which is the same at its start.
        assert!(other[1] < most[1], "{other:?} {most:?}");
        // No start that jumps at one: its first tenth of a second is far under what it comes to.
        assert!(db(level(&intro[..9_600])) < db(level(&intro)) - 20.);
        assert!(intro.iter().all(|v| v.abs() < 0.9));
        assert!(Raised(Opus::open(INTRO_OGG).unwrap(), 100.0).all(|v| v.abs() <= 1.0), "held at the most there is");
    }

    /// A song asked for by hand begins with its left side on the left, and is heard exactly once it is alone.
    #[test]
    fn a_song_stepped_to_keeps_its_sides() {
        let desk = Arc::new(Desk::default());
        let mut list = Playlist::at(TRACKS, desk.clone()).unwrap();
        let mut heard = 0;
        for (n, way) in [(10_000, 1), (3 * STEP_FADE, -1), (3 * STEP_FADE, 1)] {
            heard += list.by_ref().take(n).count();
            desk.step.store(way, Relaxed);
            heard += list.by_ref().take(3 * STEP_FADE).count();
            let song = list.cur.as_ref().unwrap();
            let at = song.whole - song.left;
            assert!(list.next.is_none() && at < 3 * STEP_FADE, "it was stepped to");
            assert_eq!(at % 2, heard % 2, "its sides are swapped");
            let full = decode(&TRACKS[list.last]);
            let out: Vec<f32> = list.by_ref().take(2_000).collect();
            heard += out.len();
            assert!(out == full[at..at + 2_000]);
        }
    }

    #[test]
    fn playlist_plays_its_first_song_then_hands_over_to_another() {
        let mut list = Playlist::new(TRACKS).unwrap();
        let first = list.last;
        let t = &TRACKS[first];
        let full = decode(t);
        let n = full.len();
        let ov = (t.overlap.as_secs_f64() * 48_000.0) as usize * 2;
        let out: Vec<f32> = list.by_ref().take(n + 20 * 48_000 * 2).collect();
        // before the hand-over, the output is the first song exactly
        assert!(out[..n - ov].iter().zip(&full[..n - ov]).all(|(a, b)| a == b));
        // the next song is a different one, and after the hand-over it plays exactly
        let next = &TRACKS[list.last];
        println!("{} then {}", t.name, next.name);
        assert_ne!(list.last, first);
        let nf = decode(next);
        assert!(out[n + 48_000..n + 96_000].iter().zip(&nf[ov + 48_000..ov + 96_000]).all(|(a, b)| a == b));
    }

    /// A step asked for at the desk goes on to another song and back to the one before; the desk is told
    /// which plays and how far it is; and the shuffle takes only from the songs left in it.
    #[test]
    fn a_step_goes_on_and_back_and_the_shuffle_keeps_to_its_songs() {
        let desk = Arc::new(Desk::default());
        let mut list = Playlist::at(TRACKS, desk.clone()).unwrap();
        let first = list.last;
        let hear = |list: &mut Playlist, samples: usize| (0..samples).for_each(|_| assert!(list.next().is_some()));
        hear(&mut list, 4096);
        assert_eq!(desk.song.load(Relaxed), first);
        assert!(desk.played.load(Relaxed) > 0 && desk.whole.load(Relaxed) == Opus::frames(TRACKS[first].ogg).unwrap());
        desk.step.store(1, Relaxed);
        hear(&mut list, 4096);
        let second = desk.song.load(Relaxed);
        assert_ne!(second, first);
        // The one before goes out under it, and is gone after a moment.
        assert!(list.next.is_some());
        hear(&mut list, STEP_FADE + 4096);
        assert!(list.next.is_none() && list.last == second);
        desk.step.store(-1, Relaxed);
        hear(&mut list, 4096);
        assert_eq!(desk.song.load(Relaxed), first);
        // Two songs in the shuffle: it goes from the one to the other; one alone is played again.
        desk.songs.store(0b101, Relaxed);
        for _ in 0..20 {
            assert!(matches!(list.pick(), 0 | 2));
            list.last = *list.heard.last().unwrap();
        }
        desk.songs.store(0b100, Relaxed);
        assert_eq!((list.pick(), list.pick()), (2, 2));
        // With none chosen it takes them all.
        desk.songs.store(0, Relaxed);
        list.last = 2;
        assert_ne!(list.pick(), 2);
    }

    #[test]
    fn the_first_song_is_one_that_may_open() {
        for _ in 0..40 {
            let list = Playlist::new(TRACKS).unwrap();
            assert!(TRACKS[list.last].opens, "{} opened", TRACKS[list.last].name);
            std::thread::sleep(Duration::from_micros(50));
        }
        assert!(TRACKS.iter().any(|t| !t.opens));
    }

    #[test]
    fn shuffle_never_repeats_a_song_back_to_back() {
        let mut list = Playlist::new(TRACKS).unwrap();
        let mut prev = list.last;
        let mut seen = vec![0; TRACKS.len()];
        for _ in 0..200 {
            let i = list.pick();
            list.last = i;
            assert_ne!(i, prev);
            seen[i] += 1;
            prev = i;
        }
        println!("picks over 200 hand-overs: {seen:?}");
        assert!(seen.iter().all(|n| *n > 0));
    }

    /// The New Year's opening begins with the same launch sound: how loud each is, a tenth of a second at a time.
    #[test]
    fn the_new_years_opening_begins_as_loud_as_every_other() {
        fn tenths(src: impl Source) -> Vec<f32> {
            let n = src.sample_rate().get() as usize * src.channels().get() as usize / 10;
            let all: Vec<f32> = src.take(n * 20).collect();
            all.chunks(n).map(|c| (c.iter().map(|v| v * v).sum::<f32>() / c.len() as f32).sqrt()).collect()
        }
        let every = tenths(Raised(Opus::open(INTRO_OGG).unwrap(), INTRO_GAIN));
        let own = || Raised(rodio::Decoder::try_from(Cursor::new(lumegx_hero::new_year::INTRO_OGG)).unwrap(), YEAR_GAIN);
        let year = tenths(own());
        // Nothing of its pop or its bells is cut off by that.
        let peak = own().0.map(|v| v.abs()).fold(0., f32::max) * YEAR_GAIN;
        println!("new year's peak {peak:.3}");
        assert!(peak < 1., "{peak}");
        let sum = |v: &[f32]| v.iter().map(|v| v * v).sum::<f32>();
        let db = 10. * (sum(&year) / sum(&every)).log10();
        assert!(db.abs() < 1., "{db} dB apart");
    }
}
