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
    let (mut input, mut cached) = (0_u128, 0_u128);
    for task in tasks.iter().filter(|task| task["mode"] == mode) {
        let (Some(tokens), Some(hits)) = (task["input"].as_u64(), task["cached"].as_u64()) else {
            continue;
        };
        if hits <= tokens {
            input += u128::from(tokens);
            cached += u128::from(hits);
        }
    }
    (input > 0).then(|| format!("{:.1}%", 100. * cached as f64 / input as f64))
}

fn task_price(task: &Value) -> String {
    let price = price(task);
    let mode = task["mode"].as_str().unwrap_or_default();
    match cache_rate(std::slice::from_ref(task), mode) {
        Some(rate) => format!("{price} · {rate} {}", t("cached")),
        None => price,
    }
}

fn task_label(mode: &str) -> &str {
    t(match mode {
        "memory" => "Topics & transcript corrections",
        "hint" => "Hints",
        "summary" => "Live notes",
        "final" | "digest" => "Final note",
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
            price(s)
        ));
    }
    let ms = count(&data["repair_ms"]);
    if ms > 0 {
        let usd = data["repair_usd"]
            .as_f64()
            .unwrap_or(ms as f64 / 60000. * crate::catalog::ORIGINAL_REPAIR);
        lines.push(format!(
            "{}{:.2} s · {usd:.5} USD",
            t("Including audio repair · gpt-transcribe · "),
            ms as f64 / 1000.
        ));
    }
    lines
}

fn aggregate(rows: &[&Value]) -> (Value, u64, usize) {
    let (mut audio, mut usage, mut missing, mut ms, mut count) = (0., 0., 0, 0, 0);
    let mut tasks = vec![];
    let mut partial = false;
    for m in rows {
        let c = &m["costs"];
        if !c.is_object() {
            continue;
        }
        count += 1;
        ms += m["duration"].as_u64().unwrap_or_default();
        audio += c["audio_usd"].as_f64().unwrap_or_default();
        usage += c["llm_usd"].as_f64().unwrap_or_default();
        missing += c["missing"].as_u64().unwrap_or_default() + u64::from(c["audio_usd"].is_null());
        partial |= c["partial_audio"] == true || c["audio_usd"].is_null();
        tasks.extend(c["tasks"].as_array().into_iter().flatten());
    }
    (
        json!({"audio_usd":audio,"llm_usd":usage,"missing":missing,"partial_audio":partial,"tasks":tasks}),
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
            for (k, v) in super::meeting::values(data, self.ms()) {
                d = d.child(row().justify_between().child(k).child(v));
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
                            .child(task_price(task)),
                    )
                    .child(self.small(task["model"].as_str().unwrap_or_default().to_owned()));
                let plan = count(&task["plan_calls"]);
                if plan > 0 {
                    d = d.child(self.small(format!("{} × {plan}", t("ChatGPT plan"))));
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
            d = d
                .child(heading(t("Transcript"), c.muted_foreground))
                .child(data["speech"].as_str().unwrap_or_default().to_owned());
            for line in audio_lines(data) {
                d = d.child(self.small(line));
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
                    d = d.child(row().justify_between().child(name).child(value));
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
                            .justify_between()
                            .child(self.small(name))
                            .child(self.small(value)),
                    );
                }
            }
            d = d.child(self.button(A::Prices, tr("Update prices", "Odśwież ceny"), cx));
        }
        d.child(self.small(t("Estimates use the rates available at the time of each request. Discounts, taxes and free allowances are excluded. Microphone and computer audio are billed separately. Gemini transcription uses an average rate.")))
    }
}

#[cfg(test)]
mod tests {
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
        assert!(rows.contains(&("Topic cache", "70.0%".into())));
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
        for (locale, memory, repair) in [
            (
                "en",
                "Topics & transcript corrections",
                "Including audio repair",
            ),
            ("pl", "Tematy i korekty transkrypcji", "W tym naprawa audio"),
        ] {
            crate::i18n::set_ui_language(locale);
            assert_eq!(super::task_label("memory"), memory);
            let lines =
                super::audio_lines(&serde_json::json!({"repair_ms":16000,"repair_usd":0.0012}));
            assert_eq!(
                lines,
                [format!("{repair} · gpt-transcribe · 16.00 s · 0.00120 USD")]
            );
        }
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
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1], "Segment 1 · test · unpriced");
        assert!(lines[2].ends_with("60.00 s · 0.00450 USD"));
    }
}
