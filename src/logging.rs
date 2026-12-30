use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

use time::OffsetDateTime;

const LOG_NAME: &str = "pdfrepwd.log";
const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// `%LOCALAPPDATA%\PDFRePWD\logs` (falls back to the temp directory).
pub fn log_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .map(|p| p.join("AppData").join("Local"))
        })
        .unwrap_or_else(std::env::temp_dir);
    base.join("PDFRePWD").join("logs")
}

pub fn log_file() -> PathBuf {
    log_dir().join(LOG_NAME)
}

fn now() -> String {
    let t = OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc());
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    )
}

/// Creates the log directory, rotates an oversized log and writes the startup banner.
pub fn init() {
    let dir = log_dir();
    let _ = fs::create_dir_all(&dir);
    let file = log_file();
    if let Ok(meta) = fs::metadata(&file) {
        if meta.len() > MAX_LOG_BYTES {
            let old = dir.join("pdfrepwd.old.log");
            let _ = fs::remove_file(&old);
            let _ = fs::rename(&file, &old);
        }
    }
    info(format_args!(
        "PDFRePWD v{} 启动",
        env!("CARGO_PKG_VERSION")
    ));
}

fn append(level: &str, message: std::fmt::Arguments<'_>) {
    let _guard = WRITE_LOCK.lock();
    let _ = fs::create_dir_all(log_dir());
    let line = format!("[{}] [{}] {}\n", now(), level, message);
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(log_file()) {
        let _ = f.write_all(line.as_bytes());
    }
}

pub fn info(args: std::fmt::Arguments<'_>) {
    append("INFO", args);
}

pub fn warn(args: std::fmt::Arguments<'_>) {
    append("WARN", args);
}

pub fn error(args: std::fmt::Arguments<'_>) {
    append("ERROR", args);
}
