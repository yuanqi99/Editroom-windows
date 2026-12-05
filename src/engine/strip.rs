//! Filmstrips and thumbnails: the small pictures a clip and a media row show, decoded once and kept.
//!
//! The media panel and the timeline both ask for a lot of tiny pictures of the same few files, a
//! few dozen of them per redraw. One `frame_at` costs two processes — an ffprobe for the file's size
//! and an ffmpeg for the pixels — which measured at ~200 ms a cell on this machine, and is far too
//! much to pay every frame of the interface. So the pixels are kept here and handed back: a
//! `Bitmap` clone shares its buffer through `cpui`'s `Arc`, so a cache hit is a pointer bump and a
//! strip of three costs microseconds instead of most of a second.
//!
//! The shape follows `docs/spec-engine.md` §5. The timeline's strip is keyed by the moments it
//! covers, the way `ThumbKey(asset, ms)` is (`MediaStore.swift:291`), and the media panel's poster
//! is the frame a tenth of the way in rather than the first one (`MediaStore.swift:393-408`): a
//! clip that fades up from black has nothing to show at zero.

use std::collections::{HashMap, VecDeque};
use std::path::Path;

use cpui::Bitmap;

use crate::engine::frame::{self, Rgba};
use crate::model::{MediaAsset, MediaKind, Seconds, Uuid};

/// How many decoded pictures are kept before the oldest is dropped. A 72 × 40 thumbnail is 11 KB of
/// pixels and a twelve-cell strip of the same size is 138 KB, so the worst case here is a few
/// megabytes, which is less than one 4K frame.
const CAPACITY: usize = 256;

/// The unit of time the cache tells apart: a microsecond. Callers compute their ranges from
/// playback maths, and two ranges a nanosecond apart are the same picture as far as anyone can see.
const MICROS: f64 = 1_000_000.0;

/// How far inside the asset's length a range stops, so that the frame at the very end still exists:
/// `ffmpeg -frames:v 1` at exactly the last timestamp writes no picture at all.
const LAST: Seconds = 0.001;

/// Which of the two pictures a key names. The timeline's strip and the media panel's poster are
/// decoded differently, so they never share an entry even if their ranges happen to coincide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Thumb,
    Strip,
}

/// What one cached picture is filed under: the asset, the size asked for, the source range, how
/// many cells the range was cut into, and which of the two kinds it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    asset: Uuid,
    width: u32,
    height: u32,
    /// The start of the range, in whole microseconds, so the key can be compared and hashed.
    start_us: i64,
    /// The length of the range, in whole microseconds. Zero for a poster.
    span_us: i64,
    /// How many cells the range was cut into; one for a poster.
    frames: usize,
    kind: Kind,
}

/// Something kept: one picture, or a strip of cells that may have holes in it.
enum Piece {
    Thumb(Bitmap),
    /// `None` where ffmpeg could not produce that cell.
    Strip(Vec<Option<Bitmap>>),
}

impl Piece {
    /// How many decoded pictures this holds, which is what the bound counts.
    fn pictures(&self) -> usize {
        match self {
            Piece::Thumb(_) => 1,
            Piece::Strip(cells) => cells.iter().filter(|cell| cell.is_some()).count(),
        }
    }
}

/// The pictures drawn so far, in arrival order, with the least recently asked for dropped first.
pub struct StripCache {
    pieces: HashMap<Key, Piece>,
    /// The keys, least recently used at the front.
    order: VecDeque<Key>,
    /// The sum of `Piece::pictures`, kept as entries come and go so the bound is checked in O(1).
    pictures: usize,
}

impl StripCache {
    pub fn new() -> StripCache {
        StripCache {
            pieces: HashMap::new(),
            order: VecDeque::new(),
            pictures: 0,
        }
    }

    /// The media panel's picture of `asset`, at the size asked for.
    ///
    /// `None` when there is nothing to show: an audio file, a size of zero, or a file ffmpeg
    /// cannot read. Failures are not kept, so a file that appears later is picked up on the next
    /// redraw.
    pub fn thumb(&mut self, asset: &MediaAsset, w: u32, h: u32) -> Option<Bitmap> {
        if w == 0 || h == 0 || asset.kind == MediaKind::Audio {
            return None;
        }
        let at = poster_time(asset);
        let key = thumb_key(asset, w, h);
        if let Some(Piece::Thumb(kept)) = self.get(&key) {
            return Some(kept.clone());
        }
        let bitmap = decode(asset, at, w, h)?;
        self.remember(key, Piece::Thumb(bitmap.clone()));
        Some(bitmap)
    }

    /// The timeline's strip of the source range `[source_start, source_start + source_span)`, cut
    /// into `frames` cells of `w` × `h`.
    ///
    /// Cell `i` shows the frame at the start of that cell, so the first cell is the clip's first
    /// frame. A cell ffmpeg cannot fill is `None` rather than a panic or a dropped entry: a file
    /// being written, one that has moved, or a moment past the end leaves a hole, and the timeline
    /// draws what it has. A strip with nothing in it at all is not kept, so the next redraw tries
    /// again.
    pub fn strip(
        &mut self,
        asset: &MediaAsset,
        source_start: Seconds,
        source_span: Seconds,
        frames: usize,
        w: u32,
        h: u32,
    ) -> Vec<Option<Bitmap>> {
        if frames == 0 {
            return Vec::new();
        }
        if w == 0 || h == 0 || asset.kind == MediaKind::Audio {
            return vec![None; frames];
        }
        let key = strip_key(asset, source_start, source_span, frames, w, h);
        if let Some(Piece::Strip(kept)) = self.get(&key) {
            return kept.clone();
        }
        let (start, span) = window(asset, source_start, source_span);
        let cells = decode_strip(asset, start, span, frames, w, h);
        if cells.iter().any(Option::is_some) {
            self.remember(key, Piece::Strip(cells.clone()));
        }
        cells
    }

    /// The number of entries kept, which is not the number of pictures: a strip is one entry.
    pub fn len(&self) -> usize {
        self.pieces.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// The number of decoded pictures kept, which is what the bound limits.
    pub fn pictures(&self) -> usize {
        self.pictures
    }

    /// The entry under `key`, marked as the most recently used.
    fn get(&mut self, key: &Key) -> Option<&Piece> {
        if !self.pieces.contains_key(key) {
            return None;
        }
        self.touch(key);
        self.pieces.get(key)
    }

    /// Moves `key` to the young end of the queue.
    fn touch(&mut self, key: &Key) {
        if let Some(at) = self.order.iter().position(|queued| queued == key) {
            self.order.remove(at);
        }
        self.order.push_back(*key);
    }

    /// Files `piece` under `key` and drops the least recently used pictures until the cache is back
    /// inside its bound.
    fn remember(&mut self, key: Key, piece: Piece) {
        let counted = piece.pictures();
        if counted == 0 {
            return;
        }
        // One picture that is bigger than the whole cache would evict everything and still not fit,
        // so it is drawn from now on and not kept.
        if counted > CAPACITY {
            return;
        }
        if let Some(gone) = self.pieces.remove(&key) {
            self.pictures -= gone.pictures();
        }
        self.pictures += counted;
        self.pieces.insert(key, piece);
        self.touch(&key);
        while self.pictures > CAPACITY {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(gone) = self.pieces.remove(&oldest) {
                self.pictures -= gone.pictures();
            }
        }
    }

    /// Whether an entry is held, for the tests.
    #[cfg(test)]
    fn holds(&self, key: &Key) -> bool {
        self.pieces.contains_key(key)
    }
}

impl Default for StripCache {
    fn default() -> StripCache {
        StripCache::new()
    }
}

/// How many cells a strip of a clip `duration` seconds long wants, as the macOS app asks for them:
/// four a second, no fewer than 24 and no more than 120 (`docs/spec-engine.md` §5,
/// `ScrubStrips.swift:28`). A caller that knows its cell width well enough can pass its own count
/// to [`StripCache::strip`] instead.
pub fn strip_frames(duration: Seconds) -> usize {
    let wanted = sane(duration) * 4.0;
    (wanted.round() as usize).clamp(24, 120)
}

/// The moment the media panel's poster is taken from: a tenth of the way in, or one second, which
/// ever comes first (`docs/spec-engine.md` §5, `MediaStore.swift:393-408`).
fn poster_time(asset: &MediaAsset) -> Seconds {
    // Divided rather than multiplied by 0.1, so three seconds gives exactly 0.3 and not the
    // 0.30000000000000004 that the nearest double for a tenth makes of it.
    (sane(asset.duration) / 10.0).min(1.0).max(0.0)
}

/// The key the media panel's picture is filed under.
fn thumb_key(asset: &MediaAsset, w: u32, h: u32) -> Key {
    Key {
        asset: asset.id,
        width: w,
        height: h,
        start_us: micros(poster_time(asset)),
        span_us: 0,
        frames: 1,
        kind: Kind::Thumb,
    }
}

/// The key a strip is filed under. It is built from the range the strip actually covers, after
/// clamping, so asking for "the first ten seconds" of a three-second clip and asking for "the whole
/// clip" are one entry rather than two.
fn strip_key(
    asset: &MediaAsset,
    source_start: Seconds,
    source_span: Seconds,
    frames: usize,
    w: u32,
    h: u32,
) -> Key {
    let (start, span) = window(asset, source_start, source_span);
    Key {
        asset: asset.id,
        width: w,
        height: h,
        start_us: micros(start),
        span_us: micros(span),
        frames,
        kind: Kind::Strip,
    }
}

/// The part of the asset a strip may read: never before zero, and never past the end, since asking
/// ffmpeg for a moment the file does not have is slow and gives nothing back.
///
/// A file with no length — a still, or one whose duration ffprobe could not read — is one moment,
/// at zero.
fn window(asset: &MediaAsset, start: Seconds, span: Seconds) -> (Seconds, Seconds) {
    let length = sane(asset.duration);
    if length <= 0.0 {
        return (0.0, 0.0);
    }
    let start = sane(start).max(0.0);
    let end = (start + sane(span).max(0.0)).min(length - LAST);
    let start = start.min(end).max(0.0);
    (start, (end - start).max(0.0))
}

/// `value`, unless it is `NaN` or an infinity, in which case zero: a range that came out of a
/// division must not be able to poison a key or a timestamp.
fn sane(value: f64) -> f64 {
    if value.is_finite() { value } else { 0.0 }
}

/// `time` in whole microseconds, the unit the cache compares times in.
fn micros(time: Seconds) -> i64 {
    (sane(time) * MICROS).round() as i64
}

/// One small picture of `asset` at `at` seconds, or `None` if ffmpeg could not give one.
fn decode(asset: &MediaAsset, at: Seconds, w: u32, h: u32) -> Option<Bitmap> {
    let rgba = frame::frame_at(Path::new(asset.url()), at, w, h).ok()?;
    to_bitmap(rgba)
}

/// The decoded pixels as a bitmap, which `cpui` refuses when the byte count is not the size's.
fn to_bitmap(rgba: Rgba) -> Option<Bitmap> {
    Bitmap::from_rgba(rgba.width, rgba.height, rgba.pixels)
}

/// The strip's cells, decoding each moment in turn.
fn decode_strip(
    asset: &MediaAsset,
    start: Seconds,
    span: Seconds,
    frames: usize,
    w: u32,
    h: u32,
) -> Vec<Option<Bitmap>> {
    if frames == 0 {
        return Vec::new();
    }
    let moments: Vec<Seconds> = (0..frames)
        .map(|cell| start + span * cell as f64 / frames as f64)
        .collect();
    // A still, or a range with no length, is the same picture in every cell: decode it once and
    // hand out clones, which all point at the one buffer.
    let one_moment = moments
        .iter()
        .all(|moment| (moment - moments[0]).abs() < 1e-9);
    if one_moment {
        let picture = decode(asset, moments[0], w, h);
        return (0..frames).map(|_| picture.clone()).collect();
    }
    moments
        .into_iter()
        .map(|moment| decode(asset, moment, w, h))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An asset pointing wherever the test likes: nothing here reads the file except the two tests
    /// that ask for real pictures, and those skip themselves when there is no media to read.
    fn fake(id: Uuid, path: &str, duration: Seconds) -> MediaAsset {
        MediaAsset {
            id,
            path: path.to_owned(),
            relative_path: None,
            playable_path: None,
            name: "clip".to_owned(),
            kind: MediaKind::Video,
            duration,
            width: 640,
            height: 360,
            fps: 30.0,
            has_audio: true,
            bookmark: None,
        }
    }

    /// A distinct id from a number, so a test can make 300 assets.
    fn numbered(n: usize) -> Uuid {
        let mut bytes = [0_u8; 16];
        bytes[0] = (n & 0xFF) as u8;
        bytes[1] = (n >> 8) as u8;
        Uuid::from_bytes(bytes)
    }

    fn one_pixel() -> Bitmap {
        Bitmap::from_rgba(1, 1, vec![9, 9, 9, 255]).expect("one pixel")
    }

    /// The sample the milestone uses, when this machine has it.
    fn real_asset() -> Option<MediaAsset> {
        let path = std::env::var("EDITROOM_TEST_MEDIA")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| {
                std::path::PathBuf::from(r"D:\剪辑软件\_build\media\probe-test.mp4")
            });
        if !path.exists() {
            return None;
        }
        crate::engine::probe::probe(&path).ok().map(|info| info.to_asset())
    }

    #[test]
    fn the_key_tells_the_size_time_and_cell_count_apart() {
        let asset = fake(numbered(1), r"D:\nowhere\a.mp4", 3.0);
        let key = strip_key(&asset, 0.0, 2.0, 4, 72, 40);
        assert_eq!(key, strip_key(&asset, 0.0, 2.0, 4, 72, 40));
        // Another cell count, range, size, asset or kind is another picture.
        assert_ne!(key, strip_key(&asset, 0.0, 2.0, 5, 72, 40));
        assert_ne!(key, strip_key(&asset, 0.5, 1.5, 4, 72, 40));
        assert_ne!(key, strip_key(&asset, 0.0, 2.0, 4, 80, 40));
        assert_ne!(key, strip_key(&asset, 0.0, 2.0, 4, 72, 41));
        let other = fake(numbered(2), r"D:\nowhere\b.mp4", 3.0);
        assert_ne!(key, strip_key(&other, 0.0, 2.0, 4, 72, 40));
        assert_ne!(key, thumb_key(&asset, 72, 40));
    }

    #[test]
    fn the_key_comes_from_the_clamped_range() {
        let asset = fake(numbered(3), r"D:\nowhere\c.mp4", 3.0);
        // Asking for more than the clip has is the same picture as asking for exactly what it has,
        // so the two share an entry instead of decoding twice.
        let asked = strip_key(&asset, -2.0, 99.0, 6, 64, 36);
        assert_eq!(asked, strip_key(&asset, 0.0, 2.999, 6, 64, 36));
        assert_eq!(asked.start_us, 0);
        assert_eq!(asked.span_us, 2_999_000);
        // A still has one moment, wherever it is asked for.
        let still = fake(numbered(4), r"D:\nowhere\d.png", 0.0);
        assert_eq!(
            strip_key(&still, 4.0, 2.0, 3, 64, 36),
            strip_key(&still, 0.0, 0.0, 3, 64, 36)
        );
    }

    #[test]
    fn a_hit_hands_back_the_same_picture_and_counts_once() {
        let asset = fake(numbered(5), r"D:\nowhere\e.mp4", 3.0);
        let key = thumb_key(&asset, 8, 8);
        let mut cache = StripCache::new();
        assert!(cache.get(&key).is_none());
        cache.remember(key, Piece::Thumb(one_pixel()));
        assert_eq!(cache.pictures(), 1);
        assert_eq!(cache.len(), 1);
        match cache.get(&key) {
            Some(Piece::Thumb(hit)) => assert_eq!(hit.size(), (1, 1)),
            _ => panic!("the picture should be there"),
        }
        // Asking again is not a second picture.
        cache.remember(key, Piece::Thumb(one_pixel()));
        assert_eq!(cache.pictures(), 1);
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn a_strip_counts_as_many_pictures_as_it_has_cells() {
        let asset = fake(numbered(6), r"D:\nowhere\f.mp4", 3.0);
        let mut cache = StripCache::new();
        cache.remember(
            strip_key(&asset, 0.0, 3.0, 4, 8, 8),
            Piece::Strip(vec![Some(one_pixel()), None, Some(one_pixel()), None]),
        );
        assert_eq!(cache.pictures(), 2);
        assert_eq!(cache.len(), 1);
        // A strip of nothing but holes is not worth keeping, and is not counted.
        cache.remember(
            strip_key(&asset, 1.0, 1.0, 2, 8, 8),
            Piece::Strip(vec![None, None]),
        );
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn the_bound_drops_the_least_recently_asked_for() {
        let mut cache = StripCache::new();
        let asset = |n: usize| fake(numbered(n), r"D:\nowhere\g.mp4", 3.0);
        for n in 0..CAPACITY {
            let key = thumb_key(&asset(n), 8, 8);
            cache.remember(key, Piece::Thumb(one_pixel()));
        }
        assert_eq!(cache.pictures(), CAPACITY);
        let oldest = thumb_key(&asset(0), 8, 8);
        let second = thumb_key(&asset(1), 8, 8);
        assert!(cache.holds(&oldest));
        // Using the oldest makes it the newest, so the bound takes the second instead.
        assert!(cache.get(&oldest).is_some());
        let overflow = thumb_key(&asset(CAPACITY), 8, 8);
        cache.remember(overflow, Piece::Thumb(one_pixel()));
        assert_eq!(cache.pictures(), CAPACITY);
        assert!(cache.holds(&oldest));
        assert!(!cache.holds(&second));
        assert!(cache.holds(&overflow));
    }

    #[test]
    fn a_strip_too_big_for_the_cache_is_still_drawn() {
        let asset = fake(numbered(7), r"D:\nowhere\h.mp4", 3.0);
        let mut cache = StripCache::new();
        cache.remember(
            strip_key(&asset, 0.0, 3.0, CAPACITY + 1, 8, 8),
            Piece::Strip(vec![Some(one_pixel()); CAPACITY + 1]),
        );
        // Kept or not, nothing was thrown out to make room for it.
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.pictures(), 0);
    }

    #[test]
    fn a_missing_file_leaves_holes_and_does_not_panic() {
        let asset = fake(numbered(8), r"D:\nowhere\gone.mp4", 3.0);
        let mut cache = StripCache::new();
        let cells = cache.strip(&asset, 0.0, 3.0, 3, 32, 18);
        assert_eq!(cells.len(), 3);
        assert!(cells.iter().all(Option::is_none));
        // Nothing to keep, so the next redraw tries the file again.
        assert_eq!(cache.len(), 0);
        assert!(cache.thumb(&asset, 32, 18).is_none());
        assert_eq!(cache.len(), 0);
    }

    #[test]
    fn an_audio_file_and_a_zero_size_have_no_pictures() {
        let mut asset = fake(numbered(9), r"D:\nowhere\song.wav", 12.0);
        asset.kind = MediaKind::Audio;
        let mut cache = StripCache::new();
        assert!(cache.thumb(&asset, 72, 40).is_none());
        assert!(cache.strip(&asset, 0.0, 12.0, 4, 72, 40).iter().all(Option::is_none));
        // A size of zero is a caller's mistake, not a decode: no picture, no entry.
        let video = fake(numbered(10), r"D:\nowhere\i.mp4", 3.0);
        assert!(cache.thumb(&video, 0, 40).is_none());
        assert!(cache.strip(&video, 0.0, 3.0, 3, 0, 0).iter().all(Option::is_none));
        assert!(cache.strip(&video, 0.0, 3.0, 0, 72, 40).is_empty());
        assert!(cache.is_empty());
    }

    #[test]
    fn a_strip_is_as_long_as_the_clip_is() {
        assert_eq!(strip_frames(0.0), 24);
        assert_eq!(strip_frames(1.0), 24);
        assert_eq!(strip_frames(3.0), 24);
        assert_eq!(strip_frames(12.0), 48);
        assert_eq!(strip_frames(600.0), 120);
        // Nonsense lengths are the shortest strip, never a panic.
        assert_eq!(strip_frames(f64::NAN), 24);
        assert_eq!(strip_frames(-5.0), 24);
        assert_eq!(strip_frames(f64::INFINITY), 24);
    }

    #[test]
    fn the_poster_is_a_tenth_of_the_way_in() {
        assert_eq!(poster_time(&fake(numbered(11), "a", 3.0)), 0.3);
        assert_eq!(poster_time(&fake(numbered(12), "a", 60.0)), 1.0);
        assert_eq!(poster_time(&fake(numbered(13), "a", 0.0)), 0.0);
        assert_eq!(poster_time(&fake(numbered(14), "a", f64::NAN)), 0.0);
    }

    #[test]
    fn a_real_file_gives_a_poster_and_a_strip() {
        let Some(asset) = real_asset() else {
            return;
        };
        let mut cache = StripCache::new();

        let poster = cache.thumb(&asset, 72, 40).expect("a poster");
        assert!(poster.size().0 <= 72 && poster.size().1 <= 40);
        // The poster is filed under the key the cache documents, so the next redraw is free.
        assert!(cache.holds(&thumb_key(&asset, 72, 40)));
        let pictures = cache.pictures();

        let started = std::time::Instant::now();
        let cells = cache.strip(&asset, 0.0, asset.duration, 3, 72, 40);
        let cold = started.elapsed();
        assert_eq!(cells.len(), 3);
        assert!(cells.iter().all(|cell| cell.is_some()), "a whole range has no holes");
        assert_eq!(cache.pictures(), pictures + 3);
        // The same range again is a hit: same pixels, no second entry, and no second ffmpeg.
        let started = std::time::Instant::now();
        let again = cache.strip(&asset, 0.0, asset.duration, 3, 72, 40);
        let hit = started.elapsed();
        assert_eq!(again, cells);
        assert_eq!(cache.pictures(), pictures + 3);
        println!(
            "strip of 3 cells, {:.0} ms cold and {:.3} ms from the cache",
            cold.as_secs_f64() * 1000.0,
            hit.as_secs_f64() * 1000.0
        );
    }
}
