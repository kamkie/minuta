use crate::{
    pricing::Charge,
    store::{self, Result},
};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Recognition {
    pub commits: [u64; 2],
    pub empty: [u64; 2],
    pub recovered: [u64; 2],
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Report {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recognition: Option<Recognition>,
    pub speech: String,
    pub audio_ms: [u64; 2],
    pub audio_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub astra: Option<Task>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub astra_plan: Option<Task>,
    #[serde(default)]
    pub repair_ms: u64,
    #[serde(default)]
    pub repair_usd: Option<f64>,
    // meter() repeatedly reprices the current recording from its clock.
    // Keep repairs already paid for in this segment across those updates.
    #[serde(skip)]
    active_repairs: f64,
    #[serde(default)]
    pub partial_audio: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    audio_segments: Vec<AudioSegment>,
    pub llm_usd: f64,
    pub missing: u64,
    pub tasks: Vec<Task>,
}

// The persisted audio total includes repair, even in older resumed meetings.
// Split it once for all displays without repricing past work.
pub(crate) struct AudioCharges {
    pub transcription: Option<f64>,
    pub repair: f64,
    pub total: f64,
}

fn repair_price(ms: u64, saved: Option<f64>) -> f64 {
    saved.unwrap_or(ms as f64 / 60000.0 * crate::catalog::ORIGINAL_REPAIR)
}

impl AudioCharges {
    pub fn new(audio: Option<f64>, partial: bool, ms: u64, saved: Option<f64>) -> Self {
        let repair = repair_price(ms, saved);
        let total = audio.unwrap_or(repair);
        let transcription = audio
            .filter(|v| !partial || *v > repair)
            .map(|v| (v - repair).max(0.));
        Self {
            transcription,
            repair,
            total,
        }
    }
    pub fn from_costs(data: &serde_json::Value) -> Self {
        Self::new(
            data["audio_usd"].as_f64(),
            data["partial_audio"] == true,
            data["repair_ms"].as_u64().unwrap_or_default(),
            data["repair_usd"].as_f64(),
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct AudioSegment {
    model: String,
    ms: [u64; 2],
    usd: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Task {
    mode: String,
    model: String,
    calls: u64,
    #[serde(default)]
    plan_calls: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plan_equivalent: Option<PlanEstimate>,
    input: u64,
    cached: u64,
    output: u64,
    #[serde(default)]
    reasoning: u64,
    usd: f64,
    missing: u64,
    #[serde(default)]
    timing: Timing,
}

/// What the plan responses alone would have cost at API rates.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub(crate) struct PlanEstimate {
    pub usd: f64,
    pub missing: u64,
}

impl Task {
    fn add(&mut self, charge: &Charge, plan: bool) {
        // Snapshot legacy plan-only usage before a paid request can mix in.
        if self.plan_equivalent.is_none() && self.plan_calls > 0 {
            self.plan_equivalent = Some(self.estimate());
        }
        self.calls += 1;
        self.input += charge.input;
        self.cached += charge.cached;
        self.output += charge.output;
        self.reasoning += charge.reasoning;
        if plan {
            self.plan_calls += 1;
            let estimate = self.plan_equivalent.get_or_insert_default();
            if let Some(price) = charge.usd {
                estimate.usd += price;
            } else {
                estimate.missing += 1;
            }
        } else if let Some(price) = charge.usd {
            self.usd += price;
        } else {
            self.missing += 1;
        }
    }

    fn estimate(&self) -> PlanEstimate {
        if let Some(saved) = self.plan_equivalent {
            return saved;
        }
        // Old reports retain aggregate tokens only. Estimate the pricing tier
        // from the average request, never from the entire meeting's context.
        // A mixed task has no way to attribute historical tokens to the plan.
        let unknown = PlanEstimate {
            usd: 0.,
            missing: self.plan_calls,
        };
        if self.plan_calls == 0
            || self.plan_calls != self.calls
            || self.input == 0
            || self.output == 0
        {
            return unknown;
        }
        let Some(ordinary) = self.input.checked_sub(self.cached) else {
            return unknown;
        };
        let Some((input, read, output)) =
            crate::catalog::rates(&self.model, self.input.div_ceil(self.calls))
        else {
            return unknown;
        };
        if self.cached > 0 && read.is_none() {
            return unknown;
        }
        PlanEstimate {
            usd: (ordinary as f64 * input
                + self.cached as f64 * read.unwrap_or_default()
                + self.output as f64 * output)
                / 1_000_000.,
            missing: 0,
        }
    }
}

impl PlanEstimate {
    pub fn from_task(task: &serde_json::Value) -> Self {
        let calls = task["plan_calls"].as_u64().unwrap_or_default();
        if calls == 0 {
            return Self::default();
        }
        if let Some(usd) = task["plan_equivalent"]["usd"].as_f64() {
            return Self {
                usd,
                missing: task["plan_equivalent"]["missing"]
                    .as_u64()
                    .unwrap_or_default(),
            };
        }
        Task::deserialize(task)
            .map(|task| task.estimate())
            .unwrap_or(Self {
                usd: 0.,
                missing: calls,
            })
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Sample {
    wait_ms: Option<u64>,
    first_ms: u64,
    total_ms: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Timing {
    count: u64,
    auto: u64,
    wait_ms: u64,
    first_ms: u64,
    total_ms: u64,
    max_first_ms: u64,
    last: Sample,
}

#[derive(Default)]
pub(crate) struct Subtotal {
    pub usd: f64,
    pub missing: u64,
    pub present: bool,
    pub plan_calls: u64,
    pub calls: u64,
    pub plan: PlanEstimate,
}

impl Subtotal {
    pub fn display(&self, price: String, plan: &str) -> String {
        if self.plan_calls == 0 {
            price
        } else if self.plan_calls == self.calls && self.usd == 0. && self.missing == 0 {
            format!("{plan} × {}", self.plan_calls)
        } else {
            format!("{price} · {plan} × {}", self.plan_calls)
        }
    }
}

#[derive(Default)]
pub(crate) struct ModelCosts {
    pub live: Subtotal,
    pub final_note: Subtotal,
    pub followup: Subtotal,
    pub other: Subtotal,
}

impl ModelCosts {
    pub fn from_tasks<'a>(
        total: f64,
        tasks: impl Iterator<Item = (&'a str, f64, u64, u64, u64, PlanEstimate)>,
    ) -> Self {
        let mut costs = Self::default();
        let mut accounted = 0.;
        for (mode, usd, missing, calls, plan_calls, plan) in tasks {
            let group = match mode {
                "memory" | "corrections" | "hint" | "ask" | "summary" | "reinterpret_live" => {
                    &mut costs.live
                }
                "reinterpret" => &mut costs.other,
                "final" | "digest" | "proofread" => &mut costs.final_note,
                "followup" => &mut costs.followup,
                _ => &mut costs.other,
            };
            group.present = true;
            group.usd += usd;
            group.missing += missing;
            group.calls += calls;
            group.plan_calls += plan_calls;
            group.plan.usd += plan.usd;
            group.plan.missing += plan.missing;
            accounted += usd;
        }
        // Older totals may include charges with no per-task breakdown.
        if total - accounted > 1e-9 {
            costs.other.present = true;
            costs.other.usd += total - accounted;
        }
        costs
    }
}

impl Report {
    pub fn new(speech: &str) -> Self {
        let mut bill = Self {
            speech: speech.into(),
            ..Default::default()
        };
        bill.audio([0, 0]);
        bill
    }
    pub fn resume(&mut self, model: &str) {
        self.active_repairs = 0.;
        self.recognition = None;
        if self.audio_segments.is_empty() {
            // Import the original price verbatim, including older rates.
            self.missing += u64::from(self.audio_usd.is_none());
            self.audio_segments.push(AudioSegment {
                model: self.speech.clone(),
                ms: self.audio_ms,
                usd: self.audio_usd,
            });
        }
        if !self.audio_segments.iter().any(|s| s.model == model) {
            self.speech.push_str(" + ");
            self.speech.push_str(model);
        }
        self.audio_segments.push(AudioSegment {
            model: model.to_owned(),
            ms: [0; 2],
            usd: None,
        });
        self.audio([0; 2]);
        if self.audio_segments.last().is_some_and(|s| s.usd.is_none()) {
            self.missing += 1;
        }
    }

    pub fn audio(&mut self, ms: [u64; 2]) {
        let current = self.audio_segments.last_mut();
        let model = current
            .as_ref()
            .map_or(self.speech.as_str(), |s| s.model.as_str());
        let rate = crate::catalog::audio_rate(model);
        let usd = rate
            .map(|per_minute| {
                ms.iter().sum::<u64>() as f64 / 60_000.0 * per_minute + self.active_repairs
            })
            .or_else(|| (self.active_repairs > 0.).then_some(self.active_repairs));
        if let Some(segment) = current {
            segment.ms = ms;
            segment.usd = usd;
            self.audio_ms = [0, 1].map(|i| self.audio_segments.iter().map(|s| s.ms[i]).sum());
            self.audio_usd = Some(self.audio_segments.iter().filter_map(|s| s.usd).sum());
        } else {
            self.audio_ms = ms;
            self.audio_usd = usd;
        }
    }
    pub fn repair(&mut self, ms: u64) {
        let previous = self.repair_total();
        self.repair_ms += ms;
        let price = ms as f64 / 60000.0 * crate::catalog::repair_rate();
        self.repair_usd = Some(previous + price);
        self.add_audio_charge(price);
    }

    pub fn rolling_astra(&mut self, charge: Charge) {
        self.astra(charge, true);
        if let Some(task) = &mut self.astra_plan {
            task.mode = "rolling".into();
        }
    }

    pub fn astra(&mut self, charge: Charge, plan: bool) {
        let slot = if plan {
            &mut self.astra_plan
        } else {
            &mut self.astra
        };
        let task = slot.get_or_insert_with(|| Task {
            mode: "transcription".into(),
            model: "gpt-6.3-astra".into(),
            ..Default::default()
        });
        task.add(&charge, plan);
        if plan {
            return;
        }
        if let Some(price) = charge.usd {
            self.add_audio_charge(price);
        } else {
            self.missing += 1;
            self.partial_audio = true;
        }
    }

    fn add_audio_charge(&mut self, price: f64) {
        self.active_repairs += price;
        if let Some(segment) = self.audio_segments.last_mut() {
            segment.usd = Some(segment.usd.unwrap_or_default() + price);
        }
        if self.audio_usd.is_none() {
            self.partial_audio = true;
        }
        self.audio_usd = Some(self.audio_usd.unwrap_or_default() + price);
    }
    fn repair_total(&self) -> f64 {
        // Earlier reports stored only milliseconds at the original fixed price.
        repair_price(self.repair_ms, self.repair_usd)
    }
    #[cfg(test)]
    pub fn add(&mut self, mode: &str, model: &str, charge: Charge) {
        self.record(mode, model, charge, false)
    }
    pub fn record(&mut self, mode: &str, model: &str, charge: Charge, plan: bool) {
        let index = self
            .tasks
            .iter()
            .position(|t| t.model == model && t.mode == mode)
            .unwrap_or_else(|| {
                self.tasks.push(Task {
                    mode: mode.into(),
                    model: model.into(),
                    ..Default::default()
                });
                self.tasks.len() - 1
            });
        self.tasks[index].add(&charge, plan);
        if plan {
            return;
        }
        if let Some(price) = charge.usd {
            self.llm_usd += price;
        } else {
            self.missing += 1;
        }
    }
    pub fn record_timing(&mut self, mode: &str, model: &str, sample: Sample) -> Result<()> {
        let task = self
            .tasks
            .iter_mut()
            .find(|t| t.mode == mode && t.model == model && t.timing.count < t.calls)
            .ok_or(crate::i18n::tr(
                "No matching request.",
                "Brak pasującego wywołania.",
            ))?;
        let timing = &mut task.timing;
        if sample.first_ms > sample.total_ms {
            return Err(crate::i18n::tr(
                "Invalid response time.",
                "Nieprawidłowy czas odpowiedzi.",
            )
            .into());
        }
        if let Some(wait) = sample.wait_ms {
            timing.auto += 1;
            timing.wait_ms = timing.wait_ms.saturating_add(wait);
        }
        timing.count += 1;
        timing.first_ms = timing.first_ms.saturating_add(sample.first_ms);
        timing.total_ms = timing.total_ms.saturating_add(sample.total_ms);
        timing.max_first_ms = timing.max_first_ms.max(sample.first_ms);
        timing.last = sample;
        Ok(())
    }
    pub fn save(&self, dir: &Path) -> Result<()> {
        store::replace(
            &dir.join("costs.json"),
            serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?,
        )
    }
    pub fn load(dir: &Path) -> Option<Self> {
        serde_json::from_slice(&std::fs::read(dir.join("costs.json")).ok()?).ok()
    }
    pub fn load_for_update(dir: &Path) -> Result<Self> {
        match std::fs::read(dir.join("costs.json")) {
            Ok(data) => serde_json::from_slice(&data).map_err(|_| {
                crate::i18n::tr(
                    "Could not read the saved cost report.",
                    "Nie można odczytać zapisanego raportu kosztów.",
                )
                .to_owned()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self {
                speech: "no_earlier_data".into(),
                ..Default::default()
            }),
            Err(e) => Err(e.to_string()),
        }
    }
    pub fn markdown(&self, lang: crate::i18n::Language) -> String {
        self.cost_block(lang, false, true, true)
    }

    pub fn update_markdown(&self, md: &str, current: &Self) -> Option<String> {
        use crate::i18n::Language;
        for lang in [Language::English, Language::Polish] {
            // Before plan labels, both repair layouts displayed only dollar amounts.
            for (legacy, show_plan, equivalent) in [
                (false, true, true),
                (false, true, false),
                (false, false, false),
                (true, false, false),
            ] {
                let prior = self.cost_block(lang, legacy, show_plan, equivalent);
                for crlf in [false, true] {
                    let lines = |s: &str| {
                        if crlf {
                            s.replace('\n', "\r\n")
                        } else {
                            s.to_owned()
                        }
                    };
                    let block = lines(&prior);
                    if md.contains(&block) {
                        return Some(md.replacen(&block, &lines(&current.markdown(lang)), 1));
                    }
                }
            }
        }
        None
    }

    fn cost_block(
        &self,
        lang: crate::i18n::Language,
        legacy: bool,
        show_plan: bool,
        equivalent: bool,
    ) -> String {
        let charges = AudioCharges::new(
            self.audio_usd,
            self.partial_audio,
            self.repair_ms,
            self.repair_usd,
        );
        let speech = self
            .speech
            .split(" + ")
            .map(|model| match model {
                "no_earlier_data" | "Brak wcześniejszych danych" | "No earlier data" => {
                    lang.text("No earlier data", "Brak wcześniejszych danych")
                }
                model => model,
            })
            .collect::<Vec<_>>()
            .join(" + ");
        let audio = if legacy {
            self.audio_usd
        } else {
            charges.transcription
        };
        let audio = audio.map_or_else(
            || lang.text("rate unavailable", "brak stawki").into(),
            |v| format!("{v:.6} USD"),
        );
        let costs = ModelCosts::from_tasks(
            self.llm_usd,
            self.tasks.iter().map(|t| {
                (
                    t.mode.as_str(),
                    t.usd,
                    t.missing,
                    t.calls,
                    t.plan_calls,
                    t.estimate(),
                )
            }),
        );
        let mut llm = String::new();
        let mut plan = self
            .astra_plan
            .as_ref()
            .map(Task::estimate)
            .unwrap_or_default();
        let mut plan_calls = self.astra_plan.as_ref().map_or(0, |t| t.plan_calls);
        for (name, group) in [
            (lang.text("Live LLM", "LLM na żywo"), costs.live),
            (lang.text("Final note", "Notatka końcowa"), costs.final_note),
            (
                lang.text("Post-meeting questions", "Pytania po spotkaniu"),
                costs.followup,
            ),
            (lang.text("Other LLM", "Pozostałe LLM"), costs.other),
        ] {
            if group.present {
                let mut amount = format!("{:.6} USD", group.usd);
                if show_plan {
                    amount = group.display(amount, lang.text("ChatGPT plan", "Plan ChatGPT"));
                }
                if equivalent && group.plan_calls > 0 {
                    plan_calls += group.plan_calls;
                    plan.usd += group.plan.usd;
                    plan.missing += group.plan.missing;
                    let value = if group.plan.missing >= group.plan_calls {
                        lang.text("unpriced", "brak wyceny").to_owned()
                    } else {
                        format!("{:.6} USD", group.plan.usd)
                    };
                    let unit = if group.plan.missing > 0 {
                        lang.text("partial API equivalent", "częściowo wg stawek API")
                    } else {
                        lang.text("at API rates", "wg stawek API")
                    };
                    amount.push_str(&format!(" ({value} {unit})"));
                }
                llm.push_str(&format!("- {name} — {amount}\n"));
            }
        }
        if self.missing > 0 {
            llm.push_str(&localized_format!(
                lang,
                "- Unpriced requests — {}\n",
                "- Wywołania bez wyceny — {}\n",
                self.missing
            ));
        }
        let total = charges.total + self.llm_usd;
        let partial = self.partial_audio || self.audio_usd.is_none() || self.missing > 0;
        let label = if plan_calls > 0 && partial {
            lang.text("Partial API charges", "Opłaty API (częściowe)")
        } else if plan_calls > 0 {
            lang.text("API charges", "Opłaty API")
        } else if partial {
            lang.text("Partial total", "Suma częściowa")
        } else {
            lang.text("Total", "Razem")
        };
        let audio = if self.partial_audio {
            localized_format!(
                lang,
                "{audio} (some audio unpriced)",
                "{audio} (część audio bez wyceny)"
            )
        } else {
            audio
        };
        let mut included = self.astra.as_ref().map_or_else(String::new, |task| {
            localized_format!(
                lang,
                "  - Includes Astra after Stop × {} — {:.6} USD\n",
                "  - W tym Astra po zatrzymaniu × {} — {:.6} USD\n",
                task.calls,
                task.usd
            )
        });
        if let Some(task) = &self.astra_plan {
            let estimate = task.estimate();
            let value = if estimate.missing >= task.plan_calls {
                lang.text("unpriced", "brak wyceny").to_string()
            } else {
                format!(
                    "{}{:0.6} USD",
                    if estimate.missing > 0 { "≥ " } else { "≈ " },
                    estimate.usd
                )
            };
            let label = if task.mode == "rolling" {
                "Astra"
            } else {
                lang.text("Astra after Stop", "Astra po zatrzymaniu")
            };
            included.push_str(&localized_format!(
                lang,
                "  - {label} · Codex × {} — ChatGPT plan ({value} at API rates)\n",
                "  - {label} · Codex × {} — Plan ChatGPT ({value} wg stawek API)\n",
                task.calls
            ));
        }
        let correction = if self.repair_ms == 0 {
            String::new()
        } else if !legacy {
            localized_format!(
                lang,
                "- Transcript repair (gpt-transcribe) — {:.6} USD\n",
                "- Naprawa transkrypcji (gpt-transcribe) — {:.6} USD\n",
                charges.repair
            )
        } else {
            localized_format!(
                lang,
                "- Including repair (gpt-transcribe) — {:.6} USD\n",
                "- W tym korekta (gpt-transcribe) — {:.6} USD\n",
                self.repair_total()
            )
        };
        let equivalent_line = if plan_calls > 0 {
            let incomplete = partial || plan.missing > 0;
            let title = if incomplete {
                lang.text("Partial API equivalent", "Suma częściowa wg stawek API")
            } else {
                lang.text("API equivalent", "Łącznie wg stawek API")
            };
            let value = total + plan.usd;
            let amount = if incomplete && value == 0. {
                lang.text("unpriced", "brak wyceny").to_owned()
            } else {
                format!("{value:.6} USD")
            };
            format!("- {title} — {amount}\n")
        } else {
            String::new()
        };
        localized_format!(
            lang,
            "## Estimated API cost\n\n- Transcription ({}) — {audio}\n{included}{correction}{llm}- {label} — {total:.6} USD\n{equivalent_line}\n",
            "## Szacowany koszt API\n\n- Transkrypcja ({}) — {audio}\n{included}{correction}{llm}- {label} — {total:.6} USD\n{equivalent_line}\n",
            speech
        )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn astra_after_stop_counts_once_as_audio_across_resume_and_preserves_legacy_reports() {
        let mut report:Report=serde_json::from_value(serde_json::json!({"speech":"whisper","audio_usd":0.0,"audio_ms":[0,12000],"llm_usd":0.0,"missing":0,"tasks":[]})).unwrap();
        let charge = Charge {
            input: 100,
            cached: 0,
            output: 25,
            reasoning: 5,
            usd: Some(0.01),
        };
        report.astra(charge.clone(), false);
        report.audio([0, 12000]);
        report.repair(1000);
        report.resume("whisper");
        report.astra(charge, false);
        report.audio([0, 5000]);
        assert_eq!(report.llm_usd, 0.);
        assert_eq!(report.astra.as_ref().unwrap().calls, 2);
        assert!((report.audio_usd.unwrap() - report.repair_usd.unwrap() - 0.02).abs() < 1e-10);
        assert!(
            report
                .markdown(crate::i18n::Language::English)
                .contains("Includes Astra after Stop × 2")
        );
    }
    #[test]
    fn preview_charges_stay_separate_from_final_notes() {
        let costs = super::ModelCosts::from_tasks(
            0.03,
            [
                ("reinterpret_live", 0.01, 0, 1, 0, Default::default()),
                ("reinterpret", 0.02, 0, 1, 0, Default::default()),
            ]
            .into_iter(),
        );
        assert_eq!(costs.live.usd, 0.01);
        assert_eq!(costs.other.usd, 0.02);
        assert!(!costs.final_note.present);
    }
    #[test]
    fn exports_split_model_costs_in_both_languages() {
        use crate::i18n::Language;
        let mut report = Report::new("whisper");
        for (mode, usd) in [
            ("hint", 0.1),
            ("summary", 0.2),
            ("final", 0.4),
            ("followup", 0.05),
        ] {
            report.add(
                mode,
                "model",
                Charge {
                    input: 10,
                    cached: 0,
                    output: 4,
                    reasoning: 0,
                    usd: Some(usd),
                },
            );
        }
        let en = report.markdown(Language::English);
        assert!(en.contains("Live LLM — 0.300000 USD"));
        assert!(en.contains("Final note — 0.400000 USD"));
        assert!(en.contains("Post-meeting questions — 0.050000 USD"));
        let pl = report.markdown(Language::Polish);
        assert!(pl.contains("Notatka końcowa — 0.400000 USD"));
        assert!(pl.contains("LLM na żywo — 0.300000 USD"));
    }

    #[test]
    fn plan_exports_upgrade_the_generated_block_only() {
        use crate::i18n::Language;
        let mut report = Report::new("whisper");
        let charge = |usd| Charge {
            input: 100,
            cached: 10,
            output: 20,
            reasoning: 0,
            usd,
        };
        report.record("memory", "model", charge(Some(0.20)), true);
        report.record("final", "model", charge(Some(0.10)), true);
        report.record("memory", "model", charge(Some(0.03)), false);
        for (lang, paid, equivalent, partial) in [
            (
                Language::English,
                "API charges",
                "API equivalent",
                "Partial API equivalent",
            ),
            (
                Language::Polish,
                "Opłaty API",
                "Łącznie wg stawek API",
                "Suma częściowa wg stawek API",
            ),
        ] {
            let block = report.markdown(lang);
            assert!(block.contains(&format!("{paid} — 0.030000 USD")));
            assert!(block.contains(&format!("{equivalent} — 0.330000 USD")));
            let prior = report.cost_block(lang, false, true, false);
            let original = format!("Before\n{prior}After");
            let expected = format!("Before\n{block}After");
            assert_eq!(report.update_markdown(&original, &report), Some(expected));
            assert!(
                report
                    .update_markdown(&original.replace("USD", "edited"), &report)
                    .is_none()
            );
            let mut more = report.clone();
            more.record("ask", "model", charge(None), true);
            assert!(
                report
                    .update_markdown(&block, &more)
                    .unwrap()
                    .contains(&format!("{partial} — 0.330000 USD"))
            );
        }
    }

    #[test]
    fn plan_usage_preserves_tokens_without_api_charges() {
        let mut report = Report::default();
        let usage = Charge {
            input: 40,
            output: 25,
            cached: 5,
            reasoning: 2,
            usd: Some(0.05),
        };
        report.record("ask", "model", usage.clone(), true);
        assert_eq!(report.llm_usd, 0.);
        assert!(
            report
                .markdown(crate::i18n::Language::Polish)
                .contains("Plan ChatGPT × 1")
        );
        report.add("ask", "model", usage);
        assert!(
            report
                .markdown(crate::i18n::Language::English)
                .contains("0.050000 USD · ChatGPT plan × 1")
        );
        assert_eq!(report.llm_usd, 0.05);
        assert_eq!(report.tasks[0].plan_calls, 1);
        assert_eq!(report.tasks[0].input, 80);
    }
    use super::*;
    #[test]
    fn missing_history_uses_the_export_language_even_after_resume() {
        use crate::i18n::Language;
        let dir = tempfile::tempdir().unwrap();
        let mut report = Report::load_for_update(dir.path()).unwrap();
        assert_eq!(report.speech, "no_earlier_data");
        report.resume("whisper");
        assert!(
            report
                .markdown(Language::Polish)
                .contains("Brak wcześniejszych danych + whisper")
        );
        report.speech = "Brak wcześniejszych danych + whisper".into();
        assert!(
            report
                .markdown(Language::English)
                .contains("No earlier data + whisper")
        );
    }

    #[test]
    fn resume_preserves_saved_rates_tasks_and_repeated_meter_reads() {
        let mut r = Report::new("gpt-live-transcribe");
        r.audio([60_000, 0]);
        r.audio_usd = Some(0.021); // historical price
        r.add(
            "followup",
            "test",
            Charge {
                input: 10,
                cached: 0,
                output: 5,
                reasoning: 0,
                usd: Some(0.01),
            },
        );
        r.resume("gpt-transcribe");
        r.audio([0, 20_000]);
        r.audio([0, 60_000]);
        let mut r: Report = serde_json::from_slice(&serde_json::to_vec(&r).unwrap()).unwrap();
        r.resume("gpt-live-transcribe");
        r.audio([30_000, 30_000]);
        assert_eq!(r.audio_ms, [90_000, 90_000]);
        assert!((r.audio_usd.unwrap() - 0.0425).abs() < 1e-10);
        assert_eq!(r.speech, "gpt-live-transcribe + gpt-transcribe");
        assert_eq!(r.tasks[0].calls, 1);
        assert_eq!(r.llm_usd, 0.01);
        assert_eq!(r.missing, 0);
    }

    #[test]
    fn live_meter_keeps_repairs_once_across_refreshes_and_resume() {
        let mut r = Report::new("gpt-live-transcribe");
        r.audio([0, 60_000]);
        let speech = r.audio_usd.unwrap();
        r.repair(2500);
        r.audio([0, 60_000]);
        r.audio([0, 60_000]);
        assert!((r.audio_usd.unwrap() - speech - r.repair_total()).abs() < 1e-10);
        r.resume("gpt-live-transcribe");
        r.repair(1000);
        r.audio([30_000, 30_000]);
        assert!((r.audio_usd.unwrap() - 2. * speech - r.repair_total()).abs() < 1e-10);
        let mut saved: Report = serde_json::from_slice(&serde_json::to_vec(&r).unwrap()).unwrap();
        saved.resume("gpt-live-transcribe");
        saved.audio([0, 60_000]);
        assert!((saved.audio_usd.unwrap() - 3. * speech - saved.repair_total()).abs() < 1e-10);
        assert_eq!(saved.repair_ms, 3500);
    }

    #[test]
    fn repair_is_separate_in_new_and_upgraded_exports() {
        use crate::i18n::Language;
        let mut old = Report::new("gpt-live-transcribe");
        old.audio([60_000, 0]);
        old.repair(60_000);
        old.tasks.push(Task {
            mode: "memory".into(),
            calls: 4,
            plan_calls: 4,
            ..Default::default()
        });
        let mut updated = old.clone();
        updated.repair(60_000);
        for lang in [Language::English, Language::Polish] {
            let fresh = updated.markdown(lang);
            assert!(fresh.contains("gpt-live-transcribe) — 0.017000 USD"));
            assert!(fresh.contains("gpt-transcribe) — 0.009000 USD"));
            assert!(fresh.contains("0.026000 USD"));
            assert!(fresh.contains("× 4"));
            for (legacy, show_plan) in [(false, true), (false, false), (true, false)] {
                let prior = old.cost_block(lang, legacy, show_plan, false);
                assert_eq!(prior.contains("× 4"), show_plan);
                let mut doc = format!("User notes\n{prior}Transcript");
                let mut expected = format!("User notes\n{fresh}Transcript");
                for _ in 0..2 {
                    assert_eq!(
                        old.update_markdown(&doc, &updated).as_ref(),
                        Some(&expected)
                    );
                    assert!(
                        old.update_markdown(&doc.replace("USD", "edited"), &updated)
                            .is_none()
                    );
                    doc = doc.replace('\n', "\r\n");
                    expected = expected.replace('\n', "\r\n");
                }
            }
        }
    }

    #[test]
    fn repair_total_carries_historical_charges_into_new_repairs() {
        let mut r = Report::new("gpt-transcribe");
        r.repair_ms = 60000;
        assert_eq!(r.repair_total(), 0.0045);
        r.repair_usd = Some(0.01);
        r.repair(60000);
        assert!((r.repair_total() - 0.0145).abs() < 1e-10);
        assert!(
            r.markdown(crate::i18n::Language::English)
                .contains("0.014500 USD")
        );
    }

    #[test]
    fn repairs_preserve_an_unknown_audio_rate() {
        let mut r = Report::new("unknown");
        r.repair(60000);
        assert_eq!(r.missing, 0);
        assert!(
            r.markdown(crate::i18n::Language::English)
                .contains("Partial total")
        );
        assert!(
            r.markdown(crate::i18n::Language::Polish)
                .contains("część audio bez wyceny")
        );
    }

    #[test]
    fn missing_history_does_not_hide_new_audio_charges() {
        let mut r = Report::new("unknown");
        r.resume("gpt-transcribe");
        r.audio([60_000, 0]);
        r.resume("whisper");
        assert_eq!(r.audio_usd, Some(0.0045));
        assert_eq!(r.missing, 1);
    }

    #[test]
    fn sums_audio_lanes_without_double_counting_meter_reads() {
        let mut r = Report::new("gpt-live-transcribe");
        r.audio([15000, 30000]);
        r.audio([30000, 30000]);
        assert_eq!(r.audio_usd, Some(0.017));
        for (engine, usd) in [
            ("gpt-transcribe", 0.0045),
            ("gemini-transcribe-live-1", 0.0064),
            ("gemini-3.5-transcribe-live", 0.009),
            ("whisper", 0.0),
        ] {
            let mut r = Report::new(engine);
            r.audio([0, 60000]);
            assert_eq!(r.audio_usd, Some(usd));
        }
    }
    #[test]
    fn timings_upgrade_old_reports_and_exclude_manual_wait() {
        let mut r = Report::new("whisper");
        r.tasks.push(serde_json::from_str(r#"{"mode":"hint","model":"test","calls":2,"input":0,"cached":0,"output":0,"usd":0,"missing":0}"#).unwrap());
        for wait_ms in [Some(7500), None] {
            r.record_timing(
                "hint",
                "test",
                Sample {
                    wait_ms,
                    first_ms: 550,
                    total_ms: 1520,
                },
            )
            .unwrap();
        }
        assert!(r.record_timing("hint", "test", Sample::default()).is_err());
        let saved: Report = serde_json::from_slice(&serde_json::to_vec(&r).unwrap()).unwrap();
        let t = &saved.tasks[0].timing;
        assert_eq!((t.count, t.auto, t.wait_ms), (2, 1, 7500));
        assert_eq!((t.first_ms, t.total_ms, t.max_first_ms), (1100, 3040, 550));
        assert_eq!(t.last.wait_ms, None);
    }
    #[test]
    fn responses_usage_bills_cached_input_once_per_completed_lane() {
        let mut report = Report::new("whisper");
        let usage = serde_json::json!({"usage":{"input_tokens":1200,"input_tokens_details":{"cached_tokens":1024},"output_tokens":30}});
        let model = "gpt-6.1-terra";
        let charge = crate::pricing::price(model, &usage);
        for lane in ["memory", "hint", "ask"] {
            report.add(lane, model, charge.clone());
        }
        assert_eq!(report.tasks.len(), 3);
        assert!(
            report
                .tasks
                .iter()
                .all(|t| (t.calls, t.input, t.cached, t.output) == (1, 1200, 1024, 30))
        );
        assert!((report.llm_usd - 3. * charge.usd.unwrap()).abs() < 1e-10);
    }

    #[test]
    fn unknown_model_keeps_partial_total_and_persisted_breakdown() {
        let mut r = Report::new("whisper");
        for mode in ["hint", "summary", "hint"] {
            r.add(
                mode,
                "model",
                Charge {
                    input: 200,
                    cached: 40,
                    output: 50,
                    reasoning: 15,
                    usd: Some(0.005),
                },
            );
        }
        r.add(
            "ask",
            "unknown",
            Charge {
                input: 40,
                cached: 0,
                output: 20,
                reasoning: 0,
                usd: None,
            },
        );
        let saved: Report = serde_json::from_slice(&serde_json::to_vec(&r).unwrap()).unwrap();
        assert_eq!(saved.tasks.len(), 3);
        assert_eq!(saved.tasks[0].calls, 2);
        assert_eq!(saved.tasks[0].input, 400);
        assert_eq!(saved.tasks[0].reasoning, 30);
        assert_eq!(saved.missing, 1);
        assert!(
            saved
                .markdown(crate::i18n::Language::Polish)
                .contains("Suma częściowa — 0.015000 USD")
        );
    }
}
