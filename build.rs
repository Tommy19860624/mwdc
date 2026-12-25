//! 构建脚本：把 assets/app.ico 编进 exe 作为 1 号图标资源 + 版本信息。
//!
//! 为什么需要：gpui 注册窗口类时用 `LoadImageW(模块, PCWSTR(1))` 取图标，
//! exe 里没有图标资源就拿不到，任务栏 / Alt+Tab 只能显示系统默认的灰方块。
//! 只靠运行期 WM_SETICON 有时赶不上资源管理器建任务栏按钮的时机，所以资源是根治。
//!
//! 没有 rc.exe（未装 Windows SDK）时静默跳过，程序仍能编译，只是退回运行期设图标。

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=assets/app.ico");
    println!("cargo:rerun-if-changed=Cargo.toml");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // 交叉编译 / 非 MSVC 目标不需要 rc
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }

    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let res_path = out_dir.join("mwdc_app.res");

    let Some(rc) = find_rc() else {
        println!("cargo:warning=未找到 rc.exe，跳过 exe 图标资源（运行期仍会 WM_SETICON 兜底）");
        return;
    };

    // app.rc 是模板：里面的版本号占位值在编译期按 Cargo.toml 的 version 改写，
    // 这样升版本只改 Cargo.toml 一处，exe 属性的文件/产品版本不会再漏。
    let template = std::fs::read_to_string(manifest.join("app.rc")).unwrap_or_default();
    let gen_path = out_dir.join("mwdc_gen.rc");
    let pkg_version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let generated = patch_version(&template, &pkg_version);
    if std::fs::write(&gen_path, generated).is_err() {
        println!("cargo:warning=写入生成版 app.rc 失败，退回原始 app.rc");
    }
    let rc_file = if gen_path.is_file() { gen_path } else { manifest.join("app.rc") };

    let status = Command::new(&rc)
        .current_dir(&manifest)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_path)
        .arg(&rc_file)
        .status();


    match status {
        Ok(s) if s.success() => {
            println!("cargo:rustc-link-arg={}", res_path.display());
        }
        Ok(s) => println!("cargo:warning=rc.exe 退出码 {s}，跳过图标资源"),
        Err(e) => println!("cargo:warning=rc.exe 执行失败：{e}"),
    }
}

/// 把 app.rc 模板里的版本号改成当前包版本。
///
/// 模板里写的是 `FILEVERSION 4,0,0,0` / `"4.0.0.0"` 这类占位值，这里统一替换成
/// `a,b,c,0` 与 `"a.b.c.0"`（第四段固定 0，Windows 只用到前三段）。
fn patch_version(template: &str, version: &str) -> String {
    let mut nums: Vec<u32> = version
        .split('.')
        .map(|s| s.trim().parse::<u32>().unwrap_or(0))
        .collect();
    nums.resize(4, 0);
    let quad = format!("{},{},{},{}", nums[0], nums[1], nums[2], nums[3]);
    let dotted = format!("{}.{}.{}.{}", nums[0], nums[1], nums[2], nums[3]);

    let mut out = String::with_capacity(template.len() + 32);
    for line in template.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("FILEVERSION") {
            out.push_str(&format!("FILEVERSION {quad}\n"));
        } else if trimmed.starts_with("PRODUCTVERSION") {
            out.push_str(&format!("PRODUCTVERSION {quad}\n"));
        } else if trimmed.starts_with("VALUE \"FileVersion\"") {
            out.push_str(&format!("            VALUE \"FileVersion\", \"{dotted}\"\n"));
        } else if trimmed.starts_with("VALUE \"ProductVersion\"") {
            out.push_str(&format!("            VALUE \"ProductVersion\", \"{dotted}\"\n"));
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// 找 rc.exe：先 PATH，再 Windows Kits 各版本（取版本号最大的 x64）
fn find_rc() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path) {
            let candidate = dir.join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let kits = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(kits)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    versions.sort();
    versions.reverse();
    for v in versions {
        let candidate = v.join("x64").join("rc.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}
