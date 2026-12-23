use super::layout::{self, Word};
use image::{imageops::FilterType, DynamicImage, GrayImage};
use windows::{
    core::HSTRING,
    Globalization::Language,
    Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::OcrEngine,
    Storage::Streams::DataWriter,
    Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
};

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        // The recognizer stays on the analysis worker thread that initialized WinRT.
        unsafe { RoUninitialize() };
    }
}

pub(super) struct Ocr {
    engine: OcrEngine,
    _apartment: Apartment,
}

impl Ocr {
    pub fn open(language: &str) -> windows::core::Result<Self> {
        // Comic recognition runs on a dedicated background thread.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }?;
        let apartment = Apartment;
        let engine = if language.is_empty() {
            OcrEngine::TryCreateFromUserProfileLanguages()?
        } else {
            OcrEngine::TryCreateFromLanguage(&Language::CreateLanguage(&HSTRING::from(language))?)?
        };
        Ok(Self {
            engine,
            _apartment: apartment,
        })
    }

    pub fn read(
        &self,
        image: &DynamicImage,
        panels: &[[u32; 4]],
    ) -> windows::core::Result<Vec<Vec<Word>>> {
        let mut lines = self.pass(image, 1500, false)?;
        for &panel in panels {
            let frame = layout::crop(image, panel);
            let Ok(close) = self.pass(&frame, 1450, false) else {
                continue;
            };
            let Ok(contrast) = self.pass(&frame, 1750, true) else {
                continue;
            };
            let close_words = close.iter().flatten().collect::<Vec<_>>();
            let contrast_words = contrast.iter().flatten().collect::<Vec<_>>();
            let mut accepted = mutually_verified(&close_words, &contrast_words).into_iter();
            drop(close_words);
            let verified = close.into_iter().map(|line| {
                line.into_iter()
                    .filter(|_| accepted.next().unwrap_or(false))
                    .map(|mut word| {
                        word.rect = to_page(word.rect, panel);
                        word
                    })
                    .collect::<Vec<_>>()
            });
            for mut line in verified {
                line.retain(|candidate| {
                    if let Some(word) = lines
                        .iter_mut()
                        .flatten()
                        .filter(|word| same_position(word, candidate))
                        .max_by_key(|word| layout::overlap(word.rect, candidate.rect))
                    {
                        if !key(&candidate.text).is_empty()
                            && key(&word.text) != key(&candidate.text)
                        {
                            word.text.clone_from(&candidate.text);
                        }
                        false
                    } else {
                        !key(&candidate.text).is_empty()
                    }
                });
                if !line.is_empty() {
                    insert_words(&mut lines, line);
                }
            }
        }
        Ok(lines)
    }

    fn pass(
        &self,
        image: &DynamicImage,
        min_side: u32,
        contrast: bool,
    ) -> windows::core::Result<Vec<Vec<Word>>> {
        let max = OcrEngine::MaxImageDimension()?;
        let longest = image.width().max(image.height());
        let target = longest.max(min_side).min(max.min(2400));
        let mut resized = if target == longest {
            image.to_luma8()
        } else {
            image
                .resize(target, target, FilterType::Lanczos3)
                .into_luma8()
        };
        if contrast {
            stretch_contrast(&mut resized);
        }
        let (width, height) = resized.dimensions();
        let writer = DataWriter::new()?;
        writer.WriteBytes(resized.as_raw())?;
        let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
            &writer.DetachBuffer()?,
            BitmapPixelFormat::Gray8,
            width as i32,
            height as i32,
        )?;
        let result = self.engine.RecognizeAsync(&bitmap)?.join()?;
        let mut lines = Vec::new();
        for line in result.Lines()? {
            let mut words = Vec::new();
            for word in line.Words()? {
                let b = word.BoundingRect()?;
                let normalized = |v: f32, side: u32| (v * 1000.0 / side as f32).clamp(0.0, 1000.0);
                let rect = [
                    normalized(b.X, width).floor() as u32,
                    normalized(b.Y, height).floor() as u32,
                    normalized(b.X + b.Width, width).ceil() as u32,
                    normalized(b.Y + b.Height, height).ceil() as u32,
                ];
                let text = word.Text()?.to_string();
                if super::valid(rect) && !text.trim().is_empty() {
                    words.push(Word { text, rect });
                }
            }
            lines.push(words);
        }
        Ok(lines)
    }
}

fn key(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn to_page(rect: [u32; 4], [x, y, right, bottom]: [u32; 4]) -> [u32; 4] {
    [
        x + rect[0] * (right - x) / 1000,
        y + rect[1] * (bottom - y) / 1000,
        x + (rect[2] * (right - x)).div_ceil(1000),
        y + (rect[3] * (bottom - y)).div_ceil(1000),
    ]
}

fn same_position(a: &Word, b: &Word) -> bool {
    let area = |r: [u32; 4]| (r[2] - r[0]) * (r[3] - r[1]);
    let (a_area, b_area) = (area(a.rect), area(b.rect));
    layout::overlap(a.rect, b.rect) * 3 >= 2 * a_area.min(b_area)
        && a_area.max(b_area) <= 2 * a_area.min(b_area)
}

fn mutually_verified(left: &[&Word], right: &[&Word]) -> Vec<bool> {
    let center = |word: &Word| {
        let r = word.rect;
        ((r[0] + r[2]) as i64, (r[1] + r[3]) as i64)
    };
    let score = |a: &Word, b: &Word| {
        let (ac, bc) = (center(a), center(b));
        (
            layout::overlap(a.rect, b.rect),
            (ac.0 - bc.0).pow(2) + (ac.1 - bc.1).pow(2),
        )
    };
    let best = |item: &Word, others: &[&Word]| -> Option<usize> {
        let mut winner = None;
        let mut top = None;
        let mut tied = false;
        for (index, &other) in others.iter().enumerate() {
            if !same_position(item, other) {
                continue;
            }
            let (overlap, distance) = score(item, other);
            let rank = (overlap, std::cmp::Reverse(distance));
            if top.is_none_or(|old| rank > old) {
                top = Some(rank);
                winner = Some(index);
                tied = false;
            } else if top == Some(rank) {
                tied = true;
            }
        }
        if tied {
            None
        } else {
            winner
        }
    };
    let right_best = right
        .iter()
        .map(|&word| best(word, left))
        .collect::<Vec<_>>();
    left.iter()
        .enumerate()
        .map(|(i, &word)| {
            let Some(j) = best(word, right) else {
                return false;
            };
            let key_word = key(&word.text);
            right_best[j] == Some(i)
                && !key_word.is_empty()
                && key_word == key(&right[j].text)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, x: u32, y: u32, w: u32, h: u32) -> Word {
        Word {
            text: text.to_owned(),
            rect: [x, y, x + w, y + h],
        }
    }

    #[test]
    fn mutual_verification_rejects_tied_candidates() {
        let a = word("Ива", 100, 0, 20, 20);
        let b = word("Ира", 100, 0, 20, 20);
        let reading = word("Ива", 100, 0, 20, 20);
        assert_eq!(mutually_verified(&[&a, &b], &[&reading]), vec![false, false]);
    }

    #[test]
    fn mutual_verification_picks_one_close_pair() {
        let a = word("Ива", 100, 0, 20, 20);
        let b = word("Ира", 180, 0, 20, 20);
        let reading = word("Ива", 101, 0, 20, 20);
        assert_eq!(mutually_verified(&[&a, &b], &[&reading]), vec![true, false]);
    }
}

fn insert_words(lines: &mut Vec<Vec<Word>>, words: Vec<Word>) {
    let first = &words[0].rect;
    let center = |r: [u32; 4]| (r[1] + r[3]) / 2;
    let neighbor = lines.iter_mut().find(|line| {
        line.iter().any(|word| {
            let r = word.rect;
            center(r).abs_diff(center(*first)) * 3 < (r[3] - r[1]).max(first[3] - first[1])
                && first[0]
                    .saturating_sub(r[2])
                    .max(r[0].saturating_sub(first[2]))
                    < 36
        })
    });
    if let Some(line) = neighbor {
        line.extend(words);
        line.sort_by_key(|word| word.rect[0]);
    } else {
        lines.push(words);
    }
}

fn stretch_contrast(gray: &mut GrayImage) {
    let mut histogram = [0usize; 256];
    for &pixel in gray.as_raw() {
        histogram[pixel as usize] += 1;
    }
    let cutoff = gray.as_raw().len() / 40;
    let percentile = |values: &mut dyn Iterator<Item = (usize, &usize)>| {
        let mut total = 0;
        for (i, count) in values {
            total += count;
            if total > cutoff {
                return Some(i as i32);
            }
        }
        None
    };
    let (Some(low), Some(high)) = (
        percentile(&mut histogram.iter().enumerate()),
        percentile(&mut histogram.iter().enumerate().rev()),
    ) else {
        return;
    };
    if high - low > 20 {
        for pixel in gray.as_mut() {
            *pixel = ((i32::from(*pixel) - low) * 255 / (high - low)).clamp(0, 255) as u8;
        }
    }
}
