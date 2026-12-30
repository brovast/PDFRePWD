//! Per-user Windows Explorer context-menu integration (no administrator rights needed).

/// Verbs registered for these document types.
const FILE_TYPES: [&str; 4] = [".pdf", ".docx", ".xlsx", ".pptx"];
const VERB: &str = "PDFRePWD";
const LABEL: &str = "使用 PDFRePWD 移除限制密码";

#[cfg(windows)]
fn verb_keys() -> Vec<(String, &'static str)> {
    let mut keys: Vec<(String, &'static str)> = FILE_TYPES
        .iter()
        .map(|ext| {
            (
                format!("Software\\Classes\\SystemFileAssociations\\{ext}\\shell\\{VERB}"),
                "%1",
            )
        })
        .collect();
    keys.push((format!("Software\\Classes\\Directory\\shell\\{VERB}"), "%1"));
    keys.push((
        format!("Software\\Classes\\Directory\\Background\\shell\\{VERB}"),
        "%V",
    ));
    keys
}

#[cfg(windows)]
fn command_for(exe: &std::path::Path, arg: &str) -> String {
    format!("\"{}\" \"{}\"", exe.display(), arg)
}

/// True when every verb exists and points at the currently running executable.
#[cfg(windows)]
pub fn is_registered() -> bool {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(_) => return false,
    };
    let root = RegKey::predef(HKEY_CURRENT_USER);
    verb_keys().iter().all(|(key, arg)| {
        root.open_subkey(format!("{key}\\command"))
            .and_then(|cmd| cmd.get_value::<String, _>(""))
            .map(|value| value == command_for(&exe, arg))
            .unwrap_or(false)
    })
}

#[cfg(not(windows))]
pub fn is_registered() -> bool {
    false
}

/// Adds or removes the context-menu verbs for the current user.
#[cfg(windows)]
pub fn set_registered(enabled: bool) -> Result<(), String> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let root = RegKey::predef(HKEY_CURRENT_USER);
    if enabled {
        let exe = std::env::current_exe().map_err(|e| format!("无法获取程序路径：{e}"))?;
        for (key, arg) in verb_keys() {
            let (verb, _) = root
                .create_subkey(&key)
                .map_err(|e| format!("写入注册表失败（{key}）：{e}"))?;
            verb.set_value("", &LABEL)
                .map_err(|e| format!("写入注册表失败：{e}"))?;
            verb.set_value("Icon", &exe.display().to_string())
                .map_err(|e| format!("写入注册表失败：{e}"))?;
            let (cmd, _) = verb
                .create_subkey("command")
                .map_err(|e| format!("写入注册表失败：{e}"))?;
            cmd.set_value("", &command_for(&exe, arg))
                .map_err(|e| format!("写入注册表失败：{e}"))?;
        }
        Ok(())
    } else {
        for (key, _) in verb_keys() {
            match root.delete_subkey_all(&key) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("清理注册表失败（{key}）：{e}")),
            }
        }
        Ok(())
    }
}

#[cfg(not(windows))]
pub fn set_registered(_enabled: bool) -> Result<(), String> {
    Err("仅支持 Windows 资源管理器".into())
}
