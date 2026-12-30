//! PDF restriction removal and owner-password encryption using tailored encryption dictionaries.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use lopdf::encryption::crypt_filters::{Aes256CryptFilter, CryptFilter};
use lopdf::encryption::DecryptionError;
use lopdf::{Document, EncryptionState, EncryptionVersion, Error as PdfError, Permissions};

use super::atomic::write_atomic;
use super::{output_path, ActionOutcome, CoreError, SUFFIX_PROTECT, SUFFIX_REMOVE};

const SKIP_REASON: &str = "PDF 未设置限制密码，无需处理";

fn pdf_load_error(error: PdfError) -> CoreError {
    match error {
        PdfError::InvalidPassword | PdfError::Decryption(DecryptionError::IncorrectPassword) => {
            CoreError::PasswordProtected
        }
        PdfError::IO(io) => CoreError::io("读取 PDF 文件失败", io),
        other => CoreError::invalid(format!("PDF 解析失败：{other}")),
    }
}

fn pdf_decrypt_error(error: PdfError) -> CoreError {
    match error {
        PdfError::InvalidPassword | PdfError::Decryption(DecryptionError::IncorrectPassword) => {
            CoreError::PasswordProtected
        }
        other => CoreError::invalid(format!("PDF 解密失败：{other}")),
    }
}

/// Loads a PDF and decrypts it with the empty password when it is encrypted. A document that
/// requires a non-empty open password is reported as [`CoreError::PasswordProtected`].
fn load_for_edit(input: &Path) -> Result<Document, CoreError> {
    let mut doc = Document::load(input).map_err(pdf_load_error)?;
    if doc.is_encrypted() {
        doc.decrypt("").map_err(pdf_decrypt_error)?;
    }
    Ok(doc)
}

fn save_to_memory(doc: &mut Document) -> Result<Vec<u8>, CoreError> {
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes)
        .map_err(|e| CoreError::invalid(format!("PDF 保存失败：{e}")))?;
    Ok(bytes)
}

pub fn remove_restrictions(input: &Path) -> Result<ActionOutcome, CoreError> {
    let mut doc = load_for_edit(input)?;
    if !doc.was_encrypted() {
        return Ok(ActionOutcome::Skipped(SKIP_REASON.to_string()));
    }

    let bytes = save_to_memory(&mut doc)?;
    let output = output_path(input, SUFFIX_REMOVE);
    write_atomic(&output, &bytes)?;
    Ok(ActionOutcome::Created(output))
}

pub fn apply_restrictions(input: &Path, password: &str) -> Result<ActionOutcome, CoreError> {
    let mut doc = load_for_edit(input)?;

    let mut file_key = [0u8; 32];
    getrandom::fill(&mut file_key)
        .map_err(|e| CoreError::io("生成随机数失败", std::io::Error::other(e.to_string())))?;

    let crypt_filters: BTreeMap<Vec<u8>, Arc<dyn CryptFilter>> =
        BTreeMap::from([(b"StdCF".to_vec(), Arc::new(Aes256CryptFilter) as Arc<dyn CryptFilter>)]);
    let permissions = Permissions::PRINTABLE
        | Permissions::PRINTABLE_IN_HIGH_QUALITY
        | Permissions::COPYABLE
        | Permissions::COPYABLE_FOR_ACCESSIBILITY;

    let version = EncryptionVersion::V5 {
        encrypt_metadata: true,
        crypt_filters,
        file_encryption_key: &file_key,
        stream_filter: b"StdCF".to_vec(),
        string_filter: b"StdCF".to_vec(),
        owner_password: password,
        user_password: "",
        permissions,
    };
    let state = EncryptionState::try_from(version)
        .map_err(|e| CoreError::invalid(format!("创建 PDF 加密状态失败：{e}")))?;
    doc.encrypt(&state)
        .map_err(|e| CoreError::invalid(format!("PDF 加密失败：{e}")))?;

    let bytes = save_to_memory(&mut doc)?;
    let output = output_path(input, SUFFIX_PROTECT);
    write_atomic(&output, &bytes)?;
    Ok(ActionOutcome::Created(output))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use lopdf::{dictionary, Object};

    use super::*;
    use crate::core::ActionOutcome;

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "pdfrepwd_pdf_{label}_{}_{seq}",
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

    fn minimal_document() -> Document {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let content_id = doc.add_object(lopdf::Stream::new(
            dictionary! {},
            b"BT /F1 12 Tf 72 720 Td (Hello) Tj ET".to_vec(),
        ));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "Contents" => content_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        });
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => vec![page_id.into()],
                "Count" => 1,
            }),
        );
        let catalog_id = doc.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
        });
        doc.trailer.set("Root", catalog_id);
        doc
    }

    fn write_plain(path: &Path) {
        let mut doc = minimal_document();
        doc.save(path).unwrap();
    }

    fn encrypt_with_passwords(doc: &mut Document, owner: &str, user: &str) {
        let crypt_filters: BTreeMap<Vec<u8>, Arc<dyn CryptFilter>> = BTreeMap::from([(
            b"StdCF".to_vec(),
            Arc::new(Aes256CryptFilter) as Arc<dyn CryptFilter>,
        )]);
        let file_key = [0x5Au8; 32];
        let version = EncryptionVersion::V5 {
            encrypt_metadata: true,
            crypt_filters,
            file_encryption_key: &file_key,
            stream_filter: b"StdCF".to_vec(),
            string_filter: b"StdCF".to_vec(),
            owner_password: owner,
            user_password: user,
            permissions: Permissions::all(),
        };
        let state = EncryptionState::try_from(version).unwrap();
        doc.encrypt(&state).unwrap();
    }

    #[test]
    fn plain_pdf_remove_is_skipped_and_apply_creates_encrypted_sibling() {
        let dir = TempDir::new("apply_remove");
        let input = dir.path.join("report.pdf");
        write_plain(&input);
        let original = fs::read(&input).unwrap();

        match remove_restrictions(&input).unwrap() {
            ActionOutcome::Skipped(reason) => assert_eq!(reason, SKIP_REASON),
            other => panic!("expected skip, got {other:?}"),
        }
        assert!(!dir.path.join("report_removepwd.pdf").exists());

        // A stale output file must be overwritten.
        let protected = dir.path.join("report_protected.pdf");
        fs::write(&protected, b"stale").unwrap();

        match apply_restrictions(&input, "owner-secret").unwrap() {
            ActionOutcome::Created(path) => assert_eq!(path, protected),
            other => panic!("expected created, got {other:?}"),
        }
        assert_eq!(fs::read(&input).unwrap(), original, "input must stay untouched");

        let metadata = Document::load_metadata(&protected).unwrap();
        assert!(metadata.encrypted);
        let loaded = Document::load(&protected).unwrap();
        assert!(loaded.was_encrypted());
        assert!(!loaded.is_encrypted());
        assert_eq!(loaded.get_pages().len(), 1);
        assert_eq!(loaded.encryption_state.as_ref().unwrap().version(), 5);
        assert_eq!(loaded.encryption_state.as_ref().unwrap().key_length(), Some(256));

        match remove_restrictions(&protected).unwrap() {
            ActionOutcome::Created(path) => {
                assert_eq!(path, dir.path.join("report_protected_removepwd.pdf"));
            }
            other => panic!("expected created, got {other:?}"),
        }
        let unprotected = dir.path.join("report_protected_removepwd.pdf");
        assert!(!Document::load_metadata(&unprotected).unwrap().encrypted);
        let loaded = Document::load(&unprotected).unwrap();
        assert!(!loaded.was_encrypted());
        assert!(!loaded.is_encrypted());
        assert_eq!(loaded.get_pages().len(), 1);

        // No temporary files remain next to the outputs.
        for entry in fs::read_dir(&dir.path).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            assert!(!name.ends_with(".tmp"), "leftover temp file: {name}");
        }
    }

    #[test]
    fn open_password_pdf_is_rejected_for_remove_and_apply() {
        let dir = TempDir::new("open_password");
        let input = dir.path.join("locked.pdf");
        let mut doc = minimal_document();
        encrypt_with_passwords(&mut doc, "owner-secret", "user-secret");
        doc.save(&input).unwrap();

        assert!(matches!(
            remove_restrictions(&input),
            Err(CoreError::PasswordProtected)
        ));
        assert!(matches!(
            apply_restrictions(&input, "new-owner"),
            Err(CoreError::PasswordProtected)
        ));
        assert!(!dir.path.join("locked_removepwd.pdf").exists());
        assert!(!dir.path.join("locked_protected.pdf").exists());
    }

    #[test]
    fn malformed_pdf_returns_invalid_format() {
        let dir = TempDir::new("malformed");
        let input = dir.path.join("broken.pdf");
        fs::write(&input, b"this is not a pdf document").unwrap();
        assert!(matches!(
            remove_restrictions(&input),
            Err(CoreError::InvalidFormat(_))
        ));
        assert!(matches!(
            apply_restrictions(&input, "pw"),
            Err(CoreError::InvalidFormat(_))
        ));
    }
}
