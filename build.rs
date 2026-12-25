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

    let status = Command::new(&rc)
        .current_dir(&manifest)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_path)
        .arg("app.rc")
        .status();

    match status {
        Ok(s) if s.success() => {
            println!("cargo:rustc-link-arg={}", res_path.display());
        }
        Ok(s) => println!("cargo:warning=rc.exe 退出码 {s}，跳过图标资源"),
        Err(e) => println!("cargo:warning=rc.exe 执行失败：{e}"),
    }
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
