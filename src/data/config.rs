use std::fs;
use std::path::PathBuf;

/// 用户数据目录：安装目录与用户数据必须分离，升级不能覆盖索引和配置。
pub struct Paths {
    pub root: PathBuf,
    pub db: String,
    pub config: PathBuf,
    pub cache: PathBuf,
    pub logs: PathBuf,
}

/// 用户数据目录：安装目录与用户数据必须分离，升级不能覆盖索引和配置。
/// 转向 GPUI 后不再有 AppHandle，直接按 %LOCALAPPDATA% 定位（与原 Tauri 的 local_data_dir 口径一致）。
pub fn init() -> Result<Paths, String> {
    let base = std::env::var("LOCALAPPDATA").map_err(|_| "读不到 LOCALAPPDATA".to_string())?;
    let root = PathBuf::from(base).join("MWDC");
    let config = root.join("config");
    let cache = root.join("cache");
    let database = root.join("database");
    let logs = root.join("logs");
    for dir in [
        &root,
        &config,
        &cache,
        &cache.join("thumbnails"),
        &cache.join("icons"),
        &database,
        &logs,
    ] {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }

    let db = database.join("mwdc.db");
    // 老版本把数据库放在 app_data（Roaming）根目录，这里做一次性复制迁移，避免已有索引丢失
    if !db.exists() {
        if let Ok(app_data) = std::env::var("APPDATA") {
            let legacy = PathBuf::from(app_data).join("com.mwdc.desktop").join("mwdc.db");
            if legacy.exists() {
                let _ = fs::copy(&legacy, &db);
            }
        }
    }

    ensure_defaults(&config)?;

    Ok(Paths {
        root,
        db: db.to_string_lossy().to_string(),
        config,
        cache,
        logs,
    })
}

/// 内置默认配置清单：编译期打包，保证新装机器与老机器升级后拿到同一份类型清单。
const FILE_TYPES_DEFAULT: &str = include_str!("file_types_default.json");

fn write_if_missing(path: PathBuf, content: &str) {
    if !path.exists() {
        let _ = fs::write(path, content);
    }
}

fn ensure_defaults(config: &PathBuf) -> Result<(), String> {
    write_if_missing(
        config.join("app.json"),
        r#"{
  "version": "2.0.0",
  "defaultView": "waterfall",
  "dateGroup": true,
  "pageSize": 120,
  "scanBatchSize": 500,
  "autoInspectMinutes": 30,
  "thumbnailCacheLimitMb": 256,
  "autoWatchOnStart": true,
  "minimizeToTray": true,
  "includeHidden": false,
  "skipSystemDirs": true,
  "folderMode": true,
  "filteredTypes": [],
  "excludedExts": {
    "word": ["docm", "dotx", "wps", "rtf"],
    "excel": ["xlsm", "csv", "et"],
    "powerpoint": ["pptm", "dps"],
    "document": ["md", "log", "ini", "cfg"]
  },
  "managedTypes": ["word", "excel", "powerpoint", "pdf", "document"],
  "typePreset": "office-txt-pdf",
  "quickSearchHotkey": "Ctrl+F1",
  "hashSweepEnabled": true,
  "hashBatchSize": 100,
  "hashMaxFileMb": 512,
  "theme": "system",
  "singleClickEnabled": true,
  "singleClickAction": "detail",
  "doubleClickOpen": true,
  "fontScale": 1.0
}
"#,
    );
    write_if_missing(
        config.join("file_types.json"),
        FILE_TYPES_DEFAULT,
    );
    write_if_missing(
        config.join("software_rules.json"),
        r#"{
  "rules": [
    { "code": "wechat", "name": "微信", "icon": "", "enabled": true, "priority": 100, "keywords": ["WeChat", "微信"], "paths": [] },
    { "code": "qq", "name": "QQ", "icon": "", "enabled": true, "priority": 90, "keywords": ["Tencent Files", "QQ"], "paths": [] },
    { "code": "browser", "name": "浏览器下载", "icon": "", "enabled": true, "priority": 80, "keywords": ["Downloads", "下载"], "paths": [] }
  ]
}
"#,
    );
    Ok(())
}

/// 读配置带进程内缓存：界面渲染里会反复取 knownFolders / 视图设置，
/// 以前每次都是"读磁盘 + 解析 JSON"，一帧能读到好几次。这里按文件 mtime + 长度校验，
/// 文件没变就直接用上次解析好的结果；save_app_config 写完主动失效，避免同长度改写漏更新。
struct CfgCacheEntry {
    mtime: Option<std::time::SystemTime>,
    len: u64,
    value: serde_json::Value,
}

thread_local! {
    static CFG_CACHE: std::cell::RefCell<Option<(String, CfgCacheEntry)>> =
        const { std::cell::RefCell::new(None) };
}

pub fn load_app_config(paths: &Paths) -> serde_json::Value {
    let file = paths.config.join("app.json");
    let key = file.to_string_lossy().to_string();
    let meta = fs::metadata(&file).ok();
    let mtime = meta.as_ref().and_then(|m| m.modified().ok());
    let len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
    CFG_CACHE.with(|cache| {
        let mut slot = cache.borrow_mut();
        if let Some((cached_key, entry)) = slot.as_ref() {
            if cached_key == &key && entry.mtime == mtime && entry.len == len {
                return entry.value.clone();
            }
        }
        let value = match fs::read_to_string(&file) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|_| serde_json::json!({})),
            Err(_) => serde_json::json!({}),
        };
        *slot = Some((
            key,
            CfgCacheEntry {
                mtime,
                len,
                value: value.clone(),
            },
        ));
        value
    })
}

/// 保存配置。JSON 写坏不能让软件起不来，写失败直接回报错误。
pub fn save_app_config(paths: &Paths, value: &serde_json::Value) -> Result<(), String> {
    let file = paths.config.join("app.json");
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    fs::write(&file, text).map_err(|e| e.to_string())?;
    // 主动失效：同一秒内改写、长度又恰好相同的情况下，mtime+len 校验可能看不出变化
    CFG_CACHE.with(|cache| *cache.borrow_mut() = None);
    Ok(())
}

/// 允许通过 patch_config 修改的配置键（设计文档 14.1）：未知键一律忽略。
const PATCHABLE_KEYS: &[&str] = &[
    "version",
    "defaultView",
    "dateGroup",
    "pageSize",
    "scanBatchSize",
    "autoInspectMinutes",
    "thumbnailCacheLimitMb",
    "autoWatchOnStart",
    "minimizeToTray",
    "includeHidden",
    "skipSystemDirs",
    "folderMode",
    "filteredTypes",
    "excludedExts",
    "managedTypes",
    // 受管文件类型的默认勾选预设（office + txt + pdf），只在用户没自己选过时套用
    "typePreset",
    // 设计文档 3.7 / 6.10 / 6.12：快速搜索与哈希、全文索引的开关
    "quickSearchHotkey",
    // Ctrl+F1 全局搜索浮层每个页签最多显示多少条（4.0.11 起可调，默认 30）
    "quickLimit",
    "hashSweepEnabled",
    "hashBatchSize",
    "hashMaxFileMb",
    "fulltextEnabled",
    "fulltextMaxFileMb",
    "fulltextExcludeDirs",
    // 正文抽取的两个重活开关：PDF 渲染识别（默认开）、图片 OCR（默认关）
    "fulltextPdf",
    "ocrImages",
    "warmConcurrency",
    "versionTokens",
    // 设计文档 3.11：浅色 / 暗色 / 跟随系统
    "theme",
    // 界面字号全局倍率（0.85～1.60，标准 1.0），设置页「界面字号」可调
    "fontScale",
    // 交互：单击动作是否需要启用，以及启用后做“打开”还是“详情”；选中恒定生效
    "singleClickEnabled",
    "singleClickAction",
    "doubleClickOpen",
];

/// 局部更新配置：只合并传入的键，其余键保持原值。/// 视图偏好这类单键调整必须走这里，不能用整份配置覆盖写回。
pub fn patch_app_config(paths: &Paths, patch: &serde_json::Value) -> Result<(), String> {
    let mut current = load_app_config(paths);
    if !current.is_object() {
        current = serde_json::json!({});
    }
    if let (Some(obj), Some(patch_obj)) = (current.as_object_mut(), patch.as_object()) {
        for (key, value) in patch_obj {
            if PATCHABLE_KEYS.contains(&key.as_str()) {
                obj.insert(key.clone(), value.clone());
            }
        }
    }
    save_app_config(paths, &current)
}

/// 老配置迁移：原来的 clickAction（仅选中 / 直接打开）+ singleClickDetail 两个键，
/// 合并成 singleClickEnabled（是否启用单击动作）+ singleClickAction（open / detail）。
/// 选中恒定生效，所以“仅选中”不再是一个可选项；打开与“双击打开”互斥，迁移时一并修正。
pub fn migrate_interaction(paths: &Paths) {
    let mut cfg = load_app_config(paths);
    let obj = match cfg.as_object_mut() {
        Some(o) => o,
        None => return,
    };
    let legacy_action = obj
        .get("clickAction")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let legacy_open = legacy_action.as_deref() == Some("open");
    let mut changed = false;
    if !obj.contains_key("singleClickAction") {
        obj.insert(
            "singleClickAction".into(),
            serde_json::json!(if legacy_open { "open" } else { "detail" }),
        );
        changed = true;
    }
    if !obj.contains_key("singleClickEnabled") {
        // 老版本单击一定做点什么，默认开启
        obj.insert("singleClickEnabled".into(), serde_json::json!(true));
        changed = true;
    }
    if legacy_open {
        obj.insert("doubleClickOpen".into(), serde_json::json!(false));
    }
    if obj.remove("clickAction").is_some() {
        changed = true;
    }
    if obj.remove("singleClickDetail").is_some() {
        changed = true;
    }
    if changed {
        let _ = save_app_config(paths, &cfg);
    }
}

/// 受管文件类型的默认勾选预设：Office（doc/docx/xls/xlsx/ppt/pptx）+ txt + pdf。
/// 只在用户从来没自己选过类型（managedTypes 为空）时套用；已有选择一律保留，
/// 只补一个 typePreset 记号，避免以后每次升级都盖掉用户的选择。
pub fn migrate_type_preset(paths: &Paths) {
    const PRESET: &str = "office-txt-pdf";
    let mut cfg = load_app_config(paths);
    let Some(obj) = cfg.as_object_mut() else {
        return;
    };
    if obj.get("typePreset").and_then(|v| v.as_str()) == Some(PRESET) {
        return;
    }
    let configured = obj
        .get("managedTypes")
        .and_then(|v| v.as_array())
        .map(|l| l.iter().any(|v| v.as_str().is_some()))
        .unwrap_or(false);
    if !configured {
        obj.insert(
            "managedTypes".into(),
            serde_json::json!(["word", "excel", "powerpoint", "pdf", "document"]),
        );
        obj.insert(
            "excludedExts".into(),
            serde_json::json!({
                "word": ["docm", "dotx", "wps", "rtf"],
                "excel": ["xlsm", "csv", "et"],
                "powerpoint": ["pptm", "dps"],
                "document": ["md", "log", "ini", "cfg"]
            }),
        );
    }
    obj.insert("typePreset".into(), serde_json::json!(PRESET));
    let _ = save_app_config(paths, &cfg);
}

/// 布尔配置项：缺失时用默认值，写错类型也算默认值，不让配置把软件卡死。
pub fn flag(paths: &Paths, key: &str, default: bool) -> bool {
    load_app_config(paths)
        .get(key)
        .and_then(|v| v.as_bool())
        .unwrap_or(default)
}

/// 是否收录隐藏与系统属性文件（设计文档 7.3 / 14.1）：默认关闭。
/// 版本库内部目录（.svn/.git）、回收站、Office 临时文件都带隐藏属性，默认打开只会让列表变脏。
pub fn include_hidden(paths: &Paths) -> bool {
    flag(paths, "includeHidden", false)
}

/// 是否跳过 $ 开头的 NTFS 系统目录（$RECYCLE.BIN 等）：默认开启。
pub fn skip_system_dirs(paths: &Paths) -> bool {
    flag(paths, "skipSystemDirs", true)
}

/// 受管文件类型。空数组表示用户还没配置，界面需要先引导勾选，扫描一律拦截。
pub fn managed_types(paths: &Paths) -> Vec<String> {
    let value = load_app_config(paths);
    value
        .get("managedTypes")
        .and_then(|v| v.as_array())
        .map(|list| {
            let mut out: Vec<String> = Vec::new();
            for item in list {
                if let Some(code) = item.as_str() {
                    let code = code.trim();
                    // folder 不是可勾选项，避免被写进配置后导致类型判断走偏
                    if !code.is_empty() && code != "folder" && !out.iter().any(|x| x == code) {
                        out.push(code.to_string());
                    }
                }
            }
            out
        })
        .unwrap_or_default()
}

/// 由“勾中的后缀集合”推出受管类型清单与排除项：
/// 一个类型里只要有后缀被勾上，这个类型就算受管；同一类型里没勾的后缀全部进排除表。
/// 保存受管文件类型（分组 + 单后缀勾选）走这里，保证 UI 只管勾选、配置由这一处推导。
pub fn derive_managed(
    catalog: &serde_json::Value,
    picked: &std::collections::HashSet<String>,
) -> (Vec<String>, serde_json::Map<String, serde_json::Value>) {
    let mut types: Vec<String> = Vec::new();
    let mut excluded = serde_json::Map::new();
    let Some(list) = catalog.get("types").and_then(|t| t.as_array()) else {
        return (types, excluded);
    };
    for item in list {
        let Some(code) = item.get("code").and_then(|c| c.as_str()) else {
            continue;
        };
        if code == "folder" {
            continue;
        }
        let exts: Vec<String> = item
            .get("extensions")
            .and_then(|v| v.as_array())
            .map(|l| {
                l.iter()
                    .filter_map(|v| v.as_str())
                    .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let on: Vec<String> = exts
            .iter()
            .filter(|e| picked.contains(*e))
            .cloned()
            .collect();
        if on.is_empty() {
            continue;
        }
        types.push(code.to_string());
        let off: Vec<String> = exts.iter().filter(|e| !on.contains(*e)).cloned().collect();
        if !off.is_empty() {
            excluded.insert(code.to_string(), serde_json::json!(off));
        }
    }
    (types, excluded)
}

/// 只写入 managedTypes，其余配置项原样保留。
pub fn save_managed_types(paths: &Paths, types: &[String]) -> Result<Vec<String>, String> {
    let mut list: Vec<String> = Vec::new();
    for code in types {
        let code = code.trim();
        if !code.is_empty() && code != "folder" && !list.iter().any(|x| x == code) {
            list.push(code.to_string());
        }
    }
    if list.is_empty() {
        return Err("请至少勾选一种需要管理的文件类型".into());
    }
    let mut value = load_app_config(paths);
    if !value.is_object() {
        value = serde_json::json!({});
    }
    value["managedTypes"] = serde_json::json!(list);
    save_app_config(paths, &value)?;
    Ok(list)
}

/// 文件类型清单：types 就是分类清单本身，平铺、没有分组层级（设计文档 6.7）。
/// 老版本带 groups 的配置在这里一次性迁移成平铺结构，用户改过的名称、后缀与自定义分类都保留。
pub fn file_types(paths: &Paths) -> serde_json::Value {
    let file = paths.config.join("file_types.json");
    let default: serde_json::Value =
        serde_json::from_str(FILE_TYPES_DEFAULT).unwrap_or_else(|_| serde_json::json!({}));
    let current: serde_json::Value = fs::read_to_string(&file)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| serde_json::json!({}));

    let mut types: Vec<serde_json::Value> = current
        .get("types")
        .and_then(|t| t.as_array())
        .cloned()
        .unwrap_or_default();
    if types.is_empty() {
        let _ = fs::write(&file, FILE_TYPES_DEFAULT);
        return default;
    }

    let mut changed = current.get("groups").is_some();
    // 旧结构：按 groups 的顺序摆平，组外的类型接在后面，组信息直接丢弃
    if let Some(groups) = current.get("groups").and_then(|g| g.as_array()) {
        let mut ordered: Vec<serde_json::Value> = Vec::new();
        let mut used: Vec<String> = Vec::new();
        for g in groups {
            if let Some(list) = g.get("types").and_then(|t| t.as_array()) {
                for item in list {
                    let code = match item.as_str() {
                        Some(c) => c.to_string(),
                        None => continue,
                    };
                    if used.iter().any(|c| *c == code) {
                        continue;
                    }
                    if let Some(t) = types
                        .iter()
                        .find(|t| t.get("code").and_then(|c| c.as_str()) == Some(code.as_str()))
                    {
                        ordered.push(t.clone());
                        used.push(code);
                    }
                }
            }
        }
        for t in types.iter() {
            let code = t.get("code").and_then(|c| c.as_str()).unwrap_or("");
            if !used.iter().any(|c| c == code) {
                ordered.push(t.clone());
            }
        }
        types = ordered;
    }

    // 内置分类补齐：只补完全缺失的编码，用户改过的名称与后缀一律不动
    if let Some(def_types) = default.get("types").and_then(|t| t.as_array()) {
        for def in def_types {
            let code = def.get("code").and_then(|c| c.as_str()).unwrap_or("");
            if code.is_empty() {
                continue;
            }
            if !types
                .iter()
                .any(|t| t.get("code").and_then(|c| c.as_str()) == Some(code))
            {
                types.push(def.clone());
                changed = true;
            }
        }
    }

    let catalog = serde_json::json!({ "version": 2, "types": types });
    if changed || current.get("version").and_then(|v| v.as_u64()) != Some(2) {
        if let Ok(text) = serde_json::to_string_pretty(&catalog) {
            let _ = fs::write(&file, text);
        }
    }
    catalog
}


/// 被过滤（不显示）的类型编码：只影响查询，不影响索引（设计文档 6.7.1）。
pub fn filtered_types(paths: &Paths) -> Vec<String> {
    load_app_config(paths)
        .get("filteredTypes")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

/// 被单独关掉的扩展名（扁平列表）：只对已收录类型生效（设计文档 6.7）。
pub fn excluded_exts(paths: &Paths) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(map) = load_app_config(paths).get("excludedExts").and_then(|v| v.as_object()) {
        for (_code, value) in map.iter() {
            if let Some(list) = value.as_array() {
                for item in list {
                    if let Some(ext) = item.as_str() {
                        let ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
                        if !ext.is_empty() && !out.contains(&ext) {
                            out.push(ext);
                        }
                    }
                }
            }
        }
    }
    out
}

/// 类型整体取消勾选后，它的扩展名排除项也就没有意义了，一并清掉。
pub fn prune_excluded_exts(paths: &Paths, managed: &[String]) -> Result<(), String> {
    let mut app = load_app_config(paths);
    let mut touched = false;
    if let Some(map) = app.get_mut("excludedExts").and_then(|v| v.as_object_mut()) {
        let before = map.len();
        map.retain(|code, _| managed.iter().any(|m| m == code));
        touched = map.len() != before;
    }
    if touched {
        save_app_config(paths, &app)?;
    }
    Ok(())
}

/// 扩展名 → 分类编码 的全量映射：配置是唯一权威。
/// 用户在设置里加一个后缀，扫描判定立刻跟着变；删掉的后缀不再属于这个分类（设计文档 6.7）。
pub fn kind_pairs(paths: &Paths) -> Vec<(String, String)> {
    let catalog = file_types(paths);
    let mut pairs: Vec<(String, String)> = Vec::new();
    if let Some(types) = catalog.get("types").and_then(|t| t.as_array()) {
        for t in types {
            let code = match t.get("code").and_then(|c| c.as_str()) {
                Some(c) if c != "folder" && c != "other" => c.to_string(),
                _ => continue,
            };
            if let Some(exts) = t.get("extensions").and_then(|e| e.as_array()) {
                for e in exts {
                    let ext = match e.as_str() {
                        Some(ext) => ext.trim().trim_start_matches('.').to_ascii_lowercase(),
                        None => continue,
                    };
                    if ext.is_empty() || pairs.iter().any(|(x, _)| *x == ext) {
                        continue;
                    }
                    pairs.push((ext, code.clone()));
                }
            }
        }
    }
    pairs
}

fn normalize_exts(input: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in input {
        for part in raw.split(|c: char| {
            c == ',' || c == '，' || c == ' ' || c == ';' || c == '；' || c == '\n' || c == '\r'
        }) {
            let ext = part.trim().trim_start_matches('.').to_ascii_lowercase();
            if ext.is_empty() || ext.len() > 16 {
                continue;
            }
            if !out.contains(&ext) {
                out.push(ext);
            }
        }
    }
    out
}

/// 一次写入多条分类：批量添加只落一次盘、只改一次受管清单。
fn push_types(paths: &Paths, items: Vec<(String, Vec<String>)>) -> Result<serde_json::Value, String> {
    if items.is_empty() {
        return Err("请至少填写一个分类".to_string());
    }
    let mut catalog = file_types(paths);
    let mut added: Vec<String> = Vec::new();
    for (raw_name, raw_exts) in items {
        let name = raw_name.trim();
        if name.is_empty() {
            return Err("请填写分类名称".to_string());
        }
        let exts = normalize_exts(&raw_exts);
        if exts.is_empty() {
            return Err(format!("分类「{}」没有有效后缀名", name));
        }
        let code = format!("custom_{}", &uuid::Uuid::new_v4().to_string()[..8]);
        if let Some(types) = catalog.get_mut("types").and_then(|t| t.as_array_mut()) {
            types.push(serde_json::json!({
                "code": code,
                "name": name,
                "extensions": exts,
                "icon": "file",
                "preview": false,
                "custom": true
            }));
        }
        added.push(code);
    }
    let text = serde_json::to_string_pretty(&catalog).map_err(|e| e.to_string())?;
    fs::write(paths.config.join("file_types.json"), text).map_err(|e| e.to_string())?;
    // 新增分类直接进受管清单，用户不必再手动勾一次
    let mut app = load_app_config(paths);
    let mut managed: Vec<String> = app
        .get("managedTypes")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();
    let mut touched = false;
    for code in added {
        if !managed.contains(&code) {
            managed.push(code);
            touched = true;
        }
    }
    if touched {
        app["managedTypes"] = serde_json::json!(managed);
        save_app_config(paths, &app)?;
    }
    Ok(catalog)
}

/// 「自定义分类」固定占用这一个编码：手动添加的后缀全部归到它下面，
/// 名称固定为「自定义分类」，用户不必为每一种后缀单独起分类名。
pub const CUSTOM_GROUP_CODE: &str = "custom";
pub const CUSTOM_GROUP_NAME: &str = "自定义分类";

/// 手动添加的后缀：写进「自定义分类」这一组的 extensions。
/// 传空列表等于删掉这一组（一个后缀都不留就没什么可管的了）。
pub fn upsert_custom_group(paths: &Paths, exts: &[String]) -> Result<serde_json::Value, String> {
    let exts = normalize_exts(exts);
    let mut catalog = file_types(paths);
    if let Some(types) = catalog.get_mut("types").and_then(|t| t.as_array_mut()) {
        if exts.is_empty() {
            types.retain(|t| t.get("code").and_then(|c| c.as_str()) != Some(CUSTOM_GROUP_CODE));
        } else {
            let mut hit = false;
            for t in types.iter_mut() {
                if t.get("code").and_then(|c| c.as_str()) == Some(CUSTOM_GROUP_CODE) {
                    t["name"] = serde_json::json!(CUSTOM_GROUP_NAME);
                    t["extensions"] = serde_json::json!(exts);
                    hit = true;
                    break;
                }
            }
            if !hit {
                types.push(serde_json::json!({
                    "code": CUSTOM_GROUP_CODE,
                    "name": CUSTOM_GROUP_NAME,
                    "extensions": exts,
                    "icon": "file",
                    "preview": false,
                    "custom": true
                }));
            }
        }
    }
    let text = serde_json::to_string_pretty(&catalog).map_err(|e| e.to_string())?;
    fs::write(paths.config.join("file_types.json"), text).map_err(|e| e.to_string())?;
    prune_dead_exts(paths, CUSTOM_GROUP_CODE, &exts)?;
    Ok(catalog)
}

/// 批量新增自定义分类：每项是（名称、后缀名列表），追加在分类列表末尾。
pub fn add_custom_types(
    paths: &Paths,
    items: Vec<(String, Vec<String>)>,
) -> Result<serde_json::Value, String> {
    push_types(paths, items)
}

/// 维护一个分类：只改这一个分类的名称与后缀名（设计文档 6.7）。
/// 名称只影响显示，编码不变，已入库的记录不会因为改名而失联。
pub fn update_type(
    paths: &Paths,
    code: &str,
    name: &str,
    extensions: &[String],
) -> Result<serde_json::Value, String> {
    let code = code.trim();
    let name = name.trim();
    if name.is_empty() {
        return Err("分类名称不能为空".to_string());
    }
    let exts = normalize_exts(extensions);
    if exts.is_empty() {
        return Err("后缀名至少保留一个".to_string());
    }
    let mut catalog = file_types(paths);
    let mut hit = false;
    if let Some(types) = catalog.get_mut("types").and_then(|t| t.as_array_mut()) {
        for t in types.iter_mut() {
            if t.get("code").and_then(|c| c.as_str()) == Some(code) {
                t["name"] = serde_json::json!(name);
                t["extensions"] = serde_json::json!(exts);
                hit = true;
                break;
            }
        }
    }
    if !hit {
        return Err("分类不存在".to_string());
    }
    let text = serde_json::to_string_pretty(&catalog).map_err(|e| e.to_string())?;
    fs::write(paths.config.join("file_types.json"), text).map_err(|e| e.to_string())?;
    prune_dead_exts(paths, code, &exts)?;
    Ok(catalog)
}

/// 后缀被从分类里删掉之后，它上面的“单独不收录”记录也失效了，顺手清掉，
/// 否则会留下永远命不中的排除项（设计文档 6.7）。
fn prune_dead_exts(paths: &Paths, code: &str, exts: &[String]) -> Result<(), String> {
    let mut app = load_app_config(paths);
    let mut touched = false;
    if let Some(map) = app.get_mut("excludedExts").and_then(|v| v.as_object_mut()) {
        if let Some(list) = map.get(code).and_then(|v| v.as_array()).cloned() {
            let keep: Vec<String> = list
                .iter()
                .filter_map(|v| v.as_str())
                .filter(|e| exts.iter().any(|x| x == e))
                .map(|e| e.to_string())
                .collect();
            if keep.len() != list.len() {
                if keep.is_empty() {
                    map.remove(code);
                } else {
                    map.insert(code.to_string(), serde_json::json!(keep));
                }
                touched = true;
            }
        }
    }
    if touched {
        save_app_config(paths, &app)?;
    }
    Ok(())
}

/// 删除自定义分类：从清单里摘掉，索引清理由调用方负责。
pub fn remove_custom_type(paths: &Paths, code: &str) -> Result<serde_json::Value, String> {
    let mut catalog = file_types(paths);
    if let Some(types) = catalog.get_mut("types").and_then(|t| t.as_array_mut()) {
        types.retain(|t| t.get("code").and_then(|c| c.as_str()) != Some(code));
    }
    let text = serde_json::to_string_pretty(&catalog).map_err(|e| e.to_string())?;
    fs::write(paths.config.join("file_types.json"), text).map_err(|e| e.to_string())?;
    Ok(catalog)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_paths(tag: &str) -> Paths {
        let root = std::env::temp_dir().join(format!("mwdc_cfg_{}_{}", tag, std::process::id()));
        let config = root.join("config");
        fs::create_dir_all(&config).unwrap();
        Paths {
            db: root.join("database").join("mwdc.db").to_string_lossy().to_string(),
            config,
            cache: root.join("cache"),
            logs: root.join("logs"),
            root,
        }
    }

    #[test]
    fn derive_managed_maps_ext_selection_to_types_and_exclusions() {
        // 只勾 doc / txt / pdf：文档与文本受管，文档里其余后缀进排除表，表格类整体不受管
        let catalog: serde_json::Value = serde_json::from_str(
            r#"{"types":[
                {"code":"folder","name":"文件夹","extensions":[]},
                {"code":"word","name":"文档","extensions":["doc","docx","wps"]},
                {"code":"excel","name":"表格","extensions":["xls","xlsx"]},
                {"code":"document","name":"文本","extensions":["txt","md"]},
                {"code":"pdf","name":"PDF","extensions":["pdf"]}
            ]}"#,
        )
        .unwrap();
        let mut picked: std::collections::HashSet<String> = std::collections::HashSet::new();
        for e in ["doc", "txt", "pdf"] {
            picked.insert(e.to_string());
        }
        let (types, excluded) = derive_managed(&catalog, &picked);
        assert_eq!(types, vec!["word".to_string(), "document".to_string(), "pdf".to_string()]);
        assert_eq!(excluded["word"], serde_json::json!(["docx", "wps"]));
        assert_eq!(excluded["document"], serde_json::json!(["md"]));
        // pdf 只有一个后缀且被勾上，不该出现在排除表里
        assert!(excluded.get("pdf").is_none());
        assert!(excluded.get("excel").is_none());
    }

    #[test]
    fn managed_types_empty_means_unconfigured() {
        let paths = temp_paths("managed_empty");
        assert!(managed_types(&paths).is_empty());
        // 空配置写入被拒绝，避免出现"没勾选却能扫描"的状态
        assert!(save_managed_types(&paths, &[]).is_err());
    }

    #[test]
    fn save_managed_types_filters_and_persists() {
        let paths = temp_paths("managed_save");
        // 先放一份既有配置，验证保存受管类型不会覆盖其它选项
        save_app_config(
            &paths,
            &serde_json::json!({ "version": "2.0.0", "pageSize": 120 }),
        )
        .unwrap();
        let saved = save_managed_types(
            &paths,
            &["image".to_string(), "folder".to_string(), "image".to_string(), "word".to_string()],
        )
        .unwrap();
        assert_eq!(saved, vec!["image".to_string(), "word".to_string()]);
        assert_eq!(managed_types(&paths), saved);
        // 其它配置项必须保留
        let value = load_app_config(&paths);
        assert_eq!(value["version"], serde_json::json!("2.0.0"));
    }

    #[test]
    fn file_types_flattens_legacy_groups() {
        let paths = temp_paths("types_upgrade");
        fs::write(
            paths.config.join("file_types.json"),
            r#"{"groups":[{"code":"custom","name":"自定义","types":["word","custom_1"]}],"types":[{"code":"word","name":"我的 Word","extensions":["doc"]},{"code":"custom_1","name":"三维","extensions":["stp"],"custom":true}]}"#,
        )
        .unwrap();
        let value = file_types(&paths);
        // 分组层级被抹平，配置里不再有 groups
        assert!(value.get("groups").is_none());
        let codes: Vec<String> = value["types"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["code"].as_str().unwrap().to_string())
            .collect();
        // 顺序按原分组，组外类型接在后面；内置分类补齐
        assert_eq!(codes[0], "word");
        assert_eq!(codes[1], "custom_1");
        assert!(codes.iter().any(|c| c == "drawing"));
        // 用户改过的名称不能被内置清单覆盖
        let word = value["types"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["code"] == serde_json::json!("word"))
            .unwrap();
        assert_eq!(word["name"], serde_json::json!("我的 Word"));
        let on_disk = fs::read_to_string(paths.config.join("file_types.json")).unwrap();
        assert!(!on_disk.contains("\"groups\""));
    }

    #[test]
    fn update_type_keeps_code_and_prunes_dead_exts() {
        let paths = temp_paths("type_update");
        fs::write(
            paths.config.join("app.json"),
            r#"{"excludedExts":{"word":["rtf","docm"]}}"#,
        )
        .unwrap();
        let catalog = update_type(&paths, "word", "Office 文字", &["doc,docx,docm".to_string()]).unwrap();
        let word = catalog["types"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["code"] == serde_json::json!("word"))
            .unwrap();
        assert_eq!(word["name"], serde_json::json!("Office 文字"));
        assert_eq!(word["extensions"], serde_json::json!(["doc", "docx", "docm"]));
        // rtf 已不属于这个分类，它的排除项被清掉；docm 仍被关着，保留
        let app = load_app_config(&paths);
        assert_eq!(app["excludedExts"]["word"], serde_json::json!(["docm"]));
        // 名称改了，编码不动
        assert!(kind_pairs(&paths).iter().any(|(e, c)| e == "docm" && c == "word"));
    }
}
