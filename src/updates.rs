use crate::State;
use crate::{App, store::Result};
use reqwest::Client;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{io::Write, path::Path, process::Command, time::Duration};
#[cfg(feature = "webview")]
use tauri::AppHandle;
use windows::{Win32::Storage::FileSystem::MoveFileW, core::HSTRING};

const CURRENT: &str = env!("CARGO_PKG_VERSION");
const LATEST: &str = "https://api.github.com/repos/kamkie/minuta/releases/latest";
const RELEASES: &str = "https://github.com/kamkie/minuta/releases";
fn network() -> &'static str {
    crate::i18n::tr(
        "Could not connect to GitHub. Check your connection and try again.",
        "Nie udało się połączyć z GitHubem. Sprawdź połączenie i spróbuj ponownie.",
    )
}
fn invalid() -> &'static str {
    crate::i18n::tr(
        "This GitHub release has no valid update file.",
        "Brak poprawnego pliku aktualizacji w wydaniu na GitHubie.",
    )
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: usize,
    digest: Option<String>,
}

struct Update {
    version: String,
    size: usize,
    digest: [u8; 32],
}

impl Release {
    fn newer(self, current: &str) -> Result<Option<Update>> {
        if self.draft || self.prerelease {
            return Ok(None);
        }
        let version = self.tag_name.strip_prefix('v').ok_or(invalid())?;
        let parsed = Version::parse(version).map_err(|_| invalid())?;
        if !parsed.pre.is_empty()
            || !parsed.build.is_empty()
            || parsed <= Version::parse(current).map_err(|_| invalid())?
        {
            return Ok(None);
        }
        let name = format!("Minuta-{version}.exe");
        let asset = self
            .assets
            .into_iter()
            .find(|a| a.name == name)
            .ok_or(invalid())?;
        let digest = asset.digest.ok_or(invalid())?;
        let hash = digest.strip_prefix("sha256:").ok_or(invalid())?;
        let mut digest = [0; 32];
        hex::decode_to_slice(hash, &mut digest).map_err(|_| invalid())?;
        if !(1..=128 * 1024 * 1024).contains(&asset.size) {
            return Err(invalid().into());
        }
        Ok(Some(Update {
            version: version.into(),
            size: asset.size,
            digest,
        }))
    }
}

fn client() -> Result<Client> {
    Client::builder()
        .user_agent(concat!("Minuta/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .connect_timeout(Duration::from_secs(8))
        .read_timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| network().into())
}

async fn latest(client: &Client, current: &str) -> Result<Option<Update>> {
    let response = client
        .get(LATEST)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|_| network())?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if matches!(response.status().as_u16(), 403 | 429) {
        return Err(crate::i18n::tr(
            "GitHub rate limit reached. Try again later.",
            "GitHub ograniczył liczbę zapytań. Spróbuj ponownie później.",
        )
        .into());
    }
    response
        .error_for_status()
        .map_err(|_| network())?
        .json::<Release>()
        .await
        .map_err(|_| invalid())?
        .newer(current)
}

#[cfg_attr(feature = "webview", tauri::command)]
pub async fn check_update() -> serde_json::Value {
    let result = async { latest(&client()?, CURRENT).await }.await;
    match result {
        Ok(update) => serde_json::json!({"current":CURRENT, "available":update.map(|u| u.version)}),
        Err(error) => serde_json::json!({"current":CURRENT, "error":error}),
    }
}

#[cfg_attr(feature = "webview", tauri::command)]
pub fn open_releases() -> Result<()> {
    Command::new("explorer.exe")
        .arg(RELEASES)
        .spawn()
        .map_err(|_| {
            crate::i18n::tr(
                "Could not open the releases page.",
                "Nie udało się otworzyć strony wydań.",
            )
        })?;
    Ok(())
}

impl Update {
    fn verify(&self, bytes: &[u8]) -> Result<()> {
        if bytes.len() != self.size
            || !bytes.starts_with(b"MZ")
            || Sha256::digest(bytes).as_slice() != self.digest
        {
            return Err(crate::i18n::tr(
                "The downloaded file size or SHA-256 checksum does not match.",
                "Nie zgadza się rozmiar lub suma SHA-256 pobranego programu.",
            )
            .into());
        }
        Ok(())
    }

    async fn download(&self, client: &Client) -> Result<Vec<u8>> {
        // Only a parsed stable version is interpolated, never a URL supplied by the UI.
        let url = format!("{RELEASES}/download/v{0}/Minuta-{0}.exe", self.version);
        let mut response = client
            .get(url)
            .timeout(Duration::from_secs(600))
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|_| network())?;
        let mut bytes = Vec::with_capacity(self.size);
        while let Some(chunk) = response.chunk().await.map_err(|_| network())? {
            if chunk.len() > self.size - bytes.len() {
                return Err(invalid().into());
            }
            bytes.extend_from_slice(&chunk);
        }
        self.verify(&bytes)?;
        Ok(bytes)
    }
}

// Windows allows renaming a running EXE. MoveFileW never replaces an existing destination.
fn move_file(from: &Path, to: &Path) -> windows::core::Result<()> {
    unsafe { MoveFileW(&HSTRING::from(from), &HSTRING::from(to)) }
}

fn replace(exe: &Path, staged: tempfile::TempPath) -> Result<()> {
    let backup = staged.with_extension("bak");
    move_file(exe, &backup).map_err(|_| {
        crate::i18n::tr(
            "Could not rename the app. Check folder permissions.",
            "Nie można zmienić nazwy programu. Sprawdź uprawnienia do folderu.",
        )
    })?;
    if staged.persist_noclobber(exe).is_err() {
        move_file(&backup, exe).map_err(|_| {
            localized_format!(
                crate::i18n::current(),
                "Could not restore the app. The previous version is in {}.",
                "Nie można przywrócić programu. Poprzednia wersja jest w pliku {}.",
                backup.display()
            )
        })?;
        return Err(crate::i18n::tr(
            "Could not replace the file. The previous version has been restored.",
            "Nie udało się podmienić pliku. Przywrócono poprzednią wersję.",
        )
        .into());
    }
    Ok(())
}

async fn install(exe: std::path::PathBuf, version: &str) -> Result<()> {
    let client = client()?;
    let update = latest(&client, CURRENT)
        .await?
        .filter(|u| u.version == version)
        .ok_or(crate::i18n::tr(
            "The release has changed. Check for updates again.",
            "Wydanie zmieniło się. Sprawdź aktualizacje ponownie.",
        ))?;

    let folder = exe.parent().ok_or(crate::i18n::tr(
        "App folder not found.",
        "Brak folderu programu.",
    ))?;
    let bytes = update.download(&client).await?;
    let mut staged = tempfile::Builder::new()
        .prefix(&format!("Minuta-{CURRENT}-"))
        .suffix(".tmp")
        .tempfile_in(folder)
        .map_err(|_| {
            crate::i18n::tr(
                "Cannot write to the app folder. Download the EXE from GitHub.",
                "Nie można zapisać aktualizacji w folderze programu. Pobierz EXE z GitHuba.",
            )
        })?;
    staged
        .write_all(&bytes)
        .and_then(|_| staged.as_file().sync_all())
        .map_err(|_| {
            crate::i18n::tr(
                "Could not save the update. Check your free disk space.",
                "Nie udało się zapisać aktualizacji. Sprawdź wolne miejsce.",
            )
        })?;
    replace(&exe, staged.into_temp_path())
}

#[cfg_attr(feature = "webview", tauri::command)]
pub async fn install_update(
    app: State<'_, App>,
    #[cfg(feature = "webview")] handle: AppHandle,
    version: String,
) -> Result<()> {
    let _guard = app.question.try_lock().map_err(|_| {
        crate::i18n::tr(
            "Wait for the answer or notes to finish.",
            "Poczekaj na zakończenie odpowiedzi lub notatki.",
        )
    })?;
    {
        let recording = app.recording.lock().unwrap();
        let mut busy = app.processing.lock().unwrap();
        if recording.is_some() || *busy {
            return Err(crate::i18n::tr(
                "Stop recording and wait for the meeting to finish saving.",
                "Zakończ nagranie i poczekaj na zapis spotkania.",
            )
            .into());
        }
        *busy = true;
    }
    let result = async {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        install(exe, &version).await
    }
    .await;
    if let Err(error) = result {
        *app.processing.lock().unwrap() = false;
        return Err(error);
    }
    #[cfg(feature = "webview")]
    handle.request_restart();
    #[cfg(not(feature = "webview"))]
    {
        *app.processing.lock().unwrap() = false;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn release(tag: &str) -> Release {
        Release {
            tag_name: tag.into(),
            draft: false,
            prerelease: false,
            assets: vec![Asset {
                name: "Minuta-0.10.0.exe".into(),
                size: 4,
                digest: Some(format!("sha256:{}", hex::encode(Sha256::digest(b"MZok")))),
            }],
        }
    }

    #[test]
    fn only_newer_stable_releases_with_matching_exe_and_digest() {
        for tag in ["v0.9.9", "v0.9.10", "v0.10.0-rc.1", "v0.10.0+build"] {
            assert!(release(tag).newer("0.9.10").unwrap().is_none());
        }
        let mut r = release("v0.10.0");
        r.prerelease = true;
        assert!(r.newer("0.9.10").unwrap().is_none());
        let mut r = release("v0.10.0");
        r.draft = true;
        assert!(r.newer("0.9.10").unwrap().is_none());
        for tag in ["v../bad", "v0.10.1"] {
            assert!(release(tag).newer("0.9.10").is_err());
        }
        let mut r = release("v0.10.0");
        r.assets[0].digest = None;
        assert!(r.newer("0.9.10").is_err());
        let u = release("v0.10.0").newer("0.9.10").unwrap().unwrap();
        assert_eq!(u.version, "0.10.0");
        u.verify(b"MZok").unwrap();
        assert!(u.verify(b"MZno").is_err());
        assert!(u.verify(b"MZ").is_err());
    }

    #[test]
    fn restores_original_if_staged_file_disappears() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("Minuta.exe");
        fs::write(&exe, b"old").unwrap();
        let staged = tempfile::NamedTempFile::new_in(&dir)
            .unwrap()
            .into_temp_path();
        fs::remove_file(&staged).unwrap();
        assert!(replace(&exe, staged).is_err());
        assert_eq!(fs::read(&exe).unwrap(), b"old");
    }

    #[test]
    fn replaces_running_windows_executable() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("Minuta przenośna.exe");
        fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        let output = Command::new(&exe)
            .args(["--exact", "updates::tests::running_copy", "--ignored"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert_eq!(fs::read(&exe).unwrap(), b"replacement");
    }

    #[test]
    #[ignore = "launched only by replaces_running_windows_executable on a disposable copy"]
    fn running_copy() {
        let exe = std::env::current_exe().unwrap();
        if exe.file_name().unwrap() != "Minuta przenośna.exe" {
            return;
        }
        let mut file = tempfile::Builder::new()
            .suffix(".tmp")
            .tempfile_in(exe.parent().unwrap())
            .unwrap();
        file.write_all(b"replacement").unwrap();
        let backup = file.path().with_extension("bak");
        let original = fs::metadata(&exe).unwrap().len();
        replace(&exe, file.into_temp_path()).unwrap();
        assert_eq!(fs::metadata(backup).unwrap().len(), original);
    }

    #[tokio::test]
    #[ignore = "downloads the current public GitHub release without installing it"]
    async fn public_release() {
        let client = client().unwrap();
        let update = latest(&client, "0.0.0").await.unwrap().unwrap();
        let bytes = update.download(&client).await.unwrap();
        println!("Verified Minuta {} ({} bytes)", update.version, bytes.len());
    }
}
