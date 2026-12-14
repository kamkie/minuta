use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub type Result<T> = std::result::Result<T, String>;

#[derive(Serialize, Deserialize)]
pub struct Meeting {
    pub id: String,
    pub title: String,
    pub language: String,
    pub duration: u64,
    pub manual: String,
}

pub fn folder(root: &Path, id: &str) -> Result<PathBuf> {
    if id.len() != 17 || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Niepoprawny identyfikator spotkania.".into());
    }
    Ok(root.join(id))
}

fn message(e: io::Error) -> String {
    format!("Błąd pliku spotkania. {e}")
}

pub fn read(dir: &Path) -> Result<Meeting> {
    serde_json::from_slice(&fs::read(dir.join("meeting.json")).map_err(message)?)
        .map_err(|e| e.to_string())
}

pub fn replace(path: &Path, data: impl AsRef<[u8]>) -> Result<()> {
    let temp = path.with_extension("tmp");
    fs::write(&temp, data).map_err(message)?;
    fs::rename(temp, path).map_err(message)
}

pub fn save(dir: &Path, meeting: &Meeting) -> Result<()> {
    replace(
        &dir.join("meeting.json"),
        serde_json::to_vec_pretty(meeting).map_err(|e| e.to_string())?,
    )
}

pub fn list(root: &Path) -> Result<Vec<Meeting>> {
    let mut items: Vec<_> = fs::read_dir(root)
        .map_err(message)?
        .flatten()
        .filter_map(|entry| read(&entry.path()).ok())
        .filter(|m| folder(root, &m.id).is_ok())
        .collect();
    items.sort_by(|a, b| b.id.cmp(&a.id));
    Ok(items)
}

#[derive(Serialize)]
pub struct Document {
    costs: Option<crate::costs::Report>,
    summary: String,
    pub transcript: String,
}

pub fn document(dir: &Path) -> Result<Document> {
    let transcript = match fs::read_to_string(dir.join("transcript.txt")) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(message(e)),
    };
    Ok(Document {
        costs: crate::costs::Report::load(dir),
        summary: match fs::read_to_string(dir.join("summary.md")) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(message(e)),
        },
        transcript,
    })
}

pub fn export(dir: &Path) -> Result<Document> {
    let m = read(dir)?;
    let doc = document(dir)?;
    let date = chrono::NaiveDateTime::parse_from_str(&m.id, "%Y%m%d%H%M%S%3f")
        .map_err(|e| e.to_string())?;
    let mut text = format!(
        "# {}\n\n{} · {} min {} s\n\n",
        m.title,
        date.format("%d.%m.%Y %H:%M"),
        m.duration / 60000,
        m.duration / 1000 % 60
    );
    if let Some(report) = &doc.costs {
        text.push_str(&report.markdown());
    }
    if !m.manual.trim().is_empty() {
        text.push_str(&format!("## Moje notatki\n\n{}\n\n", m.manual.trim()));
    }
    if !doc.transcript.is_empty() {
        text.push_str(&format!(
            "{}\n\n## Transkrypcja\n\n{}\n",
            doc.summary, doc.transcript
        ));
    }
    replace(&dir.join("Minuta.md"), text)?;
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_meeting_ids() {
        let root = Path::new("root");
        assert!(folder(root, "20261214120000999").is_ok());
        assert!(folder(root, "..\\20261214120000").is_err());
        assert!(folder(root, "").is_err());
    }
}
