//! PDF 正文抽取与图片文字识别（4.0.5）
//!
//! 全部走 Windows 自带能力：`Windows.Data.Pdf` 把 PDF 每一页渲染成位图，
//! `Windows.Media.Ocr` 做文字识别。离线、零第三方 crate，电子版 PDF 和
//! 扫描版 PDF（以及直接拖进来的截图）走的是同一条路——都是"图 → 字"。
//!
//! 代价是慢：一页 OCR 大约 0.3–2 秒。所以页数有上限，抽够字数就停。

#![cfg(windows)]

use windows::core::HSTRING;
use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Graphics::Imaging::SoftwareBitmap;
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::InMemoryRandomAccessStream;
use windows::Storage::{FileAccessMode, StorageFile};

/// 单个 PDF 最多识别多少页
pub const MAX_PDF_PAGES: u32 = 20;
/// 渲染宽度：大一点 OCR 更准，1400 是清晰度和速度的折中
const RENDER_WIDTH: u32 = 1400;

/// 极简同步等待：WinRT 的 IAsyncOperation 只实现了 IntoFuture，
/// 这里自己 park/unpark 地把它跑完，省一个 futures 依赖
fn block_on<F: std::future::IntoFuture>(fut: F) -> F::Output {
    use std::future::Future;
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake, Waker};

    struct ThreadWaker(std::thread::Thread);
    impl Wake for ThreadWaker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
        fn wake_by_ref(self: &Arc<Self>) {
            self.0.unpark();
        }
    }

    let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
    let mut ctx = Context::from_waker(&waker);
    let mut fut = Box::pin(fut.into_future());
    loop {
        match fut.as_mut().poll(&mut ctx) {
            Poll::Ready(v) => return v,
            Poll::Pending => std::thread::park(),
        }
    }
}

fn com_init() {
    // 抽取都跑在后台线程；重复初始化是幂等的，失败也不致命（已有其它套间就沿用）
    unsafe {
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

/// 建一个 OCR 引擎：优先简体中文，装不了再跟随系统语言
fn ocr_engine() -> Option<OcrEngine> {
    unsafe {
        if let Ok(lang) = windows::Globalization::Language::CreateLanguage(&HSTRING::from("zh-Hans")) {
            if let Ok(true) = OcrEngine::IsLanguageSupported(&lang) {
                if let Ok(engine) = OcrEngine::TryCreateFromLanguage(&lang) {
                    return Some(engine);
                }
            }
        }
        OcrEngine::TryCreateFromUserProfileLanguages().ok()
    }
}

fn recognize(engine: &OcrEngine, bitmap: &SoftwareBitmap) -> Option<String> {
    unsafe {
        let result = engine.RecognizeAsync(bitmap).ok().map(block_on).and_then(|r| r.ok())?;
        let lines = result.Lines().ok()?;
        let count = lines.Size().ok()?;
        let mut out = String::new();
        for i in 0..count {
            if let Ok(line) = lines.GetAt(i) {
                if let Ok(text) = line.Text() {
                    let s = text.to_string();
                    if !s.trim().is_empty() {
                        out.push_str(s.trim());
                        out.push('\n');
                    }
                }
            }
        }
        Some(out)
    }
}

/// PDF：逐页渲染 + 识别，页与页之间用空行分开
pub fn extract_pdf(path: &str, max_chars: usize) -> Option<String> {
    com_init();
    unsafe {
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path))
            .ok()
            .map(block_on)
            .and_then(|r| r.ok())?;
        let doc = PdfDocument::LoadFromFileAsync(&file).ok().map(block_on).and_then(|r| r.ok())?;
        let engine = ocr_engine()?;
        let pages = doc.PageCount().ok()?.min(MAX_PDF_PAGES);
        let mut out = String::new();
        for i in 0..pages {
            if out.chars().count() >= max_chars {
                break;
            }
            let Ok(page) = doc.GetPage(i) else { continue };
            let Ok(stream) = InMemoryRandomAccessStream::new() else {
                continue;
            };
            let rendered = match PdfPageRenderOptions::new() {
                Ok(opts) => {
                    let _ = opts.SetDestinationWidth(RENDER_WIDTH);
                    page.RenderWithOptionsToStreamAsync(&stream, &opts)
                }
                Err(_) => page.RenderToStreamAsync(&stream),
            };
            let Ok(rendered) = rendered else { continue };
            if block_on(rendered).is_err() {
                continue;
            }
            let _ = stream.Seek(0);
            let decoder = match windows::Graphics::Imaging::BitmapDecoder::CreateAsync(&stream) {
                Ok(op) => match block_on(op) {
                    Ok(d) => d,
                    Err(_) => continue,
                },
                Err(_) => continue,
            };
            let bitmap = match decoder.GetSoftwareBitmapAsync() {
                Ok(op) => match block_on(op) {
                    Ok(b) => b,
                    Err(_) => continue,
                },
                Err(_) => continue,
            };
            if let Some(text) = recognize(&engine, &bitmap) {
                out.push_str(&text);
                out.push('\n');
            }
        }
        Some(out)
    }
}

/// 图片：直接解码 + 识别（截图、扫描件、微信收到的图片都走这里）
pub fn extract_image(path: &str) -> Option<String> {
    com_init();
    unsafe {
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path))
            .ok()
            .map(block_on)
            .and_then(|r| r.ok())?;
        let stream = file.OpenAsync(FileAccessMode::Read).ok().map(block_on).and_then(|r| r.ok())?;
        let decoder = windows::Graphics::Imaging::BitmapDecoder::CreateAsync(&stream)
            .ok()
            .map(block_on)
            .and_then(|r| r.ok())?;
        let bitmap = decoder.GetSoftwareBitmapAsync().ok().map(block_on).and_then(|r| r.ok())?;
        let engine = ocr_engine()?;
        recognize(&engine, &bitmap)
    }
}

/// 本机是否具备 OCR 能力（设置页与设计文档都要这个结论）
pub fn ocr_available() -> bool {
    com_init();
    ocr_engine().is_some()
}
