use crate::store::Result;
use windows::{
    Win32::{Foundation::ERROR_NOT_FOUND, Security::Credentials::*},
    core::{PCWSTR, PWSTR},
};

fn target(provider: &str, account: &str) -> Result<Vec<u16>> {
    if !matches!(provider, "openai" | "gemini" | "claude")
        || !matches!(account, "personal" | "work")
    {
        return Err(crate::i18n::tr("Unknown API profile.", "Nieznany profil API.").into());
    }
    Ok(format!("Minuta/{provider}/{account}\0")
        .encode_utf16()
        .collect())
}

pub fn load(provider: &str, account: &str) -> Result<Option<String>> {
    let name = target(provider, account)?;
    let mut ptr = std::ptr::null_mut();
    // CredReadW owns the allocation up to CredFree. Clone only the UTF-8 blob.
    unsafe {
        if let Err(e) = CredReadW(PCWSTR(name.as_ptr()), CRED_TYPE_GENERIC, None, &mut ptr) {
            return if e.code() == ERROR_NOT_FOUND.to_hresult() {
                Ok(None)
            } else {
                Err(crate::i18n::tr(
                    "Could not read the key from Windows.",
                    "Nie udało się odczytać klucza z Windows.",
                )
                .into())
            };
        }
        let cred = ptr.as_ref().ok_or(crate::i18n::tr(
            "Windows returned no credential data.",
            "Windows nie zwrócił danych klucza.",
        ))?;
        let key = if cred.CredentialBlob.is_null() || cred.CredentialBlobSize == 0 {
            None
        } else {
            String::from_utf8(
                std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize)
                    .to_vec(),
            )
            .ok()
        };
        CredFree(ptr.cast());
        Ok(key)
    }
}

#[cfg_attr(feature = "webview", tauri::command)]
pub fn save_key(provider: String, account: String, value: String) -> Result<()> {
    let mut name = target(&provider, &account)?;
    let mut blob = value.trim().as_bytes().to_vec();
    if blob.is_empty() || blob.len() > 2560 || !blob.iter().all(u8::is_ascii_graphic) {
        return Err(crate::i18n::tr("Invalid key format.", "Niepoprawny format klucza.").into());
    }
    let mut user: Vec<u16> = account.encode_utf16().chain([0]).collect();
    let cred = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(name.as_mut_ptr()),
        UserName: PWSTR(user.as_mut_ptr()),
        CredentialBlob: blob.as_mut_ptr(),
        CredentialBlobSize: blob.len() as u32,
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    // All buffers outlive this synchronous call.
    unsafe { CredWriteW(&cred, 0) }.map_err(|_| {
        crate::i18n::tr(
            "Windows could not save the key.",
            "Windows nie zapisał klucza.",
        )
    })?;
    if load(&provider, &account)?.as_deref() != Some(value.trim()) {
        return Err(crate::i18n::tr(
            "Could not verify the saved key.",
            "Nie potwierdzono zapisu klucza.",
        )
        .into());
    }
    Ok(())
}

#[cfg_attr(feature = "webview", tauri::command)]
pub fn forget_key(provider: String, account: String) -> Result<()> {
    let name = target(&provider, &account)?;
    unsafe { CredDeleteW(PCWSTR(name.as_ptr()), CRED_TYPE_GENERIC, None) }.map_err(|_| {
        crate::i18n::tr(
            "Could not remove the key from Windows.",
            "Nie udało się usunąć klucza z Windows.",
        )
        .into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restrict_windows_targets_to_minuta_accounts() {
        assert_ne!(
            target("gemini", "work").unwrap(),
            target("gemini", "personal").unwrap()
        );
        assert!(target("other", "personal").is_err());
        assert!(target("openai", "work\0other").is_err());
    }
}
