use egui::{Color32, IconData, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, pos2, vec2};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Video,
    Archive,
    File,
    Folder,
    Reveal,
    Scan,
    Compress,
    Extract,
    Verify,
    Share,
    Play,
    Remove,
    Settings,
    Watch,
    Pause,
    Stop,
    Done,
    Error,
    Working,
    List,
    Reset,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Product {
    ClipPress,
    UltraPack,
}

type Segment = [Pos2; 2];
const fn edge(x: f32, y: f32, u: f32, v: f32) -> Segment {
    [pos2(x, y), pos2(u, v)]
}

impl Product {
    pub fn accent(self) -> Color32 {
        match self {
            Self::ClipPress => Color32::from_rgb(139, 178, 255),
            Self::UltraPack => Color32::from_rgb(102, 219, 185),
        }
    }

    // One 24-unit mark for the header and the native Windows icon.
    fn mark(self) -> &'static [Segment] {
        const CLIP: &[Segment] = &[
            edge(4., 5., 4., 19.),
            edge(4., 5., 15., 12.),
            edge(15., 12., 4., 19.),
            edge(13., 5., 21., 12.),
            edge(21., 12., 13., 19.),
        ];
        const PACK: &[Segment] = &[
            edge(3., 7., 12., 3.),
            edge(12., 3., 21., 7.),
            edge(21., 7., 12., 11.),
            edge(12., 11., 3., 7.),
            edge(3., 12., 12., 16.),
            edge(12., 16., 21., 12.),
            edge(3., 17., 12., 21.),
            edge(12., 21., 21., 17.),
        ];
        match self {
            Self::ClipPress => CLIP,
            Self::UltraPack => PACK,
        }
    }

    pub fn paint(self, p: &Painter, r: Rect) {
        for line in self.mark() {
            p.line_segment(
                line.map(|pt| r.min + pt.to_vec2() * r.width() / 24.),
                Stroke::new(r.width() / 10., self.accent()),
            );
        }
    }

    pub fn window_icon(self) -> IconData {
        self.rasterize(128)
    }

    pub fn rasterize(self, size: u32) -> IconData {
        let mut rgba = Vec::with_capacity((size * size * 4) as usize);
        let unit = 24.0 / size as f32;
        for y in 0..size {
            for x in 0..size {
                let pt = pos2(x as f32 + 0.5, y as f32 + 0.5) * unit;
                let corner = (pt - pos2(12., 12.)).abs() - vec2(6.5, 6.5);
                let alpha =
                    ((5. + unit / 2. - corner.max(egui::Vec2::ZERO).length()) / unit).clamp(0., 1.);
                let mut dist = f32::MAX;
                for &[a, b] in self.mark() {
                    let ab = b - a;
                    let t = ((pt - a).dot(ab) / ab.length_sq()).clamp(0., 1.);
                    dist = dist.min(pt.distance(a + ab * t));
                }
                let ink = ((1.25 + unit / 2. - dist) / unit).clamp(0., 1.);
                let [r, g, b, _] = super::mix(self.accent(), super::BG_WINDOW, ink).to_array();
                rgba.extend([r, g, b, (alpha * 255.).round() as u8]);
            }
        }
        IconData {
            rgba,
            width: size,
            height: size,
        }
    }
}

impl Icon {
    pub fn paint(self, p: &Painter, center: Pos2, size: f32, color: Color32) {
        let s = size / 24.;
        let pt = |x: f32, y: f32| center + vec2(x - 12., y - 12.) * s;
        let stroke = Stroke::new(s * 2., color);
        let path = |points: &[(i8, i8)]| {
            p.add(Shape::line(
                points
                    .iter()
                    .map(|&(x, y)| pt(x as f32, y as f32))
                    .collect(),
                stroke,
            ));
        };
        let rect = |x, y, w, h| {
            p.rect_stroke(
                Rect::from_min_size(pt(x, y), vec2(w, h) * s),
                2,
                stroke,
                StrokeKind::Middle,
            );
        };
        let circle = |x, y, r: f32| {
            p.circle_stroke(pt(x, y), r * s, stroke);
        };
        match self {
            Self::Video => {
                rect(2., 5., 20., 14.);
                path(&[(10, 9), (15, 12), (10, 15), (10, 9)]);
            }
            Self::Archive => {
                path(&[
                    (3, 7),
                    (12, 2),
                    (21, 7),
                    (21, 17),
                    (12, 22),
                    (3, 17),
                    (3, 7),
                    (12, 12),
                    (21, 7),
                ]);
                path(&[(12, 12), (12, 22)]);
                path(&[(8, 5), (16, 10)]);
            }
            Self::File => {
                path(&[(5, 2), (14, 2), (20, 8), (20, 22), (5, 22), (5, 2)]);
                path(&[(14, 2), (14, 8), (20, 8)]);
            }
            Self::Folder => path(&[
                (2, 6),
                (2, 4),
                (9, 4),
                (12, 7),
                (22, 7),
                (22, 20),
                (2, 20),
                (2, 6),
            ]),
            Self::Reveal => {
                path(&[(11, 5), (4, 5), (4, 20), (19, 20), (19, 13)]);
                path(&[(10, 14), (21, 3), (13, 3)]);
                path(&[(21, 3), (21, 11)]);
            }
            Self::Scan => {
                for (x, y, dx, dy) in [
                    (3, 3, 5, 5),
                    (21, 3, -5, 5),
                    (3, 21, 5, -5),
                    (21, 21, -5, -5),
                ] {
                    path(&[(x + dx, y), (x, y), (x, y + dy)]);
                }
                path(&[(2, 12), (22, 12)]);
            }
            Self::Compress => {
                path(&[(2, 3), (9, 10), (9, 4)]);
                path(&[(9, 10), (3, 10)]);
                path(&[(22, 21), (15, 14), (15, 20)]);
                path(&[(15, 14), (21, 14)]);
            }
            Self::Extract => {
                path(&[(12, 2), (12, 15)]);
                path(&[(6, 9), (12, 15), (18, 9)]);
                path(&[(3, 14), (3, 21), (21, 21), (21, 14)]);
            }
            Self::Verify => {
                path(&[
                    (12, 2),
                    (21, 6),
                    (20, 15),
                    (17, 19),
                    (12, 22),
                    (7, 19),
                    (4, 15),
                    (3, 6),
                    (12, 2),
                ]);
                path(&[(8, 12), (11, 15), (16, 9)]);
            }
            Self::Share => path(&[
                (2, 10),
                (22, 3),
                (15, 22),
                (11, 14),
                (22, 3),
                (11, 14),
                (2, 10),
            ]),
            Self::Play => path(&[(6, 3), (21, 12), (6, 21), (6, 3)]),
            Self::Remove => {
                path(&[(6, 6), (18, 18)]);
                path(&[(6, 18), (18, 6)]);
            }
            Self::Settings => {
                for (y, x) in [(6, 8), (12, 16), (18, 10)] {
                    path(&[(2, y), (x - 2, y)]);
                    circle(x as f32, y as f32, 2.);
                    path(&[(x + 2, y), (22, y)]);
                }
            }
            Self::Watch => {
                circle(12., 12., 9.);
                path(&[(12, 6), (12, 12), (16, 15)]);
            }
            Self::Pause => {
                path(&[(8, 4), (8, 20)]);
                path(&[(16, 4), (16, 20)]);
            }
            Self::Stop => rect(5., 5., 14., 14.),
            Self::Done => path(&[(3, 12), (9, 18), (21, 5)]),
            Self::Error => {
                circle(12., 12., 10.);
                path(&[(12, 6), (12, 13)]);
                p.circle_filled(pt(12., 17.), s * 1.2, color);
            }
            Self::Working => path(&[(1, 12), (6, 12), (9, 4), (14, 20), (17, 12), (23, 12)]),
            Self::List => {
                for y in [6, 12, 18] {
                    path(&[(3, y), (5, y)]);
                    path(&[(8, y), (21, y)]);
                }
            }
            Self::Reset => {
                path(&[(3, 4), (3, 10), (9, 10)]);
                path(&[
                    (3, 10),
                    (6, 5),
                    (12, 3),
                    (18, 5),
                    (21, 11),
                    (20, 16),
                    (16, 20),
                    (10, 21),
                    (5, 18),
                ]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_marks_have_transparent_corners_and_distinct_ink() {
        let a = Product::ClipPress.window_icon();
        let b = Product::UltraPack.window_icon();
        for icon in [&a, &b] {
            assert_eq!(icon.rgba.len(), (icon.width * icon.height * 4) as usize);
            assert_eq!(icon.rgba[3], 0);
            assert!(
                icon.rgba
                    .chunks_exact(4)
                    .any(|px| px == super::super::BG_WINDOW.to_array())
            );
        }
        assert_ne!(a.rgba, b.rgba);
    }
}
