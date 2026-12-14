use super::*;
fn config() -> Settings {
    Settings {
        account: "test".into(),
        model: "gpt-live-transcribe".into(),
        languages: vec!["pl".into(), "en".into()],
        delay: "medium".into(),
        keywords: vec!["Argo CD".into()],
        context: "Sprint".into(),
    }
}

#[test]
fn language_hints_apply_to_same_session() {
    let mut s = config();
    let v = session(&s).unwrap();
    let t = &v["session"]["audio"]["input"]["transcription"];
    assert_eq!(t["languages"], json!(["pl", "en"]));
    assert_eq!(t["prompt"], "Sprint");
    assert_eq!(t["delay"], "medium");
    assert_eq!(t["keywords"][0], "Argo CD");
    s.model = "gpt-transcribe".into();
    assert!(
        session(&s).unwrap()["session"]["audio"]["input"]["transcription"]
            .get("delay")
            .is_none()
    );
    s.keywords.push("a\nb".into());
    assert!(session(&s).is_err());
    assert!(key("test").is_err());
}
#[test]
fn teams_panel_closing_keeps_old_names_and_restores_default_labels() {
    let mut c = Captions::default();
    c.insert(1000, 1, "We can ship on Friday");
    let row = crate::teams::Entry {
        name: "Ewa".into(),
        time: "0:05".into(),
        text: "We can ship on Friday.".into(),
    };
    assert!(c.panel_update(vec![row], 2000));
    c.partial.insert((1, "x".into()), "We can ship".into());
    assert_eq!(c.preview(), "Ewa · We can ship");
    c.insert(3000, 0, "We can ship on Friday");
    c.panel_update(vec![], 3200);
    c.insert(4000, 1, "We can ship on Friday");
    assert!(c.preview().starts_with("Rozmówcy"));
    let txt = c.transcript();
    assert!(
        txt.contains("[00:01] Ewa")
            && txt.contains("[00:03] Ja")
            && txt.contains("[00:04] Rozmówcy")
    );
}

#[test]
fn interleaved_speakers_and_reversed_results() {
    let mut c = Captions::default();
    let mut mic = Turns::default();
    mic.commits.extend([1000, 3500]);
    let mut remote = Turns::default();
    remote.commits.push_back(2000);
    for (i, t, id) in [(0, &mut mic, "a"), (1, &mut remote, "b")] {
        t.event(
            i,
            &json!({"type":"input_audio_buffer.committed","item_id":id}),
            &mut c,
        )
        .unwrap();
    }
    mic.event(
        0,
        &json!({"type":"input_audio_buffer.committed","item_id":"c"}),
        &mut c,
    )
    .unwrap();
    let done = |id: &str, text: &str| json!({"type":"conversation.item.input_audio_transcription.completed","item_id":id,"transcript":text});
    mic.event(0, &done("c", "Jutro."), &mut c).unwrap();
    remote.event(1, &done("b", "When?"), &mut c).unwrap();
    mic.event(0, &done("a", "Robimy deploy."), &mut c).unwrap();
    assert_eq!(
        c.transcript(),
        "[00:01] Ja · Robimy deploy.\n[00:02] Rozmówcy · When?\n[00:03] Ja · Jutro."
    );
    assert_eq!(c.revision, 3);
}

#[tokio::test]
async fn local_socket_partial_before_stop_and_final_after_stop() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (ack, ready) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        let update = ws.next().await.unwrap().unwrap();
        let msg: Value = serde_json::from_slice(&update.into_data()).unwrap();
        assert_eq!(msg["type"], "session.update");
        let t = &msg["session"]["audio"]["input"]["transcription"];
        assert_eq!(t["languages"], json!(["pl", "en", "de"]));
        assert_eq!(t["keywords"], json!(["Argo CD", "GitOps"]));
        ws.send(Message::Text(
            json!({"type":"session.updated"}).to_string().into(),
        ))
        .await
        .unwrap();
        ack.send(()).unwrap();
        let mut started = false;
        while let Some(Ok(Message::Text(t))) = ws.next().await {
            let v: Value = serde_json::from_str(&t).unwrap();
            if v["type"] == "input_audio_buffer.append" && !started {
                let bytes = STANDARD.decode(v["audio"].as_str().unwrap()).unwrap();
                assert_eq!(bytes.len(), 2400);
                assert_eq!(&bytes[..2], &500i16.to_le_bytes());
                let d = json!({"type":"conversation.item.input_audio_transcription.delta","item_id":"x","delta":"Mamy"});
                ws.send(Message::Text(d.to_string().into())).await.unwrap();
                started = true;
            }
            if v["type"] == "input_audio_buffer.commit" {
                assert!(started);
                for e in [
                    json!({"type":"input_audio_buffer.committed","item_id":"x"}),
                    json!({"type":"conversation.item.input_audio_transcription.completed","item_id":"x","transcript":"Mamy green light."}),
                ] {
                    ws.send(Message::Text(e.to_string().into())).await.unwrap();
                }
                break;
            }
        }
    });
    let (ws, _) = connect_async(format!("ws://{addr}")).await.unwrap();
    let feed = Feed::default();
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("_scratch")
        .join(format!("live-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (tx, rx) = mpsc::channel(10);
    let cloned = feed.clone();
    let path = dir.clone();
    let worker = tokio::spawn(async move {
        let mut rx = rx;
        let (tx, settings) = tokio::sync::watch::channel(config());
        tx.send_modify(|s| {
            s.languages.push("de".into());
            s.keywords.push("GitOps".into());
        });
        stream(ws, 1, &mut rx, &cloned, &path, settings).await
    });
    timeout(Duration::from_secs(3), ready)
        .await
        .unwrap()
        .unwrap();
    tx.send(Packet {
        ms: 4000,
        source: 1,
        pcm: vec![500; 1200],
    })
    .await
    .unwrap();
    timeout(Duration::from_secs(2), async {
        while feed.lock().unwrap().preview() != "Rozmówcy · Mamy" {
            tokio::time::sleep(Duration::from_millis(5)).await
        }
    })
    .await
    .unwrap();
    drop(tx);
    timeout(Duration::from_secs(3), worker)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    server.await.unwrap();
    assert_eq!(feed.lock().unwrap().sent_ms, [0, 200]); // 50 ms audio + 150 ms padding
    assert_eq!(
        std::fs::read_to_string(dir.join("transcript.txt")).unwrap(),
        "[00:04] Rozmówcy · Mamy green light."
    );
    assert!(feed.lock().unwrap().preview().is_empty());
    let m = crate::store::Meeting {
        id: "20261214120000999".into(),
        title: "Plan".into(),
        language: "pl, en".into(),
        manual: "Notatka".into(),
        duration: 4900,
    };
    crate::store::save(&dir, &m).unwrap();
    let mut bill = crate::costs::Report::new("gpt-live-transcribe");
    bill.audio(feed.lock().unwrap().sent_ms);
    bill.add(
        "summary",
        "gpt-6-luna",
        crate::pricing::price(
            "gpt-6-luna",
            &json!({"usage":{"input_tokens":1000,"output_tokens":100}}),
        ),
    );
    bill.save(&dir).unwrap();
    assert_eq!(crate::costs::Report::load(&dir).unwrap().audio_ms, [0, 200]);
    crate::store::replace(&dir.join("summary.md"), "## Decyzje\nStart").unwrap();
    crate::store::export(&dir).unwrap();
    let file = std::fs::read_to_string(dir.join("Minuta.md")).unwrap();
    assert!(file.contains("Razem — 0.000207 USD"));
    assert!(
        file.contains("Notatka") && file.contains("green light") && file.contains("## Decyzje")
    );
}
