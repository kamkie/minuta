use crate::{audio::Packet, store::Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex, mpsc::Receiver},
    time::Duration,
};
use tokio::{
    net::TcpStream,
    sync::mpsc,
    time::{Instant, timeout},
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};

pub type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
pub type Feed = Arc<Mutex<Captions>>;
pub type Lanes = Vec<(usize, Option<Socket>)>;
const ENDPOINT: &str = "wss://api.openai.com/v1/realtime?intent=transcription";
const LABELS: [&str; 2] = ["Ja", "Rozmówcy"];

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;

#[derive(Clone, Deserialize)]
pub struct Settings {
    pub account: String,
    pub model: String,
    pub languages: Vec<String>,
    pub delay: String,
    pub keywords: Vec<String>,
    pub context: String,
}

pub fn key(account: &str) -> Result<String> {
    provider_key("openai", account)
}

pub fn provider_key(provider: &str, account: &str) -> Result<String> {
    let prefix = match provider {
        "gemini" => "GEMINI_API_KEY",
        "claude" => "ANTHROPIC_API_KEY",
        "openai" => "OPENAI_API_KEY",
        _ => return Err("Nieznany dostawca.".into()),
    };
    let suffix = match account {
        "personal" => "PERSONAL",
        "work" => "WORK",
        _ => return Err("Wybierz konto API.".into()),
    };
    let name = format!("{prefix}_{suffix}");
    if let Some(value) = crate::credentials::load(provider, account)? {
        return Ok(value);
    }
    let read = |n: &str| std::env::var(n).ok().filter(|v| !v.trim().is_empty());
    read(&name)
        .or_else(|| {
            if account == "personal" && provider != "openai" {
                read(prefix)
            } else {
                None
            }
        })
        .ok_or_else(|| format!("Brak zmiennej {name} w Windows."))
}

fn session(s: &Settings) -> Result<Value> {
    if !matches!(s.model.as_str(), "gpt-live-transcribe" | "gpt-transcribe") {
        return Err("Nieobsługiwany model mowy.".into());
    }
    if s.keywords
        .iter()
        .any(|k| k.contains(['<', '>', '\r', '\n']))
    {
        return Err("Usuń nawiasy ostre i znaki nowej linii ze słownika.".into());
    }
    let mut t = json!({"model":s.model});
    if s.model == "gpt-live-transcribe" {
        t["delay"] = json!(s.delay)
    }
    if !s.languages.is_empty() {
        t["languages"] = json!(s.languages)
    }
    if !s.keywords.is_empty() {
        t["keywords"] = json!(s.keywords)
    }
    if !s.context.trim().is_empty() {
        t["prompt"] = json!(s.context)
    }
    Ok(
        json!({"type":"session.update","session":{"type":"transcription","audio":{"input":{
            "format":{"type":"audio/pcm","rate":24000},"transcription":t,"turn_detection":null
        }}}}),
    )
}

fn code(event: &Value) -> String {
    let code = event["error"]["code"].as_str().unwrap_or("session_error");
    format!(
        "OpenAI Realtime • {}",
        code.chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
            .take(60)
            .collect::<String>()
    )
}
async fn send(ws: &mut Socket, v: Value) -> Result<()> {
    timeout(
        Duration::from_secs(5),
        ws.send(Message::Text(v.to_string().into())),
    )
    .await
    .map_err(|_| "Przekroczono czas wysyłania audio.")?
    .map_err(|_| "Utracono połączenie z OpenAI.".into())
}
async fn connect(s: &Settings) -> Result<Socket> {
    if s.model.starts_with("gemini-") {
        return crate::gemini::connect(s).await;
    }
    let config = session(s)?;
    let mut req = ENDPOINT
        .into_client_request()
        .map_err(|_| "Błąd adresu API.")?;
    let mut auth = format!("Bearer {}", key(&s.account)?.trim())
        .parse::<tokio_tungstenite::tungstenite::http::HeaderValue>()
        .map_err(|_| "Błędny format klucza OpenAI.")?;
    auth.set_sensitive(true);
    req.headers_mut().insert("Authorization", auth);
    let handshake = async {
        let (mut ws, _) = connect_async(req).await.map_err(|e| match e {
            tokio_tungstenite::tungstenite::Error::Http(r) => {
                format!("OpenAI Realtime • HTTP {}", r.status())
            }
            _ => "Nie udało się połączyć z OpenAI Realtime.".into(),
        })?;
        send(&mut ws, config).await?;
        while let Some(Ok(msg)) = ws.next().await {
            if let Message::Text(t) = msg {
                let v: Value = serde_json::from_str(&t).map_err(|_| "Błędna odpowiedź OpenAI.")?;
                match v["type"].as_str() {
                    Some("session.updated" | "transcription_session.updated") => return Ok(ws),
                    Some("error") => return Err(code(&v)),
                    _ => {}
                }
            }
        }
        Err("OpenAI zamknęło sesję.".into())
    };
    timeout(Duration::from_secs(15), handshake)
        .await
        .map_err(|_| "OpenAI nie odpowiada.")?
}

pub async fn open(s: &Settings, mic: bool, system: bool) -> Result<Lanes> {
    if s.model == "whisper" {
        crate::whisper::check()?;
        return Ok([mic, system]
            .into_iter()
            .enumerate()
            .filter_map(|(i, active)| active.then_some((i, None)))
            .collect());
    }
    let lane = |enabled| async move {
        if enabled {
            connect(s).await.map(Some)
        } else {
            Ok(None)
        }
    };
    let (a, b) = tokio::try_join!(lane(mic), lane(system))?;
    Ok([a, b]
        .into_iter()
        .enumerate()
        .filter_map(|(i, w)| w.map(|w| (i, Some(w))))
        .collect())
}

#[derive(Default)]
pub struct Captions {
    prefix: String,
    offset_ms: u64,
    pub sent_ms: [u64; 2],
    lines: BTreeMap<(u64, usize), String>,
    speakers: BTreeMap<u64, String>,
    pub panel: Vec<crate::teams::Entry>,
    pub discovery: crate::discovery::Discovery,
    partial: HashMap<(usize, String), String>,
    pub revision: u64,
    pub error: Option<String>,
}
impl Captions {
    // Keep previously edited captions verbatim. Recognition and Teams timestamps
    // are relative to the current segment, including after a reconnect.
    pub fn resume(prefix: String, offset_ms: u64) -> Feed {
        Arc::new(Mutex::new(Self {
            prefix,
            offset_ms,
            ..Self::default()
        }))
    }

    #[cfg(test)]
    fn insert(&mut self, ms: u64, src: usize, line: &str) {
        self.insert_language(ms, src, line, None)
    }
    fn insert_language(&mut self, ms: u64, src: usize, line: &str, language: Option<&str>) {
        if line.is_empty() {
            return;
        }
        if src == 1
            && let Some(name) = crate::speakers::by_text(&self.panel, line)
        {
            self.speakers.insert(ms, name.to_owned());
        }
        self.discovery.observe_with_language(line, language);
        self.lines.insert((ms, src), line.to_owned());
        self.revision += 1;
    }
    fn panel_update(&mut self, rows: Vec<crate::teams::Entry>, now_ms: u64) -> bool {
        if rows == self.panel {
            return false;
        }
        self.panel = rows;
        if self.panel.is_empty() {
            return false;
        }
        let mut changed = false;
        for (&(ms, src), text) in self.lines.range((now_ms.saturating_sub(18000), 0)..) {
            if src == 1
                && !self.speakers.contains_key(&ms)
                && let Some(name) = crate::speakers::by_text(&self.panel, text)
            {
                self.speakers.insert(ms, name.to_string());
                changed = true;
            }
        }
        if changed {
            self.revision += 1;
        }
        changed
    }
    pub fn transcript(&self) -> String {
        let current = self
            .lines
            .iter()
            .map(|(&(ms, src), line)| {
                let stamp = self.offset_ms.saturating_add(ms);
                format!(
                    "[{:02}:{:02}] {} · {}",
                    stamp / 60000,
                    stamp / 1000 % 60,
                    if src == 1 {
                        self.speakers
                            .get(&ms)
                            .map(String::as_str)
                            .unwrap_or(LABELS[src])
                    } else {
                        LABELS[src]
                    },
                    line
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        if self.prefix.is_empty() {
            return current;
        }
        let mut text = self.prefix.clone();
        if !current.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&current);
        text
    }
    pub fn preview(&self) -> String {
        self.partial
            .iter()
            .map(|((src, _), line)| {
                let name = if *src == 1 {
                    crate::speakers::by_text(&self.panel, line).unwrap_or(LABELS[*src])
                } else {
                    LABELS[*src]
                };
                format!("{} · {}", name, line.trim())
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub fn partial(feed: &Feed, source: usize, text: &str) {
    let mut c = feed.lock().unwrap();
    c.partial.insert((source, String::new()), text.to_owned());
}

pub fn complete(
    feed: &Feed,
    dir: &std::path::Path,
    source: usize,
    ms: u64,
    text: &str,
) -> Result<()> {
    complete_with_language(feed, dir, source, ms, text, None)
}

pub fn complete_with_language(
    feed: &Feed,
    dir: &std::path::Path,
    source: usize,
    ms: u64,
    text: &str,
    language: Option<&str>,
) -> Result<()> {
    let mut c = feed.lock().unwrap();
    c.partial.remove(&(source, String::new()));
    c.insert_language(ms, source, text.trim(), language);
    crate::store::replace(&dir.join("transcript.txt"), c.transcript())
}

#[derive(Default)]
struct Turns {
    commits: VecDeque<u64>,
    items: HashMap<String, u64>,
}
impl Turns {
    fn pending(&self) -> bool {
        !self.items.is_empty() || !self.commits.is_empty()
    }
    fn event(&mut self, src: usize, v: &Value, c: &mut Captions) -> Result<bool> {
        let id = v["item_id"].as_str().unwrap_or_default().to_string();
        let k = (src, id.clone());
        match v["type"].as_str() {
            Some("input_audio_buffer.committed") => {
                if let Some(ms) = self.commits.pop_front() {
                    self.items.insert(id, ms);
                }
            }
            Some("conversation.item.input_audio_transcription.delta") => {
                c.partial
                    .entry(k)
                    .or_default()
                    .push_str(v["delta"].as_str().unwrap_or_default());
            }
            Some("conversation.item.input_audio_transcription.completed") => {
                c.partial.remove(&k);
                let text = v["transcript"].as_str().unwrap_or_default().trim();
                if let Some(ms) = self.items.remove(&id)
                    && !text.is_empty()
                {
                    c.insert_language(ms, src, text, v["languages"][0]["code"].as_str());
                    return Ok(true);
                }
            }
            Some("error" | "conversation.item.input_audio_transcription.failed") => {
                return Err(code(v));
            }
            _ => {}
        }
        Ok(false)
    }
}

// 50 ms frames. Keep 250 ms before speech and finish a turn after 600 ms of silence.
#[derive(Default)]
struct Gate {
    pre: VecDeque<Packet>,
    start: Option<u64>,
    silent: usize,
    frames: usize,
}
impl Gate {
    fn push(&mut self, p: Packet) -> Option<(Value, u64)> {
        let energy =
            p.pcm.iter().map(|&s| (s as f64).powi(2)).sum::<f64>() / p.pcm.len().max(1) as f64;
        let speech = energy > 115.0 * 115.0;
        self.pre.push_back(p);
        if self.start.is_none() {
            if !speech {
                if self.pre.len() > 5 {
                    self.pre.pop_front();
                }
                return None;
            }
            self.start = self.pre.front().map(|p| p.ms);
        }
        self.silent = if speech { 0 } else { self.silent + 1 };
        self.frames += self.pre.len();
        let bytes: Vec<_> = self
            .pre
            .drain(..)
            .flat_map(|p| p.pcm.into_iter().flat_map(i16::to_le_bytes))
            .collect();
        let ms = bytes.len() as u64 / 48; // PCM16, 24 kHz
        Some((
            json!({"type":"input_audio_buffer.append","audio":STANDARD.encode(bytes)}),
            ms,
        ))
    }
    fn due(&self) -> bool {
        self.silent >= 12 || self.frames >= 240
    }
    async fn commit(
        &mut self,
        ws: &mut Socket,
        turns: &mut Turns,
        feed: &Feed,
        source: usize,
    ) -> Result<()> {
        if let Some(start) = self.start.take() {
            if self.frames < 3 {
                send(ws,json!({"type":"input_audio_buffer.append","audio":STANDARD.encode(vec![0u8;7200])})).await?;
                feed.lock().unwrap().sent_ms[source] += 150;
            }
            turns.commits.push_back(start);
            send(ws, json!({"type":"input_audio_buffer.commit"})).await?;
        }
        *self = Self::default();
        Ok(())
    }
}

async fn stream(
    mut ws: Socket,
    source: usize,
    rx: &mut mpsc::Receiver<Packet>,
    feed: &Feed,
    dir: &std::path::Path,
    mut settings: tokio::sync::watch::Receiver<Settings>,
) -> Result<()> {
    let mut turns = Turns::default();
    let mut gate = Gate::default();
    let mut closing = false;
    let mut last = Instant::now();
    let period = Duration::from_secs(20);
    let mut heartbeat = tokio::time::interval_at(last + period, period);
    let mut last_response = last;
    let mut listening = true;
    let mut updating = false;
    loop {
        if closing && !turns.pending() {
            return Ok(());
        }
        tokio::select! {
            changed=settings.changed(),if listening && !closing && !updating && gate.start.is_none()=>{
                if changed.is_err(){listening=false;continue}
                let next=settings.borrow_and_update().clone();
                let mut event=session(&next)?;
                let input=&mut event["session"]["audio"]["input"]["transcription"];
                input["languages"]=json!(next.languages);
                input["keywords"]=json!(next.keywords);
                send(&mut ws,event).await?;
                updating=true;
            }
            packet=rx.recv(),if !closing=>{
                if let Some(p)=packet{
                    last=Instant::now();
                    if let Some((event,ms))=gate.push(p){
                        send(&mut ws,event).await?;
                        feed.lock().unwrap().sent_ms[source]+=ms;
                    }
                    if gate.due(){gate.commit(&mut ws,&mut turns,feed,source).await?;}
                }else{
                    gate.commit(&mut ws,&mut turns,feed,source).await?;
                    closing=true;
                }
            }
            _=tokio::time::sleep_until(last+Duration::from_millis(650)),if gate.start.is_some()=>{
                gate.commit(&mut ws,&mut turns,feed,source).await?;
            }
            _=heartbeat.tick()=>{
                if last_response.elapsed()>Duration::from_secs(50)
                    || !matches!(timeout(Duration::from_secs(5),ws.send(Message::Ping(Default::default()))).await,Ok(Ok(()))){
                    return Err("Utracono połączenie z OpenAI.".into())
                }
            }
            msg=ws.next()=>{
                last_response=Instant::now();
                match msg{
                    Some(Ok(Message::Text(text)))=>{
                        let v:Value=serde_json::from_str(&text).map_err(|_|"Uszkodzony komunikat Realtime.")?;
                        let mut c=feed.lock().unwrap();
                        if updating && v["type"]=="error"{
                            updating=false;
                            c.error=Some(format!("Nie zastosowano zmian języka lub słownika. {}",code(&v)));
                            continue
                        }
                        if v["type"]=="session.updated" || v["type"]=="transcription_session.updated"{updating=false;}
                        if turns.event(source,&v,&mut c)?{
                            crate::store::replace(&dir.join("transcript.txt"),c.transcript())?;
                        }
                    }
                    Some(Ok(Message::Close(_)))|Some(Err(_))|None=>return Err("Rozłączono sesję transkrypcji.".into()),
                    _=>{}
                }
            }
        }
    }
}

pub async fn run(
    mut additions: mpsc::UnboundedReceiver<Lanes>,
    rx: Receiver<Packet>,
    feed: Feed,
    dir: PathBuf,
    settings: tokio::sync::watch::Receiver<Settings>,
    teams: bool,
) {
    let reader = teams.then(crate::teams::watch);
    let mut checked = Instant::now();
    let mut stamp = 0;
    let offline = settings.borrow().model == "whisper";
    let mut senders = [None, None];
    let mut jobs = tokio::task::JoinSet::new();
    'receive: loop {
        while let Ok(lanes) = additions.try_recv() {
            for (i, socket) in lanes {
                // Allow a live session to drain and reconnect without dropping queued audio.
                let (tx, mut packets) =
                    mpsc::channel(if settings.borrow().model.starts_with("gemini-") {
                        600
                    } else {
                        240
                    });
                senders[i] = Some(tx);
                let (f, dir, mut s) = (feed.clone(), dir.clone(), settings.clone());
                jobs.spawn(async move {
                    let Some(mut ws) = socket else {
                        if let Err(e) = crate::whisper::stream(i, &mut packets, &f, &dir, s).await {
                            f.lock().unwrap().error = Some(e);
                        }
                        return;
                    };
                    let gemini = s.borrow().model.starts_with("gemini-");
                    loop {
                        let result = if gemini {
                            crate::gemini::stream(ws, i, &mut packets, &f, &dir, s.clone()).await
                        } else {
                            stream(ws, i, &mut packets, &f, &dir, s.clone()).await
                        };
                        let Err(e) = result else { break };
                        let retry = e.starts_with("Rozłączono") || e.starts_with("Utracono");
                        {
                            let mut c = f.lock().unwrap();
                            c.partial.retain(|(source, _), _| *source != i);
                            c.error = Some(format!("{} • {e}", LABELS[i]));
                        }
                        if !retry || packets.is_closed() {
                            break;
                        }
                        let latest = s.borrow_and_update().clone();
                        match connect(&latest).await {
                            Ok(next) => {
                                ws = next;
                                f.lock().unwrap().error =
                                    Some("Połączono ponownie. W zapisie może być przerwa.".into());
                            }
                            Err(e) => {
                                f.lock().unwrap().error = Some(e);
                                break;
                            }
                        }
                    }
                });
            }
        }
        if let Some(reader) = &reader
            && checked.elapsed() >= Duration::from_millis(300)
        {
            checked = Instant::now();
            let rows = reader.snapshot();
            let mut c = feed.lock().unwrap();
            if c.panel_update(rows, stamp)
                && let Err(e) = crate::store::replace(&dir.join("transcript.txt"), c.transcript())
            {
                c.error = Some(e);
            }
        }
        loop {
            match rx.try_recv() {
                Ok(p) => {
                    stamp = p.ms;
                    if let Some(tx) = &senders[p.source]
                        && let Err(mpsc::error::TrySendError::Full(_)) = tx.try_send(p)
                    {
                        feed.lock().unwrap().error =
                            Some("Sieć nie nadąża. W transkrypcji może być luka.".into());
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => break 'receive,
            }
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    drop(senders);
    if timeout(Duration::from_secs(if offline { 60 } else { 15 }), async {
        while let Some(result) = jobs.join_next().await {
            if result.is_err() {
                feed.lock().unwrap().error = Some("Przerwano transkrypcję.".into());
            }
        }
    })
    .await
    .is_err()
    {
        feed.lock().unwrap().error = Some("Nie otrzymano końcówki transkrypcji.".into());
    }
}
