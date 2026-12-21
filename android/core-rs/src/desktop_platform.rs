//! Windows desktop platform hooks: Win32 keep-awake (`SetThreadExecutionState`) and offline OCR.

use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use crate::media::{hide_console_window, resolve_media_tool};
use crate::pdf_core::PdfOcrHook;
use crate::system::KeepAwakeHook;

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn SetThreadExecutionState(es_flags: u32) -> u32;
}

/// Returns a `KeepAwakeHook` preventing Windows display/system sleep during Projector/Movie Party.
pub fn windows_keep_awake_hook() -> KeepAwakeHook {
    Arc::new(|enabled: bool| {
        #[cfg(windows)]
        {
            const ES_CONTINUOUS: u32 = 0x8000_0000;
            const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;
            const ES_DISPLAY_REQUIRED: u32 = 0x0000_0002;
            let flags = if enabled {
                ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED
            } else {
                ES_CONTINUOUS
            };
            unsafe {
                SetThreadExecutionState(flags);
            }
        }
        #[cfg(not(windows))]
        let _ = enabled;
    })
}

/// Returns a `PdfOcrHook` using `tesseract` if present, else Windows WinRT OCR via `_win_ocr.ps1`.
pub fn windows_ocr_hook() -> PdfOcrHook {
    Arc::new(|image_path: &Path| -> Option<String> {
        if let Some(tess) = resolve_media_tool(None, "tesseract") {
            let mut cmd = Command::new(tess);
            hide_console_window(&mut cmd);
            if let Ok(out) = cmd
                .arg(image_path)
                .args(["stdout", "--psm", "6"])
                .output()
            {
                if out.status.success() {
                    let txt = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !txt.is_empty() {
                        return Some(txt);
                    }
                }
            }
        }

        #[cfg(windows)]
        {
            let mut candidates = Vec::new();
            if let Ok(exe) = std::env::current_exe() {
                if let Some(dir) = exe.parent() {
                    candidates.push(dir.join("backend/services/_win_ocr.ps1"));
                    candidates.push(dir.join("_win_ocr.ps1"));
                }
            }
            candidates.push(Path::new("backend/services/_win_ocr.ps1").to_path_buf());
            for script in candidates {
                if script.is_file() {
                    let mut cmd = Command::new("powershell");
                    hide_console_window(&mut cmd);
                    if let Ok(out) = cmd
                        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
                        .arg(&script)
                        .arg(image_path)
                        .output()
                    {
                        if out.status.success() {
                            let txt = String::from_utf8_lossy(&out.stdout).trim().to_string();
                            if !txt.is_empty() {
                                return Some(txt);
                            }
                        }
                    }
                    break;
                }
            }
        }
        None
    })
}
