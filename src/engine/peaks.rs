//! Waveform peaks: one 0…1 number per bucket of a clip's source, kept so the timeline can draw the
//! same shape on every redraw without asking ffmpeg again.
//!
//! A peak costs one ffmpeg run over the audio — cheap next to a video decode, and still far too
//! expensive to do inside a redraw, which happens every time the playhead moves. The peaks are four
//! bytes each and a clip's strip is a few hundred of them, so the whole cache is a rounding error
//! next to the pictures [`super::strip`] keeps.
//!
//! The bucket count is the caller's: the macOS app asks for 200 a second (`docs/spec-engine.md` §4,
//! `MediaStore.swift:715`), which is one every 5 ms, and that is what the timeline wants from us.

use std::collections::{HashMap, VecDeque};
use std::path::Path;

use crate::engine::frame;
use crate::model::{MediaAsset, Seconds, Uuid};

/// How many ranges are kept. An entry is `buckets` floats, so 256 of them at 200 buckets is 200 KB.
const CAPACITY: usize = 256;

/// The unit of time the cache tells apart: a microsecond. Two ranges a nanosecond apart are the
/// same waveform as far as anyone can see, and a float cannot be a hash key anyway.
const MICROS: f64 = 1_000_000.0;

/// What one waveform is filed under: the asset, how many buckets, and the source range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    asset: Uuid,
    buckets: usize,
    /// The start of the range, in whole microseconds.
    start_us: i64,
    /// The length of the range, in whole microseconds.
    span_us: i64,
}

/// The peaks drawn so far, with the least recently asked for dropped first.
pub struct PeakCache {
    peaks: HashMap<Key, Vec<f32>>,
    /// The keys, least recently used at the front.
    order: VecDeque<Key>,
}

impl PeakCache {
    pub fn new() -> PeakCache {
        PeakCache {
            peaks: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    /// `buckets` peaks across the whole asset.
    pub fn whole(&mut self, asset: &MediaAsset, buckets: usize) -> Vec<f32> {
        self.slice(asset, 0.0, asset.duration, buckets)
    }

    /// `buckets` peaks across `[source_start, source_start + source_span)` of the source, the way a
    /// trimmed clip needs them: the clip shows the part of the file it uses, not the whole of it.
    ///
    /// The answer is always exactly `buckets` long, so the drawing code never has to work out why
    /// one clip's waveform is shorter than another's. A file with no sound, or one that cannot be
    /// read, gives a flat line.
    pub fn slice(
        &mut self,
        asset: &MediaAsset,
        source_start: Seconds,
        source_span: Seconds,
        buckets: usize,
    ) -> Vec<f32> {
        if buckets == 0 {
            return Vec::new();
        }
        let flat = || vec![0.0; buckets];
        // Nothing to read: an asset the probe found no sound in, a still, an audio-free video.
        if !asset.has_audio {
            return flat();
        }
        let key = key_for(asset, source_start, source_span, buckets);
        if let Some(kept) = self.get(&key) {
            return kept.clone();
        }
        let (start, span) = window(asset, source_start, source_span);
        let peaks = exactly(
            frame::waveform(Path::new(asset.url()), buckets, start, span),
            buckets,
        );
        // A flat line is kept as readily as a loud one. `waveform` has no way to say "no sound
        // track" as against "the file is gone", and a silent clip that spawned ffmpeg on every
        // redraw would be worse than one that never tries again; `forget` is the way back.
        self.remember(key, peaks.clone());
        peaks
    }

    /// Drops everything kept for `asset`, for when the file behind it changed or went away, and
    /// returns how many ranges were dropped.
    pub fn forget(&mut self, asset: Uuid) -> usize {
        let doomed: Vec<Key> = self
            .peaks
            .keys()
            .copied()
            .filter(|key| key.asset == asset)
            .collect();
        for key in &doomed {
            self.peaks.remove(key);
        }
        self.order.retain(|key| key.asset != asset);
        doomed.len()
    }

    /// The number of ranges kept.
    pub fn len(&self) -> usize {
        self.peaks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.peaks.is_empty()
    }

    /// The peaks under `key`, marked as the most recently used.
    fn get(&mut self, key: &Key) -> Option<&Vec<f32>> {
        if !self.peaks.contains_key(key) {
            return None;
        }
        self.touch(key);
        self.peaks.get(key)
    }

    /// Moves `key` to the young end of the queue.
    fn touch(&mut self, key: &Key) {
        if let Some(at) = self.order.iter().position(|queued| queued == key) {
            self.order.remove(at);
        }
        self.order.push_back(*key);
    }

    /// Files `peaks` under `key` and drops the least recently used ranges until the cache is back
    /// inside its bound.
    fn remember(&mut self, key: Key, peaks: Vec<f32>) {
        self.peaks.insert(key, peaks);
        self.touch(&key);
        while self.order.len() > CAPACITY {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.peaks.remove(&oldest);
        }
    }

    /// Whether an entry is held, for the tests.
    #[cfg(test)]
    fn holds(&self, key: &Key) -> bool {
        self.peaks.contains_key(key)
    }
}

impl Default for PeakCache {
    fn default() -> PeakCache {
        PeakCache::new()
    }
}

/// The key a range is filed under, built from the range as actually read, after clamping: asking
/// for "the first ten seconds" of a three-second file and asking for "all of it" are one entry.
fn key_for(asset: &MediaAsset, start: Seconds, span: Seconds, buckets: usize) -> Key {
    let (start, span) = window(asset, start, span);
    Key {
        asset: asset.id,
        buckets,
        start_us: micros(start),
        span_us: micros(span),
    }
}

/// The part of the asset worth reading: never before zero, and never past the end.
///
/// A file with no length — a still, or one whose duration ffprobe could not read — is one moment,
/// at zero.
fn window(asset: &MediaAsset, start: Seconds, span: Seconds) -> (Seconds, Seconds) {
    let length = sane(asset.duration);
    if length <= 0.0 {
        return (0.0, 0.0);
    }
    let start = sane(start).max(0.0);
    let end = (start + sane(span).max(0.0)).min(length);
    let start = start.min(end);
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

/// `buckets` peaks: short answers padded with silence, long ones cut off. `waveform` returns
/// nothing at all when the file has no sound or cannot be read.
fn exactly(mut peaks: Vec<f32>, buckets: usize) -> Vec<f32> {
    peaks.resize(buckets, 0.0);
    peaks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::MediaKind;

    /// An asset pointing wherever the test likes: nothing here reads the file except the tests that
    /// ask for real peaks, and those skip themselves when there is no media to read.
    fn fake(id: Uuid, path: &str, duration: Seconds, has_audio: bool) -> MediaAsset {
        MediaAsset {
            id,
            path: path.to_owned(),
            relative_path: None,
            playable_path: None,
            name: "score".to_owned(),
            kind: MediaKind::Audio,
            duration,
            width: 0,
            height: 0,
            fps: 0.0,
            has_audio,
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
        let info = crate::engine::probe::probe(&path).ok()?;
        info.has_audio.then(|| info.to_asset())
    }

    #[test]
    fn the_key_tells_the_range_and_the_bucket_count_apart() {
        let asset = fake(numbered(1), r"D:\nowhere\a.wav", 10.0, true);
        let key = key_for(&asset, 1.0, 2.0, 200);
        assert_eq!(key, key_for(&asset, 1.0, 2.0, 200));
        assert_ne!(key, key_for(&asset, 1.0, 2.0, 100));
        assert_ne!(key, key_for(&asset, 1.5, 1.5, 200));
        assert_ne!(key, key_for(&asset, 1.0, 2.5, 200));
        let other = fake(numbered(2), r"D:\nowhere\b.wav", 10.0, true);
        assert_ne!(key, key_for(&other, 1.0, 2.0, 200));
    }

    #[test]
    fn the_whole_file_and_the_whole_range_are_one_entry() {
        let asset = fake(numbered(3), r"D:\nowhere\c.wav", 10.0, true);
        // `whole` is `slice` over the asset's length, so a clip that uses all of a file shares the
        // media panel's drawing of it rather than decoding the audio twice.
        assert_eq!(
            key_for(&asset, 0.0, asset.duration, 200),
            key_for(&asset, -3.0, 99.0, 200)
        );
    }

    #[test]
    fn a_range_is_clamped_to_the_file() {
        let asset = fake(numbered(4), r"D:\nowhere\d.wav", 10.0, true);
        assert_eq!(window(&asset, -5.0, 2.0), (0.0, 2.0));
        assert_eq!(window(&asset, 8.0, 5.0), (8.0, 2.0));
        assert_eq!(window(&asset, 20.0, 5.0), (10.0, 0.0));
        assert_eq!(window(&asset, f64::NAN, f64::NAN), (0.0, 0.0));
        assert_eq!(window(&asset, 1.0, -2.0), (1.0, 0.0));
        // A still, or a file whose length could not be read: one moment, at zero.
        let still = fake(numbered(5), r"D:\nowhere\e.png", 0.0, false);
        assert_eq!(window(&still, 4.0, 2.0), (0.0, 0.0));
    }

    #[test]
    fn an_answer_is_always_as_long_as_the_bucket_count() {
        assert_eq!(exactly(Vec::new(), 4), vec![0.0; 4]);
        assert_eq!(exactly(vec![0.5, 0.25], 4), vec![0.5, 0.25, 0.0, 0.0]);
        assert_eq!(exactly(vec![1.0, 1.0, 1.0], 2), vec![1.0, 1.0]);
    }

    #[test]
    fn a_missing_file_gives_a_flat_line_and_does_not_panic() {
        let asset = fake(numbered(6), r"D:\nowhere\gone.wav", 3.0, true);
        let mut cache = PeakCache::new();
        let peaks = cache.slice(&asset, 0.0, 3.0, 32);
        assert_eq!(peaks, vec![0.0; 32]);
        // Kept, so a clip whose file has moved does not spawn ffmpeg on every redraw.
        assert_eq!(cache.len(), 1);
        assert!(cache.holds(&key_for(&asset, 0.0, 3.0, 32)));
        // ... and `forget` is how a re-imported file gets another go.
        assert_eq!(cache.forget(asset.id), 1);
        assert!(cache.is_empty());
        assert_eq!(cache.forget(asset.id), 0);
    }

    #[test]
    fn a_silent_asset_is_not_read_at_all() {
        let asset = fake(numbered(7), r"D:\nowhere\silent.mp4", 3.0, false);
        let mut cache = PeakCache::new();
        assert_eq!(cache.whole(&asset, 8), vec![0.0; 8]);
        assert!(cache.is_empty(), "nothing was read, so nothing was kept");
        // A bucket count of zero is a caller's mistake, not a read.
        let loud = fake(numbered(8), r"D:\nowhere\loud.wav", 3.0, true);
        assert!(cache.whole(&loud, 0).is_empty());
        assert!(cache.is_empty());
    }

    #[test]
    fn the_bound_drops_the_least_recently_asked_for() {
        let mut cache = PeakCache::new();
        let asset = |n: usize| fake(numbered(n), r"D:\nowhere\f.wav", 3.0, true);
        for n in 0..CAPACITY {
            cache.remember(key_for(&asset(n), 0.0, 3.0, 200), vec![0.5; 200]);
        }
        assert_eq!(cache.len(), CAPACITY);
        let oldest = key_for(&asset(0), 0.0, 3.0, 200);
        let second = key_for(&asset(1), 0.0, 3.0, 200);
        // Using the oldest makes it the newest, so the bound takes the second instead.
        assert!(cache.get(&oldest).is_some());
        let overflow = key_for(&asset(CAPACITY), 0.0, 3.0, 200);
        cache.remember(overflow, vec![0.5; 200]);
        assert_eq!(cache.len(), CAPACITY);
        assert!(cache.holds(&oldest));
        assert!(!cache.holds(&second));
        assert!(cache.holds(&overflow));
    }

    #[test]
    fn a_real_file_gives_peaks_and_keeps_them() {
        let Some(asset) = real_asset() else {
            return;
        };
        let mut cache = PeakCache::new();
        let buckets = 200;
        let peaks = cache.whole(&asset, buckets);
        assert_eq!(peaks.len(), buckets);
        assert!(peaks.iter().all(|peak| (0.0..=1.0).contains(peak)));
        assert!(
            peaks.iter().any(|peak| *peak > 0.0),
            "the sample has a soundtrack"
        );
        // The whole file is one entry, filed under the range that was read.
        assert_eq!(cache.len(), 1);
        assert!(cache.holds(&key_for(&asset, 0.0, asset.duration, buckets)));

        // A slice of the same file is a different entry, and as long as it was asked to be.
        let slice = cache.slice(&asset, 1.0, 1.0, 50);
        assert_eq!(slice.len(), 50);
        assert_eq!(cache.len(), 2);

        // Asking again is a hit: the same peaks, and no third entry.
        assert_eq!(cache.whole(&asset, buckets), peaks);
        assert_eq!(cache.slice(&asset, 1.0, 1.0, 50), slice);
        assert_eq!(cache.len(), 2);
    }
}
