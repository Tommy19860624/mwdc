//! Windows 桌面集成：托盘、全局热键。
//!
//! Tauri 时这几件事由插件代劳，现在自己接：热键走 global-hotkey（见 hotkey.rs），
//! 托盘走 tray-icon（同一作者，winit 生态）。
//!
//! 托盘对象本身不是 Send 的（内部是 Rc<RefCell<..>>），必须固定在创建它的线程上；
//! 而 Windows 的托盘又要求该线程持续抽消息，所以这里单独开一个线程：
//! 建托盘 → 注册菜单回调 → 用 PeekMessage 抽消息，进程退出前一直活着。

use std::time::Duration;

pub mod hotkey;
pub mod icon;
pub mod single_instance;

use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

/// 托盘图标：用户设计的 MWDC logo（紫渐变文件夹 + 放大镜 + MWDC 字样）。
/// 位图由 icon::tray_rgba 从 assets/logo.png 解码，编译期打进 exe，不依赖外部文件。
fn build_icon() -> Icon {
    const SIZE: u32 = 32;
    if let Some(rgba) = icon::tray_rgba(SIZE) {
        if let Ok(icon) = Icon::from_rgba(rgba, SIZE, SIZE) {
            return icon;
        }
        eprintln!("[mwdc] 托盘图标位图不可用，回退到内置图形");
    }
    // 兜底：品牌紫底 + 白色横杠，保证托盘总有东西
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE as i32 {
        for x in 0..SIZE as i32 {
            let (cx, cy) = (SIZE as i32 / 2, SIZE as i32 / 2);
            if (y - cy).abs() <= 2 && (x - cx).abs() <= 8 {
                rgba.extend_from_slice(&[255, 255, 255, 255]);
            } else {
                rgba.extend_from_slice(&[0x5b, 0x21, 0xc7, 255]);
            }
        }
    }
    Icon::from_rgba(rgba, SIZE, SIZE).expect("tray icon")
}

/// 创建托盘：左键唤起主界面，右键菜单里能真正退出。
/// 失败只记日志，不阻断启动——界面本身还能用。
pub fn create_tray() {
    std::thread::spawn(|| {
        let show = MenuItem::new("打开主界面", true, None);
        let quit = MenuItem::new("退出 MWDC", true, None);
        let separator = PredefinedMenuItem::separator();
        let menu = Menu::new();
        if let Err(e) = menu.append_items(&[&show, &separator, &quit]) {
            eprintln!("[mwdc] 托盘菜单创建失败：{e}");
            return;
        }

        // 托盘对象必须留在这个线程里，不能进静态变量
        let tray = match TrayIconBuilder::new()
            .with_tooltip("MWDC - My Work Disk Control")
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_icon(build_icon())
            .build()
        {
            Ok(tray) => tray,
            Err(e) => {
                eprintln!("[mwdc] 托盘创建失败：{e}");
                return;
            }
        };

        let show_id = show.id().clone();
        let quit_id = quit.id().clone();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            if event.id == show_id {
                crate::bus::emit(crate::bus::Event::ShowMainWindow);
            } else if event.id == quit_id {
                crate::bus::emit(crate::bus::Event::Quit);
                // 兜底：界面线程若正卡在扫描/绘制里，事件要等下一个 tick 才被处理。
                // 1.5 秒还没退出就直接结束进程，保证“退出”点了就一定退。
                std::thread::spawn(|| {
                    std::thread::sleep(Duration::from_millis(1500));
                    std::process::exit(0);
                });
            }
        }));

        TrayIconEvent::set_event_handler(Some(|event: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window();
                crate::bus::emit(crate::bus::Event::ShowMainWindow);
            }
        }));

        // 抽消息：托盘与原生菜单都靠这条消息队列存活
        loop {
            pump_messages();
            std::thread::sleep(Duration::from_millis(30));
        }

        // tray 只为了不提前析构，走到这里说明循环退出
        #[allow(unreachable_code)]
        drop(tray);
    });
}

/// 抽空当前线程的 Windows 消息队列。
fn pump_messages() {
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
    };
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// 把主窗口叫回前台并显示（托盘点“打开主界面”、全局热键时用）。
pub fn show_main_window() {
    use windows::Win32::UI::WindowsAndMessaging::{
        IsIconic, IsWindowVisible, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
    };
    let hwnd = MAIN_HWND.load(std::sync::atomic::Ordering::SeqCst);
    if hwnd == 0 {
        return;
    }
    unsafe {
        let hwnd = windows::Win32::Foundation::HWND(hwnd as *mut core::ffi::c_void);
        if !IsWindowVisible(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        // 托盘隐藏与"最小化"是两种状态：隐藏用 SW_SHOW 够了，最小化必须 SW_RESTORE
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

/// 主窗口的原生句柄，托盘与热键靠它把窗口叫回来。
static MAIN_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// 拦 WM_CLOSE：点 × 只隐藏到托盘，不结束进程（与 Tauri 版行为一致）。
/// GPUI 没有 prevent-close 钩子，只能挂原生子类过程。
pub fn install_close_hook(window: &gpui::Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Shell::SetWindowSubclass;

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        eprintln!("[mwdc] 取窗口句柄失败");
        return;
    };
    let hwnd = match handle.as_raw() {
        RawWindowHandle::Win32(win) => win.hwnd.get(),
        _ => return,
    };
    MAIN_HWND.store(hwnd, std::sync::atomic::Ordering::SeqCst);
    // 任务栏 / Alt+Tab / 窗口左上角图标：gpui 没有 icon 配置项，这里用原生 WM_SETICON 补上
    icon::apply_to_window(hwnd);
    let ok = unsafe {
        SetWindowSubclass(HWND(hwnd as *mut core::ffi::c_void), Some(close_proc), 1, 0).as_bool()
    };
    eprintln!("[mwdc] 关窗钩子 hwnd={hwnd} installed={ok}");
}

unsafe extern "system" fn close_proc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
    _id: usize,
    _data: usize,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::Shell::DefSubclassProc;
    use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow, WM_CLOSE};

    if msg == WM_CLOSE {
        let _ = ShowWindow(hwnd, SW_HIDE);
        crate::bus::emit(crate::bus::Event::WindowHidden);
        return windows::Win32::Foundation::LRESULT(0);
    }
    DefSubclassProc(hwnd, msg, wparam, lparam)
}
