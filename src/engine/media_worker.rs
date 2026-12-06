//! Asynchronous background worker for timeline filmstrips and audio waveforms.
//!
//! Mirrors Editroom's `MediaStore.swift`: `App::paint` NEVER blocks on `ffmpeg`; it asks
//! [`MediaWorker`] for cached cells/peaks, and misses are queued onto a dedicated worker thread
//! that notifies the UI to repaint as results arrive.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};

use crate::engine::frame::Rgba;
use crate::engine::peaks::PeakCache;
use crate::engine::strip::StripCache;
use crate::model::{MediaAsset, Seconds, Uuid};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct StripKey {
    asset_id: Uuid,
    start_ms: i64,
    span_ms: i64,
    count: usize,
    w: u32,
    h: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct PeakKey {
    asset_id: Uuid,
    start_ms: i64,
    span_ms: i64,
    buckets: usize,
}

enum Job {
    Thumb {
        asset: MediaAsset,
        w: u32,
        h: u32,
    },
    Strip {
        key: StripKey,
        asset: MediaAsset,
        start: Seconds,
        span: Seconds,
    },
    Peaks {
        key: PeakKey,
        asset: MediaAsset,
        start: Seconds,
        span: Seconds,
    },
}

struct SharedState {
    thumbs: HashMap<Uuid, Option<cpui::Bitmap>>,
    strips: HashMap<StripKey, Vec<Option<Rgba>>>,
    peaks: HashMap<PeakKey, Vec<f32>>,
    pending_thumbs: HashSet<Uuid>,
    pending_strips: HashSet<StripKey>,
    pending_peaks: HashSet<PeakKey>,
}

/// Non-blocking cache + background worker for timeline filmstrips and audio waveforms.
pub struct MediaWorker {
    tx: Sender<Job>,
    state: Arc<Mutex<SharedState>>,
    dirty: Arc<AtomicBool>,
    waker: Arc<Mutex<Option<cpui::Waker>>>,
}

impl Default for MediaWorker {
    fn default() -> Self {
        Self::new()
    }
}

impl MediaWorker {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel::<Job>();
        let state = Arc::new(Mutex::new(SharedState {
            thumbs: HashMap::new(),
            strips: HashMap::new(),
            peaks: HashMap::new(),
            pending_thumbs: HashSet::new(),
            pending_strips: HashSet::new(),
            pending_peaks: HashSet::new(),
        }));
        let dirty = Arc::new(AtomicBool::new(false));
        let waker: Arc<Mutex<Option<cpui::Waker>>> = Arc::new(Mutex::new(None));
        let worker_state = state.clone();
        let worker_dirty = dirty.clone();
        let worker_waker = waker.clone();

        std::thread::spawn(move || {
            let mut strip_cache = StripCache::new();
            let mut peak_cache = PeakCache::new();
            while let Ok(job) = rx.recv() {
                match job {
                    Job::Thumb { asset, w, h } => {
                        let bmp = strip_cache.thumb(&asset, w, h).and_then(|rgba| {
                            cpui::Bitmap::from_rgba(rgba.width, rgba.height, rgba.pixels)
                        });
                        if let Ok(mut s) = worker_state.lock() {
                            s.pending_thumbs.remove(&asset.id);
                            s.thumbs.insert(asset.id, bmp);
                        }
                        worker_dirty.store(true, Ordering::Release);
                        if let Ok(g) = worker_waker.lock()
                            && let Some(w) = g.as_ref()
                        {
                            w.wake();
                        }
                    }
                    Job::Strip {
                        key,
                        asset,
                        start,
                        span,
                    } => {
                        let cells =
                            strip_cache.strip(&asset, start, span, key.count, key.w, key.h);
                        if let Ok(mut s) = worker_state.lock() {
                            s.pending_strips.remove(&key);
                            s.strips.insert(key, cells);
                        }
                        worker_dirty.store(true, Ordering::Release);
                        if let Ok(g) = worker_waker.lock()
                            && let Some(w) = g.as_ref()
                        {
                            w.wake();
                        }
                    }
                    Job::Peaks {
                        key,
                        asset,
                        start,
                        span,
                    } => {
                        let vals = peak_cache.slice(&asset, start, span, key.buckets);
                        if let Ok(mut s) = worker_state.lock() {
                            s.pending_peaks.remove(&key);
                            s.peaks.insert(key, vals);
                        }
                        worker_dirty.store(true, Ordering::Release);
                        if let Ok(g) = worker_waker.lock()
                            && let Some(w) = g.as_ref()
                        {
                            w.wake();
                        }
                    }
                }
            }
        });

        Self { tx, state, dirty, waker }
    }

    /// Registers the GUI event-loop waker so finished filmstrips, thumbnails and waveforms
    /// trigger an immediate repaint instead of waiting for the next pointer event.
    pub fn set_waker(&self, waker: cpui::Waker) {
        if let Ok(mut g) = self.waker.lock() {
            *g = Some(waker);
        }
    }

    /// Returns `true` if any background thumb, strip or waveform finished since the last check.
    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    /// Non-blocking poster thumbnail lookup for the Media Library.
    pub fn thumb(&self, asset: &MediaAsset, w: u32, h: u32) -> Option<cpui::Bitmap> {
        if let Ok(mut s) = self.state.lock() {
            if let Some(hit) = s.thumbs.get(&asset.id) {
                return hit.clone();
            }
            if s.pending_thumbs.insert(asset.id) {
                let _ = self.tx.send(Job::Thumb {
                    asset: asset.clone(),
                    w,
                    h,
                });
            }
        }
        None
    }

    /// Non-blocking filmstrip lookup: returns cached frames immediately or queues a background decode.
    pub fn strip(
        &self,
        asset: &MediaAsset,
        start: Seconds,
        span: Seconds,
        count: usize,
        w: u32,
        h: u32,
    ) -> Vec<Option<Rgba>> {
        let key = StripKey {
            asset_id: asset.id,
            start_ms: (start * 100.0).round() as i64,
            span_ms: (span * 100.0).round() as i64,
            count,
            w,
            h,
        };
        if let Ok(mut s) = self.state.lock() {
            if let Some(hit) = s.strips.get(&key) {
                return hit.clone();
            }
            if s.pending_strips.insert(key.clone()) {
                let _ = self.tx.send(Job::Strip {
                    key,
                    asset: asset.clone(),
                    start,
                    span,
                });
            }
        }
        vec![None; count]
    }

    /// Non-blocking waveform peak lookup: returns cached peaks immediately or queues a background decode.
    pub fn peaks(
        &self,
        asset: &MediaAsset,
        start: Seconds,
        span: Seconds,
        buckets: usize,
    ) -> Vec<f32> {
        let key = PeakKey {
            asset_id: asset.id,
            start_ms: (start * 100.0).round() as i64,
            span_ms: (span * 100.0).round() as i64,
            buckets,
        };
        if let Ok(mut s) = self.state.lock() {
            if let Some(hit) = s.peaks.get(&key) {
                return hit.clone();
            }
            if s.pending_peaks.insert(key.clone()) {
                let _ = self.tx.send(Job::Peaks {
                    key,
                    asset: asset.clone(),
                    start,
                    span,
                });
            }
        }
        Vec::new()
    }
}
