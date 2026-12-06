//! Visual SceneTags analyzer & sidecar cache (`EN-061` / `UI-051`).
//!
//! Analyzes representative poster frames of imported videos and photos using deterministic
//! pixel/color/luminance/skin-tone/sky/foliage/motion statistics (pure safe Rust, zero ML
//! runtime required) and caches bilingual tags in `<media>.tags.json` so users and MCP agents
//! can search footage by visual scene qualities ("outdoor", "night", "person", "nature", "warm",
//! "户外", "夜景", "人物", "自然", "暖色", etc.).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SceneTagCache {
    pub tags: Vec<String>,
}

pub fn cache_path(media: &Path) -> PathBuf {
    let mut name = media.file_name().unwrap_or_default().to_os_string();
    name.push(".tags.json");
    media.with_file_name(name)
}

pub fn load_cached(media: &Path) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(cache_path(media)).ok()?;
    let parsed: SceneTagCache = serde_json::from_str(&text).ok()?;
    (!parsed.tags.is_empty()).then_some(parsed.tags)
}

pub fn save_cached(media: &Path, tags: &[String]) {
    let payload = SceneTagCache {
        tags: tags.to_vec(),
    };
    if let Ok(json) = serde_json::to_string(&payload) {
        let _ = std::fs::write(cache_path(media), json);
    }
}

/// Analyzes visual frames of `media` (video or image) and returns bilingual visual scene tags.
pub fn analyze(media: &Path, duration: f64, width: i64, height: i64, is_image: bool) -> Vec<String> {
    if let Some(cached) = load_cached(media) {
        return cached;
    }
    let mut tags: Vec<String> = Vec::new();
    let mut push = |en: &str, zh: &str| {
        if !tags.iter().any(|t| t == en) {
            tags.push(en.to_owned());
        }
        if !tags.iter().any(|t| t == zh) {
            tags.push(zh.to_owned());
        }
    };

    if width > 0 && height > 0 {
        if height > width {
            push("vertical", "竖屏");
        } else if (width - height).abs() <= width / 10 {
            push("square", "方形");
        } else {
            push("landscape", "横屏");
        }
    }

    if !media.exists() {
        return tags;
    }

    let sample_times: Vec<f64> = if is_image || duration < 0.5 {
        vec![0.0]
    } else {
        vec![duration * 0.2, duration * 0.5, duration * 0.8]
    };

    let mut frames = Vec::new();
    for t in sample_times {
        if let Ok(rgba) = crate::engine::frame_at(media, t, 96, 54) {
            if !rgba.pixels.is_empty() && rgba.width > 0 && rgba.height > 0 {
                frames.push(rgba);
            }
        }
    }
    if frames.is_empty() {
        return tags;
    }

    let mut luma_sum = 0.0_f64;
    let mut sat_sum = 0.0_f64;
    let mut warm_sum = 0.0_f64;
    let mut sky_hits = 0usize;
    let mut sky_total = 0usize;
    let mut green_hits = 0usize;
    let mut skin_hits = 0usize;
    let mut center_total = 0usize;
    let mut dark_hits = 0usize;
    let mut bright_hits = 0usize;
    let mut total_px = 0usize;

    for frame in &frames {
        let w = frame.width as usize;
        let h = frame.height as usize;
        for y in 0..h {
            for x in 0..w {
                let idx = (y * w + x) * 4;
                if idx + 2 >= frame.pixels.len() {
                    continue;
                }
                let r = f64::from(frame.pixels[idx]) / 255.0;
                let g = f64::from(frame.pixels[idx + 1]) / 255.0;
                let b = f64::from(frame.pixels[idx + 2]) / 255.0;
                let maxc = r.max(g).max(b);
                let minc = r.min(g).min(b);
                let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                let sat = if maxc > 1e-4 { (maxc - minc) / maxc } else { 0.0 };

                luma_sum += luma;
                sat_sum += sat;
                warm_sum += r - b;
                total_px += 1;
                if luma < 0.22 {
                    dark_hits += 1;
                } else if luma > 0.78 {
                    bright_hits += 1;
                }
                // Upper third sky-blue check.
                if y < h / 3 {
                    sky_total += 1;
                    if b > r + 0.08 && b > 0.42 && luma > 0.35 {
                        sky_hits += 1;
                    }
                }
                // Foliage / nature green check.
                if g > r + 0.05 && g > b + 0.05 && sat > 0.18 && luma > 0.15 {
                    green_hits += 1;
                }
                // Center region warm skin-tone heuristic (`person`).
                if x >= w / 5 && x <= w * 4 / 5 && y >= h / 6 && y <= h * 5 / 6 {
                    center_total += 1;
                    let r8 = frame.pixels[idx];
                    let g8 = frame.pixels[idx + 1];
                    let b8 = frame.pixels[idx + 2];
                    if r8 > 95
                        && g8 > 40
                        && b8 > 20
                        && r8 > g8
                        && r8 > b8
                        && (r8 - g8) > 12
                        && (maxc - minc) > 0.06
                    {
                        skin_hits += 1;
                    }
                }
            }
        }
    }

    if total_px > 0 {
        let n = total_px as f64;
        let avg_luma = luma_sum / n;
        let avg_sat = sat_sum / n;
        let avg_warm = warm_sum / n;
        let sky_ratio = if sky_total > 0 { sky_hits as f64 / sky_total as f64 } else { 0.0 };
        let green_ratio = green_hits as f64 / n;
        let skin_ratio = if center_total > 0 { skin_hits as f64 / center_total as f64 } else { 0.0 };
        let dark_ratio = dark_hits as f64 / n;
        let bright_ratio = bright_hits as f64 / n;

        if avg_luma < 0.28 || dark_ratio > 0.55 {
            push("night", "夜景");
            push("dark", "暗调");
        } else if avg_luma > 0.62 || bright_ratio > 0.45 {
            push("bright", "明亮");
        }
        if avg_sat < 0.10 {
            push("bw", "黑白");
        } else if avg_sat > 0.42 {
            push("vibrant", "鲜艳");
        }
        if avg_warm > 0.09 {
            push("warm", "暖色");
            if avg_luma > 0.35 && avg_luma < 0.65 {
                push("golden", "日落");
            }
        } else if avg_warm < -0.07 {
            push("cool", "冷色");
        }
        if sky_ratio > 0.28 {
            push("sky", "天空");
            push("outdoor", "户外");
        }
        if green_ratio > 0.14 {
            push("nature", "自然");
            push("outdoor", "户外");
        }
        if skin_ratio > 0.14 {
            push("person", "人物");
        }
        if avg_luma > 0.30 && sky_ratio < 0.12 && green_ratio < 0.08 {
            push("indoor", "室内");
        }
    }

    // Inter-frame motion heuristic (video only).
    if frames.len() >= 2 && frames[0].pixels.len() == frames[1].pixels.len() {
        let diff_sum: f64 = frames[0]
            .pixels
            .iter()
            .zip(frames[1].pixels.iter())
            .step_by(4)
            .map(|(&a, &b)| (f64::from(a) - f64::from(b)).abs() / 255.0)
            .sum();
        let mean_diff = diff_sum / (frames[0].pixels.len() / 4).max(1) as f64;
        if mean_diff > 0.16 {
            push("action", "动感");
        } else {
            push("still", "静态");
        }
    }

    save_cached(media, &tags);
    tags
}
