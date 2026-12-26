//! 全文检索的正文抽取（设计文档 6.12）
//!
//! 三类来源：
//! 1. 纯文本：直接按字节读，保留换行；
//! 2. Office Open XML（docx/xlsx/pptx）：本质是"压缩包 + XML"，解压读 XML 抽文字；
//! 3. PDF 与图片：走 Windows 自带的渲染 + OCR（见 `pdf_ocr`），电子版与扫描版同一套。
//!
//! 正文一律按段落落库（段落之间 `\n`），命中上下文才能按段开窗口。

use std::io::Read;

/// 单文件最多抽多少字符：宁可漏掉长文末尾，也不让数据库膨胀
const MAX_CHARS: usize = 60_000;
/// 纯文本最多读多少字节
const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;

pub const TEXT_EXTS: &[&str] = &[
    "txt", "md", "csv", "log", "json", "xml", "htm", "html", "yml", "yaml", "ini", "sql",
];
pub const OFFICE_EXTS: &[&str] = &["docx", "xlsx", "pptx"];
/// PDF 走 Windows.Data.Pdf 渲染 + OCR
pub const PDF_EXTS: &[&str] = &["pdf"];
/// 图片走 OCR（默认关闭，配置项 ocrImages 打开后才进队列）
pub const IMAGE_EXTS: &[&str] = &[
    "jpg", "jpeg", "png", "bmp", "gif", "webp", "tif", "tiff",
];

/// 当前能抽取正文的扩展名（不带点、小写）。
/// `with_pdf` / `with_images` 是两个重活开关，关掉就从白名单里去掉，队列与进度环的口径一起变。
pub fn supported_exts_with(with_pdf: bool, with_images: bool) -> Vec<String> {
    let mut list: Vec<String> = TEXT_EXTS
        .iter()
        .chain(OFFICE_EXTS.iter())
        .map(|s| s.to_string())
        .collect();
    if with_pdf {
        list.extend(PDF_EXTS.iter().map(|s| s.to_string()));
    }
    if with_images {
        list.extend(IMAGE_EXTS.iter().map(|s| s.to_string()));
    }
    list
}

/// 默认口径：文本 + Office + PDF（不含图片）
pub fn supported_exts() -> Vec<String> {
    supported_exts_with(true, false)
}

#[allow(dead_code)]
pub fn is_supported(ext: &str) -> bool {
    let ext = ext.to_ascii_lowercase();
    TEXT_EXTS.contains(&ext.as_str())
        || OFFICE_EXTS.contains(&ext.as_str())
        || PDF_EXTS.contains(&ext.as_str())
        || IMAGE_EXTS.contains(&ext.as_str())
}

/// 抽正文；返回 None 表示这个文件抽不出可用文本（调用方只需记状态，不必重试）
pub fn extract(path: &str, ext: &str) -> Option<String> {
    let ext = ext.to_ascii_lowercase();
    let text = if TEXT_EXTS.contains(&ext.as_str()) {
        read_text(path)?
    } else if OFFICE_EXTS.contains(&ext.as_str()) {
        read_ooxml(path, &ext)?
    } else if PDF_EXTS.contains(&ext.as_str()) {
        read_pdf(path)?
    } else if IMAGE_EXTS.contains(&ext.as_str()) {
        read_image(path)?
    } else {
        return None;
    };
    let cleaned = normalize(&text);
    if cleaned.trim().is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

#[cfg(windows)]
fn read_pdf(path: &str) -> Option<String> {
    crate::data::pdf_ocr::extract_pdf(path, MAX_CHARS)
}

#[cfg(not(windows))]
fn read_pdf(_path: &str) -> Option<String> {
    None
}

#[cfg(windows)]
fn read_image(path: &str) -> Option<String> {
    crate::data::pdf_ocr::extract_image(path)
}

#[cfg(not(windows))]
fn read_image(_path: &str) -> Option<String> {
    None
}

fn read_text(path: &str) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut buffer = vec![0u8; MAX_TEXT_BYTES];
    let mut total = 0usize;
    loop {
        if total >= buffer.len() {
            break;
        }
        match file.read(&mut buffer[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(_) => return None,
        }
    }
    buffer.truncate(total);
    let text = String::from_utf8_lossy(&buffer).to_string();
    // 二进制误判：替换字符占比过高说明不是文本，别把乱码塞进索引
    let bad = text.matches('\u{FFFD}').count();
    if total > 0 && bad * 20 > text.chars().count().max(1) {
        return None;
    }
    Some(text)
}

fn read_ooxml(path: &str, ext: &str) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut zip = zip::ZipArchive::new(file).ok()?;
    let mut out = String::new();
    let names: Vec<String> = zip.file_names().map(|s| s.to_string()).collect();
    for name in names {
        let wanted = match ext {
            // docx：正文
            "docx" => name == "word/document.xml",
            // xlsx：共享字符串表 + 各工作表里的行内字符串
            "xlsx" => name == "xl/sharedStrings.xml" || name.starts_with("xl/worksheets/sheet"),
            // pptx：每一页
            "pptx" => name.starts_with("ppt/slides/slide") && name.ends_with(".xml"),
            _ => false,
        };
        if !wanted {
            continue;
        }
        if out.chars().count() >= MAX_CHARS {
            break;
        }
        let mut entry = match zip.by_name(&name) {
            Ok(e) => e,
            Err(_) => continue,
        };
        // 单个部件超过 8MB 直接跳过：正常文档的 XML 不会这么大
        if entry.size() > 8 * 1024 * 1024 {
            continue;
        }
        let mut xml = String::new();
        if entry.read_to_string(&mut xml).is_err() {
            continue;
        }
        // 一律按"段落"落库（段落之间用 \n）：命中上下文要按段落取前后几段，
        // 以前全篇压成一行，只能给字符窗口
        match ext {
            "docx" => out.push_str(&collect_docx_paragraphs(&xml)),
            "xlsx" => out.push_str(&collect_rows(&xml)),
            "pptx" => out.push_str(&collect_tag_text(&xml, "a:t").trim()),
            _ => {}
        }
        out.push('\n');
    }
    Some(out)
}

/// docx：以 `</w:p>` 为段落边界。表格单元格同在一个 w:p 里，抽出来用空格相连，保持"一行表格"的观感。
fn collect_docx_paragraphs(xml: &str) -> String {
    let mut out = String::new();
    for seg in xml.split("</w:p>") {
        let text = collect_tag_text(seg, "w:t");
        let text = text.trim();
        if !text.is_empty() {
            out.push_str(text);
            out.push('\n');
        }
    }
    out
}

/// xlsx：共享字符串每个 `<si>` 一段；工作表按 `</row>` 一行一段。
fn collect_rows(xml: &str) -> String {
    let mut out = String::new();
    for seg in xml.split("</si>") {
        let text = collect_tag_text(seg, "t");
        let text = text.trim();
        if !text.is_empty() {
            out.push_str(text);
            out.push('\n');
        }
    }
    for seg in xml.split("</row>") {
        let mut row = collect_tag_text(seg, "v");
        if row.trim().is_empty() {
            row = collect_tag_text(seg, "t");
        }
        let row = row.trim();
        if !row.is_empty() {
            out.push_str(row);
            out.push('\n');
        }
    }
    out
}

/// 取 `<tag ...>文字</tag>` 里的文字，忽略属性。
/// 只认标签名精确匹配，避免 `<t` 命中 `<tbl>` 这类前缀相同的标签。
fn collect_tag_text(xml: &str, tag: &str) -> String {
    let mut out = String::new();
    let close = format!("</{}>", tag);
    let mut rest = xml;
    loop {
        let Some(pos) = rest.find('<') else { break };
        let after = &rest[pos..];
        let Some(name_end) = after
            .get(1..1 + tag.len())
            .filter(|name| name.eq_ignore_ascii_case(tag))
            .map(|_| 1 + tag.len())
        else {
            rest = &after[1..];
            continue;
        };
        let next = after[name_end..].chars().next();
        if !matches!(next, Some('>') | Some(' ') | Some('/')) {
            rest = &after[name_end..];
            continue;
        }
        let Some(gt) = after.find('>') else { break };
        let body = &after[gt + 1..];
        // 自闭合标签没有正文
        if after[..gt].ends_with('/') {
            rest = body;
            continue;
        }
        let Some(end) = body.find(&close) else { break };
        out.push_str(&decode_entities(&body[..end]));
        out.push(' ');
        rest = &body[end + close.len()..];
    }
    out
}

fn decode_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    input
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// OCR 出来的中文常常是"封 装 须 知"这种字间带空格的形态，
/// 搜索是按连续子串匹配的，必须把两个汉字之间的空格去掉
fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x3400..=0x4DBF      // 扩展 A
        | 0x4E00..=0x9FFF    // 基本区
        | 0xF900..=0xFAFF    // 兼容汉字
    )
}

/// 统一空白：制表/连续空格压成一个空格，但**保留换行**（段落边界要留着给"命中上下文"用），
/// 连续空行压成一行，汉字之间的空格去掉（OCR 产物），最后按字符数截断
fn normalize(input: &str) -> String {
    let mut out = String::with_capacity(input.len().min(MAX_CHARS * 4));
    let mut last_space = false;
    let mut last_newline = true; // 开头不留空行
    let mut last_char = '\0';
    let mut count = 0usize;
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        let ch = match ch {
            '\r' => '\n',
            '\t' | '\u{0}' => ' ',
            c if c.is_control() && c != '\n' => continue,
            c => c,
        };
        if ch == '\n' {
            if last_newline {
                continue;
            }
            // 去掉行尾多余空格再换行
            while out.ends_with(' ') {
                out.pop();
                count = count.saturating_sub(1);
            }
            out.push('\n');
            last_newline = true;
            last_space = false;
            last_char = '\n';
            count += 1;
        } else if ch == ' ' {
            if last_space || last_newline {
                continue;
            }
            // OCR 中文在字间插空格：两侧都是汉字就丢掉这个空格，否则搜不到连续词
            let next_is_cjk = chars.peek().copied().map(is_cjk).unwrap_or(false);
            if is_cjk(last_char) && next_is_cjk {
                continue;
            }
            last_space = true;
            out.push(' ');
            count += 1;
            last_char = ' ';
        } else {
            last_space = false;
            last_newline = false;
            out.push(ch);
            count += 1;
            last_char = ch;
        }
        if count >= MAX_CHARS {
            break;
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_text_from_xml_tags_only() {
        let xml = r#"<w:document><w:body><w:tbl><w:t xml:space="preserve">表格</w:t></w:tbl><w:p><w:t>第一段</w:t></w:p><w:p><w:t>第二段</w:t></w:p></w:body></w:document>"#;
        let text = collect_tag_text(xml, "w:t");
        assert!(text.contains("表格"));
        assert!(text.contains("第一段"));
        assert!(text.contains("第二段"));
        assert!(!text.contains("w:p"));
    }

    #[test]
    fn decodes_entities_and_collapses_whitespace() {
        assert_eq!(decode_entities("a &amp; b &lt;c&gt;"), "a & b <c>");
        // 空格与制表折叠，但换行要留着（段落边界供命中上下文使用）
        assert_eq!(normalize("a\n\n  b\tc"), "a\nb c");
        assert_eq!(normalize("第一段\r\n\r\n第二段"), "第一段\n第二段");
        // OCR 产物：汉字之间的空格要去掉，英文单词之间的要留着
        assert_eq!(normalize("封 装 须 知 Hello World"), "封装须知 Hello World");
        assert_eq!(normalize("设备 清单：25MN 液压机"), "设备清单：25MN 液压机");
    }

    #[test]
    fn docx_paragraphs_keep_line_breaks() {        let xml = r#"<w:body><w:p><w:r><w:t>设备清单</w:t></w:r></w:p><w:p><w:r><w:t>第二段</w:t></w:r></w:p></w:body>"#;
        let text = normalize(&collect_docx_paragraphs(xml));
        let paras: Vec<&str> = text.split('\n').collect();
        assert_eq!(paras, vec!["设备清单", "第二段"]);
    }

    #[test]
    fn supported_list_covers_text_and_office() {
        assert!(is_supported("DOCX"));
        assert!(is_supported("md"));
        assert!(!is_supported("pdf"));
    }
}
