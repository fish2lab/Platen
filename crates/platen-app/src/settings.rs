//! Persistent app preferences: export directory, the last frame settings,
//! recently opened inputs and per-photo work titles.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use platen_core::{FrameStyle, MatSurface, Signature, SignatureTone};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// Longest work title accepted by the app.
pub const MAX_TITLE_CHARS: usize = 60;
/// Longest signature handle accepted by the app.
pub const MAX_HANDLE_CHARS: usize = 48;
/// Recently opened inputs kept for the next launch.
const MAX_RECENT_INPUTS: usize = 32;

/// Frame choices shared by every photo (titles are per photo).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FramePrefs {
    pub surface: MatSurface,
    pub style: FrameStyle,
    pub hairline: bool,
    pub caption: bool,
    pub signature: Signature,
}

impl Default for FramePrefs {
    fn default() -> Self {
        Self {
            surface: MatSurface::ArchivalPaper,
            style: FrameStyle::Colophon,
            hairline: true,
            caption: true,
            signature: Signature { platform: None, handle: String::new(), tone: SignatureTone::Auto },
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSettings {
    /// Fixed export directory; `None` follows the current project folder.
    pub export_dir: Option<PathBuf>,
    pub frame: FramePrefs,
    /// Inputs of the last successful open, reopened when launched without paths.
    pub recent_inputs: Vec<PathBuf>,
    /// Work titles keyed by canonical photo path.
    pub titles: BTreeMap<String, String>,
}

impl AppSettings {
    pub fn load() -> Self {
        settings_path().map(|p| Self::load_from_path(&p)).unwrap_or_default()
    }

    /// Each top-level field is decoded on its own, so a damaged or
    /// out-of-date entry resets only itself, never the export directory.
    pub fn load_from_path(path: &Path) -> Self {
        let Ok(bytes) = std::fs::read(path) else {
            return Self::default();
        };
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            return Self::default();
        };
        fn field<T: DeserializeOwned + Default>(value: &serde_json::Value, key: &str) -> T {
            value
                .get(key)
                .cloned()
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default()
        }
        Self {
            export_dir: field(&value, "export_dir"),
            frame: field(&value, "frame"),
            recent_inputs: field(&value, "recent_inputs"),
            titles: field(&value, "titles"),
        }
        .sanitized()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = settings_path() else {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "no home directory for settings"));
        };
        self.save_to_path(&path)
    }

    pub fn save_to_path(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let file_name = path.file_name().and_then(|s| s.to_str()).unwrap_or("settings.json");
        let tmp = path.with_file_name(format!(".{file_name}.{}.tmp", std::process::id()));
        let result = std::fs::File::create(&tmp)
            .and_then(|mut f| f.write_all(&json))
            .and_then(|_| std::fs::rename(&tmp, path));
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }

    pub fn sanitized(mut self) -> Self {
        self.export_dir = self.export_dir.filter(|p| !p.as_os_str().is_empty());
        let handle: String = self.frame.signature.handle.trim().chars().take(MAX_HANDLE_CHARS).collect();
        self.frame.signature.handle = handle;
        self.recent_inputs.retain(|p| !p.as_os_str().is_empty());
        self.recent_inputs.truncate(MAX_RECENT_INPUTS);
        self.titles = std::mem::take(&mut self.titles)
            .into_iter()
            .filter_map(|(path, title)| {
                let title: String = title.trim().chars().take(MAX_TITLE_CHARS).collect();
                (!path.is_empty() && !title.is_empty()).then_some((path, title))
            })
            .collect();
        self
    }

    /// Drop titles of photos that no longer exist, keeping the file bounded
    /// by the photos actually on disk.
    pub fn prune_missing_titles(&mut self) {
        self.titles.retain(|path, _| Path::new(path).exists());
    }

    pub fn title_for(&self, path: &Path) -> String {
        self.titles.get(&title_key(path)).cloned().unwrap_or_default()
    }

    pub fn set_title(&mut self, path: &Path, title: &str) {
        let title = title.trim();
        if title.is_empty() {
            self.titles.remove(&title_key(path));
        } else {
            self.titles.insert(title_key(path), title.chars().take(MAX_TITLE_CHARS).collect());
        }
    }

    /// Existing recent inputs, or `None` when none survive.
    pub fn existing_recent_inputs(&self) -> Option<Vec<PathBuf>> {
        let existing: Vec<PathBuf> = self.recent_inputs.iter().filter(|p| p.exists()).cloned().collect();
        (!existing.is_empty()).then_some(existing)
    }
}

fn title_key(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// `~/Library/Application Support/Platen/settings.json`; `PLATEN_CONFIG_DIR`
/// overrides the directory for tests and driver sessions.
pub fn settings_path() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("PLATEN_CONFIG_DIR")
        && !dir.is_empty()
    {
        return Some(PathBuf::from(dir).join("settings.json"));
    }
    let home = std::env::var_os("HOME")?;
    if home.is_empty() {
        return None;
    }
    Some(
        PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("Platen")
            .join("settings.json"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use platen_core::SignaturePlatform;

    fn temp_settings(tag: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("platen-settings-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        (dir.join("settings.json"), dir)
    }

    #[test]
    fn settings_roundtrip_and_corruption_fallback() {
        let (path, dir) = temp_settings("roundtrip");
        let mut stored = AppSettings {
            export_dir: Some(PathBuf::from("/tmp/Platen Out")),
            frame: FramePrefs {
                surface: MatSurface::DarkroomCharcoal,
                style: FrameStyle::Museum,
                hairline: false,
                caption: true,
                signature: Signature { platform: Some(SignaturePlatform::GitHub), handle: "fish".into(), tone: SignatureTone::White },
            },
            recent_inputs: vec![PathBuf::from("/tmp/photos")],
            titles: BTreeMap::new(),
        };
        stored.set_title(Path::new("/tmp/photos/A.jpg"), "  秋日  ");
        stored.save_to_path(&path).unwrap();
        let loaded = AppSettings::load_from_path(&path);
        assert_eq!(loaded, stored);
        assert_eq!(loaded.title_for(Path::new("/tmp/photos/A.jpg")), "秋日");
        assert_eq!(AppSettings::load_from_path(&dir.join("missing.json")), AppSettings::default());
        std::fs::write(&path, b"{not json").unwrap();
        assert_eq!(AppSettings::load_from_path(&path), AppSettings::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Settings written by an older build (export_dir only) or with a value
    /// this build does not know must keep every field that still parses.
    #[test]
    fn damaged_fields_reset_independently() {
        let (path, dir) = temp_settings("fields");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, br#"{"export_dir":"/tmp/out"}"#).unwrap();
        let old = AppSettings::load_from_path(&path);
        assert_eq!(old.export_dir, Some(PathBuf::from("/tmp/out")));
        assert_eq!(old.frame, FramePrefs::default());

        std::fs::write(&path, br#"{"export_dir":"/tmp/out","frame":{"surface":"velvet","style":"museum"},"titles":7}"#).unwrap();
        let odd = AppSettings::load_from_path(&path);
        assert_eq!(odd.export_dir, Some(PathBuf::from("/tmp/out")));
        assert_eq!(odd.frame, FramePrefs::default(), "an unknown surface resets the frame block only");
        assert!(odd.titles.is_empty());

        std::fs::write(&path, br#"{"frame":{"style":"folio","hairline":false}}"#).unwrap();
        let partial = AppSettings::load_from_path(&path);
        assert_eq!(partial.frame.style, FrameStyle::Folio);
        assert!(!partial.frame.hairline);
        assert_eq!(partial.frame.surface, MatSurface::ArchivalPaper);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitize_trims_titles_and_handles() {
        let mut s = AppSettings::default();
        s.frame.signature.handle = format!("  {}  ", "h".repeat(80));
        s.titles.insert("/a.jpg".into(), "   ".into());
        s.titles.insert("/b.jpg".into(), "x".repeat(90));
        s.titles.insert(String::new(), "orphan".into());
        let s = s.sanitized();
        assert_eq!(s.frame.signature.handle.chars().count(), MAX_HANDLE_CHARS);
        assert_eq!(s.titles.len(), 1);
        assert_eq!(s.titles["/b.jpg"].chars().count(), MAX_TITLE_CHARS);
        let mut s = s;
        s.set_title(Path::new("/b.jpg"), " ");
        assert!(s.titles.is_empty());
    }
}
