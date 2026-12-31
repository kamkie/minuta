//! The live note as addressable sections. Rust owns its layout, so a patch to
//! one section leaves the others byte for byte as they were.
use super::{Op, Reject, Status, checked, fingerprint, line};
use crate::store::{DETAIL_MARKER, NOTE_MARKER, transcript_heading};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const TLDR: &str = "## TL;DR";
// Starts every marker that separates the layers of a saved note.
const RESERVED: &str = "<!-- minuta:";
const COMMENT: &str = "<!--";
const MAX_SECTIONS: usize = 40;

#[derive(Clone, Debug, PartialEq)]
struct Section {
    id: String,
    heading: String,
    markdown: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::desktop) struct Note {
    title: String,
    tldr: String,
    overview: Vec<Section>,
    details: Vec<Section>,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Layer {
    #[default]
    Note,
    Details,
}

impl Layer {
    fn order(self) -> &'static str {
        match self {
            Self::Note => "overview_order",
            Self::Details => "details_order",
        }
    }

    fn key(self, id: &str) -> String {
        format!("{}:{}", self.order(), id.trim())
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub(super) enum NoteOp {
    SetTitle {
        title: String,
    },
    SetTldr {
        markdown: String,
    },
    UpsertSection {
        #[serde(default)]
        layer: Layer,
        section_id: String,
        heading: String,
        markdown: String,
        after_section_id: Option<String>,
    },
    RemoveSection {
        layer: Option<Layer>,
        section_id: String,
    },
}

impl NoteOp {
    /// Ledger keys of the parts this operation overwrites.
    pub fn targets(&self, note: &Note) -> Vec<String> {
        match self {
            Self::SetTitle { .. } => vec!["title".into()],
            Self::SetTldr { .. } => vec!["tldr".into()],
            Self::RemoveSection { layer, section_id } => {
                vec![layer.unwrap_or_default().key(section_id)]
            }
            Self::UpsertSection {
                layer,
                section_id,
                after_section_id,
                ..
            } => {
                let mut keys = vec![layer.key(section_id)];
                let sections = note.sections(*layer);
                // Moving an existing section overrides the current order.
                if let Some(after) = after_section_id.as_deref().map(str::trim)
                    && after != section_id.trim()
                    && let Some(at) = sections.iter().position(|s| s.id == section_id.trim())
                    && at.checked_sub(1).map_or("", |i| sections[i].id.as_str()) != after
                {
                    keys.push(layer.order().into());
                }
                keys
            }
        }
    }
}

// Titles and section headings become Markdown headings of the saved note.
fn heading(text: &str, limit: usize, field: &'static str) -> Result<String, Reject> {
    let text = line(text.trim_start_matches('#'), limit, field)?;
    if text.contains(COMMENT) || transcript_heading(&format!("## {text}\n")).is_some() {
        return Err(Reject::invalid(
            "note_structure",
            "Use plain words. HTML comments and the transcript heading are reserved.",
        ));
    }
    Ok(text)
}

// The markers and top-level headings delimit the layers of a saved note. Code
// samples can contain any line.
fn body(text: &str, limit: usize) -> Result<String, Reject> {
    let text = checked(text, limit, "markdown")?.replace("\r\n", "\n");
    let mut fenced = false;
    let mut breaks = text.contains(RESERVED);
    for row in text.lines() {
        let row = row.trim_start();
        if row.starts_with("```") || row.starts_with("~~~") {
            fenced = !fenced;
        }
        breaks |= !fenced && (row.starts_with("# ") || row.starts_with("## "));
    }
    if breaks || fenced {
        return Err(Reject::invalid(
            "note_structure",
            "Send the section body only. Use ### or deeper headings, close code fences and leave out note markers.",
        ));
    }
    Ok(text)
}

impl Note {
    pub fn title(&self) -> &str {
        &self.title
    }

    fn sections(&self, layer: Layer) -> &[Section] {
        match layer {
            Layer::Note => &self.overview,
            Layer::Details => &self.details,
        }
    }

    fn sections_mut(&mut self, layer: Layer) -> &mut Vec<Section> {
        match layer {
            Layer::Note => &mut self.overview,
            Layer::Details => &mut self.details,
        }
    }

    /// A title alone is not a note.
    pub fn is_empty(&self) -> bool {
        self.tldr.is_empty() && self.overview.is_empty() && self.details.is_empty()
    }

    pub(super) fn section_ids(&self, layer: Layer) -> Vec<&str> {
        self.sections(layer).iter().map(|s| s.id.as_str()).collect()
    }

    /// The complete document, including its title.
    pub fn render(&self) -> String {
        if self.title.is_empty() {
            return self.summary();
        }
        format!("# {}\n\n{}", self.title, self.summary())
    }

    /// The layers kept in summary.md, or nothing without content. An export
    /// adds the meeting title itself.
    pub fn summary(&self) -> String {
        if self.is_empty() {
            return String::new();
        }
        let mut parts = Vec::new();
        if !self.tldr.is_empty() {
            parts.push(format!("{TLDR}\n\n{}", self.tldr));
        }
        for (marker, sections) in [
            (NOTE_MARKER, &self.overview),
            (DETAIL_MARKER, &self.details),
        ] {
            if marker == DETAIL_MARKER && sections.is_empty() {
                continue;
            }
            parts.push(marker.to_owned());
            parts.extend(
                sections
                    .iter()
                    .map(|s| format!("### {}\n\n{}", s.heading, s.markdown)),
            );
        }
        parts.join("\n\n")
    }

    pub(in crate::desktop) fn state(&self, full: bool) -> Value {
        let sections = [Layer::Note, Layer::Details]
            .into_iter()
            .flat_map(|layer| self.sections(layer).iter().map(move |s| (layer, s)))
            .map(|(layer, s)| {
                let mut row = json!({"layer":layer, "section_id":s.id,"heading":s.heading});
                if full {
                    row["markdown"] = json!(s.markdown);
                }
                row
            })
            .collect::<Vec<_>>();
        let mut state = json!({"title":self.title,"has_tldr":!self.tldr.is_empty()});
        if full {
            state["tldr"] = json!(self.tldr);
        }
        state["sections"] = json!(sections);
        state
    }

    pub(super) fn items(&self) -> impl Iterator<Item = (String, u64)> {
        std::iter::once(("title".into(), fingerprint(&self.title)))
            .chain(std::iter::once(("tldr".into(), fingerprint(&self.tldr))))
            .filter(|(_, hash)| *hash != fingerprint(&""))
            .chain([Layer::Note, Layer::Details].into_iter().flat_map(|layer| {
                let sections = self.sections(layer);
                sections
                    .iter()
                    .map(move |s| (layer.key(&s.id), fingerprint(&(&s.heading, &s.markdown))))
                    .chain(
                        (!sections.is_empty())
                            .then(|| (layer.order().into(), fingerprint(&self.section_ids(layer)))),
                    )
            }))
    }

    pub(super) fn apply(&mut self, op: NoteOp) -> Op {
        match op {
            NoteOp::SetTitle { title } => {
                self.title = heading(&title, 100, "title")?;
                Ok(json!({}))
            }
            NoteOp::SetTldr { markdown } => {
                self.tldr = body(&markdown, 2_000)?;
                Ok(json!({}))
            }
            NoteOp::UpsertSection {
                layer,
                section_id,
                heading,
                markdown,
                after_section_id,
            } => {
                let id = section_id.trim();
                if id.is_empty()
                    || id.len() > 64
                    || !id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                {
                    return Err(Reject::invalid(
                        "section_id",
                        "Use 1-64 ASCII letters, digits, hyphens or underscores.",
                    ));
                }
                let section = Section {
                    id: id.to_owned(),
                    heading: self::heading(&heading, 120, "heading")?,
                    markdown: body(&markdown, 8_000)?,
                };
                let mut sections = self.sections(layer).to_vec();
                let old = sections.iter().position(|s| s.id == id);
                if let Some(i) = old {
                    sections.remove(i);
                }
                let at = match (old, after_section_id.as_deref().map(str::trim)) {
                    // A self-reference keeps an existing section in place.
                    (Some(at), Some(after)) if after == id => at,
                    // An explicit empty anchor moves the section to the top.
                    (_, Some("")) => 0,
                    (_, Some(after)) => {
                        1 + sections.iter().position(|s| s.id == after).ok_or_else(|| {
                            Reject::invalid(
                                "unknown_section",
                                "after_section_id is not in this layer.",
                            )
                        })?
                    }
                    (_, None) => old.unwrap_or(sections.len()),
                };
                if sections.len() >= MAX_SECTIONS {
                    return Err(Reject::invalid(
                        "too_many_sections",
                        "Update or remove an existing section.",
                    ));
                }
                sections.insert(at, section);
                *self.sections_mut(layer) = sections;
                Ok(json!({"layer":layer,"section_id":id,"created":old.is_none()}))
            }
            NoteOp::RemoveSection { layer, section_id } => {
                let id = section_id.trim();
                if layer.is_none()
                    && self.overview.iter().any(|s| s.id == id)
                    && self.details.iter().any(|s| s.id == id)
                {
                    return Err(Reject::invalid(
                        "ambiguous_layer",
                        "Specify the layer for this section_id.",
                    ));
                }
                let layer = layer.unwrap_or_default();
                let sections = self.sections_mut(layer);
                let at = sections
                    .iter()
                    .position(|s| s.id == id)
                    .ok_or_else(|| Reject::new(Status::Invalid, "unknown_section", ""))?;
                sections.remove(at);
                Ok(json!({"layer":layer,"section_id":id}))
            }
        }
    }
}
