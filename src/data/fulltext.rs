//! 全文检索的正文抽取（设计文档 6.12）
//!
//! 首期只处理纯文本与 Office Open XML 三类文档：它们都是“压缩包 + XML”，
//! 解压读 XML 再抽文字即可，不需要重型解析库。
//! PDF 留到二期（设计文档 6.12 已写明）。

use std::io::Read;

/// 单文件最多抽多少字符：宁可漏掉长文末尾，也不让数据库膨胀
const MAX_CHARS: usize = 60_000;
/// 纯文本最多读多少字节
const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;

pub const TEXT_EXTS: &[&str] = &[
    "txt", "md", "csv", "log", "json", "xml", "htm", "html", "yml", "yaml", "ini", "sql",
];
pub const OFFICE_EXTS: &[&str] = &["docx", "xlsx", "pptx"];

/// 当前能抽取正文的扩展名（不带点、小写）
pub fn supported_exts() -> Vec<String> {
    TEXT_EXTS
        .iter()
        .chain(OFFICE_EXTS.iter())
        .map(|s| s.to_string())
        .collect()
}

#[allow(dead_code)]
pub fn is_supported(ext: &str) -> bool {
    let ext = ext.to_ascii_lowercase();
    TEXT_EXTS.contains(&ext.as_str()) || OFFICE_EXTS.contains(&ext.as_str())
}

/// 抽正文；返回 None 表示这个文件抽不出可用文本（调用方只需记状态，不必重试）
pub fn extract(path: &str, ext: &str) -> Option<String> {
    let ext = ext.to_ascii_lowercase();
    let text = if TEXT_EXTS.contains(&ext.as_str()) {
        read_text(path)?
    } else if OFFICE_EXTS.contains(&ext.as_str()) {
        read_ooxml(path, &ext)?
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
        match ext {
            "docx" => out.push_str(&collect_tag_text(&xml, "w:t")),
            "xlsx" => out.push_str(&collect_tag_text(&xml, "t")),
            "pptx" => out.push_str(&collect_tag_text(&xml, "a:t")),
            _ => {}
        }
        out.push(' ');
    }
    Some(out)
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

/// 统一空白、去掉控制字符，并按字符数截断
fn normalize(input: &str) -> String {
    let mut out = String::with_capacity(input.len().min(MAX_CHARS * 4));
    let mut last_space = false;
    let mut count = 0usize;
    for ch in input.chars() {
        let ch = match ch {
            '\n' | '\r' | '\t' | '\u{0}' => ' ',
            c if c.is_control() => continue,
            c => c,
        };
        if ch == ' ' {
            if last_space {
                continue;
            }
            last_space = true;
        } else {
            last_space = false;
        }
        out.push(ch);
        count += 1;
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
        assert_eq!(normalize("a\n\n  b\tc"), "a b c");
    }

    #[test]
    fn supported_list_covers_text_and_office() {
        assert!(is_supported("DOCX"));
        assert!(is_supported("md"));
        assert!(!is_supported("pdf"));
    }
}
