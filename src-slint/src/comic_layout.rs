use image::{DynamicImage, GrayImage};
use std::ops::Range;
use writer_archive_core::library::Region;

pub(super) const PAGE: [u32; 4] = [0, 0, 1000, 1000];
pub(super) const UNREAD: &str = writer_archive_core::library::COMIC_NO_DIALOGUE;

pub(super) struct Word {
    pub text: String,
    pub rect: [u32; 4],
}

pub(super) fn crop(image: &DynamicImage, [x, y, right, bottom]: [u32; 4]) -> DynamicImage {
    let (width, height) = (image.width(), image.height());
    let (x, y) = (x * width / 1000, y * height / 1000);
    let (right, bottom) = ((right * width).div_ceil(1000), (bottom * height).div_ceil(1000));
    image.crop_imm(x, y, right - x, bottom - y)
}

#[derive(Clone, Copy)]
struct Area {
    x: u32,
    y: u32,
    right: u32,
    bottom: u32,
}

impl Area {
    fn rect(self, width: u32, height: u32) -> [u32; 4] {
        [
            self.x * 1000 / width,
            self.y * 1000 / height,
            (self.right * 1000).div_ceil(width),
            (self.bottom * 1000).div_ceil(height),
        ]
    }

    fn projection(self, ink: &Ink, horizontal: bool) -> Vec<u32> {
        if horizontal {
            (self.y..self.bottom)
                .map(|y| {
                    ink.count(Self {
                        y,
                        bottom: y + 1,
                        ..self
                    })
                })
                .collect()
        } else {
            (self.x..self.right)
                .map(|x| {
                    ink.count(Self {
                        x,
                        right: x + 1,
                        ..self
                    })
                })
                .collect()
        }
    }
}

struct Ink {
    width: u32,
    sums: Vec<u32>,
}

impl Ink {
    fn new(image: &GrayImage) -> Self {
        let width = image.width() + 1;
        let mut sums = vec![0; (width * (image.height() + 1)) as usize];
        for (y, row) in image.rows().enumerate() {
            let mut row_ink = 0;
            for (x, pixel) in row.enumerate() {
                row_ink += u32::from(pixel[0] < 221);
                let i = (y + 1) * width as usize + x + 1;
                sums[i] = sums[i - width as usize] + row_ink;
            }
        }
        Self { width, sums }
    }

    fn count(&self, a: Area) -> u32 {
        let at = |x, y| self.sums[(y * self.width + x) as usize];
        at(a.x, a.y) + at(a.right, a.bottom) - at(a.x, a.bottom) - at(a.right, a.y)
    }
}

fn gutter(values: &[u32], across: u32, minimum: usize, horizontal: bool) -> Option<Range<usize>> {
    let active = |&ink: &u32| ink > (across / 80).max(1);
    let first = values.iter().position(active)?;
    let last = values.iter().rposition(active)?;
    let near = first + minimum;
    let far = last.checked_sub(minimum)?;
    if near >= far {
        return None;
    }
    let mut start = None;
    let mut best = 0..0;
    let tolerance = across / if horizontal { 180 } else { 22 };
    let min_clear = (across as usize / 240).max(if horizontal { 3 } else { 1 });
    let bordered = |from: usize, to: usize| {
        let left = &values[from.saturating_sub(5)..from];
        let right = &values[to..(to + 5).min(values.len())];
        let strong = |side: &[u32]| side.iter().any(|&ink| ink * 3 >= across);
        let interrupted = to - from >= (across as usize / 80).max(4)
            && left.last().is_some_and(|&ink| ink * 5 >= across)
            && right.first().is_some_and(|&ink| ink * 5 >= across);
        (strong(left) && strong(right)) || interrupted
    };
    for (i, clear) in values.iter().map(|&ink| ink <= tolerance).enumerate() {
        if clear {
            start.get_or_insert(i);
        } else if let Some(from) = start.take() {
            if from >= near && i <= far && i - from >= min_clear && i - from > best.len()
                && (horizontal || bordered(from, i))
            {
                best = from..i;
            }
        }
    }
    (!best.is_empty()).then_some(best)
}

fn split(ink: &Ink, area: Area, rtl: bool, depth: u8, panels: &mut Vec<Area>) {
    let w = area.right - area.x;
    let h = area.bottom - area.y;
    if depth < 5 && w >= 48 && h >= 58 {
        let horizontal = gutter(
            &area.projection(ink, true),
            w,
            (h as usize / 10).max(28),
            true,
        );
        let vertical = gutter(
            &area.projection(ink, false),
            h,
            (w as usize / 7).max(28),
            false,
        );
        let split_horizontal = horizontal.as_ref().is_some_and(|ys| {
            w * 5 < h * 6 || vertical.as_ref().is_none_or(|xs| ys.len() >= xs.len() * 2)
        });
        if split_horizontal {
            let ys = horizontal.unwrap();
            split(
                ink,
                Area {
                    bottom: area.y + ys.start as u32,
                    ..area
                },
                rtl,
                depth + 1,
                panels,
            );
            split(
                ink,
                Area {
                    y: area.y + ys.end as u32,
                    ..area
                },
                rtl,
                depth + 1,
                panels,
            );
            return;
        }
        if let Some(xs) = vertical {
            let a = Area {
                right: area.x + xs.start as u32,
                ..area
            };
            let b = Area {
                x: area.x + xs.end as u32,
                ..area
            };
            let [first, second] = if rtl { [b, a] } else { [a, b] };
            split(ink, first, rtl, depth + 1, panels);
            split(ink, second, rtl, depth + 1, panels);
            return;
        }
    }
    panels.push(area);
}

pub(super) fn detect(image: &DynamicImage, rtl: bool) -> Vec<[u32; 4]> {
    let gray = image.thumbnail(640, 640).into_luma8();
    let (width, height) = gray.dimensions();
    let mut panels = Vec::new();
    split(
        &Ink::new(&gray),
        Area {
            x: 0,
            y: 0,
            right: width,
            bottom: height,
        },
        rtl,
        0,
        &mut panels,
    );
    panels.into_iter().map(|p| p.rect(width, height)).collect()
}

fn area([x, y, a, b]: [u32; 4]) -> u32 {
    (a - x) * (b - y)
}

pub(super) fn overlap(a: [u32; 4], b: [u32; 4]) -> u32 {
    a[2].min(b[2]).saturating_sub(a[0].max(b[0])) * a[3].min(b[3]).saturating_sub(a[1].max(b[1]))
}

fn union(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

fn distance(a: [u32; 4], b: [u32; 4]) -> u32 {
    b[0].saturating_sub(a[2])
        + a[0].saturating_sub(b[2])
        + b[1].saturating_sub(a[3])
        + a[1].saturating_sub(b[3])
}

fn dialogue(mut lines: Vec<Word>, rtl: bool) -> String {
    struct Balloon {
        bounds: [u32; 4],
        last: [u32; 4],
        lines: Vec<String>,
    }

    lines.sort_by_key(|line| (line.rect[1], line.rect[0]));
    let mut balloons = Vec::<Balloon>::new();
    for line in lines {
        let [x, y, a, b] = line.rect;
        let next = balloons
            .iter_mut()
            .filter(|balloon| {
                let [u, top, v, bottom] = balloon.last;
                let height = (bottom - top).max(b - y);
                let across = a.min(v).saturating_sub(x.max(u));
                y >= top + (bottom - top).div_ceil(2)
                    && y <= bottom + height
                    && across * 4 >= (a - x).min(v - u)
            })
            .min_by_key(|balloon| {
                (
                    distance(balloon.last, line.rect),
                    balloon.last[0].abs_diff(x),
                )
            });
        if let Some(balloon) = next {
            balloon.bounds = union(balloon.bounds, line.rect);
            balloon.last = line.rect;
            balloon.lines.push(line.text);
        } else {
            balloons.push(Balloon {
                bounds: line.rect,
                last: line.rect,
                lines: vec![line.text],
            });
        }
    }
    let mut ordered = Vec::new();
    let mut left = balloons.as_mut_slice();
    while let Some(first) = left.first() {
        let top = first.bounds[1];
        let count = left.iter().take_while(|b| b.bounds[1] <= top + 36).count();
        let (row, rest) = left.split_at_mut(count);
        row.sort_by_key(|b| if rtl { 1000 - b.bounds[2] } else { b.bounds[0] });
        ordered.extend(row.iter_mut().flat_map(|b| std::mem::take(&mut b.lines)));
        left = rest;
    }
    ordered.join(" ")
}

pub(super) fn assign(rectangles: Vec<[u32; 4]>, lines: Vec<Vec<Word>>, rtl: bool) -> Vec<Region> {
    let mut regions = rectangles
        .into_iter()
        .map(|rect| Region {
            text: String::new(),
            rect,
        })
        .collect::<Vec<_>>();
    let mut panel_lines = (0..regions.len())
        .map(|_| Vec::new())
        .collect::<Vec<Vec<Word>>>();
    for line in lines {
        let mut last_panel: Option<usize> = None;
        for word in line {
            let Some((index, _)) = regions.iter().enumerate().min_by_key(|(_, r)| {
                (
                    1_000_000 - overlap(r.rect, word.rect),
                    distance(r.rect, word.rect),
                    area(r.rect),
                )
            }) else {
                continue;
            };
            if let Some(last) = panel_lines[index].last_mut().filter(|last| {
                last_panel == Some(index)
                    && distance(last.rect, word.rect) <= (word.rect[3] - word.rect[1]) * 2
            }) {
                last.rect = union(last.rect, word.rect);
                last.text.push(' ');
                last.text.push_str(&word.text);
            } else {
                panel_lines[index].push(word);
            }
            last_panel = Some(index);
        }
    }
    for (region, lines) in regions.iter_mut().zip(panel_lines) {
        for line in &lines {
            region.rect = union(region.rect, line.rect);
        }
        region.text = if lines.is_empty() {
            UNREAD.into()
        } else {
            dialogue(lines, rtl)
        };
    }
    regions
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GrayImage, Luma};

    #[test]
    fn gutters_and_rtl_keep_balloon_text_in_its_panel() {
        let mut image = GrayImage::from_pixel(360, 500, Luma([255]));
        for (x, y, w, h) in [
            (12, 12, 336, 160),
            (12, 192, 154, 292),
            (190, 192, 158, 292),
        ] {
            for row in y..y + h {
                for col in x..x + w {
                    image.put_pixel(col, row, Luma([20]));
                }
            }
        }
        let word = |text: &str, rect| Word {
            text: text.into(),
            rect,
        };
        let lines = vec![
            vec![word("верх", [50, 80, 110, 110])],
            vec![
                word("слева", [50, 600, 110, 650]),
                word("справа", [600, 600, 650, 650]),
            ],
        ];
        let panels = assign(detect(&DynamicImage::ImageLuma8(image), true), lines, true);
        assert_eq!(
            panels.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(),
            ["верх", "справа", "слева"]
        );
    }

    #[test]
    fn soft_bordered_gutter_needs_the_dark_edge_on_the_left() {
        let mut projection = vec![25u32; 120];
        projection[0] = 255;
        projection[119] = 255;
        for ink in &mut projection[41..49] {
            *ink = 0;
        }
        projection[40] = 42;
        projection[49] = 42;
        assert_eq!(gutter(&projection, 200, 4, false), Some(41..49));
        projection[40] = 25;
        assert_eq!(gutter(&projection, 200, 4, false), None);
    }

    #[test]
    fn a_blank_column_inside_an_unbroken_panel_is_not_a_gutter() {
        let mut image = GrayImage::from_pixel(360, 500, Luma([255]));
        for (x, y, w, h) in [
            (12, 12, 336, 3), (12, 482, 336, 3), (12, 12, 3, 470),
            (345, 12, 3, 470), (71, 50, 64, 87), (225, 286, 80, 146),
        ] {
            for row in y..y+h {
                for col in x..x+w {
                    image.put_pixel(col, row, Luma([20]));
                }
            }
        }
        assert_eq!(detect(&DynamicImage::ImageLuma8(image), true), [PAGE]);
    }
}
