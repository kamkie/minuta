//! Background proposals live outside the current view so switching meetings is safe.
use super::{view::column, *};
use crate::quality;

pub(super) enum ReviewState {
    Checking,
    Login(String),
    Running,
    Ready(Box<quality::Review>),
    Failed(String),
}
impl Desktop {
    pub(super) fn astra_controls(&self, cx: &Context<Self>) -> Div {
        let mut d = column().gap_1p5();
        let Some(id) = &self.id else { return d };
        if self.recording || self.private_meeting() {
            return d;
        }
        let state = self.ui.reviews.get(id);
        match state {
            None => {
                return d.child(self.button(
                    A::ReviewLogin,
                    tr("Review with Astra…", "Sprawdź z Astrą…"),
                    cx,
                ));
            }
            Some(ReviewState::Checking) => {
                return d.child(self.small(tr("Checking Codex login…", "Sprawdzam konto Codex…")));
            }
            Some(ReviewState::Running) => {
                return d.child(self.small(tr(
                    "Astra is reviewing in the background. Your saved transcript is available.",
                    "Astra sprawdza nagranie w tle. Zapisana transkrypcja jest dostępna.",
                )));
            }
            Some(ReviewState::Login(login)) => {
                d=d.child(self.small(format!("Codex · {login}"))).child(self.small(tr(
                        "Send eligible speech from the last recording segment and vocabulary to OpenAI using this Codex plan. Compare changes before applying.",
                        "Wyślij mowę z ostatniej części nagrania i słownik do OpenAI w ramach tego planu Codex. Porównaj zmiany przed zastosowaniem.")))
                    .child(self.button(A::RunReview,tr("Send for review","Wyślij do sprawdzenia"),cx));
            }
            Some(ReviewState::Failed(e)) => d = d.child(self.small(e.clone())),
            Some(ReviewState::Ready(review)) => {
                let changes = review.changes();
                let count = changes.len();
                d = d.child(self.small(format!(
                    "{} · {count}   {}",
                    tr("Astra suggestions", "Propozycje Astry"),
                    match &review.coverage {
                        Ok(n) => format!("{} · {n}", tr("Unresolved", "Nierozstrzygnięte")),
                        Err(e) =>
                            format!("{} · {e}", tr("Partial review", "Częściowa weryfikacja")),
                    }
                )));
                for (before, after) in changes {
                    d = d.child(
                        column()
                            .gap_1()
                            .p_2()
                            .rounded_md()
                            .bg(cx.theme().colors.secondary)
                            .child(self.small(format!(
                                "{} · {}",
                                tr("Saved", "Zapisano"),
                                crate::i18n::current().caption(before)
                            )))
                            .child(format!("Astra · {}", crate::i18n::current().caption(after))),
                    );
                }
                if count > 0 {
                    d = d.child(
                        self.button(A::ApplyReview, tr("Apply changes", "Zastosuj zmiany"), cx)
                            .primary(),
                    );
                }
            }
        }
        d.child(self.button(
            A::DismissReview,
            tr("Keep current transcript", "Zachowaj bieżącą transkrypcję"),
            cx,
        ))
    }
    pub(super) fn review_action(&mut self, action: A, w: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.id.clone() else { return };
        if self.private_meeting() || !self.idle() {
            return;
        }
        let state = self.ui.reviews.get(&id);
        match (action, state) {
            (A::ReviewLogin, None) => {
                self.ui.reviews.insert(id.clone(), ReviewState::Checking);
                self.task(
                    w,
                    cx,
                    |_| async { quality::review_login().await },
                    move |v, r, _, _| {
                        v.ui.reviews
                            .insert(id, r.map_or_else(ReviewState::Failed, ReviewState::Login));
                    },
                );
            }
            (A::RunReview, Some(ReviewState::Login(login))) => {
                let login = login.clone();
                let settings = self.config(cx);
                let key = id.clone();
                self.ui.reviews.insert(key.clone(), ReviewState::Running);
                self.task(
                    w,
                    cx,
                    move |app| async move {
                        let result = quality::prepare_review(&app, &id, settings, login).await;
                        let costs = crate::costs::Report::load(&app.root.join(&id));
                        Ok((result, costs))
                    },
                    move |v, r, _, _| {
                        let outcome = r.and_then(|(review, costs)| {
                            if v.id.as_ref() == Some(&key)
                                && let Some(costs) = costs
                            {
                                v.meter["costs"] = json!(costs);
                            }
                            review
                        });
                        v.ui.reviews.insert(
                            key,
                            outcome.map_or_else(ReviewState::Failed, |proposal| {
                                ReviewState::Ready(Box::new(proposal))
                            }),
                        );
                    },
                );
            }
            (A::ApplyReview, Some(ReviewState::Ready(r))) if r.changes().len() > 0 => {
                // Retain the proposal if the archive is busy or saving fails.
                self.review(quality::Action::ApplyReview(r.clone()), w, cx);
            }
            (
                A::DismissReview,
                Some(ReviewState::Ready(_) | ReviewState::Failed(_) | ReviewState::Login(_)),
            ) => {
                self.ui.reviews.remove(&id);
            }
            _ => {}
        }
    }
}
