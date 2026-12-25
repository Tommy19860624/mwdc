//! 版本链：把“设计文档.doc / 设计文档-v1.doc / 设计文档-v1.1.doc”认成一组（设计文档 6.11）。
//! 纯函数实现，不做任何文件操作，也不改索引；只负责“认出来、排好序”。

use std::collections::HashMap;

use serde::Serialize;

use crate::models::FileItem;

#[derive(Debug, Clone, Serialize)]
pub struct VersionEntry {
    pub item: FileItem,
    /// 解析出的版本标记，例如 "1"、"1.1"、"终版"、"副本"；原版为 "-"
    pub version: String,
    /// 与组内最新一份内容是否一致（两者都有哈希才判定）
    pub same_content: bool,
    /// 这一份的内容哈希（没有算过时为空串）。整理页合并“重复 + 版本”时按它判内容是否一致。
    pub hash: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct VersionGroup {
    pub key: String,
    pub stem: String,
    pub ext: String,
    pub count: i64,
    /// 单组展示上限之外还剩多少份（设计文档 6.11.1）
    pub hidden: i64,
    pub total_size: i64,
    pub latest_time: String,
    pub strict: bool,
    pub items: Vec<VersionEntry>,
}

/// 单组最多铺多少份：同名堆几百份的情况不少，界面一次铺满只会把滚动条拖成细线
const PER_GROUP: usize = 60;

const SEPARATORS: [char; 4] = [' ', '-', '_', '·'];

/// 把文件名拆成 (stem, 版本标记)。只剥尾部标记，最多剥三层，避免把真正名字里的词吃掉。
pub fn split_version(file_name: &str) -> (String, Option<String>) {
    let mut base = match file_name.rsplit_once('.') {
        Some((head, _)) => head.to_string(),
        None => file_name.to_string(),
    };
    let mut version: Option<String> = None;

    for _ in 0..3 {
        let trimmed = base
            .trim_end_matches([' ', '-', '_', '·', '.'])
            .to_string();
        if trimmed.is_empty() {
            break;
        }
        if let Some((head, tag)) = take_paren(&trimmed) {
            version.get_or_insert(tag);
            base = head;
            continue;
        }
        if let Some((head, tag)) = take_date(&trimmed) {
            version.get_or_insert(tag);
            base = head;
            continue;
        }
        if let Some((head, tag)) = take_version_token(&trimmed) {
            version.get_or_insert(tag);
            base = head;
            continue;
        }
        if let Some((head, tag)) = take_word(&trimmed) {
            version.get_or_insert(tag);
            base = head;
            continue;
        }
        break;
    }

    let stem = base
        .trim_end_matches([' ', '-', '_', '·', '.'])
        .trim()
        .to_string();
    let stem = if stem.is_empty() {
        file_name.to_string()
    } else {
        stem
    };
    (stem, version)
}

/// “设计文档(2)” → ("设计文档", "2")
/// 括号可能是全角的“（）”，字节宽度是 3，绝不能按“左括号 +1 / 末尾 -1”去切字符串——
/// 那样会切在字符中间直接 panic（整个进程闪退），这里一律按字符边界算。
fn take_paren(text: &str) -> Option<(String, String)> {
    let trimmed = text.trim_end();
    let (close_idx, close_ch) = trimmed.char_indices().next_back()?;
    if close_ch != ')' && close_ch != '）' {
        return None;
    }
    let (open_idx, open_ch) = trimmed[..close_idx]
        .char_indices()
        .rev()
        .find(|(_, c)| *c == '(' || *c == '（')?;
    let inner = &trimmed[open_idx + open_ch.len_utf8()..close_idx];
    if inner.is_empty() || !inner.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((trimmed[..open_idx].to_string(), inner.to_string()))
}

/// “报价单-20250101” → ("报价单", "20250101")；含 2025-01-01
fn take_date(text: &str) -> Option<(String, String)> {
    if let Some(tail) = tail_ascii_digits(text, 8) {
        let head = &text[..text.len() - 8];
        if head.is_empty() || head.ends_with(SEPARATORS) || head.ends_with('.') {
            return Some((head.to_string(), tail.to_string()));
        }
    }
    if let Some(tail) = tail_ascii_digits(text, 10) {
        let chars: Vec<char> = tail.chars().collect();
        if chars[4] == '-'
            && chars[7] == '-'
            && chars
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != 4 && *i != 7)
                .all(|(_, c)| c.is_ascii_digit())
        {
            let head = &text[..text.len() - 10];
            if head.is_empty() || head.ends_with(SEPARATORS) {
                return Some((head.to_string(), tail.to_string()));
            }
        }
    }
    None
}

/// 取末尾 n 个纯数字字符；中文名字的字节边界不齐时直接判为不匹配，不能硬切片。
fn tail_ascii_digits(text: &str, n: usize) -> Option<&str> {
    if text.len() < n {
        return None;
    }
    let start = text.len() - n;
    if !text.is_char_boundary(start) {
        return None;
    }
    let tail = &text[start..];
    if tail.chars().all(|c| c.is_ascii_digit()) {
        Some(tail)
    } else {
        None
    }
}

/// “设计文档-v1.1” → ("设计文档", "1.1")；“设计文档 rev A” → ("设计文档", "A")
fn take_version_token(text: &str) -> Option<(String, String)> {
    // 分隔符里有 '·'（2 字节），必须按字符长度向后跳，不能写死 +1，否则切在字符中间会 panic
    let (cut, sep) = text
        .char_indices()
        .rev()
        .find(|(_, c)| SEPARATORS.contains(c))?;
    let head = &text[..cut];
    let token = text[cut + sep.len_utf8()..].trim();
    if head.is_empty() || token.is_empty() {
        return None;
    }

    let lower = token.to_lowercase();
    if let Some(rest) = lower.strip_prefix('v') {
        if is_version_number(rest) {
            return Some((head.to_string(), rest.to_string()));
        }
    }
    if let Some(rest) = lower.strip_prefix("rev") {
        let rest = rest.trim_start_matches(['-', '_', ' ']);
        if !rest.is_empty() && rest.len() <= 3 && rest.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Some((head.to_string(), rest.to_string()));
        }
    }
    if let Some(rest) = lower.strip_prefix('r') {
        if !rest.is_empty() && rest.len() <= 2 && rest.chars().all(|c| c.is_ascii_digit()) {
            return Some((head.to_string(), rest.to_string()));
        }
    }
    if let Some(rest) = token.strip_suffix('版') {
        if rest.chars().count() == 1 && rest.chars().all(|c| c.is_ascii_alphabetic()) {
            return Some((head.to_string(), rest.to_uppercase()));
        }
    }
    None
}

fn is_version_number(text: &str) -> bool {
    let mut seen = 0;
    for part in text.split('.') {
        if part.is_empty() || !part.chars().all(|c| c.is_ascii_digit()) {
            return false;
        }
        seen += 1;
        if seen > 2 {
            return false;
        }
    }
    seen >= 1
}

/// “设计文档-终版” → ("设计文档", "终版")
fn take_word(text: &str) -> Option<(String, String)> {
    const WORDS: [(&str, &str); 7] = [
        ("终版", "终版"),
        ("定稿", "定稿"),
        ("最终", "最终"),
        ("副本", "副本"),
        ("拷贝", "拷贝"),
        ("final", "final"),
        ("copy", "copy"),
    ];
    let lower = text.to_lowercase();
    for (suffix, label) in WORDS {
        if lower.ends_with(suffix) {
            let head_len = text.len() - suffix.len();
            if head_len == 0 || !text.is_char_boundary(head_len) {
                continue;
            }
            let head = &text[..head_len];
            if head.ends_with(SEPARATORS) {
                return Some((
                    head.trim_end_matches(SEPARATORS).to_string(),
                    label.to_string(),
                ));
            }
        }
    }
    None
}

/// 版本号排序权重：无版本 < 数字版本 < 文字版本
fn version_rank(version: &str) -> (i32, i64, i64) {
    if version == "-" || version.is_empty() {
        return (0, 0, 0);
    }
    if version.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false) {
        return number_rank(version);
    }
    (2, 0, 0)
}

fn number_rank(text: &str) -> (i32, i64, i64) {
    let mut parts = text.split('.');
    let major = parts.next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
    (1, major, minor)
}

/// 版本键：基名（去掉版本标记）+ 扩展名，统一小写。同名文件与历史版本都按它归组。
pub fn base_key(file_name: &str, extension: &str) -> String {
    let (stem, _) = split_version(file_name);
    format!("{}|{}", stem.to_lowercase(), extension.to_ascii_lowercase())
}

/// 同名 / 版本兄弟的内存索引（设计文档 6.11.3、6.11.4）：
/// 扫描完或增删改后重建一次，右键时只做 HashMap 查询，微秒级。
/// 只存 Id 与两个键，不存文件详情，几十万条也只是一张 Id 表。
#[derive(Default)]
pub struct SiblingIndex {
    /// 文件名（小写）→ 文件 Id
    names: HashMap<String, Vec<i64>>,
    /// 版本键 → 文件 Id
    keys: HashMap<String, Vec<i64>>,
    /// Id → (文件名小写, 版本键)
    meta: HashMap<i64, (String, String)>,
}

impl SiblingIndex {
    pub fn build(rows: Vec<(i64, String, String)>) -> Self {
        let mut index = SiblingIndex::default();
        index.names.reserve(rows.len());
        index.keys.reserve(rows.len());
        index.meta.reserve(rows.len());
        for (id, name, ext) in rows {
            let lower = name.to_lowercase();
            let key = base_key(&name, &ext);
            index.names.entry(lower.clone()).or_default().push(id);
            index.keys.entry(key.clone()).or_default().push(id);
            index.meta.insert(id, (lower, key));
        }
        index
    }

    pub fn len(&self) -> usize {
        self.meta.len()
    }

    /// (同名份数, 版本兄弟份数)，都不含自己
    pub fn counts(&self, id: i64) -> (usize, usize) {
        let Some((name, key)) = self.meta.get(&id) else {
            return (0, 0);
        };
        let same = self
            .names
            .get(name)
            .map(|v| v.iter().filter(|x| **x != id).count())
            .unwrap_or(0);
        let versions = self
            .keys
            .get(key)
            .map(|v| v.iter().filter(|x| **x != id).count())
            .unwrap_or(0);
        (same, versions)
    }

    pub fn same_name_ids(&self, id: i64, limit: usize) -> Vec<i64> {
        let Some((name, _)) = self.meta.get(&id) else {
            return Vec::new();
        };
        self.names
            .get(name)
            .map(|v| {
                v.iter()
                    .filter(|x| **x != id)
                    .take(limit)
                    .copied()
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 这一份所在的版本键下所有 Id（含自己）
    pub fn version_ids(&self, id: i64, limit: usize) -> Vec<i64> {
        let Some((_, key)) = self.meta.get(&id) else {
            return Vec::new();
        };
        self.keys
            .get(key)
            .map(|v| v.iter().take(limit).copied().collect())
            .unwrap_or_default()
    }
}

/// 单条版本链：只给右键的历史版本弹框用（设计文档 6.11.2）。
/// 不做内容一致性判定（那要额外读哈希），只把版本标记与顺序排好。
pub fn chain(items: Vec<FileItem>) -> Vec<VersionEntry> {
    let mut entries: Vec<(FileItem, String)> = items
        .into_iter()
        .map(|item| {
            let (_, version) = split_version(&item.file_name);
            (item, version.unwrap_or_default())
        })
        .collect();
    entries.sort_by(|a, b| {
        version_rank(&a.1)
            .cmp(&version_rank(&b.1))
            .then_with(|| {
                a.0.update_time
                    .as_deref()
                    .unwrap_or("")
                    .cmp(b.0.update_time.as_deref().unwrap_or(""))
            })
            .then_with(|| a.0.current_path.cmp(&b.0.current_path))
    });
    entries.truncate(PER_GROUP);
    entries
        .into_iter()
        .map(|(item, version)| VersionEntry {
            version: if version.is_empty() {
                "-".to_string()
            } else {
                version
            },
            same_content: false,
            hash: String::new(),
            item,
        })
        .collect()
}

/// 分组：stem + 扩展名相同、且组内至少两份文件才输出
pub fn group(rows: Vec<(FileItem, String)>, limit: i64) -> Vec<VersionGroup> {    let mut buckets: HashMap<String, Vec<(FileItem, String, String)>> = HashMap::new();
    for (item, hash) in rows {
        let (stem, version) = split_version(&item.file_name);
        let ext = item.extension.to_ascii_lowercase();
        let key = format!("{}|{}", stem.to_lowercase(), ext);
        buckets
            .entry(key)
            .or_default()
            .push((item, version.unwrap_or_default(), hash));
    }

    let mut out: Vec<VersionGroup> = Vec::new();
    for (key, mut entries) in buckets {
        if entries.len() < 2 {
            continue;
        }
        let strict = entries.iter().any(|(_, v, _)| !v.is_empty());
        entries.sort_by(|a, b| {
            version_rank(&a.1)
                .cmp(&version_rank(&b.1))
                .then_with(|| {
                    a.0.update_time
                        .as_deref()
                        .unwrap_or("")
                        .cmp(b.0.update_time.as_deref().unwrap_or(""))
                })
                .then_with(|| a.0.current_path.cmp(&b.0.current_path))
        });
        // 最新一份：修改时间最大且有哈希者，作为“内容是否一致”的参照
        let latest_hash = entries
            .iter()
            .filter(|(_, _, h)| !h.is_empty())
            .max_by(|a, b| {
                a.0.update_time
                    .as_deref()
                    .unwrap_or("")
                    .cmp(b.0.update_time.as_deref().unwrap_or(""))
            })
            .map(|(_, _, h)| h.clone())
            .unwrap_or_default();

        let mut items = Vec::new();
        let mut total_size = 0i64;
        let mut latest_time = String::new();
        for (item, version, hash) in entries {
            total_size += item.file_size;
            let time = item.update_time.clone().unwrap_or_default();
            if time > latest_time {
                latest_time = time;
            }
            let same_content = !hash.is_empty() && !latest_hash.is_empty() && hash == latest_hash;
            items.push(VersionEntry {
                hash: hash.clone(),
                version: if version.is_empty() {
                    "-".to_string()
                } else {
                    version
                },
                same_content,
                item,
            });
        }
        let count = items.len() as i64;
        let hidden = if items.len() > PER_GROUP {
            (items.len() - PER_GROUP) as i64
        } else {
            0
        };
        if items.len() > PER_GROUP {
            items.truncate(PER_GROUP);
        }
        let (stem, ext) = match key.split_once('|') {
            Some((s, e)) => (s.to_string(), e.to_string()),
            None => (key.clone(), String::new()),
        };
        out.push(VersionGroup {
            key,
            stem,
            ext,
            count,
            hidden,
            total_size,
            latest_time,
            strict,
            items,
        });
    }

    // 严格组优先，其次按占用与份数
    out.sort_by(|a, b| {
        b.strict
            .cmp(&a.strict)
            .then_with(|| b.total_size.cmp(&a.total_size))
            .then_with(|| b.count.cmp(&a.count))
    });
    if limit > 0 && out.len() > limit as usize {
        out.truncate(limit as usize);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_common_version_suffixes() {
        assert_eq!(split_version("设计文档.doc"), ("设计文档".into(), None));
        assert_eq!(
            split_version("设计文档-v1.doc"),
            ("设计文档".into(), Some("1".into()))
        );
        assert_eq!(
            split_version("设计文档-v1.1.docx"),
            ("设计文档".into(), Some("1.1".into()))
        );
        assert_eq!(
            split_version("设计文档(2).doc"),
            ("设计文档".into(), Some("2".into()))
        );
        assert_eq!(
            split_version("设计文档-终版.doc"),
            ("设计文档".into(), Some("终版".into()))
        );
        assert_eq!(
            split_version("报价单-20250101.xlsx"),
            ("报价单".into(), Some("20250101".into()))
        );
        // 名字里带 v 但不是版本标记时不能吃掉
        assert_eq!(split_version("vue入门.md"), ("vue入门".into(), None));
    }

    fn item(name: &str, time: &str) -> FileItem {
        FileItem {
            id: 1,
            file_name: name.into(),
            extension: name.rsplit('.').next().unwrap_or("").into(),
            current_path: format!("C:\\tmp\\{}", name),
            parent_path: "C:\\tmp".into(),
            file_size: 10,
            create_time: None,
            update_time: Some(time.into()),
            access_time: None,
            file_type: "word".into(),
            is_directory: false,
            drive: "C".into(),
        }
    }

    #[test]
    fn groups_same_stem_and_orders_by_version() {
        let rows = vec![
            (item("设计文档-v1.1.doc", "2024-01-03"), "aaa".to_string()),
            (item("设计文档.doc", "2024-01-01"), "bbb".to_string()),
            (item("设计文档-v1.doc", "2024-01-02"), "aaa".to_string()),
            (item("无关文件.doc", "2024-01-01"), "ccc".to_string()),
        ];
        let groups = group(rows, 10);
        assert_eq!(groups.len(), 1);
        let g = &groups[0];
        assert_eq!(g.count, 3);
        assert_eq!(g.hidden, 0);
        assert!(g.strict);
        assert_eq!(g.items[0].version, "-");
        assert_eq!(g.items[1].version, "1");
        assert_eq!(g.items[2].version, "1.1");
        assert!(g.items[1].same_content);
        assert!(g.items[2].same_content);
        assert!(!g.items[0].same_content);
    }

    // 回归：全角括号与 '·' 是多字节字符，切字符串必须按字符边界，切错会 panic 把整个进程带走
    #[test]
    fn split_version_handles_multibyte_markers() {
        assert_eq!(
            split_version("检验计划模版（2）.xlsx"),
            ("检验计划模版".into(), Some("2".into()))
        );
        assert_eq!(
            split_version("方案·v2.docx"),
            ("方案".into(), Some("2".into()))
        );
        assert_eq!(
            split_version("设计文档·终版.doc"),
            ("设计文档".into(), Some("终版".into()))
        );
        // 括号里不是纯数字时不动它，也不能崩
        assert_eq!(
            split_version("检验计划模版-最终版(V1.2).xlsx"),
            ("检验计划模版-最终版(V1.2)".into(), None)
        );
    }
}
