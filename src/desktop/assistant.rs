//! Meeting assistant. Model replies are matched against the exact transcript snapshot sent.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

pub(super) struct Hint {
    pub text: String,
    pub why: String,
    pub kind: String,
    pub pinned: bool,
    pub hidden: bool,
    pub details: bool,
    pub remaining: Duration,
    pub lifetime: Duration,
}

fn turns(text: &str) -> Vec<Value> {
    text.lines()
        .enumerate()
        .map(|(index, line)| {
            let (time, speaker, words) = actions::split_line(line);
            json!({"index":index,"time":time,"speaker":speaker,"text":words})
        })
        .collect()
}

fn merge_memory(topics: &mut store::MeetingTopics, transcript: &str, raw: &str) -> Result<()> {
    let bad = tr(
        "Invalid conversation analysis.",
        "Nieprawidłowa analiza rozmowy.",
    );
    let data: Value = serde_json::from_str(
        raw.get(raw.find('{').ok_or(bad)?..=raw.rfind('}').ok_or(bad)?)
            .ok_or(bad)?,
    )
    .map_err(|_| bad)?;
    let changes = data["changes"].as_array().ok_or(bad)?;
    let snapshot = turns(transcript);
    let mut reviews = vec![];
    for change in changes {
        let Some(turn) = change["turn"]
            .as_u64()
            .and_then(|i| snapshot.get(i as usize))
        else {
            continue;
        };
        let quote = change["quote"].as_str().unwrap_or("").trim();
        if quote.is_empty() || !turn["text"].as_str().unwrap_or("").contains(quote) {
            continue;
        }
        let title = change["title"].as_str().unwrap_or_default().trim();
        let topic = topics.topics.iter_mut().find(|t| {
            change["id"].is_string() && t.fields.get("id") == Some(&change["id"])
                || !title.is_empty() && t.title.eq_ignore_ascii_case(title)
        });
        let item = if let Some(item) = topic {
            item
        } else {
            if title.is_empty() {
                continue;
            }
            let mut fields = serde_json::Map::new();
            fields.insert(
                "id".into(),
                json!(format!("item-{}", topics.topics.len() + 1)),
            );
            topics.topics.push(store::Topic {
                title: title.into(),
                status: store::TopicStatus::Open,
                detail: String::new(),
                quote: String::new(),
                fields,
            });
            topics.topics.last_mut().unwrap()
        };
        item.detail = change["known"].as_str().unwrap_or("").to_string();
        item.quote = quote.into();
        item.fields.insert("gaps".into(), change["gaps"].clone());
        item.fields
            .insert("intent".into(), change["intent"].clone());
        if let Some(question) = change["asked"]
            .as_u64()
            .and_then(|i| snapshot.get(i as usize))
        {
            item.fields.insert("question".into(), question.clone());
        }
        if matches!(
            change["state"].as_str(),
            Some("negative" | "answered" | "deferred")
        ) && change["gaps"].as_array().is_some_and(Vec::is_empty)
            && !turn["speaker"].as_str().unwrap_or("").ends_with("(?)")
        {
            reviews.push(json!({"id":item.fields.get("id"),"title":item.title,"question":item.fields.get("question"),
                    "quote":quote,"known":item.detail,"state":change["state"],"speaker":turn["speaker"]}));
        }
    }
    if !topics.memory.is_object() {
        topics.memory = json!({});
    }
    for key in ["phase", "focus", "role", "purpose"] {
        topics.memory[key] = data[key].clone();
    }
    topics.memory["reviews"] = json!(reviews);
    Ok(())
}

fn apply_check(topics: &mut store::MeetingTopics, check: &Value) {
    if check["complete"] != true || check["relevant"] != true || !check["id"].is_string() {
        return;
    }
    let proof = check["proof"].as_str().unwrap_or("").trim();
    if proof.is_empty() {
        return;
    }
    let Some(review) = topics.memory["reviews"]
        .as_array()
        .and_then(|rs| rs.iter().find(|r| r["id"] == check["id"]))
    else {
        return;
    };
    if let Some(item) = topics
        .topics
        .iter_mut()
        .find(|t| t.fields.get("id") == Some(&check["id"]))
        && review["quote"] == item.quote
        && item.quote.contains(proof)
    {
        item.status = if review["state"] == "deferred" {
            store::TopicStatus::Deferred
        } else {
            store::TopicStatus::Covered
        };
    }
}
fn lifetime(item: &Value) -> Duration {
    let (min, max) = match item["importance"].as_str() {
        Some("high") => (180, 600),
        Some("low") => (60, 119),
        _ => (120, 179),
    };
    Duration::from_secs(item["ttl_s"].as_u64().unwrap_or(min).clamp(min, max))
}

impl Desktop {
    fn hints_from(&mut self, raw: &str, topics: &mut store::MeetingTopics) {
        for line in raw.lines() {
            let Ok(item) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if let Some(checks) = item["checks"].as_array() {
                for check in checks {
                    apply_check(topics, check);
                }
            }
            let Some(text) = item["text"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            if self.hints.iter().any(|h| h.text.eq_ignore_ascii_case(text)) {
                continue;
            }
            self.hints.insert(
                0,
                Hint {
                    text: text.into(),
                    why: item["why"].as_str().unwrap_or_default().into(),
                    kind: item["kind"].as_str().unwrap_or_default().into(),
                    hidden: false,
                    pinned: false,
                    details: false,
                    remaining: lifetime(&item),
                    lifetime: lifetime(&item),
                },
            );
        }
    }
    pub(super) fn automate(&mut self, dt: Duration, w: &mut Window, cx: &mut Context<Self>) {
        if !self.hover && !self.paused && self.recording {
            for h in &mut self.hints {
                if !h.hidden && !h.pinned {
                    h.remaining = h.remaining.saturating_sub(dt);
                    h.hidden = h.remaining.is_zero();
                }
            }
        }
        if self.processing.is_some() || self.busy.is_some() {
            return;
        }
        let mode = if self.end_after {
            self.end_after = false;
            if self.transcript.is_empty() {
                return;
            }
            "final"
        } else {
            if !self.recording || self.paused || self.transcript.is_empty() {
                return;
            }
            let every = |k: &str, default: u64| {
                self.get(k, cx)
                    .parse::<u64>()
                    .unwrap_or(default)
                    .clamp(5, 3600)
                    * 1000
            };
            let ms = self.ms();
            if self.prefs.auto_notes
                && ms.saturating_sub(self.last_summary) >= every("summary_seconds", 180)
            {
                self.last_summary = ms;
                "summary"
            } else if self.prefs.automatic
                && !self.hover
                && ms.saturating_sub(self.last_hint) >= every("hint_seconds", 15)
                && self.last_analysis != self.transcript
            {
                self.last_hint = ms;
                "memory"
            } else {
                return;
            }
        };
        if let Err(e) = self.request(mode, w, cx) {
            self.message = e;
            cx.notify();
        }
    }
    pub(super) fn request(
        &mut self,
        mode: &'static str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if self.processing.is_some() || self.busy.is_some() {
            return Ok(());
        }
        let id = self
            .id
            .clone()
            .ok_or(tr("Open a meeting.", "Otwórz spotkanie."))?;
        let question = self.get("question", cx);
        if mode == "ask" && question.trim().is_empty() {
            return Err(tr("Enter a question.", "Wpisz pytanie.").into());
        }
        let attachment = self.get("attachment", cx);
        let image = if mode == "ask" && !attachment.trim().is_empty() {
            let path = Path::new(attachment.trim().trim_matches('"'));
            if fs::metadata(path).map_err(|e| e.to_string())?.len() > 4 * 1024 * 1024 {
                return Err(tr("JPEG exceeds 4 MiB.", "JPEG przekracza 4 MiB.").into());
            }
            Some(STANDARD.encode(fs::read(path).map_err(|e| e.to_string())?))
        } else {
            None
        };
        if matches!(mode, "memory" | "hint") {
            self.save_topics(cx)?;
        }
        let auto = mode == "memory";
        let snapshot = self.transcript.clone();
        let mut batch = if auto { turns(&snapshot) } else { vec![] };
        let first = batch.len().saturating_sub(80);
        batch.drain(..first);
        let extra = crate::notes::Extra {
            image,
            goal: self.get("goal", cx),
            context: self.topics.memory.clone(),
            topics: self.topics.topics.clone(),
            turns: batch,
            first_new: first,
            guidance: json!({"reviews":self.topics.memory["reviews"],"interim":self.meter["preview"],"requested":mode=="hint","while_listening":self.prefs.listen}),
            recent_hints: self.hints.iter().take(20).map(|h| h.text.clone()).collect(),
            active_hints: self
                .hints
                .iter()
                .enumerate()
                .filter(|(_, h)| !h.hidden)
                .map(|(i, h)| json!({"id":i,"text":h.text}))
                .collect(),
            last_qa: self
                .questions
                .last()
                .map(|q| format!("{} {}", q.question, q.answer.as_deref().unwrap_or_default())),
            ..Default::default()
        };
        let model = self.get(&format!("{mode}_model"), cx);
        let request = crate::Request {
            request_id: None,
            glossary: self.config(cx).keywords,
            account: self.prefs.account.clone(),
            model: model.clone(),
            mode: mode.into(),
            prompt: self.get(&format!("{mode}_prompt"), cx),
            previous: self.summary.clone(),
            question: question.clone(),
            extra,
            reply_to: self.reply,
            after: !self.recording,
        };
        let after = request.after && mode == "ask";
        let (tx, rx) = mpsc::channel();
        let tx = crate::Channel::new(tx);
        let first = tx.first.clone();
        self.stream = Some(rx);
        self.processing = Some(mode);
        self.output.clear();
        let start = Instant::now();
        self.log(if auto {
            "analysis_started"
        } else if mode == "hint" {
            "hint_started"
        } else {
            "request_started"
        });
        self.task(
            w,
            cx,
            |b| async move {
                let reply = crate::assist(State(&b), id.clone(), request, tx).await?;
                let elapsed = start.elapsed().as_millis() as u64;
                let first_ms = first
                    .get()
                    .map_or(elapsed, |t| t.duration_since(start).as_millis() as u64);
                if let Ok(sample) =
                    serde_json::from_value(json!({"first_ms":first_ms,"total_ms":elapsed}))
                {
                    let _ = crate::record_timing(
                        State(&b),
                        id,
                        if after { "followup" } else { mode }.into(),
                        model,
                        sample,
                    );
                }
                Ok(reply)
            },
            move |v, r, w, cx| {
                v.processing = None;
                v.stream = None;
                v.output.clear();
                v.log(if r.is_ok() {
                    "request_finished"
                } else {
                    "request_failed"
                });
                let Ok(reply) = r else { return };
                match mode {
                    "ask" => {
                        if v.get("question", cx) == question {
                            v.set("question", "", w, cx);
                            v.set("attachment", "", w, cx);
                        }
                        v.reply = None;
                        if v.busy.is_none() {
                            v.reload(w, cx);
                        }
                    }
                    "memory" => {
                        let mut topics = v.topics.clone();
                        if let Err(e) = merge_memory(&mut topics, &snapshot, &reply.text) {
                            v.message = e;
                            return;
                        }
                        if let Err(e) = v.commit_topics(topics, cx) {
                            v.message = e;
                            return;
                        }
                        v.last_analysis = snapshot;
                        if v.recording
                            && v.prefs.automatic
                            && !v.hover
                            && (v.prefs.listen || v.topics.memory["phase"] != "listening")
                            && let Err(e) = v.request("hint", w, cx)
                        {
                            v.message = e
                        }
                    }
                    "hint" => {
                        let mut topics = v.topics.clone();
                        v.hints_from(&reply.text, &mut topics);
                        if let Err(e) = v.commit_topics(topics, cx) {
                            v.message = e
                        }
                    }
                    _ => {
                        v.summary = reply.text;
                        if let Some(title) = reply.suggested_title {
                            v.set("title", title, w, cx);
                        }
                    }
                }
            },
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{apply_check, json, lifetime, merge_memory, store};
    #[test]
    fn checks_require_transcript_evidence_and_a_matching_review() {
        let mut topics = store::MeetingTopics::default();
        let text = "[00:01] Ja · Kiedy?\n[00:02] Ada · W piątek.";
        assert!(merge_memory(&mut topics, text, "} bad {").is_err());
        let raw=json!({"changes":[{"title":"Ignored","turn":1,"quote":"Never said"},
            {"title":"Date","turn":1,"asked":0,"quote":"W piątek","known":"W piątek","state":"answered","gaps":[]}]}).to_string();
        merge_memory(&mut topics, text, &raw).unwrap();
        assert_eq!(topics.topics.len(), 1);
        let mut check = json!({"id":"item-1","complete":true,"relevant":true,"proof":"Wrong"});
        apply_check(&mut topics, &check);
        assert!(matches!(topics.topics[0].status, store::TopicStatus::Open));
        check["proof"] = json!("piątek");
        apply_check(&mut topics, &check);
        assert!(matches!(
            topics.topics[0].status,
            store::TopicStatus::Covered
        ));
        assert_eq!(
            lifetime(&json!({"importance":"high","ttl_s":830})).as_secs(),
            600
        );
    }
}
