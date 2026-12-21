use super::settings::norm;
use super::*;
use regex::Regex;
use std::{
    collections::{HashMap, HashSet},
    io::Read,
};

type Words = HashSet<String>;
fn words(s: &str) -> Words {
    norm(s)
        .split(|c: char| !c.is_alphanumeric() && !matches!(c, '+' | '#'))
        .filter(|s| s.chars().count() > 1 && !s.chars().all(char::is_numeric))
        .map(str::to_owned)
        .collect()
}
pub(super) type Reference = (String, Arc<str>);

pub(super) fn excerpts(files: &[Reference], focus: &str, text: &str) -> Vec<String> {
    if files.is_empty() {
        return vec![];
    }
    let focus = words(focus);
    let recent = words(&text[text.ceil_char_boundary(text.len().saturating_sub(1400))..]);
    // Use inverse frequency over candidate chunks. A ubiquitous token
    // should contribute less than a match unique to one reference.
    let mut ranked = vec![];
    let mut frequency = HashMap::<String, usize>::new();
    for (file, data) in files {
        for (i, line) in data.lines().enumerate() {
            let mut remaining = line.trim();
            while !remaining.is_empty() {
                let end = remaining
                    .char_indices()
                    .nth(600)
                    .map_or(remaining.len(), |(i, _)| i);
                let (part, rest) = remaining.split_at(end);
                remaining = rest;
                let mut tokens = words(part);
                tokens.retain(|t| focus.contains(t) || recent.contains(t));
                if !tokens.is_empty() {
                    for t in &tokens {
                        *frequency.entry(t.clone()).or_default() += 1;
                    }
                    ranked.push((tokens, format!("{}:{} · {}", file, i + 1, part)));
                }
            }
        }
    }
    ranked.sort_by_cached_key(|(tokens, _)| {
        let score = |query: &Words| {
            tokens
                .intersection(query)
                .map(|t| 1_000_000 / frequency[t])
                .sum::<usize>()
        };
        std::cmp::Reverse((score(&focus), score(&recent)))
    });
    ranked.into_iter().take(4).map(|r| r.1).collect()
}

fn jpeg(bytes: &[u8]) -> Result<Vec<u8>> {
    let img = ::image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    let img = if img.width().max(img.height()) > 2048 {
        img.thumbnail(2048, 2048)
    } else {
        img
    };
    let mut pixels = img.to_rgba8();
    for p in pixels.pixels_mut() {
        let a = u16::from(p[3]);
        for c in &mut p.0[..3] {
            *c = (255 - (255 - u16::from(*c)) * a / 255) as u8;
        }
    }
    let mut out = vec![];
    ::image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88)
        .encode_image(&::image::DynamicImage::ImageRgba8(pixels).to_rgb8())
        .map_err(|e| e.to_string())?;
    if out.len() > 4 * 1024 * 1024 {
        return Err(t("Image exceeds the 4 MiB limit.").into());
    }
    Ok(out)
}

type Turn = (u64, String, String);
fn time(text: &str) -> Option<u64> {
    text.split(':')
        .try_fold(0u64, |acc, v| {
            acc.checked_mul(60)?.checked_add(v.parse().ok()?)
        })?
        .checked_mul(1000)
}
fn parse_docx(path: &Path) -> Result<Vec<Turn>> {
    let mut zip = zip::ZipArchive::new(fs::File::open(path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let mut xml = String::new();
    zip.by_name("word/document.xml")
        .map_err(|e| e.to_string())?
        .take(32 * 1024 * 1024 + 1)
        .read_to_string(&mut xml)
        .map_err(|e| e.to_string())?;
    if xml.len() > 32 * 1024 * 1024 {
        return Err(t("Could not read the Teams document.").into());
    }
    let doc = roxmltree::Document::parse(&xml).map_err(|e| e.to_string())?;
    let title = Regex::new(r"^(.*?)(\d+(?::\d\d){1,2})$").unwrap();
    let mut out: Vec<Turn> = vec![];
    for p in doc.descendants().filter(|n| n.tag_name().name() == "p") {
        let mut line = String::new();
        for n in p.descendants() {
            match n.tag_name().name() {
                "t" => line.push_str(n.text().unwrap_or_default()),
                "tab" => line.push(' '),
                "br" | "cr" => line.push('\n'),
                _ => {}
            }
        }
        let mut lines = line.trim().lines();
        let Some(first) = lines.next() else { continue };
        if let Some(cap) = title.captures(first.trim())
            && let Some(ms) = time(&cap[2])
        {
            out.push((
                ms,
                cap[1].trim().into(),
                lines.collect::<Vec<_>>().join(" "),
            ));
        } else if let Some(last) = out.last_mut() {
            last.2.push(' ');
            last.2.push_str(line.trim());
        }
    }
    Ok(out)
}
fn parse_text(text: &str) -> Vec<Turn> {
    let txt = Regex::new(r"(?m)^\[([\d:]+)\]\s+(.+?)(?:\s*·|:)\s+(.+)$").unwrap();
    let vtt = Regex::new(r"(?ms)^([\d:]+)[.,]\d+ --> [^\n]+\n<v\s+([^>]+)>(.+?)</v>").unwrap();
    let text = text.trim_start_matches('\u{feff}').replace('\r', "");
    let mut rows: Vec<_> = txt
        .captures_iter(&text)
        .chain(vtt.captures_iter(&text))
        .filter_map(|c| Some((time(&c[1])?, c[2].trim().into(), c[3].replace('\n', " "))))
        .collect();
    rows.sort_by_key(|t| t.0);
    rows
}
#[derive(Default)]
pub(super) struct Comparison {
    pub matches: Vec<(usize, String)>,
    pub gaps: Vec<Turn>,
    pub linked: HashMap<usize, Turn>,
    pub source: Vec<Turn>,
}
fn tokens(text: &str) -> Vec<String> {
    norm(text)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(String::from)
        .collect()
}
impl Comparison {
    pub fn align(&mut self, review: &Value) {
        self.matches.clear();
        self.linked.clear();
        self.gaps.clear();
        let Some(rows) = review["rows"].as_array() else {
            return;
        };
        let mut index = HashMap::new();
        let mut bags = vec![];
        for (i, turn) in self.source.iter().enumerate() {
            let words = tokens(&turn.2);
            for (pos, g) in words.windows(3).enumerate() {
                index
                    .entry(g.join(" "))
                    .and_modify(|v| *v = None)
                    .or_insert(Some((i, pos)));
            }
            bags.push((words.len(), words.into_iter().collect::<Words>()));
        }
        let mut anchors = vec![];
        let mut aligned = vec![];
        for row in rows {
            let words = tokens(row["text"].as_str().unwrap_or_default());
            let hits = words
                .windows(3)
                .filter_map(|g| index.get(&g.join(" ")).copied().flatten())
                .collect::<Vec<_>>();
            let start = row["start"].as_i64().unwrap_or_default();
            if let Some(&(i, _)) = hits.iter().find(|h| h.1 < 7) {
                anchors.push(self.source[i].0 as i64 - start);
            }
            aligned.push((row, start, words, hits));
        }
        anchors.sort_unstable();
        let offset = anchors.get(anchors.len() / 2).copied().unwrap_or_default();
        let mut local = HashSet::new();
        let mut used = HashSet::new();
        let mut previous: HashMap<usize, (usize, i64, u64)> = HashMap::new();
        for (row, start, words, hits) in aligned {
            let keys = words
                .into_iter()
                .filter(|s| s.chars().count() > 1)
                .collect::<Words>();
            if keys.len() < 3 {
                continue;
            }
            let mut scores = vec![];
            for (i, (len, bag)) in bags.iter().enumerate() {
                let delta = start
                    .saturating_add(offset)
                    .saturating_sub(self.source[i].0 as i64);
                if !anchors.is_empty() && !(-12000..=30000.max(*len as i64 * 1100)).contains(&delta)
                {
                    continue;
                }
                let count = keys.intersection(bag).count();
                let exact = hits.iter().filter(|h| h.0 == i).count();
                if count >= 3 && count * 5 >= 3 * keys.len() && (exact > 0 || count >= 5) {
                    scores.push((count + 2 * exact, i));
                }
            }
            scores.sort_unstable_by(|a, b| b.cmp(a));
            let Some(&(score, i)) = scores.first() else {
                continue;
            };
            if score <= 1 + scores.get(1).map_or(0, |p| p.0) {
                continue;
            }
            let turn = &self.source[i];
            used.insert(i);
            if row["source"] == 0 {
                local.insert(turn.1.clone());
            }
            let id = row["id"].as_u64().unwrap_or_default() as usize;
            self.linked.insert(id, turn.clone());
            let positions = hits
                .into_iter()
                .filter(|h| h.0 == i)
                .map(|h| h.1)
                .collect::<Vec<_>>();
            if let (Some(a), Some(b)) = (positions.iter().min(), positions.iter().max()) {
                let end = row["end"].as_u64().unwrap_or_default();
                if let Some((prev, at, last)) = previous.insert(i, (b + 3, start, end))
                    && start - at >= 12000
                    && *a >= prev + 8
                {
                    let mut word = false;
                    let starts = turn
                        .2
                        .char_indices()
                        .filter_map(|(i, c)| {
                            let first = !word && c.is_alphanumeric();
                            word = c.is_alphanumeric();
                            first.then_some(i)
                        })
                        .collect::<Vec<_>>();
                    if let Some(&to) = starts.get(*a) {
                        let text = turn.2[starts[prev]..to].trim();
                        if !text.is_empty()
                            && !rows.iter().any(|r| {
                                r["start"]
                                    .as_i64()
                                    .is_some_and(|t| (at..start).contains(&t))
                                    && r["text"]
                                        .as_str()
                                        .is_some_and(|s| norm(s).contains(&norm(text)))
                            })
                        {
                            self.gaps.push((
                                last.min(start.saturating_sub(1000) as u64),
                                turn.1.clone(),
                                text.to_owned(),
                            ));
                        }
                    }
                }
            }
        }
        for row in rows {
            let id = row["id"].as_u64().unwrap_or_default() as usize;
            if row["unknown"] == true
                && row["manual"] != true
                && row["source"] == 1
                && let Some((_, name, _)) = self.linked.get(&id)
                && !local.contains(name)
                && !matches!(name.as_str(), "Ja" | "Rozmówcy")
                && store::validate_speaker(name).is_ok()
            {
                self.matches.push((id, name.clone()));
            }
        }
        let last = rows
            .last()
            .and_then(|r| r["end"].as_i64())
            .unwrap_or_default();
        for (i, (start, name, text)) in self.source.iter().enumerate() {
            let at = (*start as i64).saturating_sub(offset);
            if !used.contains(&i) && (0..=last).contains(&at) && bags[i].0 >= 5 {
                self.gaps.push((at as u64, name.clone(), text.clone()));
            }
        }
        for (_, name, _) in &mut self.gaps {
            if local.contains(name) {
                *name = "Ja".into();
            } else if name.is_empty() {
                *name = "Rozmówcy".into();
            }
        }
        self.gaps.sort_by_key(|t| t.0);
    }
}
fn supported(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "txt" | "csv" | "md"))
}

pub(super) fn read_references(paths: Vec<PathBuf>, folder: bool) -> Result<Vec<Result<Reference>>> {
    let mut files = vec![];
    if folder {
        for path in paths {
            for entry in fs::read_dir(path).map_err(|e| e.to_string())? {
                let entry = entry.map_err(|e| e.to_string())?;
                if entry.file_type().is_ok_and(|t| t.is_file()) && supported(&entry.path()) {
                    files.push(entry.path());
                }
            }
        }
        files.sort_by_cached_key(|p| p.to_string_lossy().to_lowercase());
    } else {
        files = paths;
    }
    if files.is_empty() {
        return Err(t("Choose TXT, MD or CSV.").into());
    }
    Ok(files
        .into_iter()
        .map(|path| {
            if !supported(&path) {
                return Err(t("Choose TXT, MD or CSV.").into());
            }
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let text = fs::read_to_string(&path).map_err(|e| format!("{name} · {e}"))?;
            if text.trim().is_empty() || text.contains('\0') {
                return Err(format!("{name} · {}", t("No readable text.")));
            }
            Ok((name, Arc::from(text)))
        })
        .collect())
}

impl Desktop {
    pub(super) fn attach_references(&mut self, files: Vec<Result<Reference>>) {
        for file in files {
            match file {
                Ok(item) if !self.session.files.contains(&item) => self.session.files.push(item),
                Ok(_) => (),
                Err(e) => self.message = e,
            }
        }
    }

    pub(super) fn attach_image(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        match jpeg(bytes) {
            Ok(j) => self.session.image = Some(j),
            Err(e) => self.message = e,
        }
        cx.notify();
    }
    pub(super) fn choose_files(&mut self, kind: A, w: &mut Window, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: kind != A::FolderRef,
            directories: kind == A::FolderRef,
            multiple: kind == A::FilesRef,
            prompt: None,
        });
        let id = self.id.clone();
        let runtime = self.runtime.clone();
        let generation = self.generation;
        cx.spawn_in(w, async move |view, cx| {
            let Ok(Ok(Some(files))) = picker.await else {
                return;
            };
            if matches!(kind, A::FolderRef | A::FilesRef) {
                let folder = kind == A::FolderRef;
                let result = runtime
                    .spawn_blocking(move || read_references(files, folder))
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|v| v);
                let _ = view.update_in(cx, |v, _, cx| {
                    if v.id == id && v.generation == generation {
                        match result {
                            Ok(refs) => v.attach_references(refs),
                            Err(e) => v.message = e,
                        }
                        cx.notify();
                    }
                });
                return;
            }
            let _ = view.update_in(cx, |v, _, cx| {
                if v.id != id {
                    return;
                }
                for path in files {
                    if let Err(e) = v.consume_file(&path, &kind) {
                        v.message = e;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn consume_file(&mut self, path: &Path, kind: &A) -> Result<()> {
        let ext = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        match kind {
            A::Image => {
                self.session.image = Some(jpeg(&fs::read(path).map_err(|e| e.to_string())?)?)
            }
            _ => {
                let mut rows = if ext == "docx" {
                    parse_docx(path)?
                } else {
                    parse_text(&fs::read_to_string(path).map_err(|e| e.to_string())?)
                };
                rows.retain(|r| !r.2.trim().is_empty());
                if rows.is_empty() {
                    return Err(t(
                        "No Teams turns found. Choose a timestamped DOCX, VTT or TXT export.",
                    )
                    .into());
                }
                self.session.gap = None;
                self.session.comparison.source = rows;
                self.session.comparison.align(&self.review);
                self.session.quality_filter = "teams".into();
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{excerpts, jpeg, parse_docx, parse_text};
    use std::io::{Cursor, Write};
    #[test]
    fn missing_words_use_the_anchored_interval_and_original_punctuation() {
        let middle = "czy mamy już gotowy plan B-12 na dziś?";
        let mut c = super::Comparison {
            source: vec![(
                0,
                "Ada".into(),
                format!("raz dwa trzy {middle} koniec tej rozmowy"),
            )],
            ..Default::default()
        };
        c.align(&serde_json::json!({"rows":[
            {"id":1,"start":0,"end":5000,"text":"raz dwa trzy"},
            {"id":2,"start":20000,"end":23000,"text":"koniec tej rozmowy"},
            {"id":3,"start":90000,"end":95000,"text":middle}
        ]}));
        assert_eq!(c.gaps, vec![(5000, "Ada".into(), middle.into())]);
    }
    #[test]
    fn imports_teams_export_formats() {
        let expected = vec![(192000, "Ewa".into(), "Co dalej?".into())];
        for text in [
            "[00:03:12] Ewa · Co dalej?",
            "[03:12] Ewa: Co dalej?",
            "WEBVTT\r\n\r\n00:03:12.000 --> 00:03:13.111\r\n<v Ewa>Co dalej?</v>",
        ] {
            assert_eq!(parse_text(text), expected);
        }
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("test.docx");
        let mut archive = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        archive
            .start_file(
                "word/document.xml",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        archive
            .write_all(b"<doc><p><t>Ewa</t><tab/><t>3:12</t><br/><t>Co dalej?</t></p></doc>")
            .unwrap();
        archive.finish().unwrap();
        assert_eq!(parse_docx(&path).unwrap(), expected);
    }
    #[test]
    fn reference_focus_precedes_incidental_transcript_matches() {
        let text = format!("incidental\n{}", "budget\n".repeat(5));
        let result = excerpts(&[("a".into(), text.into())], "budget", "incidental");
        assert_eq!(result.len(), 4);
        assert!(result.iter().all(|line| line.ends_with("budget")));
    }

    #[test]
    fn rare_reference_matches_outrank_common_overlap() {
        let text = format!("{}unique", "alpha beta gamma\n".repeat(12));
        let result = excerpts(&[("a".into(), text.into())], "", "alpha beta gamma unique");
        assert_eq!(result[0], "a:13 · unique");
    }
    #[test]
    fn only_relevant_excerpts_and_resized_jpegs() {
        let notes = vec![("plan.md".into(), "Budget\nJutro start\nKoszty".into())];
        assert_eq!(excerpts(&notes, "start", ""), ["plan.md:2 · Jutro start"]);
        let mut buf = Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(4096, 128)
            .write_to(&mut buf, image::ImageFormat::Png)
            .unwrap();
        let data = jpeg(buf.get_ref()).unwrap();
        assert_eq!(
            image::guess_format(&data).unwrap(),
            image::ImageFormat::Jpeg
        );
        assert_eq!(image::load_from_memory(&data).unwrap().width(), 2048);
    }
}
