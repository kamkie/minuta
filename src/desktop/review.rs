use super::view::{clock, column, row};
use super::*;
impl Desktop {
    pub(super) fn quality(&self, cx: &Context<Self>) -> Div {
        let mut d = column().gap_2().flex_shrink_0();
        let c = cx.theme().colors;
        let Some(rows) = self.review["rows"].as_array() else {
            if !self.working() && !self.session.inspect_pending {
                return d.child(self.button(A::RetryQuality, t("Retry"), cx));
            }
            return d.child(tr("Loading…", "Wczytywanie…"));
        };
        let mut filters = row().gap_1p5().flex_wrap();
        for (key, label, count) in [
            (
                "issues",
                "Needs review",
                self.review["issues"].as_u64().unwrap_or_default() as usize,
            ),
            (
                "unknown",
                "Uncertain speakers",
                self.review["unknown"].as_u64().unwrap_or_default() as usize,
            ),
            (
                "repaired",
                "Corrected",
                rows.iter().filter(|r| r["repaired"] == true).count(),
            ),
            ("all", "All", rows.len()),
        ] {
            filters = filters.child(
                self.button(A::ReviewFilter(key), format!("{} · {count}", t(label)), cx)
                    .when(self.session.quality_filter == key, |b| b.primary()),
            );
        }
        let idle = !self.working();
        let repair = self.review["issues"].as_u64().unwrap_or_default() > 0;
        d=d.child(self.astra_controls(cx)).child(filters).child(row().gap_2().flex_wrap()
        .when(!self.private_meeting(),|d|d.child(self.control(A::RepairAll,t("Fix automatically"),true,idle&&repair,cx).child(t("Fix automatically"))))
        .when(self.accounts["voices"]==true,|r|r.child(self.control(A::ImproveSpeakers,t("Improve speaker attribution"),false,idle && rows.iter().any(|r|r["source"]==1&&r["manual"]!=true&&r["speaker"].as_str().is_some_and(crate::speakers::automatic_label)),cx).child(t("Improve speaker attribution"))))
        .child(self.control(A::Undo,t("Undo change"),false,idle && self.review["undo"]==true,cx).child(t("Undo change")))
        .child(self.control(A::Final,t("Regenerate notes"),false,idle && self.analysis_enabled() && !self.transcript.trim().is_empty(),cx).child(t("Regenerate notes"))))
        .when(!self.private_meeting(),|d|d.child(self.small(t("Audio repair sends selected clips to OpenAI gpt-transcribe. Text and speaker edits leave existing notes unchanged."))));
        let compare = &self.session.comparison;
        d = d.child(
            row()
                .gap_1p5()
                .flex_wrap()
                .child(self.button(A::ImportTeams, t("Compare with Teams"), cx))
                .when(!compare.source.is_empty(), |r| {
                    r.child(self.button(A::ReviewFilter("teams"), t("Teams comparison"), cx))
                })
                .when(!compare.matches.is_empty(), |r| {
                    r.child(
                        self.button(
                            A::ApplyTeams,
                            format!("{}{}", t("Fill in speakers · "), compare.matches.len()),
                            cx,
                        )
                        .primary(),
                    )
                }),
        );
        if self.session.quality_filter == "teams" {
            for (i, (ms, person, text)) in compare.gaps.iter().enumerate() {
                d = d.child(self.small(format!("{}  {person}", clock(*ms))));
                if self.session.gap == Some(i) {
                    d = d.child(self.field("edit", t("Turn text"))).child(
                        self.button(A::Gap(i), tr("Add turn", "Dodaj wypowiedź"), cx)
                            .primary(),
                    );
                } else {
                    d = d
                        .child(text.clone())
                        .child(self.button(A::EditGap(i), t("Edit text"), cx));
                }
            }
        }
        let mut found = false;
        for (i, r) in rows.iter().enumerate() {
            let id = r["id"].as_u64().unwrap_or_default() as usize;
            let team = compare.linked.get(&id);
            if match self.session.quality_filter.as_str() {
                "teams" => team.is_none(),
                "issues" => r["issue"].is_null(),
                "unknown" => r["unknown"] != true,
                "repaired" => r["repaired"] != true,
                _ => false,
            } {
                continue;
            }
            found = true;
            let who = crate::i18n::current().speaker(r["speaker"].as_str().unwrap_or_default());
            let issue = match r["issue"].as_str() {
                Some("alfabet") => t("unexpected script"),
                Some("niepotwierdzone") => t("unconfirmed"),
                Some("brak tekstu") => t("missing text"),
                Some(_) => t("short result"),
                _ => "",
            };
            let mut card = column()
                .flex_shrink_0()
                .p_3()
                .rounded_lg()
                .gap_1p5()
                .bg(c.sidebar)
                .child(div().font_weight(FontWeight::SEMIBOLD).child(format!(
                    "{} · {who}  {issue}",
                    clock(r["start"].as_u64().unwrap_or_default())
                )))
                .child(
                    crate::i18n::current()
                        .caption(r["text"].as_str().unwrap_or_default())
                        .into_owned(),
                );
            if let Some(original) = r["original"].as_str() {
                card =
                    card.child(self.small(format!("{} · {original}", tr("Original", "Oryginał"))));
            }
            if let Some((_, person, line)) = team {
                card = card.child(self.small(format!("Teams · {person} · {line}")));
            }
            if self.editing == Some(i) {
                if self.speaker_target.is_some() {
                    card = card.child(self.field("speaker", t("Speaker"))).child(
                        row()
                            .gap_1p5()
                            .child(self.button(A::Speaker, t("Save"), cx))
                            .child(self.button(A::Unknown, t("Others"), cx)),
                    );
                }
                card = card.child(self.field("edit", t("Turn text"))).child(
                    row()
                        .gap_1p5()
                        .child(self.button(A::Text, t("Save"), cx).primary())
                        .child(self.button(A::CancelEdit, t("Cancel"), cx)),
                );
            } else {
                card = card.child(
                    row()
                        .flex_wrap()
                        .child(self.button(A::Row(i), t("Edit text"), cx))
                        .when(
                            !self.private_meeting() && r["end"].as_u64() > r["start"].as_u64(),
                            |d| d.child(self.button(A::Transcribe(i), t("Transcribe again"), cx)),
                        ),
                );
            }
            d = d.child(card);
        }
        if !found {
            d = d.child(self.small(t("No turns in this view.")))
        }
        d
    }
}
