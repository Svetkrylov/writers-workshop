use crate::storage::{Error, Result, MAX_SOURCE_BYTES};
use encoding_rs::{Encoding, UTF_16BE, UTF_16LE, UTF_8};
use percent_encoding::percent_decode_str;
use quick_xml::{
    events::{BytesRef, BytesStart, Event},
    Reader,
};
use serde::Serialize;
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    io::{Cursor, Read},
};
use zip::ZipArchive;

pub const MAX_BOOK_BYTES: usize = 64 * 1024 * 1024;

#[derive(Serialize)]
pub struct BookText {
    pub title: String,
    pub body: String,
}

pub fn parse(format: &str, bytes: &[u8]) -> Result<BookText> {
    if bytes.is_empty() || bytes.len() > MAX_BOOK_BYTES {
        return Err(input("Выберите непустую книгу объёмом до 64 МБ."));
    }
    let book = match format {
        "epub" => epub(bytes),
        "fb2" => body_text(&decode_xml(bytes)?, Document::FictionBook),
        "fb2-zip" => {
            let mut zip = open_zip(bytes)?;
            let names: Vec<_> = zip
                .file_names()
                .filter_map(std::result::Result::ok)
                .filter(|name| name.to_ascii_lowercase().ends_with(".fb2"))
                .map(Cow::into_owned)
                .collect();
            if names.len() != 1 {
                return Err(input("В ZIP-архиве должен быть один файл FB2."));
            }
            let data = read_item(&mut zip, &names[0], MAX_BOOK_BYTES)?;
            body_text(&decode_xml(&data)?, Document::FictionBook)
        }
        _ => return Err(input("Выберите книгу EPUB, FB2 или FB2 в ZIP-архиве.")),
    }?;
    if book.body.trim().is_empty() {
        return Err(input("В книге не найден текст для импорта."));
    }
    if book.body.len() > MAX_SOURCE_BYTES {
        return Err(input(
            "Текст книги превышает 32 МиБ. Импортируйте её по частям.",
        ));
    }
    Ok(book)
}

type BookZip<'a> = ZipArchive<Cursor<&'a [u8]>>;

fn input(message: impl Into<String>) -> Error {
    Error::Input(message.into())
}

fn malformed_xml(_: quick_xml::Error) -> Error {
    input("Не удалось прочитать XML книги. Проверьте, что файл не повреждён.")
}

fn open_zip(bytes: &[u8]) -> Result<BookZip<'_>> {
    ZipArchive::new(Cursor::new(bytes)).map_err(|_| input("Не удалось открыть архив книги."))
}

fn read_item(zip: &mut BookZip<'_>, path: &str, limit: usize) -> Result<Vec<u8>> {
    let file = zip.by_name(path).map_err(|_| {
        input(format!(
            "Раздел «{path}» отсутствует, повреждён или защищён."
        ))
    })?;
    if file.size() > limit as u64 {
        return Err(input(
            "Размер одного из разделов книги превышает допустимый.",
        ));
    }
    let mut bytes = Vec::with_capacity(file.size() as usize);
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(input(
            "Размер одного из разделов книги превышает допустимый.",
        ));
    }
    Ok(bytes)
}

fn decode_xml(bytes: &[u8]) -> Result<Cow<'_, str>> {
    let encoding = if let Some((encoding, _)) = Encoding::for_bom(bytes) {
        encoding
    } else if bytes.starts_with(&[60, 0, 63, 0]) {
        UTF_16LE
    } else if bytes.starts_with(&[0, 60, 0, 63]) {
        UTF_16BE
    } else if bytes.starts_with(b"<?xml") {
        let header = bytes
            .windows(2)
            .take(512)
            .position(|part| part == b"?>")
            .and_then(|index| std::str::from_utf8(&bytes[..index + 2]).ok());
        match header.map(|header| Reader::from_str(header).read_event()) {
            Some(Ok(Event::Decl(declaration))) => match declaration.encoding() {
                Some(Ok(label)) => Encoding::for_label(label.as_bytes())
                    .ok_or_else(|| input("Кодировка XML книги не поддерживается."))?,
                Some(Err(_)) => return Err(input("Некорректная кодировка в заголовке XML.")),
                None => UTF_8,
            },
            _ => UTF_8,
        }
    } else {
        UTF_8
    };
    let (content, _, invalid) = encoding.decode(bytes);
    if invalid {
        return Err(input(
            "Текст книги не удалось прочитать в указанной кодировке.",
        ));
    }
    Ok(content)
}

fn attribute(element: &BytesStart<'_>, name: &[u8]) -> Result<Option<String>> {
    for attribute in element.attributes() {
        let attribute = attribute.map_err(|_| input("Некорректный атрибут XML книги."))?;
        if attribute.key.local_name().as_ref().as_bytes() == name {
            return attribute
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .map(|value| Some(value.into_owned()))
                .map_err(malformed_xml);
        }
    }
    Ok(None)
}

fn local_path(base: &str, href: &str) -> Result<String> {
    let resource = href.split(['#', '?']).next().unwrap_or("");
    let path = percent_decode_str(resource)
        .decode_utf8()
        .map_err(|_| input("Ссылка на раздел книги повреждена."))?;
    if path.is_empty() || path.starts_with('/') || path.contains(['\\', ':', '\0']) {
        return Err(input("Раздел книги должен находиться в самом EPUB."));
    }
    let mut parts: Vec<_> = base.split('/').filter(|part| !part.is_empty()).collect();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(input("Ссылка на раздел выходит за пределы EPUB."));
                }
            }
            name => parts.push(name),
        }
    }
    Ok(parts.join("/"))
}

fn package_path(xml: &str) -> Result<String> {
    let mut reader = Reader::from_str(xml);
    loop {
        match reader.read_event().map_err(malformed_xml)? {
            Event::Start(element) | Event::Empty(element)
                if element.local_name().as_ref() == "rootfile" =>
            {
                if let Some(path) = attribute(&element, b"full-path")? {
                    return local_path("", &path);
                }
            }
            Event::Eof => return Err(input("В EPUB нет пути к описанию книги.")),
            _ => {}
        }
    }
}

struct Resource {
    href: String,
    media_type: String,
    navigation: bool,
}

struct Package {
    title: String,
    reading_order: Vec<String>,
    manifest: HashMap<String, Resource>,
}

fn read_package(xml: &str) -> Result<Package> {
    let mut reader = Reader::from_str(xml);
    let mut package = Package {
        title: String::new(),
        reading_order: Vec::new(),
        manifest: HashMap::new(),
    };
    let mut capture_title = false;
    loop {
        match reader.read_event().map_err(malformed_xml)? {
            Event::Start(element)
                if element.local_name().as_ref() == "title" && package.title.is_empty() =>
            {
                capture_title = true;
            }
            Event::Start(element) | Event::Empty(element) => match element.local_name().as_ref() {
                "item" => {
                    let id = attribute(&element, b"id")?;
                    let href = attribute(&element, b"href")?;
                    if let (Some(id), Some(href)) = (id, href) {
                        let media_type = attribute(&element, b"media-type")?.unwrap_or_default();
                        let navigation = attribute(&element, b"properties")?.is_some_and(|value| {
                            value.split_whitespace().any(|part| part == "nav")
                        });
                        package.manifest.insert(
                            id,
                            Resource {
                                href,
                                media_type,
                                navigation,
                            },
                        );
                    }
                }
                "itemref" if attribute(&element, b"linear")?.as_deref() != Some("no") => {
                    if let Some(id) = attribute(&element, b"idref")? {
                        package.reading_order.push(id);
                    }
                }
                _ => {}
            },
            Event::End(element) if element.local_name().as_ref() == "title" => {
                capture_title = false
            }
            Event::Text(text) if capture_title => package.title.push_str(&text.xml10_content()),
            Event::CData(text) if capture_title => package.title.push_str(&text.xml10_content()),
            Event::GeneralRef(reference) if capture_title => {
                append_reference(&mut package.title, &reference)?
            }
            Event::Eof => break,
            _ => {}
        }
    }
    package.title = normalize(&package.title);
    Ok(package)
}

fn encrypted_items(zip: &mut BookZip<'_>) -> Result<HashSet<String>> {
    let manifest = "META-INF/encryption.xml";
    if !zip
        .file_names()
        .any(|file| file.is_ok_and(|name| name == manifest))
    {
        return Ok(HashSet::new());
    }
    let data = read_item(zip, manifest, 2 * 1024 * 1024)?;
    let xml = decode_xml(&data)?;
    let mut reader = Reader::from_str(&xml);
    let mut paths = HashSet::new();
    loop {
        match reader.read_event().map_err(malformed_xml)? {
            Event::Start(element) | Event::Empty(element)
                if element.local_name().as_ref() == "CipherReference" =>
            {
                if let Some(uri) = attribute(&element, b"URI")? {
                    if let Ok(path) = local_path("", &uri) {
                        paths.insert(path);
                    }
                }
            }
            Event::Eof => return Ok(paths),
            _ => {}
        }
    }
}

fn epub(bytes: &[u8]) -> Result<BookText> {
    let mut zip = open_zip(bytes)?;
    let container = read_item(&mut zip, "META-INF/container.xml", 2 * 1024 * 1024)?;
    let package_path = package_path(&decode_xml(&container)?)?;
    let encrypted = encrypted_items(&mut zip)?;
    let protected = || input("Текст этой книги защищён. Выберите EPUB с доступным текстом.");
    if encrypted.contains(&package_path) {
        return Err(protected());
    }
    let data = read_item(&mut zip, &package_path, 2 * 1024 * 1024)?;
    let package = read_package(&decode_xml(&data)?)?;
    let base = package_path
        .rsplit_once('/')
        .map_or("", |(parent, _)| parent);
    let mut body = String::new();
    let mut input_budget = MAX_BOOK_BYTES;
    for id in &package.reading_order {
        let resource = package
            .manifest
            .get(id)
            .ok_or_else(|| input("В оглавлении EPUB указан отсутствующий раздел."))?;
        if resource.navigation
            || !matches!(
                resource.media_type.as_str(),
                "application/xhtml+xml" | "text/html"
            )
        {
            continue;
        }
        let path = local_path(base, &resource.href)?;
        if encrypted.contains(&path) {
            return Err(protected());
        }
        let data = read_item(&mut zip, &path, input_budget)?;
        input_budget -= data.len();
        let chapter = body_text(&decode_xml(&data)?, Document::Xhtml)?;
        if !chapter.body.is_empty() {
            if !body.is_empty() {
                body.push_str("\n\n");
            }
            body.push_str(&chapter.body);
            if body.len() > MAX_SOURCE_BYTES {
                return Err(input(
                    "Текст книги превышает 32 МиБ. Импортируйте её по частям.",
                ));
            }
        }
    }
    Ok(BookText {
        title: package.title,
        body,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Document {
    FictionBook,
    Xhtml,
}

fn paragraph_boundary(tag: &[u8]) -> bool {
    matches!(
        tag,
        b"p" | b"h1"
            | b"h2"
            | b"h3"
            | b"h4"
            | b"h5"
            | b"h6"
            | b"title"
            | b"subtitle"
            | b"blockquote"
            | b"li"
            | b"figcaption"
            | b"div"
            | b"section"
            | b"empty-line"
            | b"br"
            | b"v"
            | b"text-author"
            | b"tr"
            | b"td"
            | b"th"
    )
}

fn ignored(tag: &[u8]) -> bool {
    matches!(
        tag,
        b"script" | b"style" | b"nav" | b"svg" | b"binary" | b"iframe" | b"template"
    )
}

fn body_text(xml: &str, format: Document) -> Result<BookText> {
    let mut reader = Reader::from_str(xml);
    let mut stack: Vec<Vec<u8>> = Vec::new();
    let mut body_depth = None;
    let mut ignored_depth = None;
    let mut seen_body = false;
    let mut seen_root = false;
    let mut title = String::new();
    let mut buffer = String::new();
    let mut paragraphs = Vec::new();
    loop {
        let in_body = body_depth.is_some() && ignored_depth.is_none();
        let capture_title = format == Document::FictionBook
            && stack.last().is_some_and(|tag| tag == b"book-title")
            && stack.iter().any(|tag| tag == b"title-info");
        match reader.read_event().map_err(malformed_xml)? {
            Event::Start(element) => {
                let local = element.local_name();
                let tag = local.as_ref().as_bytes();
                if !seen_root {
                    if format == Document::FictionBook && tag != b"FictionBook" {
                        return Err(input("В файле FB2 отсутствует элемент FictionBook."));
                    }
                    seen_root = true;
                }
                if stack.len() >= 256 {
                    return Err(input("Структура XML книги слишком вложена."));
                }
                stack.push(tag.to_owned());
                if tag == b"body" && !seen_body {
                    seen_body = true;
                    body_depth = Some(stack.len());
                } else if in_body && ignored(tag) {
                    ignored_depth = Some(stack.len());
                } else if in_body && paragraph_boundary(tag) {
                    flush(&mut buffer, &mut paragraphs);
                }
            }
            Event::Empty(element)
                if in_body && paragraph_boundary(element.local_name().as_ref().as_bytes()) =>
            {
                flush(&mut buffer, &mut paragraphs);
            }
            Event::End(element) => {
                let depth = stack.len();
                if in_body
                    && (body_depth == Some(depth)
                        || paragraph_boundary(element.local_name().as_ref().as_bytes()))
                {
                    flush(&mut buffer, &mut paragraphs);
                }
                if ignored_depth == Some(depth) {
                    ignored_depth = None;
                }
                if body_depth == Some(depth) {
                    body_depth = None;
                }
                stack.pop();
            }
            Event::Text(text) if in_body || capture_title => {
                if in_body { &mut buffer } else { &mut title }.push_str(&text.xml10_content());
            }
            Event::CData(text) if in_body || capture_title => {
                if in_body { &mut buffer } else { &mut title }.push_str(&text.xml10_content());
            }
            Event::GeneralRef(reference) if in_body || capture_title => {
                append_reference(if in_body { &mut buffer } else { &mut title }, &reference)?;
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !stack.is_empty() {
        return Err(input("XML книги обрывается до конца документа."));
    }
    Ok(BookText {
        title: normalize(&title),
        body: paragraphs.join("\n\n"),
    })
}

fn append_reference(target: &mut String, reference: &BytesRef<'_>) -> Result<()> {
    if let Some(character) = reference.resolve_char_ref().map_err(malformed_xml)? {
        target.push(character);
    } else if let Some(value) = quick_xml::escape::resolve_xml_entity(reference.as_ref()) {
        target.push_str(value);
    } else {
        let value = match reference.as_ref() {
            "nbsp" | "thinsp" | "ensp" | "emsp" => " ",
            "mdash" => "—",
            "ndash" => "–",
            "hellip" => "…",
            "laquo" => "«",
            "raquo" => "»",
            "ldquo" => "“",
            "rdquo" => "”",
            "rsquo" => "’",
            "lsquo" => "‘",
            _ => {
                target.push('&');
                target.push_str(reference.as_ref());
                target.push(';');
                return Ok(());
            }
        };
        target.push_str(value);
    }
    Ok(())
}

fn normalize(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn flush(buffer: &mut String, paragraphs: &mut Vec<String>) {
    let text = normalize(buffer);
    if !text.is_empty() {
        paragraphs.push(text);
    }
    buffer.clear();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::{write::SimpleFileOptions, ZipWriter};

    fn archive(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, contents) in entries {
            writer
                .start_file(
                    *name,
                    SimpleFileOptions::default()
                        .compression_method(zip::CompressionMethod::Deflated),
                )
                .unwrap();
            writer.write_all(contents.as_bytes()).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn epub_uses_spine_order_and_accepts_books_with_obfuscated_fonts() {
        let entries = [
            ("META-INF/container.xml", r#"<container><rootfiles><rootfile full-path="OPS/book.opf"/></rootfiles></container>"#),
            ("META-INF/encryption.xml", r#"<encryption><CipherReference URI="OPS/font.woff2"/></encryption>"#),
            ("OPS/book.opf", r#"<package xmlns:dc="http://purl.org/dc/elements/1.1/">
              <metadata><dc:title>Север и юг &amp; другие истории</dc:title></metadata>
              <manifest><item id="a" href="a.xhtml" media-type="application/xhtml+xml"/>
              <item id="b" href="b%20first.xhtml" media-type="application/xhtml+xml"/></manifest>
              <spine><itemref idref="b"/><itemref idref="a"/></spine></package>"#),
            ("OPS/a.xhtml", "<html><body><p>Финал&#33;</p></body></html>"),
            ("OPS/b first.xhtml", "<html><head><title>Служебный заголовок</title></head><body><h1>Глава первая</h1><p>Первый&nbsp;<em>абзац</em>.</p><script>Служебный код</script></body></html>"),
        ];
        let book = parse("epub", &archive(&entries)).unwrap();
        assert_eq!(book.title, "Север и юг & другие истории");
        assert_eq!(book.body, "Глава первая\n\nПервый абзац.\n\nФинал!");
    }

    #[test]
    fn fb2_decodes_declared_cyrillic_and_reads_the_primary_body() {
        let xml = r#"<?xml version="1.0" encoding="windows-1251"?>
            <FictionBook xmlns="http://www.gribuser.ru/xml/fictionbook/2.0">
              <description><title-info><book-title>Тайна башни</book-title></title-info></description>
              <body><section><title><p>Глава первая</p></title><p>Привет, <emphasis>мир</emphasis>!</p></section></body>
              <body name="notes"><p>Примечание</p></body><binary>AA==</binary>
            </FictionBook>"#;
        let (encoded, _, replaced) = encoding_rs::WINDOWS_1251.encode(xml);
        assert!(!replaced);
        let book = parse("fb2", &encoded).unwrap();
        assert_eq!(book.title, "Тайна башни");
        assert_eq!(book.body, "Глава первая\n\nПривет, мир!");
        let zipped = archive(&[("book.fb2", &xml.replace("windows-1251", "UTF-8"))]);
        assert_eq!(parse("fb2-zip", &zipped).unwrap().body, book.body);
    }
}
