use super::*;
use crate::audio::{Packet, SPEC};

const FILE: &str = "audio.wav";
const BUDGET: Duration = Duration::from_secs(5);

fn settings() -> Settings {
    serde_json::from_value(serde_json::json!({
        "account":"","model":cohere::ID,"languages":["pl","en"],"delay":"medium",
        "keywords":[],"context":"","voices":true,"adaptive":true
    }))
    .unwrap()
}

fn wav(dir: &Path, samples: impl Iterator<Item = i16>) {
    let mut wav = hound::WavWriter::create(dir.join(FILE), SPEC).unwrap();
    for sample in samples {
        wav.write_sample(-111i16).unwrap();
        wav.write_sample(sample).unwrap();
    }
    wav.finalize().unwrap();
}

fn save(dir: &Path, c: &Captions) -> Archive {
    store::save(
        dir,
        &store::Meeting {
            id: "20260101000000000".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let archive = capture(dir, c, FILE, &settings()).unwrap();
    store::export(dir).unwrap();
    archive
}

fn fixture(dir: &Path, count: u64) -> (Captions, Archive) {
    with_voices(dir, count, vec![(0, count * 5000, 1)])
}

fn with_voices(dir: &Path, count: u64, spans: Vec<(u64, u64, usize)>) -> (Captions, Archive) {
    let feed = Captions::resume(String::new(), 60_000);
    {
        let mut c = feed.lock().unwrap();
        c.audio_file = FILE.into();
        c.voices.separate = true;
        c.voices.status = Some("ready");
        c.voices.extend(count * 5000, spans).unwrap();
    }
    for i in 0..count {
        live::local_final(
            &feed,
            dir,
            1,
            i * 5000..(i + 1) * 5000,
            ["Tak.", "Call the driver.", "Jutro.", "OK."][i as usize % 4],
            true,
            vec![],
        );
    }
    let c = std::mem::take(&mut *feed.lock().unwrap());
    let archive = save(dir, &c);
    (c, archive)
}

fn words() -> Vec<cohere::Word> {
    ["Nowa", "wersja.", "Gotowe.", "Yes!"]
        .into_iter()
        .enumerate()
        .map(|(i, w)| (w.into(), i as u64 * 5000, (i + 1) as u64 * 5000))
        .collect()
}

#[test]
fn opt_in_requires_local_cohere_and_nemotron() {
    let mut s = settings();
    for flag in [None, Some("0"), Some("true")] {
        assert!(!enabled(&s, flag));
    }
    assert!(enabled(&s, Some("1")));
    s.private_meeting = true;
    assert!(!enabled(&s, Some("1")));
    s.private_meeting = false;
    s.voices = false;
    assert!(!enabled(&s, Some("1")));
    s.voices = true;
    s.model = "whisper".into();
    assert!(!enabled(&s, Some("1")));
}

#[test]
fn bounded_windows_stop_at_edits_gaps_exclusions_and_other_sources() {
    let dir = tempfile::tempdir().unwrap();
    let (mut c, archive) = fixture(dir.path(), 26);
    assert_eq!(windows(&archive, &c), [0..6, 6..12, 12..18, 18..24]);
    for case in 0..8 {
        let mut a = archive.clone();
        let t = &mut a.sheet.turns[4];
        match case {
            0 => t.layer.as_mut().unwrap().manual_edit = Some("Changed".into()),
            1 => t.layer.as_mut().unwrap().speaker_locked = true,
            2 => t.private_audio = true,
            3 => t.source = 0,
            4 => t.start += 50,
            5 => t.filtered = Some("excluded".into()),
            6 => t.live_checked = true,
            _ => t.manual = true,
        }
        assert_eq!(windows(&a, &c)[..2], [0..4, 5..11]);
    }
    c.voices.deferred = true;
    assert!(windows(&archive, &c).is_empty());
}

#[test]
fn exclusive_midpoints_in_one_gap_including_both_edges() {
    let w = vec![("A".into(), 1200, 1600), ("B".into(), 2800, 3200)];
    for at in [0, 20, 40] {
        let mut frames = vec![0; 56];
        frames[at..at + 12].fill(1);
        frames[at + 12] = -1;
        assert!(!uncovered(&w, &frames, 10, 4400));
        frames[at + 13] = 2;
        assert!(uncovered(&w, &frames, 10, 4400));
    }
    let mut frames = vec![0; 56];
    frames[..8].fill(1);
    frames[20..28].fill(2);
    assert!(!uncovered(&w, &frames, 10, 4400));
}

#[test]
fn sentence_and_speaker_boundaries_keep_absolute_word_times() {
    let dir = tempfile::tempdir().unwrap();
    let (mut c, mut a) = fixture(dir.path(), 1);
    c.voices = voices::Timeline::resume("[00:00] Speaker 4 (?) · Earlier");
    let w = vec![
        ("Tak.".into(), 10, 300),
        ("Tak".into(), 420, 900),
        ("Yes!".into(), 1800, 2300),
    ];
    assert!(apply(
        &mut a.sheet.turns,
        &w,
        &[(10, 1), (420, 1), (1800, 2)],
        &c
    ));
    let t = &a.sheet.turns[0];
    let parts = t.layer.as_ref().unwrap().parts(&t.line);
    assert_eq!(
        parts.iter().map(|p| p.start).collect::<Vec<_>>(),
        [60010, 60420, 61800]
    );
    assert_eq!(speakers::number(&parts[1].speaker), Some(5));
    assert_eq!(speakers::number(&parts[2].speaker), Some(6));
}

#[tokio::test]
async fn overlap_and_short_replies_use_word_votes_not_the_dominant_speaker() {
    let mut votes = voices::TimedVotes::without_models().await;
    for (id, expected) in [(0, None), (2, Some(2))] {
        let dir = tempfile::tempdir().unwrap();
        let (c, mut a) = with_voices(
            dir.path(),
            4,
            vec![(0, 4960, 1), (7360, 7600, id), (10000, 20000, 1)],
        );
        assert_eq!(c.voices.number(0, 20000), Some(1));
        assert_eq!(c.voices.number(5000, 10000), None);
        let mut w = words();
        w[1] = ("Yes".into(), 7360, 7600);
        let frames = c.voices.frames(0, 20000);
        let turns = &mut a.sheet.turns;
        let labels = window_labels(&c, turns, &frames, &w, &mut votes)
            .await
            .unwrap();
        assert_eq!(labels[1].1, id as u8);
        assert!(apply(turns, &w, &labels, &c));
        assert_eq!(speakers::number(turns[1].speaker()), expected);
        assert!(
            turns
                .iter()
                .all(|t| t.layer.as_ref().unwrap().resegment.is_none())
        );
    }
}

#[tokio::test]
async fn timed_split_of_an_unsplit_mixed_turn_keeps_the_named_voice() {
    let dir = tempfile::tempdir().unwrap();
    let (mut c, mut a) = with_voices(
        dir.path(),
        4,
        vec![(0, 2000, 1), (2000, 4960, 2), (5040, 20000, 1)],
    );
    c.name_voice(dir.path(), 2, "Jan").unwrap();
    assert!(c.voices.mixed(0, 5000).is_some());
    assert_eq!(windows(&a, &c).first(), Some(&(0..4)));
    let mut w = words();
    w[0].2 = 2000;
    w.insert(1, ("Yes.".into(), 2000, 4960));
    let turns = &mut a.sheet.turns;
    let labels = window_labels(
        &c,
        turns,
        &c.voices.frames(0, 20000),
        &w,
        &mut voices::TimedVotes::without_models().await,
    )
    .await
    .unwrap();
    assert!(apply(turns, &w, &labels, &c));
    let row = turns[0].layer.as_ref().unwrap();
    assert_eq!(row.dialogue[1].speaker, "Jan");
    assert!(row.speaker_locked);
}

#[test]
fn interleaved_microphone_does_not_break_decode_or_join_the_sides() {
    let temp = tempfile::tempdir().unwrap();
    let (c, mut a) = fixture(temp.path(), 4);
    let mic = Turn {
        start: 64000,
        end: 64600,
        source: 0,
        line: "[01:04] Ja · Mhm.".into(),
        ..Default::default()
    };
    a.sheet.turns.insert(1, mic.clone());
    assert_eq!(windows(&a, &c).first(), Some(&(0..5)));
    assert!(apply(
        &mut a.sheet.turns,
        &words(),
        &[(0, 1), (5000, 1), (10000, 1), (15000, 1)],
        &c
    ));
    assert!(a.sheet.turns[1] == mic);
    assert_eq!(a.sheet.turns[0].text(), "Nowa");
    assert_eq!(a.sheet.turns[2].text(), "wersja.");
}

#[tokio::test]
async fn failures_and_a_dropped_english_turn_preserve_pass_one() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (c, a) = fixture(dir, 4);
    let old = store::document(dir).unwrap();
    assert!(
        reconcile(dir, &c, &a, BUDGET, |_| async { panic!("missing audio") })
            .await
            .is_err()
    );
    wav(dir, std::iter::repeat_n(42, 480000));
    assert!(
        reconcile(dir, &c, &a, BUDGET, |_| async { Err("worker".into()) })
            .await
            .is_err()
    );
    assert_eq!(
        reconcile(dir, &c, &a, Duration::from_millis(100), |_| {
            std::future::pending()
        })
        .await
        .unwrap(),
        "cohere_second_pass_timeout"
    );
    assert_eq!(
        reconcile(dir, &c, &a, BUDGET, |_| async {
            let mut w = words();
            w.remove(1);
            Ok(w)
        })
        .await
        .unwrap(),
        "cohere_second_pass_kept"
    );
    assert_eq!(
        reconcile(dir, &c, &a, BUDGET, |_| async {
            let mut w = words();
            w[0].2 = 5001;
            Ok(w)
        })
        .await
        .unwrap(),
        "cohere_second_pass_kept"
    );
    let doc = store::document(dir).unwrap();
    assert_eq!(doc.transcript, old.transcript);
    assert_eq!(doc.turns, old.turns);
    assert!(doc.transcript.contains("Call the driver."));
}

#[tokio::test]
async fn invalid_windows_are_local_and_timeout_keeps_completed_work() {
    for timeout in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let (c, a) = fixture(dir, 16);
        wav(dir, std::iter::repeat_n(42, 1_920_000));
        let mut calls = 0;
        let result = reconcile(dir, &c, &a, Duration::from_secs(2), |_| {
            calls += 1;
            let n = calls;
            async move {
                match n {
                    1 => Ok((0..6)
                        .map(|i| ("Changed.".into(), i * 5000, (i + 1) * 5000))
                        .collect()),
                    2 if timeout => std::future::pending().await,
                    2 => Ok(Vec::new()),
                    _ => Ok(words()),
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(result, "cohere_second_pass_applied");
        let doc = store::document(dir).unwrap();
        assert_eq!(doc.turns[0].visible(), "Changed.");
        assert_eq!(doc.turns[6..12], c.turns()[6..12]);
        assert_eq!(
            doc.turns[12].visible(),
            if timeout { "Tak." } else { "Nowa wersja." }
        );
    }
}

#[tokio::test]
async fn later_worker_failure_discards_the_earlier_staged_window() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (c, a) = fixture(dir, 10);
    wav(dir, std::iter::repeat_n(42, 1_200_000));
    let mut calls = 0;
    let result = reconcile(dir, &c, &a, BUDGET, |pcm| {
        calls += 1;
        async move {
            if pcm.len() == 30 * 24000 {
                Ok((0..6)
                    .map(|i| ("Changed.".into(), i * 5000, (i + 1) * 5000))
                    .collect())
            } else {
                Err("worker".into())
            }
        }
    })
    .await;
    assert!(result.is_err());
    assert_eq!(calls, 2);
    assert_eq!(store::document(dir).unwrap().turns, c.turns());
}

#[tokio::test]
async fn concurrent_edit_wins_even_if_the_text_did_not_change() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (c, a) = fixture(dir, 4);
    wav(dir, std::iter::repeat_n(42, 480000));
    let result = reconcile(dir, &c, &a, BUDGET, |_| async {
        let mut rows = c.turns();
        rows[0].speaker_locked = true;
        store::save_turns(dir, &rows)?;
        Ok(words())
    })
    .await
    .unwrap();
    assert_eq!(result, "cohere_second_pass_conflict");
    assert!(store::document(dir).unwrap().turns[0].speaker_locked);
}

#[tokio::test]
async fn automatic_speaker_finish_preserves_pass_one_undo_but_manual_edit_does_not() {
    for automatic in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let (c, a) = fixture(dir, 4);
        wav(dir, std::iter::repeat_n(42, 480000));
        reconcile(dir, &c, &a, BUDGET, |_| async { Ok(words()) })
            .await
            .unwrap();
        let text = store::document(dir).unwrap().transcript;
        let before = Archive::load(dir, &text, 80000, "pl").unwrap();
        let mut next = before.clone();
        let t = &mut next.sheet.turns[2];
        t.line = t.format_line("Ada", t.text());
        if automatic {
            next.finish_speakers(dir, &before, &text).unwrap();
        } else {
            next.commit(dir, &before, &text).unwrap();
        }
        let mut saved = Archive::load(dir, &next.sheet.render(), 80000, "pl").unwrap();
        saved.edit(Action::Undo).unwrap();
        assert_eq!(
            saved.sheet.render(),
            if automatic { c.transcript() } else { text }
        );
    }
}

#[tokio::test]
async fn saved_pass_feeds_notes_preserving_original_ids_ranges_and_undo() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (c, a) = fixture(dir, 4);
    wav(dir, std::iter::repeat_n(42, 480000));
    let result = reconcile(dir, &c, &a, BUDGET, |pcm| async move {
        assert_eq!(pcm, vec![42; 480000]);
        Ok(words())
    })
    .await
    .unwrap();
    assert_eq!(result, "cohere_second_pass_applied");
    let doc = store::document(dir).unwrap();
    assert_eq!(doc.turns[0].visible(), "Nowa wersja.");
    assert_eq!(doc.turns[0].evidence_text(), "Nowa wersja.");
    assert_eq!(doc.turns[2].evidence_text(), "Gotowe.");
    assert!(doc.turns[1].hidden());
    assert_eq!(doc.turns[1].raw_text, "Call the driver.");
    assert_eq!(doc.turns[0].timed_parts(&doc.turns).len(), 2);
    for (old, new) in c.turns().iter().zip(&doc.turns) {
        assert_eq!((new.turn_id, new.span), (old.turn_id, old.span));
    }
    assert_eq!(
        Archive::replay_before_repairs(dir).sheet.render(),
        c.transcript()
    );
    let md = fs::read_to_string(dir.join("Minuta.md")).unwrap();
    assert!(md.contains("Nowa wersja.") && !md.contains("Call the driver."));
    let span = doc.turns[2].span.unwrap();
    let note = format!(
        "## TL;DR\nDone.\n{}\n### Work\nFinished.\n{}\n### Work\n- [{}] Speaker 1 · {}",
        store::NOTE_MARKER,
        store::DETAIL_MARKER,
        span.range(),
        doc.turns[2].visible()
    );
    fs::write(dir.join("summary.md"), note).unwrap();
    let saved = store::document(dir).unwrap();
    let (first, details) = store::note_parts(&saved.summary);
    assert_eq!(
        store::note_layers(first),
        ("## TL;DR\nDone.", "### Work\nFinished.")
    );
    assert_eq!(details, "### Work\n- [01:10–01:15] Speaker 1 · Gotowe.");
    let mut reopened = Archive::load(dir, &doc.transcript, 80000, "pl").unwrap();
    reopened.edit(Action::Undo).unwrap();
    assert_eq!(reopened.sheet.render(), c.transcript());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Installed Cohere + Nemotron and synthetic 24 kHz mono PCM16 clips in MINUTA_SECOND_PASS_FIXTURES"]
async fn offline_second_pass_replay() {
    let root = std::env::var_os("MINUTA_SECOND_PASS_FIXTURES").unwrap();
    let engine = cohere::Engine::start().await.unwrap();
    let mut applied = 0;
    for path in fs::read_dir(root)
        .unwrap()
        .map(|p| p.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "pcm"))
    {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let audio = fs::read(&path).unwrap();
        let samples: Vec<_> = audio
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect();
        wav(dir, samples.iter().copied());
        let feed = live::Feed::default();
        feed.lock().unwrap().audio_file = FILE.into();
        let s = settings();
        let (add, lanes) = tokio::sync::mpsc::unbounded_channel();
        add.send(live::open(&s, false, true, std::time::Instant::now()).unwrap())
            .unwrap();
        let (_settings, updates) = tokio::sync::watch::channel(s);
        let (tx, rx) = std::sync::mpsc::sync_channel(240);
        let live = tokio::spawn(live::run(
            lanes,
            rx.into(),
            feed.clone(),
            dir.to_owned(),
            updates,
            Default::default(),
            Some(engine.clone()),
        ));
        let began = tokio::time::Instant::now();
        for (i, frame) in samples.as_chunks::<1200>().0.iter().enumerate() {
            tokio::time::sleep_until(began + Duration::from_millis(i as u64 * 20)).await;
            tx.try_send(Packet {
                source: 1,
                ms: i as u64 * 50,
                pcm: frame.to_vec(),
            })
            .unwrap();
        }
        drop(tx);
        live.await.unwrap();
        let c = std::mem::take(&mut *feed.lock().unwrap());
        assert!(c.recognition_warning(false).is_none());
        let a = save(dir, &c);
        let before = store::document(dir).unwrap();
        let start = std::time::Instant::now();
        let worker = &engine;
        let status = reconcile(dir, &c, &a, Duration::from_secs(15), |pcm| async move {
            worker.second_pass(&pcm).await
        })
        .await
        .unwrap();
        let after = store::document(dir).unwrap();
        let text = |d: &store::Document| {
            d.turns
                .iter()
                .map(|r| r.visible())
                .collect::<Vec<_>>()
                .join(" ")
        };
        println!(
            "replay {}",
            serde_json::json!({"clip":path.file_stem().unwrap().to_str(),"ms":start.elapsed().as_millis(),"windows":windows(&a,&c).len(),"status":status,"before":text(&before),"after":text(&after)})
        );
        if status == "cohere_second_pass_applied" {
            applied += 1;
        } else {
            assert_eq!(before.turns, after.turns);
        }
    }
    assert!(applied > 0);
}
