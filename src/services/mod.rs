use crate::AppState;
use crate::bus;

use crate::{
    config,
    db,
    db::SoftwareSourceRow,
    fileops,
    fulltext,
    models::{Category, FileDetail, FileItem, IndexCounts, Page, ScanRoot, ScanStatus, TreeNode},
    scanner, software, versions, watcher,
};
use serde::Deserialize;
use uuid::Uuid;

/// 六个常用目录的自动挂载与独立配置
pub mod known;

// ---------------------------------------------------------------- 应用状态

pub fn get_app_state(state: &AppState) -> Result<serde_json::Value, String> {
    let roots: Vec<ScanRoot> = db::get_roots(&state.db_path)?;
    let categories = db::get_categories(&state.db_path)?;
    let counts = db::counts(&state.db_path)?;
    let scan_state = state.control.snapshot();
    let config = config::load_app_config(&state.paths);
    let managed = scanner::managed_types().unwrap_or_default();
    let software_sources = software::list_with_defaults(&state.db_path).unwrap_or_default();
    Ok(serde_json::json!({
        "roots": roots,
        "categories": categories,
        "counts": counts,
        "scan_state": scan_state,
        "config": config,
        "managed_types": managed,
        "software_sources": software_sources,
        // 没配置受管类型时，前端必须先弹类型选择，且不允许开始扫描
        "needs_type_setup": managed.is_empty(),
        "has_roots": roots.iter().any(|r| r.enabled),
        "is_scanning": state.control.running.load(std::sync::atomic::Ordering::SeqCst),
        "data_dir": state.paths.root.to_string_lossy(),
        "app_data_dir": std::env::var("APPDATA").unwrap_or_default()
    }))
}

pub fn get_config(state: &AppState) -> serde_json::Value {
    config::load_app_config(&state.paths)
}

pub fn save_config(value: serde_json::Value, state: &AppState) -> Result<(), String> {
    // managedTypes 走独立校验，这里顺带同步一次内存状态，避免保存后仍需重启
    if let Some(list) = value.get("managedTypes").and_then(|v| v.as_array()) {
        let mut types: Vec<String> = Vec::new();
        for item in list {
            if let Some(code) = item.as_str() {
                let code = code.trim();
                if !code.is_empty() && code != "folder" && !types.iter().any(|x| x == code) {
                    types.push(code.to_string());
                }
            }
        }
        scanner::set_managed_types(types.clone());
        if !types.is_empty() {
            let _ = db::purge_unmanaged(&state.db_path, &types);
        }
    }
    // 隐藏/系统条目开关同步进内存，保存后无需重启（设计文档 7.3 / 14.1）
    let include_hidden = value.get("includeHidden").and_then(|v| v.as_bool()).unwrap_or(false);
    let skip_system = value.get("skipSystemDirs").and_then(|v| v.as_bool()).unwrap_or(true);
    scanner::set_hidden_options(include_hidden, skip_system);
    let result = config::save_app_config(&state.paths, &value);
    // 关掉收录后立刻清理索引里已有的隐藏条目，用户保存完就能看到列表变干净
    if result.is_ok() && !include_hidden {
        let _ = scanner::purge_hidden(&state.db_path);
    }
    // 类型整体取消勾选时，它下面的扩展名排除项一并清掉（设计文档 6.7）
    if let Some(list) = value.get("managedTypes").and_then(|v| v.as_array()) {
        let managed: Vec<String> = list
            .iter()
            .filter_map(|x| x.as_str().map(|s| s.to_string()))
            .collect();
        let _ = config::prune_excluded_exts(&state.paths, &managed);
    }
    // 过滤类型可能一起改了，保存后立刻生效，不用重启（设计文档 6.7.1）
    if result.is_ok() {
        sync_type_filters(state);
    }
    result
}

/// 局部更新配置（设计文档 14.1）：只写传入的已知键，不覆盖其它配置项。
/// 视图偏好这类单键调整走这里，避免把设置页里正在编辑的内容冲掉。
pub fn patch_config(
    patch: serde_json::Value,
    state: &AppState,
) -> Result<serde_json::Value, String> {
    // 与 save_config 保持一致：受管类型与隐藏开关必须同步进内存，否则要重启才生效
    if let Some(list) = patch.get("managedTypes").and_then(|v| v.as_array()) {
        let mut types: Vec<String> = Vec::new();
        for item in list {
            if let Some(code) = item.as_str() {
                let code = code.trim();
                if !code.is_empty() && code != "folder" && !types.iter().any(|x| x == code) {
                    types.push(code.to_string());
                }
            }
        }
        scanner::set_managed_types(types.clone());
        if !types.is_empty() {
            let _ = db::purge_unmanaged(&state.db_path, &types);
        }
    }
    if patch.get("includeHidden").is_some() || patch.get("skipSystemDirs").is_some() {
        let current = config::load_app_config(&state.paths);
        let include_hidden = patch
            .get("includeHidden")
            .and_then(|v| v.as_bool())
            .unwrap_or_else(|| config::include_hidden(&state.paths));
        let skip_system = patch
            .get("skipSystemDirs")
            .and_then(|v| v.as_bool())
            .or_else(|| current.get("skipSystemDirs").and_then(|v| v.as_bool()))
            .unwrap_or(true);
        scanner::set_hidden_options(include_hidden, skip_system);
        if !include_hidden {
            let _ = scanner::purge_hidden(&state.db_path);
        }
    }
    config::patch_app_config(&state.paths, &patch)?;
    // filteredTypes 与 excludedExts 走 patch 时也要立刻生效
    if patch.get("filteredTypes").is_some() || patch.get("excludedExts").is_some() {
        sync_type_filters(state);
    }
    Ok(config::load_app_config(&state.paths))
}

/// 最近访问：按本地记录的路径批量取索引条目，失效路径不返回。
pub fn files_by_paths(
    paths: Vec<String>,
    state: &AppState,
) -> Result<Vec<FileItem>, String> {
    db::files_by_paths(&state.db_path, &paths)
}

// ---------------------------------------------------------------- 文件操作（右键菜单）

/// 重命名：只改文件名，成功后刷新所在目录索引。
pub fn rename_item(id: i64, new_name: String, state: &AppState) -> Result<String, String> {
    let paths = db::paths_by_ids(&state.db_path, &[id])?;
    let source = paths.first().ok_or("找不到该文件记录")?.clone();
    let target = fileops::rename(&source, &new_name)?;
    if let Some(parent) = std::path::Path::new(&source).parent() {
        let _ = scanner::refresh_paths(&state.db_path, &[parent.to_string_lossy().to_string()], false);
    }
    let _ = db::mark_deleted(&state.db_path, &source);
    refresh_siblings_async(state);
    Ok(target)
}

/// 删除：默认进回收站，索引标记为已删除，不做物理销毁。
pub fn delete_items(ids: Vec<i64>, state: &AppState) -> Result<usize, String> {
    let paths = db::paths_by_ids(&state.db_path, &ids)?;
    let removed = fileops::delete(&paths)?;
    for path in &paths {
        let _ = db::mark_deleted(&state.db_path, path);
    }
    refresh_siblings_async(state);
    Ok(removed)
}

/// 移动到指定目录：跨盘按"复制成功后删源"处理，完成后刷新目标目录。
pub fn move_items(ids: Vec<i64>, target_dir: String, state: &AppState) -> Result<usize, String> {
    let paths = db::paths_by_ids(&state.db_path, &ids)?;
    let moved = fileops::move_to(&paths, &target_dir)?;
    for path in &paths {
        let _ = db::mark_deleted(&state.db_path, path);
    }
    let _ = scanner::refresh_paths(&state.db_path, &[target_dir], true);
    refresh_siblings_async(state);
    Ok(moved.len())
}

/// 复制到指定目录：不改原文件与原有分类关系，只刷新目标目录索引。
pub fn copy_items(ids: Vec<i64>, target_dir: String, state: &AppState) -> Result<usize, String> {
    let paths = db::paths_by_ids(&state.db_path, &ids)?;
    let created = fileops::copy_to(&paths, &target_dir)?;
    let _ = scanner::refresh_paths(&state.db_path, &[target_dir], true);
    refresh_siblings_async(state);
    Ok(created.len())
}

// ---------------------------------------------------------------- 密码保护（界面级）

/// 设置或清除密码。kind = category | software；password 为空表示清除。
/// 忘记密码时允许直接清除，所以清除不需要旧密码。
pub fn set_access_password(
    kind: String,
    id: String,
    password: String,
    state: &AppState,
) -> Result<bool, String> {
    let password = password.trim().to_string();
    let hash = if password.is_empty() {
        None
    } else {
        if password.len() < 4 {
            return Err("密码至少 4 位".into());
        }
        Some(fileops::hash_password(&password))
    };
    match kind.as_str() {
        "category" => db::set_category_password(&state.db_path, &id, hash.as_deref())?,
        "software" => db::set_source_password(&state.db_path, &id, hash.as_deref())?,
        _ => return Err("未知的密码类型".into()),
    }
    Ok(hash.is_some())
}

/// 校验密码。没有设密码时直接通过。
pub fn verify_access_password(
    kind: String,
    id: String,
    password: String,
    state: &AppState,
) -> Result<bool, String> {
    let stored = match kind.as_str() {
        "category" => db::category_password_hash(&state.db_path, &id)?,
        "software" => db::source_password_hash(&state.db_path, &id)?,
        _ => return Err("未知的密码类型".into()),
    };
    if stored.is_empty() {
        return Ok(true);
    }
    Ok(fileops::verify_password(&password, &stored))
}

// ---------------------------------------------------------------- 软件来源

/// 软件清单：已探测到的 + 内置但没探测到的（设置页要能手动填）。
pub fn get_software_sources(state: &AppState) -> Result<Vec<SoftwareSourceRow>, String> {
    software::list_with_defaults(&state.db_path)
}

/// 重新探测微信、QQ 的安装状态与文件传输目录；手动配置过的不会被覆盖。
pub fn detect_software_sources(state: &AppState) -> Result<Vec<SoftwareSourceRow>, String> {
    software::detect_and_sync(&state.db_path)
}

/// 保存手动配置：是否安装、安装路径、文件存储路径。
pub fn save_software_source(
    source: SoftwareSourceRow,
    state: &AppState,
) -> Result<Vec<SoftwareSourceRow>, String> {
    let mut row = source;
    row.data_path = row.data_path.trim().to_string();
    // 只认文件存储路径：安装路径不参与配置，也不再校验与入库（设计文档 9.6）
    row.install_path = String::new();
    // 路径必须真实存在，不在错误位置凭空造目录
    if !row.data_path.is_empty() && !std::path::Path::new(&row.data_path).is_dir() {
        return Err("文件存储路径不存在，请确认后重新填写".into());
    }
    if row.installed && row.data_path.is_empty() {
        return Err("标记为已安装时，需要指定文件存储路径".into());
    }
    db::save_software_source(&state.db_path, &row, true)?;

    // 设计文档 9.6/37：保存的文件存储路径必须真的被索引，否则用户会看到"配置好了却什么都没有"
    let mut indexed = 0usize;
    if row.installed && !row.data_path.is_empty() {
        let _ = db::add_root_with_origin(&state.db_path, &row.data_path, "auto");
        if scanner::managed_types().is_some() {
            indexed = scanner::refresh_paths(&state.db_path, &[row.data_path.clone()], true).unwrap_or(0);
            let _ = db::touch_root(
                &state.db_path,
                &row.data_path,
                &chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            );
        }
    }
    let mut list = software::list_with_defaults(&state.db_path)?;
    // 用备注把这次索引的结果带回去，前端可以直接提示
    if let Some(item) = list.iter_mut().find(|x| x.code == row.code) {
        if indexed > 0 {
            item.note = format!("已加入扫描范围并索引 {} 项", indexed);
        } else if row.installed && !row.data_path.is_empty() {
            item.note = "已加入扫描范围，等待索引".into();
        }
    }
    Ok(list)
}

/// 手动添加一条软件来源：只需要软件名称与文件存储路径（设计文档 9.6）。
pub fn add_software_source(
    name: String,
    data_path: String,
    state: &AppState,
) -> Result<Vec<SoftwareSourceRow>, String> {
    let name = name.trim().to_string();
    let data_path = data_path.trim().to_string();
    if name.is_empty() {
        return Err("请填写软件名称".into());
    }
    if data_path.is_empty() || !std::path::Path::new(&data_path).is_dir() {
        return Err("文件存储路径不存在，请确认后重新填写".into());
    }
    let existing = db::get_software_sources(&state.db_path)?;
    if existing.iter().any(|x| x.name == name) {
        return Err("已经有同名来源".into());
    }
    let code = format!("custom_{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let row = SoftwareSourceRow {
        code,
        name,
        icon: "el-icon-folder-opened".to_string(),
        installed: true,
        install_path: String::new(),
        data_path: data_path.clone(),
        manual: true,
        detected: false,
        note: "手动添加".to_string(),
        file_count: 0,
        has_password: false,
    };
    db::save_software_source(&state.db_path, &row, true)?;
    // 手动添加的路径同样要进扫描范围，否则挂出来是空的
    let _ = db::add_root_with_origin(&state.db_path, &data_path, "auto");
    if scanner::managed_types().is_some() {
        let _ = scanner::refresh_paths(&state.db_path, &[data_path.clone()], true);
    }
    software::list_with_defaults(&state.db_path)
}

/// 移除一条软件来源：配置与它作为扫描范围的身份一起清掉，索引与磁盘文件不动。
pub fn remove_software_source(
    code: String,
    state: &AppState,
) -> Result<Vec<SoftwareSourceRow>, String> {
    let rows = db::get_software_sources(&state.db_path)?;
    let target = rows.iter().find(|x| x.code == code).cloned();
    db::delete_software_source(&state.db_path, &code)?;
    if let Some(row) = target {
        let still_used = db::get_software_sources(&state.db_path)?
            .iter()
            .any(|x| x.data_path == row.data_path);
        if !row.data_path.trim().is_empty() && !still_used {
            let _ = db::remove_root(&state.db_path, &row.data_path);
        }
    }
    software::list_with_defaults(&state.db_path)
}

/// 清除手动配置，恢复自动探测。
pub fn reset_software_source(
    code: String,
    state: &AppState,
) -> Result<Vec<SoftwareSourceRow>, String> {
    db::clear_manual(&state.db_path, &code)?;
    software::detect_and_sync(&state.db_path)
}

/// 某个软件来源下的文件列表；`keyword` 非空时按文件名过滤（顶部搜索框同样生效）。
pub fn get_source_files(
    code: String,
    page: Option<i64>,
    size: Option<i64>,
    date_from: Option<String>,
    date_to: Option<String>,
    sort: Option<String>,
    order: Option<String>,
    keyword: String,
    state: &AppState,
) -> Result<Page<FileItem>, String> {
    db::source_files(
        &state.db_path,
        &code,
        page.unwrap_or(1),
        size.unwrap_or(120),
        date_from.as_deref(),
        date_to.as_deref(),
        sort.as_deref(),
        order.as_deref(),
        &keyword,
    )
}

/// 空状态里的"立即扫描该路径"（设计文档 9.8）：
/// 确保该目录在扫描范围内 → 递归刷新索引 → 返回路径与本次收录条数，前端就地刷新列表。
pub fn scan_software_source(
    code: String,
    state: &AppState,
) -> Result<serde_json::Value, String> {
    let sources = software::list_with_defaults(&state.db_path)?;
    let row = sources
        .iter()
        .find(|item| item.code == code)
        .ok_or_else(|| "没有找到这个软件来源".to_string())?;
    let path = row.data_path.trim().to_string();
    if path.is_empty() {
        return Err("该软件还没有配置文件存储路径，请先在设置里填写".into());
    }
    if !std::path::Path::new(&path).is_dir() {
        return Err(format!("文件存储路径不存在：{}", path));
    }
    if scanner::managed_types().is_none() {
        return Err("请先在设置中勾选需要管理的文件类型".into());
    }
    db::add_root_with_origin(&state.db_path, &path, "auto")?;
    scanner::refresh_paths(&state.db_path, &[path.clone()], true)?;
    let _ = db::touch_root(
        &state.db_path,
        &path,
        &chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
    );
    let indexed = db::count_under(&state.db_path, &path).unwrap_or(0);
    Ok(serde_json::json!({ "path": path, "indexed": indexed }))
}

// ---------------------------------------------------------------- 受管文件类型

/// 设置页与首次引导共用的类型清单（分类平铺，无分组）。
/// 过滤类型、被关掉的后缀与“扩展名 → 分类”判定表都放在内存里给查询与扫描用，改配置后同步一次即可。
fn sync_type_filters(state: &AppState) {
    crate::db::set_excluded_types(crate::config::filtered_types(&state.paths));
    crate::db::set_excluded_exts(crate::config::excluded_exts(&state.paths));
    crate::scanner::set_excluded_exts(crate::config::excluded_exts(&state.paths));
    crate::scanner::set_kind_map(crate::config::kind_pairs(&state.paths));
}

/// 新增自定义分类（名称 + 后缀），自动加入受管清单。
pub fn add_custom_type(
    name: String,
    extensions: Vec<String>,
    state: &AppState,
) -> Result<serde_json::Value, String> {
    let catalog = crate::config::add_custom_types(&state.paths, vec![(name, extensions)])?;
    sync_type_filters(state);
    // 受管类型变了，扫描器同步
    crate::scanner::set_managed_types(crate::config::managed_types(&state.paths));
    Ok(catalog)
}

/// 批量新增分类：每行一条，名称 + 后缀。
#[derive(serde::Deserialize)]
pub struct CustomTypeInput {
    pub name: String,
    #[serde(default)]
    pub extensions: Vec<String>,
}

pub fn add_custom_types(
    items: Vec<CustomTypeInput>,
    state: &AppState,
) -> Result<serde_json::Value, String> {
    let payload = items
        .into_iter()
        .map(|it| (it.name, it.extensions))
        .collect::<Vec<_>>();
    let catalog = crate::config::add_custom_types(&state.paths, payload)?;
    sync_type_filters(state);
    crate::scanner::set_managed_types(crate::config::managed_types(&state.paths));
    Ok(catalog)
}

/// 维护一个分类：改它自己的名称与后缀名，别的分类不动（设计文档 6.7）。
/// 名称只影响显示，编码不变；后缀表变了要立刻重建扫描判定表，并把已入库记录重新归位。
pub fn update_type(
    code: String,
    name: String,
    extensions: Vec<String>,
    state: &AppState,
) -> Result<serde_json::Value, String> {
    let catalog = crate::config::update_type(&state.paths, &code, &name, &extensions)?;
    let exts: Vec<String> = catalog
        .get("types")
        .and_then(|t| t.as_array())
        .and_then(|list| {
            list.iter()
                .find(|t| t.get("code").and_then(|c| c.as_str()) == Some(code.as_str()))
        })
        .and_then(|t| t.get("extensions"))
        .and_then(|e| e.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let _ = crate::db::rekind_type(&state.db_path, &code, &exts);
    sync_type_filters(state);
    crate::scanner::set_managed_types(crate::config::managed_types(&state.paths));
    Ok(catalog)
}

/// 删除自定义分类：连同它名下的索引记录一起清掉，磁盘文件不动。
pub fn remove_custom_type(
    code: String,
    state: &AppState,
) -> Result<serde_json::Value, String> {
    let catalog = crate::config::remove_custom_type(&state.paths, &code)?;
    let _ = crate::db::purge_type(&state.db_path, &code);
    sync_type_filters(state);
    crate::scanner::set_managed_types(crate::config::managed_types(&state.paths));
    Ok(catalog)
}

pub fn get_file_type_catalog(state: &AppState) -> serde_json::Value {
    config::file_types(&state.paths)
}

/// 保存受管文件类型：至少勾选一种，保存后清掉被取消类型的索引，并同步扫描内存状态。
pub fn save_managed_types(types: Vec<String>, state: &AppState) -> Result<Vec<String>, String> {
    let saved = config::save_managed_types(&state.paths, &types)?;
    scanner::set_managed_types(saved.clone());
    let _ = db::purge_unmanaged(&state.db_path, &saved);
    Ok(saved)
}

pub fn get_index_counts(state: &AppState) -> Result<IndexCounts, String> {
    db::counts(&state.db_path)
}

// ---------------------------------------------------------------- 扫描范围

/// 选择文件夹：Tauri 的 dialog 插件换成 rfd（同样是系统原生 IFileOpenDialog）。
/// 这个调用会阻塞，界面侧一律放到后台线程里调，不在渲染线程上等。
pub fn pick_directory() -> Result<Option<String>, String> {
    let picked = rfd::FileDialog::new()
        .set_title("选择要加入索引的文件夹")
        .pick_folder();
    Ok(picked.map(|p| p.to_string_lossy().to_string()))
}

pub fn list_drives() -> Vec<crate::models::DriveInfo> {
    scanner::list_drives()
}

/// Windows 常用目录，首次配置扫描范围时给出可一键勾选的建议。
pub fn get_known_folders() -> Vec<serde_json::Value> {
    let mut result = Vec::new();
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let candidates = [
            ("桌面", "Desktop"),
            ("文档", "Documents"),
            ("下载", "Downloads"),
            ("图片", "Pictures"),
            ("视频", "Videos"),
        ];
        for (label, folder) in candidates {
            let path = std::path::PathBuf::from(&profile).join(folder);
            if path.is_dir() {
                result.push(serde_json::json!({
                    "label": label,
                    "path": path.to_string_lossy()
                }));
            }
        }
    }
    result
}

pub fn add_scan_root(path: String, state: &AppState) -> Result<(), String> {
    let trimmed = path.trim().to_string();
    if trimmed.is_empty() || !std::path::Path::new(&trimmed).is_dir() {
        return Err("请选择有效文件夹".into());
    }
    db::add_root(&state.db_path, &trimmed)?;
    restart_watcher(state)?;
    Ok(())
}

/// 移除扫描范围：停用并从索引中清掉该范围，物理文件不动。
pub fn remove_scan_root(path: String, state: &AppState) -> Result<(), String> {
    db::remove_root(&state.db_path, &path)?;
    restart_watcher(state)?;
    Ok(())
}

pub fn set_root_enabled(path: String, enabled: bool, state: &AppState) -> Result<(), String> {
    db::set_root_enabled(&state.db_path, &path, enabled)?;
    restart_watcher(state)?;
    Ok(())
}

fn restart_watcher(state: &AppState) -> Result<(), String> {
    let roots = db::active_roots(&state.db_path)?;
    let created = watcher::create(state.db_path.clone(), &roots)?;
    let mut guard = state.watcher.lock().map_err(|e| e.to_string())?;
    *guard = Some(created);
    Ok(())
}

// ---------------------------------------------------------------- 扫描任务

pub fn start_scan(state: &AppState) -> Result<(), String> {
    scanner::start(state)?;
    let _ = restart_watcher(state);
    Ok(())
}

pub fn pause_scan(state: &AppState) -> Result<(), String> {
    scanner::pause(state);
    Ok(())
}

pub fn resume_scan(state: &AppState) -> Result<(), String> {
    scanner::resume(state);
    Ok(())
}

pub fn cancel_scan(state: &AppState) -> Result<(), String> {
    scanner::cancel(state);
    Ok(())
}

pub fn get_scan_status(state: &AppState) -> ScanStatus {
    state.control.snapshot()
}

// ---------------------------------------------------------------- 刷新（三个层级）

pub fn refresh_folder(path: String, state: &AppState) -> Result<usize, String> {
    scanner::refresh_paths(&state.db_path, &[path], false)
}

pub fn refresh_root(path: String, state: &AppState) -> Result<usize, String> {
    let result = scanner::refresh_paths(&state.db_path, &[path], true);
    refresh_siblings_async(state);
    result
}

pub fn refresh_all(state: &AppState) -> Result<usize, String> {
    let roots = db::active_roots(&state.db_path)?;
    let result = scanner::refresh_paths(&state.db_path, &roots, true);
    refresh_siblings_async(state);
    result
}

// ---------------------------------------------------------------- 查询

pub fn list_files(
    keyword: String,
    view: String,
    kind: String,
    page: i64,
    size: i64,
    parent: Option<String>,
    date_from: Option<String>,
    date_to: Option<String>,
    sort: Option<String>,
    order: Option<String>,
    include_dirs: Option<bool>,
    state: &AppState,
) -> Result<Page<FileItem>, String> {
    db::list_files(
        &state.db_path,
        &keyword,
        &view,
        &kind,
        parent.as_deref(),
        page,
        size,
        date_from.as_deref(),
        date_to.as_deref(),
        sort.as_deref(),
        order.as_deref(),
        include_dirs,
    )
}

pub fn search_files(
    keyword: String,
    page: i64,
    size: i64,
    date_from: Option<String>,
    date_to: Option<String>,
    sort: Option<String>,
    order: Option<String>,
    state: &AppState,
) -> Result<Page<FileItem>, String> {
    db::list_files(
        &state.db_path,
        &keyword,
        "name",
        "",
        None,
        page,
        size,
        date_from.as_deref(),
        date_to.as_deref(),
        sort.as_deref(),
        order.as_deref(),
        None,
    )
}

pub fn get_recent_files(
    page: i64,
    size: i64,
    date_from: Option<String>,
    date_to: Option<String>,
    sort: Option<String>,
    order: Option<String>,
    state: &AppState,
) -> Result<Page<FileItem>, String> {
    db::list_files(
        &state.db_path,
        "",
        "recent",
        "",
        None,
        page,
        size,
        date_from.as_deref(),
        date_to.as_deref(),
        sort.as_deref(),
        order.as_deref(),
        // 首页只要文件，文件夹不进首页（设计文档 4.1）
        Some(false),
    )
}

pub fn get_folder_children(
    path: String,
    keyword: String,
    page: i64,
    size: i64,
    date_from: Option<String>,
    date_to: Option<String>,
    sort: Option<String>,
    order: Option<String>,
    include_dirs: Option<bool>,
    state: &AppState,
) -> Result<Page<FileItem>, String> {
    db::list_files(
        &state.db_path,
        keyword.as_str(),
        "name",
        "",
        Some(path.as_str()),
        page,
        size,
        date_from.as_deref(),
        date_to.as_deref(),
        sort.as_deref(),
        order.as_deref(),
        // 目录入口按 Windows 模式开关决定是否带文件夹
        include_dirs,
    )
}

pub fn get_folder_tree(parent: String, state: &AppState) -> Result<Vec<TreeNode>, String> {
    db::folder_children_dirs(&state.db_path, &parent)
}

pub fn get_file_detail(id: i64, state: &AppState) -> Result<Option<FileDetail>, String> {
    db::get_file_detail(&state.db_path, id)
}

// ---------------------------------------------------------------- 自定义分类

#[derive(Deserialize)]
pub struct CategoryInput {
    pub id: Option<String>,
    pub name: String,
    pub icon: Option<String>,
    pub description: Option<String>,
    pub color: Option<String>,
    pub sort_order: Option<i64>,
    pub move_files: Option<bool>,
    pub target_path: Option<String>,
}

pub fn create_category(input: CategoryInput, state: &AppState) -> Result<Category, String> {
    let name = input.name.trim().to_string();
    if name.is_empty() {
        return Err("分类名称不能为空".into());
    }
    let move_files = input.move_files.unwrap_or(false);
    let target = input.target_path.filter(|p| !p.trim().is_empty());
    if move_files && target.is_none() {
        return Err("移动文件必须指定目标目录".into());
    }
    let category = Category {
        id: Uuid::new_v4().to_string(),
        name,
        icon: input.icon.unwrap_or_else(|| "el-icon-collection-tag".into()),
        description: input.description.unwrap_or_default(),
        color: input.color.unwrap_or_default(),
        sort_order: input.sort_order.unwrap_or(0),
        move_files,
        target_path: target,
        file_count: 0,
        has_password: false,
    };
    db::create_category(&state.db_path, &category)?;
    Ok(category)
}

pub fn update_category(input: CategoryInput, state: &AppState) -> Result<(), String> {
    let id = input.id.clone().ok_or("缺少分类 ID")?;
    let name = input.name.trim().to_string();
    if name.is_empty() {
        return Err("分类名称不能为空".into());
    }
    let move_files = input.move_files.unwrap_or(false);
    let target = input.target_path.filter(|p| !p.trim().is_empty());
    if move_files && target.is_none() {
        return Err("移动文件必须指定目标目录".into());
    }
    let category = Category {
        id,
        name,
        icon: input.icon.unwrap_or_else(|| "el-icon-collection-tag".into()),
        description: input.description.unwrap_or_default(),
        color: input.color.unwrap_or_default(),
        sort_order: input.sort_order.unwrap_or(0),
        move_files,
        target_path: target,
        file_count: 0,
        has_password: false,
    };
    db::update_category(&state.db_path, &category)
}

/// 删除分类只删分类和关联关系，绝不删除物理文件。
pub fn delete_category(id: String, state: &AppState) -> Result<(), String> {
    db::delete_category(&state.db_path, &id)
}

pub fn add_files_to_category(ids: Vec<i64>, category: String, state: &AppState) -> Result<usize, String> {
    db::add_files_to_category(&state.db_path, &ids, &category)
}

pub fn remove_files_from_category(ids: Vec<i64>, category: String, state: &AppState) -> Result<usize, String> {
    db::remove_files_from_category(&state.db_path, &ids, &category)
}

/// 某个文件当前归属的分类（id + 名称）。
/// 右键菜单据此列出「从「X」中移除」，与「加入到分类」成对出现。
pub fn categories_of_file(file_id: i64, state: &AppState) -> Vec<(String, String)> {
    db::file_categories(&state.db_path, file_id).unwrap_or_default()
}

pub fn get_category_files(
    id: String,
    keyword: String,
    page: i64,
    size: i64,
    date_from: Option<String>,
    date_to: Option<String>,
    sort: Option<String>,
    order: Option<String>,
    state: &AppState,
) -> Result<Page<FileItem>, String> {
    db::category_files(
        &state.db_path,
        &id,
        &keyword,
        page,
        size,
        date_from.as_deref(),
        date_to.as_deref(),
        sort.as_deref(),
        order.as_deref(),
    )
}

// ---------------------------------------------------------------- 文件操作与预览

pub fn open_file(path: String) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("cmd")
            .args(["/C", "start", "", &path])
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// 打开所在文件夹并选中该文件。
pub fn open_folder(path: String) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let mut command = std::process::Command::new("explorer");
        if std::path::Path::new(&path).is_dir() {
            command.arg(&path);
        } else {
            command.arg(format!("/select,{}", path));
        }
        command.spawn().map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn copy_file_path(path: String) -> String {
    path
}

pub(crate) fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// 图片内嵌预览：不依赖 asset 协议，直接把图片读成 data URL。
pub fn get_preview_data(path: String) -> Result<String, String> {
    let p = std::path::Path::new(&path);
    let meta = std::fs::metadata(p).map_err(|e| e.to_string())?;
    if meta.len() > 16 * 1024 * 1024 {
        return Err("图片超过 16MB，暂不内嵌预览".into());
    }
    let ext = p
        .extension()
        .map(|x| x.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let mime = match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        _ => return Err("该格式暂不支持内嵌预览".into()),
    };
    let bytes = std::fs::read(p).map_err(|e| e.to_string())?;
    Ok(format!("data:{};base64,{}", mime, base64_encode(&bytes)))
}

/// 批量取图片缩略图：命中缓存直接返回，未命中时生成并落盘。
/// 单次上限 40 条，前端按 12 张一批调用，避免一次解码过多图片卡住主线程。
#[derive(serde::Serialize)]
pub struct ThumbnailItem {
    pub path: String,
    pub data: Option<String>,
    pub error: Option<String>,
}

/// 视频扩展名：这类文件走系统缩略图，其余走图片解码
const VIDEO_EXT: &[&str] = &[
    "mp4", "m4v", "avi", "mkv", "mov", "wmv", "flv", "rmvb", "rm", "mts", "m2ts", "webm", "mpg",
    "mpeg", "3gp", "vob", "asf", "f4v", "ogv",
];

fn is_video_path(path: &str) -> bool {
    std::path::Path::new(path)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .map(|e| VIDEO_EXT.contains(&e.as_str()))
        .unwrap_or(false)
}

fn thumbnail_for(cache_dir: &std::path::Path, path: &str) -> Result<String, String> {
    if is_video_path(path) {
        crate::thumbnail::video_thumbnail_data_url(cache_dir, path)
    } else {
        crate::thumbnail::thumbnail_data_url(cache_dir, path)
    }
}

pub fn get_thumbnails(paths: Vec<String>, state: &AppState) -> Vec<ThumbnailItem> {
    let cache_dir = state.paths.cache.join("thumbnails");
    paths
        .into_iter()
        .take(40)
        .map(|path| match thumbnail_for(&cache_dir, &path) {
            Ok(data) => ThumbnailItem {
                path,
                data: Some(data),
                error: None,
            },
            Err(e) => ThumbnailItem {
                path,
                data: None,
                error: Some(e),
            },
        })
        .collect()
}

/// 文本预览：只读前 256KB，避免打开超大文件把界面拖死。
pub fn read_text_preview(path: String) -> Result<String, String> {
    use std::io::Read;
    let file = std::fs::File::open(&path).map_err(|e| e.to_string())?;
    let mut buffer = Vec::new();
    file.take(256 * 1024).read_to_end(&mut buffer).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&buffer).to_string())
}

/// 手动刷新单个已索引路径，供右键菜单使用。
pub fn refresh_changed_paths(paths: Vec<String>, state: &AppState) -> Result<usize, String> {
    scanner::refresh_paths(&state.db_path, &paths, true)
}

// ---------------------------------------------------------------- 内容哈希与查重（设计文档 6.10）

/// 一级指纹：文件大小 + 前 64KB 的 MD5，用来快速把候选缩到很小的范围。
fn quick_hash(path: &str, size: i64) -> std::io::Result<String> {
    use md5::{Digest, Md5};
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Md5::new();
    hasher.update(size.to_le_bytes());
    let mut buffer = vec![0u8; 64 * 1024];
    let mut read_total = 0usize;
    while read_total < buffer.len() {
        let n = file.read(&mut buffer[read_total..])?;
        if n == 0 {
            break;
        }
        read_total += n;
    }
    hasher.update(&buffer[..read_total]);
    Ok(format!("{:x}", hasher.finalize()))
}

/// 二级指纹：整文件 MD5，只对同一 QuickHash 出现两次以上的候选调用。
fn full_hash(path: &str) -> std::io::Result<String> {
    use md5::{Digest, Md5};
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Md5::new();
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// 后台哈希队列的一轮：先补一级，再补二级。失败的文件写入唯一标记，既不重复尝试，也不会误判成重复。
pub fn hash_sweep_impl(state: &AppState, limit: Option<i64>) -> Result<db::HashBatch, String> {
    let cfg = config::load_app_config(&state.paths);
    if cfg.get("hashSweepEnabled").and_then(|v| v.as_bool()) == Some(false) {
        let status = db::hash_status(&state.db_path)?;
        return Ok(db::HashBatch {
            quick: 0,
            full: 0,
            pending: (status.total - status.quick_done).max(0),
        });
    }
    let batch = limit
        .unwrap_or_else(|| cfg.get("hashBatchSize").and_then(|v| v.as_i64()).unwrap_or(100))
        .clamp(1, 1000);
    let max_mb = cfg
        .get("hashMaxFileMb")
        .and_then(|v| v.as_i64())
        .unwrap_or(512)
        .max(1);
    let max_bytes = max_mb * 1024 * 1024;

    let mut quick_done = 0i64;
    for (id, path, size) in db::pending_quick_hash_files(&state.db_path, batch, max_bytes)? {
        let value = match quick_hash(&path, size) {
            Ok(hash) => {
                quick_done += 1;
                hash
            }
            // 读不了的文件写一个唯一值：不会和任何文件组成重复组，也不会被反复重试
            Err(_) => format!("x{:x}", id),
        };
        db::set_quick_hash(&state.db_path, id, &value)?;
    }

    let mut full_done = 0i64;
    for (id, path, _size) in db::pending_full_hash_files(&state.db_path, batch, max_bytes)? {
        let value = match full_hash(&path) {
            Ok(hash) => {
                full_done += 1;
                hash
            }
            Err(_) => format!("y{:x}", id),
        };
        db::set_file_hash(&state.db_path, id, &value)?;
    }

    let status = db::hash_status(&state.db_path)?;
    Ok(db::HashBatch {
        quick: quick_done,
        full: full_done,
        pending: (status.total - status.quick_done).max(0),
    })
}

pub fn hash_sweep(limit: Option<i64>, state: &AppState) -> Result<db::HashBatch, String> {
    hash_sweep_impl(state, limit)
}

pub fn get_hash_status(state: &AppState) -> Result<db::HashStatus, String> {
    db::hash_status(&state.db_path)
}

pub fn get_duplicate_groups(
    limit: Option<i64>,
    state: &AppState,
) -> Result<Vec<db::DuplicateGroup>, String> {
    db::duplicate_groups(&state.db_path, limit.unwrap_or(200).clamp(1, 1000))
}

pub fn get_version_groups(
    limit: Option<i64>,
    state: &AppState,
) -> Result<Vec<versions::VersionGroup>, String> {
    guard(|| {
        // 两阶段取数：先筛基名再取详情（设计文档 6.11.1）
        let rows = db::version_candidate_rows(&state.db_path, 200000)?;
        Ok(versions::group(rows, limit.unwrap_or(200).clamp(1, 1000)))
    })
}

// ---------------------------------------------------------------- 右键：同名文件 / 单文件历史版本（设计文档 3.5.2、3.5.3、6.11.3）

/// 命令护栏：命令跑在主线程上，一旦 panic 会把整个进程带走（用户看到的就是“闪退”）。
/// 这里统一兜住，宁可返回一句错误，也不让窗口消失。
fn guard<T>(work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)) {
        Ok(result) => result,
        Err(_) => Err("查询出错，已阻止崩溃；请刷新后重试".to_string()),
    }
}

/// 同名 / 版本兄弟索引：扫完或增删改后重建一次，之后每次右键只是内存查询。
pub fn refresh_siblings_async(state: &AppState) {
    let cache = state.siblings.clone();
    let db_path = state.db_path.clone();
    std::thread::spawn(move || {
        if let Ok(rows) = db::sibling_rows(&db_path) {
            let index = versions::SiblingIndex::build(rows);
            if let Ok(mut guard) = cache.lock() {
                *guard = Some(index);
            }
        }
    });
}

/// 缓存没热起来（启动瞬间或刚重建）时就地补一次：一张三列的 Id 表，几千到几十万条都在毫秒级。
fn ensure_siblings(state: &AppState) -> Result<(), String> {
    let missing = {
        let guard = state.siblings.lock().map_err(|e| e.to_string())?;
        guard.is_none()
    };
    if !missing {
        return Ok(());
    }
    let rows = db::sibling_rows(&state.db_path)?;
    let index = versions::SiblingIndex::build(rows);
    let mut guard = state.siblings.lock().map_err(|e| e.to_string())?;
    *guard = Some(index);
    Ok(())
}

#[derive(serde::Serialize)]
pub struct SiblingInfo {
    /// 同名份数（不含自己）
    pub same_name: i64,
    /// 版本兄弟份数（不含自己）
    pub versions: i64,
}

/// 右键菜单要不要显示“查看同名文件 / 查看历史版本”，只问这一句。
pub fn get_sibling_info(id: i64, state: &AppState) -> Result<SiblingInfo, String> {
    guard(|| {
        ensure_siblings(state)?;
        let guard_cache = state.siblings.lock().map_err(|e| e.to_string())?;
        let (same_name, versions) = guard_cache
            .as_ref()
            .map(|index| index.counts(id))
            .unwrap_or((0, 0));
        Ok(SiblingInfo {
            same_name: same_name as i64,
            versions: versions as i64,
        })
    })
}

/// 同名文件：索引里同名（忽略大小写）的那些，命中后只补这一小撮的详情。
pub fn get_same_name_files(
    id: i64,
    limit: Option<i64>,
    state: &AppState,
) -> Result<Vec<FileItem>, String> {
    guard(|| {
        ensure_siblings(state)?;
        let ids = {
            let cache = state.siblings.lock().map_err(|e| e.to_string())?;
            cache
                .as_ref()
                .map(|index| index.same_name_ids(id, limit.unwrap_or(200).clamp(1, 1000) as usize))
                .unwrap_or_default()
        };
        let mut items = db::files_by_ids(&state.db_path, &ids)?;
        items.sort_by(|a, b| b.update_time.cmp(&a.update_time));
        Ok(items)
    })
}

/// 单文件历史版本：只取这一条链，不再全库归组；没有版本兄弟时返回空。
pub fn get_file_versions(
    id: i64,
    state: &AppState,
) -> Result<Vec<versions::VersionEntry>, String> {
    guard(|| {
        ensure_siblings(state)?;
        let ids = {
            let cache = state.siblings.lock().map_err(|e| e.to_string())?;
            cache
                .as_ref()
                .map(|index| index.version_ids(id, 200))
                .unwrap_or_default()
        };
        if ids.len() < 2 {
            return Ok(Vec::new());
        }
        let items = db::files_by_ids(&state.db_path, &ids)?;
        Ok(versions::chain(items))
    })
}

// ---------------------------------------------------------------- 全局快速搜索快捷键（设计文档 3.7）

/// 注册全局快捷键：先注销旧的，失败时把旧的装回去，绝不出现“存了个按不出来的键”。
pub fn set_quick_hotkey(
    accelerator: String,
    state: &AppState,
) -> Result<(), String> {
    let text = accelerator.trim().to_string();
    if text.is_empty() {
        return Err("快捷键不能为空".to_string());
    }
    let parsed = crate::shell::hotkey::parse(&text)?;
    let old = state
        .hotkey
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or(None);
    if let Some(old) = old.clone() {
        let _ = crate::shell::hotkey::unregister(old);
    }
    if let Err(e) = crate::shell::hotkey::register(parsed) {
        if let Some(old) = old {
            let _ = crate::shell::hotkey::register(old);
        }
        return Err(format!("该组合键已被占用（{}），请换一个", e));
    }
    if let Ok(mut guard) = state.hotkey.lock() {
        *guard = Some(parsed);
    }
    config::patch_app_config(
        &state.paths,
        &serde_json::json!({ "quickSearchHotkey": text }),
    )?;
    Ok(())
}

/// 尝试注册一个组合键但不保存，供设置页“试一下”使用。
pub fn test_quick_hotkey(accelerator: String) -> Result<(), String> {
    let parsed = crate::shell::hotkey::parse(accelerator.trim())?;
    crate::shell::hotkey::register(parsed)?;
    let _ = crate::shell::hotkey::unregister(parsed);
    Ok(())
}


// ---------------------------------------------------------------- 全文检索（设计文档 6.12）

/// 需要排除正文索引的目录前缀（小写，含分隔符），命中则跳过该文件
fn fulltext_excluded(cfg: &serde_json::Value, path: &str) -> bool {
    let list = cfg
        .get("fulltextExcludeDirs")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if list.is_empty() {
        return false;
    }
    let lower = path.to_lowercase();
    list.iter().filter_map(|v| v.as_str()).any(|dir| {
        let dir = dir.trim().to_lowercase();
        !dir.is_empty() && lower.starts_with(&dir)
    })
}

/// 预热管线的扩展名白名单：文本 + Office；PDF 由 `fulltextPdf`（默认开）控制、
/// 图片由 `ocrImages`（默认关）控制——两项都是重活，用户关掉就不再进队列。
fn fulltext_exts(cfg: &serde_json::Value) -> Vec<String> {
    let with_pdf = cfg
        .get("fulltextPdf")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let with_images = cfg.get("ocrImages").and_then(|v| v.as_bool()).unwrap_or(false);
    fulltext::supported_exts_with(with_pdf, with_images)
}

/// 预热并发数：配置 warmConcurrency（0 = 自动）。
/// 自动按"核数 - 1"取，最多 4——OCR 是纯 CPU 活，开到 4 以上只会让前台跟着卡，
/// 吞吐却上不去（一台机器就那么多核）。
fn warm_concurrency(cfg: &serde_json::Value) -> usize {
    let manual = cfg
        .get("warmConcurrency")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    if manual > 0 {
        return (manual as usize).clamp(1, 8);
    }
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    // 28 逻辑核的机器上只开 4 条是白白浪费：按核数给足，但留 1 个核给前台，
    // 上限 8（OCR 每线程一个引擎 + 页面位图，8 条已能吃满磁盘与内存带宽，
    // 再往上加收益很小、内存涨得快）。
    cores.saturating_sub(1).clamp(1, 8)
}

/// 后台全文索引的一轮：抽一批正文写进 FTS5。扫描时让路，抽不出文本的只记状态不重试。
///
/// 4.0.8 起这一批是**并行**做的：把待办按并发数切片，几个线程各认各的图、各写各的库。
/// 单线程一轮只推进一个文件，一片几千张的图片要排几个小时，用户等不起。
pub fn fulltext_sweep_impl(
    state: &AppState,
    limit: Option<i64>,
) -> Result<db::FulltextStatus, String> {
    let cfg = config::load_app_config(&state.paths);
    let exts = fulltext_exts(&cfg);
    let max_bytes = cfg
        .get("fulltextMaxFileMb")
        .and_then(|v| v.as_i64())
        .unwrap_or(20)
        .max(1)
        * 1024
        * 1024;
    if cfg.get("fulltextEnabled").and_then(|v| v.as_bool()) == Some(false) {
        return db::fulltext_status(&state.db_path, &exts, None, max_bytes);
    }
    let conc = warm_concurrency(&cfg);
    let mut batch = limit
        .unwrap_or_else(|| cfg.get("fulltextBatchSize").and_then(|v| v.as_i64()).unwrap_or(30))
        .clamp(1, 500);
    // PDF / 图片要渲染 + OCR，单份可能就是几秒到几十秒。并行之后一批可以放大到
    // 并发数的 3 倍：整体耗时约等于"最慢那一片"，而不是逐个相加。
    let slow = exts
        .iter()
        .any(|e| e == "pdf" || fulltext::IMAGE_EXTS.contains(&e.as_str()));
    if slow {
        batch = batch.min((conc as i64 * 3).max(6)).min(24);
    }

    let scope = state
        .current_dir
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default();
    let pending = db::pending_fulltext_files(
        &state.db_path,
        batch,
        max_bytes,
        &exts,
        if scope.is_empty() { None } else { Some(scope.as_str()) },
    )?;
    let handled = pending.len();

    if handled > 1 && conc > 1 {
        let db_path = state.db_path.clone();
        let chunks = split_evenly(pending, conc);
        std::thread::scope(|s| {
            for chunk in chunks {
                let cfg = cfg.clone();
                let db_path = db_path.clone();
                s.spawn(move || {
                    for (id, path, ext) in chunk {
                        if fulltext_excluded(&cfg, &path) {
                            let _ = db::mark_fulltext_skipped(&db_path, id);
                            continue;
                        }
                        match fulltext::extract(&path, &ext) {
                            Some(text) => {
                                let _ = db::set_fulltext(&db_path, id, &text);
                            }
                            None => {
                                let _ = db::mark_fulltext_skipped(&db_path, id);
                            }
                        }
                    }
                });
            }
        });
    } else {
        for (id, path, ext) in pending {
            if fulltext_excluded(&cfg, &path) {
                db::mark_fulltext_skipped(&state.db_path, id)?;
                continue;
            }
            match fulltext::extract(&path, &ext) {
                Some(text) => db::set_fulltext(&state.db_path, id, &text)?,
                None => db::mark_fulltext_skipped(&state.db_path, id)?,
            }
        }
    }
    // 一批做完顺手清理已删除文件的正文，避免虚表只增不减
    if handled > 0 {
        let _ = db::prune_fulltext(&state.db_path);
    }
    db::fulltext_status(&state.db_path, &exts, None, max_bytes)
}

/// 把待办按并发数切成大小均匀的几片（大文件集中在一片会让其它线程早早干完闲着）
fn split_evenly<T>(items: Vec<T>, parts: usize) -> Vec<Vec<T>> {
    let parts = parts.max(1).min(items.len().max(1));
    let mut buckets: Vec<Vec<T>> = (0..parts).map(|_| Vec::new()).collect();
    for (i, item) in items.into_iter().enumerate() {
        buckets[i % parts].push(item);
    }
    buckets
}

pub fn fulltext_sweep(
    limit: Option<i64>,
    state: &AppState,
) -> Result<db::FulltextStatus, String> {
    fulltext_sweep_impl(state, limit)
}

pub fn get_fulltext_status(
    state: &AppState,
) -> Result<db::FulltextStatus, String> {
    let max_bytes = fulltext_max_bytes(state);
    let cfg = config::load_app_config(&state.paths);
    db::fulltext_status(&state.db_path, &fulltext_exts(&cfg), None, max_bytes)
}

/// 预热允许处理的最大单文件大小（配置里可改，默认 20MB）
fn fulltext_max_bytes(state: &AppState) -> i64 {    let cfg = config::load_app_config(&state.paths);
    cfg.get("fulltextMaxFileMb")
        .and_then(|v| v.as_i64())
        .unwrap_or(20)
        .max(1)
        * 1024
        * 1024
}

/// 预热的一个分项（文本文档 / PDF / 图片 OCR）
#[derive(Debug, Clone, serde::Serialize)]
pub struct WarmPart {
    /// text / pdf / image
    pub key: String,
    pub label: String,
    pub total: i64,
    pub done: i64,
    pub percent: i64,
    /// 这一项在设置里是否开启；关掉的不进队列，显示成「已关闭」
    pub enabled: bool,
}

/// 预热分项明细 + 速度 + 剩余时间，给左下角预热环的悬浮小框用
#[derive(Debug, Clone, serde::Serialize)]
pub struct WarmDetail {
    pub parts: Vec<WarmPart>,
    pub total: i64,
    pub done: i64,
    pub percent: i64,
    /// 最近速度（个/分钟），0 表示这几分钟没动静
    pub rate_per_min: i64,
    /// 预计剩余秒数；None = 已做完 / 已暂停 / 算不出速度
    pub eta_secs: Option<i64>,
    /// 全文检索总开关被关掉
    pub paused: bool,
}

fn owned(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

/// 预热分项：三类分开统计，分母与后台队列同一口径（关掉的项按 0 处理并标记 enabled=false）
pub fn warm_detail(state: &AppState, scope: Option<&str>) -> Result<WarmDetail, String> {
    let cfg = config::load_app_config(&state.paths);
    let paused = !cfg
        .get("fulltextEnabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let pdf_on = cfg
        .get("fulltextPdf")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let image_on = cfg.get("ocrImages").and_then(|v| v.as_bool()).unwrap_or(false);
    let max_bytes = fulltext_max_bytes(state);

    let mut text_exts = owned(fulltext::TEXT_EXTS);
    text_exts.extend(owned(fulltext::OFFICE_EXTS));

    let mut parts: Vec<WarmPart> = Vec::new();
    for (key, label, exts, enabled) in [
        ("text", "文本文档", text_exts, true),
        ("pdf", "PDF 索引", owned(fulltext::PDF_EXTS), pdf_on),
        ("image", "图片 OCR", owned(fulltext::IMAGE_EXTS), image_on),
    ] {
        let (total, done) = if enabled && !paused {
            let st = db::fulltext_status(&state.db_path, &exts, scope, max_bytes)?;
            (st.total, st.done)
        } else {
            (0, 0)
        };
        parts.push(WarmPart {
            key: key.to_string(),
            label: label.to_string(),
            total,
            done,
            percent: percent(done, total),
            enabled,
        });
    }

    let total: i64 = parts.iter().map(|p| p.total).sum();
    let done: i64 = parts.iter().map(|p| p.done).sum();
    let remaining = (total - done).max(0);
    // 速度按最近 10 分钟的入库条数折算；一轮预热 25 秒抽一批，取样窗口要足够宽才稳定
    let recent = db::recent_state_count(&state.db_path, 10).unwrap_or(0);
    let rate = (recent as f64 / 10.0).round() as i64;
    let eta_secs = if paused || remaining == 0 || rate <= 0 {
        None
    } else {
        Some(((remaining as f64 / rate as f64) * 60.0).round() as i64)
    };

    Ok(WarmDetail {
        parts,
        total,
        done,
        percent: percent(done, total),
        rate_per_min: rate,
        eta_secs,
        paused,
    })
}

/// 内容搜索：供快速搜索浮层的“内容”页签使用
pub fn search_fulltext_files(
    query: String,
    limit: Option<i64>,
    state: &AppState,
) -> Result<Vec<db::FulltextHit>, String> {
    db::search_fulltext(&state.db_path, &query, limit.unwrap_or(30))
}

/// 命中上下文：拿到命中段前后各 radius 段（默认 3 段）
pub fn fulltext_context(
    file_id: i64,
    keyword: String,
    radius: Option<usize>,
    state: &AppState,
) -> Result<db::FulltextContext, String> {
    db::fulltext_context(
        &state.db_path,
        file_id,
        &keyword,
        radius.unwrap_or(3).clamp(0, 10),
    )
}

/// 前端每次导航上报当前目录，预热队列据此优先处理“正在看的这一摊”（设计文档 6.12.2）
pub fn set_current_dir(dir: String, state: &AppState) -> Result<(), String> {
    if let Ok(mut guard) = state.current_dir.lock() {
        *guard = dir.trim().to_string();
    }
    Ok(())
}

/// 左下角状态环需要的三组数据：全局扫描、全局预热、当前目录预热（设计文档 3.8）
#[derive(Debug, Clone, serde::Serialize)]
pub struct IndexStatus {
    pub scanning: bool,
    pub scan_status: String,
    pub scan_label: String,
    pub scan_percent: i64,
    pub warm_total: i64,
    pub warm_done: i64,
    pub warm_percent: i64,
    pub scope_path: String,
    pub scope_total: i64,
    pub scope_done: i64,
    pub scope_percent: i64,
    /// 当前目录是否落在某个已启用的扫描根下
    pub scope_in_scope: bool,
    /// 正在扫描的根是否覆盖当前目录
    pub scope_scanning: bool,
    /// 当前目录的扫描完成度：扫过=100，没纳入范围=0，正在扫=全局进度
    pub scope_scan_percent: i64,
    /// 覆盖当前目录的那个扫描根上次扫描时间
    pub scope_last_scan: String,
    /// 每个扫描根自己的扫描状态（键是规范化路径）
    pub root_scans: std::collections::HashMap<String, crate::models::RootScanState>,
}

/// 路径规范化：统一分隔符、去尾部分隔符、转小写，用于“根覆盖目录”的判断
fn norm_path(path: &str) -> String {
    path.replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

/// 单个扫描根的扫描状态：只扫这一个目录，状态单独记在自己那份里（设计文档 7.2.3）
pub fn scan_root_now(
    path: String,
    state: &AppState,
) -> Result<(), String> {
    let target = path.trim().to_string();
    if target.is_empty() {
        return Err("路径为空".into());
    }
    let key = norm_path(&target);
    let started_at = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    {
        let mut map = state.root_scans.lock().map_err(|e| e.to_string())?;
        if map.get(&key).map(|s| s.status == "running").unwrap_or(false) {
            // 这个目录已经在扫了，不重复开第二份
            return Ok(());
        }
        map.insert(
            key.clone(),
            crate::models::RootScanState {
                status: "running".into(),
                message: format!("正在扫描 {}", target),
                files: 0,
                started_at: Some(started_at.clone()),
                finished_at: None,
            },
        );
    }
    let db_path = state.db_path.clone();
    let scans = state.root_scans.clone();
    let siblings = state.siblings.clone();
    std::thread::spawn(move || {
        let result = scanner::refresh_paths(&db_path, &[target.clone()], true);
        let at = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let ok = result.is_ok();
        if let Ok(mut map) = scans.lock() {
            let entry = map.entry(key).or_default();
            match result {
                Ok(n) => {
                    entry.status = "done".into();
                    entry.files = n as i64;
                    entry.message = format!("已扫描 {} 个文件", n);
                }
                Err(e) => {
                    entry.status = "error".into();
                    entry.message = e;
                }
            }
            entry.finished_at = Some(at.clone());
        }
        // 扫完重建同名 / 版本索引，下一次右键就是内存查询（设计文档 6.11.3）
        if let Ok(rows) = db::sibling_rows(&db_path) {
            let index = versions::SiblingIndex::build(rows);
            if let Ok(mut guard) = siblings.lock() {
                *guard = Some(index);
            }
        }
        // 扫完只更新这一个根的最后扫描时间，别的根不受影响
        let _ = db::touch_root(&db_path, &target, &at);
        if ok {
            bus::emit(bus::Event::RootScanDone {
                root: target.clone(),
            });
        }
    });
    Ok(())
}

/// root 是否是 path 本身或它的祖先目录
fn covers(root: &str, path: &str) -> bool {
    let r = norm_path(root);
    let p = norm_path(path);
    !r.is_empty() && (p == r || p.starts_with(&format!("{}\\", r)))
}

fn percent(done: i64, total: i64) -> i64 {
    if total <= 0 {
        // 没有可预热文件时按“已完成”显示，避免一个永远停在 0% 的环
        return 100;
    }
    (((done as f64) * 100.0 / (total as f64)).round() as i64).clamp(0, 100)
}

pub fn get_index_status(
    scope: Option<String>,
    state: &AppState,
) -> Result<IndexStatus, String> {
    let cfg = config::load_app_config(&state.paths);
    // 进度环的分母必须和后台队列同一口径：PDF / 图片开关一变，环跟着变
    let exts = fulltext_exts(&cfg);
    let max_bytes = fulltext_max_bytes(state);
    let report = state.control.snapshot();
    // 预热在设置里被关掉时，队列永远不会再推进，环会一直卡在某个红色百分比上。
    // 这种情况按“没有待预热”处理，环直接显示 100（灰掉也可以，但别留一个永远不动的红）。
    let warm_enabled = cfg
        .get("fulltextEnabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let warm = if warm_enabled {
        db::fulltext_status(&state.db_path, &exts, None, max_bytes)?
    } else {
        db::FulltextStatus { total: 0, done: 0 }
    };
    let scope = scope.unwrap_or_default();
    let scope_trimmed = scope.trim().to_string();
    let scoped = if scope_trimmed.is_empty() || !warm_enabled {
        warm.clone()
    } else {
        db::fulltext_status(&state.db_path, &exts, Some(scope_trimmed.as_str()), max_bytes)?
    };
    // 当前目录属于哪个扫描根：取覆盖它的、路径最长（最贴近）的那个根
    let mut scope_in_scope = false;
    let mut scope_last_scan = String::new();
    let mut scope_root_key = String::new();
    if !scope_trimmed.is_empty() {
        let mut best = 0usize;
        for root in db::get_roots(&state.db_path).unwrap_or_default() {
            if !root.enabled || !covers(&root.path, &scope_trimmed) {
                continue;
            }
            let len = norm_path(&root.path).len();
            if len >= best {
                best = len;
                scope_in_scope = true;
                scope_last_scan = root.last_scan_time.clone().unwrap_or_default();
                scope_root_key = norm_path(&root.path);
            }
        }
    }
    // 每个根自己的扫描状态：这个根正在单独扫，就按“正在扫描”算（设计文档 7.2.3）
    let root_scans = state
        .root_scans
        .lock()
        .map(|m| m.clone())
        .unwrap_or_default();
    let root_running = !scope_root_key.is_empty()
        && root_scans
            .get(&scope_root_key)
            .map(|s| s.status == "running")
            .unwrap_or(false);
    let scope_scanning = root_running
        || (report.status == "running"
            && !scope_trimmed.is_empty()
            && covers(&report.root, &scope_trimmed));
    // ---------------------------------------------------------------- 扫描环的百分比
    // 不能只看内存里的 controller：单独扫某个根（scan_root_now）不走 controller，
    // 而且进程重启后 controller 归零，环会永远停在 0% 的红。
    // 这里改成看落库的「每个启用根上次扫描时间」：
    //   已完成根数 / 启用根数 → 百分比；取消过或还没扫过的根算未完成。
    let all_roots = db::get_roots(&state.db_path).unwrap_or_default();
    let enabled_roots: Vec<_> = all_roots.iter().filter(|r| r.enabled).collect();
    let scanned_roots = enabled_roots
        .iter()
        .filter(|r| {
            r.last_scan_time
                .as_deref()
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false)
        })
        .count();
    let any_root_running = report.status == "running"
        || root_scans.values().any(|s| s.status == "running");
    let scan_percent = if enabled_roots.is_empty() {
        0
    } else if any_root_running {
        // 正在扫：全局 controller 有进度就用它，否则按“已完成根数”估，封顶 99
        if report.status == "running" {
            (report.progress as i64).clamp(0, 99)
        } else {
            ((scanned_roots as i64) * 100 / enabled_roots.len() as i64).clamp(0, 99)
        }
    } else {
        (scanned_roots as i64) * 100 / enabled_roots.len() as i64
    };
    // 单独扫某个根时没有可用的百分比，交给前端转圈表示“正在扫描”
    let scope_scan_percent = if scope_scanning {
        if report.status == "running" {
            report.progress as i64
        } else {
            scan_percent
        }
    } else if scope_in_scope && !scope_last_scan.is_empty() {
        100
    } else {
        0
    };
    Ok(IndexStatus {
        scanning: report.status == "running" || any_root_running,
        scan_status: report.status.clone(),
        scan_label: report.label.clone(),
        scan_percent,
        warm_total: warm.total,
        warm_done: warm.done,
        warm_percent: percent(warm.done, warm.total),
        scope_path: scope_trimmed,
        scope_total: scoped.total,
        scope_done: scoped.done,
        scope_percent: percent(scoped.done, scoped.total),
        scope_in_scope,
        scope_scanning,
        scope_scan_percent,
        scope_last_scan,
        root_scans,
    })
}



// ---------------------------------------------------------------- 界面直用的轻封装

/// 分类清单：原来由 get_app_state 一起返回，GPUI 版按需单独取，避免整包序列化。
pub fn db_categories(state: &AppState) -> Result<Vec<Category>, String> {
    db::get_categories(&state.db_path)
}

/// 扫描范围清单
pub fn db_roots(state: &AppState) -> Result<Vec<ScanRoot>, String> {
    db::get_roots(&state.db_path)
}
