use super::view::{clock, column, heading, row};
use super::*;
fn count(value: &Value) -> u64 {
    value.as_u64().unwrap_or_default()
}
fn price(v: &Value) -> String {
    let paid = count(&v["calls"]).saturating_sub(count(&v["plan_calls"]));
    let missing = count(&v["missing"]);
    if missing > 0 && missing >= paid {
        return t("unpriced").into();
    }
    let prefix = if missing > 0 { "≥ " } else { "" };
    v["usd"]
        .as_f64()
        .map_or_else(|| t("unpriced").into(), |x| format!("{prefix}{x:.5} USD"))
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

pub(super) fn partial_transcript(cost: &Value, audio: &crate::costs::AudioCharges) -> bool {
    if audio.transcription.is_none() || cost["partial_audio"] == true {
        return true;
    }
    // Report::resume counts unpriced segments alongside paid model calls.
    let missing = count(&cost["missing"]);
    missing > 0
        && tasks(cost).iter().fold(missing, |left, task| {
            left.saturating_sub(count(&task["missing"]))
        }) > 0
}

fn missing_charges(report: &Value) -> u64 {
    // Resume counts an unknown first rate only if its total is still null.
    // A repair can give it a numeric total and set partial_audio. The other
    // source of that flag is an unpriced paid Astra call, already counted.
    let original = report["audio_usd"].is_null()
        || report["partial_audio"] == true && count(&report["astra"]["missing"]) == 0;
    count(&report["missing"]) + u64::from(original)
}

struct Spent {
    audio: f64,
    thinking: f64,
    partial_audio: bool,
    partial_thinking: bool,
    charges: crate::costs::AudioCharges,
    partial_transcript: bool,
    unpriced: u64,
}

impl Spent {
    fn new(cost: &Value) -> Self {
        let audio = crate::costs::AudioCharges::from_costs(cost);
        let partial_transcript = partial_transcript(cost, &audio);
        let mut missing = missing_charges(cost);
        // llm_usd already includes all paid tasks. Only plan estimates are separate.
        let mut thinking = cost["llm_usd"].as_f64().unwrap_or_default();
        let mut partial_thinking = false;
        for task in tasks(cost) {
            let plan = crate::costs::PlanEstimate::from_task(task);
            thinking += plan.usd;
            missing += plan.missing;
            partial_thinking |= plan.missing > 0 || count(&task["missing"]) > 0;
        }
        let plan = crate::costs::PlanEstimate::from_task(&cost["astra_plan"]);
        Self {
            audio: audio.total + plan.usd,
            thinking,
            partial_audio: partial_transcript || plan.missing > 0,
            partial_thinking,
            charges: audio,
            partial_transcript,
            unpriced: missing + plan.missing,
        }
    }
}

/// One meeting clock and the same two cost buckets during and after recording.
pub(super) fn meeting_metrics(cost: &Value, ms: u64) -> [(&'static str, String); 4] {
    metric_values(cost, ms, &Spent::new(cost))
}

fn metric_values(cost: &Value, ms: u64, spent: &Spent) -> [(&'static str, String); 4] {
    let Spent {
        audio: audio_total,
        thinking,
        partial_audio,
        partial_thinking,
        ..
    } = *spent;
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
    format!("{label} · {}", plan_price(plan, calls))
}

fn plan_price(plan: crate::costs::PlanEstimate, calls: u64) -> String {
    if plan.missing >= calls {
        t("unpriced").to_owned()
    } else if plan.missing > 0 {
        format!("≥ {:.4} USD", plan.usd)
    } else {
        format!("≈ {:.4} USD", plan.usd)
    }
}

fn task_price(task: &Value) -> (String, String) {
    let plan = count(&task["plan_calls"]);
    let calls = count(&task["calls"]);
    let (price, source) = if plan > 0 && plan == calls {
        (
            plan_price(crate::costs::PlanEstimate::from_task(task), plan),
            t("ChatGPT plan").into(),
        )
    } else if plan > 0 {
        (price(task), format!("API × {}", calls.saturating_sub(plan)))
    } else {
        (price(task), "API".into())
    };
    let mode = task["mode"].as_str().unwrap_or_default();
    let detail = match cache_rate(std::slice::from_ref(task), mode) {
        Some(rate) => format!("{source} · {rate} {}", t("cached")),
        None => source,
    };
    (price, detail)
}

fn task_label(mode: &str) -> &'static str {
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
        missing += missing_charges(c);
        partial |= partial_transcript(c, &charges);
        tasks.extend(c["tasks"].as_array().into_iter().flatten());
    }
    (
        json!({"audio_usd":audio,"repair_ms":repair_ms,"repair_usd":repair_usd,"llm_usd":usage,"missing":missing,"partial_audio":partial,"tasks":tasks,
            "astra_plan":{"plan_calls":plan_calls,"plan_equivalent":plan}}),
        ms,
        count,
    )
}

fn amount_row(label: impl Into<String>, amount: String) -> Div {
    row()
        .w_full()
        .gap_2()
        .items_start()
        .text_size(px(13.))
        .line_height(px(19.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(div().flex_1().min_w_0().child(label.into()))
        .child(
            div()
                .flex_shrink_0()
                .font_family("Consolas")
                .text_right()
                .child(amount),
        )
}

fn token_count(n: u64) -> String {
    let mut digits = n.to_string();
    let mut end = digits.len();
    while end > 3 {
        end -= 3;
        digits.insert(end, '\u{202f}');
    }
    digits
}

fn seconds(value: &Value, samples: u64) -> String {
    value.as_f64().filter(|_| samples > 0).map_or_else(
        || "—".into(),
        |ms| format!("{:.2} s", ms / samples as f64 / 1000.),
    )
}

fn response_times(timing: &Value, index: usize, cx: &App) -> Option<Div> {
    let n = count(&timing["count"]);
    if n == 0 {
        return None;
    }
    let c = cx.theme().colors;
    let last = t("Last");
    let average = t("Average");
    let label = || div().w(relative(0.42)).text_color(c.muted_foreground);
    let cell = || div().flex_1().min_w_0().text_right();
    let mut table = column()
        .mt_1()
        .px_2()
        .py_1p5()
        .rounded_md()
        .bg(c.secondary.opacity(0.4))
        .text_xs()
        .line_height(px(19.))
        .child(
            row()
                .text_color(c.muted_foreground)
                .font_weight(FontWeight::SEMIBOLD)
                .child(label().child(format!("{}{n}", t("Samples: "))))
                .child(cell().child(last))
                .child(cell().child(average)),
        );
    for (i, (name, field, samples)) in [
        (t("Wait"), "wait_ms", count(&timing["auto"])),
        (t("First text"), "first_ms", n),
        (t("Total"), "total_ms", n),
    ]
    .into_iter()
    .enumerate()
    {
        let recent = seconds(&timing["last"][field], 1);
        let mean = seconds(&timing[field], samples);
        let id = index * 3 + i;
        table = table.child(
            row()
                .child(label().child(name))
                .child(
                    cell()
                        .id(("cost-last", id))
                        .test_support()
                        .aria_label(format!("{name} · {last} · {recent}"))
                        .font_family("Consolas")
                        .child(recent),
                )
                .child(
                    cell()
                        .id(("cost-average", id))
                        .test_support()
                        .aria_label(format!("{name} · {average} · {mean}"))
                        .font_family("Consolas")
                        .child(mean),
                ),
        );
    }
    let longest = t("Longest time to first text");
    Some(
        table.child(
            row()
                .mt_1()
                .gap_1()
                .text_color(c.muted_foreground)
                .child(div().flex_1().min_w_0().child(longest))
                .child(
                    div()
                        .flex_shrink_0()
                        .font_family("Consolas")
                        .child(seconds(&timing["max_first_ms"], 1)),
                ),
        ),
    )
}

fn astra_tasks(data: &Value) -> impl Iterator<Item = (&'static str, &Value)> {
    [&data["astra"], &data["astra_plan"]]
        .into_iter()
        .filter(|v| v.is_object())
        .map(|task| {
            // Only paid Astra usage is already included in the transcript charge.
            let name = match (task["mode"] == "rolling", count(&task["plan_calls"]) > 0) {
                (true, true) => "Astra",
                (false, true) => t("Astra after Stop"),
                (true, false) => t("Includes Astra"),
                (false, false) => t("Includes Astra after Stop"),
            };
            (name, task)
        })
}

fn analysis_tasks(data: &Value) -> impl Iterator<Item = (&'static str, &Value)> {
    tasks(data)
        .iter()
        .map(|task| (task_label(task["mode"].as_str().unwrap_or_default()), task))
}

fn cost_disclosure(
    id: &'static str,
    label: &'static str,
    expanded: bool,
    toggle: fn(&mut MeetingSession),
    cx: &Context<Desktop>,
) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .w_full()
        .h(px(26.))
        .px_0()
        .accessibility_label(label)
        .aria_expanded(expanded)
        .child(
            view::left_row()
                .gap_1()
                .child(view::disclosure(expanded, cx))
                .child(label),
        )
        .on_click(cx.listener(move |v, _, _, cx| {
            toggle(&mut v.session);
            cx.notify();
        }))
}

impl Desktop {
    fn task_cost(&self, label: &'static str, task: &Value, index: usize, cx: &App) -> Div {
        let calls = count(&task["calls"]);
        let plan = count(&task["plan_calls"]);
        let (amount, source) = task_price(task);
        let model = task["model"].as_str().unwrap_or("—");
        let mut d = column()
            .gap_0p5()
            .child(
                amount_row(format!("{label} × {calls}"), amount)
                    .id(("cost-task", index))
                    .test_support(),
            )
            .child(
                row()
                    .flex_wrap()
                    .justify_between()
                    .gap_x_2()
                    .child(self.small(model.to_owned()))
                    .child(self.small(source)),
            );
        if plan > 0 && plan < calls {
            d = d.child(amount_row(
                format!("{} × {plan}", t("ChatGPT plan")),
                plan_price(crate::costs::PlanEstimate::from_task(task), plan),
            ));
        }
        d.children(response_times(&task["timing"], index, cx))
    }

    fn token_details(&self, data: &Value, cx: &App) -> Div {
        let mut d = column().gap_2().text_xs().line_height(px(18.));
        for (i, (label, task)) in analysis_tasks(data).chain(astra_tasks(data)).enumerate() {
            let model = task["model"].as_str().unwrap_or("—");
            let plan = if count(&task["plan_calls"]) == 0 {
                "API"
            } else if task["calls"] == task["plan_calls"] {
                t("ChatGPT plan")
            } else {
                t("API and ChatGPT plan")
            };
            let mut group = column()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(label))
                .child(self.small(format!("{model} · {plan}")));
            for (name, key) in [
                (t("Input"), "input"),
                (t("Including cached"), "cached"),
                (t("Output"), "output"),
                (t("Including reasoning"), "reasoning"),
            ] {
                let value = task[key].as_u64().map_or_else(|| "—".into(), token_count);
                group = group.child(
                    row()
                        .justify_between()
                        .gap_1()
                        .when(matches!(key, "cached" | "reasoning"), |d| {
                            d.pl_2().text_color(cx.theme().muted_foreground)
                        })
                        .child(div().flex_1().min_w_0().child(name))
                        .child(
                            div()
                                .id((key, i))
                                .test_support()
                                .aria_label(format!("{name} · {value}"))
                                .flex_shrink_0()
                                .font_family("Consolas")
                                .child(value),
                        ),
                );
            }
            d = d.child(group);
        }
        d
    }

    fn meeting_bill(&self, data: &Value, cx: &Context<Self>) -> Div {
        let c = cx.theme().colors;
        let spent = Spent::new(data);
        let mut d = column()
            .gap_2p5()
            .flex_shrink_0()
            .child(heading(
                format!(
                    "{}{}{}",
                    t("This meeting · "),
                    clock(self.ms()),
                    t(" excluding pauses")
                ),
                c.muted_foreground,
            ))
            .child(self.cost_tiles(
                metrics::TileLocation::Details,
                metric_values(data, self.ms(), &spent),
                cx,
            ));
        if tasks(data)
            .iter()
            .chain([&data["astra_plan"]])
            .any(|t| count(&t["plan_calls"]) > 0)
        {
            d = d.child(self.small(t("ChatGPT plan estimates use API rates. No extra charge.")));
        }
        if spent.unpriced > 0 {
            let label = format!("{} · {}", t("Items without a price"), spent.unpriced);
            d = d.child(
                self.small(label.clone())
                    .id("unpriced-items")
                    .test_support()
                    .aria_label(label),
            );
        }
        d = d.child(heading(t("Meeting analysis"), c.muted_foreground));
        if tasks(data).is_empty() {
            d = d.child(self.small(t("No model responses.")));
        }
        for (i, (label, task)) in analysis_tasks(data).enumerate() {
            d = d.child(self.task_cost(label, task, i, cx));
        }

        let charges = spent.charges;
        let transcript = match charges.transcription {
            Some(0.) if spent.partial_transcript => t("unpriced").to_owned(),
            Some(usd) if spent.partial_transcript => format!("≥ {usd:.5} USD"),
            Some(usd) => format!("{usd:.5} USD"),
            None => t("rate unavailable").to_owned(),
        };
        let transcript_label = format!("{} · {transcript}", t("Transcript"));
        let mut audio = column().border_t_1().border_color(c.border).pt_2().child(
            amount_row(t("Transcript"), transcript)
                .id("transcription-charge")
                .test_support()
                .aria_label(transcript_label),
        );
        if let Some(model) = data["speech"].as_str() {
            audio = audio.child(self.small(model.to_owned()));
        }
        audio = audio.children(audio_lines(data).into_iter().map(|line| self.small(line)));
        for (i, (label, task)) in astra_tasks(data).enumerate() {
            audio = audio.child(
                self.task_cost(label, task, tasks(data).len() + i, cx)
                    .mt_1(),
            );
        }
        let ms = count(&data["repair_ms"]);
        if ms > 0 {
            audio = audio
                .child(
                    amount_row(t("Transcript repair"), format!("{:.5} USD", charges.repair))
                        .id("repair-charge")
                        .test_support()
                        .mt_2(),
                )
                .child(self.small(format!(
                    "gpt-transcribe · {} · {:.2} s",
                    t("Audio re-transcribed"),
                    ms as f64 / 1000.
                )));
        }
        d = d.child(audio);
        if !tasks(data).is_empty() || astra_tasks(data).next().is_some() {
            d = d.child(cost_disclosure(
                "cost-tokens",
                t("Token usage by task"),
                self.session.show_cost_tokens,
                |s| s.show_cost_tokens = !s.show_cost_tokens,
                cx,
            ));
            if self.session.show_cost_tokens {
                d = d.child(self.token_details(data, cx));
            }
        }
        d
    }

    pub(super) fn costs(&self, cx: &Context<Self>) -> Div {
        let mut d = column().gap_1().flex_shrink_0();
        let mut usage =
            (self.accounts["chatgpt"][&self.prefs.account]["registered"] == true).then(|| {
                self.button(A::ChatUsage, t("Manage ChatGPT usage"), cx)
                    .text_xs()
            });
        if self.ui.bill && self.meter["costs"].is_object() {
            d = d.child(self.meeting_bill(&self.meter["costs"], cx));
        } else {
            d = d.gap_2().children(usage.take());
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
        d = d.child(cost_disclosure(
            "cost-pricing",
            t("How costs are calculated"),
            self.session.show_pricing,
            |s| s.show_pricing = !s.show_pricing,
            cx,
        ));
        if self.session.show_pricing {
            d = d.child(self.small(t("Estimates include ChatGPT plan calls at API prices. These calls do not add API charges. Older estimates use saved token totals and may omit cache-write fees.")))
            .child(self.small(t("New estimates use the rates available at the time of each request. Discounts, taxes and free allowances are excluded. Microphone and computer audio are billed separately. Gemini transcription uses an average rate.")));
        }
        d.children(usage)
    }
}

#[cfg(test)]
mod tests {
    use crate::desktop::{A, Page, tests::Fixture};
    use gpui_kit::{TestAppContext, px, test::TestWindowExt};
    use serde_json::json;

    #[gpui_kit::test]
    fn bill_separates_unpriced_transcript_segments_api_and_plan_calls(cx: &mut TestAppContext) {
        use crate::{costs::Report, pricing::Charge};
        let f = Fixture::new(cx, true);
        f.resize(cx, 1200., 900.);
        f.run(cx, |entity, w, cx| {
            crate::i18n::set_ui_language("en");
            let mut check = |report: &Report, audio: &str, transcript: &str, missing: usize| {
                entity.update(cx, |v, cx| {
                    v.ui.show(Page::Costs);
                    v.ui.bill = true;
                    v.meter = json!({"ms":60000, "costs":report});
                    cx.notify();
                });
                w.render_frame(cx);
                assert_eq!(w.find(("cost-value", 0usize)).label(), Some(audio));
                let expected = format!("Transcript · {transcript}");
                assert_eq!(
                    w.find("transcription-charge").label(),
                    Some(expected.as_str())
                );
                if missing == 0 {
                    assert!(w.try_find("unpriced-items").is_none());
                } else {
                    let notice = format!("Items without a price · {missing}");
                    assert_eq!(w.find("unpriced-items").label(), Some(notice.as_str()));
                }
            };
            let mut unknown = Report::new("unknown");
            unknown.audio([60_000, 0]);
            check(&unknown, "—", "rate unavailable", 1);
            unknown.repair(60_000);
            check(&unknown, "≥ 0.0045 USD", "rate unavailable", 1);
            unknown.resume("gpt-transcribe");
            unknown.audio([60_000, 0]);
            check(&unknown, "≥ 0.0090 USD", "≥ 0.00450 USD", 1);
            unknown.resume("unknown");
            check(&unknown, "≥ 0.0090 USD", "≥ 0.00450 USD", 2);
            for (model, audio, transcript) in [
                ("gpt-transcribe", "≥ 0.0045 USD", "≥ 0.00450 USD"),
                ("whisper", "—", "unpriced"),
            ] {
                let mut report = Report::new("unknown");
                report.resume(model);
                report.audio([60_000, 0]);
                check(&report, audio, transcript, 1);
            }

            let unpriced = Charge {
                input: 10,
                cached: 0,
                output: 2,
                reasoning: 0,
                usd: None,
            };
            let dir = tempfile::tempdir().unwrap();
            let mut legacy = Report::load_for_update(dir.path()).unwrap();
            legacy.record("followup", "model", unpriced.clone(), true);
            check(&legacy, "—", "rate unavailable", 2);
            let mut paid = Report::new("whisper");
            paid.astra(unpriced.clone(), false);
            check(&paid, "—", "rate unavailable", 1);
            let mut report = Report::new("whisper");
            check(&report, "0.0000 USD", "0.00000 USD", 0);
            report.record("memory", "model", unpriced.clone(), true);
            check(&report, "0.0000 USD", "0.00000 USD", 1);
            report.record("memory", "model", unpriced.clone(), false);
            check(&report, "0.0000 USD", "0.00000 USD", 2);
            // Astra plan estimates affect the Audio tile, but have their own row.
            report.rolling_astra(unpriced);
            check(&report, "—", "0.00000 USD", 3);
            report.repair(60_000);
            check(&report, "≥ 0.0045 USD", "0.00000 USD", 3);
        });
    }

    #[gpui_kit::test]
    fn usage_precedes_global_history_and_follows_meeting_details(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                v.ui.show(Page::Costs);
                v.accounts = json!({"chatgpt":{v.prefs.account.clone():{"registered":true}}});
                v.spending = vec![
                    json!({"id":"20250102030405006","title":"Pilot","costs":{"audio_usd":0.0}});
                    20
                ];
                v.meter["costs"] = json!({"audio_usd":0.0});
                v.ui.bill = false;
                cx.notify();
            });
            w.render_frame(cx);
            assert!(
                w.find("ChatUsage").bounds().bottom()
                    <= w.find("choose-Period(\"\")").bounds().top()
            );
            entity.update(cx, |v, cx| {
                v.ui.bill = true;
                cx.notify();
            });
            w.render_frame(cx);
            assert!(w.find("ChatUsage").bounds().top() >= w.find("cost-pricing").bounds().bottom());
            assert!(w.find_all("unpriced-items").is_empty());
            entity.update(cx, |v, cx| {
                v.accounts = json!({});
                cx.notify();
            });
            w.render_frame(cx);
            assert!(w.find_all("ChatUsage").is_empty());
        });
    }

    #[gpui_kit::test]
    fn bill_compares_timed_calls_and_scopes_disclosures_to_the_meeting(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        f.resize(cx, 1400., 1050.);
        f.run(cx, |entity, w, cx| {
            entity.update(cx, |v, cx| {
                crate::i18n::set_ui_language("en");
                v.sidebar = false;
                v.recording = true;
                v.prefs.metrics = true;
                v.begin_session();
                v.meter = json!({"ms":360000, "costs":{"audio_usd":0.0, "llm_usd":0.0, "tasks":[
                    {"mode":"memory", "model":"gpt-6.3-astra", "calls":37, "plan_calls":37,
                     "plan_equivalent":{"usd":1.3721,"missing":0}, "input":1000, "cached":875,
                     "output":85, "reasoning":5,
                     "timing":{"count":37, "auto":35, "wait_ms":154350, "first_ms":227550, "total_ms":231250,
                     "last":{"wait_ms":2930, "first_ms":5820, "total_ms":5950}, "max_first_ms":15970}},
                    {"mode":"final", "model":"gpt-6.3-astra", "calls":1, "plan_calls":1,
                     "plan_equivalent":{"usd":0.0526,"missing":0}}
                ]}});
                cx.notify();
            });
            w.render_frame(cx);
            w.click("Bill", cx);
            w.render_frame(cx);
            w.render_frame(cx);
            for (i, value) in ["0.0000 USD", "1.4247 USD", "87.5%", "14.247 USD/h"].into_iter().enumerate() {
                assert_eq!(w.find(("bill-value", i)).label(), Some(value));
                assert_eq!(w.find(("cost-value", i)).label(), Some(value));
            }
            let bar = w.find("cost-cache-bar").bounds();
            let fill = w.find("cost-cache-fill").bounds();
            assert!((f32::from(fill.size.width) / f32::from(bar.size.width) - 0.875).abs() < 0.02);
            w.click(("cost-value", 0usize), cx);
            assert!(entity.read(cx).ui.visible(Page::Costs));
            assert_eq!(w.find(("cost-last", 0usize)).label(), Some("Wait · Last · 2.93 s"));
            assert_eq!(w.find(("cost-average", 0usize)).label(), Some("Wait · Average · 4.41 s"));
            assert_eq!(w.find(("cost-average", 1usize)).label(), Some("First text · Average · 6.15 s"));
            assert_eq!(w.find(("cost-average", 2usize)).label(), Some("Total · Average · 6.25 s"));
            assert!(w.find_all(("cost-last", 3usize)).is_empty());
            assert!(w.find_all(("input", 0usize)).is_empty());
            for (id, name) in [("cost-pricing", "How costs are calculated"), ("cost-tokens", "Token usage by task")] {
                assert_eq!(w.find(id).label(), Some(name));
                assert_eq!(w.find(id).expanded(), Some(false));
                assert!(w.find(id).bounds().size.height >= px(24.));
                w.click(id, cx);
                w.render_frame(cx);
                assert_eq!(w.find(id).expanded(), Some(true));
            }
            assert_eq!(w.find(("input", 0usize)).label(), Some("Input · 1\u{202f}000"));
            assert_eq!(w.find(("reasoning", 0usize)).label(), Some("Including reasoning · 5"));
            assert_eq!(w.find(("reasoning", 1usize)).label(), Some("Including reasoning · —"));
            entity.update(cx, |v, cx| {
                v.recording = false;
                v.click(A::New, w, cx);
                assert!(!v.session.show_cost_tokens && !v.session.show_pricing);
            });
        });
    }

    #[gpui_kit::test]
    fn saved_bill_fits_the_dock_and_aligns_comparisons(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        for (window, panel, locale) in
            [(620., 254., "pl"), (1080., 460., "en"), (1600., 650., "pl")]
        {
            f.resize(cx, window, 1100.);
            f.run(cx, |entity, w, cx| {
                entity.update(cx, |v, cx| {
                    crate::i18n::set_ui_language(locale);
                    v.sidebar = false;
                    v.prefs.panel_width = panel;
                    v.ui.layout_revision += 1;
                    v.ui.show(Page::Costs);
                    v.ui.bill = true;
                    v.session.show_cost_tokens = true;
                    v.meter = json!({"ms":60000, "costs":{"speech":"whisper","audio_usd":0.012, "repair_usd":0.012, "repair_ms":3500,
                      "tasks":[{"mode":"memory","model":"gpt-6.3-astra","calls":2, "plan_calls":1, "input":1312000, "output":0,
                         "missing":1, "usd":0,"timing":{"count":1,"auto":0,"wait_ms":0,"last":{"total_ms":12345}}}]}});
                    cx.notify();
                });
                w.render_frame(cx);
                w.render_frame(cx);
                let body = w.find("transcription-charge").bounds();
                assert!(body.right() <= px(window - 40.), "{body:?}");
                assert!((f32::from(body.size.width) - (panel - 28.)).abs() <= 1., "{body:?}");
                let tiles = [0usize,1,2,3].map(|i| w.find(("cost-metric", i)).bounds());
                assert_eq!(tiles[0].top() == tiles[3].top(), panel >= 544.);
                for (i, bounds) in tiles.into_iter().enumerate() {
                    let value = w.find(("cost-value",i)).bounds();
                    assert!(bounds.left() >= body.left() && bounds.right() <= body.right());
                    assert!(value.left() >= bounds.left() && value.right() <= bounds.right());
                    assert!(value.bottom() <= bounds.bottom());
                }
                assert!(w.find_all("cost-cache-bar").is_empty());
                assert_eq!(w.find(("cost-value", 1usize)).label(), Some("—"));
                assert!(w.find(("cost-last", 0usize)).label().unwrap().ends_with('—'));
                assert!(w.find(("cost-average", 0usize)).label().unwrap().ends_with('—'));
                let mut top = w.find(("cost-task", 0usize)).bounds().bottom();
                for i in 0..3usize {
                    let recent = w.find(("cost-last",i)).bounds();
                    let mean = w.find(("cost-average",i)).bounds();
                    assert_eq!(recent.top(), mean.top());
                    assert_eq!(recent.right(), w.find(("cost-last",0usize)).bounds().right());
                    assert!(recent.left() >= body.left() && recent.right() <= mean.left() && mean.right() <= body.right());
                    assert!(recent.top() >= top && recent.bottom() < body.top());
                    top = recent.bottom();
                }
                assert!(w.find("cost-tokens").bounds().top() >= w.find("repair-charge").bounds().bottom());
                let input = w.find(("input", 0usize));
                assert!(input.label().unwrap().ends_with("1\u{202f}312\u{202f}000"));
                assert!(input.bounds().left() >= body.left() && input.bounds().right() <= body.right());
                assert_eq!(input.bounds().size.height, px(18.));
                assert!(w.find(("output", 0usize)).label().unwrap().ends_with(" · 0"));
                crate::i18n::set_ui_language("en");
            });
        }
    }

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
            ("≈ 0.0490 USD".into(), "ChatGPT plan · 95.0% cached".into())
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
            ("unpriced".into(), "ChatGPT plan · 95.0% cached".into())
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
        assert_eq!(
            super::task_price(&tasks[0]),
            ("0.01000 USD".into(), "API · 90.0% cached".into())
        );
        assert_eq!(
            super::task_price(&tasks[1]),
            ("0.02000 USD".into(), "API · 33.3% cached".into())
        );
        assert_eq!(
            super::task_price(&tasks[2]),
            ("0.04000 USD".into(), "API".into())
        );
        assert_eq!(
            super::task_price(&b["costs"]["tasks"][0]),
            ("unpriced".into(), "API · 0.0% cached".into())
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
            assert_eq!(
                super::task_price(&task),
                (super::price(&task), "API".into())
            );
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
    fn history_and_period_share_transcript_and_live_rate_completeness() {
        use super::super::meeting::values;
        use crate::{costs::Report, pricing::Charge};

        let mut resumed = Report::new("unknown");
        resumed.resume("gpt-transcribe");
        resumed.audio([60_000, 0]);
        let first = json!({"duration":60_000,"costs":resumed});
        let rows = values(&first["costs"], 60_000);
        assert!(rows.contains(&("Transcript segment", "0.0045 USD".into())));
        assert!(rows.contains(&("Partial live rate", "0.270 USD/h".into())));

        let mut priced = Report::new("gpt-transcribe");
        priced.audio([60_000, 0]);
        let unknown = Charge {
            input: 10,
            cached: 0,
            output: 2,
            reasoning: 0,
            usd: None,
        };
        priced.record("followup", "model", unknown.clone(), false);
        priced.record("memory", "model", unknown, true);
        let second = json!({"duration":60_000,"costs":priced});
        let rows = values(&second["costs"], 60_000);
        assert!(rows.contains(&("Transcript", "0.0045 USD".into())));
        assert!(rows.contains(&("Live rate", "0.270 USD/h".into())));
        assert!(rows.contains(&("Partial estimated live rate", "0.270 USD/h".into())));
        assert!(rows.contains(&("Partial total", "0.0045 USD".into())));

        let (period, ms, _) = super::aggregate(&[&first, &second]);
        assert_eq!(period["missing"], 2);
        assert_eq!(period["partial_audio"], true);
        let rows = values(&period, ms);
        assert!(rows.contains(&("Transcript segment", "0.0090 USD".into())));
        assert!(rows.contains(&("Partial live rate", "0.270 USD/h".into())));
        assert!(rows.contains(&("Partial total", "0.0090 USD".into())));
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
        use super::{audio_lines, price};
        use serde_json::json;
        let task = json!({"missing":2,"calls":2,"usd":0,"input":3,"output":2});
        assert_eq!(price(&task), "unpriced");
        assert_eq!(
            price(&json!({"missing":1,"calls":2,"plan_calls":1,"usd":0})),
            "unpriced"
        );
        assert_eq!(
            price(&json!({"missing":1,"calls":3,"plan_calls":1,"usd":0.2})),
            "≥ 0.20000 USD"
        );
        let lines = audio_lines(
            &json!({"audio_ms":[1000,0],"audio_segments":[{"model":"test","usd":null}],"repair_ms":60000}),
        );
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1], "Segment 1 · test · unpriced");
    }
}
