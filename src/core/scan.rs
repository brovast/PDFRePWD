use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::DocKind;

/// True when the file name already carries an output suffix produced by this app.
pub fn is_generated_output(path: &Path) -> bool {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    stem.ends_with("_removepwd") || stem.ends_with("_protected")
}

fn is_lock_file(path: &Path) -> bool {
    path.file_name()
        .map(|name| name.to_string_lossy().starts_with("~$"))
        .unwrap_or(false)
}

fn is_collectable_file(path: &Path) -> bool {
    DocKind::from_path(path).is_some() && !is_generated_output(path) && !is_lock_file(path)
}

/// Expands paths into the supported files to process. Directories are walked recursively
/// without following symlinked directories; generated outputs and Office lock files are skipped;
/// unreadable paths are ignored. The order is deterministic and duplicates are removed.
pub fn collect_files(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for path in paths {
        let mut found = Vec::new();
        collect_one(path, &mut found);
        for file in found {
            if seen.insert(file.clone()) {
                result.push(file);
            }
        }
    }
    result
}

fn collect_one(path: &Path, out: &mut Vec<PathBuf>) {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return;
    };
    let file_type = metadata.file_type();

    if file_type.is_symlink() {
        // An explicitly selected symlink is included only when it resolves to a regular file;
        // symlinked directories are never followed.
        if let Ok(target) = fs::metadata(path) {
            if target.is_file() && is_collectable_file(path) {
                out.push(path.to_path_buf());
            }
        }
    } else if file_type.is_file() {
        if is_collectable_file(path) {
            out.push(path.to_path_buf());
        }
    } else if file_type.is_dir() {
        walk_dir(path, out);
    }
}

fn walk_dir(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut found = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else {
            continue;
        };
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            let mut nested = Vec::new();
            walk_dir(&path, &mut nested);
            found.extend(nested);
        } else if file_type.is_file() && is_collectable_file(&path) {
            found.push(path);
        }
    }
    found.sort();
    out.extend(found);
}

pub fn supported(path: &Path) -> bool {
    DocKind::from_path(path).is_some()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "pdfrepwd_scan_{label}_{}_{seq}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn touch(path: &std::path::Path) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, b"x").unwrap();
    }

    #[test]
    fn collect_files_filters_and_sorts_recursively() {
        let temp = TempDir::new("tree");
        let root = &temp.path;
        let a = root.join("a.pdf");
        let b = root.join("b.DOCX");
        let d = root.join("sub").join("d.pptx");
        let f = root.join("sub").join("nested").join("f.pdf");
        let backup = root.join("foo_removepwd_backup.PDF");
        touch(&a);
        touch(&b);
        touch(&d);
        touch(&f);
        touch(&backup);
        touch(&root.join("notes.txt"));
        touch(&root.join("~$lock.docx"));
        touch(&root.join("report_removepwd.pdf"));
        touch(&root.join("report_protected.XLSX"));
        touch(&root.join("sub").join("weird_RemovePWD.pptx"));

        let collected = collect_files(std::slice::from_ref(&root.to_path_buf()));
        assert_eq!(collected, vec![a.clone(), b.clone(), backup.clone(), d.clone(), f.clone()]);
        assert_eq!(collected, collect_files(std::slice::from_ref(&root.to_path_buf())));
    }

    #[test]
    fn collect_files_handles_direct_paths_and_dedupes() {
        let temp = TempDir::new("direct");
        let root = &temp.path;
        let pdf = root.join("doc.PDF");
        let txt = root.join("readme.txt");
        let lock = root.join("~$doc.docx");
        let generated = root.join("doc_protected.pdf");
        touch(&pdf);
        touch(&txt);
        touch(&lock);
        touch(&generated);

        let inputs = vec![
            pdf.clone(),
            txt.clone(),
            lock.clone(),
            generated.clone(),
            root.join("missing.pdf"),
            root.clone(),
            pdf.clone(),
            root.clone(),
        ];
        assert_eq!(collect_files(&inputs), vec![pdf]);
    }

    #[test]
    fn collect_files_empty_and_nonexistent_inputs() {
        let temp = TempDir::new("empty");
        assert!(collect_files(&[]).is_empty());
        assert!(collect_files(&[temp.path.join("nope")]).is_empty());
        let empty_dir = temp.path.join("empty_dir");
        fs::create_dir_all(&empty_dir).unwrap();
        assert!(collect_files(&[empty_dir]).is_empty());
    }

    #[test]
    fn generated_output_detection_is_case_insensitive() {
        assert!(is_generated_output(std::path::Path::new("a/b_removepwd.pdf")));
        assert!(is_generated_output(std::path::Path::new("a/b_PROTECTED.docx")));
        assert!(!is_generated_output(std::path::Path::new("a/b_protected_copy.pdf")));
    }

    #[cfg(unix)]
    #[test]
    fn collect_files_does_not_follow_symlinked_directories() {
        use std::os::unix::fs::symlink;
        let temp = TempDir::new("symlink");
        let real = temp.path.join("real");
        fs::create_dir_all(&real).unwrap();
        let inside = real.join("inside.pdf");
        touch(&inside);
        let link = temp.path.join("link");
        symlink(&real, &link).unwrap();
        assert!(collect_files(&[link]).is_empty());
        assert_eq!(collect_files(&[temp.path.clone()]), vec![inside]);
    }

    #[cfg(windows)]
    #[test]
    fn collect_files_does_not_follow_symlinked_directories() {
        let temp = TempDir::new("symlink");
        let real = temp.path.join("real");
        fs::create_dir_all(&real).unwrap();
        let inside = real.join("inside.pdf");
        touch(&inside);
        let link = temp.path.join("link");
        if std::os::windows::fs::symlink_dir(&real, &link).is_err() {
            return; // Creating symlinks needs a privilege this environment may not have.
        }
        assert!(collect_files(&[link]).is_empty());
        assert_eq!(collect_files(&[temp.path.clone()]), vec![inside]);
    }
}
