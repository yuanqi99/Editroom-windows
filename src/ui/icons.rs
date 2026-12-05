//! Editroom's own line icons, translated from `UI/Theme.swift:304` (`LineIcon`) and its neighbours
//! (`TextFrameIcon`, `SolidIcon`). Each is drawn on a 16-point grid with one 1.3-point round-capped
//! stroke, so a family of icons reads as one hand — the canvas has no stroke primitive, so a path is
//! a list of points and the pen is a short segment between each pair.
//!
//! Icons the app didn't draw itself (the transport's play, step and loop, the magnifier) are here
//! too, drawn the same way rather than borrowed from a font, which would not match.

use cpui::{Color, Painter, Rect};

/// One of Editroom's line icons. The variant names are the system symbols they replace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineIcon {
    /// `cursorarrow`: the arrow tool.
    CursorArrow,
    /// `scissors`: the cut tool.
    Scissors,
    /// `textformat`: a text clip.
    TextFormat,
    /// A solid clip: a filled 16:9 frame.
    Solid,
    /// `square.and.arrow.down`: import.
    Import,
    /// `eye`: a visible track.
    Eye,
    /// `eye.slash`: a hidden track.
    EyeSlash,
    /// `lock`: a locked track.
    Lock,
    /// An open padlock: an unlocked track.
    Unlock,
    /// `repeat`: loop playback.
    Repeat,
    /// `arrow.left.and.right`: close gaps.
    ArrowLeftRight,
    /// `arrow.up.left.and.arrow.down.right`: fit the picture.
    Expand,
    /// `arrow.down.right.and.arrow.up.left`: fill the picture.
    Shrink,
    /// `trash`: delete.
    Trash,
    /// A magnifier: the media search.
    Magnifier,
    /// A 2 × 2 grid: media as tiles.
    Grid,
    /// Rows: media as a list.
    List,
    /// `play.fill`.
    Play,
    /// `pause.fill`.
    Pause,
    /// `backward.end.fill`: to the start.
    ToStart,
    /// `forward.end.fill`: to the end.
    ToEnd,
    /// `backward.frame.fill`: one frame back.
    StepBack,
    /// `forward.frame.fill`: one frame on.
    StepForward,
    /// `arrow.up.left.and.arrow.down.right`: full screen.
    FullScreen,
    /// `plus`: add.
    Plus,
    /// `xmark`: close.
    Close,
}

impl LineIcon {
    /// The stroked paths, in 16 × 16 grid coordinates. A path with one point is a dot.
    fn paths(self) -> &'static [&'static [(f32, f32)]] {
        use LineIcon::*;
        match self {
            CursorArrow => &[&[
                (3.0, 2.0),
                (13.0, 8.2),
                (8.6, 9.1),
                (11.1, 13.5),
                (9.5, 14.4),
                (7.0, 10.0),
                (3.6, 12.0),
                (3.0, 2.0),
            ]],
            Scissors => &[
                // The two rings, as eight points each.
                &[
                    (1.7, 12.0),
                    (2.6, 10.1),
                    (4.6, 9.7),
                    (6.2, 10.9),
                    (6.2, 12.9),
                    (4.6, 14.2),
                    (2.6, 13.8),
                    (1.7, 12.0),
                ],
                &[
                    (9.7, 12.0),
                    (10.6, 10.1),
                    (12.6, 9.7),
                    (14.2, 10.9),
                    (14.2, 12.9),
                    (12.6, 14.2),
                    (10.6, 13.8),
                    (9.7, 12.0),
                ],
                &[(5.6, 10.4), (13.0, 2.0)],
                &[(10.4, 10.4), (3.0, 2.0)],
            ],
            TextFormat => &[
                &[(3.0, 13.5), (7.0, 2.5), (9.0, 2.5), (13.0, 13.5)],
                &[(4.6, 9.5), (11.4, 9.5)],
            ],
            Solid => &[
                // The frame.
                &[
                    (0.7, 2.4),
                    (15.3, 2.4),
                    (15.3, 14.6),
                    (0.7, 14.6),
                    (0.7, 2.4),
                ],
            ],
            Import => &[
                &[(8.0, 1.5), (8.0, 10.0)],
                &[(5.0, 7.0), (8.0, 10.0), (11.0, 7.0)],
                &[(3.0, 9.5), (3.0, 12.5)],
                &[(3.0, 12.5), (4.5, 14.0), (11.5, 14.0), (13.0, 12.5), (13.0, 9.5)],
            ],
            Eye | EyeSlash => {
                if self == Eye {
                    &[
                        &[(1.5, 8.0), (4.3, 4.6), (8.0, 3.2), (11.7, 4.6), (14.5, 8.0)],
                        &[(14.5, 8.0), (11.7, 11.4), (8.0, 12.8), (4.3, 11.4), (1.5, 8.0)],
                        &[
                            (6.0, 9.0),
                            (6.9, 10.4),
                            (8.4, 10.7),
                            (9.6, 9.7),
                            (10.0, 8.2),
                            (9.1, 6.9),
                            (7.6, 6.6),
                            (6.4, 7.5),
                            (6.0, 9.0),
                        ],
                    ]
                } else {
                    &[
                        &[(1.5, 8.0), (4.3, 4.6), (8.0, 3.2), (11.7, 4.6), (14.5, 8.0)],
                        &[(14.5, 8.0), (11.7, 11.4), (8.0, 12.8), (4.3, 11.4), (1.5, 8.0)],
                        &[(2.5, 13.5), (13.5, 2.5)],
                    ]
                }
            }
            Lock | Unlock => {
                if self == Lock {
                    &[
                        // The body.
                        &[
                            (3.4, 7.0),
                            (12.6, 7.0),
                            (12.6, 14.3),
                            (3.4, 14.3),
                            (3.4, 7.0),
                        ],
                        // The shackle.
                        &[(5.2, 7.0), (5.2, 5.0), (6.1, 3.1), (8.0, 2.4), (9.9, 3.1), (10.8, 5.0), (10.8, 7.0)],
                    ]
                } else {
                    &[
                        &[(3.4, 7.0), (12.6, 7.0), (12.6, 14.3), (3.4, 14.3), (3.4, 7.0)],
                        // The shackle swung open to the left.
                        &[(5.2, 7.0), (5.2, 5.0), (6.1, 3.1), (8.0, 2.4), (9.0, 2.7)],
                    ]
                }
            }
            Repeat => &[
                &[(2.0, 7.0), (2.0, 6.0), (4.5, 3.5), (13.0, 3.5)],
                &[(11.0, 1.5), (13.0, 3.5), (11.0, 5.5)],
                &[(14.0, 9.0), (14.0, 10.0), (11.5, 12.5), (3.0, 12.5)],
                &[(5.0, 14.5), (3.0, 12.5), (5.0, 10.5)],
            ],
            ArrowLeftRight => &[
                &[(1.5, 8.0), (14.5, 8.0)],
                &[(4.5, 5.0), (1.5, 8.0), (4.5, 11.0)],
                &[(11.5, 5.0), (14.5, 8.0), (11.5, 11.0)],
            ],
            Expand => &[
                &[(2.0, 6.0), (2.0, 2.0), (6.0, 2.0)],
                &[(2.0, 2.0), (6.5, 6.5)],
                &[(14.0, 10.0), (14.0, 14.0), (10.0, 14.0)],
                &[(14.0, 14.0), (9.5, 9.5)],
            ],
            Shrink => &[
                &[(6.5, 2.5), (6.5, 6.5), (2.5, 6.5)],
                &[(2.0, 2.0), (6.5, 6.5)],
                &[(9.5, 13.5), (9.5, 9.5), (13.5, 9.5)],
                &[(14.0, 14.0), (9.5, 9.5)],
            ],
            Trash => &[
                &[(2.5, 4.5), (13.5, 4.5)],
                &[(6.0, 4.5), (6.0, 3.0), (10.0, 3.0), (10.0, 4.5)],
                &[(4.0, 4.5), (4.7, 13.5), (11.3, 13.5), (12.0, 4.5)],
            ],
            Magnifier => &[
                &[
                    (7.0, 2.0),
                    (9.6, 2.7),
                    (11.3, 4.9),
                    (11.3, 7.6),
                    (9.2, 9.7),
                    (6.5, 9.7),
                    (4.4, 7.6),
                    (4.4, 4.9),
                    (6.1, 2.7),
                    (7.0, 2.0),
                ],
                &[(10.6, 10.6), (14.0, 14.0)],
            ],
            Grid => &[
                &[(2.0, 2.0), (7.0, 2.0), (7.0, 7.0), (2.0, 7.0), (2.0, 2.0)],
                &[(9.0, 2.0), (14.0, 2.0), (14.0, 7.0), (9.0, 7.0), (9.0, 2.0)],
                &[(2.0, 9.0), (7.0, 9.0), (7.0, 14.0), (2.0, 14.0), (2.0, 9.0)],
                &[(9.0, 9.0), (14.0, 9.0), (14.0, 14.0), (9.0, 14.0), (9.0, 9.0)],
            ],
            List => &[
                &[(2.0, 3.0), (14.0, 3.0)],
                &[(2.0, 8.0), (14.0, 8.0)],
                &[(2.0, 13.0), (14.0, 13.0)],
            ],
            Play => &[&[(4.5, 2.5), (13.0, 8.0), (4.5, 13.5), (4.5, 2.5)]],
            Pause => &[&[(5.0, 2.5), (5.0, 13.5)], &[(11.0, 2.5), (11.0, 13.5)]],
            ToStart => &[&[(3.0, 2.5), (3.0, 13.5)], &[(13.0, 2.5), (5.5, 8.0), (13.0, 13.5)]],
            ToEnd => &[&[(13.0, 2.5), (13.0, 13.5)], &[(3.0, 2.5), (10.5, 8.0), (3.0, 13.5)]],
            StepBack => &[&[(11.5, 2.5), (4.0, 8.0), (11.5, 13.5)]],
            StepForward => &[&[(4.5, 2.5), (12.0, 8.0), (4.5, 13.5)]],
            FullScreen => &[
                &[(2.0, 6.0), (2.0, 2.0), (6.0, 2.0)],
                &[(14.0, 6.0), (14.0, 2.0), (10.0, 2.0)],
                &[(2.0, 10.0), (2.0, 14.0), (6.0, 14.0)],
                &[(14.0, 10.0), (14.0, 14.0), (10.0, 14.0)],
            ],
            Plus => &[&[(8.0, 2.5), (8.0, 13.5)], &[(2.5, 8.0), (13.5, 8.0)]],
            Close => &[&[(3.5, 3.5), (12.5, 12.5)], &[(12.5, 3.5), (3.5, 12.5)]],
        }
    }

    /// Whether the icon is filled rather than stroked (`Play`, `Pause`, the transport's triangles).
    fn filled(self) -> bool {
        matches!(self, LineIcon::Play | LineIcon::Pause | LineIcon::StepBack | LineIcon::StepForward)
    }
}

/// Draws `icon` inside `rect` at the app's one stroke weight. `rect` is the icon's box: the 16-point
/// grid is scaled into it.
pub fn draw(p: &mut Painter<'_>, icon: LineIcon, rect: Rect, color: Color) {
    draw_weighted(p, icon, rect, color, 1.3)
}

/// The same, at a chosen stroke weight (the selection edge of a clip uses a heavier pen).
pub fn draw_weighted(p: &mut Painter<'_>, icon: LineIcon, rect: Rect, color: Color, weight: f32) {
    let scale = rect.w.min(rect.h) / 16.0;
    let ox = rect.x + (rect.w - 16.0 * scale) * 0.5;
    let oy = rect.y + (rect.h - 16.0 * scale) * 0.5;
    let at = |(x, y): (f32, f32)| (ox + x * scale, oy + y * scale);

    for path in icon.paths() {
        if path.len() == 1 {
            // A dot: the canvas has no filled circle, so a square of the stroke's width is one.
            let (cx, cy) = at(path[0]);
            p.rect(
                Rect::new(cx - weight * 0.5, cy - weight * 0.5, weight, weight),
                color,
            );
            continue;
        }
        for pair in path.windows(2) {
            let (from, to) = (at(pair[0]), at(pair[1]));
            if icon.filled() {
                // Filled shapes are drawn as a run of vertical bars: the pen is a rectangle wide
                // enough to close the gaps between them.
                fill_segment(p, from, to, weight * 1.6, color);
            } else {
                p.line(from, to, weight.max(0.7), color);
            }
        }
    }
    // A filled triangle needs its inside painted, not just its outline.
    if icon.filled() {
        match icon {
            LineIcon::Play | LineIcon::StepBack | LineIcon::StepForward => {
                fill_triangle(p, icon, rect, color);
            }
            LineIcon::Pause => {}
            _ => {}
        }
    }
}

/// A thick segment, so a filled glyph reads solid at icon sizes.
fn fill_segment(p: &mut Painter<'_>, from: (f32, f32), to: (f32, f32), width: f32, color: Color) {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let len = (dx * dx + dy * dy).sqrt();
    if len < 0.001 {
        return;
    }
    let steps = (len / (width * 0.5).max(0.5)).ceil() as i32;
    for i in 0..=steps {
        let t = i as f32 / steps.max(1) as f32;
        let (x, y) = (from.0 + dx * t, from.1 + dy * t);
        p.rect(Rect::new(x - width * 0.5, y - width * 0.5, width, width), color);
    }
}

/// Play and the step buttons: a solid triangle.
fn fill_triangle(p: &mut Painter<'_>, icon: LineIcon, rect: Rect, color: Color) {
    let scale = rect.w.min(rect.h) / 16.0;
    let ox = rect.x + (rect.w - 16.0 * scale) * 0.5;
    let oy = rect.y + (rect.h - 16.0 * scale) * 0.5;
    let (ax, ay, bx, by, cx, cy) = match icon {
        LineIcon::StepBack => (11.5, 2.5, 4.0, 8.0, 11.5, 13.5),
        _ => {
            if icon == LineIcon::StepForward {
                (4.5, 2.5, 12.0, 8.0, 4.5, 13.5)
            } else {
                (4.5, 2.5, 13.0, 8.0, 4.5, 13.5)
            }
        }
    };
    let (ax, ay) = (ox + ax * scale, oy + ay * scale);
    let (bx, by) = (ox + bx * scale, oy + by * scale);
    let (cx, cy) = (ox + cx * scale, oy + cy * scale);
    // Scan-line fill, one row of pixels at a time.
    let (top, bottom) = (ay.min(by).min(cy), ay.max(by).max(cy));
    let mut y = top;
    while y <= bottom {
        // The two edges crossing this row.
        let mut xs = [f32::NAN; 3];
        let mut n = 0;
        for (p0, p1) in [((ax, ay), (bx, by)), ((bx, by), (cx, cy)), ((cx, cy), (ax, ay))] {
            let ((x0, y0), (x1, y1)) = (p0, p1);
            if (y0 <= y && y1 > y) || (y1 <= y && y0 > y) {
                let t = (y - y0) / (y1 - y0);
                xs[n] = x0 + (x1 - x0) * t;
                n += 1;
                if n == 2 {
                    break;
                }
            }
        }
        if n >= 2 && xs[0].is_finite() && xs[1].is_finite() {
            let left = xs[0].min(xs[1]);
            let right = xs[0].max(xs[1]);
            p.rect(Rect::new(left, y, (right - left).max(0.5), 0.6), color);
        }
        y += 0.6;
    }
}

/// The icon for a text clip: a T inside the same frame as the solid icon, so the two read as a
/// pair. (`Theme.swift:402`, `TextFrameIcon`.)
pub fn draw_text_frame(p: &mut Painter<'_>, rect: Rect, color: Color) {
    let w = 1.3;
    p.rounded(rect, 2.2, color);
    let inner = Rect::new(
        rect.x + w,
        rect.y + w,
        (rect.w - w * 2.0).max(0.0),
        (rect.h - w * 2.0).max(0.0),
    );
    draw_weighted(p, LineIcon::TextFormat, inner, color, 1.2);
}

/// The icon for a solid clip: a 16:9 frame filled with colour. (`Theme.swift:421`, `SolidIcon`.)
pub fn draw_solid_frame(p: &mut Painter<'_>, rect: Rect, color: Color) {
    let w = 1.3;
    p.rounded(rect, 2.2, color);
    let inner = Rect::new(
        rect.x + w + 1.1,
        rect.y + w + 1.1,
        (rect.w - (w + 1.1) * 2.0).max(0.0),
        (rect.h - (w + 1.1) * 2.0).max(0.0),
    );
    p.rounded(inner, 1.0, color);
}
