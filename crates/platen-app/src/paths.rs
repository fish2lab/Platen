//! Path helpers: resolving picker / drop / argv inputs into a photo list, and
//! formatting paths for display.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use platen_core::list_photos;
use platen_core::source::{is_jpeg_name, natural_cmp};

/// Photos found for a set of inputs plus the folder exports should follow.
#[derive(Debug)]
pub struct Expanded {
    pub photos: Vec<PathBuf>,
    /// Deepest folder containing every input (a folder input counts as itself).
    pub base: PathBuf,
}

/// Resolve picker/drop inputs (JPEG files and/or folders) into a naturally
/// sorted, deduplicated photo list. An input that is not a JPEG or does not
/// exist fails the whole request so a mistaken drop never replaces the
/// current photos.
pub fn expand_paths(inputs: &[PathBuf]) -> Result<Expanded, String> {
    if inputs.is_empty() {
        return Err("请选择照片或文件夹".into());
    }
    let mut collected: Vec<PathBuf> = Vec::new();
    let mut anchors: Vec<PathBuf> = Vec::new();
    for input in inputs {
        let canonical = std::fs::canonicalize(input).unwrap_or_else(|_| input.clone());
        if input.is_dir() {
            let found = list_photos(input)
                .map_err(|e| format!("无法读取文件夹 {}：{e}", display_path(input)))?;
            collected.extend(found);
            anchors.push(canonical);
        } else if input.is_file() {
            if !is_jpeg_name(input) {
                return Err(format!("仅支持 JPEG 照片：{}", display_path(input)));
            }
            collected.push(input.clone());
            anchors.push(canonical.parent().map(Path::to_path_buf).unwrap_or(canonical));
        } else {
            return Err(format!("找不到文件或文件夹：{}", display_path(input)));
        }
    }
    let mut seen = HashSet::new();
    let mut photos: Vec<PathBuf> = Vec::new();
    for path in collected {
        let canonical = std::fs::canonicalize(&path).unwrap_or(path);
        if seen.insert(canonical.clone()) {
            photos.push(canonical);
        }
    }
    photos.sort_by(|a, b| {
        let an = a.file_name().unwrap_or_default().to_string_lossy();
        let bn = b.file_name().unwrap_or_default().to_string_lossy();
        natural_cmp(&an, &bn).then_with(|| a.cmp(b))
    });
    let base = common_ancestor(&anchors).unwrap_or_else(|| PathBuf::from("."));
    Ok(Expanded { photos, base })
}

/// Deepest directory that contains every path in `dirs` (never the bare root
/// unless the inputs only share `/`).
fn common_ancestor(dirs: &[PathBuf]) -> Option<PathBuf> {
    let first = dirs.first()?;
    first
        .ancestors()
        .find(|candidate| dirs.iter().all(|dir| dir.starts_with(candidate)))
        .map(Path::to_path_buf)
}

/// `~/…` under the home folder, absolute otherwise. Not cwd-relative: a
/// Finder launch has cwd `/`, which turned paths into `Users/name/…`.
pub fn display_path(path: &Path) -> String {
    display_path_in(path, std::env::var_os("HOME").as_deref().map(Path::new))
}

pub fn display_path_in(path: &Path, home: Option<&Path>) -> String {
    // Component-wise, so HOME=/Users/a does not swallow /Users/ab.
    match home.and_then(|h| path.strip_prefix(h).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// Truncate to `max` Unicode scalar values (not bytes).
pub fn clamp_chars(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

/// File name for display, with a fallback for odd paths.
pub fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "photo.jpg".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "platen-{tag}-{}-{}-{nanos}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::canonicalize(&dir).unwrap()
    }

    fn names(paths: &[PathBuf]) -> Vec<String> {
        paths.iter().map(|p| file_name(p)).collect()
    }

    #[test]
    fn display_path_is_home_relative_or_absolute() {
        let home = Some(Path::new("/Users/a"));
        assert_eq!(display_path_in(Path::new("/Users/a/Pictures/Platen Exports"), home), "~/Pictures/Platen Exports");
        assert_eq!(display_path_in(Path::new("/Users/a"), home), "~");
        assert_eq!(display_path_in(Path::new("/Users/ab/x"), home), "/Users/ab/x");
        assert_eq!(display_path_in(Path::new("/tmp/out"), home), "/tmp/out");
        assert_eq!(display_path_in(Path::new("/tmp/out"), None), "/tmp/out");
    }

    #[test]
    fn clamp_chars_counts_scalars_not_bytes() {
        assert_eq!(clamp_chars("冬日光影", 3), "冬日光");
        assert_eq!(clamp_chars("abc", 3), "abc");
        assert_eq!(clamp_chars("", 3), "");
    }

    #[test]
    fn single_jpeg_is_accepted_and_other_files_rejected() {
        let dir = temp_dir("single");
        let photo = dir.join("one.JPG");
        fs::write(&photo, b"not decoded here").unwrap();
        let note = dir.join("notes.txt");
        fs::write(&note, b"x").unwrap();
        let found = expand_paths(std::slice::from_ref(&photo)).unwrap();
        assert_eq!(names(&found.photos), vec!["one.JPG"]);
        assert_eq!(found.base, dir);
        assert!(expand_paths(std::slice::from_ref(&note)).is_err());
        assert!(expand_paths(&[dir.join("missing.jpg")]).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn folder_is_sorted_naturally_and_deduplicated() {
        let dir = temp_dir("folder");
        for name in ["B10.JPG", "B2.jpg", "a.txt", ".hidden.jpg"] {
            fs::write(dir.join(name), b"x").unwrap();
        }
        let found = expand_paths(std::slice::from_ref(&dir)).unwrap();
        assert_eq!(names(&found.photos), vec!["B2.jpg", "B10.JPG"]);
        assert_eq!(found.base, dir);
        let extra = dir.join("A.jpg");
        fs::write(&extra, b"x").unwrap();
        let found = expand_paths(&[dir.clone(), extra]).unwrap();
        assert_eq!(found.photos.len(), 3);
        let _ = fs::remove_dir_all(&dir);
    }

    /// An empty folder used to report "`.` 里没有可读取的 JPEG 照片" because the
    /// base was derived from the (empty) photo list.
    #[test]
    fn empty_folder_keeps_its_own_path_as_base() {
        let dir = temp_dir("empty");
        let found = expand_paths(std::slice::from_ref(&dir)).unwrap();
        assert!(found.photos.is_empty());
        assert_eq!(found.base, dir);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn base_is_the_common_ancestor_of_mixed_inputs() {
        let root = temp_dir("mixed");
        let (a, b) = (root.join("a"), root.join("b/deep"));
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        fs::write(a.join("1.jpg"), b"x").unwrap();
        fs::write(b.join("2.jpg"), b"x").unwrap();
        let found = expand_paths(&[a.clone(), b.join("2.jpg")]).unwrap();
        assert_eq!(found.photos.len(), 2);
        assert_eq!(found.base, root);
        let _ = fs::remove_dir_all(&root);
    }
}
