use crate::{
    manuscript_format::{self as format, xml, Block, Row, Run},
    settings::Result,
};
use std::{
    fmt::Write as _,
    io::{Seek, Write},
    path::Path,
};
use writer_archive_core::writing::WritingDocument;
use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

pub const FORMATS: [&str; 5] = ["docx", "fb2", "epub", "md", "txt"];
const XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>";

pub fn save(path: &Path, format: &str, doc: &WritingDocument) -> Result<()> {
    let parent = path.parent().ok_or("Выберите папку для экспорта.")?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    write_document(file.as_file_mut(), format, doc)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn write_document(out: impl Write + Seek, extension: &str, doc: &WritingDocument) -> Result<()> {
    let mut out = out;
    match extension {
        "md" => out.write_all(doc.body.as_bytes())?,
        "txt" => out.write_all(format::plain(&doc.body).as_bytes())?,
        "fb2" => out.write_all(fb2(doc, &format::parse(&doc.body)).as_bytes())?,
        "epub" => epub(out, doc, &format::parse(&doc.body))?,
        "docx" => docx(out, doc, &format::parse(&doc.body))?,
        _ => return Err("Формат экспорта не поддерживается.".into()),
    }
    Ok(())
}

fn zip_part(
    zip: &mut ZipWriter<impl Write + Seek>,
    name: &str,
    content: &str,
    method: CompressionMethod,
) -> Result<()> {
    zip.start_file(
        name,
        SimpleFileOptions::default().compression_method(method),
    )?;
    zip.write_all(content.as_bytes())?;
    Ok(())
}

fn paragraph_css(runs: &[Run]) -> String {
    let mut css = String::new();
    if let Some(style) = format::paragraph_style(runs) {
        if !style.align.is_empty() {
            let _ = write!(css, "text-align:{};", style.align);
        }
        if style.size != 0 {
            let _ = write!(css, "font-size:{}pt;", style.size);
        }
        if !style.font.is_empty() {
            font_css(&mut css, &style.font);
        }
    }
    css
}

fn font_css(css: &mut String, family: &str) {
    if family.is_empty() {
        css.push_str("font-family:initial;");
        return;
    }
    css.push_str("font-family:'");
    for ch in family.chars() {
        if matches!(ch, '\\' | '\'' | '"' | '\n' | '\r' | '\u{c}') {
            let _ = write!(css, "\\{:x} ", u32::from(ch));
        } else {
            css.push(ch);
        }
    }
    css.push_str("';");
}

#[derive(Default)]
struct Fb2Styles(std::collections::BTreeMap<String, usize>);

impl Fb2Styles {
    fn class(&mut self, css: String) -> usize {
        let next = self.0.len() + 1;
        *self.0.entry(css).or_insert(next)
    }

    fn paragraph_attr(&mut self, runs: &[Run]) -> String {
        let css = paragraph_css(runs);
        if css.is_empty() {
            String::new()
        } else {
            format!(" style=\"wa-{}\"", self.class(css))
        }
    }

    fn stylesheet(&self) -> String {
        let mut css = String::from("style[name=\"underline\"]{text-decoration:underline}");
        for (rule, id) in &self.0 {
            let _ = write!(
                css,
                "p[style=\"wa-{id}\"], style[name=\"wa-{id}\"]{{{rule}}}"
            );
        }
        xml(&css)
    }
}

fn book_inline(runs: &[Run], mut fb2: Option<&mut Fb2Styles>) -> String {
    let html = fb2.is_none();
    runs.iter()
        .map(|run| {
            let style = &run.style;
            let mut text = xml(&run.text);
            text = text.replace('\n', if html { "<br/>" } else { " " });
            if style.code {
                text = format!("<code>{text}</code>");
            }
            if style.bold {
                text = format!("<strong>{text}</strong>");
            }
            if style.italic {
                text = if html {
                    format!("<em>{text}</em>")
                } else {
                    format!("<emphasis>{text}</emphasis>")
                };
            }
            if style.underline {
                text = if html {
                    format!("<u>{text}</u>")
                } else {
                    format!("<style name=\"underline\">{text}</style>")
                };
            }
            if style.strike {
                text = if html {
                    format!("<s>{text}</s>")
                } else {
                    format!("<strikethrough>{text}</strikethrough>")
                };
            }
            let mut css = String::new();
            if let Some(colour) = style.colour() {
                let _ = write!(css, "color:{colour};");
            }
            if let Some(size) = style.size {
                if size == 0 {
                    css.push_str("font-size:initial;");
                } else {
                    let _ = write!(css, "font-size:{size}pt;");
                }
            }
            if let Some(family) = &style.font {
                font_css(&mut css, family);
            }
            if !css.is_empty() {
                text = if let Some(styles) = fb2.as_deref_mut() {
                    format!("<style name=\"wa-{}\">{text}</style>", styles.class(css))
                } else {
                    format!("<span style=\"{}\">{text}</span>", xml(&css))
                };
            }
            if let Some(url) = &style.link {
                let attr = if html { "href" } else { "l:href" };
                text = format!("<a {attr}=\"{}\">{text}</a>", xml(url));
            }
            text
        })
        .collect()
}

fn book_table(head: &Row, rows: &[Row], mut fb2: Option<&mut Fb2Styles>) -> String {
    let mut row = |cells: &Row, tag: &str| {
        let cells = cells
            .iter()
            .map(|cell| format!("<{tag}>{}</{tag}>", book_inline(cell, fb2.as_deref_mut())))
            .collect::<String>();
        format!("<tr>{cells}</tr>")
    };
    let mut table = String::from("<table>");
    if !head.is_empty() {
        table.push_str(&row(head, "th"));
    }
    for data in rows {
        table.push_str(&row(data, "td"));
    }
    table.push_str("</table>");
    table
}

fn html_blocks(blocks: &[Block], out: &mut String, headings: &mut Vec<String>) {
    for block in blocks {
        match block {
            Block::Paragraph(runs) => {
                let _ = write!(
                    out,
                    "<p{}>{}</p>",
                    html_paragraph_attr(runs),
                    book_inline(runs, None)
                );
            }
            Block::Heading(level, runs) => {
                headings.push(format::run_text(runs));
                let _ = write!(
                    out,
                    "<h{level} id=\"part-{}\"{}>{}</h{level}>",
                    headings.len(),
                    html_paragraph_attr(runs),
                    book_inline(runs, None)
                );
            }
            Block::Quote(children) => {
                out.push_str("<blockquote>");
                html_blocks(children, out, headings);
                out.push_str("</blockquote>");
            }
            Block::Code(text) => {
                let _ = write!(out, "<pre><code>{}</code></pre>", xml(text));
            }
            Block::Rule => out.push_str("<hr/>"),
            Block::Table { head, rows } => out.push_str(&book_table(head, rows, None)),
            Block::List { start, items } => {
                let tag = if let Some(start) = start {
                    let _ = write!(out, "<ol start=\"{start}\">");
                    "ol"
                } else {
                    out.push_str("<ul>");
                    "ul"
                };
                for item in items {
                    out.push_str("<li>");
                    html_blocks(item, out, headings);
                    out.push_str("</li>");
                }
                let _ = write!(out, "</{tag}>");
            }
        }
    }
}

fn html_paragraph_attr(runs: &[Run]) -> String {
    let css = paragraph_css(runs);
    if css.is_empty() {
        String::new()
    } else {
        format!(" style=\"{}\"", xml(&css))
    }
}

fn epub(out: impl Write + Seek, doc: &WritingDocument, blocks: &[Block]) -> Result<()> {
    let title = xml(&doc.info.title);
    let language = xml(&doc.info.language);
    let author = if doc.info.author.is_empty() {
        String::new()
    } else {
        format!("<dc:creator>{}</dc:creator>", xml(&doc.info.author))
    };
    let modified = doc
        .info
        .updated_at
        .get(..19)
        .unwrap_or("1980-01-01T00:00:00");
    let package = format!(
        r#"{XML}<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id" xml:lang="{language}">
    <metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">urn:uuid:{}</dc:identifier><dc:title>{title}</dc:title><dc:language>{language}</dc:language>{author}<meta property="dcterms:modified">{modified}Z</meta></metadata>
    <manifest><item id="text" href="text.xhtml" media-type="application/xhtml+xml"/><item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/></manifest><spine><itemref idref="text"/></spine></package>"#,
        xml(&doc.info.id)
    );
    let mut body = String::new();
    let mut headings = Vec::new();
    html_blocks(blocks, &mut body, &mut headings);
    let mut nav = String::new();
    if headings.is_empty() {
        let _ = write!(nav, "<li><a href=\"text.xhtml\">{title}</a></li>");
    }
    for (index, heading) in headings.iter().enumerate() {
        let _ = write!(
            nav,
            "<li><a href=\"text.xhtml#part-{}\">{}</a></li>",
            index + 1,
            xml(heading)
        );
    }
    let text = format!(
        r#"{XML}<!DOCTYPE html><html xmlns="http://www.w3.org/1999/xhtml" xml:lang="{language}"><head><title>{title}</title><style>body{{line-height:1.55}}blockquote{{margin-left:1.5em}}pre{{white-space:pre-wrap}}table{{border-collapse:collapse}}td,th{{border:1px solid #777;padding:.35em}}</style></head><body>{body}</body></html>"#
    );
    let nav_heading = if doc.info.language == "en" {
        "Contents"
    } else {
        "Оглавление"
    };
    let navigation = format!(
        r#"{XML}<!DOCTYPE html><html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops" xml:lang="{language}"><head><title>{nav_heading}</title></head><body><nav epub:type="toc"><h1>{nav_heading}</h1><ol>{nav}</ol></nav></body></html>"#
    );
    let mut zip = ZipWriter::new(out);
    zip_part(
        &mut zip,
        "mimetype",
        "application/epub+zip",
        CompressionMethod::Stored,
    )?;
    for (name, value) in [
        (
            "META-INF/container.xml",
            r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="EPUB/book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
        ),
        ("EPUB/book.opf", &package),
        ("EPUB/text.xhtml", &text),
        ("EPUB/nav.xhtml", &navigation),
    ] {
        zip_part(&mut zip, name, value, CompressionMethod::Deflated)?;
    }
    zip.finish()?;
    Ok(())
}

fn fb2(doc: &WritingDocument, blocks: &[Block]) -> String {
    fn lines(runs: &[Run], styles: &mut Fb2Styles, attr: &str) -> String {
        let mut output = String::new();
        for run in runs {
            for (index, line) in run.text.split('\n').enumerate() {
                if index > 0 {
                    let _ = write!(output, "</p><p{attr}>");
                }
                if !line.is_empty() {
                    output.push_str(&book_inline(
                        &[Run {
                            text: line.into(),
                            style: run.style.clone(),
                        }],
                        Some(styles),
                    ));
                }
            }
        }
        output
    }
    fn body(
        blocks: &[Block],
        output: &mut String,
        marker: Option<&str>,
        sections: bool,
        quoted: bool,
        styles: &mut Fb2Styles,
    ) {
        let mut has_marker = marker;
        for block in blocks {
            match block {
                Block::Paragraph(runs) | Block::Heading(_, runs) => {
                    let attr = styles.paragraph_attr(runs);
                    let text = lines(runs, styles, &attr);
                    if sections && matches!(block, Block::Heading(_, _)) {
                        let _ = write!(
                            output,
                            "</section><section><title><p{attr}>{text}</p></title>"
                        );
                    } else {
                        let _ = write!(
                            output,
                            "<p{attr}>{}{text}</p>",
                            xml(has_marker.take().unwrap_or(""))
                        );
                    }
                }
                Block::Code(text) => {
                    for line in text.lines() {
                        let _ = write!(output, "<p><code>{}</code></p>", xml(line));
                    }
                }
                Block::Rule => output.push_str("<p>⁂</p>"),
                Block::Quote(children) => {
                    if !quoted {
                        output.push_str("<cite>");
                    }
                    body(children, output, None, false, true, styles);
                    if !quoted {
                        output.push_str("</cite>");
                    }
                }
                Block::List { start, items } => {
                    for (index, blocks) in items.iter().enumerate() {
                        let marker = start.map_or("• ".into(), |start| {
                            format!("{}. ", start.saturating_add(index as u64))
                        });
                        body(blocks, output, Some(&marker), false, quoted, styles);
                    }
                }
                Block::Table { head, rows } => {
                    output.push_str(&book_table(head, rows, Some(styles)))
                }
            }
        }
    }
    let title = xml(&doc.info.title);
    let language = xml(&doc.info.language);
    let author = xml(&doc.info.author);
    let date = doc.info.updated_at.get(..10).unwrap_or("1980-01-01");
    let mut text = String::new();
    let mut styles = Fb2Styles::default();
    let remainder = if let Some((Block::Heading(_, runs), rest)) = blocks.split_first() {
        let attr = styles.paragraph_attr(runs);
        let heading = lines(runs, &mut styles, &attr);
        let _ = write!(text, "<title><p{attr}>{heading}</p></title>");
        rest
    } else {
        blocks
    };
    body(remainder, &mut text, None, true, false, &mut styles);
    if text.is_empty() {
        text.push_str("<empty-line/>");
    }
    format!(
        r#"{XML}<FictionBook xmlns="http://www.gribuser.ru/xml/fictionbook/2.0" xmlns:l="http://www.w3.org/1999/xlink"><stylesheet type="text/css">{}</stylesheet>
    <description><title-info><genre>unrecognised</genre><author><nickname>{author}</nickname></author><book-title>{title}</book-title><lang>{language}</lang></title-info><document-info><author><nickname>{author}</nickname></author><program-used>Writer's Workshop</program-used><date value="{date}">{date}</date><id>{}</id><version>1.0</version></document-info></description><body><section>{text}</section></body></FictionBook>"#,
        styles.stylesheet(),
        xml(&doc.info.id)
    )
}

struct Word {
    doc: String,
    links: Vec<String>,
    lists: Vec<(bool, usize, u64)>,
}

impl Word {
    fn runs(&mut self, runs: &[Run]) {
        let paragraph = format::paragraph_style(runs);
        for run in runs {
            let style = &run.style;
            if let Some(link) = &style.link {
                let id = self
                    .links
                    .iter()
                    .position(|stored| stored == link)
                    .unwrap_or_else(|| {
                        self.links.push(link.clone());
                        self.links.len() - 1
                    });
                let _ = write!(self.doc, "<w:hyperlink r:id=\"link{}\">", id + 1);
            }
            self.doc.push_str("<w:r><w:rPr>");
            if style.link.is_some() {
                self.doc.push_str("<w:rStyle w:val=\"Hyperlink\"/>");
            }
            let font = if style.code {
                "Courier New"
            } else {
                style
                    .font
                    .as_deref()
                    .unwrap_or_else(|| paragraph.map_or("", |paragraph| paragraph.font.as_str()))
            };
            if !font.is_empty() {
                let font = xml(font);
                let _ = write!(self.doc, "<w:rFonts w:ascii=\"{font}\" w:hAnsi=\"{font}\" w:eastAsia=\"{font}\" w:cs=\"{font}\"/>");
            }
            for (enabled, tag) in [
                (style.bold, "b"),
                (style.italic, "i"),
                (style.strike, "strike"),
            ] {
                if enabled {
                    let _ = write!(self.doc, "<w:{tag}/>");
                }
            }
            if let Some(colour) = style.colour() {
                let _ = write!(self.doc, "<w:color w:val=\"{}\"/>", &colour[1..]);
            }
            if let Some(size) = style
                .size
                .or_else(|| paragraph.map(|style| style.size))
                .filter(|size| *size > 0)
            {
                let size = size * 2;
                let _ = write!(
                    self.doc,
                    "<w:sz w:val=\"{size}\"/><w:szCs w:val=\"{size}\"/>"
                );
            }
            if style.underline {
                self.doc.push_str("<w:u w:val=\"single\"/>");
            }
            self.doc.push_str("</w:rPr>");
            for (index, line) in run.text.split('\n').enumerate() {
                if index > 0 {
                    self.doc.push_str("<w:br/>");
                }
                let mut parts = line.split('\t');
                if let Some(first) = parts.next().filter(|part| !part.is_empty()) {
                    let _ = write!(self.doc, "<w:t xml:space=\"preserve\">{}</w:t>", xml(first));
                }
                for part in parts {
                    let _ = write!(
                        self.doc,
                        "<w:tab/><w:t xml:space=\"preserve\">{}</w:t>",
                        xml(part)
                    );
                }
            }
            self.doc.push_str("</w:r>");
            if style.link.is_some() {
                self.doc.push_str("</w:hyperlink>");
            }
        }
    }

    fn paragraph(&mut self, style: &str, runs: &[Run], list: Option<(usize, usize)>) {
        let _ = write!(self.doc, "<w:p><w:pPr><w:pStyle w:val=\"{style}\"/>");
        if let Some((id, depth)) = list {
            let _ = write!(
                self.doc,
                "<w:numPr><w:ilvl w:val=\"{depth}\"/><w:numId w:val=\"{id}\"/></w:numPr>"
            );
        }
        if let Some(paragraph) =
            format::paragraph_style(runs).filter(|style| !style.align.is_empty())
        {
            let value = if paragraph.align == "justify" {
                "both"
            } else {
                paragraph.align
            };
            let _ = write!(self.doc, "<w:jc w:val=\"{value}\"/>");
        }
        self.doc.push_str("</w:pPr>");
        self.runs(runs);
        self.doc.push_str("</w:p>");
    }

    fn blocks(
        &mut self,
        blocks: &[Block],
        depth: usize,
        quote: bool,
        mut item: Option<(usize, usize)>,
    ) {
        for block in blocks {
            match block {
                Block::Paragraph(runs) => {
                    self.paragraph(if quote { "Quote" } else { "Normal" }, runs, item.take())
                }
                Block::Heading(level, runs) => {
                    self.paragraph(&format!("Heading{level}"), runs, item.take())
                }
                Block::Code(text) => self.paragraph(
                    "Code",
                    &[Run {
                        text: text.clone(),
                        style: format::Style::default(),
                    }],
                    item.take(),
                ),
                Block::Rule => self.paragraph(
                    "Normal",
                    &[Run {
                        text: "⁂".into(),
                        style: format::Style::default(),
                    }],
                    item.take(),
                ),
                Block::Quote(children) => self.blocks(children, depth, true, item.take()),
                Block::List { start, items } => {
                    let level = depth.min(8);
                    self.lists
                        .push((start.is_some(), level, start.unwrap_or(1)));
                    let id = self.lists.len();
                    for item in items {
                        self.blocks(item, depth + 1, quote, Some((id, level)));
                    }
                }
                Block::Table { head, rows } => self.table(head, rows),
            }
        }
    }

    fn table(&mut self, head: &Row, rows: &[Row]) {
        let columns = std::iter::once(head)
            .chain(rows)
            .map(Vec::len)
            .max()
            .unwrap_or(0);
        if columns == 0 {
            return;
        }
        let width = 9000 / columns.min(90);
        self.doc
            .push_str("<w:tbl><w:tblPr><w:tblW w:w=\"9000\" w:type=\"dxa\"/><w:tblBorders>");
        for side in ["top", "left", "bottom", "right", "insideH", "insideV"] {
            let _ = write!(
                self.doc,
                "<w:{side} w:val=\"single\" w:sz=\"4\" w:color=\"D9D9D9\"/>"
            );
        }
        self.doc.push_str("</w:tblBorders><w:tblCellMar><w:top w:w=\"70\" w:type=\"dxa\"/><w:left w:w=\"110\" w:type=\"dxa\"/><w:bottom w:w=\"70\" w:type=\"dxa\"/><w:right w:w=\"110\" w:type=\"dxa\"/></w:tblCellMar></w:tblPr><w:tblGrid>");
        for _ in 0..columns {
            let _ = write!(self.doc, "<w:gridCol w:w=\"{width}\"/>");
        }
        self.doc.push_str("</w:tblGrid>");
        for (index, row) in std::iter::once(head).chain(rows).enumerate() {
            if row.is_empty() {
                continue;
            }
            self.doc.push_str(if index == 0 {
                "<w:tr><w:trPr><w:tblHeader/></w:trPr>"
            } else {
                "<w:tr>"
            });
            for cell in 0..columns {
                let _ = write!(
                    self.doc,
                    "<w:tc><w:tcPr><w:tcW w:w=\"{width}\" w:type=\"dxa\"/>{}</w:tcPr>",
                    if index == 0 {
                        "<w:shd w:fill=\"E6EEF2\"/>"
                    } else {
                        ""
                    }
                );
                self.paragraph(
                    if index == 0 { "TableHeader" } else { "Normal" },
                    row.get(cell).map_or(&[], Vec::as_slice),
                    None,
                );
                self.doc.push_str("</w:tc>");
            }
            self.doc.push_str("</w:tr>");
        }
        self.doc.push_str("</w:tbl>");
    }

    fn numbering(&self, ns: &str) -> String {
        let mut xml = format!("{XML}<w:numbering xmlns:w=\"{ns}\">");
        for (id, ordered) in [(0, false), (1, true)] {
            let _ = write!(
                xml,
                "<w:abstractNum w:abstractNumId=\"{id}\"><w:multiLevelType w:val=\"multilevel\"/>"
            );
            for level in 0..9 {
                let indent = (level + 1) * 350;
                let value = if ordered {
                    format!("%{}.", level + 1)
                } else {
                    "•".into()
                };
                let _ = write!(xml, "<w:lvl w:ilvl=\"{level}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{}\"/><w:lvlText w:val=\"{value}\"/><w:lvlJc w:val=\"left\"/><w:pPr><w:ind w:left=\"{indent}\" w:hanging=\"300\"/></w:pPr></w:lvl>", if ordered { "decimal" } else { "bullet" });
            }
            xml.push_str("</w:abstractNum>");
        }
        for (index, &(ordered, level, start)) in self.lists.iter().enumerate() {
            let _ = write!(xml, "<w:num w:numId=\"{}\"><w:abstractNumId w:val=\"{}\"/><w:lvlOverride w:ilvl=\"{level}\"><w:startOverride w:val=\"{}\"/></w:lvlOverride></w:num>", index + 1, u8::from(ordered), start.min(i32::MAX as u64));
        }
        xml.push_str("</w:numbering>");
        xml
    }
}

fn docx(out: impl Write + Seek, doc: &WritingDocument, blocks: &[Block]) -> Result<()> {
    const WORD: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    const REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    const TYPE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let mut word = Word {
        doc: format!("{XML}<w:document xmlns:w=\"{WORD}\" xmlns:r=\"{TYPE}\"><w:body>"),
        links: vec![],
        lists: vec![],
    };
    word.blocks(blocks, 0, false, None);
    if blocks.is_empty() {
        word.doc.push_str("<w:p/>");
    }
    word.doc.push_str("<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/><w:pgMar w:top=\"1417\" w:right=\"1417\" w:bottom=\"1417\" w:left=\"1417\"/></w:sectPr></w:body></w:document>");
    let types = format!(
        r#"{XML}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/></Types>"#
    );
    let root_rels = format!(
        r#"{XML}<Relationships xmlns="{REL}"><Relationship Id="main" Type="{TYPE}/officeDocument" Target="word/document.xml"/><Relationship Id="core" Type="{REL}/metadata/core-properties" Target="docProps/core.xml"/></Relationships>"#
    );
    let mut document_rels = format!(
        r#"{XML}<Relationships xmlns="{REL}"><Relationship Id="style" Type="{TYPE}/styles" Target="styles.xml"/><Relationship Id="number" Type="{TYPE}/numbering" Target="numbering.xml"/>"#
    );
    for (index, link) in word.links.iter().enumerate() {
        let _ = write!(
            document_rels,
            r#"<Relationship Id="link{}" Type="{TYPE}/hyperlink" Target="{}" TargetMode="External"/>"#,
            index + 1,
            xml(link)
        );
    }
    document_rels.push_str("</Relationships>");
    let locale = if doc.info.language == "en" {
        "en-US"
    } else {
        "ru-RU"
    };
    let mut styles = format!(
        r#"{XML}<w:styles xmlns:w="{WORD}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/><w:lang w:val="{locale}"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="140" w:line="288" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>"#
    );
    for level in 1..=6 {
        let size = (36 - level * 2).max(24);
        let _ = write!(
            styles,
            r#"<w:style w:type="paragraph" w:styleId="Heading{level}"><w:name w:val="heading {level}"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="300" w:after="130"/><w:outlineLvl w:val="{}"/></w:pPr><w:rPr><w:b/><w:color w:val="000000"/><w:sz w:val="{size}"/></w:rPr></w:style>"#,
            level - 1
        );
    }
    styles.push_str(r#"<w:style w:type="paragraph" w:styleId="Quote"><w:name w:val="Quote"/><w:basedOn w:val="Normal"/><w:pPr><w:ind w:left="450"/></w:pPr><w:rPr><w:i/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Code"><w:name w:val="Code"/><w:basedOn w:val="Normal"/><w:rPr><w:rFonts w:ascii="Courier New" w:hAnsi="Courier New"/><w:sz w:val="22"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="TableHeader"><w:name w:val="Table Header"/><w:basedOn w:val="Normal"/><w:rPr><w:b/></w:rPr></w:style><w:style w:type="character" w:styleId="Hyperlink"><w:name w:val="Hyperlink"/><w:rPr><w:color w:val="245A97"/><w:u w:val="single"/></w:rPr></w:style></w:styles>"#);
    let core = format!(
        r#"{XML}<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>{}</dc:title><dc:creator>{}</dc:creator><dc:language>{locale}</dc:language></cp:coreProperties>"#,
        xml(&doc.info.title),
        xml(&doc.info.author)
    );
    let numbering = word.numbering(WORD);
    let mut zip = ZipWriter::new(out);
    for (name, content) in [
        ("[Content_Types].xml", &types),
        ("_rels/.rels", &root_rels),
        ("docProps/core.xml", &core),
        ("word/document.xml", &word.doc),
        ("word/styles.xml", &styles),
        ("word/numbering.xml", &numbering),
        ("word/_rels/document.xml.rels", &document_rels),
    ] {
        zip_part(&mut zip, name, content, CompressionMethod::Deflated)?;
    }
    zip.finish()?;
    Ok(())
}
