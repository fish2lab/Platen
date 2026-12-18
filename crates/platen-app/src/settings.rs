//! Persistent app preferences (currently the remembered export directory).

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSettings {
    #[serde(default)]
    pub export_dir: Option<PathBuf>,
}

impl AppSettings {
    pub fn load() -> Self {
        settings_path().map(|p| Self::load_from_path(&p)).unwrap_or_default()
    }

    pub fn load_from_path(path: &Path) -> Self {
        let Ok(bytes) = std::fs::read(path) else {
            return Self::default();
        };
        serde_json::from_slice::<Self>(&bytes).map(Self::sanitized).unwrap_or_default()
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
        self
    }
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

    #[test]
    fn settings_roundtrip_and_corruption_fallback() {
        let dir = std::env::temp_dir().join(format!("platen-settings-test-{}", std::process::id()));
        let path = dir.join("settings.json");
        let _ = std::fs::remove_dir_all(&dir);
        let stored = AppSettings { export_dir: Some(PathBuf::from("/tmp/Platen Out")) };
        stored.save_to_path(&path).unwrap();
        assert_eq!(AppSettings::load_from_path(&path), stored);
        assert_eq!(AppSettings::load_from_path(&dir.join("missing.json")), AppSettings::default());
        std::fs::write(&path, b"{not json").unwrap();
        assert_eq!(AppSettings::load_from_path(&path), AppSettings::default());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
