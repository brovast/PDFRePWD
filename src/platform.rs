use std::path::Path;
use std::process::Command;

/// Opens a folder in Windows Explorer.
pub fn open_folder(path: &Path) {
    #[cfg(windows)]
    {
        let _ = Command::new("explorer").arg(path).spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = path;
    }
}

/// Opens an http(s) URL in the default browser without showing a console window.
pub fn open_url(url: &str) {
    #[cfg(windows)]
    {
        let _ = Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = url;
    }
}