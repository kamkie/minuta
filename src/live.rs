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

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
pub type Feed = Arc<Mutex<Captions>>;
pub type Lanes = Vec<(usize, Socket)>;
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
    let name = match account {
        "personal" => "OPENAI_API_KEY_PERSONAL",
        "work" => "OPENAI_API_KEY_WORK",
        _ => return Err("Wybierz konto OpenAI.".into()),
    };
    std::env::var(name)
        .ok()
        .filter(|v| !v.trim().is_empty())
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
        .filter_map(|(i, w)| w.map(|w| (i, w)))
        .collect())
}

#[derive(Default)]
pub struct Captions {
    lines: BTreeMap<(u64, usize), String>,
    partial: HashMap<(usize, String), String>,
    pub revision: u64,
    pub error: Option<String>,
}
impl Captions {
    pub fn transcript(&self) -> String {
        self.lines
            .iter()
            .map(|(&(ms, src), line)| {
                format!(
                    "[{:02}:{:02}] {} · {}",
                    ms / 60000,
                    ms / 1000 % 60,
                    LABELS[src],
                    line
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
    pub fn preview(&self) -> String {
        self.partial
            .iter()
            .map(|((src, _), line)| format!("{} · {}", LABELS[*src], line.trim()))
            .collect::<Vec<_>>()
            .join("\n")
    }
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
                    c.lines.insert((ms, src), text.to_string());
                    c.revision += 1;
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
    fn push(&mut self, p: Packet) -> Vec<Value> {
        let energy =
            p.pcm.iter().map(|&s| (s as f64).powi(2)).sum::<f64>() / p.pcm.len().max(1) as f64;
        let speech = energy > 115.0 * 115.0;
        self.pre.push_back(p);
        if self.start.is_none() {
            if !speech {
                if self.pre.len() > 5 {
                    self.pre.pop_front();
                }
                return vec![];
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
        vec![json!({"type":"input_audio_buffer.append","audio":STANDARD.encode(bytes)})]
    }
    fn due(&self) -> bool {
        self.silent >= 12 || self.frames >= 240
    }
    async fn commit(&mut self, ws: &mut Socket, turns: &mut Turns) -> Result<()> {
        if let Some(start) = self.start.take() {
            if self.frames < 3 {
                send(ws,json!({"type":"input_audio_buffer.append","audio":STANDARD.encode(vec![0u8;7200])})).await?;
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
) -> Result<()> {
    let mut turns = Turns::default();
    let mut gate = Gate::default();
    let mut closing = false;
    let mut last = Instant::now();
    let period = Duration::from_secs(20);
    let mut heartbeat = tokio::time::interval_at(last + period, period);
    let mut last_response = last;
    loop {
        if closing && !turns.pending() {
            return Ok(());
        }
        tokio::select! {
            packet=rx.recv(),if !closing=>{
                if let Some(p)=packet{
                    last=Instant::now();
                    for event in gate.push(p){send(&mut ws,event).await?;}
                    if gate.due(){gate.commit(&mut ws,&mut turns).await?;}
                }else{
                    gate.commit(&mut ws,&mut turns).await?;
                    closing=true;
                }
            }
            _=tokio::time::sleep_until(last+Duration::from_millis(650)),if gate.start.is_some()=>{
                gate.commit(&mut ws,&mut turns).await?;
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

pub async fn run(lanes: Lanes, rx: Receiver<Packet>, feed: Feed, dir: PathBuf, settings: Settings) {
    let mut senders = [None, None];
    let mut jobs = tokio::task::JoinSet::new();
    for (i, mut ws) in lanes {
        let (tx, mut packets) = mpsc::channel(240);
        senders[i] = Some(tx);
        let (f, dir, s) = (feed.clone(), dir.clone(), settings.clone());
        jobs.spawn(async move {
            while let Err(e) = stream(ws, i, &mut packets, &f, &dir).await {
                let retry = e.starts_with("Rozłączono") || e.starts_with("Utracono");
                {
                    let mut c = f.lock().unwrap();
                    c.partial.retain(|(source, _), _| *source != i);
                    c.error = Some(format!("{} • {e}", LABELS[i]));
                }
                if !retry || packets.is_closed() {
                    break;
                }
                match connect(&s).await {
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
    'receive: loop {
        loop {
            match rx.try_recv() {
                Ok(p) => {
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
    if timeout(Duration::from_secs(12), async {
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
