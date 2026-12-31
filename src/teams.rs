//! Read the visible transcript in a Teams call. UIA interfaces live only in the worker's MTA.
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM},
        System::{Com::*, Threading::*, Variant::VARIANT},
        UI::{Accessibility::*, WindowsAndMessaging::*},
    },
    core::{BOOL, Interface, PWSTR, Result},
};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Entry {
    pub name: String,
    pub text: String,
    pub time: String,
}

// Prefer the most informative result across Teams windows. An unreadable
// window takes precedence over negative results, but not a detected panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Starting,
    NoWindow,
    NoCall,
    NoPanel,
    Error,
    Empty,
    Unrecognized,
    Active,
    Ambiguous,
    Stale,
}

// These are Teams UI control labels, independent of meeting speech.
fn mic_action(name: &str) -> Option<bool> {
    let name = name.split('(').next()?.trim().to_lowercase();
    match name.as_str() {
        "unmute"
        | "unmute mic"
        | "unmute microphone"
        | "wyłącz wyciszenie"
        | "włącz mikrofon"
        | "wyłącz wyciszenie mikrofonu" => Some(true),
        "mute" | "mute mic" | "mute microphone" | "wycisz" | "wycisz mikrofon" => Some(false),
        _ => None,
    }
}

#[derive(Clone, Copy, Default)]
pub struct Options {
    pub names: bool,
    pub voice: bool,
}

#[cfg(test)]
#[test]
fn microphone_actions_are_distinct() {
    assert_eq!(mic_action("Unmute (Ctrl+Shift+M)"), Some(true));
    assert_eq!(mic_action("Wycisz (Ctrl+Shift+M)"), Some(false));
    assert_eq!(mic_action("Mute options"), None);
}
// Far more than collect between two looks. The recording must not miss a mute.
const READINGS: usize = 32;
struct Snapshot {
    muted: Option<bool>,
    completed: Instant,
    read: Instant,
    changed: Instant,
    windows: usize,
    status: Status,
    rows: Vec<Entry>,
    // Oldest first, until the recording takes them.
    readings: VecDeque<Reading>,
}

/// What is known about the Teams microphone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reading {
    /// Teams was read between these times, which can be a second apart. Without a
    /// value, no mute button was found.
    Taken {
        read: Instant,
        done: Instant,
        muted: Option<bool>,
    },
    /// Teams has not answered for a while.
    Stale,
}

impl Snapshot {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            muted: None,
            completed: now,
            read: now,
            changed: now,
            windows: 0,
            status: Status::Starting,
            rows: vec![],
            readings: VecDeque::new(),
        }
    }

    fn update(&mut self, read: Instant, windows: usize, status: Status, rows: Vec<Entry>) {
        if self.rows != rows {
            self.changed = read;
            self.rows = rows;
        }
        self.windows = windows;
        self.read = read;
        self.status = status;
        if self.readings.len() == READINGS {
            // What is dropped may have been a mute.
            self.readings.pop_front();
            self.readings[0] = Reading::Stale;
        }
        self.readings.push_back(Reading::Taken {
            read,
            done: self.completed.max(read),
            muted: self.muted,
        });
    }

    fn microphone(&self) -> Option<(Instant, bool)> {
        (self.completed.elapsed() <= Duration::from_millis(1800)
            && self.read.elapsed() <= Duration::from_secs(3))
        .then_some((self.read, self.muted?))
    }
    fn take_readings(&mut self) -> Vec<Reading> {
        let fresh = self.completed.elapsed() <= Duration::from_millis(1800)
            && self.read.elapsed() <= Duration::from_secs(3);
        let mut readings: Vec<_> = self.readings.drain(..).collect();
        if !fresh && self.status == Status::Error {
            // The reader has ended, so no value can follow.
            let now = Instant::now();
            readings.push(Reading::Taken {
                read: now,
                done: now,
                muted: None,
            });
        } else if !fresh {
            readings.push(Reading::Stale);
        }
        readings
    }
    fn status(&self) -> Status {
        let stalled = self.read.elapsed() > Duration::from_secs(3);
        if self.status == Status::Active
            && (stalled || self.changed.elapsed() > Duration::from_secs(15))
        {
            Status::Stale
        } else if stalled {
            Status::Error
        } else {
            self.status
        }
    }
}

pub struct Watcher {
    data: Arc<Mutex<Snapshot>>,
    // Dropping the last sender interrupts recv_timeout without joining a blocked provider.
    _stop: mpsc::Sender<()>,
}

impl Watcher {
    /// Everything read since the last call, in order. Empty while a reading is on
    /// its way.
    pub fn readings(&self) -> Vec<Reading> {
        let data = self.data.lock();
        data.map_or_else(|_| vec![Reading::Stale], |mut data| data.take_readings())
    }

    pub fn snapshot(&self) -> Vec<Entry> {
        let Ok(data) = self.data.lock() else {
            return vec![];
        };
        if data.status() != Status::Active {
            return vec![];
        }
        data.rows.clone()
    }

    pub fn diagnostics(&self) -> serde_json::Value {
        let Ok(data) = self.data.lock() else {
            return serde_json::json!({"status":"error","windows":0,"age_ms":0,"read_ms":0,"rows":[]});
        };
        // Keep the last visible turns for inspection during silence. Recording
        // still uses snapshot(), which never supplies stale speaker labels.
        serde_json::json!({
            "status": data.status(),
            "windows": data.windows, "muted": data.microphone().map(|(_,m)|m),
            "age_ms": data.changed.elapsed().as_millis(),
            "read_ms": data.read.elapsed().as_millis(),
            "rows": &data.rows[data.rows.len().saturating_sub(6)..],
        })
    }
}

type Poll = (usize, Status, Vec<Entry>, Option<bool>);

// Read Teams until the watcher is dropped.
fn follow(shared: &Mutex<Snapshot>, stop: &mpsc::Receiver<()>, mut poll: impl FnMut() -> Poll) {
    loop {
        let read = Instant::now();
        let (windows, status, rows, muted) = poll();
        if let Ok(mut state) = shared.lock() {
            state.muted = muted;
            state.completed = Instant::now();
            state.update(read, windows, status, rows);
        }
        if stop.recv_timeout(Duration::from_millis(700)) != Err(mpsc::RecvTimeoutError::Timeout) {
            break;
        }
    }
}

#[cfg(test)]
tokio::task_local! {
    /// Replaces Teams in a recording. Each entry is how long a reading takes in ms
    /// and its value. The last one repeats.
    pub(crate) static SCRIPT: Vec<(u64, Option<bool>)>;
    /// Every reading that was really taken, whether or not the recording used it.
    pub(crate) static TAKEN: Arc<Mutex<Vec<Reading>>>;
}

#[cfg(test)]
fn watch_script(script: Vec<(u64, Option<bool>)>) -> Watcher {
    let (tx, rx) = mpsc::channel();
    let data = Arc::new(Mutex::new(Snapshot::new()));
    let shared = data.clone();
    let log = TAKEN.try_with(Clone::clone).unwrap_or_default();
    thread::spawn(move || {
        let mut next = 0;
        follow(&shared, &rx, || {
            let (ms, muted) = script[next.min(script.len() - 1)];
            next += 1;
            let read = Instant::now();
            thread::sleep(Duration::from_millis(ms));
            let done = Instant::now();
            log.lock()
                .unwrap()
                .push(Reading::Taken { read, done, muted });
            (1, Status::NoPanel, vec![], muted)
        });
    });
    Watcher { data, _stop: tx }
}

pub fn watch() -> Watcher {
    #[cfg(test)]
    if let Ok(script) = SCRIPT.try_with(Clone::clone) {
        return watch_script(script);
    }
    let (tx, rx) = mpsc::channel();
    let data = Arc::new(Mutex::new(Snapshot::new()));
    let shared = data.clone();
    let worker = thread::Builder::new()
        .name("teams-uia".into())
        .spawn(move || {
            let result = with_reader(|reader| {
                follow(&shared, &rx, || reader.poll());
                Ok(())
            });
            if result.is_err()
                && let Ok(mut state) = shared.lock()
            {
                state.status = Status::Error;
            }
        });
    if worker.is_err()
        && let Ok(mut state) = data.lock()
    {
        state.status = Status::Error;
    }
    Watcher { data, _stop: tx }
}

fn with_reader<T>(run: impl FnOnce(&Reader) -> Result<T>) -> Result<T> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let result = Reader::new().and_then(|reader| run(&reader));
        CoUninitialize();
        result
    }
}

fn teams_process(window: HWND) -> bool {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut path = [0; 1024];
        let mut size = path.len() as u32;
        let result = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut size,
        );
        let _ = CloseHandle(process);
        result.is_ok()
            && matches!(
                String::from_utf16_lossy(&path[..size as usize])
                    .to_ascii_lowercase()
                    .rsplit('\\')
                    .next(),
                Some("ms-teams.exe" | "teams.exe")
            )
    }
}

unsafe extern "system" fn collect(window: HWND, param: LPARAM) -> BOOL {
    // EnumWindows calls synchronously with a pointer to poll's local vector.
    unsafe {
        if IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool() && teams_process(window)
        {
            (*(param.0 as *mut Vec<HWND>)).push(window);
        }
    }
    BOOL(1)
}

struct Reader {
    ui: IUIAutomation2,
    call: IUIAutomationCondition,
    mic: IUIAutomationCondition,
    panel: IUIAutomationCondition,
    lines: IUIAutomationCondition,
    cache: IUIAutomationCacheRequest,
}

impl Reader {
    fn new() -> Result<Self> {
        unsafe {
            let ui: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            ui.SetConnectionTimeout(800)?;
            ui.SetTransactionTimeout(1200)?;
            let selectors = |names: &[&str], ids: &[&str]| {
                let mut terms = vec![];
                for (property, values) in [
                    (UIA_NamePropertyId, names),
                    (UIA_AutomationIdPropertyId, ids),
                ] {
                    for &value in values {
                        terms.push(Some(ui.CreatePropertyConditionEx(
                            property,
                            &VARIANT::from(value),
                            PropertyConditionFlags_IgnoreCase,
                        )?));
                    }
                }
                ui.CreateOrConditionFromNativeArray(&terms)
            };
            let control = |kind: UIA_CONTROLTYPE_ID| {
                ui.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(kind.0))
            };
            let call = ui.CreateAndCondition(
                &ui.CreateOrCondition(
                    &control(UIA_ButtonControlTypeId)?,
                    &control(UIA_SplitButtonControlTypeId)?,
                )?,
                &selectors(
                    &[
                        "Leave",
                        "Leave call",
                        "Leave (Ctrl+Shift+H)",
                        "Leave call (Ctrl+Shift+H)",
                        "Hang up",
                        "Opuść",
                        "Opuść (Ctrl+Shift+H)",
                        "Opuść rozmowę",
                        "Rozłącz",
                        "Rozłącz się",
                        "Opuść spotkanie",
                    ],
                    &[
                        "hangup-button",
                        "hangup-button-button",
                        "hangup-button-split-button",
                    ],
                )?,
            )?;
            let mic = selectors(
                &[
                    "Mute (Ctrl+Shift+M)",
                    "Unmute (Ctrl+Shift+M)",
                    "Wycisz (Ctrl+Shift+M)",
                    "Wyłącz wyciszenie (Ctrl+Shift+M)",
                ],
                &[
                    "microphone-button",
                    "microphone-button-button",
                    "mic-button",
                    "mute-button",
                ],
            )?;
            let panel = selectors(
                &[
                    "Transcript",
                    "Transcription",
                    "Live transcript",
                    "Live transcription",
                    "Transcript pane",
                    "Transkrypcja",
                    "Transkrypcja na żywo",
                    "Transkrypcja spotkania",
                    "Meeting transcript",
                    "Transkrypcja rozmowy",
                    "Okienko transkrypcji",
                ],
                &[
                    "transcript-pane",
                    "transcript-panel",
                    "transcript-content",
                    "transcriptContainerRef",
                    "transcription-pane",
                ],
            )?;
            let lines = ui.CreateAndCondition(
                &control(UIA_TextControlTypeId)?,
                &ui.CreatePropertyCondition(UIA_IsOffscreenPropertyId, &VARIANT::from(false))?,
            )?;
            let cache = ui.CreateCacheRequest()?;
            cache.SetAutomationElementMode(AutomationElementMode_None)?;
            cache.AddProperty(UIA_NamePropertyId)?;
            cache.AddProperty(UIA_ClassNamePropertyId)?;
            Ok(Self {
                ui,
                call,
                mic,
                panel,
                lines,
                cache,
            })
        }
    }

    fn poll(&self) -> Poll {
        let mut windows: Vec<HWND> = vec![];
        unsafe {
            if EnumWindows(
                Some(collect),
                LPARAM(std::ptr::addr_of_mut!(windows) as isize),
            )
            .is_err()
            {
                return (0, Status::Error, vec![], None);
            }
        }
        let count = windows.len();
        let mut calls = Vec::new();
        // Only a detected call contributes a sample. Reading its transcript
        // pane can fail independently of the microphone button.
        let (status, rows) = select_panel(
            windows
                .into_iter()
                .map(|window| self.read(window, &mut calls)),
        );
        let muted = match calls.as_slice() {
            [state] => *state,
            _ => None,
        };
        (count, status, rows, muted)
    }

    fn read(&self, window: HWND, calls: &mut Vec<Option<bool>>) -> Result<(Status, Vec<Entry>)> {
        let mut status = Status::NoPanel;
        unsafe {
            let root = self.ui.ElementFromHandle(window)?;
            // A recap in the main Teams window can have the same title and rows.
            // FindAll distinguishes zero matches from a UIA provider error.
            if root.FindAll(TreeScope_Descendants, &self.call)?.Length()? == 0 {
                return Ok((Status::NoCall, vec![]));
            }
            calls.push((|| {
                let buttons = root.FindAll(TreeScope_Descendants, &self.mic).ok()?;
                if buttons.Length().ok()? != 1 {
                    return None;
                }
                let button = buttons.GetElement(0).ok()?;
                if !button.CurrentIsEnabled().ok()?.as_bool()
                    || button.CurrentIsOffscreen().ok()?.as_bool()
                {
                    return None;
                }
                mic_action(&String::from_utf16_lossy(&button.CurrentName().ok()?))
            })());
            let matches = root.FindAll(TreeScope_Descendants, &self.panel)?;
            for i in 0..matches.Length()?.min(8) {
                let mut pane = matches.GetElement(i)?;
                if pane.CurrentIsOffscreen()?.as_bool() || !pane.CurrentIsEnabled()?.as_bool() {
                    continue;
                }
                // Some Teams builds expose only a heading. Restrict its search to
                // the nearest side panel, never the entire meeting document.
                let heading = pane.CurrentAriaRole().is_ok_and(|role| role == "heading")
                    || pane
                        .cast::<IUIAutomationElement8>()
                        .and_then(|e| e.CurrentHeadingLevel())
                        .is_ok_and(|h| h.0 >= HeadingLevel1.0);
                for depth in 0..=4 {
                    if depth > 0 {
                        if !heading {
                            break;
                        }
                        pane = self.ui.ControlViewWalker()?.GetParentElement(&pane)?;
                    }
                    let kind = pane.CurrentControlType()?;
                    if [UIA_WindowControlTypeId, UIA_DocumentControlTypeId].contains(&kind) {
                        break;
                    }
                    if ![
                        UIA_GroupControlTypeId,
                        UIA_ListControlTypeId,
                        UIA_PaneControlTypeId,
                        UIA_CustomControlTypeId,
                    ]
                    .contains(&kind)
                    {
                        continue;
                    }
                    if depth > 0
                        && (pane.CurrentIsOffscreen()?.as_bool()
                            || !pane.CurrentIsEnabled()?.as_bool()
                            || !pane.CurrentName()?.is_empty()
                            || pane.FindAll(TreeScope_Descendants, &self.call)?.Length()? > 0)
                    {
                        break;
                    }
                    let texts =
                        pane.FindAllBuildCache(TreeScope_Descendants, &self.lines, &self.cache)?;
                    let len = texts.Length()?;
                    let mut lines = vec![];
                    for j in (len - 96).max(0)..len {
                        let text = texts.GetElement(j)?;
                        let class =
                            String::from_utf16_lossy(&text.CachedClassName()?).to_ascii_lowercase();
                        let value = String::from_utf16_lossy(&text.CachedName()?);
                        for line in value.lines().map(str::trim).filter(|s| !s.is_empty()) {
                            lines.push((
                                line.to_owned(),
                                class.contains("author") || class.contains("displayname"),
                            ));
                        }
                    }
                    let rows = parse(&lines);
                    if !rows.is_empty() {
                        return Ok((Status::Active, rows));
                    }
                    status = status.max(if lines.is_empty() {
                        Status::Empty
                    } else {
                        Status::Unrecognized
                    });
                }
            }
        }
        Ok((status, vec![]))
    }
}

fn select_panel(
    windows: impl Iterator<Item = Result<(Status, Vec<Entry>)>>,
) -> (Status, Vec<Entry>) {
    let mut best = (Status::NoWindow, vec![]);
    for window in windows {
        let (status, rows) = window.unwrap_or((Status::Error, vec![]));
        if best.0 == Status::Active && status == Status::Active {
            return (Status::Ambiguous, vec![]);
        }
        if status > best.0 {
            best = (status, rows);
        }
    }
    best
}

fn timestamp(value: &str) -> bool {
    let parts: Vec<_> = value.split(':').collect();
    (2..=3).contains(&parts.len())
        && parts[0].len() <= 2
        && parts[0].parse::<u8>().is_ok()
        && parts[1..]
            .iter()
            .all(|p| p.len() == 2 && p.parse::<u8>().is_ok_and(|n| n < 60))
}

fn speaker(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 160
        && value.split_whitespace().count() <= 12
        && value.chars().any(char::is_alphabetic)
        && !value.contains(['<', '>', '?', '!'])
        && !matches!(
            value.to_lowercase().as_str(),
            "transcript" | "transkrypcja" | "unknown speaker" | "nieznany mówca"
        )
}

// Unmarked inline headers must separate speech. Do not infer identity
// from a speaker's spelling or the wall-clock gap between turns.
fn clock_suffix(line: &str) -> Option<&str> {
    let mut words = line.split_whitespace();
    let mut last = words.next_back()?;
    if last.eq_ignore_ascii_case("am") || last.eq_ignore_ascii_case("pm") {
        last = words.next_back()?;
    }
    timestamp(last).then_some(last)
}

// Teams may flatten a label and a timestamp into one unmarked text node.
// A bare word and a clock are indistinguishable from ordinary speech.
// For previously unseen labels accept login markers or a multicomponent
// display name. Mixed-case connectors also need clock continuity.
fn inline_header(label: &str, previous: &str, stamp: &str) -> bool {
    let label = label.trim();
    let mut parts = label.split_whitespace();
    let Some(first) = parts.next() else {
        return false;
    };
    let Some(last) = parts.next_back() else {
        return label.contains(['.', '@', '_'])
            && label.chars().next().is_some_and(char::is_alphanumeric)
            && label.ends_with(char::is_alphanumeric);
    };
    let capital = |s: &str| {
        s.chars()
            .next()
            .is_some_and(|c| c.is_alphabetic() && !c.is_lowercase())
    };
    if !capital(first) || !capital(last) || label.contains(':') {
        return false;
    }
    let mut mixed = false;
    for part in parts {
        if !capital(part) {
            if part.chars().count() > 3 {
                return false;
            }
            mixed = true;
        }
    }
    if !mixed {
        return true;
    }
    let clock = |s: &str| -> Option<u32> {
        let mut words = s.split_whitespace();
        let (h, m) = words.next()?.split_once(':')?;
        let mut h = h.parse::<u32>().ok()?;
        if let Some(suffix) = words.next() {
            h %= 12;
            if suffix.eq_ignore_ascii_case("pm") {
                h += 12;
            }
        }
        Some(h * 60 + m.parse::<u32>().ok()?)
    };
    clock(previous)
        .zip(clock(stamp))
        .is_some_and(|(a, b)| (b + 1440 - a % 1440) % 1440 <= 5)
}

fn parse(lines: &[(String, bool)]) -> Vec<Entry> {
    let mut headers: Vec<(usize, usize, &str, &str)> = vec![];
    for (i, (line, author)) in lines.iter().enumerate() {
        if let Some(last) = clock_suffix(line) {
            let (name, time) = line.rsplit_once(last).unwrap();
            let stamp = line[line.len() - time.len() - last.len()..].trim();
            if let Some(&(_, end, _, previous)) = headers.last()
                && !*author
                && !name.trim().is_empty()
                && !name.trim_end().ends_with([',', '•'])
                && last.matches(':').count() == 1
                && !headers.iter().any(|h| h.2 == name.trim())
                && (end == i
                    || !inline_header(name, previous, stamp)
                    || lines.get(i + 1).is_some_and(|(next, marked)| {
                        *marked
                            || clock_suffix(next)
                                .is_some_and(|stamp| next.trim_start().starts_with(stamp))
                    }))
            {
                continue;
            }
            let name = name.trim().trim_end_matches([',', '•']).trim();
            let (start, name) = if name.is_empty() && i > 0 {
                (i - 1, lines[i - 1].0.as_str())
            } else {
                (i, name)
            };
            if headers
                .last()
                .is_some_and(|&(_, end, _, _)| end == start + 1)
            {
                headers.pop();
            }
            headers.push((start, i + 1, name, stamp));
        } else if *author {
            headers.push((i, i + 1, line.as_str(), ""));
        }
    }
    let mut rows = vec![];
    for (i, &(_, start, name, time)) in headers.iter().enumerate() {
        let end = headers.get(i + 1).map_or(lines.len(), |h| h.0);
        if !speaker(name) || start >= end {
            continue;
        }
        let text = lines[start..end]
            .iter()
            .map(|(s, _)| s.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        rows.push(Entry {
            name: name.into(),
            time: time.into(),
            text,
        });
    }
    rows.drain(..rows.len().saturating_sub(12));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::{Win32::Foundation::WPARAM, core::w};

    fn lines(values: &[&str]) -> Vec<(String, bool)> {
        values.iter().map(|s| (s.to_string(), false)).collect()
    }

    #[test]
    fn time_mentioned_in_speech_does_not_replace_the_speaker() {
        let rows = parse(&lines(&[
            "Jan",
            "12:01",
            "Wracam o 14:30",
            "Zdążymy na spotkanie.",
            "Anna de Vries 12:02",
            "Tak.",
            "kamil.k 12:03",
            "See you at 14:30",
        ]));
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].name, "Jan");
        assert_eq!(rows[0].text, "Wracam o 14:30 Zdążymy na spotkanie.");
        assert_eq!(rows[1].name, "Anna de Vries");
        assert_eq!(rows[2].name, "kamil.k");
        assert_eq!(rows[2].text, "See you at 14:30");
    }

    #[test]
    fn inline_names_and_clock_qualifiers_are_distinct() {
        for phrase in [
            "We start after 14:30",
            "o 12:30",
            "around 12:30 PM",
            "około 12:15",
            "we start after 12:30",
            "At 14:30",
            "Around 3:30 PM",
            "After 14:30",
            "Około 14:30",
            "Before 9:00",
            "Jutro 14:30",
            "O 14:30",
            "Let's meet Friday 14:30",
            "See you Friday 14:30",
            "Back on Monday 9:30",
            "Call me Monday 14:30",
            "Mam spotkanie z Anną 14:30",
            "około 14:30",
            "around 3:30 PM",
            "o godzinie 14:30",
            "Spotkanie jutro 14:30",
            "between 14:00 and 15:30",
        ] {
            let rows = parse(&lines(&[
                "Jan",
                "12:01",
                phrase,
                "Ok.",
                "Thanh Do 12:05",
                "Tak.",
                "Kim Na 12:06",
                "Hej.",
            ]));
            assert_eq!(rows.len(), 3, "{phrase}");
            assert_eq!(rows[0].name, "Jan");
            assert_eq!(rows[0].text, format!("{phrase} Ok."));
            assert_eq!(rows[1].name, "Thanh Do");
            assert_eq!(rows[2].name, "Kim Na");
            let mid = parse(&lines(&["Jan", "12:01", "Update.", phrase, "Ok."]));
            assert_eq!(mid.len(), 1, "{phrase}");
            assert_eq!(mid[0].text, format!("Update. {phrase} Ok."));
        }
    }

    #[test]
    fn pending_header_is_not_part_of_the_previous_speech() {
        let entries = parse(&lines(&[
            "Jan",
            "12:01",
            "Long update.",
            "Ania Nowak 12:08",
        ]));
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].text, "Long update.");
    }

    #[test]
    fn inline_speaker_changes_after_a_long_gap() {
        let input = lines(&[
            "Jan",
            "12:01",
            "Long update.",
            "More.",
            "Ania Nowak 12:08",
            "Tak.",
        ]);
        let entries = parse(&input);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].text, "Long update. More.");
        assert_eq!(entries[1].name, "Ania Nowak");
        assert_eq!(entries[1].text, "Tak.");
        for name in ["ania", "anna nowak", "小林"] {
            let label = format!("{name} 12:08");
            let entries = parse(&lines(&[
                name, "11:56", "Start.", "Jan", "12:01", "Update.", &label, "Hello",
            ]));
            assert_eq!(entries[2].name, name);
        }
    }

    #[test]
    fn header_timing_supports_lowercase_and_author_metadata() {
        let mut input = lines(&[
            "Jan",
            "12:01",
            "Hello",
            "ania 12:03",
            "Other",
            "At 14:30",
            "mira 15:00",
            "Hello",
        ]);
        input[3].1 = true;
        input[6].1 = true;
        let entries = parse(&input);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[1].name, "ania");
        assert_eq!(entries[1].text, "Other At 14:30");
        assert_eq!(entries[2].name, "mira");
    }

    #[test]
    fn visible_turns_in_order() {
        let rows = parse(&lines(&[
            "Transcript",
            "Jan Łącki",
            "10:24 AM",
            "Plan na dziś.",
            "Druga część.",
            "Ewa Kowalska 0:10:20",
            "Już gotowe.",
            "Unknown speaker",
            "10:26 AM",
            "Anonim",
        ]));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "Jan Łącki");
        assert_eq!(rows[0].time, "10:24 AM");
        assert_eq!(rows[0].text, "Plan na dziś. Druga część.");
        assert_eq!(rows[1].name, "Ewa Kowalska");
        assert_eq!(rows[1].text, "Już gotowe.");
        assert!(parse(&lines(&["Transkrypcja", "Chat", "Jan", "Treść"])).is_empty());
        assert!(parse(&lines(&["Jan", "12:64", "Treść"])).is_empty());
    }

    #[test]
    fn a_missing_mute_button_differs_from_a_missing_reading() {
        let ago = |ms| Instant::now() - Duration::from_millis(ms);
        let mut s = Snapshot::new();
        assert_eq!(s.take_readings(), []);
        // The first reading hangs.
        (s.completed, s.read) = (ago(1900), ago(1900));
        assert_eq!(s.take_readings(), [Reading::Stale]);
        // Every reading is kept in order and taken once.
        let mut expected = vec![];
        for muted in [None, Some(true), Some(false)] {
            let (read, done) = (ago(500), Instant::now());
            (s.completed, s.muted) = (done, muted);
            s.update(read, 1, Status::NoPanel, vec![]);
            expected.push(Reading::Taken { read, done, muted });
        }
        assert_eq!(s.take_readings(), expected);
        assert_eq!(s.take_readings(), []);
        s.completed = ago(1900);
        assert_eq!(s.take_readings(), [Reading::Stale]);
        // A recording that looks too late learns that something is missing.
        s.completed = Instant::now();
        for _ in 0..=READINGS {
            s.update(Instant::now(), 1, Status::NoPanel, vec![]);
        }
        let readings = s.take_readings();
        assert_eq!(readings.len(), READINGS);
        assert_eq!(readings[0], Reading::Stale);
        assert!(!readings[1..].contains(&Reading::Stale));
        s.completed = ago(1900);
        // Without a reader there is nothing to wait for.
        s.status = Status::Error;
        let last = s.take_readings();
        assert!(matches!(last[..], [Reading::Taken { muted: None, .. }]));
        for _ in 0..100 {
            s.update(Instant::now(), 1, Status::NoPanel, vec![]);
        }
        assert_eq!(s.readings.len(), READINGS);
    }

    #[test]
    fn expires_when_unchanged_or_provider_stops() {
        let (tx, _) = mpsc::channel();
        let watcher = Watcher {
            data: Arc::new(Mutex::new(Snapshot::new())),
            _stop: tx,
        };
        assert_eq!(watcher.diagnostics()["status"], "starting");
        let rows: Vec<_> = (0..8)
            .map(|i| Entry {
                name: format!("Jan {i}"),
                time: "12:01".into(),
                text: "Hej".into(),
            })
            .collect();
        watcher
            .data
            .lock()
            .unwrap()
            .update(Instant::now(), 2, Status::Active, rows.clone());
        assert_eq!(watcher.snapshot(), rows);
        let active = watcher.diagnostics();
        assert_eq!(active["status"], "active");
        assert_eq!(active["windows"], 2);
        assert_eq!(active["rows"], serde_json::json!(&rows[2..]));
        watcher.data.lock().unwrap().changed -= Duration::from_secs(16);
        watcher
            .data
            .lock()
            .unwrap()
            .update(Instant::now(), 2, Status::Active, rows);
        assert!(watcher.snapshot().is_empty());
        let stale = watcher.diagnostics();
        assert_eq!(stale["status"], "stale");
        assert!(stale["age_ms"].as_u64().unwrap() >= 16_000);
        assert_eq!(stale["rows"], active["rows"]);
        watcher.data.lock().unwrap().changed = Instant::now();
        watcher.data.lock().unwrap().read -= Duration::from_secs(4);
        assert!(watcher.snapshot().is_empty());
        assert!(watcher.diagnostics()["read_ms"].as_u64().unwrap() >= 4_000);
        watcher
            .data
            .lock()
            .unwrap()
            .update(Instant::now(), 1, Status::NoPanel, vec![]);
        assert_eq!(watcher.diagnostics()["status"], "no_panel");
        assert_eq!(watcher.diagnostics()["rows"], serde_json::json!([]));
    }

    #[test]
    fn reports_missing_windows_provider_errors_and_ambiguous_calls() {
        let call = || Ok((Status::Active, parse(&lines(&["Jan", "12:01", "Hej"]))));
        let error = || {
            Err(windows::core::Error::from(
                windows::Win32::Foundation::E_FAIL,
            ))
        };
        assert_eq!(select_panel(std::iter::empty()).0, Status::NoWindow);
        assert_eq!(select_panel([error()].into_iter()).0, Status::Error);
        assert_eq!(
            select_panel([error(), call()].into_iter()).0,
            Status::Active
        );
        assert_eq!(
            select_panel([call(), call()].into_iter()),
            (Status::Ambiguous, vec![])
        );
    }

    // An isolated Win32 fixture with its own message pump. Only its HWND is
    // passed to UIA, bypassing process discovery and any actual Teams windows.
    #[test]
    fn native_panel_and_chat() -> Result<()> {
        let (tx, rx) = mpsc::channel();
        let fixture = thread::spawn(move || unsafe {
            let root = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("Minuta fixture"),
                WS_POPUP | WS_VISIBLE,
                10,
                10,
                440,
                240,
                None,
                None,
                None,
                None,
            )?;
            SetLayeredWindowAttributes(root, Default::default(), 1, LWA_ALPHA)?;
            let child = |parent, class, title, style, x, y, height| {
                CreateWindowExW(
                    Default::default(),
                    class,
                    title,
                    WS_CHILD | WS_VISIBLE | style,
                    x,
                    y,
                    190,
                    height,
                    Some(parent),
                    None,
                    None,
                    None,
                )
            };
            let leave = child(root, w!("BUTTON"), w!("Opuść"), WINDOW_STYLE(0), 0, 0, 24)?;
            let mic = child(
                root,
                w!("BUTTON"),
                w!("Unmute (Ctrl+Shift+M)"),
                WINDOW_STYLE(0),
                220,
                0,
                24,
            )?;
            for (x, title, name) in [
                (0, w!("Chat"), w!("Jan")),
                (220, w!("Transkrypcja"), w!("Ewa")),
            ] {
                let panel = child(
                    root,
                    w!("BUTTON"),
                    title,
                    WINDOW_STYLE(BS_GROUPBOX as u32),
                    x,
                    30,
                    190,
                )?;
                for (y, line) in [(20, name), (50, w!("13:02")), (80, w!("Cześć 👋"))] {
                    child(panel, w!("STATIC"), line, WINDOW_STYLE(0), 0, y, 24)?;
                }
            }
            tx.send((root.0 as usize, GetCurrentThreadId())).unwrap();
            let mut msg = MSG::default();
            let transcript = FindWindowExW(Some(root), None, w!("BUTTON"), w!("Transkrypcja"))?;
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                if msg.message == WM_APP {
                    match msg.wParam.0 {
                        1 => DestroyWindow(FindWindowExW(
                            Some(transcript),
                            None,
                            w!("STATIC"),
                            w!("13:02"),
                        )?)?,
                        2 => {
                            for line in [w!("Ewa"), w!("Cześć 👋")] {
                                DestroyWindow(FindWindowExW(
                                    Some(transcript),
                                    None,
                                    w!("STATIC"),
                                    line,
                                )?)?;
                            }
                        }
                        3 => {
                            SetWindowTextW(mic, w!("Wycisz (Ctrl+Shift+M)"))?;
                            DestroyWindow(transcript)?;
                        }
                        _ => DestroyWindow(leave)?,
                    }
                    tx.send((root.0 as usize, GetCurrentThreadId())).unwrap();
                }
                DispatchMessageW(&msg);
            }
            DestroyWindow(root)
        });
        let (handle, thread_id) = rx.recv().unwrap();
        let root = HWND(handle as _);
        let results = with_reader(|reader| {
            let mut samples = vec![];
            let mut states = vec![reader.read(root, &mut samples)?];
            for step in 1..=4 {
                unsafe {
                    PostThreadMessageW(thread_id, WM_APP, WPARAM(step), Default::default())?;
                }
                rx.recv_timeout(Duration::from_secs(3)).unwrap();
                states.push(reader.read(root, &mut samples)?);
            }
            Ok((states, samples))
        });
        unsafe {
            PostThreadMessageW(thread_id, WM_QUIT, Default::default(), Default::default())?;
        }
        fixture.join().unwrap()?;
        let (states, samples) = results?;
        assert_eq!(samples, [Some(true), Some(true), Some(true), Some(false)]);
        assert_eq!(
            states,
            vec![
                (Status::Active, parse(&lines(&["Ewa", "13:02", "Cześć 👋"]))),
                (Status::Unrecognized, vec![]),
                (Status::Empty, vec![]),
                (Status::NoPanel, vec![]),
                (Status::NoCall, vec![]),
            ]
        );
        Ok(())
    }
}
