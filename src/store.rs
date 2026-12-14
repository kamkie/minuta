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

#[derive(Serialize, Deserialize)]
pub struct Question {
    pub at: String,
    pub model: String,
    pub question: String,
    pub answer: Option<String>,
    pub image: bool,
    pub after: bool,
    pub reply_to: Option<usize>,
}

pub fn questions(dir: &Path) -> Result<Vec<Question>> {
    match fs::read(dir.join("questions.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|_| "Nie można odczytać historii pytań z pliku questions.json.".to_owned()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(message(e)),
    }
}

pub fn save_questions(dir: &Path, entries: &[Question]) -> Result<()> {
    replace(
        &dir.join("questions.json"),
        serde_json::to_vec_pretty(entries).map_err(|e| e.to_string())?,
    )
}

// Keep the full history on disk and send a bounded excerpt for follow-ups.
pub fn question_context(
    entries: &[Question],
    reply_to: Option<usize>,
) -> Result<Vec<serde_json::Value>> {
    if let Some(i) = reply_to
        && entries.get(i).and_then(|q| q.answer.as_ref()).is_none()
    {
        return Err("Nie znaleziono wskazanej odpowiedzi w tym spotkaniu.".into());
    }
    let mut context = Vec::new();
    let mut remaining = 12000;
    for (index, entry) in entries.iter().enumerate().rev() {
        let Some(answer) = &entry.answer else {
            continue;
        };
        if reply_to.is_some_and(|target| index > target) {
            continue;
        }
        let question: String = entry.question.chars().take(remaining.min(1500)).collect();
        remaining -= question.chars().count();
        let answer: String = answer.chars().take(remaining.min(7000)).collect();
        remaining -= answer.chars().count();
        context.push(serde_json::json!({"question":question,"answer":answer}));
        if remaining < 500 || context.len() == 6 {
            break;
        }
    }
    context.reverse();
    Ok(context)
}

#[derive(Serialize)]
pub struct Document {
    costs: Option<crate::costs::Report>,
    pub summary: String,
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
    fn saved_questions_survive_reopening_and_context_stays_with_its_meeting() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("_scratch")
            .join(format!("questions-{}", std::process::id()));
        fs::create_dir(&base).unwrap();
        let a = base.join("a");
        let b = base.join("b");
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        assert!(questions(&a).unwrap().is_empty());
        let mut entries = Vec::new();
        for i in 0..10 {
            entries.push(Question {
                at: "2026-12-14T20:01:00+01:00".into(),
                model: "test".into(),
                question: format!("Pytanie {i}"),
                answer: Some(format!("Odpowiedź {i}")),
                image: i == 0,
                after: i > 0,
                reply_to: if i == 0 { None } else { Some(i - 1) },
            });
            save_questions(&a, &entries).unwrap();
        }
        let mut saved = questions(&a).unwrap();
        assert_eq!(saved.len(), 10);
        assert_eq!(saved[9].reply_to, Some(8));
        assert!(saved[0].image && saved[1].after);
        assert!(questions(&b).unwrap().is_empty());
        let recent = question_context(&saved, None).unwrap();
        assert_eq!(recent.len(), 6);
        assert_eq!(recent[5]["answer"], "Odpowiedź 9");
        assert_eq!(question_context(&saved, Some(0)).unwrap().len(), 1);
        saved[9].answer = None;
        assert!(question_context(&saved, Some(9)).is_err());
        saved[8].answer = Some("ę".repeat(20000));
        assert_eq!(
            question_context(&saved, None).unwrap().last().unwrap()["answer"]
                .as_str()
                .unwrap()
                .chars()
                .count(),
            7000
        );
        fs::write(b.join("questions.json"), b"invalid").unwrap();
        assert!(questions(&b).is_err());
        for dir in [a, b] {
            fs::remove_file(dir.join("questions.json")).unwrap();
            fs::remove_dir(dir).unwrap();
        }
        fs::remove_dir(base).unwrap();
    }
    #[test]
    fn only_meeting_ids() {
        let root = Path::new("root");
        assert!(folder(root, "20261214120000999").is_ok());
        assert!(folder(root, "..\\20261214120000").is_err());
        assert!(folder(root, "").is_err());
    }
}
