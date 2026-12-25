//! 真实文件系统操作（设计文档 12.5）。
//!
//! 这里只做"改磁盘"，索引更新交给调用方：操作成功后再刷新相关目录，
//! 保证不会出现"库里改了、磁盘没改"的脏数据。

use std::fs;
use std::path::{Path, PathBuf};

const INVALID_CHARS: &[char] = &['<', '>', ':', '"', '/', '\\', '|', '?', '*'];

/// 校验新文件名：非法字符、保留名、首尾空格一律拒绝。
pub fn validate_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("名称不能为空".into());
    }
    if trimmed == "." || trimmed == ".." {
        return Err("名称不能是 . 或 ..".into());
    }
    if trimmed.chars().any(|c| INVALID_CHARS.contains(&c)) {
        return Err("名称里不能包含 < > : \" / \\ | ? * 这些字符".into());
    }
    if trimmed.chars().any(|c| (c as u32) < 32) {
        return Err("名称里不能包含控制字符".into());
    }
    if trimmed.len() > 200 {
        return Err("名称过长".into());
    }
    Ok(trimmed.to_string())
}

fn path_of(raw: &str) -> Result<PathBuf, String> {
    let p = PathBuf::from(raw);
    if !p.exists() {
        return Err(format!("路径不存在：{}", raw));
    }
    Ok(p)
}

/// 重命名：只改名字，不换目录。
pub fn rename(path: &str, new_name: &str) -> Result<String, String> {
    let source = path_of(path)?;
    let name = validate_name(new_name)?;
    let parent = source.parent().ok_or("无法定位父目录")?;
    let target = parent.join(&name);
    if target == source {
        return Ok(source.to_string_lossy().to_string());
    }
    if target.exists() {
        return Err(format!("同一目录下已经有「{}」", name));
    }
    fs::rename(&source, &target).map_err(|e| format!("重命名失败：{}", e))?;
    Ok(target.to_string_lossy().to_string())
}

/// 删除：默认进回收站，不做物理删除。
pub fn delete(paths: &[String]) -> Result<usize, String> {
    let mut done = 0;
    for raw in paths {
        let path = path_of(raw)?;
        trash::delete(&path).map_err(|e| format!("删除 {} 失败：{}", raw, e))?;
        done += 1;
    }
    Ok(done)
}

fn copy_dir(source: &Path, target: &Path) -> Result<(), String> {
    fs::create_dir_all(target).map_err(|e| format!("创建目录失败：{}", e))?;
    for entry in fs::read_dir(source).map_err(|e| format!("读取目录失败：{}", e))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let from = entry.path();
        let to = target.join(entry.file_name());
        if from.is_dir() {
            copy_dir(&from, &to)?;
        } else {
            fs::copy(&from, &to).map_err(|e| format!("复制失败：{}", e))?;
        }
    }
    Ok(())
}

/// 复制到目标目录：同名文件直接拒绝，不覆盖。
pub fn copy_to(paths: &[String], target_dir: &str) -> Result<Vec<String>, String> {
    let dir = PathBuf::from(target_dir);
    if !dir.is_dir() {
        return Err("目标目录不存在".into());
    }
    let mut created = Vec::new();
    for raw in paths {
        let source = path_of(raw)?;
        let name = source.file_name().ok_or("无法读取文件名")?;
        let target = dir.join(name);
        if target.exists() {
            return Err(format!("目标目录里已经有「{}」", name.to_string_lossy()));
        }
        if source.is_dir() {
            copy_dir(&source, &target)?;
        } else {
            fs::copy(&source, &target).map_err(|e| format!("复制失败：{}", e))?;
        }
        created.push(target.to_string_lossy().to_string());
    }
    Ok(created)
}

fn same_volume(a: &Path, b: &Path) -> bool {
    match (a.to_string_lossy().chars().next(), b.to_string_lossy().chars().next()) {
        (Some(x), Some(y)) => x.eq_ignore_ascii_case(&y),
        _ => false,
    }
}

/// 移动到目标目录：同盘走重命名，跨盘走"复制成功后再删源"。
pub fn move_to(paths: &[String], target_dir: &str) -> Result<Vec<String>, String> {
    let dir = PathBuf::from(target_dir);
    if !dir.is_dir() {
        return Err("目标目录不存在".into());
    }
    let mut moved = Vec::new();
    for raw in paths {
        let source = path_of(raw)?;
        let name = source.file_name().ok_or("无法读取文件名")?;
        let target = dir.join(name);
        if target.exists() {
            return Err(format!("目标目录里已经有「{}」", name.to_string_lossy()));
        }
        if same_volume(&source, &target) {
            fs::rename(&source, &target).map_err(|e| format!("移动失败：{}", e))?;
        } else {
            if source.is_dir() {
                copy_dir(&source, &target)?;
                fs::remove_dir_all(&source).map_err(|e| format!("删除源目录失败：{}", e))?;
            } else {
                fs::copy(&source, &target).map_err(|e| format!("复制失败：{}", e))?;
                fs::remove_file(&source).map_err(|e| format!("删除源文件失败：{}", e))?;
            }
        }
        moved.push(target.to_string_lossy().to_string());
    }
    Ok(moved)
}

/// 密码哈希：加盐 SHA-256，格式 salt$hash。只存哈希，不存明文。
pub fn hash_password(password: &str) -> String {
    use sha2::{Digest, Sha256};
    let salt = format!(
        "{}{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let mut hasher = Sha256::new();
    hasher.update(salt.as_bytes());
    hasher.update(password.as_bytes());
    let hash = hasher.finalize();
    format!("${}${}", salt, hex(&hash))
}

pub fn verify_password(password: &str, stored: &str) -> bool {
    use sha2::{Digest, Sha256};
    let mut parts = stored.splitn(3, '$');
    let _ = parts.next();
    let (Some(salt), Some(expected)) = (parts.next(), parts.next()) else {
        return false;
    };
    let mut hasher = Sha256::new();
    hasher.update(salt.as_bytes());
    hasher.update(password.as_bytes());
    let hash = hasher.finalize();
    hex(&hash) == expected
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{:02x}", b));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_names() {
        assert!(validate_name("  ").is_err());
        assert!(validate_name("a/b").is_err());
        assert!(validate_name("..").is_err());
        assert_eq!(validate_name(" 报告.docx ").unwrap(), "报告.docx");
    }

    #[test]
    fn password_hash_roundtrip() {
        let stored = hash_password("123456");
        assert!(stored.contains('$'));
        assert!(!stored.contains("123456"));
        assert!(verify_password("123456", &stored));
        assert!(!verify_password("654321", &stored));
    }

    #[test]
    fn copy_and_move_keep_names() {
        let root = std::env::temp_dir().join(format!("mwdc_ops_{}", std::process::id()));
        let from = root.join("from");
        let to = root.join("to");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&from).unwrap();
        fs::create_dir_all(&to).unwrap();
        let file = from.join("a.txt");
        fs::write(&file, b"hello").unwrap();

        let copied = copy_to(&[file.to_string_lossy().to_string()], &to.to_string_lossy()).unwrap();
        assert_eq!(copied.len(), 1);
        assert!(file.exists(), "复制不能删除源文件");
        // 同名再复制必须被拒绝
        assert!(copy_to(&[file.to_string_lossy().to_string()], &to.to_string_lossy()).is_err());

        let renamed = rename(&file.to_string_lossy(), "b.txt").unwrap();
        assert!(Path::new(&renamed).exists());
        // 目标目录里已经有 a.txt，把 b.txt 移进去应当成功；再造一个同名文件让它冲突
        let moved = move_to(&[renamed.clone()], &to.to_string_lossy()).unwrap();
        assert_eq!(moved.len(), 1);
        assert!(!Path::new(&renamed).exists(), "移动后源文件不该还在");
        let _ = fs::remove_dir_all(&root);
    }
}
