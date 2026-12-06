//! Lightweight pure-Rust BPM & Beat Grid detector (`MG-054`).
//!
//! Computes positive onset flux over decoded audio peak envelopes, uses autocorrelation across
//! `70..=170 BPM` to pick the dominant tempo, and phase-aligns beat timestamps so both the
//! timeline ruler Beat Grid and `magic::auto_edit` can cut cleanly on musical bars.

use std::path::Path;

/// Detected musical tempo and beat timestamps (seconds from clip start).
#[derive(Debug, Clone)]
pub struct BeatGrid {
    pub bpm: f64,
    pub beats: Vec<f64>,
}

/// Detects a steady beat grid from a normalized `0.0..=1.0` waveform peak slice covering `duration` seconds.
pub fn detect_from_peaks(peaks: &[f32], duration: f64) -> Option<BeatGrid> {
    if peaks.len() < 32 || duration < 2.0 {
        return None;
    }
    let dt = duration / peaks.len() as f64;
    if dt <= 0.0 || dt > 0.15 {
        return None;
    }
    // Positive onset flux (half-wave rectified first difference).
    let mut flux = Vec::with_capacity(peaks.len());
    flux.push(0.0_f64);
    for i in 1..peaks.len() {
        let diff = f64::from(peaks[i] - peaks[i - 1]).max(0.0);
        flux.push(diff);
    }
    let energy: f64 = flux.iter().sum();
    if energy < 1e-3 {
        return None;
    }

    // Autocorrelation over candidate tempos 72..=168 BPM (step 1 BPM).
    let mut best_bpm = 120.0_f64;
    let mut best_score = -1.0_f64;
    for bpm_i in 72..=168 {
        let bpm = f64::from(bpm_i);
        let period_bins = (60.0 / bpm / dt).round() as usize;
        if period_bins == 0 || period_bins * 2 >= flux.len() {
            continue;
        }
        let mut score = 0.0_f64;
        for i in 0..(flux.len() - period_bins) {
            score += flux[i] * flux[i + period_bins];
        }
        // Slight musical prior favoring 90..140 BPM so half/double-time ties resolve naturally.
        let prior = 1.0 - ((bpm - 118.0) / 140.0).powi(2) * 0.15;
        let weighted = score * prior;
        if weighted > best_score {
            best_score = weighted;
            best_bpm = bpm;
        }
    }

    // Phase alignment: search first beat offset within [0, beat_period).
    let period = 60.0 / best_bpm;
    let period_bins = (period / dt).round().max(1.0) as usize;
    let mut best_phase_bin = 0usize;
    let mut best_phase_score = -1.0_f64;
    for phase in 0..period_bins.min(flux.len()) {
        let mut s = 0.0_f64;
        let mut idx = phase;
        while idx < flux.len() {
            s += flux[idx];
            idx += period_bins;
        }
        if s > best_phase_score {
            best_phase_score = s;
            best_phase_bin = phase;
        }
    }

    let offset = best_phase_bin as f64 * dt;
    let mut beats = Vec::new();
    let mut t = offset;
    while t <= duration + 1e-4 {
        beats.push(t);
        t += period;
    }
    Some(BeatGrid {
        bpm: best_bpm,
        beats,
    })
}

/// Decodes a 20 Hz peak envelope directly from `path` via FFmpeg and detects its beat grid.
pub fn detect_from_file(path: &Path, duration: f64) -> Option<BeatGrid> {
    if !path.exists() || duration < 2.0 {
        return None;
    }
    let span = duration.min(90.0);
    let buckets = ((span * 20.0).round() as usize).clamp(64, 1800);
    let peaks = crate::engine::waveform(path, buckets, 0.0, span);
    detect_from_peaks(&peaks, span)
}
