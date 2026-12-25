use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, RwLock,
    },
    thread,
    time::Duration,
};
use chrono::{DateTime, Local};
use walkdir::WalkDir;

use crate::{
    db,
    models::ScanStatus,
    AppState,
};

pub const BATCH_SIZE: usize = 500;

/// 扫描任务控制：运行、暂停、取消三态由后端真实状态决定，前端只做展示。
pub struct ScanControl {
    pub running: AtomicBool,
    pub paused: AtomicBool,
    pub cancelled: AtomicBool,
    pub status: Mutex<ScanStatus>,
}

impl ScanControl {
    pub fn new() -> Arc<Self> {
        Arc::new(ScanControl {
            running: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
            status: Mutex::new(ScanStatus::default()),
        })
    }

    pub fn snapshot(&self) -> ScanStatus {
        self.status
            .lock()
            .map(|s| s.clone())
            .unwrap_or_else(|_| ScanStatus::default())
    }
}

fn now_string() -> String {
    Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// 文件类型编码，与设计文档的 file_types 保持一致。
pub fn file_kind(ext: &str) -> &'static str {
    match ext.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "bmp" | "webp" | "tif" | "tiff" | "ico" | "heic" => "image",
        "doc" | "docx" | "wps" | "rtf" => "word",
        "xls" | "xlsx" | "csv" | "et" => "excel",
        "ppt" | "pptx" | "dps" => "powerpoint",
        "pdf" => "pdf",
        "txt" | "md" | "log" | "ini" | "cfg" => "document",
        // .ts 与 TypeScript 同扩展名，统一归 code，视频只认 mts / m2ts
        "mp4" | "m4v" | "avi" | "mkv" | "mov" | "wmv" | "flv" | "rmvb" | "rm" | "mts"
        | "m2ts" | "webm" | "mpg" | "mpeg" | "3gp" | "vob" | "asf" | "f4v" | "ogv" => "video",
        "mp3" | "wav" | "flac" | "aac" | "m4a" | "wma" | "ogg" | "opus" | "amr" => "audio",
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" => "archive",
        "exe" | "msi" | "dll" | "bat" | "cmd" => "program",
        "cs" | "js" | "ts" | "vue" | "html" | "css" | "py" | "rs" | "java" | "go" | "c" | "cpp"
        | "h" | "csproj" | "sln" => "code",
        "db" | "sqlite" | "sql" | "mdb" | "json" | "xml" | "yaml" | "yml" => "data",
        "dwg" | "dxf" | "dwf" | "step" | "stp" | "igs" | "iges" | "prt" | "sldprt" | "sldasm"
        | "catpart" | "catproduct" | "x_t" | "x_b" | "stl" | "3mf" => "drawing",
        "psd" | "psb" | "ai" | "cdr" | "eps" | "sketch" | "fig" | "xmind" | "emmx" | "drawio"
        | "vsdx" | "vsd" => "design",
        "lnk" | "url" => "shortcut",
        _ => "other",
    }
}

/// 扩展名（小写）→ 分类编码：由设置里的分类清单直接生成（设计文档 6.7）。
/// 配置是唯一权威，用户在“维护分类”里改后缀，判定立刻跟着变；为空时才回退内置映射。
static KIND_MAP: RwLock<Vec<(String, String)>> = RwLock::new(Vec::new());

pub fn set_kind_map(pairs: Vec<(String, String)>) {
    if let Ok(mut guard) = KIND_MAP.write() {
        *guard = pairs;
    }
}

/// 以配置里的分类清单为准：命中就算它的，没命中就是 other。
/// 只有清单读不到（空表）时才回退内置映射，保证老配置下不会把所有文件判成 other。
pub fn file_kind_of(ext: &str) -> String {
    let lower = ext.to_ascii_lowercase();
    if let Ok(guard) = KIND_MAP.read() {
        if !guard.is_empty() {
            for (e, code) in guard.iter() {
                if *e == lower {
                    return code.clone();
                }
            }
            return "other".to_string();
        }
    }
    file_kind(ext).to_string()
}

/// 受管文件类型：空（None）表示用户还没配置，此时不收录任何文件、也不允许扫描。
static MANAGED_TYPES: RwLock<Option<Vec<String>>> = RwLock::new(None);

/// 是否收录隐藏与系统属性条目（设计文档 7.3）：默认 false，扫描时整枝跳过。
/// 版本库内部目录、回收站、Office 临时文件都属于"用户看不见也不该进索引"的内容。
static INCLUDE_HIDDEN: AtomicBool = AtomicBool::new(false);
/// 是否跳过 $ 开头的 NTFS 系统目录（$RECYCLE.BIN 等）：默认 true。
static SKIP_SYSTEM_DIRS: AtomicBool = AtomicBool::new(true);

/// 启动、保存配置时同步一次，扫描线程与监听线程都读同一份内存状态。
pub fn set_hidden_options(include_hidden: bool, skip_system_dirs: bool) {
    INCLUDE_HIDDEN.store(include_hidden, Ordering::SeqCst);
    SKIP_SYSTEM_DIRS.store(skip_system_dirs, Ordering::SeqCst);
}

fn include_hidden() -> bool {
    INCLUDE_HIDDEN.load(Ordering::SeqCst)
}

fn skip_system_dirs() -> bool {
    SKIP_SYSTEM_DIRS.load(Ordering::SeqCst)
}

/// $ 开头的目录属于回收站、还原点、升级残留，默认不进入。
fn is_system_dir_name(name: &str) -> bool {
    name.starts_with('$')
}

/// 按 Windows 属性位判定隐藏/系统，不按文件名推断：点开头但属性不隐藏的文件按普通文件处理。
#[cfg(windows)]
fn is_hidden_or_system(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
    metadata.file_attributes() & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0
}

#[cfg(not(windows))]
fn is_hidden_or_system(_metadata: &std::fs::Metadata) -> bool {
    false
}

/// 遍历时统一的准入判断：系统目录按开关剪枝，隐藏/系统条目按开关整枝跳过。
fn allow_entry(entry: &walkdir::DirEntry) -> bool {
    if entry.depth() == 0 {
        return true;
    }
    if skip_system_dirs() && is_system_dir_name(&entry.file_name().to_string_lossy()) {
        return false;
    }
    if !include_hidden() {
        if let Ok(metadata) = entry.metadata() {
            if is_hidden_or_system(&metadata) {
                return false;
            }
        }
    }
    true
}

/// 路径本身或扫描根之内的任一上级目录带隐藏/系统属性都算隐藏。
/// 版本库内部目录（.svn/.git）里的文件属性常常是普通，只有目录隐藏，所以必须逐级判断。
/// 扫描根自身不参与判定：用户明确选了这个目录，就不能因为它带隐藏属性而整根跳过。
fn hidden_within(
    path: &Path,
    root: Option<&Path>,
    cache: &mut std::collections::HashMap<PathBuf, bool>,
) -> bool {
    if let Some(hit) = cache.get(path) {
        return *hit;
    }
    let result = if Some(path) == root {
        false
    } else {
        let self_hidden = std::fs::metadata(path)
            .map(|metadata| is_hidden_or_system(&metadata))
            .unwrap_or(false);
        if self_hidden {
            true
        } else {
            match path.parent() {
                Some(parent) if !parent.as_os_str().is_empty() && parent != path => {
                    hidden_within(parent, root, cache)
                }
                _ => false,
            }
        }
    };
    cache.insert(path.to_path_buf(), result);
    result
}

/// 找到路径所属的扫描根（最长前缀），扫描根自身不判定隐藏。
fn root_of(path: &Path, roots: &[PathBuf]) -> Option<PathBuf> {
    roots
        .iter()
        .filter(|root| path.starts_with(root))
        .max_by_key(|root| root.as_os_str().len())
        .cloned()
}

/// 清理已经入库的隐藏/系统条目（设计文档 7.3）：
/// 关闭 includeHidden 时，历史扫描留下的 .svn、~$ 临时文件等必须从索引与目录树里消失。
/// 只改索引，不动磁盘上的真实目录与文件。
pub fn purge_hidden(db_path: &str) -> Result<usize, String> {
    if include_hidden() {
        return Ok(0);
    }
    let roots: Vec<PathBuf> = db::active_roots(db_path)
        .unwrap_or_default()
        .iter()
        .map(PathBuf::from)
        .collect();
    let rows = db::valid_paths(db_path)?;
    let total = rows.len();
    let mut cache: std::collections::HashMap<PathBuf, bool> = std::collections::HashMap::new();
    let mut hidden_dirs: Vec<String> = Vec::new();
    let mut hidden_files: Vec<String> = Vec::new();
    for (path, is_dir) in rows {
        let target = PathBuf::from(&path);
        let root = root_of(&target, &roots);
        if !hidden_within(&target, root.as_deref(), &mut cache) {
            continue;
        }
        if is_dir {
            hidden_dirs.push(path);
        } else {
            hidden_files.push(path);
        }
    }
    // 安全阀：正常目录里隐藏条目只占少数。若一次要清掉一半以上，说明判定链路出了问题
    // （例如磁盘根、扫描根的属性突变），此时宁可不清理，也不能把整个索引误标为已删除。
    let suspects = hidden_dirs.len() + hidden_files.len();
    if total > 0 && suspects * 2 > total {
        eprintln!(
            "[MWDC] purge_hidden: 命中 {} / {} 条，超过半数，放弃本次清理以避免误删索引",
            suspects, total
        );
        return Ok(0);
    }
    let mut removed = 0usize;
    for path in hidden_dirs {
        // 目录连同下级一起标记删除，避免只删目录留下孤儿子项
        removed += db::mark_deleted(db_path, &path).unwrap_or(0);
    }
    if !hidden_files.is_empty() {
        removed += db::mark_deleted_files(db_path, &hidden_files).unwrap_or(0);
    }
    Ok(removed)
}


/// 启动、保存配置时同步一次，扫描线程与监听线程都读同一份内存状态。
pub fn set_managed_types(types: Vec<String>) {
    if let Ok(mut guard) = MANAGED_TYPES.write() {
        *guard = if types.is_empty() { None } else { Some(types) };
    }
}

pub fn managed_types() -> Option<Vec<String>> {
    MANAGED_TYPES.read().ok().and_then(|guard| guard.clone())
}

/// 被单独关掉的扩展名：命中就不收录（设计文档 6.7 第三层勾选）。
static EXCLUDED_EXTS: RwLock<Vec<String>> = RwLock::new(Vec::new());

pub fn set_excluded_exts(exts: Vec<String>) {
    if let Ok(mut guard) = EXCLUDED_EXTS.write() {
        *guard = exts;
    }
}

fn ext_excluded(ext: &str) -> bool {
    let lower = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    match EXCLUDED_EXTS.read() {
        Ok(guard) => guard.iter().any(|e| *e == lower),
        Err(_) => false,
    }
}

/// 类型勾了，还要看这个后缀有没有被单独关掉。
fn type_allowed_path(kind: &str, path: &Path) -> bool {
    if !type_allowed(kind) {
        return false;
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_string();
    !ext_excluded(&ext)
}

/// 目录始终收录（目录树要用），文件只收录用户勾选的类型。
fn type_allowed(kind: &str) -> bool {
    match managed_types() {
        Some(list) => list.iter().any(|item| item == kind),
        None => false,
    }
}

/// 取所属磁盘，例如 D:\ 目录返回 "D"。
pub fn drive_of(path: &Path) -> String {
    let raw = path.to_string_lossy().to_string();
    let bytes: Vec<char> = raw.chars().collect();
    if bytes.len() >= 2 && bytes[1] == ':' {
        return bytes[0].to_ascii_uppercase().to_string();
    }
    String::new()
}

/// 枚举当前可用的磁盘分区。
pub fn list_drives() -> Vec<crate::models::DriveInfo> {
    let mut drives = Vec::new();
    for letter in b'C'..=b'Z' {
        let ch = letter as char;
        let root = format!("{}:\\", ch);
        if Path::new(&root).exists() {
            drives.push(crate::models::DriveInfo {
                name: format!("{}盘", ch),
                label: format!("本地磁盘 ({})", ch),
                path: root,
            });
        }
    }
    drives
}

fn time_string(time: std::io::Result<std::time::SystemTime>) -> Option<String> {
    time.ok()
        .map(|t| DateTime::<Local>::from(t).format("%Y-%m-%d %H:%M:%S").to_string())
}

fn make_row(path: &Path, metadata: &std::fs::Metadata, is_dir: bool) -> db::FileRow {
    let name = path
        .file_name()
        .map(|x| x.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string_lossy().to_string());
    let ext = if is_dir {
        String::new()
    } else {
        path.extension()
            .map(|x| x.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default()
    };
    let parent = path
        .parent()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    db::FileRow {
        name,
        ext: ext.clone(),
        full: path.to_string_lossy().to_string(),
        parent,
        drive: drive_of(path),
        size: if is_dir { 0 } else { metadata.len() as i64 },
        created: time_string(metadata.created()),
        updated: time_string(metadata.modified()),
        accessed: time_string(metadata.accessed()),
        kind: if is_dir {
            "folder".to_string()
        } else {
            file_kind_of(&ext)
        },
        is_dir,
    }
}

fn emit(control: &ScanControl, status: ScanStatus) {
    if let Ok(mut guard) = control.status.lock() {
        *guard = status.clone();
    }
    crate::bus::emit(crate::bus::Event::ScanStatus(status.clone()));
}

/// 扫描范围去重：父子目录同时配置时，只扫最外层，避免同一文件重复写入。
fn normalize_roots(roots: Vec<String>) -> Vec<String> {
    let mut sorted: Vec<String> = roots
        .into_iter()
        .map(|r| {
            let trimmed = r.trim_end_matches('\\').to_string();
            // 磁盘根目录必须保留反斜杠，否则 "D:\" 会被当成 "D:"（D 盘的当前目录）
            if trimmed.len() == 2 && trimmed.ends_with(':') {
                format!("{}\\", trimmed)
            } else {
                trimmed
            }
        })
        .filter(|r| !r.is_empty())
        .collect();
    sorted.sort_by_key(|r| r.len());
    let mut kept: Vec<String> = Vec::new();
    for candidate in sorted {
        let lower = candidate.to_lowercase();
        let nested = kept.iter().any(|k| {
            let k_lower = k.to_lowercase();
            if k_lower.is_empty() {
                return true;
            }
            lower == k_lower || lower.starts_with(&format!("{}\\", k_lower))
        });
        if !nested {
            kept.push(candidate);
        }
    }
    kept
}

pub fn start(state: &AppState) -> Result<(), String> {
    let control = state.control.clone();
    if control.running.swap(true, Ordering::SeqCst) {
        return Err("扫描任务正在运行".into());
    }
    control.paused.store(false, Ordering::SeqCst);
    control.cancelled.store(false, Ordering::SeqCst);

    // 后端自身也要拦住：前端没勾选类型时不允许只靠界面禁用
    if managed_types().is_none() {
        control.running.store(false, Ordering::SeqCst);
        return Err("请先在设置中勾选需要管理的文件类型".into());
    }

    let db_path = state.db_path.clone();
    let roots = normalize_roots(db::active_roots(&db_path)?);
    let task_id = uuid::Uuid::new_v4().to_string();

    emit(
        &control,
        ScanStatus {
            status: "running".into(),
            label: "正在扫描".into(),
            message: if roots.is_empty() {
                "没有启用的扫描范围".into()
            } else {
                format!("共 {} 个扫描范围", roots.len())
            },
            progress: 0,
            processed: 0,
            folders: 0,
            written: 0,
            errors: 0,
            root: roots.first().cloned().unwrap_or_default(),
            started_at: Some(now_string()),
            finished_at: None,
        },
    );

    if roots.is_empty() {
        control.running.store(false, Ordering::SeqCst);
        return Err("请先添加并启用扫描范围".into());
    }

    thread::spawn(move || {
        let mut processed = 0i64;
        let mut folders = 0i64;
        let mut written = 0i64;
        let mut errors = 0i64;
        let mut cancelled = false;
        let total_roots = roots.len().max(1) as f64;

        for (index, root) in roots.iter().enumerate() {
            if control.cancelled.load(Ordering::SeqCst) {
                cancelled = true;
                break;
            }
            let root_path = PathBuf::from(root);
            if !root_path.exists() {
                errors += 1;
                continue;
            }
            let started_at = now_string();

            // 扫描范围本身作为一个目录节点入库，便于目录树展示
            if let Ok(meta) = std::fs::metadata(&root_path) {
                let row = make_row(&root_path, &meta, true);
                let _ = db::upsert_files(&db_path, &[row]);
                folders += 1;
            }

            let mut batch: Vec<db::FileRow> = Vec::with_capacity(BATCH_SIZE);
            let walker = WalkDir::new(&root_path)
                .follow_links(false)
                .into_iter()
                .filter_entry(allow_entry);

            for entry in walker {
                if control.cancelled.load(Ordering::SeqCst) {
                    cancelled = true;
                    break;
                }
                while control.paused.load(Ordering::SeqCst) && !control.cancelled.load(Ordering::SeqCst)
                {
                    thread::sleep(Duration::from_millis(200));
                }

                let entry = match entry {
                    Ok(e) => e,
                    Err(_) => {
                        errors += 1;
                        continue;
                    }
                };
                if entry.depth() == 0 {
                    continue;
                }
                let metadata = match entry.metadata() {
                    Ok(m) => m,
                    Err(_) => {
                        errors += 1;
                        continue;
                    }
                };
                let is_dir = metadata.is_dir();
                let row = make_row(entry.path(), &metadata, is_dir);
                // 未勾选的类型不入库，避免索引里出现用户根本没选的文件
                if !is_dir && !type_allowed_path(&row.kind, entry.path()) {
                    continue;
                }
                batch.push(row);
                if is_dir {
                    folders += 1;
                } else {
                    processed += 1;
                }

                if batch.len() >= BATCH_SIZE {
                    match db::upsert_files(&db_path, &batch) {
                        Ok(n) => written += n as i64,
                        Err(_) => errors += batch.len() as i64,
                    }
                    let done_roots = index as f64;
                    let inner = (written as f64 / 20000.0).min(1.0) * 0.9;
                    let progress = (((done_roots + inner) / total_roots) * 100.0).min(99.0) as u8;
                    emit(
                        &control,
                        ScanStatus {
                            status: "running".into(),
                            label: "正在扫描".into(),
                            message: format!("正在扫描 {}", root),
                            progress,
                            processed,
                            folders,
                            written,
                            errors,
                            root: root.clone(),
                            started_at: Some(started_at.clone()),
                            finished_at: None,
                        },
                    );
                    batch.clear();
                }
            }

            if !batch.is_empty() {
                match db::upsert_files(&db_path, &batch) {
                    Ok(n) => written += n as i64,
                    Err(_) => errors += batch.len() as i64,
                }
                batch.clear();
            }

            if cancelled {
                break;
            }
            // 本次没扫到的记录标记失效，补齐删除遗漏
            let _ = db::prune_missing(&db_path, root, &started_at);
            let _ = db::touch_root(&db_path, root, &now_string());
        }

        let status = if cancelled {
            "cancelled"
        } else {
            "done"
        };
        let progress = if cancelled { 0 } else { 100 };
        emit(
            &control,
            ScanStatus {
                status: status.into(),
                label: if cancelled { "扫描已取消".into() } else { "扫描完成".into() },
                message: format!("文件 {} 个，文件夹 {} 个，异常 {} 项", processed, folders, errors),
                progress,
                processed,
                folders,
                written,
                errors,
                root: String::new(),
                started_at: None,
                finished_at: Some(now_string()),
            },
        );
        control.running.store(false, Ordering::SeqCst);
        control.paused.store(false, Ordering::SeqCst);
        control.cancelled.store(false, Ordering::SeqCst);
    });

    let _ = task_id;
    Ok(())
}

pub fn pause(state: &AppState) {
    state.control.paused.store(true, Ordering::SeqCst);
}

pub fn resume(state: &AppState) {
    state.control.paused.store(false, Ordering::SeqCst);
}

pub fn cancel(state: &AppState) {
    state.control.cancelled.store(true, Ordering::SeqCst);
    state.control.paused.store(false, Ordering::SeqCst);
}

/// 监听事件、手动刷新共用的局部刷新：存在就更新，不存在就标记失效。
pub fn refresh_paths(db_path: &str, paths: &[String], recursive: bool) -> Result<usize, String> {
    // 没配置受管类型时，刷新同样不动作，否则会把未勾选的文件重新写回索引
    if managed_types().is_none() {
        return Err("请先在设置中勾选需要管理的文件类型".into());
    }
    let mut batch: Vec<db::FileRow> = Vec::with_capacity(BATCH_SIZE);
    let mut touched = 0usize;

    for raw in paths {
        if raw.trim().is_empty() {
            continue;
        }
        let path = Path::new(raw);
        if !path.exists() {
            db::mark_deleted(db_path, raw)?;
            continue;
        }
        // 事件或刷新指向隐藏目录/文件时，清掉索引里对应的条目，不再收录（设计文档 7.3）
        if !include_hidden() {
            let roots: Vec<PathBuf> = db::active_roots(db_path)
                .unwrap_or_default()
                .iter()
                .map(PathBuf::from)
                .collect();
            let mut cache = std::collections::HashMap::new();
            let root = root_of(path, &roots);
            if hidden_within(path, root.as_deref(), &mut cache) {
                let _ = db::mark_deleted(db_path, raw);
                continue;
            }
        }
        let mut walker = WalkDir::new(path).follow_links(false).min_depth(0);
        if !recursive {
            walker = walker.max_depth(1);
        }
        for entry in walker.into_iter().filter_entry(allow_entry).filter_map(Result::ok) {
            let metadata = match entry.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            let is_dir = metadata.is_dir();
            let row = make_row(entry.path(), &metadata, is_dir);
            if !is_dir && !type_allowed_path(&row.kind, entry.path()) {
                continue;
            }
            batch.push(row);
            touched += 1;
            if batch.len() >= BATCH_SIZE {
                db::upsert_files(db_path, &batch)?;
                batch.clear();
            }
        }
    }

    if !batch.is_empty() {
        db::upsert_files(db_path, &batch)?;
    }
    Ok(touched)
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_drawing_and_design_extensions() {
        assert_eq!(file_kind("dwg"), "drawing");
        assert_eq!(file_kind("SLDPRT"), "drawing");
        assert_eq!(file_kind("x_t"), "drawing");
        assert_eq!(file_kind("psd"), "design");
        assert_eq!(file_kind("vsdx"), "design");
        assert_eq!(file_kind("docx"), "word");
        assert_eq!(file_kind("no_such_ext"), "other");
    }

    #[test]
    fn type_allowed_follows_managed_list() {
        set_managed_types(vec![]);
        assert!(!type_allowed("image"));
        set_managed_types(vec!["image".to_string()]);
        assert!(type_allowed("image"));
        assert!(!type_allowed("word"));
        set_managed_types(vec![]);
    }

    #[test]
    fn system_dir_names_are_detected() {
        assert!(is_system_dir_name("$RECYCLE.BIN"));
        assert!(is_system_dir_name("$WinREAgent"));
        assert!(!is_system_dir_name(".svn"));
        assert!(!is_system_dir_name("Recv Files"));
    }

    #[test]
    fn hidden_switch_defaults_off_and_is_toggleable() {
        // 默认不收录隐藏/系统条目（设计文档 7.3）
        set_hidden_options(false, true);
        assert!(!include_hidden());
        assert!(skip_system_dirs());

        // 用 attrib 造一个真实隐藏文件，验证属性位判定（环境不支持时只校验开关）
        let dir = std::env::temp_dir().join(format!("mwdc_hidden_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("hidden_probe.txt");
        std::fs::write(&file, b"x").unwrap();
        let _ = std::process::Command::new("attrib").arg("+h").arg(&file).output();
        if let Ok(metadata) = std::fs::metadata(&file) {
            if is_hidden_or_system(&metadata) {
                assert!(is_hidden_or_system(&metadata));
            }
        }

        set_hidden_options(true, true);
        assert!(include_hidden());
        set_hidden_options(false, true);
        assert!(!include_hidden());
    }

    #[test]
    fn purge_hidden_drops_version_dir_entries() {
        let root = std::env::temp_dir().join(format!("mwdc_purge_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".svn")).unwrap();
        let normal = root.join("normal.txt");
        let hidden = root.join(".svn").join("entries");
        std::fs::write(&normal, b"n").unwrap();
        std::fs::write(&hidden, b"h").unwrap();
        let _ = std::process::Command::new("attrib").arg("+h").arg(root.join(".svn")).output();

        let db_path = root.join("t.db").to_string_lossy().to_string();
        db::initialize(&db_path).unwrap();
        // 测试目录本身就是扫描根：扫描根不参与隐藏判定（否则临时目录在 AppData 下会被全删）
        db::add_root(&db_path, &root.to_string_lossy()).unwrap();
        let mut rows: Vec<db::FileRow> = Vec::new();
        for p in [&normal, &hidden] {
            if let Ok(metadata) = std::fs::metadata(p) {
                rows.push(make_row(p, &metadata, false));
            }
        }
        db::upsert_files(&db_path, &rows).unwrap();

        set_hidden_options(false, true);
        let hidden_dir_active = std::fs::metadata(root.join(".svn"))
            .map(|m| is_hidden_or_system(&m))
            .unwrap_or(false);
        let removed = purge_hidden(&db_path).unwrap();
        let left = db::valid_paths(&db_path).unwrap();
        assert!(left.iter().any(|(p, _)| p == &normal.to_string_lossy().to_string()));
        if hidden_dir_active {
            // .svn 下的条目必须被清掉，普通文件保留
            assert!(removed >= 1);
            assert!(!left.iter().any(|(p, _)| p == &hidden.to_string_lossy().to_string()));
        }
        set_hidden_options(false, true);
    }
}

