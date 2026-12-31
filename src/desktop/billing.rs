use super::view::{clock, column, heading, row};
use super::*;
fn count(value: &Value) -> u64 {
    value.as_u64().unwrap_or_default()
}
fn price(v: &Value) -> String {
    if count(&v["calls"]) > 0 && v["missing"] == v["calls"] {
        return t("unpriced").into();
    }
    v["usd"]
        .as_f64()
        .map_or_else(|| t("unpriced").into(), |x| format!("{x:.5} USD"))
}
// A cache hit is a reused input token. Sum the counts before dividing so
// small calls, models and short meetings do not get disproportionate weight.
pub(super) fn cache_rate(tasks: &[Value], mode: &str) -> Option<String> {
    if !matches!(mode, "hint" | "memory") {
        return None;
    }
    cache_hit(tasks.iter().filter(|task| task["mode"] == mode))
}

fn cache_hit<'a>(tasks: impl Iterator<Item = &'a Value>) -> Option<String> {
    cache_ratio(tasks).map(|share| format!("{:.1}%", 100. * share))
}

fn cache_ratio<'a>(tasks: impl Iterator<Item = &'a Value>) -> Option<f64> {
    let (mut input, mut cached) = (0_u128, 0_u128);
    for task in tasks {
        let (Some(tokens), Some(hits)) = (task["input"].as_u64(), task["cached"].as_u64()) else {
            continue;
        };
        if hits <= tokens {
            input += u128::from(tokens);
            cached += u128::from(hits);
        }
    }
    (input > 0).then_some(cached as f64 / input as f64)
}

fn tasks(cost: &Value) -> &[Value] {
    cost["tasks"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}

/// Share of cached input tokens, from 0 to 1.
pub(super) fn cache_share(cost: &Value) -> Option<f32> {
    cache_ratio(tasks(cost).iter()).map(|share| share as f32)
}

/// Total cost and cache hits on one short line.
pub(super) fn summary(cost: &Value) -> String {
    match totals(cost) {
        (total, Some(hit)) => format!("{total} · {hit}"),
        (total, None) => total,
    }
}

pub(super) fn totals(cost: &Value) -> (String, Option<String>) {
    let spent = Spent::new(cost);
    let usd = spent.audio + spent.thinking;
    let partial = spent.partial_audio || spent.partial_thinking;
    let total = if partial && usd == 0. {
        "—".into()
    } else {
        let prefix = if partial { "≥ " } else { "" };
        // Cents hide the first charges of a meeting.
        let digits = if usd > 0. && usd < 0.01 { 4 } else { 2 };
        format!("{prefix}${usd:.digits$}")
    };
    (total, cache_hit(tasks(cost).iter()))
}

struct Spent {
    audio: f64,
    thinking: f64,
    partial_audio: bool,
    partial_thinking: bool,
}

impl Spent {
    fn new(cost: &Value) -> Self {
        let audio = crate::costs::AudioCharges::from_costs(cost);
        // llm_usd already includes all paid tasks. Only plan estimates are separate.
        let mut thinking = cost["llm_usd"].as_f64().unwrap_or_default();
        let mut partial_thinking = false;
        // Report::resume counts unpriced audio segments alongside missing paid calls.
        // A later repair can give such a segment a nonzero price.
        let mut missing_audio = count(&cost["missing"]);
        for task in tasks(cost) {
            let plan = crate::costs::PlanEstimate::from_task(task);
            thinking += plan.usd;
            let missing = count(&task["missing"]);
            missing_audio = missing_audio.saturating_sub(missing);
            partial_thinking |= plan.missing > 0 || missing > 0;
        }
        let plan = crate::costs::PlanEstimate::from_task(&cost["astra_plan"]);
        let audio_total = audio.total + plan.usd;
        let partial_audio = audio.transcription.is_none()
            || cost["partial_audio"] == true
            || missing_audio > 0
            || plan.missing > 0;
        Self {
            audio: audio_total,
            thinking,
            partial_audio,
            partial_thinking,
        }
    }
}

/// One meeting clock and the same two cost buckets during and after recording.
pub(super) fn meeting_metrics(cost: &Value, ms: u64) -> [(&'static str, String); 4] {
    let Spent {
        audio: audio_total,
        thinking,
        partial_audio,
        partial_thinking,
    } = Spent::new(cost);
    let partial = partial_audio || partial_thinking;
    let money = |usd: f64, incomplete: bool, hourly: bool| {
        if (incomplete && usd == 0.) || (hourly && ms == 0) {
            return "—".into();
        }
        let prefix = if incomplete { "≥ " } else { "" };
        if hourly {
            format!("{prefix}{:.3} USD/h", usd * 3_600_000. / ms as f64)
        } else {
            format!("{prefix}{usd:.4} USD")
        }
    };
    [
        (t("Audio"), money(audio_total, partial_audio, false)),
        (t("Thinking"), money(thinking, partial_thinking, false)),
        (
            t("Cache hit"),
            cache_hit(tasks(cost).iter()).unwrap_or_else(|| "—".into()),
        ),
        (
            t("Cumulative rate"),
            money(audio_total + thinking, partial, true),
        ),
    ]
}

pub(super) fn with_plan_price(
    label: String,
    plan: crate::costs::PlanEstimate,
    calls: u64,
) -> String {
    if calls == 0 {
        return label;
    }
    let value = if plan.missing >= calls {
        t("unpriced").to_owned()
    } else if plan.missing > 0 {
        format!("≥ {:.4} USD", plan.usd)
    } else {
        format!("≈ {:.4} USD", plan.usd)
    };
    format!("{label} · {value}")
}

fn task_price(task: &Value) -> String {
    let plan = count(&task["plan_calls"]);
    let price = if plan > 0 && plan == count(&task["calls"]) {
        with_plan_price(
            t("ChatGPT plan").into(),
            crate::costs::PlanEstimate::from_task(task),
            plan,
        )
    } else {
        price(task)
    };
    let mode = task["mode"].as_str().unwrap_or_default();
    match cache_rate(std::slice::from_ref(task), mode) {
        Some(rate) => format!("{price} · {rate} {}", t("cached")),
        None => price,
    }
}

fn task_label(mode: &str) -> &str {
    t(match mode {
        "memory" => "Live analysis · Topics and Hints",
        "hint" => "Hints",
        "corrections" => "Live audio corrections",
        "summary" => "Live notes",
        "proofread" => "Transcript proofreading",
        "reinterpret_live" | "reinterpret" => "Selected turn review",
        "final" => "Final note",
        "digest" => return tr("Astra drafts", "Szkice Astry"),
        "ask" => "Live questions",
        "followup" => "Post-meeting questions",
        _ => "Other LLM",
    })
}

fn tokens(task: &Value) -> String {
    let mut line = format!(
        "{}{}{}{}{}{}",
        t("Input tokens "),
        count(&task["input"]),
        t(" (including cached "),
        count(&task["cached"]),
        t(") · output "),
        count(&task["output"])
    );
    let n = count(&task["reasoning"]);
    if n > 0 {
        line.push_str(&format!("{}{n})", t(" (including reasoning ")));
    }
    line
}
fn audio_lines(data: &Value) -> Vec<String> {
    let mut lines = vec![];
    for (i, k) in ["Microphone", "Computer"].iter().enumerate() {
        let ms = count(&data["audio_ms"][i]);
        let mut line = format!("{} · {}", t(k), clock(ms));
        for (field, label) in [
            ("commits", " · phrases sent "),
            ("empty", " · empty results "),
            ("recovered", " · recovered from preview "),
        ] {
            let n = count(&data["recognition"][field][i]);
            if n > 0 {
                line.push_str(&format!("{}{n}", t(label)));
            }
        }
        if ms > 0 || count(&data["recognition"]["commits"][i]) > 0 {
            lines.push(line);
        }
    }
    for (i, s) in data["audio_segments"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        lines.push(format!(
            "{}{} · {} · {}",
            t("Segment "),
            i + 1,
            s["model"].as_str().unwrap_or("—"),
            // A segment can include repair or Astra charges in addition to live speech.
            if (count(&data["repair_ms"]) > 0 || data["astra"].is_object()) && s["usd"].is_number()
            {
                clock(count(&s["ms"][0]) + count(&s["ms"][1]))
            } else {
                price(s)
            }
        ));
    }
    lines
}

fn aggregate(rows: &[&Value]) -> (Value, u64, usize) {
    let mut plan = crate::costs::PlanEstimate::default();
    let mut plan_calls = 0;
    let (mut audio, mut usage, mut missing, mut ms, mut count) = (0., 0., 0, 0, 0);
    let (mut repair_ms, mut repair_usd) = (0u64, 0.);
    let mut tasks = vec![];
    let mut partial = false;
    for m in rows {
        let c = &m["costs"];
        if !c.is_object() {
            continue;
        }
        count += 1;
        ms += m["duration"].as_u64().unwrap_or_default();
        let charges = crate::costs::AudioCharges::from_costs(c);
        audio += charges.total;
        let estimate = crate::costs::PlanEstimate::from_task(&c["astra_plan"]);
        plan_calls += c["astra_plan"]["plan_calls"].as_u64().unwrap_or_default();
        plan.usd += estimate.usd;
        plan.missing += estimate.missing;
        repair_ms += c["repair_ms"].as_u64().unwrap_or_default();
        repair_usd += charges.repair;
        usage += c["llm_usd"].as_f64().unwrap_or_default();
        missing += c["missing"].as_u64().unwrap_or_default() + u64::from(c["audio_usd"].is_null());
        partial |= c["partial_audio"] == true || c["audio_usd"].is_null();
        tasks.extend(c["tasks"].as_array().into_iter().flatten());
    }
    (
        json!({"audio_usd":audio,"repair_ms":repair_ms,"repair_usd":repair_usd,"llm_usd":usage,"missing":missing,"partial_audio":partial,"tasks":tasks,
            "astra_plan":{"plan_calls":plan_calls,"plan_equivalent":plan}}),
        ms,
        count,
    )
}

impl Desktop {
    pub(super) fn costs(&self, cx: &Context<Self>) -> Div {
        let mut d = column().gap_2().flex_shrink_0();
        if self.accounts["chatgpt"][&self.prefs.account]["registered"] == true {
            d = d.child(self.button(A::ChatUsage, t("Manage ChatGPT usage"), cx));
        }
        let c = cx.theme().colors;
        if self.ui.bill && self.meter["costs"].is_object() {
            let data = &self.meter["costs"];
            d = d.child(heading(
                format!(
                    "{}{}{}",
                    t("This meeting · "),
                    clock(self.ms()),
                    t(" excluding pauses")
                ),
                c.muted_foreground,
            ));
            for (k, v) in meeting_metrics(data, self.ms()) {
                d = d.child(
                    row()
                        .flex_wrap()
                        .justify_between()
                        .child(div().text_color(c.muted_foreground).child(k))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(v)),
                );
            }
            if data["missing"].as_u64().unwrap_or_default() > 0 {
                d = d.child(self.small(format!(
                    "{}{}{}",
                    t("No usage or rate data for "),
                    count(&data["missing"]),
                    t(" requests. They are excluded from the total.")
                )));
            }
            d = d.child(heading(t("Meeting analysis"), c.muted_foreground));
            if data["tasks"].as_array().is_none_or(Vec::is_empty) {
                d = d.child(self.small(t("No model responses.")));
            }
            for task in data["tasks"].as_array().into_iter().flatten() {
                let label = task_label(task["mode"].as_str().unwrap_or_default());
                d = d
                    .child(
                        row()
                            .flex_wrap()
                            .gap_1p5()
                            .justify_between()
                            .child(format!("{label} × {}", count(&task["calls"])))
                            .child(
                                self.small(task["model"].as_str().unwrap_or_default().to_owned()),
                            ),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(task_price(task)),
                    );
                let plan = count(&task["plan_calls"]);
                if plan > 0 && plan < count(&task["calls"]) {
                    d = d.child(self.small(with_plan_price(
                        format!("{} × {plan}", t("ChatGPT plan")),
                        crate::costs::PlanEstimate::from_task(task),
                        plan,
                    )));
                }
                let timing = &task["timing"];
                if let Some(n) = timing["count"].as_f64().filter(|n| *n > 0.) {
                    d = d.child(self.small(format!(
                        "{} · {} · {}",
                        t("Wait"),
                        t("First text"),
                        t("Total")
                    )));
                    for (key, value, count) in
                        [("Last", &timing["last"], 1.), ("Average time", timing, n)]
                    {
                        let stats = ["wait_ms", "first_ms", "total_ms"].map(|k| {
                            let denom = if k == "wait_ms" && key == "Average time" {
                                timing["auto"].as_f64().unwrap_or_default()
                            } else {
                                count
                            };
                            value[k].as_f64().filter(|_| denom > 0.).map_or_else(
                                || "—".to_string(),
                                |x| format!("{:.2}s", x / denom / 1000.),
                            )
                        });
                        d = d.child(self.small(format!("{}   {}", t(key), stats.join(" · "))));
                    }
                    d = d.child(self.small(format!(
                        "{}{n}{}{:.2}s",
                        t("Samples: "),
                        t(" · Longest time to first text: "),
                        timing["max_first_ms"].as_f64().unwrap_or_default() / 1000.
                    )));
                }
                d = d.child(self.small(tokens(task)));
            }
            let charges = crate::costs::AudioCharges::from_costs(data);
            let section = |label: &'static str, price: Option<f64>| {
                row()
                    .justify_between()
                    .flex_wrap()
                    .child(heading(label, c.muted_foreground))
                    .child(self.small(price.map_or_else(
                        || t("rate unavailable").to_owned(),
                        |usd| format!("{usd:.5} USD"),
                    )))
            };
            d = d
                .child(
                    section(t("Transcript"), charges.transcription)
                        .id("transcription-charge")
                        .test_support(),
                )
                .child(data["speech"].as_str().unwrap_or_default().to_owned());
            for line in audio_lines(data) {
                d = d.child(self.small(line));
            }
            for astra in [&data["astra"], &data["astra_plan"]]
                .into_iter()
                .filter(|v| v.is_object())
            {
                d = d
                    .child(self.small(format!(
                        "{} × {} · {}",
                        if astra["mode"] == "rolling" {
                            tr("Includes Astra", "W tym Astra")
                        } else {
                            tr("Includes Astra after Stop", "W tym Astra po zatrzymaniu")
                        },
                        count(&astra["calls"]),
                        task_price(astra)
                    )))
                    .child(self.small(tokens(astra)));
            }
            let ms = count(&data["repair_ms"]);
            if ms > 0 {
                d = d
                    .child(
                        section(t("Transcript repair"), Some(charges.repair))
                            .id("repair-charge")
                            .test_support(),
                    )
                    .child("gpt-transcribe")
                    .child(self.small(format!(
                        "{} · {:.2} s",
                        t("Audio re-transcribed"),
                        ms as f64 / 1000.
                    )));
            }
        } else {
            let mut options = vec![("", t("All meetings").into())];
            for m in &self.spending {
                if let Some(month) = m["id"].as_str().and_then(|id| id.get(..6))
                    && !options.iter().any(|o| o.0 == month)
                {
                    options.push((month, format!("{}-{}", &month[..4], &month[4..])));
                }
            }
            d = d
                .child(t("Period"))
                .child(self.menu(A::Period, &self.ui.period, options, cx));
            let rows = self
                .spending
                .iter()
                .filter(|m| {
                    m["id"]
                        .as_str()
                        .unwrap_or_default()
                        .starts_with(&self.ui.period)
                })
                .collect::<Vec<_>>();
            let (total, ms, count) = aggregate(&rows);
            if count > 0 {
                for (name, value) in super::meeting::values(&total, ms) {
                    d = d.child(row().flex_wrap().justify_between().child(name).child(value));
                }
            }
            d = d.child(self.small(format!(
                "{}{count}{}{}{}",
                t("Priced meetings: "),
                t(" of "),
                rows.len(),
                t(". Older meetings without data are excluded.")
            )));
            if total["missing"] != 0 {
                d = d.child(self.small(t("The total excludes unpriced items.")));
            }
            for m in rows {
                let cost = &m["costs"];
                d = d
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .child(m["title"].as_str().unwrap_or_default().to_owned()),
                    )
                    .child(self.small(view::stamp(m["id"].as_str().unwrap_or_default())));
                if cost.is_null() {
                    d = d.child(self.small(t("No cost data")));
                    continue;
                }
                for (name, value) in
                    super::meeting::values(cost, m["duration"].as_u64().unwrap_or_default())
                {
                    d = d.child(
                        row()
                            .flex_wrap()
                            .justify_between()
                            .child(self.small(name))
                            .child(self.small(value)),
                    );
                }
            }
            d = d.child(self.button(A::Prices, tr("Update prices", "Odśwież ceny"), cx));
        }
        d.child(self.small(t("Estimates include ChatGPT plan calls at API prices. These calls do not add API charges. Older estimates use saved token totals and may omit cache-write fees.")))
            .child(self.small(t("New estimates use the rates available at the time of each request. Discounts, taxes and free allowances are excluded. Microphone and computer audio are billed separately. Gemini transcription uses an average rate.")))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn astra_codex_counts_as_audio_and_keeps_api_charges_separate() {
        use super::super::meeting::values;
        use crate::{costs::Report, pricing::Charge};
        let charge = Charge {
            input: 100,
            cached: 30,
            output: 20,
            reasoning: 1,
            usd: Some(0.012),
        };
        let mut report = Report::new("whisper");
        report.astra(charge.clone(), true);
        assert_eq!(report.audio_usd, Some(0.));
        report.resume("whisper");
        report.astra(charge, false);
        let md = report.markdown(crate::i18n::Language::English);
        assert!(
            md.contains("Codex × 1") && md.contains("0.024000 USD"),
            "{md}"
        );
        let meeting = serde_json::json!({"duration":1_800_000,"costs":report});
        let metrics = super::meeting_metrics(&meeting["costs"], 1_800_000);
        assert_eq!(metrics[0].1, "0.0240 USD");
        assert_eq!(metrics[1].1, "0.0000 USD");
        assert_eq!(metrics[3].1, "0.048 USD/h");
        let (period, ms, _) = super::aggregate(&[&meeting, &meeting]);
        let rows = values(&period, ms);
        assert!(rows.contains(&("API charges ≈", "0.0240 USD".into())));
        assert!(rows.contains(&("Estimated total", "0.0480 USD".into())));
    }

    #[test]
    fn plan_equivalent_uses_request_prices_and_separates_live_from_final() {
        use super::super::meeting::values;
        use crate::{costs::Report, pricing::Charge};
        use serde_json::json;
        let charge = |usd| Charge {
            input: 100,
            cached: 80,
            output: 10,
            reasoning: 4,
            usd,
        };
        let mut report = Report::new("whisper");
        report.record("memory", "model", charge(Some(0.02)), true);
        report.record("memory", "model", charge(Some(0.03)), false);
        report.record("final", "model", charge(Some(0.05)), true);
        let dir = tempfile::tempdir().unwrap();
        report.save(dir.path()).unwrap();
        let mut saved = Report::load_for_update(dir.path()).unwrap();
        assert_eq!(saved.llm_usd, 0.03);
        let meeting = json!({"duration":1_800_000,"costs":saved});
        let rows = values(&meeting["costs"], 1_800_000);
        assert!(rows.contains(&(
            "Live LLM",
            "0.0300 USD · ChatGPT plan × 1 · ≈ 0.0200 USD".into()
        )));
        assert!(rows.contains(&("Final note", "ChatGPT plan × 1 · ≈ 0.0500 USD".into())));
        assert!(rows.contains(&("API charges ≈", "0.0300 USD".into())));
        assert!(rows.contains(&("Estimated total", "0.1000 USD".into())));
        assert!(rows.contains(&("Live rate", "0.060 USD/h".into())));
        assert!(rows.contains(&("Estimated live rate", "0.100 USD/h".into())));
        assert_eq!(
            super::meeting_metrics(&meeting["costs"], 1_800_000),
            [
                ("Audio", "0.0000 USD".into()),
                ("Thinking", "0.1000 USD".into()),
                ("Cache hit", "80.0%".into()),
                ("Cumulative rate", "0.200 USD/h".into()),
            ]
        );
        let (period, ms, _) = super::aggregate(&[&meeting, &meeting]);
        let period = values(&period, ms);
        assert!(period.contains(&("Estimated total", "0.2000 USD".into())));
        assert!(period.contains(&("Estimated live rate", "0.100 USD/h".into())));
        saved.record("memory", "model", charge(None), true);
        assert_eq!(saved.missing, 0);
        assert_eq!(saved.llm_usd, 0.03);
        let rows = values(&json!(saved), 0);
        assert!(rows.contains(&("Partial estimated total", "0.1000 USD".into())));
        assert!(rows.contains(&("Partial estimated live rate", "—".into())));
        assert_eq!(
            super::meeting_metrics(&json!(saved), 0),
            [
                ("Audio", "0.0000 USD".into()),
                ("Thinking", "≥ 0.1000 USD".into()),
                ("Cache hit", "80.0%".into()),
                ("Cumulative rate", "—".into()),
            ]
        );
    }

    #[test]
    fn meeting_metrics_include_repairs_and_weight_cache_across_tasks() {
        use super::meeting_metrics;
        let cost = serde_json::json!({"audio_usd":0.05, "repair_usd":0.01, "repair_ms":1000,
        "llm_usd":0.04, "tasks":[
            {"mode":"memory","input":900,"cached":800,"calls":1,"plan_calls":1,
             "plan_equivalent":{"usd":0.02,"missing":0}},
            {"mode":"proofread","input":60,"cached":0,"usd":0.01},
            {"mode":"final","input":30,"cached":10,"usd":0.02},
            {"mode":"followup","input":10,"cached":0,"usd":0.01}
        ]});
        assert_eq!(
            meeting_metrics(&cost, 120_000),
            [
                ("Audio", "0.0500 USD".into()),
                ("Thinking", "0.0600 USD".into()),
                ("Cache hit", "81.0%".into()),
                ("Cumulative rate", "3.300 USD/h".into()),
            ]
        );
    }

    #[test]
    fn meeting_metrics_mark_missing_segments_separately_from_missing_calls() {
        use super::meeting_metrics;
        use crate::costs::Report;
        use serde_json::json;
        for (model, expected) in [("gpt-transcribe", "≥ 0.0045 USD"), ("whisper", "—")] {
            let mut report = Report::new("unknown");
            report.resume(model);
            report.audio([60_000, 0]);
            let bar = meeting_metrics(&json!(report), 60_000);
            assert_eq!(bar[0].1, expected);
            assert_eq!(bar[1].1, "0.0000 USD");
        }
        let mut report = Report::new("whisper");
        report.resume("unknown");
        report.repair(60_000);
        assert_eq!(meeting_metrics(&json!(report), 60_000)[0].1, "≥ 0.0045 USD");
        let cost = json!({"audio_usd":0.01,"missing":1,"tasks":[{"calls":1,"missing":1}]});
        let bar = meeting_metrics(&cost, 60_000);
        assert_eq!(bar[0].1, "0.0100 USD");
        assert_eq!(bar[1].1, "—");
        assert_eq!(bar[3].1, "≥ 0.600 USD/h");
    }

    #[test]
    fn meeting_metrics_distinguish_zero_from_missing_usage() {
        use super::meeting_metrics;
        let mut cost = serde_json::json!({"audio_usd":0.05,"tasks":[
            {"mode":"memory","calls":1,"input":1000,"cached":0}
        ]});
        assert_eq!(
            meeting_metrics(&cost, 60_000),
            [
                ("Audio", "0.0500 USD".into()),
                ("Thinking", "0.0000 USD".into()),
                ("Cache hit", "0.0%".into()),
                ("Cumulative rate", "3.000 USD/h".into())
            ]
        );
        cost["tasks"][0]["plan_calls"] = serde_json::json!(1);
        let bar = meeting_metrics(&cost, 60_000);
        assert_eq!(bar[1], ("Thinking", "—".into()));
        assert_eq!(bar[3], ("Cumulative rate", "≥ 3.000 USD/h".into()));
        let bar = meeting_metrics(
            &serde_json::json!({"audio_usd":null,"llm_usd":0.04}),
            60_000,
        );
        assert_eq!(bar[0].1, "—");
        assert_eq!(bar[2].1, "—");
        assert_eq!(bar[3].1, "≥ 2.400 USD/h");
    }

    #[test]
    fn old_plan_tokens_use_per_request_tiers_before_switching_to_api() {
        use super::super::meeting::values;
        use crate::{costs::Report, pricing::Charge};
        use serde_json::json;
        let mut report = Report::new("whisper");
        let mut cost = json!(report);
        cost["tasks"] = json!([{"mode":"memory","model":"gpt-6.1-terra","calls":34,"plan_calls":34,
            "input":400000,"cached":380000,"output":2000,"usd":0,"missing":0}]);
        assert_eq!(
            super::task_price(&cost["tasks"][0]),
            "ChatGPT plan · ≈ 0.0490 USD · 95.0% cached"
        );
        report = serde_json::from_value(cost.clone()).unwrap();
        report.record(
            "memory",
            "gpt-6.1-terra",
            Charge {
                input: 20,
                cached: 0,
                output: 2,
                reasoning: 0,
                usd: Some(0.01),
            },
            false,
        );
        assert!(values(&json!(report), 60_000).contains(&("Estimated total", "0.0590 USD".into())));
        cost["tasks"][0]["plan_calls"] = json!(33);
        assert!(values(&cost, 60_000).contains(&("Partial estimated total", "unpriced".into())));
        crate::i18n::set_ui_language("pl");
        assert!(values(&json!(report), 60_000).contains(&("Szacowana suma", "0.0590 USD".into())));
    }

    #[test]
    #[ignore = "Read a local meeting with plan usage from MINUTA_COST_DIR"]
    fn saved_plan_costs() {
        let dir = std::path::PathBuf::from(std::env::var_os("MINUTA_COST_DIR").unwrap());
        let report = crate::costs::Report::load(&dir).unwrap();
        let duration = crate::store::read(&dir).unwrap().duration;
        let rows = super::super::meeting::values(&serde_json::json!(report), duration);
        println!("{rows:?}");
        let bar = super::meeting_metrics(&serde_json::json!(report), duration);
        println!("Bar {bar:?}");
        assert_eq!(
            bar.each_ref().map(|(key, _)| *key),
            ["Audio", "Thinking", "Cache hit", "Cumulative rate"]
        );
        assert!(
            rows.iter()
                .any(|(key, value)| *key == "Live LLM" && value.contains(" · ≈"))
        );
        assert!(rows.iter().any(|(key, _)| *key == "Estimated total"));
    }

    #[test]
    fn plan_calls_show_usage_separately_from_api_charges() {
        use super::super::meeting::values;
        use serde_json::json;
        let mut cost = json!({"audio_usd":0.05,"llm_usd":0.0,"tasks":[
            {"mode":"memory","calls":44,"plan_calls":44,"usd":0,"input":100,"cached":95},
            {"mode":"ask","calls":2,"plan_calls":2,"usd":0},
            {"mode":"final","calls":1,"plan_calls":1,"usd":0}
        ]});
        let rows = values(&cost, 300_000);
        assert!(rows.contains(&("Live LLM", "ChatGPT plan × 46 · unpriced".into())));
        assert!(rows.contains(&("Final note", "ChatGPT plan × 1 · unpriced".into())));
        assert!(rows.contains(&("Partial estimated total", "0.0500 USD".into())));
        assert!(rows.contains(&("Live rate", "0.600 USD/h".into())));
        assert_eq!(
            super::task_price(&cost["tasks"][0]),
            "ChatGPT plan · unpriced · 95.0% cached"
        );
        cost["tasks"][1]["plan_calls"] = json!(1);
        cost["tasks"][1]["usd"] = json!(0.02);
        cost["llm_usd"] = json!(0.02);
        let rows = values(&cost, 300_000);
        assert!(rows.contains(&(
            "Live LLM",
            "0.0200 USD · ChatGPT plan × 45 · unpriced".into()
        )));
        assert!(rows.contains(&("API charges ≈", "0.0700 USD".into())));
    }

    #[test]
    fn cache_rates_weight_tokens_across_meetings_and_models() {
        use super::super::meeting::values;
        use serde_json::json;
        let a = json!({"costs":{"audio_usd":0.2,"repair_ms":1000,"tasks":[
            {"mode":"hint","model":"a","input":100,"cached":90,"usd":0.01},
            {"mode":"memory","model":"a","input":3,"cached":1,"usd":0.02},
            {"mode":"final","input":10000,"cached":10000,"usd":0.04}
        ]}});
        let b = json!({"costs":{"audio_usd":0.1,"tasks":[
            {"mode":"hint","model":"b","input":900,"cached":0,"missing":1,"calls":1},
            {"mode":"memory","model":"b","input":7,"cached":6},
            {"mode":"ask","input":50,"cached":50}
        ]}});
        let tasks = &a["costs"]["tasks"];
        assert_eq!(super::task_price(&tasks[0]), "0.01000 USD · 90.0% cached");
        assert_eq!(super::task_price(&tasks[1]), "0.02000 USD · 33.3% cached");
        assert_eq!(super::task_price(&tasks[2]), "0.04000 USD");
        assert_eq!(
            super::task_price(&b["costs"]["tasks"][0]),
            "unpriced · 0.0% cached"
        );
        let (cost, ms, _) = super::aggregate(&[&a, &b]);
        let rows = values(&cost, ms);
        assert!(rows.contains(&("Hint cache", "9.0%".into())));
        assert!(rows.contains(&("Live analysis cache", "70.0%".into())));
        assert_eq!(rows.iter().filter(|(_, s)| s.ends_with('%')).count(), 2);
    }

    #[test]
    fn cache_rates_require_valid_usage_and_a_supported_task() {
        use serde_json::json;
        for task in [
            json!({"mode":"hint","input":0,"cached":0}),
            json!({"mode":"memory","input":100}),
            json!({"mode":"memory","input":10,"cached":11}),
            json!({"mode":"repair","input":100,"cached":10}),
            json!({"mode":"digest","input":100,"cached":10}),
            json!({"mode":"followup","input":100,"cached":10}),
        ] {
            assert_eq!(super::task_price(&task), super::price(&task));
        }
    }

    #[test]
    fn live_rate_and_saved_totals_use_separate_model_charges() {
        use super::super::meeting::values;
        use serde_json::json;
        let meeting = json!({"duration":1_800_000,"costs":{
            "audio_usd":0.2,"llm_usd":0.75,"tasks":[
                {"mode":"memory","usd":0.1},{"mode":"hint","usd":0.15},
                {"mode":"ask","usd":0.05},{"mode":"final","usd":0.3},
                {"mode":"digest","usd":0.1},{"mode":"followup","usd":0.05}
            ]
        }});
        let (cost, ms, _) = super::aggregate(&[&meeting, &meeting]);
        let rows = values(&cost, ms);
        assert!(rows.contains(&("Live LLM", "0.6000 USD".into())));
        assert!(rows.contains(&("Final note", "0.8000 USD".into())));
        assert!(rows.contains(&("Post-meeting questions", "0.1000 USD".into())));
        assert!(rows.contains(&("Total ≈", "1.9000 USD".into())));
        assert!(rows.contains(&("Live rate", "1.000 USD/h".into())));

        let partial = json!({"audio_usd":0.2,"llm_usd":0.15,"missing":1,
            "tasks":[{"mode":"final","usd":0,"missing":1}]});
        let rows = values(&partial, 0);
        assert!(rows.contains(&("Other LLM", "0.1500 USD".into())));
        assert!(rows.contains(&("Final note", "unpriced".into())));
        assert!(rows.contains(&("Partial live rate", "—".into())));
    }

    #[test]
    fn analysis_and_audio_repair_are_labeled_separately() {
        use super::super::meeting::values;
        for (locale, memory, transcript, repair) in [
            (
                "en",
                "Live analysis · Topics and Hints",
                "Transcript",
                "Transcript repair",
            ),
            (
                "pl",
                "Analiza na żywo · Tematy i podpowiedzi",
                "Transkrypcja",
                "Naprawa transkrypcji",
            ),
        ] {
            crate::i18n::set_ui_language(locale);
            assert_eq!(super::task_label("memory"), memory);
            let data =
                serde_json::json!({"audio_usd":0.348793333,"repair_ms":16000,"repair_usd":0.0012});
            let rows = values(&data, 60_000);
            assert_eq!(rows[0], (transcript, "0.3476 USD".into()));
            assert_eq!(rows[1], (repair, "0.00120 USD".into()));
            assert!(super::audio_lines(&data).is_empty());
        }
    }

    #[test]
    fn periods_split_historical_repairs_once_and_exclude_them_from_live_rate() {
        use super::super::meeting::values;
        use serde_json::json;
        let old = json!({"duration":1800000,"costs":{"audio_usd":0.1045,"repair_ms":60000}});
        let new = json!({"duration":1800000,"costs":{"audio_usd":0.207,"repair_ms":60000,"repair_usd":0.007}});
        let (cost, ms, _) = super::aggregate(&[&old, &new]);
        let rows = values(&cost, ms);
        assert!(rows.contains(&("Transcript", "0.3000 USD".into())));
        assert!(rows.contains(&("Transcript repair", "0.01150 USD".into())));
        assert!(rows.contains(&("Total ≈", "0.3115 USD".into())));
        assert!(rows.contains(&("Live rate", "0.300 USD/h".into())));
        let partial = values(
            &json!({"audio_usd":0.0045,"partial_audio":true,"repair_ms":60000}),
            ms,
        );
        assert!(partial.contains(&("Transcript segment", "rate unavailable".into())));
        assert!(partial.contains(&("Partial total", "0.0045 USD".into())));
        let segments = super::audio_lines(
            &json!({"repair_ms":60000,"audio_segments":[{"model":"test","ms":[30000,30000],"usd":0.1045}]}),
        );
        assert_eq!(segments, ["Segment 1 · test · 00:01:00"]);
        let segments = super::audio_lines(
            &json!({"astra":{"usd":0.02},"audio_segments":[{"model":"whisper","ms":[30000,0],"usd":0.02}]}),
        );
        assert_eq!(segments, ["Segment 1 · whisper · 00:00:30"]);
    }

    #[test]
    fn costs_show_rates_and_active_channels() {
        use super::{audio_lines, price, tokens};
        use serde_json::json;
        let task = json!({"missing":2,"calls":2,"usd":0,"input":3,"output":2});
        assert_eq!(price(&task), "unpriced");
        assert!(!tokens(&task).contains("reasoning"));
        let lines = audio_lines(
            &json!({"audio_ms":[1000,0],"audio_segments":[{"model":"test","usd":null}],"repair_ms":60000}),
        );
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1], "Segment 1 · test · unpriced");
    }
}
