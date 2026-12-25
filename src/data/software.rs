//! 软件来源自动探测（设计文档 9.5 / 9.6）。
//!
//! 只做只读判断：读注册表里的安装信息、看几个常见安装目录、看用户文档目录下的固定子目录。
//! 不启动第三方软件，不写系统盘，不修改微信、QQ、飞秋自己的配置。
//! 探测结果写进 Software_Source 表；标了 Manual 的记录不会被覆盖。

use std::path::{Path, PathBuf};

use crate::db::{self, SoftwareSourceRow};

/// 一条内置探测规则。字段含义与 14.2 software_rules.json 一一对应。
struct Rule {
    code: &'static str,
    name: &'static str,
    icon: &'static str,
    /// 注册表里读取安装目录的 (子键, 值名)
    install_reg: &'static [(&'static str, &'static str)],
    /// 常见安装目录候选
    install_dirs: &'static [&'static str],
    /// 用于判断"装没装"的可执行文件名
    exe_names: &'static [&'static str],
    /// 卸载表里显示名的匹配关键词（找不到注册表安装信息时兜底）
    uninstall_keywords: &'static [&'static str],
    /// 卸载表里必须排除的关键词，避免把 QQ音乐、QQ游戏 当成 QQ
    exclude_keywords: &'static [&'static str],
    /// 文件传输目录候选（支持 %USERPROFILE% 占位）
    data_candidates: &'static [&'static str],
}

const RULES: &[Rule] = &[
    Rule {
        code: "wechat",
        name: "微信",
        icon: "el-icon-chat-dot-round",
        install_reg: &[("Software\\Tencent\\WeChat", "InstallPath"), ("Software\\Tencent\\Weixin", "InstallPath")],
        install_dirs: &[
            "C:\\Program Files (x86)\\Tencent\\WeChat",
            "C:\\Program Files\\Tencent\\WeChat",
            "C:\\Program Files\\Tencent\\Weixin",
            "C:\\Program Files (x86)\\Tencent\\Weixin",
        ],
        exe_names: &["WeChat.exe", "Weixin.exe"],
        uninstall_keywords: &["微信", "wechat", "weixin"],
        exclude_keywords: &["企业微信", "wxwork"],
        data_candidates: &[
            "%USERPROFILE%\\Documents\\WeChat Files",
            "%USERPROFILE%\\Documents\\xwechat_files",
            "%USERPROFILE%\\xwechat_files",
            "%USERPROFILE%\\OneDrive\\Documents\\WeChat Files",
        ],
    },
    Rule {
        code: "qq",
        name: "QQ",
        icon: "el-icon-user",
        install_reg: &[
            ("Software\\Tencent\\QQ", "Install"),
            ("Software\\Tencent\\QQNT", "InstallPath"),
        ],
        install_dirs: &[
            "C:\\Program Files\\Tencent\\QQNT",
            "C:\\Program Files (x86)\\Tencent\\QQNT",
            "C:\\Program Files (x86)\\Tencent\\QQ",
            "C:\\Program Files\\Tencent\\QQ",
        ],
        exe_names: &["QQ.exe", "QQScLauncher.exe"],
        uninstall_keywords: &["qq"],
        // QQ音乐、QQ游戏、QQ浏览器都带 QQ，必须排除，否则会把它们误判成 QQ
        exclude_keywords: &["音乐", "music", "游戏", "game", "浏览器", "browser", "影音", "直播", "输入法", "pinyin"],
        data_candidates: &[
            "%USERPROFILE%\\Documents\\Tencent Files",
            "%USERPROFILE%\\OneDrive\\Documents\\Tencent Files",
            "%USERPROFILE%\\Documents\\Tencent Files NT",
        ],
    },
];

/// 探测结果：装没装、装在哪、文件存在哪。
struct Detected {
    installed: bool,
    /// 只用于判断“装没装”，不再入库也不展示
    #[allow(dead_code)]
    install_path: String,
    data_path: String,
    note: String,
}

fn expand(raw: &str) -> PathBuf {
    let mut text = raw.to_string();
    for (key, value) in [
        ("%USERPROFILE%", std::env::var("USERPROFILE").unwrap_or_default()),
        ("%PUBLIC%", std::env::var("PUBLIC").unwrap_or_default()),
        ("%LOCALAPPDATA%", std::env::var("LOCALAPPDATA").unwrap_or_default()),
    ] {
        if !value.is_empty() {
            text = text.replace(key, &value);
        }
    }
    PathBuf::from(text)
}

fn first_dir(candidates: &[&str]) -> Option<String> {
    for raw in candidates {
        let path = expand(raw);
        if path.is_dir() {
            return Some(path.to_string_lossy().to_string());
        }
    }
    None
}

fn reg_string(subkey: &str, value: &str) -> Option<String> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    let key = RegKey::predef(HKEY_CURRENT_USER).open_subkey(subkey).ok()?;
    let text: String = key.get_value(value).ok()?;
    let text = text.trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

/// 卸载表兜底：按显示名关键词找安装目录，飞秋基本靠这一路。
/// 显示名里带排除词的（QQ音乐、QQ游戏）直接跳过，避免误判。
fn reg_uninstall_dirs(keywords: &[&str], excludes: &[&str]) -> Vec<String> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    let mut out = Vec::new();
    let roots = [
        (HKEY_LOCAL_MACHINE, "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall"),
        (HKEY_LOCAL_MACHINE, "SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall"),
        (HKEY_CURRENT_USER, "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall"),
    ];
    for (root, path) in roots {
        let Ok(key) = RegKey::predef(root).open_subkey(path) else {
            continue;
        };
        for name in key.enum_keys().flatten() {
            let Ok(sub) = key.open_subkey(&name) else {
                continue;
            };
            let display: String = sub.get_value("DisplayName").unwrap_or_default();
            let lower = display.to_lowercase();
            if !keywords.iter().any(|k| lower.contains(&k.to_lowercase())) {
                continue;
            }
            if excludes.iter().any(|k| lower.contains(&k.to_lowercase())) {
                continue;
            }
            if let Ok(location) = sub.get_value::<String, _>("InstallLocation") {
                let location = location.trim().to_string();
                if !location.is_empty() {
                    out.push(location);
                }
            }
        }
    }
    out
}

fn exe_in_dir(dir: &Path, names: &[&str]) -> bool {
    names.iter().any(|name| dir.join(name).is_file())
}

fn detect_one(rule: &Rule) -> Detected {
    let mut notes: Vec<String> = Vec::new();
    let mut install_path = String::new();

    // 1. 注册表里的安装目录
    for (subkey, value) in rule.install_reg {
        if let Some(found) = reg_string(subkey, value) {
            let candidate = PathBuf::from(found.trim_end_matches('\\'));
            if candidate.is_dir() {
                install_path = candidate.to_string_lossy().to_string();
                break;
            }
        }
    }

    // 2. 常见安装目录
    if install_path.is_empty() {
        for raw in rule.install_dirs {
            let path = expand(raw);
            if path.is_dir() && exe_in_dir(&path, rule.exe_names) {
                install_path = path.to_string_lossy().to_string();
                break;
            }
        }
    }

    // 3. 卸载表兜底：必须在这个目录里真的能找到主程序，否则不认
    if install_path.is_empty() {
        for dir in reg_uninstall_dirs(rule.uninstall_keywords, rule.exclude_keywords) {
            let path = PathBuf::from(dir.trim_end_matches('\\'));
            if path.is_dir() && exe_in_dir(&path, rule.exe_names) {
                install_path = path.to_string_lossy().to_string();
                notes.push("安装位置来自卸载表".into());
                break;
            }
        }
    }

    let exe_ok = if !install_path.is_empty() {
        exe_in_dir(Path::new(&install_path), rule.exe_names)
    } else {
        false
    };
    let installed = !install_path.is_empty() || exe_ok;

    // 4. 文件传输目录：微信/QQ 会优先用注册表里用户改过的保存路径
    let mut data_path = String::new();
    if rule.code == "wechat" {
        if let Some(save) = reg_string("Software\\Tencent\\WeChat", "FileSavePath") {
            let save = save.trim().trim_end_matches('\\');
            if save.eq_ignore_ascii_case("MyDocument:") {
                if let Some(found) = first_dir(&["%USERPROFILE%\\Documents\\WeChat Files"]) {
                    data_path = found;
                }
            } else if !save.is_empty() {
                let custom = PathBuf::from(save);
                for candidate in [custom.join("WeChat Files"), custom.clone()] {
                    if candidate.is_dir() {
                        data_path = candidate.to_string_lossy().to_string();
                        notes.push("文件目录取自微信保存路径设置".into());
                        break;
                    }
                }
            }
        }
    }
    if data_path.is_empty() {
        if let Some(found) = first_dir(rule.data_candidates) {
            data_path = found;
        }
    }

    if installed && data_path.is_empty() {
        notes.push("已安装但没找到文件存储目录，请手动指定".into());
    }
    if !installed {
        notes.push("未检测到安装".into());
    }

    Detected {
        installed,
        install_path,
        data_path,
        note: notes.join("；"),
    }
}

/// 退役历史遗留的"自动探测来源"：凡是没有手动标记（Manual=0）的行，一律标成已移除。
///
/// 4.0.3 起软件来源页不预置任何默认软件——微信、QQ 这类内置探测项不再自动挂在列表里，
/// 需要就去「添加软件」自己登记。这里保留的是用户自己配过（Manual=1）的来源。
pub fn retire_defaults(db_path: &str) -> Result<usize, String> {
    let rows = db::get_software_sources(db_path)?;
    let mut removed = 0usize;
    for row in rows {
        if row.manual {
            continue;
        }
        let path = row.data_path.trim().to_string();
        if db::delete_software_source(db_path, &row.code).is_ok() {
            removed += 1;
            // 退役的同时把它带来的扫描范围一起摘掉，否则目录还在后台被扫
            if !path.is_empty() {
                let still_used = db::get_software_sources(db_path)
                    .map(|list| list.iter().any(|x| x.data_path == path))
                    .unwrap_or(false);
                if !still_used {
                    let _ = db::remove_root(db_path, &path);
                }
            }
        }
    }
    Ok(removed)
}

/// 跑一遍探测，返回最新的软件来源列表。
///
/// **不新增任何来源。** 只对库里已经存在的行刷新探测状态（说明、是否装得上），
/// 这样"软件来源"永远是用户自己登记的那几条，不会凭空冒出微信、QQ 这种默认项。
pub fn detect_and_sync(db_path: &str) -> Result<Vec<SoftwareSourceRow>, String> {
    let existing = db::get_software_sources(db_path)?;
    for rule in RULES {
        if !existing.iter().any(|x| x.code == rule.code) {
            continue;
        }
        let found = detect_one(rule);
        let row = SoftwareSourceRow {
            code: rule.code.to_string(),
            name: rule.name.to_string(),
            icon: rule.icon.to_string(),
            installed: found.installed,
            // 安装路径不再入库：装在哪不影响能不能看到文件（设计文档 9.6）
            install_path: String::new(),
            data_path: found.data_path.trim().to_string(),
            manual: false,
            detected: found.installed,
            note: found.note,
            file_count: 0,
            has_password: false,
        };
        db::apply_detection(db_path, &row)?;
    }
    db::get_software_sources(db_path)
}

/// 已安装且文件存储路径有效的来源，确保目录在扫描范围内。
/// 只补范围，不做全量索引：启动时不能让磁盘被长时间占用（设计文档 9.8）。
pub fn ensure_roots(db_path: &str) -> Result<usize, String> {
    let rows = db::get_software_sources(db_path)?;
    let mut added = 0usize;
    for row in rows {
        if !row.installed {
            continue;
        }
        let path = row.data_path.trim();
        if path.is_empty() || !std::path::Path::new(path).is_dir() {
            continue;
        }
        if db::add_root_with_origin(db_path, path, "auto").is_ok() {
            added += 1;
        }
    }
    Ok(added)
}

/// 软件来源清单：库里有什么就返回什么。
///
/// 早先这里会在末尾补上内置规则里"没探测到"的微信、QQ 占位行，结果这两条永远挂在列表里、
/// 移除后还会被补回来。现在不补任何默认项——没探测到的软件不出现在列表里，
/// 用户需要的其它软件用「添加软件」自己登记。
pub fn list_with_defaults(db_path: &str) -> Result<Vec<SoftwareSourceRow>, String> {
    db::get_software_sources(db_path)
}
