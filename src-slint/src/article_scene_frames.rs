use std::collections::{HashMap, HashSet};

use writer_archive_core::analysis::encyclopedia::{article_name_witness, prepare_article_line};
use writer_archive_core::library::COMIC_DRAWING;

#[derive(Clone, Debug, serde::Serialize)]
pub(super) struct Frame {
    pub(super) n: u32,
    pub(super) page: u32,
    pub(super) text: String,
    pub(super) anchor: bool,
}

#[derive(Clone, Debug)]
pub(super) struct Scene {
    pub(super) source: String,
    pub(super) episode: String,
    pub(super) frames: Vec<Frame>,
}

struct Page<'a> {
    page: u32,
    key: Option<&'a str>,
    frames: Vec<(u32, &'a str, bool)>,
}

const MAX_FRAMES: usize = 12;
const MAX_BYTES: usize = 10 * 1024;

fn parse_page(line: &str) -> Option<u32> {
    let (head, _) = line.strip_prefix("[стр. ")?.split_once("]")?;
    let (p, f) = head.split_once(", кадр ")?;
    let p = p.trim().parse::<u32>().ok().filter(|v| *v > 0)?;
    f.trim().parse::<u32>().ok().filter(|v| *v > 0)?;
    Some(p)
}

fn is_chapter(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("Глава ") else {
        return false;
    };
    let mut parts = rest.split_whitespace();
    let Some(num) = parts.next() else {
        return false;
    };
    if num.parse::<u32>().is_err() || parts.next().is_some() {
        return false;
    }
    true
}

pub(super) fn collect(
    source: &str,
    body: &str,
    names: &[String],
    starts: &[(u32, String)],
    selected: &[(u32, String)],
) -> Vec<Scene> {
    if starts.is_empty() || selected.is_empty() || names.is_empty() {
        return Vec::new();
    }
    let chosen: HashMap<u32, &str> = selected.iter().map(|(n, t)| (*n, t.as_str())).collect();
    let by_n: HashMap<u32, &str> = starts.iter().map(|(n, k)| (*n, k.as_str())).collect();
    let mut pages: Vec<Page> = Vec::new();
    let mut cur: Option<Page> = None;
    let mut n: u32 = 0;

    for raw in body.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        n += 1;
        if let Some(page) = parse_page(line) {
            if cur.as_ref().map_or(true, |p| p.page != page) {
                if let Some(p) = cur.take() {
                    pages.push(p);
                }
                let key = by_n.get(&n).copied().filter(|k| merge_key_ready(k));
                cur = Some(Page {
                    page,
                    key,
                    frames: Vec::new(),
                });
            }
            if let Some(text) = prepare_article_line(line) {
                let before_drawing = text.split(COMIC_DRAWING).next().unwrap_or(text);
                if before_drawing.trim().is_empty() {
                    continue;
                }
                let anchor = chosen.contains_key(&n) && article_name_witness(before_drawing, names);
                if let Some(p) = cur.as_mut() {
                    p.frames.push((n, text, anchor));
                }
            }
        } else {
            if let Some(p) = cur.take() {
                pages.push(p);
            }
            if !is_chapter(line)
                && pages.last().map_or(true, |p| {
                    p.page != 0 || p.key.is_some() || !p.frames.is_empty()
                })
            {
                pages.push(Page {
                    page: 0,
                    key: None,
                    frames: Vec::new(),
                });
            }
        }
    }
    if let Some(p) = cur.take() {
        pages.push(p);
    }

    let mut out = Vec::new();
    let mut seen: HashSet<(u32, u32)> = HashSet::new();
    for (idx, page) in pages.iter().enumerate() {
        let anchors: Vec<usize> = page
            .frames
            .iter()
            .enumerate()
            .filter(|(_, f)| f.2)
            .map(|(i, _)| i)
            .collect();
        if anchors.is_empty() {
            continue;
        }
        let prev = idx.checked_sub(1).map(|i| &pages[i]);
        let next = pages.get(idx + 1);
        for &a in &anchors {
            let mut frames: Vec<Frame> = Vec::new();
            let mut bytes = 0usize;
            let tail_count = page.frames.len().saturating_sub(a + 1);
            let head_count = a;
            let pull_next = tail_count <= 2;
            let pull_prev = head_count < 2;
            let next_ok = next.filter(|p| {
                page.page.checked_add(1) == Some(p.page) && p.key.is_some() && p.key == page.key
            });
            let prev_ok = prev.filter(|p| {
                p.page.checked_add(1) == Some(page.page) && p.key.is_some() && p.key == page.key
            });
            let mut take_prev: Vec<usize> = Vec::new();
            if pull_prev {
                if let Some(p) = prev_ok {
                    let len = p.frames.len();
                    let mut c = 0;
                    for i in (0..len).rev() {
                        if c >= 2 || p.frames[i].1.len() + bytes > MAX_BYTES {
                            break;
                        }
                        take_prev.push(i);
                        bytes += p.frames[i].1.len();
                        c += 1;
                    }
                    take_prev.reverse();
                }
            }
            if let Some(p) = prev_ok {
                for &i in &take_prev {
                    let f = &p.frames[i];
                    frames.push(Frame {
                        n: f.0,
                        page: p.page,
                        text: f.1.to_owned(),
                        anchor: f.2,
                    });
                }
            }
            let start = a.saturating_sub(2);
            let end = (a + 5).min(page.frames.len());
            for i in start..end {
                if frames.len() >= MAX_FRAMES {
                    break;
                }
                let f = &page.frames[i];
                let len = f.1.len();
                if bytes + len > MAX_BYTES {
                    break;
                }
                bytes += len;
                frames.push(Frame {
                    n: f.0,
                    page: page.page,
                    text: f.1.to_owned(),
                    anchor: f.2,
                });
            }
            if pull_next {
                if let Some(p) = next_ok {
                    let mut c = 0;
                    for f in &p.frames {
                        if c >= 4 || frames.len() >= MAX_FRAMES {
                            break;
                        }
                        let len = f.1.len();
                        if bytes + len > MAX_BYTES {
                            break;
                        }
                        bytes += len;
                        frames.push(Frame {
                            n: f.0,
                            page: p.page,
                            text: f.1.to_owned(),
                            anchor: f.2,
                        });
                        c += 1;
                    }
                }
            }
            if !frames.iter().any(|f| f.anchor)
                || !frames.iter().any(|f| {
                    !f.anchor && f.text.chars().filter(|c| c.is_alphabetic()).count() >= 12
                })
            {
                continue;
            }
            let first = frames.first().map(|f| f.n).unwrap_or(0);
            let last = frames.last().map(|f| f.n).unwrap_or(0);
            if !seen.insert((first, last)) {
                continue;
            }
            let episode = page.key.unwrap_or("comic").to_owned();
            out.push(Scene {
                source: source.to_owned(),
                episode,
                frames,
            });
        }
    }
    merge(out)
}

fn merge_key_ready(key: &str) -> bool {
    let mut parts = key.split('\u{1}');
    let volume = parts.next().unwrap_or("").trim();
    let section = parts.next().unwrap_or("").trim();
    parts.next().is_none() && !volume.is_empty() && !section.is_empty()
}

fn merge(scenes: Vec<Scene>) -> Vec<Scene> {
    let mut out: Vec<Scene> = Vec::with_capacity(scenes.len());
    for scene in scenes {
        let Some(last) = out.last_mut() else {
            out.push(scene);
            continue;
        };
        let shared_anchor = last
            .frames
            .iter()
            .any(|a| a.anchor && scene.frames.iter().any(|b| b.anchor && a.n == b.n));
        if last.episode != scene.episode || !shared_anchor {
            out.push(scene);
            continue;
        }
        let mut merged: Vec<Frame> = last
            .frames
            .iter()
            .chain(scene.frames.iter())
            .cloned()
            .collect();
        merged.sort_by_key(|f| f.n);
        merged.dedup_by_key(|f| f.n);
        let pages: Vec<u32> = last
            .frames
            .iter()
            .chain(scene.frames.iter())
            .map(|f| f.page)
            .collect();
        let total_bytes: usize = merged.iter().map(|f| f.text.len()).sum();
        let pages_ok = pages
            .iter()
            .max()
            .zip(pages.iter().min())
            .map_or(true, |(a, b)| a.saturating_sub(*b) <= 2);
        if merged.len() <= MAX_FRAMES && total_bytes <= MAX_BYTES && pages_ok {
            last.frames = merged;
        } else {
            out.push(scene);
        }
    }
    out
}
