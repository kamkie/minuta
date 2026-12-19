use super::{
    view::{column, row},
    *,
};
use crate::chatgpt;

impl Desktop {
    pub(super) fn uses_plan(&self) -> bool {
        self.accounts["chatgpt"][&self.prefs.account]["plan"] == true
    }

    pub(super) fn chat_account(&self, cx: &Context<Self>) -> Div {
        let profile = &self.ui.key_profile;
        let info = &self.accounts["chatgpt"][profile];
        let connected = info["connected"] == true;
        let allowed = info["allowed"] == true;
        let plan = info["plan"] == true;
        let paused = info["paused"] == true;
        let mut d = column().gap_1p5().flex_shrink_0().child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .child(t("OpenAI analysis")),
        );
        if let Some(error) = info["error"].as_str() {
            return d.child(self.small(error.to_owned()));
        }
        let label = if plan && paused {
            t("ChatGPT plan paused")
        } else if plan && allowed {
            t("Using ChatGPT plan")
        } else if plan {
            t("ChatGPT plan unavailable")
        } else if self.accounts[profile][0]
            .as_str()
            .is_some_and(|v| !v.is_empty())
        {
            t("Using paid API key")
        } else {
            t("Sign in or add an API key below.")
        };
        d = d.child(self.small(label));
        if let Some(email) = info["email"].as_str().filter(|s| !s.is_empty()) {
            d = d.child(self.small(email.to_owned()));
        }
        if self.ui.login_cancel.is_some() {
            return d
                .child(self.small(t("Finish signing in in your browser.")))
                .child(self.button(A::CancelLogin, t("Cancel sign-in"), cx));
        }
        let idle = self.idle();
        let button = |id, label: &'static str, enabled| {
            self.control(id, label, false, enabled, cx).child(label)
        };
        if !allowed {
            d = d.child(button(A::ChatLogin(false), t("Continue with ChatGPT"), idle).primary());
        } else if !plan || paused {
            d = d
                .child(button(A::ChatPlan(true), t("Use ChatGPT plan"), !self.working()).primary());
        }
        if plan {
            let key = self.accounts[profile][0]
                .as_str()
                .is_some_and(|s| !s.is_empty());
            d = d.child(button(
                A::ChatPlan(false),
                t("Switch to paid API key"),
                key && !self.working(),
            ));
        }
        if info["registered"] == true {
            d = d.child(
                row()
                    .gap_1()
                    .child(self.button(A::ChatUsage, t("Manage usage"), cx))
                    .when(connected, |r| {
                        r.child(button(A::ChatLogout, t("Sign out"), idle))
                    }),
            );
            if !connected {
                d = d.child(button(
                    A::ChatLogin(true),
                    t("Use another ChatGPT account"),
                    idle,
                ));
            }
        }
        d.child(self.small(t("ChatGPT covers analysis only. Use local Whisper or a provider key for transcription. Switching to paid API use is manual.")))
    }

    pub(super) fn chat_action(
        &mut self,
        action: A,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let account = self.ui.key_profile.clone();
        let login = if let A::ChatLogin(new) = action {
            let attempt = chatgpt::Login::begin(&self.backend.root, &account, new)?;
            let (send, recv) = tokio::sync::oneshot::channel();
            self.ui.login_cancel = Some(send);
            cx.open_url(attempt.url.as_str());
            Some((attempt, recv))
        } else {
            None
        };
        self.busy = Some(t(if login.is_some() {
            "Waiting for ChatGPT…"
        } else {
            "Updating account…"
        }));
        let selected = account.clone();
        self.task(
            w,
            cx,
            move |b| async move {
                if let Some((login, cancel)) = login {
                    tokio::select! {
                        _=cancel=>Ok(false),
                        result=login.finish(&b.root,&account)=>result.map(|_|true),
                    }
                } else {
                    match action {
                        A::ChatLogout => chatgpt::sign_out(&b.root, &account).await?,
                        A::ChatPlan(plan) => chatgpt::select(&b.root, &account, plan).await?,
                        _ => unreachable!(),
                    }
                    Ok(true)
                }
            },
            move |v, result, w, cx| {
                v.busy = None;
                v.ui.login_cancel = None;
                if matches!(result, Ok(false)) {
                    return;
                }
                let account = selected;
                v.accounts["chatgpt"][&account] = chatgpt::status(&v.backend.root, &account);
                if let Some(models) = v.prefs.catalog.get_mut(&account) {
                    models.retain(|id, _| crate::notes::provider(id) != "openai");
                }
                if v.prefs.account.is_empty() && result.is_ok() {
                    if let Err(e) = v.set_profile(&account, w, cx) {
                        v.message = e
                    }
                } else if v.prefs.account == account {
                    v.cached_models(cx);
                    v.sync_models(w, cx);
                }
            },
        );
        Ok(())
    }
}
