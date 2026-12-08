#![forbid(unsafe_code)]
// SPDX-License-Identifier: GPL-3.0-or-later
//! SigmaOS-clipboard-manager: system clipboard access and history.
//!
//! Real implementation over the platform clipboard tools:
//! Wayland (`wl-paste`/`wl-copy`) or X11 (`xclip`/`xsel`), selected by
//! `WAYLAND_DISPLAY`/`DISPLAY` and binary availability. Every binary is
//! overridable via env (`SIGMAOS_WL_PASTE`, `SIGMAOS_WL_COPY`,
//! `SIGMAOS_XCLIP`, `SIGMAOS_XSEL`). Clipboard writes spawn the helper
//! detached — `wl-copy`/`xclip` must stay alive to serve the selection,
//! so we never `wait()` on them.
//!
//! `History` keeps a bounded, deduplicated record of clipboard texts,
//! persisted under the XDG state dir.

/// Clipboard item/format model (alloc-only, no I/O).
pub mod sigmaclipboardmanager;

use std::collections::VecDeque;
use std::fmt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[derive(Debug)]
pub enum ClipboardError {
    NoBackend,
    BackendFailed { tool: &'static str, stderr: String },
    Io(std::io::Error),
    EmptyHistory,
}

impl fmt::Display for ClipboardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoBackend => write!(
                f,
                "no clipboard backend found (need wl-paste/wl-copy or xclip/xsel)"
            ),
            Self::BackendFailed { tool, stderr } => {
                write!(f, "{tool} failed: {}", stderr.trim())
            }
            Self::Io(e) => write!(f, "io error: {e}"),
            Self::EmptyHistory => write!(f, "clipboard history is empty"),
        }
    }
}

impl std::error::Error for ClipboardError {}

impl From<std::io::Error> for ClipboardError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// Which clipboard stack to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendKind {
    Wayland,
    X11,
}

/// Resolved clipboard backend with concrete binary paths.
#[derive(Debug, Clone)]
pub struct Backend {
    pub kind: BackendKind,
    /// Read clipboard to stdout (`wl-paste -n` or `xclip -o -selection clipboard`).
    pub paste: PathBuf,
    /// Write stdin to clipboard, detached (`wl-copy` or `xclip -i -selection clipboard`).
    pub copy: PathBuf,
    /// Extra args for the copy command.
    copy_args: Vec<String>,
    /// Extra args for the paste command.
    paste_args: Vec<String>,
}

fn which(env: &str, name: &str) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(env) {
        return Some(PathBuf::from(p));
    }
    // PATH lookup without extra deps.
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let cand = dir.join(name);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

fn usable(p: &std::path::Path) -> bool {
    p.is_file() || std::env::var_os("SIGMAOS_FORCE_BACKEND").is_some()
}

/// Detect a usable backend: Wayland first (matches compositor session),
/// then X11. Env overrides win regardless of session type.
impl Backend {
    pub fn detect() -> Result<Self, ClipboardError> {
        let wl_paste = std::env::var_os("SIGMAOS_WL_PASTE").map(PathBuf::from);
        let wl_copy = std::env::var_os("SIGMAOS_WL_COPY").map(PathBuf::from);
        let xclip = std::env::var_os("SIGMAOS_XCLIP").map(PathBuf::from);
        let xsel = std::env::var_os("SIGMAOS_XSEL").map(PathBuf::from);

        let wayland_session = std::env::var_os("WAYLAND_DISPLAY").is_some()
            || wl_paste.is_some()
            || wl_copy.is_some();
        let x_session = std::env::var_os("DISPLAY").is_some() || xclip.is_some() || xsel.is_some();

        if wayland_session || (!x_session && (wl_paste.is_some() || wl_copy.is_some())) {
            let paste = wl_paste.or_else(|| which("SIGMAOS_WL_PASTE", "wl-paste"));
            let copy = wl_copy.or_else(|| which("SIGMAOS_WL_COPY", "wl-copy"));
            if let (Some(p), Some(c)) = (paste, copy) {
                if usable(&p) && usable(&c) {
                    return Ok(Self {
                        kind: BackendKind::Wayland,
                        paste: p,
                        copy: c,
                        copy_args: Vec::new(), // wl-copy reads stdin, stays resident
                        paste_args: vec!["-n".into()], // no trailing newline
                    });
                }
            }
        }

        // X11: prefer xclip, fall back to xsel.
        let xc = xclip.or_else(|| which("SIGMAOS_XCLIP", "xclip"));
        let xs = xsel.or_else(|| which("SIGMAOS_XSEL", "xsel"));
        if let Some(x) = xc {
            if usable(&x) {
                return Ok(Self {
                    kind: BackendKind::X11,
                    paste: x.clone(),
                    copy: x,
                    copy_args: vec!["-selection".into(), "clipboard".into(), "-i".into()],
                    paste_args: vec!["-selection".into(), "clipboard".into(), "-o".into()],
                });
            }
        }
        if let Some(xs) = xs {
            if usable(&xs) {
                return Ok(Self {
                    kind: BackendKind::X11,
                    paste: xs.clone(),
                    copy: xs,
                    copy_args: vec!["--clipboard".into(), "--input".into()],
                    paste_args: vec!["--clipboard".into(), "--output".into()],
                });
            }
        }
        Err(ClipboardError::NoBackend)
    }

    /// Read clipboard text.
    pub fn read(&self) -> Result<String, ClipboardError> {
        let out = Command::new(&self.paste)
            .args(&self.paste_args)
            .output()
            .map_err(|_| ClipboardError::BackendFailed {
                tool: "clipboard-paste",
                stderr: "spawn failed".into(),
            })?;
        if !out.status.success() {
            return Err(ClipboardError::BackendFailed {
                tool: "clipboard-paste",
                stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            });
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Write text to the clipboard. Spawns the copy helper detached —
    /// clipboard managers must keep running to serve paste requests.
    pub fn write(&self, text: &str) -> Result<(), ClipboardError> {
        let mut child = Command::new(&self.copy)
            .args(&self.copy_args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| ClipboardError::BackendFailed {
                tool: "clipboard-copy",
                stderr: "spawn failed".into(),
            })?;
        use std::io::Write;
        if let Some(mut stdin) = child.stdin.take() {
            // Ignore EPIPE: the helper may exit early on some backends.
            let _ = stdin.write_all(text.as_bytes());
        }
        Ok(())
    }
}

/// Bounded clipboard history persisted as TSV under the XDG state dir.
pub struct History {
    entries: VecDeque<String>,
    cap: usize,
    path: PathBuf,
}

impl History {
    /// History file: `SIGMAOS_CLIPBOARD_HISTORY`, else
    /// `$XDG_STATE_HOME/sigmaos/clipboard-history.tsv`.
    pub fn new(cap: usize) -> Result<Self, ClipboardError> {
        let path = std::env::var_os("SIGMAOS_CLIPBOARD_HISTORY")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("XDG_STATE_HOME")
                    .map(|d| PathBuf::from(d).join("sigmaos/clipboard-history.tsv"))
            })
            .unwrap_or_else(|| {
                std::env::var_os("HOME")
                    .map(|h| PathBuf::from(h).join(".local/state/sigmaos/clipboard-history.tsv"))
                    .unwrap_or_else(|| PathBuf::from("clipboard-history.tsv"))
            });
        let mut h = Self {
            entries: VecDeque::new(),
            cap: cap.max(1),
            path,
        };
        h.load()?;
        Ok(h)
    }

    fn load(&mut self) -> Result<(), ClipboardError> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        for line in text.lines() {
            if let Some(item) = line.strip_prefix("I\t") {
                self.entries
                    .push_back(item.replace("\\t", "\t").replace("\\n", "\n"));
            }
        }
        while self.entries.len() > self.cap {
            self.entries.pop_front();
        }
        Ok(())
    }

    fn save(&self) -> Result<(), ClipboardError> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out = String::new();
        for e in &self.entries {
            let flat = e
                .replace('\\', "\\\\")
                .replace('\t', "\\t")
                .replace('\n', "\\n");
            out.push_str(&format!("I\t{flat}\n"));
        }
        std::fs::write(&self.path, out)?;
        Ok(())
    }

    /// Record clipboard text. Consecutive duplicates are collapsed.
    pub fn push(&mut self, text: &str) -> Result<(), ClipboardError> {
        let text = text.trim_end_matches('\n').to_string();
        if text.is_empty() {
            return Ok(());
        }
        if self.entries.back() == Some(&text) {
            return Ok(());
        }
        self.entries.push_back(text);
        while self.entries.len() > self.cap {
            self.entries.pop_front();
        }
        self.save()
    }

    /// Most recent entry.
    pub fn latest(&self) -> Result<&str, ClipboardError> {
        self.entries
            .back()
            .map(String::as_str)
            .ok_or(ClipboardError::EmptyHistory)
    }

    /// All entries, oldest first.
    pub fn entries(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) -> Result<(), ClipboardError> {
        self.entries.clear();
        self.save()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // History tests mutate the process-wide SIGMAOS_CLIPBOARD_HISTORY
    // env var — serialize them.
    static HISTORY_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn test_history_dedup_and_cap() {
        let _g = HISTORY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var(
            "SIGMAOS_CLIPBOARD_HISTORY",
            std::env::temp_dir().join(format!("clip-hist-{}", std::process::id())),
        );
        let mut h = History::new(3).unwrap();
        h.push("one\n").unwrap();
        h.push("one\n").unwrap(); // dup collapsed
        h.push("two").unwrap();
        h.push("three").unwrap();
        h.push("four").unwrap(); // evicts "one"
        assert_eq!(h.len(), 3);
        assert_eq!(h.latest().unwrap(), "four");
        let items: Vec<&str> = h.entries().collect();
        assert_eq!(items, ["two", "three", "four"]);
        // reload persists
        let h2 = History::new(3).unwrap();
        assert_eq!(h2.len(), 3);
        std::env::remove_var("SIGMAOS_CLIPBOARD_HISTORY");
    }

    #[test]
    fn test_history_clear() {
        let _g = HISTORY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var(
            "SIGMAOS_CLIPBOARD_HISTORY",
            std::env::temp_dir().join(format!("clip-hist2-{}", std::process::id())),
        );
        let mut h = History::new(5).unwrap();
        h.push("x").unwrap();
        h.clear().unwrap();
        assert!(matches!(h.latest(), Err(ClipboardError::EmptyHistory)));
        std::env::remove_var("SIGMAOS_CLIPBOARD_HISTORY");
    }
}
