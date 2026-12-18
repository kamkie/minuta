use super::view::row;
use super::*;

#[derive(Default)]
pub(super) struct DeviceWatch {
    known: Devices,
    defaults: [Option<String>; 2],
    routes: [Vec<String>; 2],
    offers: Vec<(String, String, bool)>,
    last: Option<Instant>,
    pending: bool,
}
impl DeviceWatch {
    pub fn baseline(&mut self, devices: Devices, defaults: [Option<String>; 2]) {
        self.known = devices;
        self.defaults = defaults;
    }
    pub fn started(&self) -> bool {
        !self.known.is_empty()
    }
    pub fn applied(&mut self, switched: Option<&str>) {
        if let Some(key) = switched {
            self.dismiss(key);
        } else {
            self.offers.clear();
        }
        // Wait for the newly selected physical endpoints before another switch.
        self.routes = Default::default();
        self.last = None;
    }
    pub fn dismiss(&mut self, key: &str) {
        self.offers.retain(|d| d.0 != key);
    }
    pub fn update(
        &mut self,
        list: Devices,
        defaults: [Option<String>; 2],
        routes: [Vec<String>; 2],
    ) {
        // Ignore an enumeration failure instead of treating every device as new.
        if list.len() <= 2 {
            return;
        }
        let eligible = |d: &(String, String, bool)| {
            let active = &routes[usize::from(!d.2)];
            !active.is_empty() && !active.contains(&d.0)
        };
        self.offers.retain(|d| {
            let group = usize::from(!d.2);
            list.contains(d)
                && eligible(d)
                && (self.defaults[group].as_ref() != Some(&d.0)
                    || defaults[group] == self.defaults[group])
        });
        // Prefer a changed Windows default when a headset exposes several endpoints.
        for (group, default) in defaults.iter().enumerate() {
            let mut candidates = list
                .iter()
                .skip(2)
                .filter(|d| usize::from(!d.2) == group && eligible(d));
            let changed = candidates
                .clone()
                .find(|d| default != &self.defaults[group] && default.as_ref() == Some(&d.0));
            let arrived = candidates.find(|d| !self.known.iter().any(|old| old.0 == d.0));
            if let Some(d) = changed.or(arrived) {
                self.offers.retain(|old| old.2 != d.2);
                self.offers.push(d.clone());
            }
        }
        self.routes = routes;
        self.baseline(list, defaults);
    }
    fn single_route(&self, group: usize) -> bool {
        self.routes[group].len() == 1
            && self.routes[1 - group]
                .iter()
                .all(|id| self.known.iter().any(|d| d.0 == *id))
    }
    fn replacement(&self, key: &str, prefs: &[String]) -> Option<(Vec<String>, Vec<String>)> {
        let (_, _, mic) = self.offers.iter().find(|d| d.0 == key)?;
        let group = usize::from(!mic);
        if !self.single_route(group) {
            return None;
        }
        let old = &self.routes[group][0];
        let alias = ["default-mic", "default-output"][group];
        let mut ids = prefs.to_vec();
        ids.retain(|id| id != old && id != alias);
        ids.push(key.to_owned());
        // Keep the other channel on the actual endpoint, even if Windows
        // has changed both defaults since recording began.
        let mut physical = self.routes[1 - group].clone();
        physical.push(key.to_owned());
        Some((ids, physical))
    }
}

impl Desktop {
    pub(super) fn check_audio(&mut self, now: Instant, w: &mut Window, cx: &mut Context<Self>) {
        let watch = &mut self.session.audio;
        if watch.pending
            || watch
                .last
                .is_some_and(|last| now.duration_since(last) < Duration::from_secs(2))
        {
            return;
        }
        watch.pending = true;
        watch.last = Some(now);
        let generation = self.generation;
        self.task(
            w,
            cx,
            |b| async move {
                let snapshot = tokio::task::spawn_blocking(move || {
                    let list = crate::audio::devices();
                    let defaults = crate::audio::defaults();
                    let routes = b.recording.lock().unwrap().as_ref()?.recorder.routes();
                    Some((list, defaults, routes))
                })
                .await
                .map_err(|e| e.to_string())?;
                Ok(snapshot)
            },
            move |v, r, _, _| {
                if generation != v.generation {
                    return;
                }
                v.session.audio.pending = false;
                if v.session.audio.last == Some(now)
                    && v.recording
                    && v.busy.is_none()
                    && let Ok(Some((list, defaults, routes))) = r
                {
                    let before = v.session.audio.offers.clone();
                    v.session.audio.update(list, defaults, routes);
                    if v.session.audio.offers.iter().any(|d| !before.contains(d)) {
                        v.log("audio_offered");
                    }
                }
            },
        );
    }

    pub(super) fn switch_device(
        &mut self,
        key: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if let Some((ids, physical)) = self.session.audio.replacement(&key, &self.prefs.ids) {
            self.devices = self.session.audio.known.clone();
            self.devices_changed(ids, Some((key, physical)), w, cx)?;
        } else if self.session.audio.offers.iter().any(|d| d.0 == key) {
            self.select_panel(Page::Audio, w, cx);
        }
        Ok(())
    }

    pub(super) fn audio_prompt(&self, cx: &Context<Self>) -> Option<Div> {
        if self.ui.visible(Page::Audio) || self.busy.is_some() {
            return None;
        }
        let watch = &self.session.audio;
        let (key, name, mic) = watch.offers.first()?;
        if watch.routes[usize::from(!mic)].is_empty() {
            return None;
        }
        let label = if *mic {
            t("Switch microphone to")
        } else {
            t("Switch computer audio to")
        };
        let question = format!("{label} {name}?");
        let action = if watch.single_route(usize::from(!mic)) {
            t("Switch")
        } else {
            t("Review devices")
        };
        Some(
            row()
                .gap_2()
                .mt_2()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(cx.theme().colors.secondary)
                .child(
                    div()
                        .id("audio-offer")
                        .aria_label(question.clone())
                        .test_support()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(question.clone())
                        .tooltip(move |w, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(question.clone())
                                .build(w, cx)
                        }),
                )
                .child(self.button(A::KeepDevice(key.clone()), t("Keep current"), cx))
                .child(
                    self.button(A::SwitchDevice(key.clone()), action, cx)
                        .primary(),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::DeviceWatch;
    #[test]
    fn audio_offers_follow_arrival_disconnect_and_default_changes() {
        let mut watch = DeviceWatch::default();
        let routes = [vec!["desk".to_owned()], vec!["speakers".to_owned()]];
        let original = [Some("desk".into()), Some("speakers".into())];
        let devices = vec![
            ("default-mic".into(), "Mic".into(), true),
            ("default-output".into(), "Output".into(), false),
            ("desk".into(), "Desk".into(), true),
            ("speakers".into(), "Speakers".into(), false),
        ];
        watch.baseline(devices.clone(), original.clone());
        watch.update(devices.clone(), original.clone(), routes.clone());
        assert!(watch.offers.is_empty());
        let mut next = devices.clone();
        next.extend([
            ("usb".into(), "USB".into(), false),
            ("boom".into(), "Boom".into(), true),
        ]);
        watch.update(next.clone(), original.clone(), routes.clone());
        assert_eq!(watch.offers.len(), 2);
        watch.dismiss("usb");
        watch.update(next.clone(), original.clone(), routes.clone());
        assert_eq!(watch.offers.len(), 1);
        watch.dismiss("boom");
        let new = [Some("boom".into()), Some("usb".into())];
        watch.update(next.clone(), new.clone(), routes.clone());
        let prefs = ["default-mic".into(), "default-output".into()];
        let (saved, actual) = watch.replacement("usb", &prefs).unwrap();
        assert_eq!(actual, ["desk", "usb"]);
        assert_eq!(saved, ["default-mic", "usb"]);
        watch.applied(Some("usb"));
        watch.update(
            next.clone(),
            new.clone(),
            [routes[0].clone(), vec!["usb".into()]],
        );
        assert_eq!(
            watch.replacement("boom", &saved).unwrap().1,
            ["usb", "boom"]
        );
        watch.update(devices.clone(), original.clone(), routes.clone());
        assert!(watch.offers.is_empty());
        watch.update(
            next.clone(),
            new.clone(),
            [vec![], vec!["speakers".into(), "monitor".into()]],
        );
        assert_eq!(watch.offers.len(), 1);
        assert!(watch.replacement("usb", &prefs).is_none());
        watch.update(next, original, routes);
        assert!(watch.offers.is_empty());
    }
}
