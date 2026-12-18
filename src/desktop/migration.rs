//! First native launch: read only Minuta's keys from a snapshot of its
//! dedicated WebView2 store. LevelDB recovery can write to the snapshot.
use super::*;
use rusty_leveldb::{DB, LdbIterator, Options};
use std::io;

pub(super) const MODELS: [(&str, &str); 6] = [
    ("speech", "stt"),
    ("memory_model", "memoryModel"),
    ("hint_model", "brain"),
    ("ask_model", "questionModel"),
    ("summary_model", "writer"),
    ("final_model", "finalModel"),
];

fn string(bytes: &[u8]) -> Option<String> {
    let (&tag, body) = bytes.split_first()?;
    match tag {
        1 => Some(body.iter().map(|&c| char::from(c)).collect()),
        0 if body.len() % 2 == 0 => String::from_utf16(
            &body
                .as_chunks::<2>()
                .0
                .iter()
                .map(|p| u16::from_le_bytes([p[0], p[1]]))
                .collect::<Vec<_>>(),
        )
        .ok(),
        _ => None,
    }
}
type Map = BTreeMap<String, String>;
fn snapshot(path: &Path) -> Result<Map> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    for entry in fs::read_dir(path).map_err(|e| e.to_string())? {
        let file = entry.map_err(|e| e.to_string())?;
        let name = file.file_name();
        let n = name.to_string_lossy();
        if (n == "CURRENT"
            || n.starts_with("MANIFEST-")
            || n.ends_with(".ldb")
            || n.ends_with(".log")
            || n.ends_with(".sst"))
            && file.file_type().map_err(|e| e.to_string())?.is_file()
        {
            fs::copy(file.path(), tmp.path().join(&name)).map_err(|e| e.to_string())?;
        }
    }
    let mut db = DB::open(
        tmp.path(),
        Options {
            create_if_missing: false,
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())?;
    let mut it = db.new_iter().map_err(|e| e.to_string())?;
    let mut map = Map::new();
    while let Some((key, value)) = it.next() {
        if let Some(raw) = [
            b"_http://tauri.localhost\0".as_slice(),
            b"_https://tauri.localhost\0",
        ]
        .into_iter()
        .find_map(|p| key.strip_prefix(p))
            && let Some(k) = string(raw)
            && let Some(v) = string(&value)
        {
            map.insert(k, v);
        }
    }
    Ok(map)
}
impl Preferences {
    pub(super) fn import(&mut self, root: &Path) -> Result<()> {
        if self.imported || self.temporary {
            return Ok(());
        }
        let path = Self::path(root)
            .with_file_name("EBWebView")
            .join("Default/Local Storage/leveldb");
        match fs::metadata(&path) {
            Ok(_) => self.apply_legacy(&snapshot(&path)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
        self.imported = true;
        Ok(())
    }
    fn apply_legacy(&mut self, m: &Map) {
        if m.is_empty() {
            return;
        }
        let on = |key: &str, default: bool| m.get(key).map_or(default, |s| s == "true");
        self.polish = m.get("uiLanguage").is_some_and(|s| s == "pl");
        self.light = m.get("theme").map_or(self.light, |s| s == "light");
        self.account = m.get("account").cloned().unwrap_or_default();
        self.adaptive = on("adaptive", true);
        self.teams = on("teams", true);
        self.voices = on("voices", false);
        self.polish_context = on("polishContext", true);
        self.metrics = on("showMetrics", false);
        self.auto_repair = on("autoRepair", true);
        self.analysis = on("analysis", true);
        self.use_qa = on("useQA", true);
        self.listen = on("listenHints", true);
        self.final_notes = on(
            "finalSummary",
            m.get("summaryTime").is_none_or(|v| v != "0"),
        );
        self.automatic = m.get("hintTime").is_none_or(|v| v != "0");
        self.auto_notes = m.get("summaryTime").is_none_or(|v| v != "0");
        self.lang_mode = m.get("langMode").cloned().unwrap_or_else(|| "auto".into());
        self.term_mode = m.get("termMode").cloned().unwrap_or_else(|| "auto".into());
        self.panel_width = m
            .get("panelWidth")
            .and_then(|v| v.parse().ok())
            .unwrap_or_default();
        self.hint_share = m
            .get("hintShare")
            .and_then(|v| v.parse::<f32>().ok())
            .unwrap_or(55.)
            / 100.;
        if let Some(ids) = m
            .get("devices")
            .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
        {
            self.ids = ids;
        }
        for (field, key) in [
            ("hint_prompt", "hintPrompt"),
            ("ask_prompt", "askPrompt"),
            ("final_prompt", "finalPrompt"),
            ("summary_prompt", "summaryPrompt"),
            ("hint_seconds", "hintTime"),
            ("summary_seconds", "summaryTime"),
            ("delay", "delay"),
        ] {
            self.fields.remove(field);
            if let Some(value) = m.get(key) {
                self.fields.insert(field.into(), value.clone());
            }
        }
        if m.contains_key("languages") || m.contains_key("keywords") {
            self.shared_vocabulary = Some((
                m.get("languages").cloned().unwrap_or_default(),
                m.get("keywords").cloned().unwrap_or_default(),
            ));
        }
        for account in ["", "personal", "work"] {
            let mut profile = Map::new();
            for service in ["openai", "gemini", "claude"] {
                if let Some(data) = m
                    .get(&format!("catalog.v1.{account}.{service}"))
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                {
                    for (list, kind) in [
                        ("ids", "analysis"),
                        ("speech", "speech"),
                        ("other", "other"),
                    ] {
                        for id in data[list]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                        {
                            if crate::notes::provider(id) == service {
                                self.catalog
                                    .entry(account.into())
                                    .or_default()
                                    .insert(id.into(), kind.into());
                            }
                        }
                    }
                }
            }
            for (name, key) in MODELS {
                if let Some(model) = m
                    .get(&format!("model.{account}.{key}"))
                    .or_else(|| m.get(key).filter(|_| account == self.account))
                {
                    profile.insert(name.into(), model.clone());
                }
            }
            for (key, fallback) in [
                ("memory_model", "hint_model"),
                ("ask_model", "hint_model"),
                ("final_model", "summary_model"),
            ] {
                if let Some(value) = profile.get(fallback).cloned() {
                    profile.entry(key.into()).or_insert(value);
                }
            }
            let v = if account.is_empty() { "local" } else { account };
            let vocabulary = |key: &str| m.get(&format!("vocabulary.{v}.{key}")).cloned();
            profile.insert(
                "languages".into(),
                vocabulary("languages").unwrap_or_else(|| "pl, en".into()),
            );
            self.glossary
                .insert(account.into(), vocabulary("keywords").unwrap_or_default());
            self.profiles.insert(account.into(), profile);
        }
        self.restore_profile();
    }
    pub(super) fn restore_profile(&mut self) {
        for (name, _) in MODELS.into_iter().chain([("languages", "languages")]) {
            self.fields.remove(name);
            if let Some(value) = self.profiles.get(&self.account).and_then(|p| p.get(name)) {
                self.fields.insert(name.into(), value.clone());
            }
        }
    }
    pub(super) fn remember_profile(&mut self) {
        let profile = self.profiles.entry(self.account.clone()).or_default();
        for (name, _) in MODELS.into_iter().chain([("languages", "languages")]) {
            if let Some(value) = self.fields.get(name) {
                profile.insert(name.into(), value.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DB, Options, Preferences, snapshot};
    #[test]
    #[ignore = "read a Windows Minuta profile selected with MINUTA_TEST_PROFILE"]
    fn installed_preferences() {
        let folder = std::path::PathBuf::from(std::env::var_os("MINUTA_TEST_PROFILE").unwrap());
        let keys = snapshot(&folder.join("EBWebView/Default/Local Storage/leveldb")).unwrap();
        assert!(
            keys.contains_key("account")
                || keys.contains_key("devices")
                || keys.contains_key("uiLanguage")
        );
        let mut p = Preferences::default();
        p.import(&folder.join("Spotkania")).unwrap();
        assert!(p.imported);
        if let Some(s) = keys.get("uiLanguage") {
            assert!(p.polish == (s == "pl"));
        }
        if let Some(s) = keys.get("account") {
            assert!(&p.account == s);
        }
        for (field, key) in super::MODELS {
            if let Some(k) = keys.get(&format!("model.{}.{key}", p.account)) {
                assert!(p.fields.get(field) == Some(k));
            }
        }
        println!("{} settings read from isolated snapshot", keys.len());
    }
    #[test]
    fn imports_profiles_and_unicode_from_an_independent_copy() {
        let dir = tempfile::tempdir().unwrap();
        {
            let mut db = DB::open(dir.path(), Options::default()).unwrap();
            for (k, v) in [
                ("account", "work"),
                ("uiLanguage", "pl"),
                ("model.work.writer", "model-a"),
                ("model.personal.writer", "model-b"),
                ("vocabulary.work.keywords", "Żółć"),
                ("hintShare", "65"),
            ] {
                let mut value = vec![0];
                value.extend(v.encode_utf16().flat_map(u16::to_le_bytes));
                db.put(
                    format!("_http://tauri.localhost\0\x01{k}").as_bytes(),
                    &value,
                )
                .unwrap();
            }
            db.flush().unwrap();
        }
        let mut p = Preferences::default();
        p.apply_legacy(&snapshot(dir.path()).unwrap());
        assert_eq!(p.glossary["work"], "Żółć");
        assert!(p.polish);
        assert_eq!(p.fields["summary_model"], "model-a");
        p.account = "personal".into();
        p.restore_profile();
        assert_eq!(p.fields["summary_model"], "model-b");
        assert_eq!(p.hint_share, 0.65);
    }
}
