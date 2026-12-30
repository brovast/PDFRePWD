//! Atomic file output helper shared by the PDF and Office engines.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use super::CoreError;

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Writes `bytes` to `path` through a temporary file in the same directory, replacing an
/// existing output atomically. The temporary file is removed when any step fails.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), CoreError> {
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("output");
    let pid = std::process::id();

    let mut attempts = 0u32;
    let (temp_path, mut file) = loop {
        let seq = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let temp = dir.join(format!(".{file_name}.{pid}.{seq}.tmp"));
        match OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(f) => break (temp, f),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && attempts < 64 => {
                attempts += 1;
            }
            Err(e) => return Err(CoreError::io("创建临时文件失败", e)),
        }
    };

    let write_result = file.write_all(bytes).and_then(|_| file.flush());
    drop(file);
    if let Err(e) = write_result {
        let _ = fs::remove_file(&temp_path);
        return Err(CoreError::io("写入临时文件失败", e));
    }
    if let Err(e) = fs::rename(&temp_path, path) {
        let _ = fs::remove_file(&temp_path);
        return Err(CoreError::io("保存输出文件失败", e));
    }
    Ok(())
}
