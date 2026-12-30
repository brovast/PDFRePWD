//! Document processing engine for PDFRePWD.
//!
//! Everything in this module is UI-independent and synchronous: the app calls it
//! from a worker thread. See `remove_restrictions` and `apply_restrictions`.

pub mod ooxml;
pub mod pdf;
pub mod scan;

pub(crate) mod atomic;

use std::fmt;
use std::path::{Path, PathBuf};

/// Suffix appended to the file stem of processed outputs when removing restrictions.
pub const SUFFIX_REMOVE: &str = "_removepwd";
/// Suffix appended to the file stem of processed outputs when applying restrictions.
pub const SUFFIX_PROTECT: &str = "_protected";

/// Document families supported by the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocKind {
    Pdf,
    Docx,
    Xlsx,
    Pptx,
}

impl DocKind {
    /// Detects the document kind from the file extension (case-insensitive).
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "pdf" => Some(DocKind::Pdf),
            "docx" => Some(DocKind::Docx),
            "xlsx" => Some(DocKind::Xlsx),
            "pptx" => Some(DocKind::Pptx),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DocKind::Pdf => "PDF",
            DocKind::Docx => "Word",
            DocKind::Xlsx => "Excel",
            DocKind::Pptx => "PowerPoint",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            DocKind::Pdf => "pdf",
            DocKind::Docx => "docx",
            DocKind::Xlsx => "xlsx",
            DocKind::Pptx => "pptx",
        }
    }
}

/// Everything that can go wrong while processing one document.
#[derive(Debug)]
pub enum CoreError {
    /// The file is encrypted with an open password; restrictions cannot be edited without it.
    PasswordProtected,
    /// The password supplied to `apply_restrictions` is empty or otherwise invalid.
    InvalidPassword(String),
    /// The file is not a valid document of its kind.
    InvalidFormat(String),
    /// A filesystem operation failed.
    Io { context: String, source: std::io::Error },
}

impl CoreError {
    pub fn io(context: impl Into<String>, source: std::io::Error) -> Self {
        CoreError::Io { context: context.into(), source }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        CoreError::InvalidFormat(message.into())
    }
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CoreError::PasswordProtected => {
                write!(f, "文件已设置打开密码（加密），无法处理")
            }
            CoreError::InvalidPassword(msg) => write!(f, "密码无效：{msg}"),
            CoreError::InvalidFormat(msg) => write!(f, "文件格式无效：{msg}"),
            CoreError::Io { context, source } => write!(f, "{context}：{source}"),
        }
    }
}

impl std::error::Error for CoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            CoreError::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Result of processing a single document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionOutcome {
    /// A new file was written at this path.
    Created(PathBuf),
    /// Nothing needed to be done; the message explains why.
    Skipped(String),
}

/// Removes the editing restriction from `input`, writing a sibling file whose stem ends in
/// [`SUFFIX_REMOVE`]. The input file is never modified.
///
/// Returns `ActionOutcome::Skipped` when the document has no restriction to remove.
pub fn remove_restrictions(input: &Path) -> Result<ActionOutcome, CoreError> {
    match DocKind::from_path(input) {
        Some(DocKind::Pdf) => pdf::remove_restrictions(input),
        Some(kind @ (DocKind::Docx | DocKind::Xlsx | DocKind::Pptx)) => {
            ooxml::remove_restrictions(input, kind)
        }
        None => Err(CoreError::invalid("不支持的文件类型")),
    }
}

/// Applies an editing restriction protected by `password` to `input`, writing a sibling file
/// whose stem ends in [`SUFFIX_PROTECT`]. The input file is never modified.
///
/// The document can still be opened without a password; the password limits editing.
pub fn apply_restrictions(input: &Path, password: &str) -> Result<ActionOutcome, CoreError> {
    if password.is_empty() {
        return Err(CoreError::InvalidPassword("密码不能为空".into()));
    }
    match DocKind::from_path(input) {
        Some(DocKind::Pdf) => pdf::apply_restrictions(input, password),
        Some(kind @ (DocKind::Docx | DocKind::Xlsx | DocKind::Pptx)) => {
            ooxml::apply_restrictions(input, kind, password)
        }
        None => Err(CoreError::invalid("不支持的文件类型")),
    }
}

/// Computes the output path for `input`: same directory, same extension, stem + `suffix`.
pub fn output_path(input: &Path, suffix: &str) -> PathBuf {
    let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("document");
    let ext = input.extension().and_then(|s| s.to_str());
    let name = match ext {
        Some(ext) => format!("{stem}{suffix}.{ext}"),
        None => format!("{stem}{suffix}"),
    };
    input.with_file_name(name)
}

/// True when the file name already carries an output suffix produced by this app, or is an
/// Office lock/owner file. Such files are skipped when scanning folders.
pub fn is_generated_output(path: &Path) -> bool {
    scan::is_generated_output(path)
}

/// Expands the dropped/selected paths into the supported files to process. Folders are walked
/// recursively; generated outputs, Office lock files and unsupported files are skipped.
pub fn collect_files(paths: &[PathBuf]) -> Vec<PathBuf> {
    scan::collect_files(paths)
}
