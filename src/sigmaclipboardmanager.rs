//! SigmaClipboardManager - Clipboard Management System
//!
//! Provides comprehensive clipboard management SigmaOS-native component
//! Supports clipboard history, format support, and item management.

extern crate alloc;

use alloc::{
    string::{String, ToString},
    vec::Vec,
};

/// Clipboard item format
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardFormat {
    Text,
    Image,
    HTML,
    RTF,
    Unknown,
}

/// Clipboard item
#[derive(Debug, Clone)]
pub struct ClipboardItem {
    pub id: String,
    pub format: ClipboardFormat,
    pub content: String,
    pub size: u64,
    pub timestamp: u64,
}

impl ClipboardItem {
    pub fn new(id: String, format: ClipboardFormat, content: String) -> Self {
        let size = content.len() as u64;
        Self {
            id,
            format,
            content,
            size,
            timestamp: 0,
        }
    }

    pub fn with_timestamp(mut self, timestamp: u64) -> Self {
        self.timestamp = timestamp;
        self
    }
}

/// Clipboard manager
pub struct SigmaClipboardManager {
    items: Vec<ClipboardItem>,
    current_item: Option<String>,
    max_history: usize,
    next_item_id: u64,
}

impl SigmaClipboardManager {
    pub fn new(max_history: usize) -> Self {
        Self {
            items: Vec::new(),
            current_item: None,
            max_history,
            next_item_id: 1,
        }
    }

    pub fn add_item(&mut self, format: ClipboardFormat, content: String) -> String {
        let id = format!("clipboard-{}", self.next_item_id);
        self.next_item_id += 1;
        let item = ClipboardItem::new(id.clone(), format, content);

        if self.items.len() >= self.max_history {
            self.items.remove(0);
        }

        self.items.push(item);
        self.current_item = Some(id.clone());
        id
    }

    pub fn get_item(&self, id: &str) -> Option<&ClipboardItem> {
        self.items.iter().find(|i| i.id == id)
    }

    pub fn get_current_item(&self) -> Option<&ClipboardItem> {
        self.current_item.as_ref().and_then(|id| self.get_item(id))
    }

    pub fn list_items(&self) -> Vec<&ClipboardItem> {
        self.items.iter().collect()
    }

    pub fn list_items_by_format(&self, format: ClipboardFormat) -> Vec<&ClipboardItem> {
        self.items.iter().filter(|i| i.format == format).collect()
    }

    pub fn set_current_item(&mut self, id: &str) -> bool {
        if let Some(item) = self.get_item(id) {
            // Selecting an item also copies it to the system clipboard.
            if write_system_clipboard(&item.content).is_err() {
                return false;
            }
            self.current_item = Some(id.to_string());
            true
        } else {
            false
        }
    }

    /// Read the system clipboard and store it as a new history item.
    /// Returns the new item ID, or an error when no clipboard backend
    /// is available or the clipboard is empty/unreadable.
    pub fn sync_from_system(&mut self) -> Result<String, String> {
        let text = read_system_clipboard()?;
        if text.is_empty() {
            return Err("system clipboard is empty".to_string());
        }
        Ok(self.add_item(ClipboardFormat::Text, text))
    }

    /// Copy a history item to the system clipboard without changing
    /// the current selection.
    pub fn copy_item_to_system(&self, id: &str) -> Result<(), String> {
        let item = self
            .get_item(id)
            .ok_or_else(|| format!("clipboard item '{id}' not found"))?;
        write_system_clipboard(&item.content)
    }

    pub fn clear_history(&mut self) {
        self.items.clear();
        self.current_item = None;
    }

    pub fn item_count(&self) -> usize {
        self.items.len()
    }

    pub fn total_size(&self) -> u64 {
        self.items.iter().map(|i| i.size).sum()
    }
}

impl Default for SigmaClipboardManager {
    fn default() -> Self {
        Self::new(50)
    }
}

/// Detect the available clipboard backend: wl-clipboard (Wayland),
/// then xclip/xsel (X11).
fn clipboard_backend() -> Option<(&'static str, &'static str)> {
    for (paste, copy) in [
        ("wl-paste", "wl-copy"),
        ("xclip", "xclip"),
        ("xsel", "xsel"),
    ] {
        if command_exists(paste) && command_exists(copy) {
            return Some((paste, copy));
        }
    }
    None
}

fn command_exists(cmd: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(cmd).is_file()))
}

fn run_clip(cmd: &str, args: &[&str], input: Option<&str>) -> Result<String, String> {
    let mut c = std::process::Command::new(cmd);
    c.args(args)
        .stdin(if input.is_some() {
            std::process::Stdio::piped()
        } else {
            std::process::Stdio::null()
        })
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let mut child = c.spawn().map_err(|e| format!("spawn {cmd}: {e}"))?;
    if let Some(data) = input {
        use std::io::Write;
        child
            .stdin
            .as_mut()
            .ok_or("stdin unavailable")?
            .write_all(data.as_bytes())
            .map_err(|e| format!("write {cmd}: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("wait {cmd}: {e}"))?;
    if !out.status.success() {
        return Err(format!("{cmd} exited {}", out.status));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Read text from the system clipboard.
pub fn read_system_clipboard() -> Result<String, String> {
    let backend = clipboard_backend().ok_or("no clipboard backend found")?;
    match backend.0 {
        "wl-paste" => run_clip("wl-paste", &["--no-newline"], None),
        "xclip" => run_clip("xclip", &["-o", "-selection", "clipboard"], None),
        "xsel" => run_clip("xsel", &["--clipboard", "--output"], None),
        _ => unreachable!(),
    }
}

/// Write text to the system clipboard.
///
/// Clipboard daemons (wl-copy, xclip, xsel) stay resident to serve
/// the selection, so this spawns the writer, feeds it the payload,
/// closes stdin, and returns — the child keeps running detached.
pub fn write_system_clipboard(text: &str) -> Result<(), String> {
    let backend = clipboard_backend().ok_or("no clipboard backend found")?;
    let (cmd, args): (&str, &[&str]) = match backend.1 {
        "wl-copy" => ("wl-copy", &[]),
        "xclip" => ("xclip", &["-i", "-selection", "clipboard"]),
        "xsel" => ("xsel", &["--clipboard", "--input"]),
        _ => unreachable!(),
    };
    let mut child = std::process::Command::new(cmd)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("spawn {cmd}: {e}"))?;
    {
        use std::io::Write;
        child
            .stdin
            .as_mut()
            .ok_or("stdin unavailable")?
            .write_all(text.as_bytes())
            .map_err(|e| format!("write {cmd}: {e}"))?;
    } // stdin closed here; the daemon now owns the selection

    // Clipboard daemons stay resident; give short-lived writers
    // (stubs, xsel --clear variants) a brief window to report errors.
    for _ in 0..20 {
        match child.try_wait() {
            Ok(Some(status)) => {
                return if status.success() {
                    Ok(())
                } else {
                    Err(format!("{cmd} exited {status}"))
                };
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(10)),
            Err(e) => return Err(format!("wait {cmd}: {e}")),
        }
    }
    Ok(())
}

static SIGMACLIPBOARDMANAGER_INSTANCE: std::sync::OnceLock<
    std::sync::Mutex<SigmaClipboardManager>,
> = std::sync::OnceLock::new();

pub fn init_sigmaclipboardmanager(max_history: usize) {
    let _ = SIGMACLIPBOARDMANAGER_INSTANCE.set(std::sync::Mutex::new(SigmaClipboardManager::new(
        max_history,
    )));
}

pub fn get_sigmaclipboardmanager() -> std::sync::MutexGuard<'static, SigmaClipboardManager> {
    SIGMACLIPBOARDMANAGER_INSTANCE
        .get()
        .expect("SigmaClipboardManager not initialized")
        .lock()
        .expect("SigmaClipboardManager mutex poisoned")
}

pub fn get_sigmaclipboardmanager_mut() -> std::sync::MutexGuard<'static, SigmaClipboardManager> {
    get_sigmaclipboardmanager()
}

pub fn add_item(format: ClipboardFormat, content: String) -> String {
    get_sigmaclipboardmanager_mut().add_item(format, content)
}

#[cfg(test)]
mod tests {
    /// Clipboard tests share the stub backend; serialize them.
    static CLIP_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Install fake wl-paste/wl-copy on PATH for hermetic tests.
    /// wl-paste prints CLIP_TEXT; wl-copy stores stdin to CLIP_OUT.
    fn stub_clipboard() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let dir = std::env::temp_dir().join(format!("fakeclip-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let out = dir.join("clip-out");
            std::fs::write(dir.join("wl-paste"), "#!/bin/sh\nprintf 'clip text'\n").unwrap();
            std::fs::write(
                dir.join("wl-copy"),
                format!("#!/bin/sh\ncat > {}\n", out.display()),
            )
            .unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                for f in ["wl-paste", "wl-copy"] {
                    std::fs::set_permissions(dir.join(f), std::fs::Permissions::from_mode(0o755))
                        .unwrap();
                }
            }
            let mut paths = vec![dir];
            if let Some(old) = std::env::var_os("PATH") {
                paths.extend(std::env::split_paths(&old));
            }
            std::env::set_var("PATH", std::env::join_paths(paths).unwrap());
            std::env::set_var("CLIP_OUT", &out);
        });
    }

    use super::*;

    #[test]
    fn test_clipboard_item_creation() {
        let item = ClipboardItem::new(
            "clipboard-1".to_string(),
            ClipboardFormat::Text,
            "Hello, World!".to_string(),
        );
        assert_eq!(item.id, "clipboard-1");
        assert_eq!(item.format, ClipboardFormat::Text);
        assert_eq!(item.content, "Hello, World!");
    }

    #[test]
    fn test_clipboard_item_with_timestamp() {
        let item = ClipboardItem::new(
            "clipboard-1".to_string(),
            ClipboardFormat::Text,
            "Hello".to_string(),
        )
        .with_timestamp(1234567890);
        assert_eq!(item.timestamp, 1234567890);
    }

    #[test]
    fn test_clipboard_manager() {
        let manager = SigmaClipboardManager::new(10);
        assert_eq!(manager.item_count(), 0);
    }

    #[test]
    fn test_add_item() {
        let mut manager = SigmaClipboardManager::new(10);
        let id = manager.add_item(ClipboardFormat::Text, "Hello, World!".to_string());
        assert_eq!(id, "clipboard-1");
        assert_eq!(manager.item_count(), 1);
    }

    #[test]
    fn test_get_current_item() {
        let mut manager = SigmaClipboardManager::new(10);
        manager.add_item(ClipboardFormat::Text, "Hello".to_string());

        let current = manager.get_current_item();
        assert!(current.is_some());
        assert_eq!(current.unwrap().content, "Hello");
    }

    #[test]
    fn test_list_items_by_format() {
        let mut manager = SigmaClipboardManager::new(10);
        manager.add_item(ClipboardFormat::Text, "Hello".to_string());
        manager.add_item(ClipboardFormat::Image, "image_data".to_string());
        manager.add_item(ClipboardFormat::Text, "World".to_string());

        let text_items = manager.list_items_by_format(ClipboardFormat::Text);
        assert_eq!(text_items.len(), 2);
    }

    #[test]
    fn test_clear_history() {
        let mut manager = SigmaClipboardManager::new(10);
        manager.add_item(ClipboardFormat::Text, "Hello".to_string());
        manager.add_item(ClipboardFormat::Text, "World".to_string());

        manager.clear_history();
        assert_eq!(manager.item_count(), 0);
    }

    #[test]
    fn test_history_limit() {
        let mut manager = SigmaClipboardManager::new(2);
        manager.add_item(ClipboardFormat::Text, "Item 1".to_string());
        manager.add_item(ClipboardFormat::Text, "Item 2".to_string());
        manager.add_item(ClipboardFormat::Text, "Item 3".to_string());

        assert_eq!(manager.item_count(), 2);
    }

    #[test]
    fn test_global_instance() {
        init_sigmaclipboardmanager(10);
        // Tests share the global instance; assert relative changes.
        let before = get_sigmaclipboardmanager().item_count();
        {
            let mut manager_mut = get_sigmaclipboardmanager_mut();
            manager_mut.add_item(ClipboardFormat::Text, "Hello".to_string());
        }
        assert_eq!(get_sigmaclipboardmanager().item_count(), before + 1);
    }

    #[test]
    fn test_add_item_convenience() {
        init_sigmaclipboardmanager(10);
        let id = add_item(ClipboardFormat::Text, "Hello".to_string());
        assert!(id.starts_with("clipboard-"));

        let manager = get_sigmaclipboardmanager();
        assert!(manager.get_item(&id).is_some());
    }

    #[test]
    fn test_system_clipboard_roundtrip() {
        let _g = CLIP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        stub_clipboard();
        // write then read back via the fake backend
        write_system_clipboard("hello sigma").unwrap();
        // wl-copy stub wrote to CLIP_OUT
        let written = std::fs::read_to_string(std::env::var("CLIP_OUT").unwrap()).unwrap();
        assert_eq!(written, "hello sigma");
        // read path uses wl-paste stub
        assert_eq!(read_system_clipboard().unwrap(), "clip text");
    }

    #[test]
    fn test_sync_and_copy_item() {
        let _g = CLIP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        stub_clipboard();
        let mut mgr = SigmaClipboardManager::new(10);
        let id = mgr.sync_from_system().unwrap();
        assert_eq!(mgr.item_count(), 1);
        // copy_item_to_system writes through the backend
        mgr.copy_item_to_system(&id).unwrap();
        let written = std::fs::read_to_string(std::env::var("CLIP_OUT").unwrap()).unwrap();
        assert_eq!(written, "clip text");
        // set_current_item also writes to system clipboard
        assert!(mgr.set_current_item(&id));
    }
}
