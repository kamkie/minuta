use crate::i18n::{self, Language};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

pub type Result<T> = std::result::Result<T, String>;

/// A Codex thread that outlives the recording. Minuta never deletes it.
#[derive(Clone, Debug, PartialEq)]
pub struct CodexThread {
    pub id: String,
    pub cwd: PathBuf,
    pub title: String,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Meeting {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub private_meeting: bool,
    pub id: String,
    pub title: String,
    pub language: String,
    #[serde(default)]
    pub context: String,
    pub duration: u64,
    pub manual: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_thread_cwd: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_thread_title: Option<String>,
}

impl Meeting {
    pub fn codex_thread(&self) -> Option<CodexThread> {
        // The ID becomes part of a link that Windows opens.
        let id = self.codex_thread_id.as_ref().filter(|id| {
            !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })?;
        Some(CodexThread {
            id: id.clone(),
            cwd: self.codex_thread_cwd.clone().unwrap_or_default(),
            title: self.codex_thread_title.clone().unwrap_or_default(),
        })
    }

    pub fn set_codex_thread(&mut self, thread: &CodexThread) {
        self.codex_thread_id = Some(thread.id.clone());
        self.codex_thread_cwd = Some(thread.cwd.clone());
        self.codex_thread_title = Some(thread.title.clone());
    }
}

pub fn folder(root: &Path, id: &str) -> Result<PathBuf> {
    if id.len() != 17 || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(crate::i18n::tr(
            "Invalid meeting ID.",
            "Niepoprawny identyfikator spotkania.",
        )
        .into());
    }
    Ok(root.join(id))
}

fn message(e: io::Error) -> String {
    localized_format!(
        crate::i18n::current(),
        "Meeting file error. {e}",
        "Błąd pliku spotkania. {e}"
    )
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

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnswerState {
    Open,
    Partial,
    Tentative,
    Unknown,
    Answered,
    Negative,
    Deferred,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct SpokenQuestion {
    // Minted for the agent tools. Survives rewording, status changes and merges.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub question_id: String,
    pub intent: String,
    pub text: String,
    pub sources: Vec<serde_json::Value>,
    pub state: AnswerState,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub known: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gaps: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<serde_json::Value>,
}

impl SpokenQuestion {
    pub fn pending(&self) -> bool {
        matches!(
            self.state,
            AnswerState::Open
                | AnswerState::Partial
                | AnswerState::Tentative
                | AnswerState::Unknown
        )
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Topic {
    pub title: String,
    pub status: TopicStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related: Vec<Highlight>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<SpokenQuestion>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub quote: String,
    // Preserve structured evidence, question and remaining gaps across upgrades.
    #[serde(flatten)]
    pub fields: serde_json::Map<String, serde_json::Value>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TopicStatus {
    Open,
    Covered,
    Deferred,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Decision,
    Action,
    Question,
    Deferred,
    Observation,
    Issue,
    Proposal,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Highlight {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub intent: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub entry_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subject: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub topic: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub replaces: String,
    // ID of the deferred question whose answer completes this action.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub follow_up: String,
    pub kind: Kind,
    pub text: String,
    pub turn_id: u64,
    pub quote: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub owner: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub deadline: String,
    /// Readings this entry replaced, oldest first, each with its own source.
    /// They belong to the entry, so a split, merge, Undo or save moves both.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub superseded: Vec<Highlight>,
}

impl Highlight {
    /// Repeats a statement apart from spacing and a final full stop. Signs,
    /// units and letter case can carry meaning, so they count as a change.
    pub fn restates(&self, old: &Highlight) -> bool {
        let words = |s: &str| {
            let text = s.split_whitespace().collect::<Vec<_>>().join(" ");
            text.trim_end_matches('.').to_owned()
        };
        words(&self.text) == words(&old.text)
            && (&self.owner, &self.deadline) == (&old.owner, &old.deadline)
    }

    /// The same statement from the same words, under any entry ID.
    pub fn same_reading(&self, other: &Highlight) -> bool {
        (self.turn_id, self.kind, &self.quote, &self.text)
            == (other.turn_id, other.kind, &other.quote, &other.text)
            && (&self.owner, &self.deadline) == (&other.owner, &other.deadline)
    }

    /// A later reading takes the place of this one. A restatement is the same
    /// reading. Anything else becomes history.
    pub fn supersede(&mut self, mut next: Highlight) {
        let same = next.restates(self);
        next.superseded = std::mem::take(&mut self.superseded);
        let earlier = std::mem::replace(self, next);
        if !same {
            self.superseded.push(earlier);
        }
    }

    /// Whether this reading can apply again, going by its own turn.
    pub fn stands(&self, rows: &[TranscriptTurn]) -> bool {
        rows.iter()
            .any(|r| r.turn_id == self.turn_id && r.restores(&self.quote))
    }

    /// Remove readings that another topic contributed. Returns false if
    /// nothing else is left that stands.
    pub fn disown(&mut self, foreign: &[Highlight], rows: &[TranscriptTurn]) -> bool {
        let theirs = |h: &Highlight| foreign.iter().any(|f| f.same_reading(h));
        self.superseded.retain(|h| !theirs(h));
        !theirs(self) || self.withdraw(|h| h.stands(rows))
    }

    /// Without its evidence the latest earlier reading that still stands
    /// applies again under the same entry ID. Returns false if there is none.
    pub fn withdraw(&mut self, stands: impl Fn(&Highlight) -> bool) -> bool {
        let mut earlier = loop {
            match self.superseded.pop() {
                Some(h) if stands(&h) => break h,
                Some(_) => {}
                None => return false,
            }
        };
        earlier.superseded = std::mem::take(&mut self.superseded);
        // A merge can have renumbered the entry since that reading.
        earlier.entry_id = std::mem::take(&mut self.entry_id);
        *self = earlier;
        true
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct MeetingTopics {
    #[serde(default)]
    pub goal: String,
    pub topics: Vec<Topic>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub highlights: Vec<Highlight>, // Legacy flat notes, folded into topics on load.
    #[serde(default)]
    pub memory: serde_json::Value,
}

pub fn topics(dir: &Path) -> Result<MeetingTopics> {
    match fs::read(dir.join("topics.json")) {
        // Earlier meetings saved the list directly.
        Ok(bytes) if bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'[') => {
            Ok(MeetingTopics {
                topics: serde_json::from_slice(&bytes).map_err(|e| e.to_string())?,
                ..Default::default()
            })
        }
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(MeetingTopics::default()),
        Err(e) => Err(message(e)),
    }
}

pub fn save_topics(dir: &Path, topics: &MeetingTopics) -> Result<()> {
    replace(
        &dir.join("topics.json"),
        serde_json::to_vec_pretty(topics).map_err(|e| e.to_string())?,
    )
}

pub fn validate_speaker(name: &str) -> Result<()> {
    if name.is_empty()
        || name.chars().count() > 100
        || name.chars().any(char::is_control)
        || name.contains('·')
        || crate::live::local(name)
        || name.ends_with("(?)")
    {
        return Err(crate::i18n::tr(
            "Enter the speaker’s name on one line.",
            "Podaj nazwę rozmówcy w jednym wierszu.",
        )
        .into());
    }
    Ok(())
}
pub fn relabel(text: &mut String, index: usize, expected: &str, name: &str) -> Result<()> {
    if !crate::live::local(name) {
        validate_speaker(name)?;
    }
    replace_label(text, index, expected, name, true)
}
fn replace_label(
    text: &mut String,
    index: usize,
    expected: &str,
    name: &str,
    raw: bool,
) -> Result<()> {
    let line = text
        .lines()
        .nth(index)
        .filter(|line| *line == expected.trim_end_matches('\r'))
        .ok_or(crate::i18n::tr(
            "This turn has changed. Select it again.",
            "Wypowiedź uległa zmianie. Wybierz ją ponownie.",
        ))?;
    let (stamp, rest) = line.split_once("] ").ok_or(crate::i18n::tr(
        "Missing timestamp.",
        "Brak czasu wypowiedzi.",
    ))?;
    let (old, _) = TranscriptTurn::split_body(rest)
        .filter(|(old, _)| {
            (!raw || crate::live::local(old) == crate::live::local(name)) && stamp.starts_with('[')
        })
        .ok_or(crate::i18n::tr(
            "Select another speaker’s turn.",
            "Wybierz wypowiedź rozmówcy.",
        ))?;
    let start = text
        .split_inclusive('\n')
        .take(index)
        .map(str::len)
        .sum::<usize>()
        + stamp.len()
        + 2;
    text.replace_range(start..start + old.len(), name);
    Ok(())
}

// A manually edited summary can have different line endings than the generated transcript.
pub struct TranscriptSection {
    pub start: usize,
    pub body: usize,
    pub language: Language,
    pub eol: &'static str,
}

pub fn transcript_heading(markdown: &str) -> Option<TranscriptSection> {
    markdown.rmatch_indices("## ").find_map(|(start, _)| {
        if start > 0 && !markdown[..start].ends_with('\n') {
            return None;
        }
        let section = &markdown[start..];
        let (heading, rest) = section.split_once('\n')?;
        let eol = if heading.ends_with('\r') {
            "\r\n"
        } else {
            "\n"
        };
        let language = [Language::English, Language::Polish]
            .into_iter()
            .find(|lang| heading.trim_end_matches('\r') == lang.heading())?;
        let turns = rest
            .strip_prefix("\r\n")
            .or_else(|| rest.strip_prefix('\n'))
            .unwrap_or(rest);
        let body = markdown.len() - turns.len();
        Some(TranscriptSection {
            start,
            body,
            language,
            eol,
        })
    })
}

pub fn relabel_group(
    text: &mut String,
    rows: &[TranscriptTurn],
    index: usize,
    expected: &str,
    name: &str,
) -> Result<Vec<usize>> {
    relabel(text, index, expected, name)?;
    let mut members = vec![index];
    if let Some(s) = rows.get(index).and_then(|r| r.resegment.as_ref()) {
        for (i, row) in rows.iter().enumerate() {
            if i != index && s.group.contains(&row.turn_id) {
                let line = text.lines().nth(i).unwrap_or_default().to_owned();
                relabel(text, i, &line, name)?;
                members.push(i);
            }
        }
    }
    Ok(members)
}

pub fn correct_saved(dir: &Path, index: usize, expected: &str, name: &str) -> Result<String> {
    let path = transcript_path(dir)?;
    let old = fs::read_to_string(&path).map_err(message)?;
    let mut new = old.clone();
    let rows = load_turns(dir, &old)?;
    let members = relabel_group(&mut new, &rows, index, expected, name)?;
    let mut next = rows.clone();
    for &i in &members {
        if let Some(row) = next.get_mut(i) {
            row.lock_speaker();
        }
    }
    let clear = rows != next;
    let export = dir.join("Minuta.md");
    let markdown = match fs::read_to_string(&export) {
        Ok(mut md) => {
            let section = transcript_heading(&md).ok_or(crate::i18n::tr(
                "No transcript in Minuta.md.",
                "Brak transkrypcji w Minuta.md.",
            ))?;
            let mut turns = md[section.body..].to_owned();
            let conflict = crate::i18n::tr(
                "The turn in Minuta.md differs from the transcript. Both files are unchanged.",
                "Wypowiedź w Minuta.md różni się od transkrypcji. Oba pliki pozostały bez zmian.",
            );
            let expanded = dialogue(&old, &rows);
            if expanded != old || members.len() > 1 {
                if turns.replace("\r\n", "\n")
                    != format!(
                        "{}\n",
                        section.language.transcript(&expanded).replace("\r\n", "\n")
                    )
                {
                    return Err(conflict.into());
                }
                let updated = dialogue(&new, &next);
                turns = section
                    .language
                    .transcript(&updated)
                    .replace("\r\n", "\n")
                    .replace('\n', section.eol);
                turns.push_str(section.eol);
            } else {
                replace_label(
                    &mut turns,
                    index,
                    &section.language.transcript(expected),
                    section.language.speaker(name),
                    false,
                )
                .map_err(|_| conflict)?;
            }
            md.replace_range(section.body.., &turns);
            Some(md)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(message(e)),
    };
    replace(&path, &new)?;
    if clear && let Err(e) = save_turns(dir, &next) {
        replace(&path, old)?;
        return Err(e);
    }
    if let Some(md) = markdown
        && let Err(e) = replace(&export, md)
    {
        replace(&path, old)?;
        if clear {
            save_turns(dir, &rows)?;
        }
        return Err(e);
    }
    Ok(new)
}

fn manual_section(value: &str, lang: Language) -> String {
    if value.trim().is_empty() {
        return String::new();
    }
    format!(
        "## {}\n\n{}\n\n",
        lang.text("My notes", "Moje notatki"),
        value.trim()
    )
}

// Patch just the user-owned block. Leave unrelated edits and the export language intact.
fn patch_manual(mut md: String, m: &Meeting, old: &str, new: &str) -> Option<String> {
    let eol = if md.contains("\r\n") { "\r\n" } else { "\n" };
    let marked = export_language(&md);
    let (lang, header) = [Language::English, Language::Polish]
        .into_iter()
        .filter(|lang| marked.is_none_or(|known| known == *lang))
        .find_map(|lang| {
            let header = export_header(m, lang).ok()?.replace('\n', eol);
            md.starts_with(&header).then_some((lang, header))
        })?;
    let block = |s: &str| {
        manual_section(s, lang)
            .replace("\r\n", "\n")
            .replace('\n', eol)
    };
    let before = block(old);
    let after = block(new);
    if before == after {
        return Some(md);
    }
    let sep = format!("{eol}{eol}");
    let mut rest = md.strip_prefix(&header)?;
    let cost_title = lang.text("## Estimated API cost", "## Szacowany koszt API");
    if rest.starts_with(cost_title) {
        let cost = rest.strip_prefix(cost_title)?.strip_prefix(&sep)?;
        let (items, body) = cost.split_once(&sep)?;
        if items.is_empty() || !items.lines().all(|l| l.starts_with("- ")) {
            return None;
        }
        rest = body;
    }
    if before.is_empty() && (rest.starts_with("## My notes") || rest.starts_with("## Moje notatki"))
    {
        return None;
    }
    let at = md.len() - rest.len();
    rest.strip_prefix(&before)?;
    md.replace_range(at..at + before.len(), &after);
    Some(md)
}

pub fn save_manual(dir: &Path, expected: &str, value: &str) -> Result<bool> {
    let mut meeting = read(dir)?;
    if meeting.manual != expected && meeting.manual != value {
        return Err(i18n::tr(
            "The notes changed in another window. Copy your draft before reopening.",
            "Notatki zmieniono w innym oknie. Skopiuj swoją wersję przed ponownym otwarciem.",
        )
        .into());
    }
    let path = dir.join("Minuta.md");
    let existing = match fs::read_to_string(&path) {
        Ok(md) => Some(md),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(message(e)),
    };
    let old = std::mem::replace(&mut meeting.manual, value.to_owned());
    save(dir, &meeting)?;
    let written = if let Some(md) = existing {
        let Some(updated) = patch_manual(md, &meeting, &old, value) else {
            return Ok(false);
        };
        replace(&path, updated)
    } else {
        export(dir).map(|_| ())
    };
    if let Err(e) = written {
        meeting.manual = old;
        save(dir, &meeting)?;
        return Err(e);
    }
    Ok(true)
}

pub fn rename_meeting(dir: &Path, title: &str) -> Result<()> {
    let title = title.trim();
    if title.is_empty() || title.chars().count() > 100 || title.chars().any(char::is_control) {
        return Err(crate::i18n::tr(
            "Enter a single-line title of up to 100 characters.",
            "Podaj tytuł w jednym wierszu, do 100 znaków.",
        )
        .into());
    }
    let mut meeting = read(dir)?;
    if title == meeting.title {
        return Ok(());
    }
    // Keep any hand edits to the exported note, including its line endings.
    let path = dir.join("Minuta.md");
    let updated = match fs::read_to_string(&path) {
        Ok(markdown) => {
            let rest = markdown
                .strip_prefix(&format!("# {}", meeting.title))
                .filter(|s| s.is_empty() || s.starts_with('\n') || s.starts_with("\r\n"))
                .ok_or(crate::i18n::tr(
                    "The heading in Minuta.md was edited outside Minuta. The title is unchanged.",
                    "Nagłówek Minuta.md zmieniono poza aplikacją. Tytuł pozostał bez zmian.",
                ))?;
            Some(format!("# {title}{rest}"))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(message(e)),
    };
    let old = std::mem::replace(&mut meeting.title, title.to_owned());
    save(dir, &meeting)?;
    if let Some(markdown) = updated
        && let Err(error) = replace(&path, markdown)
    {
        meeting.title = old;
        save(dir, &meeting)?;
        return Err(error);
    }
    Ok(())
}

// Opening files dominates a cold list. More readers stop helping beyond this.
const READERS: usize = 8;

pub fn list(root: &Path) -> Result<Vec<Meeting>> {
    let mut dirs: Vec<_> = fs::read_dir(root)
        .map_err(message)?
        .flatten()
        .map(|entry| entry.path())
        .collect();
    dirs.sort();
    let mut items = parallel(&dirs, READERS, |dir| {
        read(dir).ok().filter(|m| folder(root, &m.id).is_ok())
    });
    items.sort_by(|a, b| b.id.cmp(&a.id));
    Ok(items)
}

/// Map items on a few threads. Results keep the order of the input, whichever
/// thread finishes first.
fn parallel<T: Sync, R: Send>(
    items: &[T],
    workers: usize,
    map: impl Fn(&T) -> Option<R> + Sync,
) -> Vec<R> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let work = || {
        let mut found = vec![];
        loop {
            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(item) = items.get(i) else {
                return found;
            };
            if let Some(row) = map(item) {
                found.push((i, row));
            }
        }
    };
    let mut rows = std::thread::scope(|scope| {
        let jobs: Vec<_> = (0..workers.min(items.len()))
            .map(|_| scope.spawn(work))
            .collect();
        jobs.into_iter()
            .flat_map(|job| {
                job.join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect::<Vec<_>>()
    });
    rows.sort_by_key(|(i, _)| *i);
    rows.into_iter().map(|(_, row)| row).collect()
}

#[derive(Serialize, Deserialize)]
pub struct Question {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_topics: Option<[String; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub at: String,
    pub model: String,
    pub question: String,
    pub answer: Option<String>,
    pub image: bool,
    pub after: bool,
    pub reply_to: Option<usize>,
    #[serde(default)]
    pub in_note: bool,
    #[serde(default)]
    pub question_in_note: bool,
}

pub fn questions(dir: &Path) -> Result<Vec<Question>> {
    match fs::read(dir.join("questions.json")) {
        Ok(bytes) => {
            let mut entries: Vec<Question> = serde_json::from_slice(&bytes).map_err(|_| {
                crate::i18n::tr(
                    "Could not read question history from questions.json.",
                    "Nie można odczytać historii pytań z pliku questions.json.",
                )
                .to_owned()
            })?;
            // Legacy history is append-only, so the existing reply index is stable.
            for (index, entry) in entries.iter_mut().enumerate() {
                if entry.answer.is_none() && entry.request_id.is_none() {
                    entry.request_id = Some(format!("legacy-{index}"));
                }
            }
            Ok(entries)
        }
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

// A failed request may already have reserved a row before the provider returned.
pub fn reserve_question(entries: &mut Vec<Question>, question: Question) -> Result<usize> {
    if let Some(id) = &question.request_id
        && let Some(index) = entries
            .iter()
            .position(|q| q.request_id.as_ref() == Some(id))
    {
        let entry = &mut entries[index];
        if entry.answer.is_some()
            || entry.question != question.question
            || entry.reply_to != question.reply_to
            || entry.image != question.image
        {
            return Err(crate::i18n::tr(
                "The question has already been answered or has changed.",
                "Pytanie ma już odpowiedź lub uległo zmianie.",
            )
            .into());
        }
        entry.model = question.model;
        entry.after = question.after;
        return Ok(index);
    }
    entries.push(question);
    Ok(entries.len() - 1)
}

// Keep the full history on disk and send a bounded excerpt for follow-ups.
pub fn question_context(
    entries: &[Question],
    reply_to: Option<usize>,
) -> Result<Vec<serde_json::Value>> {
    if let Some(i) = reply_to
        && entries.get(i).and_then(|q| q.answer.as_ref()).is_none()
    {
        return Err(crate::i18n::tr(
            "Could not find that answer in this meeting.",
            "Nie znaleziono wskazanej odpowiedzi w tym spotkaniu.",
        )
        .into());
    }
    let mut context = Vec::new();
    let mut remaining = 12000;
    let mut parent = reply_to;
    for (index, entry) in entries.iter().enumerate().rev() {
        if reply_to.is_some() && parent != Some(index) {
            continue;
        }
        parent = entry.reply_to;
        let Some(answer) = &entry.answer else {
            continue;
        };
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Correction {
    #[serde(default)]
    pub vocabulary: bool,
    pub heard: String,
    pub likely: String,
    pub reason: String,
    pub confidence: f64,
    pub source: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TurnSpan {
    pub start: u64,
    pub end: u64,
    pub source: usize,
}

impl TurnSpan {
    pub fn cover(self, other: Self) -> Self {
        Self {
            start: self.start.min(other.start),
            end: self.end.max(other.end),
            source: self.source,
        }
    }

    fn clock(seconds: u64) -> String {
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    }

    pub fn end_time(self) -> String {
        Self::clock(self.end.div_ceil(1000))
    }

    pub fn range(self) -> String {
        format!("{}–{}", Self::clock(self.start / 1000), self.end_time())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpeakerPart {
    pub start: u64,
    pub speaker: String,
    pub text: String,
}

/// A live speaker edit keeps the prior label and split for Stop and recovery.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Attribution {
    pub speaker: String,
    pub previous: String,
    pub dialogue: Vec<SpeakerPart>,
}

/// The physical wording remains underneath this presentation layer. Every
/// member, including an empty one, points to the same ordered source IDs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Resegmentation {
    pub group: Vec<u64>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TranscriptTurn {
    // Archive exact earlier readings for existing citations. New evidence
    // still comes from the current transcript.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prior_evidence: Vec<String>,
    // Index into prior_evidence -> physical contributors to that reading.
    // A quote made on a joined caption can outlive the join (Undo).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub prior_groups: BTreeMap<usize, Vec<u64>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mixed_voices: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribution: Option<Attribution>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub speaker_locked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resegment: Option<Resegmentation>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub audio_file: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub private_audio: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<TurnSpan>,
    pub turn_id: u64,
    pub raw_text: String,
    pub display_text: String,
    pub correction: Option<Correction>,
    // Disjoint edits underlying one reversible correction, for audio repair.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub memory_edits: Vec<Correction>,
    // Individual vocabulary candidates travel with a combined live update
    // until the UI accepts it. Only the reversible text edit is archived.
    #[serde(skip)]
    pub correction_terms: Vec<String>,
    pub manual_edit: Option<String>,
    // The parent stays addressable by its original ID, audio span and raw quote.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dialogue: Vec<SpeakerPart>,
}

impl TranscriptTurn {
    pub fn new(turn_id: u64, text: &str) -> Self {
        Self {
            turn_id,
            span: None,
            prior_evidence: Vec::new(),
            prior_groups: BTreeMap::new(),
            mixed_voices: false,
            attribution: None,
            speaker_locked: false,
            resegment: None,
            audio_file: String::new(),
            private_audio: false,
            raw_text: text.into(),
            display_text: text.into(),
            correction: None,
            memory_edits: Vec::new(),
            correction_terms: Vec::new(),
            manual_edit: None,
            dialogue: Vec::new(),
        }
    }
    pub fn lock_speaker(&mut self) {
        self.dialogue.clear();
        self.attribution = None;
        self.speaker_locked = true;
    }

    pub fn named_split(&self) -> bool {
        self.dialogue
            .iter()
            .any(|part| !crate::speakers::automatic_label(&part.speaker))
    }

    pub fn attributes(&self, old: &Self) -> bool {
        self.attribution.is_some()
            && (self.attribution != old.attribution || self.dialogue != old.dialogue)
    }

    /// A voice can acquire a display name after Astra assigned its number.
    /// Only a binding on the turn itself supersedes that assignment; part-level
    /// voice names keep the split attribution undoable.
    pub fn active_attribution(&self, displayed: &str) -> Option<&Attribution> {
        self.attribution.as_ref().filter(|edit| {
            (!self.speaker_locked || !self.dialogue.is_empty())
                && (edit.speaker == displayed || crate::speakers::number(&edit.speaker).is_some())
        })
    }

    /// Apply a staged label only when this patch changes attribution. A later
    /// wording correction must respect the current live or manually edited label.
    pub fn patched_line(&self, old: &Self, line: &str) -> Option<String> {
        let (label, _) = Self::split_body(line)?;
        if self.attributes(old)
            && let Some(edit) = &self.attribution
        {
            let (stamp, _) = label.split_once("] ")?;
            return Some(format!("{stamp}] {} · {}", edit.speaker, self.visible()));
        }
        Some(format!("{label} · {}", self.visible()))
    }

    pub fn undo_attribution(&mut self) -> Option<String> {
        let edit = self.attribution.take()?;
        self.dialogue = edit.dialogue;
        Some(edit.previous)
    }

    // A user edit supersedes an outcome, while the original quote remains in history.
    pub fn supports_result(&self, quote: &str) -> bool {
        self.manual_edit
            .as_deref()
            .map_or_else(|| self.supports(quote), |s| s.contains(quote))
    }
    /// Whether a reading of this turn can apply again. A user edit can have
    /// taken its words away. A correction by the agent is for it to review.
    pub fn restores(&self, quote: &str) -> bool {
        self.visible().contains(quote) || self.supports_result(quote)
    }
    pub fn supports(&self, quote: &str) -> bool {
        self.raw_text.contains(quote)
            || self.evidence_text().contains(quote)
            || self.prior_evidence.iter().any(|text| text.contains(quote))
    }

    fn archive_reading(
        history: &mut Vec<String>,
        groups: &mut BTreeMap<usize, Vec<u64>>,
        text: &str,
        group: Option<&[u64]>,
    ) {
        let i = history
            .iter()
            .position(|old| old == text)
            .unwrap_or_else(|| {
                history.push(text.to_owned());
                history.len() - 1
            });
        if let Some(ids) = group {
            groups.entry(i).or_insert_with(|| ids.to_vec());
        }
    }

    // A revised source quotes what the user saw. Earlier evidence can
    // instead refer to the audio reading behind that presentation.
    fn archive_readings(&self, history: &mut Vec<String>, groups: &mut BTreeMap<usize, Vec<u64>>) {
        let group = self.resegment.as_ref().map(|s| s.group.as_slice());
        for text in [self.visible(), self.evidence_text()] {
            if !text.is_empty() && text != self.raw_text {
                Self::archive_reading(history, groups, text, group);
            }
        }
    }

    pub fn remember_evidence(&mut self) {
        let mut history = std::mem::take(&mut self.prior_evidence);
        let mut groups = std::mem::take(&mut self.prior_groups);
        self.archive_readings(&mut history, &mut groups);
        self.prior_evidence = history;
        self.prior_groups = groups;
    }

    pub fn edit_wording(&mut self, text: String) {
        if self.visible() != text {
            self.remember_evidence();
        }
        self.manual_edit = Some(text);
    }

    /// Keep the history of the current row even if the replacement was
    /// prepared against an earlier snapshot of the same physical turn.
    pub fn inherit_evidence(&mut self, old: &Self) {
        if self.visible() != old.visible() {
            old.archive_readings(&mut self.prior_evidence, &mut self.prior_groups);
        }
        for (i, text) in old.prior_evidence.iter().enumerate() {
            Self::archive_reading(
                &mut self.prior_evidence,
                &mut self.prior_groups,
                text,
                old.prior_groups.get(&i).map(Vec::as_slice),
            );
        }
    }

    pub fn unjoin(&mut self) {
        if self.resegment.is_none() {
            return;
        }
        self.remember_evidence();
        self.resegment = None;
        self.manual_edit = None;
        // A group audio reading lives in the overlay. Physical readings
        // from before the join still describe display_text.
        if self
            .correction
            .as_ref()
            .is_some_and(|c| c.source == "reinterpret" && c.likely != self.display_text)
        {
            self.correction = None;
        }
    }

    pub fn original_wording(&self, rows: &[Self]) -> String {
        let Some(s) = &self.resegment else {
            return self.raw_text.clone();
        };
        rows.iter()
            .filter(|r| s.group.contains(&r.turn_id))
            .map(|r| r.raw_text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn presentation_index(rows: &[Self], id: u64) -> Option<usize> {
        let i = rows.iter().position(|r| r.turn_id == id)?;
        if !rows[i].hidden() {
            return Some(i);
        }
        let group = &rows[i].resegment.as_ref()?.group;
        rows.iter()
            .position(|r| group.contains(&r.turn_id) && !r.hidden())
    }
    pub fn automatically_repaired(&self) -> bool {
        self.correction
            .as_ref()
            .is_some_and(|c| matches!(c.source.as_str(), "repair" | "proofread"))
    }
    pub fn short_reference(&self) -> bool {
        self.manual_edit.is_none()
            && self
                .correction
                .as_ref()
                .is_some_and(|c| c.source == "repair" && c.reason == "short_reference")
    }
    pub fn evidence_text(&self) -> &str {
        if self.resegment.is_some() {
            return self.visible();
        }
        if let Some(c) = &self.correction
            && c.source == "reference_spelling"
        {
            return &c.heard;
        }
        if self
            .correction
            .as_ref()
            .is_some_and(|c| matches!(c.source.as_str(), "reinterpret" | "repair" | "proofread"))
        {
            &self.display_text
        } else {
            &self.raw_text
        }
    }
    pub fn visible(&self) -> &str {
        self.manual_edit.as_deref().unwrap_or_else(|| {
            self.resegment
                .as_ref()
                .map_or(&self.display_text, |s| &s.text)
        })
    }

    pub fn hidden(&self) -> bool {
        self.resegment.is_some() && self.visible().is_empty()
    }

    /// Partition only the displayed words, never the underlying private or
    /// superseded text. A later edit can leave just the group interval known.
    pub fn timed_parts(&self, rows: &[Self]) -> Vec<(&str, TurnSpan)> {
        let valid = |row: &Self| row.span.filter(|s| s.start < s.end);
        let Some(join) = &self.resegment else {
            return valid(self)
                .map(|s| (self.visible(), s))
                .into_iter()
                .collect();
        };
        let mut group = Vec::new();
        for id in &join.group {
            let Some(row) = rows.iter().find(|r| r.turn_id == *id) else {
                return vec![];
            };
            let Some(span) = valid(row) else {
                return vec![];
            };
            if row.private_audio || row.resegment.as_ref().is_none_or(|s| s.group != join.group) {
                return vec![];
            }
            group.push((row, span));
        }
        // A resegment preserves the character sequence across moved cuts.
        // Match by position so repeated words keep their own recording times.
        let words =
            |c: &char| !c.is_whitespace() && !matches!(c, '.' | ',' | ':' | ';' | '?' | '!' | '…');
        let physical: Vec<_> = group
            .iter()
            .flat_map(|(row, span)| {
                row.display_text
                    .chars()
                    .filter(words)
                    .map(move |c| (c, *span))
            })
            .collect();
        let visible: Vec<_> = group
            .iter()
            .flat_map(|(row, _)| {
                let mut token_start = 0;
                row.visible().char_indices().filter_map(move |(at, c)| {
                    if c.is_whitespace() {
                        token_start = at + c.len_utf8();
                    }
                    words(&c).then_some((c, row.turn_id, token_start))
                })
            })
            .collect();
        // A later correction can change the length. Keep the matching ends
        // anchored and use the covered interval for the changed middle.
        let common = physical
            .iter()
            .zip(&visible)
            .take_while(|(a, b)| a.0.to_lowercase().eq(b.0.to_lowercase()))
            .count();
        let tail = physical
            .iter()
            .rev()
            .zip(visible.iter().rev())
            .take_while(|(a, b)| a.0.to_lowercase().eq(b.0.to_lowercase()))
            .count();
        let changed = physical
            .get(common..physical.len() - tail)
            .into_iter()
            .flatten()
            .map(|(_, span)| *span)
            .reduce(TurnSpan::cover)
            .or_else(|| {
                physical
                    .get(common.saturating_sub(1))
                    .map(|(_, span)| *span)
            });
        // A correction can cross a physical cut inside a word or number.
        // Give the whole token the interval of all its characters.
        let mut tokens = Vec::<(usize, TurnSpan)>::new();
        for (i, &(_, id, at)) in visible.iter().enumerate() {
            if id != self.turn_id {
                continue;
            }
            let from_start = (i < common).then(|| physical[i].1);
            let from_end = (i >= visible.len() - tail)
                .then(|| physical[physical.len() - (visible.len() - i)].1);
            let span = match (from_start, from_end) {
                (Some(a), Some(b)) => a.cover(b),
                (Some(s), _) | (_, Some(s)) => s,
                _ => match changed {
                    Some(s) => s,
                    None => return vec![],
                },
            };
            if let Some((token_start, interval)) = tokens.last_mut()
                && *token_start == at
            {
                *interval = interval.cover(span);
            } else {
                tokens.push((at, span));
            }
        }
        let mut parts = Vec::new();
        let mut start = 0;
        let mut current = None;
        for (at, span) in tokens {
            if let Some(previous) = current.replace(span)
                && previous != span
            {
                parts.push((&self.visible()[start..at], previous));
                start = at;
            }
        }
        if let Some(span) = current {
            parts.push((&self.visible()[start..], span));
        }
        parts
    }

    /// Keep word ownership across a correction confined to one speaker.
    pub fn reconcile_dialogue(&mut self, line: &str) {
        if self.dialogue.is_empty() || !self.parts(line).is_empty() {
            return;
        }
        let old: String = self.dialogue.iter().map(|p| p.text.as_str()).collect();
        let new = self.visible();
        let prefix: usize = old
            .split_inclusive(char::is_whitespace)
            .zip(new.split_inclusive(char::is_whitespace))
            .take_while(|(a, b)| a == b)
            .map(|(token, _)| token.len())
            .sum();
        let suffix: usize = old
            .split_inclusive(char::is_whitespace)
            .rev()
            .zip(new.split_inclusive(char::is_whitespace).rev())
            .take_while(|(a, b)| a == b)
            .map(|(token, _)| token.len())
            .sum();
        // Repeated tokens can put the same edit on either side of a boundary.
        // Keep a split only if both possible placements have the same owner.
        let overlap = (prefix + suffix).saturating_sub(old.len().min(new.len()));
        let end = old.len() - suffix + overlap;
        let prefix = prefix - overlap;
        let mut start = 0;
        for (i, part) in self.dialogue.iter().enumerate() {
            let stop = start + part.text.len();
            if start <= prefix && end <= stop {
                // Insertion exactly between speakers has no unique owner.
                if end - prefix == overlap
                    && new.len() > old.len()
                    && ((stop == end && stop < old.len()) || (start == prefix && start > 0))
                {
                    break;
                }
                let replacement = &new[start..new.len() - (old.len() - stop)];
                if stop < old.len() && !replacement.ends_with(char::is_whitespace) {
                    break;
                }
                self.dialogue[i].text = replacement.to_owned();
                break;
            }
            start = stop;
        }
        if self.parts(line).is_empty() {
            self.dialogue.clear();
            self.attribution = None;
        }
    }

    pub fn parts(&self, line: &str) -> &[SpeakerPart] {
        let Some(("Rozmówcy", words)) = line
            .split_once("] ")
            .and_then(|(_, tail)| tail.split_once(" · "))
        else {
            return &[];
        };
        if self.dialogue.len() < 2 || self.visible() != words {
            return &[];
        }
        let mut rest = words;
        for part in &self.dialogue {
            if (!crate::speakers::automatic_label(&part.speaker)
                && validate_speaker(&part.speaker).is_err())
                || part.text.trim().is_empty()
            {
                return &[];
            }
            let Some(tail) = rest.strip_prefix(&part.text) else {
                return &[];
            };
            rest = tail;
        }
        if rest.is_empty() { &self.dialogue } else { &[] }
    }

    pub fn dialogue_text(&self, line: &str, separator: &str) -> Option<String> {
        let parts = self.parts(line);
        (!parts.is_empty()).then(|| {
            parts
                .iter()
                .map(|p| {
                    format!(
                        "[{:02}:{:02}] {} · {}",
                        p.start / 60000,
                        p.start / 1000 % 60,
                        p.speaker,
                        p.text.trim()
                    )
                })
                .collect::<Vec<_>>()
                .join(separator)
        })
    }
    pub fn split_body(body: &str) -> Option<(&str, &str)> {
        body.split_once(" · ")
            .or_else(|| body.strip_suffix(" ·").map(|label| (label, "")))
    }
    pub fn words(line: &str) -> &str {
        Self::split_body(line).map_or(line, |(_, s)| s)
    }
    pub fn legacy(text: &str) -> Vec<Self> {
        text.lines()
            .enumerate()
            .map(|(i, l)| Self::new(i as u64 + 1, Self::words(l)))
            .collect()
    }
}

/// Expand dialogue for readers, keeping the on-disk alignment key one line per ASR turn.
pub fn dialogue(text: &str, rows: &[TranscriptTurn]) -> String {
    if !rows.iter().any(|r| !r.dialogue.is_empty() || r.hidden()) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split_inclusive('\n').enumerate() {
        if rows.get(i).is_some_and(TranscriptTurn::hidden) {
            continue;
        }
        let body = line.trim_end_matches(['\r', '\n']);
        let sep = if line.ends_with("\r\n") { "\r\n" } else { "\n" };
        if let Some(expanded) = rows.get(i).and_then(|r| r.dialogue_text(body, sep)) {
            out.push_str(&expanded);
            out.push_str(&line[body.len()..]);
        } else {
            out.push_str(line)
        }
    }
    if !text.ends_with('\n') && out.ends_with('\n') {
        out.pop();
        if out.ends_with('\r') {
            out.pop();
        }
    }
    out
}

pub fn save_turns(dir: &Path, turns: &[TranscriptTurn]) -> Result<()> {
    replace(
        &dir.join("turns.json"),
        serde_json::to_vec(turns).map_err(|e| e.to_string())?,
    )
}

pub fn load_turns(dir: &Path, text: &str) -> Result<Vec<TranscriptTurn>> {
    let mut turns: Vec<TranscriptTurn> = match fs::read(dir.join("turns.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("turns.json: {e}"))?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(TranscriptTurn::legacy(text)),
        Err(e) => return Err(message(e)),
    };
    if turns.len() != text.lines().count() {
        // A recovery file or an externally replaced transcript is authoritative.
        return Ok(TranscriptTurn::legacy(text));
    }
    for (row, line) in turns.iter_mut().zip(text.lines()) {
        let words = TranscriptTurn::words(line);
        if row.visible() != words {
            row.edit_wording(words.to_owned());
        }
        row.reconcile_dialogue(line);
    }
    Ok(turns)
}

#[derive(Serialize)]
pub struct Document {
    pub turns: Vec<TranscriptTurn>,
    pub costs: Option<crate::costs::Report>,
    pub summary: String,
    pub transcript: String,
}

// Use the highest recovery number even if an older file was removed.
fn latest_recovery(dir: &Path) -> Result<u64> {
    let mut latest = 0;
    for entry in fs::read_dir(dir).map_err(message)? {
        let name = entry.map_err(message)?.file_name();
        if let Some(number) = name
            .to_str()
            .and_then(|s| s.strip_prefix("transcript.recovered-"))
            .and_then(|s| s.strip_suffix(".txt"))
            .and_then(|s| s.parse::<u64>().ok())
            && name == std::ffi::OsStr::new(&format!("transcript.recovered-{number}.txt"))
        {
            latest = latest.max(number);
        }
    }
    Ok(latest)
}

pub fn transcript_path(dir: &Path) -> Result<PathBuf> {
    Ok(match latest_recovery(dir)? {
        0 => dir.join("transcript.txt"),
        n => dir.join(format!("transcript.recovered-{n}.txt")),
    })
}

pub fn recover_transcript(dir: &Path, text: &str) -> Result<String> {
    let n = latest_recovery(dir)?.checked_add(1).ok_or(crate::i18n::tr(
        "No available backup filename.",
        "Brak wolnej nazwy kopii.",
    ))?;
    let name = format!("transcript.recovered-{n}.txt");
    replace(&dir.join(&name), text)?;
    Ok(name)
}

/// Bytes of the saved note, which need not be valid text after an edit.
pub fn saved_summary(dir: &Path) -> Result<Vec<u8>> {
    match fs::read(dir.join("summary.md")) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        result => result.map_err(message),
    }
}

/// Save a generated note under a new name, without touching any other file.
pub fn keep_generated(dir: &Path, text: &str) -> Result<String> {
    use std::io::Write;
    for n in 1..10_000 {
        let name = format!("summary.generated-{n}.md");
        match fs::File::create_new(dir.join(&name)) {
            Ok(mut file) => {
                file.write_all(text.as_bytes()).map_err(message)?;
                return Ok(name);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(message(e)),
        }
    }
    Err(crate::i18n::tr("No available backup filename.", "Brak wolnej nazwy kopii.").into())
}

/// Preserve labels and line endings, including mixed CRLF/LF after resume.
pub fn physical_text<'a>(text: &str, rows: impl Iterator<Item = &'a TranscriptTurn>) -> String {
    let mut out = String::new();
    for (line, row) in text.split_inclusive('\n').zip(rows) {
        let body = line.trim_end_matches(['\r', '\n']);
        if let Some((label, _)) = TranscriptTurn::split_body(body) {
            if let Some((stamp, name)) = label.split_once("] ")
                && let Some(edit) = row.active_attribution(name)
            {
                out.push_str(stamp);
                out.push_str("] ");
                out.push_str(&edit.previous);
            } else {
                out.push_str(label);
            }
            out.push_str(" · ");
        }
        out.push_str(if row.resegment.is_some() || row.attribution.is_some() {
            &row.raw_text
        } else {
            row.visible()
        });
        out.push_str(&line[body.len()..]);
    }
    out
}

pub fn keep_original(dir: &Path, text: &str) -> Result<()> {
    use std::io::Write;
    match fs::File::create_new(dir.join("transcript-original.txt")) {
        Ok(mut file) => file.write_all(text.as_bytes()).map_err(message),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(message(e)),
    }
}

pub fn document(dir: &Path) -> Result<Document> {
    let transcript = match fs::read_to_string(transcript_path(dir)?) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(message(e)),
    };
    let mut turns = load_turns(dir, &transcript)?;
    if turns
        .iter()
        .any(|r| r.span.is_none() || r.audio_file.is_empty())
    {
        crate::quality::restore_spans(dir, &transcript, &mut turns);
    }
    Ok(Document {
        turns,
        costs: crate::costs::Report::load(dir),
        summary: match fs::read_to_string(dir.join("summary.md")) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(message(e)),
        },
        transcript,
    })
}

const NOTE_START: &str = "<!-- minuta:answers -->";
const NOTE_END: &str = "<!-- /minuta:answers -->";

pub fn final_material(dir: &Path, doc: &Document, glossary: &[String]) -> Result<String> {
    let m = read(dir)?;
    let mut material = format!(
        "Tytuł: {}\nJęzyki: {}\nKontekst: {}\nSłownik: {}\n\nNotatka robocza:\n{}\n\nNotatki użytkownika:\n{}\n",
        m.title,
        m.language,
        m.context,
        glossary.join(", "),
        doc.summary,
        m.manual
    );
    for (i, q) in questions(dir)?.iter().enumerate() {
        if q.question_in_note {
            material.push_str(&format!("\nWybrane pytanie {}:\n{}\n", i + 1, q.question));
        }
        if q.in_note
            && let Some(answer) = &q.answer
        {
            material.push_str(&format!(
                "\nWybrana odpowiedź asystenta {}:\n{answer}\n",
                i + 1
            ));
        }
    }
    material.push_str("\nTranskrypcja spotkania:\n");
    material.push_str(&crate::notes::timed_speech(&doc.transcript, &doc.turns, 0));
    Ok(material)
}

fn answer_section(entries: &[Question], lang: Language) -> String {
    let questions = entries
        .iter()
        .filter(|q| q.question_in_note)
        .map(|q| q.question.trim())
        .filter(|s| !s.is_empty())
        .map(|s| format!("- {}", s.lines().collect::<Vec<_>>().join(" ")))
        .collect::<Vec<_>>();
    let answers = entries
        .iter()
        .filter(|q| q.in_note)
        .filter_map(|q| q.answer.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.lines()
                .map(|line| format!("> {line}"))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect::<Vec<_>>();
    let mut sections = Vec::new();
    if !questions.is_empty() {
        sections.push(format!(
            "## {}\n\n{}",
            lang.text("Selected questions", "Wybrane pytania"),
            questions.join("\n")
        ));
    }
    if !answers.is_empty() {
        sections.push(format!(
            "## {}\n\n{}",
            lang.text("Selected answers", "Wybrane odpowiedzi"),
            answers.join("\n\n")
        ));
    }
    if sections.is_empty() {
        return String::new();
    }
    format!("{NOTE_START}\n{}\n{NOTE_END}\n\n", sections.join("\n\n"))
}

// Patch only the generated answers, preserving any edits made outside this section.
fn patch_answers(mut markdown: String, old: &str, new: &str) -> Result<String> {
    let transcript = transcript_heading(&markdown);
    let eol = if let Some((_, tail)) = markdown.split_once(NOTE_START) {
        if tail.starts_with("\r\n") {
            "\r\n"
        } else {
            "\n"
        }
    } else if let Some(section) = &transcript {
        section.eol
    } else if markdown.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let new = new.replace('\n', eol);
    if markdown.contains(NOTE_START) || markdown.contains(NOTE_END) {
        let old = old.replace('\n', eol);
        if old.is_empty() || !markdown.contains(&old) {
            return Err(crate::i18n::tr("The questions and answers in Minuta.md were edited manually. Your edits have been preserved.", "Sekcja pytań i odpowiedzi w Minuta.md została zmieniona ręcznie. Zachowałem jej treść.").into());
        }
        return Ok(markdown.replacen(&old, &new, 1));
    }
    if let Some(section) = transcript {
        markdown.insert_str(section.start, &new);
    } else if !new.is_empty() {
        markdown.push_str(&format!("{eol}{eol}{new}"));
    }
    Ok(markdown)
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NotePart {
    Question,
    Answer,
}

impl NotePart {
    fn flag(self, entry: &mut Question) -> &mut bool {
        match self {
            Self::Question => &mut entry.question_in_note,
            Self::Answer => &mut entry.in_note,
        }
    }
}

pub fn export_language(md: &str) -> Option<Language> {
    if let Some((_, section)) = md.split_once(NOTE_START) {
        let heading = section.trim_start();
        if heading.starts_with("## Wybrane ") {
            return Some(Language::Polish);
        }
        if heading.starts_with("## Selected ") {
            return Some(Language::English);
        }
    }
    if let Some(section) = transcript_heading(md) {
        return Some(section.language);
    }
    md.lines().find_map(|line| match line {
        "## Estimated API cost" | "## My notes" => Some(Language::English),
        "## Szacowany koszt API" | "## Moje notatki" => Some(Language::Polish),
        _ => None,
    })
}

pub fn set_note_selection(dir: &Path, index: usize, part: NotePart, selected: bool) -> Result<()> {
    let mut entries = questions(dir)?;
    let entry = entries.get_mut(index).ok_or(crate::i18n::tr(
        "No such question in this meeting.",
        "Brak pytania w tym spotkaniu.",
    ))?;
    let content = match part {
        NotePart::Answer => entry.answer.as_deref().unwrap_or_default(),
        NotePart::Question => &entry.question,
    };
    if content.trim().is_empty() {
        return Err(crate::i18n::tr("No content to add.", "Brak treści do dodania.").into());
    }
    if *part.flag(entry) == selected {
        return Ok(());
    }
    let path = dir.join("Minuta.md");
    let saved = fs::read_to_string(&path);
    let lang = saved
        .as_deref()
        .ok()
        .and_then(export_language)
        .unwrap_or_else(i18n::current);
    let old = answer_section(&entries, lang);
    *part.flag(&mut entries[index]) = selected;
    let new = answer_section(&entries, lang);
    let markdown = match saved {
        Ok(text) => patch_answers(text, &old, &new)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => render_export(dir, &document(dir)?, &new)?,
        Err(e) => return Err(message(e)),
    };
    save_questions(dir, &entries)?;
    if let Err(e) = replace(&path, markdown) {
        *part.flag(&mut entries[index]) = !selected;
        save_questions(dir, &entries)?;
        return Err(e);
    }
    Ok(())
}

fn export_header(m: &Meeting, lang: Language) -> Result<String> {
    let date = chrono::NaiveDateTime::parse_from_str(&m.id, "%Y%m%d%H%M%S%3f")
        .map_err(|e| e.to_string())?;
    Ok(format!(
        "# {}\n\n{} · {} min {} s\n\n",
        m.title,
        date.format(lang.text("%Y-%m-%d %H:%M", "%d.%m.%Y %H:%M")),
        m.duration / 60000,
        m.duration / 1000 % 60
    ))
}
fn render_export(dir: &Path, doc: &Document, answers: &str) -> Result<String> {
    let lang = i18n::current();
    let m = read(dir)?;
    let mut text = export_header(&m, lang)?;
    if let Some(report) = &doc.costs {
        text.push_str(&report.markdown(lang));
    }
    text.push_str(&manual_section(&m.manual, lang));
    if !doc.summary.is_empty() {
        text.push_str(&format!("{}\n\n", doc.summary));
    }
    if doc.summary.is_empty()
        && let Ok(board) = topics(dir)
    {
        let mut lines = String::new();
        for topic in &board.topics {
            let status = match topic.status {
                TopicStatus::Open => lang.text("Open", "Otwarte"),
                TopicStatus::Deferred => lang.text("Later", "Później"),
                TopicStatus::Covered => lang.text("Covered", "Omówione"),
            };
            lines.push_str(&format!("- **{}** ({status})\n", topic.title));
            if !topic.detail.is_empty() && topic.detail != topic.title {
                lines.push_str(&format!("  - {}\n", topic.detail));
            }
            for h in &topic.related {
                let info = [h.owner.as_str(), h.deadline.as_str()]
                    .into_iter()
                    .filter(|v| !v.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                if h.text != topic.title && h.text != topic.detail {
                    lines.push_str(&format!("  - {}\n", h.text));
                }
                if !info.is_empty() {
                    lines.push_str(&format!("  - {info}\n"));
                }
            }
        }
        for h in &board.highlights {
            lines.push_str(&format!("- {}\n", h.text));
        }
        if !lines.is_empty() {
            text.push_str(&format!(
                "## {}\n\n{lines}\n",
                lang.text("Live notes", "Notatki na żywo")
            ));
        }
    }
    text.push_str(answers);
    if !doc.transcript.is_empty() {
        text.push_str(&format!(
            "{}\n\n{}\n",
            lang.heading(),
            lang.transcript(&dialogue(&doc.transcript, &doc.turns))
        ));
    }
    Ok(text)
}

pub const NOTE_MARKER: &str = "<!-- minuta:note -->";
pub const DETAIL_MARKER: &str = "<!-- minuta:details -->";

pub fn note_parts(text: &str) -> (&str, &str) {
    // A provider can put whole sections (e.g. tables) before the marker.
    // Keep the introductory passage intact and move those sections with the details.
    let intro = text
        .split_once(DETAIL_MARKER)
        .map_or(text, |(first, _)| first);
    if intro.contains(NOTE_MARKER) || intro.trim_start().starts_with("## TL;DR") {
        return (
            intro.trim(),
            text.split_once(DETAIL_MARKER)
                .map_or("", |(_, tail)| tail.trim()),
        );
    }
    if intro.split_whitespace().count() > 100
        && let Some((i, _)) = intro.match_indices("\n##").find(|(i, _)| *i > 200)
    {
        return (text[..i].trim(), text[i..].trim());
    }
    if let Some((head, tail)) = text.split_once(DETAIL_MARKER)
        && !head.trim().is_empty()
        && !tail.trim().is_empty()
    {
        return (head.trim(), tail.trim());
    }
    (text.trim(), "")
}

pub fn note_layers(overview: &str) -> (&str, &str) {
    if let Some((short, body)) = overview.split_once(NOTE_MARKER) {
        (short.trim(), body.trim())
    } else if let Some((title, body)) = overview.split_once('\n')
        && title.trim() == "## TL;DR"
        && let Some((i, _)) = body.match_indices("\n##").next()
    {
        let start = title.len() + 1 + i;
        (overview[..start].trim(), overview[start..].trim())
    } else {
        (overview, "")
    }
}

pub fn export_overview(dir: &Path, text: &str) -> Result<std::path::PathBuf> {
    use std::io::Write;
    let (overview, _) = note_parts(text);
    let overview = overview.replace(NOTE_MARKER, "");
    if overview
        .trim()
        .trim_start_matches("## TL;DR")
        .trim()
        .is_empty()
    {
        return Err(crate::i18n::tr("No summary.", "Brak podsumowania.").into());
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(message)?;
    writeln!(tmp, "{overview}").map_err(message)?;
    let path = dir.join(format!(
        "Note-{}.md",
        chrono::Local::now().format("%Y%m%d-%H%M%S-%f")
    ));
    tmp.persist_noclobber(&path).map_err(|e| message(e.error))?;
    Ok(path)
}

pub fn export(dir: &Path) -> Result<Document> {
    let doc = document(dir)?;
    let section = answer_section(&questions(dir)?, i18n::current());
    replace(&dir.join("Minuta.md"), render_export(dir, &doc, &section)?)?;
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meeting_list_is_newest_first_whichever_reader_finishes_first() {
        let root = tempfile::tempdir().unwrap();
        let ids: Vec<_> = (0..40).map(|n| format!("202501020304050{n:02}")).collect();
        for id in &ids {
            let dir = root.path().join(id);
            fs::create_dir(&dir).unwrap();
            let meeting = Meeting {
                id: id.clone(),
                title: format!("Meeting {id}"),
                ..Default::default()
            };
            save(&dir, &meeting).unwrap();
        }
        fs::create_dir(root.path().join("unfinished")).unwrap();
        fs::write(root.path().join(&ids[3]).join("meeting.json"), "{").unwrap();
        let expected: Vec<_> = ids.iter().rev().filter(|id| **id != ids[3]).collect();
        for _ in 0..5 {
            let meetings = list(root.path()).unwrap();
            assert_eq!(meetings.iter().map(|m| &m.id).collect::<Vec<_>>(), expected);
        }
        assert!(list(&root.path().join("missing")).is_err());
        assert!(list(&root.path().join(&ids[3])).unwrap().is_empty());
    }

    #[test]
    fn parallel_readers_are_bounded_and_keep_the_input_order() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (active, peak) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let rows = parallel(&(0..24).collect::<Vec<u64>>(), READERS, |&n| {
            peak.fetch_max(active.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            // Later items finish first.
            std::thread::sleep(std::time::Duration::from_millis(24 - n));
            active.fetch_sub(1, Ordering::SeqCst);
            (n % 5 != 0).then_some(n)
        });
        assert_eq!(rows, (0..24).filter(|n| n % 5 != 0).collect::<Vec<_>>());
        assert!((2..=READERS).contains(&peak.load(Ordering::SeqCst)));
    }
    #[test]
    fn manual_export_round_trip_preserves_external_edits_and_line_endings() {
        let meeting = Meeting {
            private_meeting: false,
            id: "20260101000000000".into(),
            title: "Session".into(),
            duration: 60000,
            language: "pl".into(),
            context: String::new(),
            manual: String::new(),
            ..Default::default()
        };
        let header = "# Session\r\n\r\n01.01.2026 00:00 · 1 min 0 s\r\n\r\n## Szacowany koszt API\r\n\r\n- 0.02 USD\r\n\r\n";
        let original = format!("{header}## TL;DR\r\n\r\nEdited outside Minuta.\r\n");
        let patch = |text, old: &str, new: &str| patch_manual(text, &meeting, old, new);
        for lang in [Language::Polish, Language::English] {
            let bare = export_header(&meeting, lang).unwrap();
            assert!(export_language(&bare).is_none());
            assert_eq!(
                patch(bare.clone(), "", "Draft").unwrap(),
                bare + &manual_section("Draft", lang)
            );
        }
        assert!(
            patch(
                original.replace("# Session", "# Session\r\n\r\nExternal paragraph"),
                "",
                "Note"
            )
            .is_none()
        );
        assert!(patch(original.replace("- 0.02 USD", "External edit"), "", "Note").is_none());
        let first = patch(original.clone(), "", "Plan\nReview").unwrap();
        assert!(first.contains("## Moje notatki\r\n\r\nPlan\r\nReview"));
        assert!(patch(first.clone(), "Other", "Replacement").is_none());
        let next = patch(first, "Plan\nReview", "Decision").unwrap();
        assert_eq!(patch(next, "Decision", "").unwrap(), original);
    }
    #[test]
    fn short_takeaway_and_practical_note_stay_together_in_the_note_export() {
        let short = "## TL;DR\n\nThe rollout is ready.";
        let body = format!(
            "### Outcome\n{}\n### Next step\nVerify Friday.",
            "Evidence. ".repeat(120)
        );
        let input = format!("{short}\n{NOTE_MARKER}\n{body}\n{DETAIL_MARKER}\n### Logs");
        let (note, details) = note_parts(&input);
        assert_eq!(note_layers(note), (short, body.as_str()));
        assert_eq!(details, "### Logs");
        let dir = tempfile::tempdir().unwrap();
        let path = export_overview(dir.path(), &input).unwrap();
        assert!(
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("Note-")
        );
        let exported = fs::read_to_string(path).unwrap();
        assert!(exported.contains(short) && exported.contains("Verify Friday."));
        assert!(!exported.contains("Logs") && !exported.contains(NOTE_MARKER));
        let missing = input.replace(NOTE_MARKER, "");
        assert_eq!(note_layers(note_parts(&missing).0), (short, body.as_str()));
        assert_eq!(note_layers("Old note"), ("Old note", ""));
    }

    #[test]
    fn overview_and_explicit_replies_keep_their_own_context() {
        let note = "Decide Friday.\n<!-- minuta:details -->\nEvidence at 09:00.";
        assert_eq!(note_parts(note), ("Decide Friday.", "Evidence at 09:00."));
        let dir = tempfile::tempdir().unwrap();
        let output = export_overview(dir.path(), note).unwrap();
        let intro = "A result. ".repeat(32);
        let long = format!(
            "{intro}\n### Actions\n{}\n{DETAIL_MARKER}\n### Evidence",
            "More ".repeat(90)
        );
        let (compact, details) = note_parts(&long);
        assert_eq!(compact, intro.trim());
        assert!(details.contains("### Actions") && details.contains("### Evidence"));
        assert_eq!(fs::read_to_string(output).unwrap(), "Decide Friday.\n");
        let q = |s: &str, parent: Option<usize>| {
            serde_json::from_value::<Question>(serde_json::json!({
            "at":"now","model":"test","question":s,"answer":"yes","after":false,"image":false,"reply_to":parent
        })).unwrap()
        };
        let history = [q("start", None), q("elsewhere", None), q("follow", Some(0))];
        let c = question_context(&history, Some(2)).unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!(c[0]["question"], "start");
        assert_eq!(c[1]["question"], "follow");
        let mut interrupted = Vec::from(history);
        interrupted[2].answer = None;
        interrupted.push(q("resume", Some(2)));
        let c = question_context(&interrupted, Some(3)).unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!(c[0]["question"], "start");
        assert_eq!(c[1]["question"], "resume");
    }

    #[test]
    fn insert_answers_before_a_compact_transcript_in_either_language() {
        for heading in ["## Transcript", "## Transkrypcja"] {
            let body = format!("{heading}\n[00:02] Ewa · Test\n");
            let md = format!("Intro\r\n{body}");
            let patched = patch_answers(md, "", "Answer\n\n").unwrap();
            assert_eq!(patched, format!("Intro\r\nAnswer\n\n{body}"));
            let section = transcript_heading(&patched).unwrap();
            assert_eq!(&patched[section.body..], "[00:02] Ewa · Test\n");
        }
    }

    #[test]
    fn muted_corrections_keep_both_export_languages_in_sync() {
        for (heading, language) in [
            ("Transcript", crate::i18n::Language::English),
            ("Transkrypcja", crate::i18n::Language::Polish),
        ] {
            let folder = tempfile::tempdir().unwrap();
            let dir = folder.path();
            let mut raw = "[00:01] Ja · Test".to_string();
            fs::write(dir.join("transcript.txt"), &raw).unwrap();
            let md = dir.join("Minuta.md");
            fs::write(
                &md,
                format!("## {heading}\n\n{}", language.transcript(&raw)),
            )
            .unwrap();
            for label in [crate::live::MUTED, crate::live::COMMAND, "Ja"] {
                raw = correct_saved(dir, 0, &raw, label).unwrap();
                assert_eq!(
                    fs::read_to_string(&md).unwrap(),
                    format!("## {heading}\n\n{}", language.transcript(&raw))
                );
            }
        }
    }

    #[test]
    fn english_speaker_edits_keep_the_archive_and_spoken_words_intact() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let raw = "[00:01] Ja · Ja · test\r\n[00:02] Rozmówcy · [niepotwierdzone] Rozmówcy";
        fs::write(dir.join("transcript.txt"), raw).unwrap();
        let md = "## My notes\r\n\r\nJa\r\n\r\n## Transcript\n\n[00:01] Me · Ja · test\n[00:02] Others · [unconfirmed] Rozmówcy\n";
        fs::write(dir.join("Minuta.md"), md).unwrap();
        let updated = correct_saved(dir, 1, raw.lines().nth(1).unwrap(), "Ewa").unwrap();
        assert_eq!(updated, raw.replacen("Rozmówcy", "Ewa", 1));
        assert_eq!(
            fs::read_to_string(dir.join("Minuta.md")).unwrap(),
            md.replace("Others", "Ewa")
        );
        correct_saved(dir, 1, updated.lines().nth(1).unwrap(), "Rozmówcy").unwrap();
        assert_eq!(fs::read_to_string(dir.join("Minuta.md")).unwrap(), md);
    }

    #[test]
    fn topics_and_corrections_survive_reopening_recovered_transcripts() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("_scratch")
            .join(format!("topics-{}", chrono::Utc::now().timestamp_micros()));
        fs::create_dir(&dir).unwrap();
        assert!(topics(&dir).unwrap().topics.is_empty());
        fs::write(dir.join("topics.json"), r#"{"topics":[]}"#).unwrap();
        assert!(topics(&dir).unwrap().goal.is_empty());
        fs::write(
            dir.join("topics.json"),
            r#"[{"title":"Testy","status":"deferred"}]"#,
        )
        .unwrap();
        let mut memory = topics(&dir).unwrap();
        assert!(memory.goal.is_empty() && memory.topics[0].detail.is_empty());
        memory.goal = "Plan wydania".into();
        memory.topics[0].detail = "Termin ustalimy jutro".into();
        memory.topics[0].quote = "Wróćmy do tego jutro".into();
        memory.memory = serde_json::json!({"focus":"Wydanie","pins":["id1"]});
        memory.topics[0]
            .fields
            .insert("gaps".into(), serde_json::json!(["Kiedy?"]));
        save_topics(&dir, &memory).unwrap();
        let loaded = topics(&dir).unwrap();
        assert_eq!(loaded.goal, memory.goal);
        assert_eq!(loaded.memory, memory.memory);
        assert_eq!(loaded.topics[0].fields, memory.topics[0].fields);
        assert_eq!(loaded.topics[0].detail, memory.topics[0].detail);
        assert_eq!(loaded.topics[0].quote, memory.topics[0].quote);
        assert!(matches!(loaded.topics[0].status, TopicStatus::Deferred));
        let expected = "[00:02] Ewa (?) · Cześć!";
        let original = format!("[00:01] Ja · Hej\n{expected}\n{expected}");
        recover_transcript(&dir, &original).unwrap();
        let path = dir.join("Minuta.md");
        let md = format!("Własny tekst\n## Transkrypcja\n\n{original}\n").replace('\n', "\r\n");
        fs::write(&path, &md).unwrap();
        assert!(correct_saved(&dir, 1, expected, "Jan\nAdam").is_err());
        assert!(correct_saved(&dir, 0, "[00:01] Ja · Hej", "Jan").is_err());
        assert_eq!(
            correct_saved(&dir, 1, expected, "Jan").unwrap(),
            original.replacen("Ewa (?)", "Jan", 1)
        );
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            md.replacen("Ewa (?)", "Jan", 1)
        );
        assert!(correct_saved(&dir, 1, expected, "Ela").is_err());
        fs::write(&path, md.replace("Cześć!", "Witaj!")).unwrap();
        let error = correct_saved(&dir, 2, expected, "Ela").unwrap_err();
        assert!(error.contains("Minuta.md"));
        assert!(document(&dir).unwrap().transcript.ends_with(expected));
        assert!(document(&dir).unwrap().transcript.contains("Jan · Cześć!"));
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn live_board_is_exported_once_when_final_notes_are_off() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        save(
            dir,
            &Meeting {
                private_meeting: false,
                id: "20261214120000999".into(),
                title: "Demo".into(),
                language: "en".into(),
                context: String::new(),
                duration: 25000,
                manual: "Private draft".into(),
                ..Default::default()
            },
        )
        .unwrap();
        fs::write(dir.join("transcript.txt"), "[00:01] Ja · Please fix it").unwrap();
        let state:MeetingTopics=serde_json::from_value(serde_json::json!({"topics":[{"title":"Keyboard shortcut","status":"open","related":[
            {"kind":"action","text":"Repair bindings","turn_id":1,"quote":"fix","owner":"Sam","deadline":"Friday"}]}]})).unwrap();
        save_topics(dir, &state).unwrap();
        export(dir).unwrap();
        let text = fs::read_to_string(dir.join("Minuta.md")).unwrap();
        for word in [
            "Private draft",
            "Keyboard shortcut",
            "Repair bindings",
            "Sam",
            "Friday",
        ] {
            assert_eq!(text.matches(word).count(), 1);
        }
        fs::write(dir.join("summary.md"), "Final version").unwrap();
        export(dir).unwrap();
        let text = fs::read_to_string(dir.join("Minuta.md")).unwrap();
        assert!(text.contains("Final version") && !text.contains("Repair bindings"));
    }
    #[test]
    fn only_selected_answers_reach_the_export_and_manual_edits_survive() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("_scratch")
            .join(format!(
                "answer-selection-{}-{}",
                std::process::id(),
                chrono::Utc::now().timestamp_micros()
            ));
        fs::create_dir(&dir).unwrap();
        save(
            &dir,
            &Meeting {
                private_meeting: false,
                id: "20261214120000999".into(),
                title: "Plan".into(),
                language: "pl".into(),
                context: "Kontekst projektu".into(),
                duration: 23000,
                manual: "Moja notatka".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let data = serde_json::json!([
            {"at":"t1","model":"test","question":"Prywatne pytanie","answer":"Pierwsza **odpowiedź**","image":true,"after":false},
            {"at":"t2","model":"test","question":"Co jeszcze?","answer":"Druga odpowiedź","image":false,"after":true},
            {"at":"t3","model":"test","question":"Brak","answer":null,"image":false,"after":true}
        ]);
        fs::write(dir.join("questions.json"), data.to_string()).unwrap();
        fs::write(dir.join("transcript.txt"), "Test").unwrap();
        let note = dir.join("Minuta.md");
        let read = || fs::read_to_string(&note).unwrap();
        export(&dir).unwrap();
        let body = read()
            .replace('\n', "\r\n")
            .replace("Moja notatka", "Moja notatka po edycji");
        fs::write(&note, &body).unwrap();
        assert!(rename_meeting(&dir, "   ").is_err());
        assert!(rename_meeting(&dir, "Pierwszy\nDrugi").is_err());
        assert!(rename_meeting(&dir, &"a".repeat(101)).is_err());
        rename_meeting(&dir, "  Plan wdrożenia  ").unwrap();
        assert_eq!(super::read(&dir).unwrap().title, "Plan wdrożenia");
        assert_eq!(read(), body.replacen("# Plan", "# Plan wdrożenia", 1));
        fs::write(&note, "# Plan wdrożenia po edycji\nTekst").unwrap();
        assert!(rename_meeting(&dir, "Nowy tytuł").is_err());
        assert_eq!(super::read(&dir).unwrap().title, "Plan wdrożenia");
        assert_eq!(read(), "# Plan wdrożenia po edycji\nTekst");
        export(&dir).unwrap();
        assert!(read().starts_with("# Plan wdrożenia\n"));
        assert!(!read().contains("Selected answers"));
        let set_answer_in_note = |dir: &Path, index, selected| {
            set_note_selection(dir, index, NotePart::Answer, selected)
        };
        assert!(set_answer_in_note(&dir, 2, true).is_err());
        assert!(set_answer_in_note(&dir, 3, true).is_err());
        set_answer_in_note(&dir, 0, true).unwrap();
        set_answer_in_note(&dir, 0, true).unwrap();
        assert_eq!(read().matches("Pierwsza").count(), 1);
        assert!(read().contains("## Selected answers"));
        let english = read();
        let polish = english
            .replace("## Selected answers", "## Wybrane odpowiedzi")
            .replace("## Transcript", "## Transkrypcja");
        fs::write(&note, &polish).unwrap();
        set_note_selection(&dir, 0, NotePart::Question, true).unwrap();
        assert!(read().contains("## Wybrane pytania"));
        set_note_selection(&dir, 0, NotePart::Question, false).unwrap();
        assert_eq!(read(), polish);
        fs::write(&note, english).unwrap();
        assert!(!read().contains("Prywatne pytanie") && !read().contains("Druga odpowiedź"));
        set_note_selection(&dir, 0, NotePart::Question, true).unwrap();
        assert!(read().contains("Prywatne pytanie") && read().contains("Pierwsza"));
        set_note_selection(&dir, 0, NotePart::Question, false).unwrap();
        assert!(!read().contains("Prywatne pytanie") && read().contains("Pierwsza"));
        fs::write(dir.join("summary.md"), "Nowe ustalenia").unwrap();
        export(&dir).unwrap();
        assert!(read().contains("Pierwsza **odpowiedź**") && read().contains("Moja notatka"));
        let custom = read()
            .replace("Nowe ustalenia", "Własna treść")
            .replace('\n', "\r\n");
        fs::write(&note, &custom).unwrap();
        set_answer_in_note(&dir, 1, true).unwrap();
        assert!(read().contains("Druga odpowiedź") && read().contains("Własna treść"));
        set_answer_in_note(&dir, 1, false).unwrap();
        assert_eq!(read(), custom);
        set_answer_in_note(&dir, 0, false).unwrap();
        assert!(!read().contains("Selected answers"));
        assert!(!questions(&dir).unwrap()[0].in_note);
        set_note_selection(&dir, 1, NotePart::Question, true).unwrap();
        assert!(read().contains("Co jeszcze?") && !read().contains("Druga odpowiedź"));
        set_answer_in_note(&dir, 0, true).unwrap();
        let mut doc = document(&dir).unwrap();
        doc.transcript = format!(
            "[00:01] Ewa · Początek\n{}\n[59:59] Ja · Koniec",
            "ś".repeat(30000)
        );
        let material = final_material(&dir, &doc, &["Argo CD".into()]).unwrap();
        for expected in [
            "Plan wdrożenia",
            "Kontekst projektu",
            "Moja notatka",
            "Argo CD",
            "Nowe ustalenia",
            "Co jeszcze?",
            "Pierwsza **odpowiedź**",
            &doc.transcript,
        ] {
            assert!(material.contains(expected));
        }
        assert!(!material.contains("Prywatne pytanie") && !material.contains("Druga odpowiedź"));
        set_answer_in_note(&dir, 0, false).unwrap();
        set_note_selection(&dir, 1, NotePart::Question, false).unwrap();
        assert!(!read().contains("Selected questions"));
        assert!(questions(&dir).unwrap()[0].answer.is_some());
        for name in [
            "meeting.json",
            "questions.json",
            "transcript.txt",
            "summary.md",
            "Minuta.md",
        ] {
            fs::remove_file(dir.join(name)).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn retry_reuses_unanswered_question_and_preserves_selection() {
        let question = || Question {
            request_id: Some("retry".into()),
            at: "2026-12-14T20:01:00+01:00".into(),
            model: "test".into(),
            question: "Kiedy?".into(),
            answer: None,
            image: true,
            after: false,
            reply_to: None,
            in_note: false,
            question_in_note: false,
            topic_id: None,
            merge_topics: None,
        };
        let mut entries = vec![];
        assert_eq!(reserve_question(&mut entries, question()).unwrap(), 0);
        entries[0].question_in_note = true;
        let mut retry = question();
        retry.model = "other".into();
        assert_eq!(reserve_question(&mut entries, retry).unwrap(), 0);
        assert_eq!(entries.len(), 1);
        assert!(entries[0].question_in_note);
        assert_eq!(entries[0].model, "other");
        entries[0].answer = Some("Dziś".into());
        assert!(reserve_question(&mut entries, question()).is_err());
    }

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
                request_id: None,
                at: "2026-12-14T20:01:00+01:00".into(),
                model: "test".into(),
                question: format!("Pytanie {i}"),
                answer: Some(format!("Odpowiedź {i}")),
                image: i == 0,
                after: i > 0,
                reply_to: if i == 0 { None } else { Some(i - 1) },
                in_note: false,
                question_in_note: false,
                topic_id: None,
                merge_topics: None,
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
        save_questions(&a, &saved).unwrap();
        let reopened = questions(&a).unwrap();
        assert_eq!(reopened[9].request_id.as_deref(), Some("legacy-9"));
        assert!(reopened[8].request_id.is_none());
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
