//! 单实例守卫。
//!
//! 双击两次 exe 会各起一个进程，两个进程共用同一个 SQLite 索引库，
//! 后果是托盘出现两个图标、扫描互相抢锁、界面状态各算一套。
//! 这里用命名互斥体把第二个进程挡在启动之前，并让第二个进程把已有实例的窗口叫回前台。
//!
//! 命名规则带 Local\ 前缀，作用域限于当前登录会话——多用户同时登录各开一个互不干扰。
//!
//! 唤出链路走"命名事件"而不是"第二进程自己 ShowWindow"：第一个进程里有一个后台线程
//! 在等这个事件，收到就调用与托盘左键完全相同的那条 `shell::show_main_window()`。
//! 这样做的原因是窗口被 × 隐藏到托盘后，GPUI 侧自认仍是隐藏态，外部进程直接
//! ShowWindow 只能把原生窗口显示出来、界面却不刷新；已有进程自己走一遍才是对的。
//! 事件拿不到时（例如在跑的是旧版本）再退回窗口枚举兜底。

use std::sync::OnceLock;

use windows::core::{PCWSTR, HSTRING};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, WAIT_OBJECT_0,
};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, OpenEventW, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextW, IsWindowVisible, SetForegroundWindow, ShowWindow, SwitchToThisWindow,
    SW_RESTORE, SW_SHOW,
};

/// 互斥体句柄。进程活着就一直持有，退出时由系统回收，不需要手动释放。
static MUTEX: OnceLock<isize> = OnceLock::new();

/// 互斥体名字：固定串，改了等于换了一个互斥体，旧版进程不会被拦。
const MUTEX_NAME: &str = "Local\\MWDC-SingleInstance-MyWorkDiskControl";

/// 唤出事件名：第二个进程 SetEvent，第一个进程的监听线程被唤醒。
const ACTIVATE_EVENT: &str = "Local\\MWDC-Activate-MyWorkDiskControl";

/// 主窗口标题前缀，用来在已有进程里认出主窗口
const WINDOW_TITLE: &str = "MWDC";

/// 尝试成为唯一实例。
///
/// 返回 true 表示本进程是第一个，可以继续启动；
/// 返回 false 表示已有实例在跑，本进程已尝试唤醒它，应当直接退出。
pub fn acquire() -> bool {
    unsafe {
        let name = HSTRING::from(MUTEX_NAME);
        let handle = match CreateMutexW(None, false, PCWSTR(name.as_ptr())) {
            Ok(h) => h,
            // 拿不到互斥体（权限异常等）时放行，宁可能多开也不要开不起来
            Err(_) => return true,
        };
        let _ = MUTEX.set(handle.0 as isize);

        // CreateMutexW 在"名字已存在"时不报错，只把 last error 置成 ERROR_ALREADY_EXISTS
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // 首选：让已有进程自己走一遍"显示并置前"（和托盘左键同一条链路）
            if !signal_existing() {
                // 兜底：事件不在了（旧版本进程），直接找窗口显示
                activate_existing();
            }
            // 句柄是本次打开拿到的引用，用完要关；互斥体本身仍归第一个进程持有
            let _ = CloseHandle(handle);
            return false;
        }
        true
    }
}

/// 第一个实例在启动流程里调用一次：后台线程守着唤出事件。
///
/// 事件是自动重置型（auto-reset），被等待取走一次就恢复未置位状态，可以直接循环等。
pub fn spawn_activation_listener() {
    std::thread::spawn(|| unsafe {
        let name = HSTRING::from(ACTIVATE_EVENT);
        let handle = match CreateEventW(None, false, false, PCWSTR(name.as_ptr())) {
            Ok(h) => h,
            Err(e) => {
                eprintln!("[mwdc] 唤出事件创建失败：{e}，第二个实例将退回窗口枚举");
                return;
            }
        };
        loop {
            // u32::MAX 即 INFINITE
            if WaitForSingleObject(handle, u32::MAX) != WAIT_OBJECT_0 {
                eprintln!("[mwdc] 唤出事件等待异常，监听线程退出");
                break;
            }
            // 与托盘左键完全一致：先原生显示置前，再通知界面侧补一次
            crate::shell::show_main_window();
            crate::bus::emit(crate::bus::Event::ShowMainWindow);
        }
    });
}

/// 打开并置位唤出事件。返回 false 表示事件不存在（对端不是本版本或已退出）。
fn signal_existing() -> bool {
    unsafe {
        let name = HSTRING::from(ACTIVATE_EVENT);
        match OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(name.as_ptr())) {
            Ok(handle) => {
                let ok = SetEvent(handle).is_ok();
                let _ = CloseHandle(handle);
                ok
            }
            Err(_) => false,
        }
    }
}

/// 兜底路径：枚举顶层窗口，按标题认出主窗口并显示置前。
///
/// 不能按"可见"过滤——点 × 之后窗口是 SW_HIDE 状态，按可见过滤就一个也找不到，
/// 第二个进程于是什么都不做，用户看到的就是"双击 exe 没反应"。
fn activate_existing() {
    unsafe {
        let mut found: HWND = HWND::default();
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut found as *mut HWND as isize));
        if found.0.is_null() {
            return;
        }
        if !IsWindowVisible(found).as_bool() {
            let _ = ShowWindow(found, SW_SHOW);
        }
        let _ = ShowWindow(found, SW_RESTORE);
        let _ = SetForegroundWindow(found);
        SwitchToThisWindow(found, false);
    }
}

/// 遍历顶层窗口，找到标题以 MWDC 开头的那个（含隐藏窗口）
unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
    let mut buf = [0u16; 256];
    let len = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if len <= 0 {
        return true.into();
    }
    let title = String::from_utf16_lossy(&buf[..len as usize]);
    if title.starts_with(WINDOW_TITLE) {
        let slot = lparam.0 as *mut HWND;
        unsafe { *slot = hwnd };
        return false.into(); // 找到即停止枚举
    }
    true.into()
}
