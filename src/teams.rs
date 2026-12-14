//! Read the visible transcript in a Teams call. UIA interfaces live only in the worker's MTA.
use std::{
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub text: String,
    pub time: String,
}

struct Snapshot {
    read: Instant,
    changed: Instant,
    rows: Vec<Entry>,
}

pub struct Watcher {
    data: Arc<Mutex<Snapshot>>,
    // Dropping the last sender interrupts recv_timeout without joining a blocked provider.
    _stop: mpsc::Sender<()>,
}

impl Watcher {
    pub fn snapshot(&self) -> Vec<Entry> {
        let Ok(data) = self.data.lock() else {
            return vec![];
        };
        if data.read.elapsed() > Duration::from_secs(3)
            || data.changed.elapsed() > Duration::from_secs(15)
        {
            return vec![];
        }
        data.rows.clone()
    }
}

pub fn watch() -> Watcher {
    let (tx, rx) = mpsc::channel();
    let data = Arc::new(Mutex::new(Snapshot {
        read: Instant::now(),
        changed: Instant::now(),
        rows: vec![],
    }));
    let shared = data.clone();
    let _ = thread::Builder::new()
        .name("teams-uia".into())
        .spawn(move || {
            let _ = with_reader(|reader| {
                loop {
                    let read = Instant::now();
                    let rows = reader.poll();
                    if let Ok(mut state) = shared.lock() {
                        if state.rows != rows {
                            state.changed = read;
                            state.rows = rows;
                        }
                        state.read = read;
                    }
                    if rx.recv_timeout(Duration::from_millis(700))
                        != Err(mpsc::RecvTimeoutError::Timeout)
                    {
                        break;
                    }
                }
                Ok(())
            });
        });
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
                panel,
                lines,
                cache,
            })
        }
    }

    fn poll(&self) -> Vec<Entry> {
        let mut windows: Vec<HWND> = vec![];
        unsafe {
            if EnumWindows(
                Some(collect),
                LPARAM(std::ptr::addr_of_mut!(windows) as isize),
            )
            .is_err()
            {
                return vec![];
            }
        }
        let mut panels = windows
            .into_iter()
            .filter_map(|window| self.read(window).ok())
            .filter(|rows| !rows.is_empty());
        let rows = panels.next().unwrap_or_default();
        if panels.next().is_some() {
            vec![]
        } else {
            rows
        }
    }

    fn read(&self, window: HWND) -> Result<Vec<Entry>> {
        unsafe {
            let root = self.ui.ElementFromHandle(window)?;
            // A recap in the main Teams window can have the same title and rows.
            root.FindFirst(TreeScope_Descendants, &self.call)?;
            let matches = root.FindAll(TreeScope_Descendants, &self.panel)?;
            for i in 0..matches.Length()?.min(8) {
                let mut pane = matches.GetElement(i)?;
                if pane.CurrentIsOffscreen()?.as_bool() || !pane.CurrentIsEnabled()?.as_bool() {
                    continue;
                }
                // Some WebView2 builds expose only a heading. Restrict its search to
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
                            || pane.FindFirst(TreeScope_Descendants, &self.call).is_ok())
                    {
                        break;
                    }
                    let texts =
                        pane.FindAllBuildCache(TreeScope_Descendants, &self.lines, &self.cache)?;
                    let len = texts.Length()?;
                    let mut lines = vec![];
                    for j in (len - 96).max(0)..len {
                        let text = texts.GetElement(j)?;
                        let class = text.CachedClassName()?.to_string().to_ascii_lowercase();
                        let value = text.CachedName()?.to_string();
                        for line in value.lines().map(str::trim).filter(|s| !s.is_empty()) {
                            lines.push((
                                line.to_owned(),
                                class.contains("author") || class.contains("displayname"),
                            ));
                        }
                    }
                    let rows = parse(&lines);
                    if !rows.is_empty() {
                        return Ok(rows);
                    }
                }
            }
        }
        Ok(vec![])
    }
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

fn parse(lines: &[(String, bool)]) -> Vec<Entry> {
    let mut headers = vec![];
    for (i, (line, author)) in lines.iter().enumerate() {
        let mut words = line.split_whitespace();
        let mut last = words.next_back().unwrap_or_default();
        if last.eq_ignore_ascii_case("am") || last.eq_ignore_ascii_case("pm") {
            last = words.next_back().unwrap_or_default();
        }
        if timestamp(last) {
            let (name, time) = line.rsplit_once(last).unwrap();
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
            headers.push((
                start,
                i + 1,
                name,
                line[line.len() - time.len() - last.len()..].trim(),
            ));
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
    use windows::core::w;

    fn lines(values: &[&str]) -> Vec<(String, bool)> {
        values.iter().map(|s| (s.to_string(), false)).collect()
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
    fn expires_when_unchanged_or_provider_stops() {
        let (tx, _) = mpsc::channel();
        let watcher = Watcher {
            data: Arc::new(Mutex::new(Snapshot {
                rows: parse(&lines(&["Jan", "12:01", "Hej"])),
                read: Instant::now(),
                changed: Instant::now(),
            })),
            _stop: tx,
        };
        assert_eq!(watcher.snapshot().len(), 1);
        watcher.data.lock().unwrap().changed -= Duration::from_secs(16);
        assert!(watcher.snapshot().is_empty());
        watcher.data.lock().unwrap().changed = Instant::now();
        watcher.data.lock().unwrap().read -= Duration::from_secs(4);
        assert!(watcher.snapshot().is_empty());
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
            child(root, w!("BUTTON"), w!("Opuść"), WINDOW_STYLE(0), 0, 0, 24)?;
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
                for (y, line) in [(20, name), (50, w!("13:02")), (80, w!("Test"))] {
                    child(panel, w!("STATIC"), line, WINDOW_STYLE(0), 0, y, 24)?;
                }
            }
            tx.send((root.0 as usize, GetCurrentThreadId())).unwrap();
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                if msg.message == WM_APP {
                    let transcript =
                        FindWindowExW(Some(root), None, w!("BUTTON"), w!("Transkrypcja"))?;
                    DestroyWindow(transcript)?;
                    tx.send((root.0 as usize, GetCurrentThreadId())).unwrap();
                }
                DispatchMessageW(&msg);
            }
            DestroyWindow(root)
        });
        let (handle, thread_id) = rx.recv().unwrap();
        let root = HWND(handle as _);
        let rows = with_reader(|reader| {
            let open = reader.read(root)?;
            unsafe {
                PostThreadMessageW(thread_id, WM_APP, Default::default(), Default::default())?;
            }
            rx.recv_timeout(Duration::from_secs(3)).unwrap();
            Ok((open, reader.read(root)?))
        });
        unsafe {
            PostThreadMessageW(thread_id, WM_QUIT, Default::default(), Default::default())?;
        }
        fixture.join().unwrap()?;
        let (open, closed) = rows?;
        assert_eq!(open, parse(&lines(&["Ewa", "13:02", "Test"])));
        assert!(closed.is_empty());
        Ok(())
    }
}
