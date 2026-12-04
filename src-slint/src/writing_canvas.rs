use crate::{
    manuscript_projection::Projection, view, CanvasSelection, WritingCanvasFrame,
    WritingCanvasRequest,
};
use parley::{
    Affinity, Alignment, AlignmentOptions, Cursor, FontContext, FontFamily, FontStyle, FontWeight,
    Layout, LayoutContext, LineHeight, Selection, StyleProperty,
};
use slint::{Color, Image, Rgba8Pixel, SharedPixelBuffer, SharedString};
use std::{collections::HashMap, ops::Range};
use swash::{
    scale::{image::Content, Render, ScaleContext, Source, StrikeWith},
    zeno::{Angle, Format, Transform, Vector},
    CacheKey, FontRef,
};

type Ink = [u8; 4];

#[derive(Clone, PartialEq)]
struct LayoutKey {
    source: SharedString,
    font: SharedString,
    ink: Ink,
    size: f32,
    spacing: f32,
    width: f32,
    scale: f32,
    wrap: bool,
}

struct Paragraph {
    range: Range<usize>,
    y: f32,
    height: f32,
    layout: Layout<Ink>,
}

#[derive(Default)]
pub(crate) struct Canvas {
    key: Option<LayoutKey>,
    paragraphs: Vec<Paragraph>,
    width: f32,
    height: f32,
    context: LayoutContext<Ink>,
    scaler: ScaleContext,
    font_keys: HashMap<(u64, u32), CacheKey>,
}

impl Canvas {
    fn layout(&mut self, key: LayoutKey) {
        if self.key.as_ref() == Some(&key) {
            return;
        }
        let content = Projection::new(&key.source);
        let mut fonts = FontContext {
            collection: slint::fontique_012::shared_collection(),
            ..FontContext::new()
        };
        let mut paragraphs = Vec::new();
        let mut offset = 0;
        let mut y = 0.0;
        let mut width = key.width * key.scale;
        for line in content.text.split('\n') {
            let range = offset..offset + line.len();
            offset = range.end + 1;
            let first = content
                .spans
                .partition_point(|span| span.visible.end <= range.start);
            let spans = || {
                content.spans[first..]
                    .iter()
                    .take_while(|span| span.visible.start < range.end)
            };
            let mut builder = self
                .context
                .ranged_builder(&mut fonts, line, key.scale, false);
            builder.push_default(StyleProperty::FontSize(key.size));
            builder.push_default(StyleProperty::Brush(key.ink));
            builder.push_default(StyleProperty::LineHeight(LineHeight::MetricsRelative(
                key.spacing,
            )));
            if !key.font.is_empty() {
                builder.push_default(StyleProperty::FontFamily(FontFamily::from(
                    key.font.as_str(),
                )));
            }
            for span in spans() {
                let part = span.visible.start.max(range.start) - range.start
                    ..span.visible.end.min(range.end) - range.start;
                let style = &span.style;
                let family = if style.code {
                    "monospace"
                } else {
                    style.font.as_deref().unwrap_or(&style.paragraph.font)
                };
                if !family.is_empty() {
                    builder.push(
                        StyleProperty::FontFamily(FontFamily::from(family)),
                        part.clone(),
                    );
                }
                let points = style.size.unwrap_or(style.paragraph.size);
                let size = if points > 0 {
                    f32::from(points) * 4.0 / 3.0
                } else {
                    key.size
                        + if span.heading > 0 {
                            f32::from(12 - 2 * span.heading.min(6))
                        } else {
                            0.0
                        }
                };
                builder.push(StyleProperty::FontSize(size), part.clone());
                if style.bold || span.heading > 0 {
                    builder.push(StyleProperty::FontWeight(FontWeight::BOLD), part.clone());
                }
                if style.italic {
                    builder.push(StyleProperty::FontStyle(FontStyle::Italic), part.clone());
                }
                if style.underline || style.link.is_some() {
                    builder.push(StyleProperty::Underline(true), part.clone());
                }
                if style.strike {
                    builder.push(StyleProperty::Strikethrough(true), part.clone());
                }
                if let Some(colour) = style.colour() {
                    builder.push(StyleProperty::Brush(rgba(view::color(colour))), part);
                }
            }
            let mut layout = builder.build(line);
            layout.break_all_lines(key.wrap.then_some(key.width * key.scale));
            width = width.max(layout.full_width());
            let alignment = match spans().next().map(|span| span.style.paragraph.align) {
                Some("center") => Alignment::Center,
                Some("right") => Alignment::Right,
                Some("left") => Alignment::Left,
                Some("justify") => Alignment::Justify,
                _ => Alignment::Start,
            };
            layout.align(alignment, AlignmentOptions::default());
            let height = layout.height().max(key.size * key.scale);
            paragraphs.push(Paragraph {
                range,
                y,
                height,
                layout,
            });
            y += height;
        }
        self.paragraphs = paragraphs;
        self.width = width;
        self.height = y;
        self.key = Some(key);
    }

    pub fn measure(&mut self, request: &WritingCanvasRequest) -> WritingCanvasFrame {
        let scale = request.scale.clamp(0.75, 4.0);
        let key = LayoutKey {
            source: request.source.clone(),
            font: request.font.clone(),
            ink: rgba(request.ink),
            size: request.size.max(12) as f32,
            spacing: request.spacing.max(100) as f32 / 100.0,
            width: request.width.max(1.0),
            scale,
            wrap: request.wrap,
        };
        self.layout(key);
        let (caret_x, caret_top, caret_bottom) = self.caret(request.caret.max(0) as usize);
        WritingCanvasFrame {
            content_width: self.width / scale,
            content_height: self.height / scale,
            caret_x: caret_x / scale,
            caret_y: caret_top / scale,
            caret_height: (caret_bottom - caret_top) / scale,
            ..WritingCanvasFrame::default()
        }
    }

    pub fn draw(&mut self, request: WritingCanvasRequest) -> WritingCanvasFrame {
        let mut frame = self.measure(&request);
        let scale = request.scale.clamp(0.75, 4.0);
        let anchor = request.anchor.max(0) as usize;
        let focus = request.caret.max(0) as usize;
        let width = (request.view_width * scale).ceil().clamp(1.0, 8192.0) as u32;
        let height = (request.view_height * scale).ceil().clamp(1.0, 8192.0) as u32;
        let origin = (request.view_x * scale, request.view_y * scale);
        let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
        let mut raster = Raster {
            pixels: buffer.make_mut_slice(),
            width: width as i32,
            height: height as i32,
            x: origin.0,
            y: origin.1,
        };
        let first = self
            .paragraphs
            .partition_point(|para| para.y + para.height < origin.1);
        let selected = anchor.min(focus)..anchor.max(focus);
        for para in self.paragraphs[first..]
            .iter()
            .take_while(|para| para.y < origin.1 + height as f32)
        {
            if selected.start < para.range.end && selected.end > para.range.start {
                let start = selected.start.saturating_sub(para.range.start);
                let end = selected.end.min(para.range.end) - para.range.start;
                let selection = Selection::new(
                    Cursor::from_byte_index(&para.layout, start, Affinity::Downstream),
                    Cursor::from_byte_index(&para.layout, end, Affinity::Upstream),
                );
                selection.geometry_with(&para.layout, |rect, _| {
                    raster.rect(
                        rect.x0 as f32,
                        rect.y0 as f32 + para.y,
                        rect.x1 as f32,
                        rect.y1 as f32 + para.y,
                        rgba(request.selection_colour),
                    );
                });
            }
            raster.paint(para, &mut self.scaler, &mut self.font_keys);
        }
        frame.image = Image::from_rgba8(buffer);
        frame
    }

    fn caret(&self, index: usize) -> (f32, f32, f32) {
        let at = self
            .paragraphs
            .partition_point(|para| para.range.end < index);
        let Some(para) = self.paragraphs.get(at).or_else(|| self.paragraphs.last()) else {
            return (0.0, 0.0, 0.0);
        };
        let cursor = Cursor::from_byte_index(
            &para.layout,
            index.saturating_sub(para.range.start),
            Affinity::Upstream,
        );
        let rect = cursor.geometry(&para.layout, 1.0);
        let bottom = if rect.y1 > rect.y0 {
            rect.y1 as f32
        } else {
            para.height
        };
        (rect.x0 as f32, rect.y0 as f32 + para.y, bottom + para.y)
    }

    pub fn hit(&self, x: f32, y: f32, word: bool) -> CanvasSelection {
        let scale = self.key.as_ref().map_or(1.0, |key| key.scale);
        let y = y * scale;
        let index = self
            .paragraphs
            .partition_point(|para| para.y + para.height <= y);
        let Some(para) = self
            .paragraphs
            .get(index)
            .or_else(|| self.paragraphs.last())
        else {
            return CanvasSelection::default();
        };
        let selection = if word {
            Selection::word_from_point(&para.layout, x * scale, y - para.y)
        } else {
            Selection::from_point(&para.layout, x * scale, y - para.y)
        };
        CanvasSelection {
            start: (para.range.start + selection.anchor().index()) as i32,
            end: (para.range.start + selection.focus().index()) as i32,
        }
    }

    pub fn vertical(&self, index: i32, direction: i32) -> i32 {
        let scale = self.key.as_ref().map_or(1.0, |key| key.scale);
        let (x, top, bottom) = self.caret(index.max(0) as usize);
        let y = if direction < 0 {
            top - 1.0
        } else {
            bottom + 1.0
        };
        self.hit(x / scale, y / scale, false).end
    }
}

fn rgba(colour: Color) -> Ink {
    [colour.red(), colour.green(), colour.blue(), colour.alpha()]
}

struct Raster<'a> {
    pixels: &'a mut [Rgba8Pixel],
    width: i32,
    height: i32,
    x: f32,
    y: f32,
}

impl Raster<'_> {
    fn paint(
        &mut self,
        para: &Paragraph,
        scale: &mut ScaleContext,
        keys: &mut HashMap<(u64, u32), CacheKey>,
    ) {
        for line in para.layout.lines() {
            let metrics = line.metrics();
            if para.y + metrics.block_max_coord < self.y
                || para.y + metrics.block_min_coord >= self.y + self.height as f32
            {
                continue;
            }
            for item in line.items() {
                let parley::PositionedLayoutItem::GlyphRun(glyphs) = item else {
                    continue;
                };
                let run = glyphs.run();
                let data = run.font();
                let Some(mut font) = FontRef::from_index(data.data.data(), data.index as usize)
                else {
                    continue;
                };
                font.key = *keys.entry((data.data.id(), data.index)).or_insert(font.key);
                let style = glyphs.style();
                let synthesis = run.synthesis();
                let mut scaler = scale
                    .builder(font)
                    .size(run.font_size())
                    .hint(true)
                    .normalized_coords(run.normalized_coords().iter().map(|coord| coord.to_bits()))
                    .build();
                let mut render = Render::new(&[
                    Source::ColorOutline(0),
                    Source::ColorBitmap(StrikeWith::BestFit),
                    Source::Outline,
                ]);
                render.format(Format::Alpha);
                if synthesis.embolden() {
                    render.embolden(run.font_size() * 0.025);
                }
                if let Some(skew) = synthesis.skew() {
                    render.transform(Some(Transform::skew(
                        Angle::from_degrees(skew),
                        Angle::ZERO,
                    )));
                }
                for glyph in glyphs.positioned_glyphs() {
                    let x = glyph.x - self.x;
                    let y = para.y + glyph.y - self.y;
                    if x < -run.font_size() * 2.0 || x > self.width as f32 + run.font_size() * 2.0 {
                        continue;
                    }
                    render.offset(Vector::new(x.fract(), 0.0));
                    if let Some(bitmap) = render.render(&mut scaler, glyph.id as u16) {
                        let left = x.floor() as i32 + bitmap.placement.left;
                        let top = y.round() as i32 - bitmap.placement.top;
                        let cols = bitmap.placement.width as usize;
                        let rows = bitmap.placement.height as usize;
                        for row in 0..rows {
                            for col in 0..cols {
                                let at = row * cols + col;
                                let colour = match bitmap.content {
                                    Content::Mask => {
                                        let mut colour = style.brush;
                                        colour[3] = (u16::from(colour[3])
                                            * u16::from(bitmap.data[at])
                                            / 255)
                                            as u8;
                                        colour
                                    }
                                    Content::Color => {
                                        bitmap.data[at * 4..at * 4 + 4].try_into().unwrap()
                                    }
                                    Content::SubpixelMask => continue,
                                };
                                self.pixel(left + col as i32, top + row as i32, colour);
                            }
                        }
                    }
                }
                let baseline = para.y + glyphs.baseline();
                for (decoration, position) in [
                    (&style.underline, baseline + run.font_size() * 0.09),
                    (&style.strikethrough, baseline - run.font_size() * 0.27),
                ] {
                    if let Some(decoration) = decoration {
                        self.rect(
                            glyphs.offset(),
                            position,
                            glyphs.offset() + glyphs.advance(),
                            position + (run.font_size() / 16.0).max(1.0),
                            decoration.brush,
                        );
                    }
                }
            }
        }
    }

    fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, ink: Ink) {
        let x0 = (x0 - self.x).floor().max(0.0) as i32;
        let y0 = (y0 - self.y).floor().max(0.0) as i32;
        let x1 = ((x1 - self.x).ceil() as i32).min(self.width);
        let y1 = ((y1 - self.y).ceil() as i32).min(self.height);
        for y in y0..y1 {
            for x in x0..x1 {
                self.pixel(x, y, ink);
            }
        }
    }

    fn pixel(&mut self, x: i32, y: i32, [r, g, b, alpha]: Ink) {
        if alpha == 0 || x < 0 || x >= self.width || y < 0 || y >= self.height {
            return;
        }
        let pixel = &mut self.pixels[(y * self.width + x) as usize];
        let a = u32::from(alpha);
        let behind = u32::from(pixel.a) * (255 - a) / 255;
        let channel = |ink: u8, previous: u8| {
            ((u32::from(ink) * a + u32::from(previous) * behind) / (a + behind)) as u8
        };
        *pixel = Rgba8Pixel {
            r: channel(r, pixel.r),
            g: channel(g, pixel.g),
            b: channel(b, pixel.b),
            a: (a + behind) as u8,
        };
    }
}
