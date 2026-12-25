//! 全局快速搜索热键（设计文档 3.7）。
//!
//! Tauri 时用 tauri-plugin-global-shortcut，负责“注册 + 把按下事件送回 app”。
//! 转向 GPUI 后换成 global-hotkey：注册落在 win32 RegisterHotKey 上，
//! 按下事件通过 crate 自己的接收器拿到，再投进事件总线，由界面决定唤出浮层。
//!
//! GlobalHotKeyManager 内部握着 win32 句柄，不是 Send：所以它只在专属线程里创建，
//! 外部一律发命令给它，同步操作再等一个回执。

use std::str::FromStr;
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, OnceLock};

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

enum Cmd {
    Register(HotKey, Sender<Result<(), String>>),
    Unregister(HotKey),
}

fn channel() -> &'static Mutex<Option<Sender<Cmd>>> {
    static SLOT: OnceLock<Mutex<Option<Sender<Cmd>>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

/// 起管理器线程（只起一次），返回发送端。
fn sender() -> Result<Sender<Cmd>, String> {
    let mut guard = channel().lock().map_err(|e| e.to_string())?;
    if let Some(tx) = guard.as_ref() {
        return Ok(tx.clone());
    }
    let (tx, rx) = mpsc::channel::<Cmd>();
    let ready = tx.clone();
    let (boot_tx, boot_rx) = mpsc::channel::<Result<(), String>>();
    std::thread::spawn(move || {
        let manager = match GlobalHotKeyManager::new() {
            Ok(manager) => {
                let _ = boot_tx.send(Ok(()));
                manager
            }
            Err(e) => {
                let _ = boot_tx.send(Err(e.to_string()));
                return;
            }
        };
        // 注册落在 win32 的 RegisterHotKey 上，WM_HOTKEY 只会送到建窗口这个线程的消息队列，
        // 所以这里必须一边等命令一边抽消息，否则热键永远不触发。
        loop {
            pump_messages();
            match rx.recv_timeout(std::time::Duration::from_millis(30)) {
                Ok(Cmd::Register(hotkey, reply)) => {
                    let _ = reply.send(manager.register(hotkey).map_err(|e| e.to_string()));
                }
                Ok(Cmd::Unregister(hotkey)) => {
                    let _ = manager.unregister(hotkey);
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    });
    // 等管理器建好，免得第一次注册因为线程还没起来而失败
    boot_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .map_err(|_| "全局热键初始化超时".to_string())??;
    let _ = ready;
    *guard = Some(tx.clone());
    Ok(tx)
}

/// 抽空当前线程的 Windows 消息队列（热键窗口靠它收 WM_HOTKEY）。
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

pub fn register(hotkey: HotKey) -> Result<(), String> {
    let tx = sender()?;
    let (reply_tx, reply_rx) = mpsc::channel();
    tx.send(Cmd::Register(hotkey, reply_tx))
        .map_err(|_| "热键管理器已退出".to_string())?;
    reply_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .map_err(|_| "热键注册超时".to_string())?
}

pub fn unregister(hotkey: HotKey) -> Result<(), String> {
    let tx = sender()?;
    tx.send(Cmd::Unregister(hotkey))
        .map_err(|_| "热键管理器已退出".to_string())
}

/// 监听热键事件：按一次就往总线里塞一次“打开快速搜索”。
/// 注册失败不影响启动，界面里还能手动换键（与 Tauri 版口径一致）。
pub fn start_listener() {
    std::thread::spawn(|| {
        let receiver = GlobalHotKeyEvent::receiver();
        while let Ok(event) = receiver.recv() {
            if event.state == HotKeyState::Pressed {
                crate::bus::emit(crate::bus::Event::OpenQuickSearch);
            }
        }
    });
}

/// 把 "Ctrl+F1"、"Ctrl+Shift+Space" 这类用户写法解析成 HotKey。
pub fn parse(text: &str) -> Result<HotKey, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("快捷键不能为空".to_string());
    }
    let mut modifiers = Modifiers::empty();
    let mut code: Option<Code> = None;
    for raw in text.split('+') {
        let token = raw.trim();
        if token.is_empty() {
            continue;
        }
        match token.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => modifiers |= Modifiers::CONTROL,
            "shift" => modifiers |= Modifiers::SHIFT,
            "alt" => modifiers |= Modifiers::ALT,
            "win" | "super" | "cmd" | "meta" => modifiers |= Modifiers::SUPER,
            _ => {
                code = Some(parse_code(token)?);
            }
        }
    }
    let code = code.ok_or("组合键缺少主键，示例：Ctrl+F1")?;
    Ok(HotKey::new(Some(modifiers), code))
}

fn parse_code(token: &str) -> Result<Code, String> {
    let lower = token.to_ascii_lowercase();
    let name = match lower.as_str() {
        "space" => "Space".to_string(),
        "enter" | "return" => "Enter".to_string(),
        "tab" => "Tab".to_string(),
        "esc" | "escape" => "Escape".to_string(),
        "home" => "Home".to_string(),
        "end" => "End".to_string(),
        "insert" => "Insert".to_string(),
        "delete" | "del" => "Delete".to_string(),
        "up" => "ArrowUp".to_string(),
        "down" => "ArrowDown".to_string(),
        "left" => "ArrowLeft".to_string(),
        "right" => "ArrowRight".to_string(),
        other => {
            if other.len() == 1 {
                let ch = other.chars().next().unwrap();
                if ch.is_ascii_alphabetic() {
                    format!("Key{}", ch.to_ascii_uppercase())
                } else if ch.is_ascii_digit() {
                    format!("Digit{}", ch)
                } else {
                    return Err("组合键格式不正确，示例：Ctrl+F1".to_string());
                }
            } else {
                // F1..F24 之类，首字母大写其余保持
                let mut chars = token.chars();
                let first = chars.next().unwrap().to_ascii_uppercase();
                format!("{}{}", first, chars.as_str())
            }
        }
    };
    Code::from_str(&name).map_err(|_| "组合键格式不正确，示例：Ctrl+F1".to_string())
}

/// 从配置里读出当前热键文本，注册成功才记进状态；失败按候选顺序降级。
pub fn restore(state: &crate::state::AppState) {
    const CANDIDATES: [&str; 3] = ["Ctrl+F1", "Ctrl+Shift+Space", "Ctrl+Alt+F"];
    let saved = crate::config::load_app_config(&state.paths)
        .get("quickSearchHotkey")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| CANDIDATES[0].to_string());
    let mut list: Vec<String> = vec![saved];
    for item in CANDIDATES {
        if !list.iter().any(|c| c == item) {
            list.push(item.to_string());
        }
    }
    for text in list {
        let Ok(hotkey) = parse(&text) else {
            continue;
        };
        match register(hotkey) {
            Ok(()) => {
                eprintln!("[mwdc] 快速搜索热键：{text}");
                if let Ok(mut guard) = state.hotkey.lock() {
                    *guard = Some(hotkey);
                }
                break;
            }
            Err(e) => eprintln!("[mwdc] 热键 {text} 注册失败：{e}"),
        }
    }
}
