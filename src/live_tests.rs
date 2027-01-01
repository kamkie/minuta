use super::*;

// Replay the saved computer track at wall-clock speed. Simulate ASR events from
// the saved spans so the worker and the input queue remain open for every check.
#[tokio::test]
#[ignore = "Local mixed-speaker FLAC and turns.json in MINUTA_LIVE_MEETING"]
async fn nemotron_before_stop() {
    let root = PathBuf::from(std::env::var_os("MINUTA_LIVE_MEETING").unwrap());
    let path = root.join("audio.flac");
    let meeting = crate::store::read(&root).unwrap();
    let question = meeting.id == "20261229011946725";
    let mut previous_voice = None;
    let check_question = |text: &str| {
        let names = text
            .lines()
            .map(|line| {
                let (_, rest) = line.split_once("] ").unwrap();
                crate::speakers::number(rest.split_once(" · ").unwrap().0)
            })
            .collect::<Vec<_>>();
        assert_eq!(&names[3..6], &[Some(1), Some(2), Some(1)]);
        assert_eq!(names[4], names[10]);
    };
    let ms = crate::recording::duration_ms(&path).unwrap();
    let rows = crate::store::document(&root).unwrap().turns;
    let remote = rows
        .iter()
        .filter(|r| r.span.is_some_and(|s| s.source == 1))
        .collect::<Vec<_>>();
    let mut spans = rows
        .iter()
        .filter_map(|r| r.span.filter(|s| s.source == 1))
        .peekable();
    let dir = tempfile::tempdir().unwrap();
    let feed = Feed::default();
    feed.lock().unwrap().languages = config().languages;
    if std::env::var_os("MINUTA_PRELOAD").is_some() {
        let start = Instant::now();
        let mut preload = crate::voices::Preload::schedule(
            &tokio::runtime::Handle::current(),
            config().languages,
        );
        println!("Scheduled preload in {:?}", start.elapsed());
        (&mut preload.ready).await.unwrap();
        println!("Aligner ready in {:?} before recording", start.elapsed());
        feed.lock().unwrap().preload = Some(preload);
    }
    let mut worker = crate::voices::Worker::start(&feed, dir.path(), true);
    let clock = Instant::now();
    let mut seen = BTreeSet::new();
    let mut drafts = BTreeSet::new();
    let mut turns = Turns::default();
    let mut next = 0;
    let mut split_at = BTreeSet::new();
    for base in (0..ms).step_by(30000) {
        let clip = crate::recording::computer_clip(&path, base, (ms - base).min(30000)).unwrap();
        for (i, chunk) in clip.chunks(1200).enumerate() {
            let at = base + i as u64 * 50;
            tokio::time::sleep_until(clock + Duration::from_millis(at)).await;
            let mut pcm = chunk.to_vec();
            pcm.resize(1200, 0);
            worker.offer(&Packet {
                source: 1,
                ms: at,
                pcm,
            });
            let mut c = feed.lock().unwrap();
            if question && at >= 28100 {
                let voice = c.voices.number(21400, 28100);
                if voice != previous_voice {
                    println!("Question speaker at {at} ms: {voice:?}");
                    previous_voice = voice;
                }
            }
            for (&(start, _), row) in &c.turns {
                if !row.dialogue.is_empty() && split_at.insert(start) {
                    let end = c.spans[&(start, 1)].0;
                    println!(
                        "Split turn {} after {} ms, {} parts",
                        row.turn_id,
                        at.saturating_sub(end),
                        row.dialogue.len()
                    );
                }
            }
            if let Some(voice) = c.current_voice(at)
                && seen.insert(voice.clone())
            {
                println!("Live at {at} ms: {voice}");
            }
            let Some(&span) = spans.peek().filter(|s| s.start <= at) else {
                continue;
            };
            let id = (next + 1).to_string();
            if at < span.end {
                let first = c.open_remote.is_none();
                c.open_remote = Some((span.start, (at + 50).min(span.end)));
                if first {
                    let delta = json!({"type":"conversation.item.input_audio_transcription.delta",
                                       "item_id":id,"delta":"Draft"});
                    turns.event(1, &delta, &mut c).unwrap();
                }
                if c.preview().contains(" (?) · Draft") && drafts.insert(next) && drafts.len() == 1
                {
                    println!(
                        "First named draft at {at} ms, before commit at {} ms",
                        span.end
                    );
                }
            } else {
                spans.next();
                c.open_remote = None;
                c.spans.insert((span.start, 1), (span.end, 0));
                turns.commits.push_back(span.start);
                next += 1;
                turns
                    .event(
                        1,
                        &json!({"type":"input_audio_buffer.committed","item_id":id}),
                        &mut c,
                    )
                    .unwrap();
                let done = json!({"type":"conversation.item.input_audio_transcription.completed",
                                  "item_id":id,"transcript":remote[next-1].raw_text});
                turns.event(1, &done, &mut c).unwrap();
                assert!(c.draft_starts.is_empty());
            }
        }
    }
    if meeting.id == "20261229023217967" {
        let pair = {
            let c = feed.lock().unwrap();
            assert_eq!(c.voices.status, Some("ready"));
            (c.voices.number(21950, 25700), c.voices.number(26550, 32050))
        };
        println!("Commentary and following turn before Stop: {pair:?}");
        worker.finish(&feed, dir.path()).await;
        assert_eq!(pair, (Some(2), Some(1)));
        return;
    }
    if question {
        let c = feed.lock().unwrap();
        assert_eq!(c.voices.status, Some("ready"));
        check_question(&c.transcript());
        assert!(c.turns()[4].dialogue.is_empty());
        println!("Question and both neighbors correct before Stop");
    } else {
        let mut c = feed.lock().unwrap();
        let labeled = c
            .transcript()
            .lines()
            .filter(|l| l.contains(" (?) · "))
            .count();
        let mixed = c.mixed_voices().len();
        println!(
            "Before Stop: {} voices, {} named drafts before commit, {labeled} single and {mixed} mixed of {next} completed turns",
            seen.len(),
            drafts.len()
        );
        assert_eq!(c.voices.status, Some("ready"));
        assert!(seen.len() >= 2 && !drafts.is_empty() && labeled > 0 && mixed > 0);
        assert!(split_at.len() >= 2);
        let before = c.turns();
        let mut voices = BTreeSet::new();
        for r in &before {
            if !r.dialogue.is_empty() {
                assert_eq!(
                    r.dialogue
                        .iter()
                        .map(|p| p.text.as_str())
                        .collect::<String>(),
                    r.visible()
                );
                voices.extend(
                    r.dialogue
                        .iter()
                        .filter_map(|p| crate::speakers::number(&p.speaker)),
                );
            }
        }
        assert_eq!(voices.len(), seen.len());
        // Supply a late Teams row for a real excerpt and a manual assignment
        // for the other voice(s). These are test names, not meeting metadata.
        let example = before
            .iter()
            .flat_map(|r| &r.dialogue)
            .filter(|p| p.start + 50_000 >= ms && crate::speakers::number(&p.speaker).is_some())
            .max_by_key(|p| p.text.len())
            .unwrap();
        let number = crate::speakers::number(&example.speaker).unwrap();
        let entry = crate::teams::Entry {
            name: "Ada".into(),
            time: "".into(),
            text: example.text.trim().into(),
        };
        assert!(c.panel_update(vec![entry], ms));
        c.checkpoint(dir.path());
        assert_eq!(c.known_voice(&example.speaker), Some("Ada"));
        for &n in &voices {
            if n != number {
                c.name_voice(dir.path(), n, &format!("Test {n}")).unwrap();
            }
        }
        let named = c.turns();
        let mut changed = 0;
        for (old, new) in before.iter().zip(&named) {
            assert_eq!(old.turn_id, new.turn_id);
            assert_eq!(old.visible(), new.visible());
            assert_eq!(old.dialogue.len(), new.dialogue.len());
            for (p, q) in old.dialogue.iter().zip(&new.dialogue) {
                if let Some(n) = crate::speakers::number(&p.speaker) {
                    assert_eq!(
                        q.speaker,
                        if n == number {
                            "Ada".to_string()
                        } else {
                            format!("Test {n}")
                        }
                    );
                    changed += 1;
                }
            }
        }
        let saved = crate::store::load_turns(dir.path(), &c.transcript()).unwrap();
        assert_eq!(saved, named);
        assert!(crate::store::dialogue(&c.transcript(), &saved).contains("Ada · "));
        println!(
            "Before Stop: {} split turns, {} voices and {changed} parts named retrospectively",
            split_at.len(),
            voices.len()
        );
    }
    worker.finish(&feed, dir.path()).await;
    let dest = dir.path();
    std::fs::copy(&path, dest.join("audio.flac")).unwrap();
    crate::store::save(dest, &meeting).unwrap();
    crate::quality::capture(dest, &feed.lock().unwrap(), "audio.flac", &config()).unwrap();
    // Simulate one turn awaiting alignment when Stop cancelled the worker.
    // Its identity must come from the live timeline, not a stored split.
    let pending = match meeting.id.as_str() {
        "20261228221713101" => Some(9),
        "20261228195809649" => Some(17),
        _ => None,
    };
    if let Some(id) = pending {
        let mut rows = crate::store::document(dest).unwrap().turns;
        let turn = rows.iter_mut().find(|r| r.turn_id == id).unwrap();
        assert!(turn.dialogue.len() >= 2);
        turn.dialogue.clear();
        crate::store::save_turns(dest, &rows).unwrap();
    }
    let doc = crate::store::document(dest).unwrap();
    let mut archive =
        crate::quality::Archive::load(dest, &doc.transcript, ms, &meeting.language).unwrap();
    let before = archive.clone();
    archive
        .analyze_speakers(dest, true, |_, _| {})
        .await
        .unwrap();
    archive.commit(dest, &before, &doc.transcript).unwrap();
    crate::store::export(dest).unwrap();
    let after = crate::store::document(dest).unwrap();
    if let Some(id) = pending {
        let turn = after.turns.iter().find(|r| r.turn_id == id).unwrap();
        let names = turn
            .dialogue
            .iter()
            .map(|p| &p.speaker)
            .filter(|s| !crate::speakers::automatic_label(s))
            .collect::<BTreeSet<_>>();
        assert!(
            names.len() >= 2,
            "missing retrospective names for pending turn {id}"
        );
        println!("Recovered {} names in pending turn {id}", names.len());
    }
    assert_eq!(doc.turns.len(), after.turns.len());
    for (old, new) in doc.turns.iter().zip(&after.turns) {
        assert_eq!(old.turn_id, new.turn_id);
        assert_eq!(old.visible(), new.visible());
        if old
            .dialogue
            .iter()
            .any(|p| !crate::speakers::automatic_label(&p.speaker))
        {
            assert_eq!(old.dialogue, new.dialogue);
        }
    }
    let expected = if question {
        check_question(&after.transcript);
        assert!(after.turns[4].dialogue.is_empty());
        assert_eq!(after.turns[4].visible(), remote[4].raw_text);
        after
            .transcript
            .lines()
            .nth(4)
            .unwrap()
            .split_once("] ")
            .unwrap()
            .1
            .to_owned()
    } else {
        "Ada · ".into()
    };
    assert!(
        std::fs::read_to_string(dest.join("Minuta.md"))
            .unwrap()
            .contains(&expected)
    );
    assert!(
        crate::store::final_material(dest, &after, &[])
            .unwrap()
            .contains(&expected)
    );
    println!("Verified named splits after Stop, in export and final-note input");
}

#[test]
fn writing_words_during_pairing_keeps_the_lock_temporary() {
    let temp = tempfile::tempdir().unwrap();
    let mut c = Captions::default();
    c.insert(0, 1, "One");
    c.set_pair("Ada").unwrap();
    let mut row = c.turns().remove(0);
    assert!(row.speaker_locked);
    row.display_text = "Two".into();
    c.correct_words(temp.path(), &[row]).unwrap();
    c.set_pair("").unwrap();
    assert!(!c.turns()[0].speaker_locked);
    assert!(c.transcript().ends_with("Rozmówcy · Two"));
}

#[test]
fn teams_evidence_and_per_turn_names_follow_corrected_voice_ids() {
    let mut c = Captions::default();
    c.voices
        .extend(3000, vec![(0, 1000, 1), (1000, 3000, 2)])
        .unwrap();
    for (ms, text) in [(0, "First"), (1000, "Next"), (2000, "Last")] {
        c.spans.insert((ms, 1), (ms + 1000, 0));
        c.insert(ms, 1, text);
    }
    let row = c.turns.get_mut(&(1000, 1)).unwrap();
    row.attribution = Some(crate::store::Attribution {
        speaker: "Speaker 1 (?)".into(),
        previous: "Speaker 2 (?)".into(),
        dialogue: vec![],
    });
    c.matches.insert((0, 1), "Ada".into());
    c.matches.insert((1000, 1), "Ada".into());
    c.refresh_identities();
    assert_eq!(c.bound_name(1000).map(String::as_str), Some("Ada"));
    assert!(c.bound_name(2000).is_none());
    c.matches.insert((1000, 1), "Jane".into());
    assert_eq!(c.speaker(1000, 1), "Jane");
    assert!(c.turns()[1].speaker_locked);
    assert!(c.turns()[1].active_attribution("Jane").is_none());
    c.set_pair("Anya").unwrap();
    assert_eq!(c.speaker(1000, 1), "Anya");
    assert!(c.turns()[1].active_attribution("Anya").is_none());
    c.corrections.insert(1000, "Sam".into());
    assert_eq!(c.speaker(1000, 1), "Sam");
    assert!(c.turns()[1].active_attribution("Sam").is_none());
}

#[test]
fn joined_rows_skip_delayed_speaker_split() {
    let temp = tempfile::tempdir().unwrap();
    let mut c = Captions::default();
    c.spans.insert((0, 1), (2000, 0));
    let text = "One two. Three four.";
    c.insert(0, 1, text);
    let row = c.turns.get_mut(&(0, 1)).unwrap();
    let id = row.turn_id;
    row.resegment = Some(crate::store::Resegmentation {
        group: vec![id, 2],
        text: text.into(),
    });
    let parts = crate::quality::dialogue::speaker_parts(
        text,
        vec![(0, 1), (250, 1), (1000, 2), (1400, 2)],
        0,
    );
    assert_eq!(parts.len(), 2);
    assert!(!c.apply_split(temp.path(), 0, 2000, id, text, parts));
    assert!(c.turns()[0].dialogue.is_empty());
}

#[test]
fn delayed_splits_check_revision_and_respect_per_turn_edits() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path();
    let mut c = Captions::default();
    c.spans.insert((0, 1), (2000, 0));
    c.voices
        .extend(2000, vec![(0, 1000, 1), (1000, 2000, 2)])
        .unwrap();
    let text = "One two. Three four.";
    c.insert(0, 1, text);
    let id = c.turns()[0].turn_id;
    let parts = || {
        crate::quality::dialogue::speaker_parts(
            text,
            vec![(0, 1), (250, 1), (1000, 2), (1400, 2)],
            0,
        )
    };
    assert!(!c.apply_split(path, 0, 2000, id + 1, text, parts()));
    assert!(!c.apply_split(path, 0, 2000, id, "Old", parts()));
    assert!(!c.apply_split(path, 0, 1900, id, text, parts()));
    assert!(c.apply_split(path, 0, 2000, id, text, parts()));
    let previous = c.transcript();
    c.name_voice(path, 2, "Bob").unwrap();
    let mut edit = c.turns()[0].clone();
    assert_eq!(edit.dialogue[1].speaker, "Bob");
    edit.display_text = "One two. Three five.".into();
    c.correct_words(path, &[edit]).unwrap();
    c.name_voice(path, 2, "Robert").unwrap();
    let updated = c.turns();
    assert_eq!(updated[0].dialogue[1].speaker, "Robert");
    assert_eq!(updated[0].dialogue[1].text, "Three five.");
    assert!(c.correct(path, 0, &previous, "Ada").is_err());
    let line = c.transcript();
    c.correct(path, 0, &line, "Ada").unwrap();
    assert!(c.turns()[0].dialogue.is_empty());
    assert!(c.transcript().contains("Ada · One two."));
    assert!(!c.apply_split(path, 0, 2000, id, text, parts()));
}

#[test]
fn late_teams_name_updates_earlier_and_future_turns_until_conflict() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path();
    let mut c = Captions::default();
    c.voices.extend(6000, vec![(0, 6000, 1)]).unwrap();
    let add = |c: &mut Captions, ms, text| {
        c.spans.insert((ms, 1), (ms + 1000, 0));
        c.insert(ms, 1, text);
        c.checkpoint(path);
    };
    add(&mut c, 0, "Earlier.");
    let update = "Wednesday project update with the new schedule";
    add(&mut c, 1000, update);
    let entry = |name: &str, text: &str| crate::teams::Entry {
        name: name.into(),
        text: text.into(),
        time: String::new(),
    };
    assert!(c.panel_update(vec![entry("Ada", update)], 3000));
    c.checkpoint(path);
    assert!(c.transcript().contains("Ada · Earlier."));
    add(&mut c, 3000, "Later.");
    assert!(c.transcript().contains("Ada · Later."));
    add(&mut c, 4000, "Report sent yesterday");
    assert!(c.panel_update(vec![entry("Jan", "Report sent yesterday")], 5000));
    c.checkpoint(path);
    assert!(c.transcript().contains(" 1 (?) · Earlier."));
    c.name_voice(path, 1, "Anna").unwrap();
    assert!(c.transcript().contains("Anna · Earlier."));
    add(&mut c, 5000, "After.");
    assert!(c.transcript().contains("Anna · After."));
    c.name_voice(path, 1, "Rozmówcy").unwrap();
    assert!(c.bound_name(5000).is_none());
    assert!(c.name_voice(path, 2, "Unknown").is_err());
    assert!(c.name_voice(path, 1, "Ja").is_err());
}

#[test]
fn voice_binding_needs_corroboration_and_tolerates_an_outlier() {
    let mut c = Captions::default();
    c.voices
        .extend(7000, vec![(0, 5000, 1), (5000, 7000, 2)])
        .unwrap();
    for (i, text) in [
        "Thank you",
        "Thank you",
        "Release plan",
        "Final review",
        "Final draft",
        "Extra notes",
    ]
    .iter()
    .enumerate()
    {
        let ms = i as u64 * 1000;
        c.spans.insert((ms, 1), (ms + 1000, 0));
        c.insert(ms, 1, text);
        c.matches
            .insert((ms, 1), if i == 4 { "Bob" } else { "Ada" }.into());
        c.refresh_identities();
        if i < 2 {
            assert!(c.bound_name(0).is_none());
        } else {
            assert_eq!(c.bound_name(0).map(String::as_str), Some("Ada"));
        }
    }
    assert!(c.bound_name(5000).is_none());
    assert!(c.transcript().contains("Bob · Final draft"));
}

#[test]
fn short_teams_match_identifies_only_its_part_until_confirmed() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Captions::default();
    let text = "First. Release plan approved. Next. Later.";
    c.voices.separate = true;
    c.voices
        .extend(
            4000,
            vec![
                (0, 1000, 1),
                (1000, 2000, 2),
                (2000, 3000, 1),
                (3000, 4000, 2),
            ],
        )
        .unwrap();
    c.spans.insert((0, 1), (4000, 0));
    c.insert(0, 1, text);
    let id = c.turns()[0].turn_id;
    let parts = crate::quality::dialogue::speaker_parts(
        text,
        vec![
            (0, 1),
            (1000, 2),
            (1200, 2),
            (1500, 2),
            (2000, 1),
            (3000, 2),
        ],
        0,
    );
    assert!(c.apply_split(dir.path(), 0, 4000, id, text, parts));
    assert!(c.panel_update(
        vec![crate::teams::Entry {
            name: "Bob".into(),
            time: String::new(),
            text: "Release plan approved.".into()
        }],
        4200
    ));
    c.checkpoint(dir.path());
    let rows = c.turns();
    assert_eq!(rows[0].dialogue[1].speaker, "Bob");
    assert!(rows[0].speaker_locked);
    assert!(rows[0].dialogue[3].speaker.ends_with(" 2 (?)"));
    let mut settings = config();
    settings.model = "whisper".into();
    crate::quality::capture(dir.path(), &c, "audio.flac", &settings).unwrap();
    let archive: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("quality.json")).unwrap()).unwrap();
    assert_eq!(
        archive["voice_tracks"]["0"]["labels"],
        serde_json::json!([rows[0].dialogue[0].speaker, rows[0].dialogue[3].speaker])
    );
    c.name_voice(dir.path(), 2, "Robert").unwrap();
    assert_eq!(c.turns()[0].dialogue[1].speaker, "Robert");
}

#[test]
fn current_voice_matches_the_remote_interval_and_respects_names() {
    let mut c = Captions::default();
    c.voices.status = Some("ready");
    c.voices.extend(1500, vec![(0, 1500, 1)]).unwrap();
    c.spans.insert((0, 1), (1600, 0));
    c.spans.insert((500, 0), (1600, 0));
    c.matches.insert((0, 1), "Ada".into());
    c.matches.insert((500, 0), "Ewa".into());
    assert_eq!(c.current_voice(1700).as_deref(), Some("Ada"));
    c.assigned = Some("Jan".into());
    assert_eq!(c.current_voice(1700).as_deref(), Some("Jan"));
    c.corrections.insert(0, "Ola".into());
    assert_eq!(c.current_voice(1700).as_deref(), Some("Ola"));
    c.assigned = None;
    c.voices.extend(2600, vec![(1600, 2600, 2)]).unwrap();
    assert!(c.current_voice(3000).unwrap().ends_with(" 2 (?)"));
}

#[test]
fn muted_fast_decode_waits_for_the_covering_sample() {
    for confirmed in [true, false] {
        let mut c = Captions::default();
        let t = std::time::Instant::now();
        c.observe_mute(0, Some((t, true)));
        c.spans.insert((650, 0), (1100, 0));
        c.insert(650, 0, "test");
        assert!(c.transcript().is_empty());
        assert!(c.observe_mute(1300, Some((t + Duration::from_millis(1300), confirmed))));
        assert_eq!(c.mic_label(650), if confirmed { MUTED } else { "Ja" });
        assert_eq!(c.turns().len(), 1);
    }
}

#[test]
fn muted_coverage_never_rewinds_on_pause() {
    let mut history = MuteHistory::default();
    let t = std::time::Instant::now();
    for (i, ms) in [0, 1400, 1200].into_iter().enumerate() {
        history.observe(ms, Some((t + Duration::from_millis(i as u64 * 700), true)));
    }
    history.observe(1000, None);
    history.observe(900, Some((t + Duration::from_secs(3), true)));
    assert!(history.covers(650, 1350));
    assert!(!history.covers(1350, 1500));
    let intersects = |&(a, b): &(u64, u64)| a < 1500 && b > 1350;
    assert!(history.exclusions(1350, 1500).iter().any(intersects));
    history.labels.insert(1350, "Ja".into());
    assert!(!history.exclusions(1350, 1500).iter().any(intersects));
}

#[test]
fn details_recording_ranges_preserve_public_text_across_partial_mute() {
    let mut c = Captions::default();
    let t = std::time::Instant::now();
    for ms in [0, 800, 1600] {
        c.observe_mute(ms, Some((t + Duration::from_millis(ms), true)));
    }
    c.observe_mute(1700, None);
    c.spans.insert((1200, 0), (2400, 0));
    c.insert(1200, 0, "I will send it.");
    let rows = c.turns();
    assert!(rows[0].private_audio);
    assert_eq!(c.mic_label(1200), "Ja");
    assert_eq!(
        crate::notes::timed_speech(&c.transcript(), &rows, 0),
        "[00:01–00:03] Ja · I will send it."
    );
}

#[test]
fn muted_attribution_tracks_capture_and_survives_reload() {
    let mut c = Captions::default();
    let t = std::time::Instant::now();
    for ms in [0, 800, 1600, 2400] {
        c.observe_mute(ms, Some((t + Duration::from_millis(ms), true)));
    }
    c.observe_mute(2500, None);
    for (start, src, end) in [
        (50, 0, 800),
        (800, 0, 1400),
        (900, 1, 1600),
        (1700, 0, 2300),
        (2000, 0, 2900),
    ] {
        c.spans.insert((start, src), (end, 0));
        c.insert(start, src, "test");
    }
    let dir = tempfile::tempdir().unwrap();
    let (id, _) = c.next_muted(&BTreeSet::new()).unwrap();
    assert!(c.mark_command(id, dir.path()));
    assert!(!c.mark_command(id, dir.path()));
    let text = c.transcript();
    let ordinary = text.lines().next().unwrap();
    c.correct(dir.path(), 0, ordinary, MUTED).unwrap();
    assert!(c.transcript().starts_with("[00:00] Ja (muted)"));
    assert!(!c.mark_command(c.turns()[0].turn_id, dir.path()));
    let labels: Vec<_> = text
        .lines()
        .map(|line| {
            line.split_once("] ")
                .unwrap()
                .1
                .split_once(" · ")
                .unwrap()
                .0
        })
        .collect();
    assert_eq!(labels, ["Ja", COMMAND, "Rozmówcy", MUTED, "Ja"]);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("transcript.txt")).unwrap(),
        c.transcript()
    );
    assert!(
        crate::i18n::Language::English
            .transcript(&text)
            .contains("Me → Minuta")
    );
    assert!(
        crate::i18n::Language::Polish
            .transcript(&text)
            .contains("Ja (wyciszony)")
    );
}

#[test]
fn discovery_counts_metadata_once_per_revised_block() {
    let mut c = Captions::default();
    c.insert_language(100, 0, "GitLab.", Some("cs"));
    c.insert_language(100, 0, "GitLab, Kubernetes.", Some("cs"));
    let items = c.discovery.candidates();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].value, "cs");
    assert_eq!(items[0].count, 1);
}

#[tokio::test]
async fn reconnect_retries_transient_failures_but_stops_on_auth_or_shutdown() {
    let feed = Feed::default();
    let (shutdown, mut stop) = tokio::sync::watch::channel(());
    let mut attempts = 0;
    let mut delay = Duration::from_millis(1);
    let socket = reconnect(
        || {
            attempts += 1;
            std::future::ready(match attempts {
                1 => Err(LaneError::transient("timeout")),
                2 => Err(LaneError::http(503, "unavailable".into())),
                _ => Ok(42),
            })
        },
        &mut stop,
        &feed,
        1,
        &mut delay,
    )
    .await;
    assert_eq!(socket, Some(42));
    assert_eq!(attempts, 3);
    assert_eq!(delay, Duration::from_millis(8));
    let auth = reconnect(
        || {
            attempts += 1;
            std::future::ready(Err::<(), _>(LaneError::http(401, "auth".into())))
        },
        &mut stop,
        &feed,
        1,
        &mut delay,
    )
    .await;
    assert!(auth.is_none());
    assert_eq!(attempts, 4);
    delay = Duration::from_secs(8);
    drop(shutdown);
    let last_attempt = reconnect(
        || std::future::ready(Ok(7)),
        &mut stop,
        &feed,
        1,
        &mut delay,
    );
    assert_eq!(
        timeout(Duration::from_secs(1), last_attempt).await.unwrap(),
        Some(7)
    );
    let exhausted = reconnect(
        || {
            attempts += 1;
            std::future::ready(Err::<(), _>(LaneError::transient("offline")))
        },
        &mut stop,
        &feed,
        1,
        &mut delay,
    );
    assert_eq!(
        timeout(Duration::from_secs(1), exhausted).await.unwrap(),
        None
    );
    assert_eq!(attempts, 5);
}

#[tokio::test]
async fn persistent_lock_recovers_last_turn_for_reopen_and_resume() {
    let dir = std::env::temp_dir().join(format!("minuta-recovery-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let blocked = dir.join("transcript.tmp");
    let feed = Feed::default();
    complete(&feed, &dir, 0, 100, "First").unwrap();
    std::fs::create_dir(&blocked).unwrap();
    complete(&feed, &dir, 0, 200, "Last").unwrap();
    let warning = finish_transcript(&feed, &dir).await.unwrap();
    assert!(warning.contains("transcript.recovered-1.txt"));
    std::fs::remove_dir(&blocked).unwrap();
    let doc = crate::store::document(&dir).unwrap();
    assert!(doc.transcript.contains("Last"));
    let next = Captions::resume(doc.transcript, 400);
    complete(&next, &dir, 0, 500, "More").unwrap();
    let locked_again = dir.join("transcript.recovered-1.tmp");
    std::fs::create_dir(&locked_again).unwrap();
    complete(&next, &dir, 1, 700, "End").unwrap();
    let warning = finish_transcript(&next, &dir).await.unwrap();
    assert!(warning.contains("transcript.recovered-2.txt"));
    std::fs::remove_dir(&locked_again).unwrap();
    let text = crate::store::document(&dir).unwrap().transcript;
    assert!(text.contains("First") && text.contains("Last") && text.contains("More"));
    assert!(text.contains("End"));
    std::fs::remove_file(dir.join("transcript.recovered-1.txt")).unwrap();
    assert_eq!(crate::store::document(&dir).unwrap().transcript, text);
    std::fs::remove_file(dir.join("transcript.recovered-2.txt")).unwrap();
    std::fs::remove_file(dir.join("transcript.txt")).unwrap();
    std::fs::remove_file(dir.join("turns.json")).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn temporary_write_failure_preserves_captions_until_next_turn_or_stop() {
    let dir = std::env::temp_dir().join(format!("minuta-checkpoint-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let blocked = dir.join("transcript.tmp");
    let feed = Feed::default();
    for (i, text) in ["Pierwsza", "Ostatnia"].into_iter().enumerate() {
        std::fs::create_dir(&blocked).unwrap();
        complete(&feed, &dir, i, 1000 + i as u64, text).unwrap();
        assert!(feed.lock().unwrap().warning().is_some());
        std::fs::remove_dir(&blocked).unwrap();
        if i == 0 {
            complete(&feed, &dir, 1, 1000, "Druga").unwrap();
        } else {
            feed.lock().unwrap().flush(&dir).unwrap();
        }
        assert!(feed.lock().unwrap().warning().is_none());
        let saved = std::fs::read_to_string(dir.join("transcript.txt")).unwrap();
        assert!(saved.contains(text) && saved.contains("Pierwsza") && saved.contains("Druga"));
    }
    std::fs::remove_file(dir.join("transcript.txt")).unwrap();
    std::fs::remove_file(dir.join("turns.json")).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[tokio::test]
#[ignore = "Synthetic 24 kHz mono MINUTA_ASTRA_WAV with the local Codex plan"]
async fn single_astra_audio_replay() {
    let path = PathBuf::from(std::env::var_os("MINUTA_ASTRA_WAV").unwrap());
    let mut reader = hound::WavReader::open(path).unwrap();
    assert_eq!(
        (reader.spec().channels, reader.spec().sample_rate),
        (1, 24000)
    );
    let samples = reader
        .samples::<i16>()
        .collect::<hound::Result<Vec<_>>>()
        .unwrap();
    let mut billed = false;
    let text = crate::quality::reinterpret_astra(&samples, &config(), |_| {
        billed = true;
        Ok(())
    })
    .await
    .unwrap();
    println!("Synthetic clip: {text}");
    assert!(!text.is_empty() && billed);
}

fn config() -> Settings {
    Settings {
        private_meeting: false,
        account: "test".into(),
        model: "gpt-live-transcribe".into(),
        languages: vec!["pl".into(), "en".into()],
        delay: "medium".into(),
        keywords: vec!["Argo CD".into()],
        context: "Sprint".into(),
        adaptive: true,
        mic_boost: false,
        noise_reduction: NoiseReduction::Off,
        voices: false,
        polish_context: true,
    }
}

#[test]
fn adaptive_cloud_activity_tracks_computer_packets_and_expires() {
    let settings = config();
    assert!(!crate::cohere::local(&settings.model));
    let mut c = Captions::default();
    c.connected[1] = true;
    c.agent_activity = Some(RemoteActivity::default());
    let packet = |ms, source, sample| Packet {
        source,
        ms,
        pcm: vec![sample; 1200],
    };
    c.agent_activity
        .as_mut()
        .unwrap()
        .observe(&packet(0, 0, 500), settings.adaptive);
    assert!(!c.agent_speaking(50));
    c.agent_activity
        .as_mut()
        .unwrap()
        .observe(&packet(0, 1, 500), settings.adaptive);
    assert!(c.agent_speaking(50));
    c.private = true;
    assert!(!c.agent_speaking(50));
    c.private = false;
    c.health[1].failure = Some(("offline".into(), true));
    assert!(!c.agent_speaking(50));
    c.health[1].failure = None;
    assert!(!c.agent_speaking(800));
    c.agent_activity
        .as_mut()
        .unwrap()
        .observe(&packet(50, 1, 0), settings.adaptive);
    assert!(c.agent_speaking(100));
    c.agent_activity
        .as_mut()
        .unwrap()
        .observe(&packet(100, 1, 500), settings.adaptive);
    for i in 1..=15 {
        let ms = 150 + i * 50;
        c.agent_activity
            .as_mut()
            .unwrap()
            .observe(&packet(ms - 50, 1, 0), settings.adaptive);
        assert_eq!(c.agent_speaking(ms), i < 15);
    }
    c.agent_activity
        .as_mut()
        .unwrap()
        .observe(&packet(900, 1, 500), settings.adaptive);
    assert!(c.agent_speaking(950));
    c.connected[1] = false;
    assert!(!c.agent_speaking(950));
}

#[test]
fn discovered_transcription_models_use_their_session_format() {
    let mut s = config();
    s.model = "gpt-live-transcribe-2026-12-01".into();
    assert_eq!(
        session(&s, 0).unwrap()["session"]["audio"]["input"]["transcription"]["delay"],
        "medium"
    );
    s.model = "gpt-4o-mini-transcribe".into();
    s.languages.truncate(1);
    let t = &session(&s, 0).unwrap()["session"]["audio"]["input"]["transcription"];
    assert_eq!(t["language"], "pl");
    assert_eq!(t["prompt"], "Sprint Argo CD");
    assert!(t.get("keywords").is_none() && t.get("languages").is_none());
    s.model = "gpt-4o-transcribe-diarize".into();
    assert!(session(&s, 0).is_err());
}

#[tokio::test]
#[ignore = "Opens OpenAI transcription sessions without sending audio"]
async fn configured_transcription_sessions() {
    let mut s = config();
    s.account = std::env::var("MINUTA_CATALOG_PROFILE").unwrap();
    let models = crate::notes::list_models("openai".into(), s.account.clone())
        .await
        .unwrap();
    for (model, kind) in models {
        if kind != "speech" {
            continue;
        }
        s.model = model;
        println!("Checking {}", s.model);
        let mut ws = connect(&s, 0).await.unwrap();
        let _ = ws.close(None).await;
    }
}

#[test]
fn language_hints_apply_to_same_session() {
    let mut s = config();
    let v = session(&s, 0).unwrap();
    let t = &v["session"]["audio"]["input"]["transcription"];
    assert_eq!(t["languages"], json!(["pl", "en"]));
    let prompt = t["prompt"].as_str().unwrap();
    assert!(
        prompt.contains("po polsku")
            && prompt.contains("po angielsku")
            && prompt.ends_with("Sprint")
    );
    s.polish_context = false;
    assert_eq!(
        session(&s, 0).unwrap()["session"]["audio"]["input"]["transcription"]["prompt"],
        "Sprint"
    );
    assert_eq!(t["delay"], "medium");
    assert_eq!(t["keywords"][0], "Argo CD");
    s.model = "gpt-transcribe".into();
    assert!(
        session(&s, 0).unwrap()["session"]["audio"]["input"]["transcription"]
            .get("delay")
            .is_none()
    );
    s.keywords.push("a\nb".into());
    assert!(session(&s, 0).is_err());
    assert!(key("test").is_err());
}

#[test]
fn noise_reduction_applies_only_to_microphone_session() {
    let mut s = config();
    assert!(
        session(&s, 0).unwrap()["session"]["audio"]["input"]
            .get("noise_reduction")
            .is_none()
    );
    s.noise_reduction = NoiseReduction::NearField;
    assert_eq!(
        session(&s, 0).unwrap()["session"]["audio"]["input"]["noise_reduction"],
        json!({"type": "near_field"})
    );
    assert!(
        session(&s, 1).unwrap()["session"]["audio"]["input"]
            .get("noise_reduction")
            .is_none()
    );
    s.noise_reduction = NoiseReduction::FarField;
    assert_eq!(
        session(&s, 0).unwrap()["session"]["audio"]["input"]["noise_reduction"],
        json!({"type": "far_field"})
    );
}

#[test]
fn quiet_mic_phrase_keeps_its_onset_and_a_pause_without_clipping() {
    let mut gate = Gate::new(true);
    let mut legacy = Gate::new(false);
    let packet = |n: u64, v: i16| Packet {
        ms: n * 50,
        source: 0,
        pcm: vec![v; 1200],
    };
    for i in 0..30 {
        assert!(gate.push(packet(i, 4), true).is_none());
    }
    assert!(gate.push(packet(30, 65), true).is_none());
    assert!(legacy.push(packet(30, 65), true).is_none());
    assert!(legacy.push(packet(31, 65), true).is_none());
    let (msg, len) = gate.push(packet(31, 65), true).unwrap();
    assert_eq!(len, 400);
    let bytes = STANDARD.decode(msg["audio"].as_str().unwrap()).unwrap();
    assert_eq!(&bytes[bytes.len() - 2..], &260i16.to_le_bytes());
    assert_eq!(gate.start, Some(1200));
    for i in 32..45 {
        gate.push(packet(i, 0), true);
        assert!(!gate.due());
    }
    let (msg, _) = gate.push(packet(45, -31000), true).unwrap();
    let bytes = STANDARD.decode(msg["audio"].as_str().unwrap()).unwrap();
    assert_eq!(&bytes[..2], &(-31000i16).to_le_bytes());
    for i in 46..59 {
        gate.push(packet(i, 0), true);
    }
    assert!(gate.due());
    gate.reset();
    for i in 59..120 {
        assert!(gate.push(packet(i, 1), true).is_none());
    }
}

#[test]
fn quiet_speech_detection_can_run_without_microphone_boost() {
    let mut gate = Gate::new(true);
    let packet = |n: u64, v: i16| Packet {
        ms: n * 50,
        source: 0,
        pcm: vec![v; 1200],
    };
    for i in 0..30 {
        assert!(gate.push(packet(i, 4), false).is_none());
    }
    assert!(gate.push(packet(30, 65), false).is_none());
    let (msg, len) = gate.push(packet(31, 65), false).unwrap();
    assert_eq!(len, 400);
    let bytes = STANDARD.decode(msg["audio"].as_str().unwrap()).unwrap();
    assert_eq!(&bytes[bytes.len() - 2..], &65i16.to_le_bytes());
    // Turning boost on mid-turn amplifies subsequent mic packets without clipping.
    let (msg, _) = gate.push(packet(32, 65), true).unwrap();
    let bytes = STANDARD.decode(msg["audio"].as_str().unwrap()).unwrap();
    assert_eq!(&bytes[..2], &260i16.to_le_bytes());
    // Turning boost back off leaves subsequent mic packets unamplified.
    let (msg, _) = gate.push(packet(33, 65), false).unwrap();
    let bytes = STANDARD.decode(msg["audio"].as_str().unwrap()).unwrap();
    assert_eq!(&bytes[..2], &65i16.to_le_bytes());
}

#[test]
fn raised_noise_floor_closes_and_long_turns_prefer_a_pause() {
    let mut gate = Gate::new(true);
    let packet = |v| Packet {
        ms: 0,
        source: 0,
        pcm: vec![v; 1200],
    };
    for _ in 0..100 {
        gate.push(packet(95), false);
        if gate.due() {
            gate.reset();
        }
    }
    assert!(gate.start.is_none());
    gate = Gate::new(true);
    for _ in 0..241 {
        gate.push(packet(240), false);
        assert!(!gate.due());
    }
    for _ in 0..4 {
        gate.push(packet(0), false);
    }
    assert!(gate.due());
}

#[test]
fn early_result_and_empty_final_preserve_only_real_words() {
    let mut c = Captions::default();
    let mut t = Turns::default();
    t.commits.extend([1000, 2000, 3000]);
    let ack = |id| json!({"type":"input_audio_buffer.committed","item_id":id});
    let done = |id, text| json!({"type":"conversation.item.input_audio_transcription.completed","item_id":id,"transcript":text});
    assert!(
        !t.event(0, &done("a", "Robimy code review."), &mut c)
            .unwrap()
    );
    assert!(t.event(0, &ack("a"), &mut c).unwrap());
    t.event(0, &ack("b"), &mut c).unwrap();
    t.event(0,&json!({"type":"conversation.item.input_audio_transcription.delta","item_id":"b","delta":"Dobrze."}),&mut c).unwrap();
    assert!(t.event(0, &done("b", " "), &mut c).unwrap());
    t.event(0, &ack("c"), &mut c).unwrap();
    assert!(!t.event(0, &done("c", ""), &mut c).unwrap());
    assert_eq!(
        c.transcript(),
        "[00:01] Ja · Robimy code review.\n[00:02] Ja · [niepotwierdzone] Dobrze."
    );
    assert_eq!(c.recognition.empty, [2, 0]);
    assert_eq!(c.recognition.recovered, [1, 0]);
    assert!(!t.pending() && c.preview().is_empty());
}

#[test]
#[ignore = "Local 24 kHz mono Minuta WAV, no network"]
fn compare_detection_on_wav() {
    let path = std::env::var_os("MINUTA_GATE_WAV").unwrap();
    let mut reader = hound::WavReader::open(path).unwrap();
    assert_eq!(
        (reader.spec().channels, reader.spec().sample_rate),
        (1, 24000)
    );
    let samples = reader
        .samples::<i16>()
        .collect::<hound::Result<Vec<_>>>()
        .unwrap();
    let intervals = std::env::var_os("MINUTA_GATE_INTERVALS").is_some();
    for adaptive in [false, true] {
        let mut gate = Gate::new(adaptive);
        let (mut sent, mut count, mut short) = (0, 0, 0);
        for (i, batch) in samples.chunks(1200).enumerate() {
            let mut pcm = batch.to_vec();
            pcm.resize(1200, 0);
            if let Some((_, ms)) = gate.push(
                Packet {
                    source: 0,
                    ms: i as u64 * 50,
                    pcm,
                },
                false,
            ) {
                sent += ms;
            }
            if gate.due() || ((i + 1) * 1200 >= samples.len() && gate.start.is_some()) {
                if intervals {
                    println!(
                        "turn adaptive={adaptive} start_ms={} end_ms={}",
                        gate.start.unwrap(),
                        (i + 1) * 50
                    );
                }
                count += 1;
                short += usize::from(gate.frames <= 21);
                gate.reset();
            }
        }
        println!("adaptive={adaptive} turns={count} sent_ms={sent} short={short}");
    }
}

#[test]
fn remote_guesses_require_a_recent_match_and_yield_to_corrections() {
    let row = |name: &str, text: &str| crate::teams::Entry {
        name: name.into(),
        text: text.into(),
        time: "0:05".into(),
    };
    let panel = vec![
        row("Ewa", "Mamy pełny plan testów"),
        row("Adam", "Czy jest dokumentacja"),
    ];
    let mut c = Captions::default();
    c.panel_update(panel.clone(), 1000);
    c.insert(1000, 1, "Tak");
    c.insert(2000, 1, "Mamy pełny plan testów");
    c.insert(3000, 1, "Tak");
    assert!(!c.transcript().contains("(?)"));
    c.insert(2500, 0, "Czy jest dokumentacja");
    assert!(c.transcript().contains("Ja · Czy jest dokumentacja"));
    assert!(c.transcript().contains("[00:01] Ewa (?) · Tak"));
    assert!(c.transcript().contains("[00:03] Ewa (?) · Tak"));
    let mut more = panel.clone();
    more.push(row("Jan", "Inne zdanie"));
    c.panel_update(more, 4000);
    assert!(!c.transcript().contains("(?)"));
    c.panel_update(panel.clone(), 5000);
    c.insert(5500, 1, "Gotowe do wdrożenia");
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("_scratch")
        .join(format!(
            "corrections-{}",
            chrono::Utc::now().timestamp_micros()
        ));
    std::fs::create_dir(&dir).unwrap();
    assert!(c.correct(&dir, 3, "[00:03] Ewa · Tak", "Jan").is_err());
    c.correct(&dir, 3, "[00:03] Ewa (?) · Tak", "Jan").unwrap();
    let mut updated = panel;
    updated.push(row("Ewa", "Gotowe do wdrożenia"));
    c.panel_update(updated, 6000);
    assert!(c.transcript().contains("Ewa · Gotowe do wdrożenia"));
    assert!(c.transcript().contains("Jan · Tak"));
    c.insert(21000, 1, "Tak");
    assert!(c.transcript().ends_with("Rozmówcy · Tak"));
    c.panel_update(
        vec![
            row("Adam", "Czy jest dokumentacja"),
            row("Ola", "Nowe zadanie zespołu"),
        ],
        31000,
    );
    c.insert(31000, 1, "Nowe zadanie zespołu");
    c.insert(32000, 1, "Tak");
    assert!(c.transcript().ends_with("Ola (?) · Tak"));
    c.panel_update(vec![], 60000);
    c.correct(&dir, 6, "[00:31] Ola · Nowe zadanie zespołu", "Jan")
        .unwrap();
    assert!(c.transcript().ends_with("Rozmówcy · Tak"));
    let saved = std::fs::read_to_string(dir.join("transcript.txt")).unwrap();
    assert!(saved.contains("Jan · Tak"));
    std::fs::remove_dir_all(dir).unwrap();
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
    c.insert(1000, 1, "We can ship on Friday.");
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
        .join(format!(
            "live-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_micros()
        ));
    std::fs::create_dir(&dir).unwrap();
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
    assert_eq!(feed.lock().unwrap().open_remote, Some((4000, 4050)));
    drop(tx);
    timeout(Duration::from_secs(3), worker)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    server.await.unwrap();
    assert_eq!(feed.lock().unwrap().sent_ms, [0, 200]); // 50 ms audio + 150 ms padding
    assert!(feed.lock().unwrap().open_remote.is_none());
    assert_eq!(
        std::fs::read_to_string(dir.join("transcript.txt")).unwrap(),
        "[00:04] Rozmówcy · Mamy green light."
    );
    assert!(feed.lock().unwrap().preview().is_empty());
    let m = crate::store::Meeting {
        private_meeting: false,
        context: String::new(),
        id: "20261214120000999".into(),
        title: "Plan".into(),
        language: "pl, en".into(),
        manual: "Notatka".into(),
        duration: 4900,
        ..Default::default()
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
    assert!(file.contains("Total — 0.000207 USD"));
    assert!(file.contains("## Transcript\n\n[00:04] Others · Mamy green light."));
    assert!(
        file.contains("Notatka") && file.contains("green light") && file.contains("## Decyzje")
    );
    for name in [
        "transcript.txt",
        "meeting.json",
        "summary.md",
        "Minuta.md",
        "costs.json",
    ] {
        std::fs::remove_file(dir.join(name)).unwrap();
    }
    std::fs::remove_file(dir.join("turns.json")).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn delayed_remote_recognition_does_not_make_an_echo_the_interviewer() {
    let mut c = Captions::default();
    c.set_pair("").unwrap();
    let text = "Mam komplet testów";
    c.panel_update(
        vec![crate::teams::Entry {
            name: "Ewa".into(),
            time: "0:00".into(),
            text: text.into(),
        }],
        100,
    );
    c.insert(900, 1, text);
    c.insert(30000, 0, text);
    c.insert(29900, 1, text);
    assert_eq!(c.assigned.as_deref(), Some("Ewa"));
    assert!(c.matches.contains_key(&(900, 1)));
    assert!(!c.matches.contains_key(&(30000, 0)));
    let mut delayed = Captions::default();
    delayed.panel_update(c.panel.clone(), 100);
    delayed.insert(1200, 0, text);
    delayed.insert(1050, 1, text);
    assert!(delayed.matches.contains_key(&(1050, 1)));
    assert!(!delayed.matches.contains_key(&(1200, 0)));
}

#[test]
fn pair_names_the_channel_without_echoes_and_reverts_on_third_participant() {
    let mut c = Captions::default();
    c.set_pair("").unwrap();
    let row = |name: &str, text: &str| crate::teams::Entry {
        name: name.into(),
        text: text.into(),
        time: "0:00".into(),
    };
    let mut panel = vec![
        row("Adam", "Do jakich problemów pasuje dziedziczenie"),
        row("Ewa", "Stosuję wzorzec strategii"),
    ];
    c.panel_update(panel.clone(), 1000);
    c.insert(1000, 0, "Do jakich problemów pasuje dziedziczenie");
    c.insert(2000, 1, "Do jakich problemów");
    assert!(!c.transcript().contains("Adam ·"));
    panel[0].time = "0:02".into();
    assert!(!c.panel_update(panel.clone(), 2100));
    c.insert(3000, 1, "Stosuję wzorzec strategii");
    c.insert(55000, 1, "Tak");
    assert!(c.transcript().contains("[00:02] Ewa ·"));
    assert!(c.transcript().ends_with("Ewa · Tak"));
    c.corrections.insert(2000, "Ręcznie".into());
    panel.push(row("Jan", "Podaj proszę przykład"));
    c.panel_update(panel, 56000);
    c.insert(57000, 1, "Podaj proszę przykład");
    assert!(c.transcript().contains("Ręcznie ·"));
    assert!(c.transcript().ends_with("Jan · Podaj proszę przykład"));
    assert!(!c.pair);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("_scratch")
        .join(format!(
            "manual-pair-{}",
            chrono::Utc::now().timestamp_micros()
        ));
    std::fs::create_dir(&dir).unwrap();
    c.assign_channel(&dir, "Ewa").unwrap();
    c.insert(58000, 1, "Podaj proszę przykład");
    assert!(c.transcript().ends_with("Ewa · Podaj proszę przykład"));
    assert!(c.transcript().contains("Ręcznie ·"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn repair_replays_after_disconnect_at_commit() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        for expected in ["input_audio_buffer.append", "input_audio_buffer.commit"] {
            let value: Value =
                serde_json::from_slice(&ws.next().await.unwrap().unwrap().into_data()).unwrap();
            assert_eq!(value["type"], expected);
        }
        ws.close(None).await.unwrap();
    });
    let (mut socket, _) = connect_async(format!("ws://{addr}")).await.unwrap();
    let mut sent = 0;
    assert!(
        replay_clip(&mut socket, &vec![12; 24000], &mut sent)
            .await
            .unwrap_err()
            .retryable()
    );
    assert_eq!(sent, 1000);
    server.await.unwrap();
}

#[tokio::test]
async fn repair_replays_one_clip_and_accounts_for_audio() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        for expected in ["input_audio_buffer.append", "input_audio_buffer.commit"] {
            let value: Value =
                serde_json::from_slice(&ws.next().await.unwrap().unwrap().into_data()).unwrap();
            assert_eq!(value["type"], expected);
            if let Some(data) = value["audio"].as_str() {
                assert_eq!(STANDARD.decode(data).unwrap().len(), 48000);
            }
        }
        ws.send(Message::text(json!({"type":"conversation.item.input_audio_transcription.completed","transcript":"Zwraca całą tabelę."}).to_string())).await.unwrap();
    });
    let (mut socket, _) = connect_async(format!("ws://{addr}")).await.unwrap();
    let mut sent = 0;
    assert_eq!(
        replay_clip(&mut socket, &vec![12; 24000], &mut sent)
            .await
            .unwrap(),
        "Zwraca całą tabelę."
    );
    assert_eq!(sent, 1000);
    server.await.unwrap();
}

#[test]
fn script_guard_preserves_evidence_and_commit_order_across_late_arrivals() {
    let mut c = Captions {
        languages: vec!["pl".into(), "en".into()],
        ..Default::default()
    };
    c.insert(1700, 1, "बताओंगे");
    c.insert(1000, 0, "あの");
    c.insert(1800, 1, "W tekście jest 東京 i Berlin.");
    c.insert(1900, 1, "これはテストです。よろしくお願いします。");
    c.insert(1920, 1, "The next stop is 東京.");
    c.insert(1950, 1, "東京 is the next stop.");
    let rows = c.turns();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].turn_id, 1);
    assert!(rows.iter().all(|r| !r.visible().is_empty()));
    c.insert(2100, 0, "모두");
    assert_eq!(c.filtered[&(2100, 0)], "모두");
    c.partial.insert((0, "draft".into()), "모두".into());
    assert!(c.preview().is_empty());
    assert_eq!(c.transcript().lines().count(), 4);
    assert_eq!(c.turns().len(), 4);
    c.languages.push("ja".into());
    c.insert(2000, 1, "あの");
    assert!(c.transcript().ends_with("あの"));
}

#[test]
fn short_kana_prefix_at_a_segment_break_keeps_the_spoken_words() {
    let mut c = Captions {
        languages: vec!["pl".into(), "en".into()],
        ..Default::default()
    };
    let mixed = "して  inne rzeczy";
    c.partial.insert((0, "draft".into()), mixed.into());
    assert_eq!(c.preview(), "Ja · inne rzeczy");
    c.partial.clear();
    c.insert(1000, 0, mixed);
    let rows = c.turns();
    assert_eq!(rows[0].raw_text, mixed);
    assert_eq!(rows[0].visible(), "inne rzeczy");
    assert_eq!(rows[0].correction.as_ref().unwrap().heard, "して");
    for (i, text) in [
        "して inne rzeczy",
        "東京  inne rzeczy",
        "して  inne 東京",
        "して  1 2",
        "して  jedno",
    ]
    .iter()
    .enumerate()
    {
        c.insert(2000 + i as u64, 0, text);
        assert!(c.transcript().ends_with(text));
    }
    c.languages.push("ja".into());
    c.insert(3000, 0, mixed);
    assert!(c.transcript().ends_with(mixed));
}

#[test]
fn hint_continuity_after_early_overlap() {
    let mut c = Captions::default();
    c.insert(1000, 1, "The report is due tomorrow.");
    c.spans.insert((1000, 1), (11000, 8800));
    c.last_mic_ms = Some(3500);
    assert!(!c.interrupted());
    c.last_mic_ms = Some(10300);
    assert!(c.interrupted());
    c.last_mic_ms = Some(11600);
    assert!(c.interrupted());
}

#[test]
fn simultaneous_drafts_hide_only_the_duplicate_and_preserve_both_finals() {
    let mut c = Captions {
        offset_ms: 5000,
        ..Default::default()
    };
    let mic = (0, "a".to_string());
    c.partial
        .insert((1, "b".into()), "We need to book a meeting room".into());
    c.partial.insert(mic.clone(), "BOOK a meeting room.".into());
    assert!(!c.preview().contains("Ja ·"));
    c.partial
        .insert(mic, "Book a meeting room tomorrow.".into());
    assert!(
        c.preview()
            .starts_with("Ja · Book a meeting room tomorrow.\n")
    );
    assert_eq!(c.partial.len(), 2);
    c.spans.insert((2000, 0), (3000, 500));
    c.spans.insert((1000, 1), (4000, 2200));
    c.insert(2000, 0, "Yes");
    c.insert(1000, 1, "Are we ready?");
    let turns = c.turns();
    assert_eq!(turns[0].turn_id, 2);
    let span = turns[0].span.unwrap();
    assert_eq!((span.start, span.end, span.source), (6000, 9000, 1));
    assert_eq!(turns[1].span.unwrap().start, 7000);
}

#[tokio::test]
async fn live_stream_updates_noise_reduction_on_mic_only_and_skips_boost_only_updates() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (ack_tx, mut ack_rx) = mpsc::unbounded_channel();
    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        let mut updates = Vec::new();
        while let Some(Ok(msg)) = ws.next().await {
            if let Message::Text(text) = msg {
                let value: Value = serde_json::from_str(&text).unwrap();
                if value["type"] == "session.update" {
                    let input = &value["session"]["audio"]["input"];
                    if updates.len() == 3 {
                        assert_eq!(input["transcription"]["delay"], "minimal");
                    }
                    updates.push(input.get("noise_reduction").cloned());
                    ws.send(Message::text(json!({"type":"session.updated"}).to_string()))
                        .await
                        .unwrap();
                    let _ = ack_tx.send(());
                }
            }
        }
        updates
    });
    let (socket, _) = connect_async(format!("ws://{addr}")).await.unwrap();
    let (tx, mut rx) = mpsc::channel(1);
    let (updates_tx, updates_rx) = tokio::sync::watch::channel(config());
    let feed = Feed::default();
    let dir = tempfile::tempdir().unwrap();
    let client = tokio::spawn(async move {
        stream(socket, 0, &mut rx, &feed, dir.path(), updates_rx)
            .await
            .unwrap();
    });
    // Establish a deterministic baseline once stream() is polling.
    updates_tx.send_modify(|s| s.languages.push("de".into()));
    timeout(Duration::from_secs(2), ack_rx.recv())
        .await
        .unwrap()
        .unwrap();
    // Boost-only change must not send a WebSocket session.update; pump two
    // silent packets through the capacity-1 channel so stream() runs its loop.
    updates_tx.send_modify(|s| s.mic_boost = true);
    for ms in [0, 50] {
        tx.send(Packet {
            source: 0,
            ms,
            pcm: vec![0; 1200],
        })
        .await
        .unwrap();
    }
    updates_tx.send_modify(|s| s.noise_reduction = NoiseReduction::NearField);
    timeout(Duration::from_secs(2), ack_rx.recv())
        .await
        .unwrap()
        .unwrap();
    // Turning it back Off sends explicit null.
    updates_tx.send_modify(|s| s.noise_reduction = NoiseReduction::Off);
    timeout(Duration::from_secs(2), ack_rx.recv())
        .await
        .unwrap()
        .unwrap();
    updates_tx.send_modify(|s| s.delay = "minimal".into());
    timeout(Duration::from_secs(2), ack_rx.recv())
        .await
        .unwrap()
        .unwrap();
    drop(tx);
    client.await.unwrap();
    let seen = server.await.unwrap();
    assert_eq!(seen.len(), 4);
    assert!(matches!(seen[0], None | Some(Value::Null)));
    assert_eq!(
        &seen[1..3],
        &[Some(json!({"type": "near_field"})), Some(Value::Null)]
    );

    // System audio (source = 1) must ignore noise_reduction and mic_boost changes.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (ack_tx, mut ack_rx) = mpsc::unbounded_channel();
    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        let mut updates = Vec::new();
        while let Some(Ok(msg)) = ws.next().await {
            if let Message::Text(text) = msg {
                let value: Value = serde_json::from_str(&text).unwrap();
                if value["type"] == "session.update" {
                    let input = &value["session"]["audio"]["input"];
                    updates.push((
                        input["transcription"]["languages"].clone(),
                        input.get("noise_reduction").cloned(),
                    ));
                    ws.send(Message::text(json!({"type":"session.updated"}).to_string()))
                        .await
                        .unwrap();
                    let _ = ack_tx.send(());
                }
            }
        }
        updates
    });
    let (socket, _) = connect_async(format!("ws://{addr}")).await.unwrap();
    let (tx, mut rx) = mpsc::channel(8);
    let (updates_tx, updates_rx) = tokio::sync::watch::channel(config());
    let feed = Feed::default();
    let dir = tempfile::tempdir().unwrap();
    let client = tokio::spawn(async move {
        stream(socket, 1, &mut rx, &feed, dir.path(), updates_rx)
            .await
            .unwrap();
    });
    updates_tx.send_modify(|s| s.languages.push("de".into()));
    timeout(Duration::from_secs(2), ack_rx.recv())
        .await
        .unwrap()
        .unwrap();
    updates_tx.send_modify(|s| {
        s.mic_boost = true;
        s.noise_reduction = NoiseReduction::FarField;
    });
    tokio::task::yield_now().await;
    updates_tx.send_modify(|s| s.languages.push("fr".into()));
    timeout(Duration::from_secs(2), ack_rx.recv())
        .await
        .unwrap()
        .unwrap();
    drop(tx);
    client.await.unwrap();
    assert_eq!(
        server.await.unwrap(),
        vec![
            (json!(["pl", "en", "de"]), None),
            (json!(["pl", "en", "de", "fr"]), None),
        ]
    );
}

#[tokio::test]
async fn pre_start_noise_reduction_off_sends_explicit_null() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (ack_tx, mut ack_rx) = mpsc::unbounded_channel();
    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        let mut updates = Vec::new();
        while let Some(Ok(msg)) = ws.next().await {
            if let Message::Text(text) = msg {
                let value: Value = serde_json::from_str(&text).unwrap();
                if value["type"] == "session.update" {
                    let input = &value["session"]["audio"]["input"];
                    updates.push((
                        input.get("noise_reduction").is_some(),
                        input["noise_reduction"].clone(),
                    ));
                    ws.send(Message::text(json!({"type":"session.updated"}).to_string()))
                        .await
                        .unwrap();
                    let _ = ack_tx.send(());
                }
            }
        }
        updates
    });
    let (socket, _) = connect_async(format!("ws://{addr}")).await.unwrap();
    let (tx, mut rx) = mpsc::channel(8);
    let mut start = config();
    start.noise_reduction = NoiseReduction::NearField;
    let (updates_tx, updates_rx) = tokio::sync::watch::channel(start);
    // Switch to Off before stream() starts polling so applied begins as None.
    updates_tx.send_modify(|s| s.noise_reduction = NoiseReduction::Off);
    let feed = Feed::default();
    let dir = tempfile::tempdir().unwrap();
    let client = tokio::spawn(async move {
        stream(socket, 0, &mut rx, &feed, dir.path(), updates_rx)
            .await
            .unwrap();
    });
    timeout(Duration::from_secs(2), ack_rx.recv())
        .await
        .unwrap()
        .unwrap();
    drop(tx);
    client.await.unwrap();
    assert_eq!(server.await.unwrap(), vec![(true, Value::Null)]);
}

#[test]
fn suppressed_silence_does_not_lower_gate_before_boost() {
    for boost in [false, true] {
        let mut gate = Gate::new(true);
        for i in 0..430 {
            let value = match i {
                0..10 => 35,
                10..410 => 0,
                410..429 => 65,
                _ => 500,
            };
            let sent = gate.push(
                Packet {
                    source: 0,
                    ms: i * 50,
                    pcm: vec![value; 1200],
                },
                boost,
            );
            assert_eq!(sent.is_some(), i == 429);
        }
    }
}

#[test]
fn live_corrections_of_a_resumed_meeting_survive_stop_and_reopen() {
    use crate::{
        quality::{Action, Archive, capture},
        store::{self, Correction, TranscriptTurn},
    };
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let first =
        "[00:01] Ja · We ordred fish\r\n[00:03] Ada · My own words\r\n[00:05] Ada · Riice too";
    std::fs::write(dir.join("transcript.txt"), first).unwrap();
    let mut rows = TranscriptTurn::legacy(first);
    rows[1].raw_text = "My on words".into();
    rows[1].display_text = "My on words".into();
    rows[1].manual_edit = Some("My own words".into());
    store::save_turns(dir, &rows).unwrap();
    let mut settings = config();
    settings.model = "whisper".into();
    // The first recording has been indexed.
    let c = Captions::resume(first.into(), 0);
    c.lock().unwrap().prefix_turns = rows.clone();
    capture(dir, &c.lock().unwrap(), "audio.flac", &settings).unwrap();

    let feed = Captions::resume(first.into(), 10_000);
    let mut c = feed.lock().unwrap();
    c.prefix_turns = store::document(dir).unwrap().turns;
    c.insert(1000, 1, "Delivry on Friday");
    c.insert(3000, 1, "Untouched");
    let fix = |row: &TranscriptTurn, heard: &str, likely: &str| {
        let mut row = row.clone();
        row.display_text = row.raw_text.replace(heard, likely);
        row.correction = Some(Correction {
            vocabulary: false,
            heard: heard.into(),
            likely: likely.into(),
            reason: "clip".into(),
            confidence: 1.,
            source: "memory".into(),
        });
        row
    };
    let raw = c.transcript();
    let turns = c.turns();
    let changes = [
        fix(&turns[0], "ordred", "ordered"),
        fix(&turns[1], "on", "won"),
        fix(&turns[3], "Delivry", "Delivery"),
    ];
    c.correct_words(dir, &changes).unwrap();
    c.correct_words(dir, &[fix(&turns[2], "Riice", "Rice")])
        .unwrap();
    let text = c.transcript();
    assert!(text.starts_with(
        "[00:01] Ja · We ordered fish\r\n[00:03] Ada · My own words\r\n[00:05] Ada · Rice too"
    ));
    assert!(text.contains("Delivery on Friday"));
    // Text and rows agree on disk while the recording runs.
    // An indexed transcript uses one line ending throughout.
    let lines = |s: &str| s.replace("\r\n", "\n");
    let check = |text: &str| {
        let doc = store::document(dir).unwrap();
        assert_eq!(lines(&doc.transcript), lines(text));
        let raw = doc
            .turns
            .iter()
            .map(|r| r.raw_text.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            raw,
            [
                "We ordred fish",
                "My on words",
                "Riice too",
                "Delivry on Friday",
                "Untouched"
            ]
        );
        let manual = doc
            .turns
            .iter()
            .map(|r| r.manual_edit.is_some())
            .collect::<Vec<_>>();
        assert_eq!(manual, [false, true, false, false, false]);
        doc
    };
    check(&text);

    // Stop, then reopen.
    capture(dir, &c, "audio-0002.flac", &settings).unwrap();
    drop(c);
    store::save(
        dir,
        &store::Meeting {
            private_meeting: false,
            id: "20250102030405006".into(),
            title: String::new(),
            language: "en".into(),
            duration: 14_000,
            context: String::new(),
            manual: String::new(),
            ..Default::default()
        },
    )
    .unwrap();
    store::export(dir).unwrap();
    let doc = check(&text);
    assert_eq!(doc.turns[0].correction.as_ref().unwrap().heard, "ordred");
    let original = std::fs::read_to_string(dir.join("transcript-original.txt")).unwrap();
    assert_eq!(original, raw);
    let mut archive = Archive::load(dir, &text, 14_000, "en").unwrap();
    let view = archive.view();
    assert_eq!(view["undo"], true);
    assert_eq!(view["rows"][0]["manual"], false, "{view}");
    assert_eq!(view["rows"][0]["repaired"], false);
    assert_eq!(view["rows"][0]["original"], "We ordred fish");

    // One Undo restores what recognition produced and keeps the user's edit.
    let before = archive.clone();
    archive.edit(Action::Undo).unwrap();
    archive.commit(dir, &before, &text).unwrap();
    let doc = check(&raw);
    assert!(doc.turns.iter().all(|r| r.correction.is_none()));
    let ids = |rows: &[TranscriptTurn]| rows.iter().map(|r| r.turn_id).collect::<Vec<_>>();
    assert_eq!(ids(&doc.turns), ids(&turns));
}

#[test]
fn joined_manual_and_audio_edits_restore_physical_speech_at_stop() {
    use crate::{
        quality::{Action, Archive, capture},
        store,
    };
    for manual in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut c = joined_pair(dir);
        let mut row = c.turns()[1].clone();
        row.resegment.as_mut().unwrap().text = "alpha gamma".into();
        row.manual_edit = manual.then(|| "alpha gamma".into());
        row.correction = Some(store::Correction {
            heard: "beta".into(),
            likely: "alpha gamma".into(),
            confidence: 1.,
            vocabulary: false,
            reason: "repair".into(),
            source: "reinterpret".into(),
        });
        c.correct_words(dir, &[row]).unwrap();
        let mut settings = config();
        settings.model = "whisper".into();
        capture(dir, &c, "audio.wav", &settings).unwrap();
        let raw = "[00:00] Ada · alpha\n[00:03] Ada · beta";
        assert_eq!(
            std::fs::read(dir.join("transcript-original.txt")).unwrap(),
            raw.as_bytes()
        );
        let text = c.transcript();
        assert!(text.ends_with("alpha gamma"));
        let mut archive = Archive::load(dir, &text, 4000, "en").unwrap();
        let before = archive.clone();
        archive.edit(Action::Undo).unwrap();
        archive.commit(dir, &before, &text).unwrap();
        let doc = store::document(dir).unwrap();
        assert_eq!(doc.transcript, raw);
        assert!(
            doc.turns.iter().all(|r| r.resegment.is_none()
                && r.correction.is_none()
                && r.manual_edit.is_none())
        );
    }
}

fn joined_pair(dir: &std::path::Path) -> Captions {
    let mut c = Captions {
        audio_file: "audio.wav".into(),
        ..Default::default()
    };
    for (ms, text) in [(0, "alpha"), (3000, "beta")] {
        c.spans.insert((ms, 1), (ms + 800, 600));
        c.insert(ms, 1, text);
        c.matches.insert((ms, 1), "Ada".into());
    }
    let mut rows = c.turns();
    for (row, text) in rows.iter_mut().zip(["", "alpha beta"]) {
        row.resegment = Some(crate::store::Resegmentation {
            group: vec![1, 2],
            text: text.into(),
        });
    }
    c.correct_words(dir, &rows).unwrap();
    assert!(c.turns()[0].hidden());
    c
}

#[test]
fn manual_join_survives_interruption_redecode_and_speaker_changes() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut c = joined_pair(dir);
    let mut edited = c.turns()[1].clone();
    edited.manual_edit = Some("alpha gamma".into());
    c.correct_words(dir, &[edited]).unwrap();
    let check = |c: &mut Captions| {
        let text = c.transcript();
        assert_eq!(text.matches("alpha gamma").count(), 1, "{text}");
        let current = c.turns();
        assert!(current[0].hidden());
        let last = current.last().unwrap();
        assert_eq!(last.manual_edit.as_deref(), Some("alpha gamma"));
        assert_eq!(last.resegment.as_ref().unwrap().group, [1, 2]);
        c.checkpoint(dir);
        let saved = crate::store::document(dir).unwrap();
        assert_eq!(saved.transcript, text);
        assert_eq!(saved.turns, current);
    };
    c.insert(1500, 0, "interrupt");
    check(&mut c);
    assert_eq!(c.turns().len(), 3);
    c.matches.insert((0, 1), "Ben".into());
    check(&mut c);
    c.matches.clear();
    check(&mut c);
    c.insert(3000, 1, "replacement");
    c.insert(0, 1, "replacement");
    check(&mut c);
    c.voices.separate = true;
    c.voices
        .extend(4000, vec![(0, 400, 1), (400, 800, 2)])
        .unwrap();
    check(&mut c);
}

#[test]
fn automatic_join_dissolves_on_lost_or_mixed_attribution() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    for case in ["generic", "others", "mixed"] {
        let mut c = joined_pair(dir);
        match case {
            "generic" => c.matches.clear(),
            "others" => c.matches.values_mut().for_each(|n| *n = "Others".into()),
            _ => {
                // Even matching Teams labels cannot resolve a mixed audio span.
                c.voices.separate = true;
                c.voices
                    .extend(4000, vec![(0, 400, 1), (400, 800, 2)])
                    .unwrap();
                assert!(c.turns()[0].mixed_voices);
            }
        }
        assert!(c.turns().iter().all(|r| r.resegment.is_none()), "{case}");
        let text = c.transcript();
        assert!(text.lines().next().unwrap().ends_with(" · alpha"), "{text}");
        assert!(text.ends_with(" · beta"), "{text}");
        c.checkpoint(dir);
        let doc = crate::store::document(dir).unwrap();
        assert_eq!(doc.transcript, text);
        assert!(
            doc.turns
                .iter()
                .all(|r| r.resegment.is_none() && r.manual_edit.is_none())
        );
    }
}

#[test]
fn joined_pair_dissolves_on_diarization_or_late_interruption() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut c = joined_pair(dir);
    c.matches.clear();
    c.voices
        .extend(4000, vec![(0, 800, 1), (3000, 3800, 2)])
        .unwrap();
    let text = c.transcript();
    assert!(
        text.contains("1 (?) · alpha") && text.contains("2 (?) · beta"),
        "{text}"
    );
    assert!(c.turns().iter().all(|r| r.resegment.is_none()));
    c.checkpoint(dir);
    assert!(c.turns.values().all(|r| r.resegment.is_none()));
    let mut c = joined_pair(dir);
    c.insert(1500, 0, "interrupt");
    assert_eq!(
        c.transcript(),
        "[00:00] Ada · alpha\n[00:01] Ja · interrupt\n[00:03] Ada · beta"
    );
    assert!(c.turns.values().all(|r| r.resegment.is_none()));
}

#[test]
fn joined_speaker_rename_and_trimmed_hidden_line_survive_reload() {
    use crate::{quality, store};
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut c = joined_pair(dir);
    c.correct(dir, 1, c.transcript().lines().nth(1).unwrap(), "Ben")
        .unwrap();
    let text = c.transcript();
    assert_eq!(text, "[00:00] Ben · \n[00:03] Ben · alpha beta");
    let mut settings = config();
    settings.model = "whisper".into();
    quality::capture(dir, &c, "audio.wav", &settings).unwrap();
    store::save(
        dir,
        &store::Meeting {
            private_meeting: false,
            id: "20250102030405006".into(),
            title: String::new(),
            language: "en".into(),
            duration: 4000,
            context: String::new(),
            manual: String::new(),
            ..Default::default()
        },
    )
    .unwrap();
    let trimmed = text.replace(" · \n", " ·\n");
    std::fs::write(dir.join("transcript.txt"), &trimmed).unwrap();
    let doc = store::export(dir).unwrap();
    assert!(doc.turns[0].hidden() && doc.turns[0].manual_edit.is_none());
    let renamed = store::correct_saved(dir, 1, trimmed.lines().nth(1).unwrap(), "Eva").unwrap();
    quality::remember_speaker(dir, &trimmed, 1, &renamed).unwrap();
    assert_eq!(renamed, "[00:00] Eva ·\n[00:03] Eva · alpha beta");
    assert!(
        std::fs::read_to_string(dir.join("Minuta.md"))
            .unwrap()
            .contains("Eva · alpha beta")
    );
    let mut archive = quality::Archive::load(dir, &renamed, 4000, "en").unwrap();
    archive.edit(quality::Action::Undo).unwrap();
    assert_eq!(
        archive.replay_document().0,
        "[00:00] Eva · alpha\n[00:03] Eva · beta"
    );
}

#[test]
fn resegment_live_stop_export_audio_and_atomic_undo() {
    use crate::{
        quality::{Action, Archive, capture},
        store,
    };
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let file = "audio.wav";
    let mut wav = hound::WavWriter::create(dir.join(file), crate::audio::SPEC).unwrap();
    for ms in 0..1800 {
        let value: i16 = match ms {
            0..800 => 10,
            800..1000 => 99,
            _ => 20,
        };
        for _ in 0..24 {
            wav.write_sample(0i16).unwrap();
            wav.write_sample(value).unwrap();
        }
    }
    wav.finalize().unwrap();
    let feed = Captions::resume(String::new(), 0);
    let mut c = feed.lock().unwrap();
    c.audio_file = file.into();
    c.set_pair("Ada").unwrap();
    for (start, end, text) in [
        (0, 500, "dalsza"),
        (400, 800, "krawędź,"),
        (1000, 1800, "ta od nas"),
    ] {
        c.spans.insert((start, 1), (end, 400));
        c.insert(start, 1, text);
    }
    c.checkpoint(dir);
    let original = c.transcript();
    let before = c.turns();
    let mut rows = before.clone();
    for (row, text) in rows.iter_mut().zip(["", "dalsza krawędź, ta od nas", ""]) {
        row.resegment = Some(store::Resegmentation {
            group: vec![1, 2, 3],
            text: text.into(),
        });
    }
    let blocker = dir.join("turns.tmp");
    std::fs::create_dir(&blocker).unwrap();
    assert!(c.correct_words(dir, &rows).is_err());
    assert_eq!(c.turns(), before);
    let disk = store::document(dir).unwrap();
    assert_eq!(disk.transcript, original);
    assert_eq!(disk.turns, before);
    std::fs::remove_dir(&blocker).unwrap();
    c.correct_words(dir, &rows).unwrap();
    let text = c.transcript();
    assert_eq!(text.lines().count(), 3);
    assert_eq!(store::document(dir).unwrap().turns, rows);
    drop(c);
    let expected = [vec![10; 19200], vec![20; 19200]].concat();
    let clip =
        |active| Archive::selected_audio(dir, 1, &rows[1], active, &mut String::new()).unwrap();
    assert_eq!(clip(Some((file.into(), feed.clone()))), expected);
    let mut settings = config();
    settings.model = "whisper".into();
    capture(dir, &feed.lock().unwrap(), file, &settings).unwrap();
    store::save(
        dir,
        &store::Meeting {
            private_meeting: false,
            id: "20250102030405006".into(),
            title: String::new(),
            language: "pl".into(),
            duration: 1800,
            context: String::new(),
            manual: String::new(),
            ..Default::default()
        },
    )
    .unwrap();
    let doc = store::export(dir).unwrap();
    assert_eq!(doc.turns, rows);
    assert_eq!(clip(None), expected);
    let projected = text.lines().nth(1).unwrap();
    assert_eq!(store::dialogue(&text, &rows), projected);
    assert_eq!(crate::notes::speech(&text, &rows), projected);
    assert_eq!(
        crate::notes::timed_speech(&text, &rows, 0),
        "[00:00–00:01] Ada · dalsza\n[00:00–00:01] Ada · krawędź,\n[00:01–00:02] Ada · ta od nas"
    );
    let md = std::fs::read_to_string(dir.join("Minuta.md")).unwrap();
    assert_eq!(md.matches("[00:00]").count(), 1, "{md}");
    assert!(md.contains("dalsza krawędź, ta od nas"));
    let mut archive = Archive::load(dir, &text, 1800, "pl").unwrap();
    assert_eq!(archive.view()["rows"].as_array().unwrap().len(), 1);
    assert_eq!(archive.view()["rows"][0]["line_index"], 1);
    assert_eq!(archive.view()["undo"], true);
    // Resuming and stopping a second time consumes the recording snapshot.
    // The overlay still carries all the information for the same Undo.
    let resumed = Captions::resume(text.clone(), 1800);
    resumed.lock().unwrap().prefix_turns = doc.turns.clone();
    capture(dir, &resumed.lock().unwrap(), "audio-0002.wav", &settings).unwrap();
    archive = Archive::load(dir, &text, 1800, "pl").unwrap();
    assert_eq!(archive.view()["undo"], true);
    let saved = archive.clone();
    archive.edit(Action::Undo).unwrap();
    std::fs::create_dir(&blocker).unwrap();
    assert!(archive.commit(dir, &saved, &text).is_err());
    assert_eq!(store::document(dir).unwrap().turns, rows);
    assert_eq!(std::fs::read_to_string(dir.join("Minuta.md")).unwrap(), md);
    std::fs::remove_dir(&blocker).unwrap();
    archive.commit(dir, &saved, &text).unwrap();
    let restored = store::document(dir).unwrap();
    assert_eq!(restored.transcript, original);
    let mut expected = before;
    expected[1]
        .prior_evidence
        .push("dalsza krawędź, ta od nas".into());
    expected[1].prior_groups.insert(0, vec![1, 2, 3]);
    assert_eq!(restored.turns, expected);
    assert_eq!(
        std::fs::read(dir.join("transcript-original.txt")).unwrap(),
        original.as_bytes()
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("Minuta.md"))
            .unwrap()
            .matches("[00:")
            .count(),
        3
    );
}

#[test]
fn failed_live_correction_leaves_the_feed_unchanged() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let feed = Captions::resume("[00:01] Ada · Riice".into(), 5000);
    let mut c = feed.lock().unwrap();
    let before = (c.transcript(), c.turns());
    let mut row = before.1[0].clone();
    row.display_text = "Rice".into();
    // A directory in the transcript's place makes saving fail.
    std::fs::create_dir(dir.join("transcript.txt")).unwrap();
    assert!(c.correct_words(dir, std::slice::from_ref(&row)).is_err());
    assert_eq!((c.transcript(), c.turns()), before);
    std::fs::remove_dir(dir.join("transcript.txt")).unwrap();
    c.correct_words(dir, &[row]).unwrap();
    assert_eq!(c.transcript(), "[00:01] Ada · Rice");
}

#[test]
fn live_correction_saved_without_its_rows_is_taken_back() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let feed = Captions::resume("[00:01] Ada · Riice".into(), 5000);
    let mut c = feed.lock().unwrap();
    c.insert(1000, 1, "Delivry on Friday");
    let mut rows = c.turns();
    rows[0].display_text = "Rice".into();
    rows[1].display_text = "Delivery on Friday".into();

    // Only the rows fail to save, with and without an earlier transcript.
    let blocker = dir.join("turns.tmp");
    std::fs::create_dir(&blocker).unwrap();
    assert!(c.correct_words(dir, &rows).is_err());
    assert!(!dir.join("transcript.txt").exists());
    std::fs::remove_dir(&blocker).unwrap();
    c.flush(dir).unwrap();
    let text = c.transcript();
    std::fs::create_dir(&blocker).unwrap();
    assert!(c.correct_words(dir, &rows).is_err());
    assert_eq!(c.transcript(), text);

    let doc = crate::store::document(dir).unwrap();
    assert_eq!(doc.transcript, text);
    assert!(text.contains("Riice") && text.contains("Delivry"));
    assert!(doc.turns.iter().all(|r| r.manual_edit.is_none()));

    std::fs::remove_dir(&blocker).unwrap();
    c.correct_words(dir, &rows).unwrap();
    let doc = crate::store::document(dir).unwrap();
    assert!(doc.transcript.contains("Rice") && doc.transcript.contains("Delivery"));
    assert!(doc.turns.iter().all(|r| r.manual_edit.is_none()));
}

#[tokio::test]
async fn private_command_keeps_only_complete_short_pcm_even_if_initial_recognition_fails() {
    for (samples, retain, incomplete, expected) in [
        (4800, true, false, true),
        (4800, false, false, false),
        (4800, true, true, false),
        (720001, true, false, false),
    ] {
        let (sender, packets) = tokio::sync::mpsc::channel(2);
        sender
            .send(crate::audio::Packet {
                source: 0,
                ms: 0,
                pcm: vec![31; samples],
            })
            .await
            .unwrap();
        sender
            .send(crate::audio::Packet {
                source: 0,
                ms: 200,
                pcm: vec![47; 1200],
            })
            .await
            .unwrap();
        drop(sender);
        let audio = crate::audio::PrivateAudio {
            packets,
            incomplete: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(incomplete)),
        };
        let mut settings = config();
        settings.model = crate::cohere::ID.into();
        let feed = Feed::default();
        let (result, clip) = dictate(audio, settings, &feed, None, retain).await;
        assert!(result.is_err());
        assert_eq!(clip.is_some(), expected);
        if let Some(clip) = clip {
            assert_eq!(clip, [vec![31; samples], vec![47; 1200]].concat());
        }
    }
}

/// Computer speech from the first sample: 500 ms at each level, then a pause.
fn spoken(levels: &[i16]) -> Vec<[f32; 2]> {
    levels
        .iter()
        .flat_map(|&level| {
            let voice = f32::from(level) / f32::from(i16::MAX);
            std::iter::repeat_n([0., voice], 12_000).chain(std::iter::repeat_n([0.; 2], 24_000))
        })
        .collect()
}

fn assert_wav(path: &std::path::Path, frames: &[[f32; 2]]) {
    let wav = hound::WavReader::open(path).unwrap();
    let saved = wav.into_samples::<i16>().map(|s| s.unwrap());
    let expected = frames
        .iter()
        .flatten()
        .map(|s| (s * f32::from(i16::MAX)).round() as i16);
    assert!(saved.eq(expected), "the recording changed");
}

type Opener = tokio::sync::watch::Sender<bool>;
fn gate() -> (Opener, tokio::sync::watch::Receiver<bool>) {
    tokio::sync::watch::channel(false)
}
async fn passed(gate: &mut tokio::sync::watch::Receiver<bool>) {
    timeout(Duration::from_secs(20), gate.wait_for(|open| *open))
        .await
        .expect("the test never got there")
        .unwrap();
}

struct Take {
    dir: tempfile::TempDir,
    feed: Feed,
    settings: Settings,
}
impl Take {
    fn new(model: &str) -> Self {
        let settings = Settings {
            model: model.into(),
            adaptive: true,
            voices: false,
            ..config()
        };
        Self {
            dir: tempfile::tempdir().unwrap(),
            feed: Feed::default(),
            settings,
        }
    }
    /// Record and stop. `begin` passes before the first packet, `stopped` opens
    /// once the last one is out and the recording has ended.
    async fn record(
        &self,
        frames: &[[f32; 2]],
        lane: Lane,
        engine: Option<crate::cohere::Engine>,
        begin: Option<tokio::sync::watch::Receiver<bool>>,
        stopped: Option<Opener>,
    ) {
        let (additions, receiver) = mpsc::unbounded_channel();
        additions.send(vec![(1, lane)]).ok().unwrap();
        self.feed.lock().unwrap().connected = [false, true];
        let (tx, rx) = std::sync::mpsc::sync_channel(240);
        let (_updates, settings) = tokio::sync::watch::channel(self.settings.clone());
        let worker = tokio::spawn(run(
            receiver,
            rx.into(),
            self.feed.clone(),
            self.dir.path().to_owned(),
            settings,
            Default::default(),
            engine,
        ));
        if let Some(mut begin) = begin {
            passed(&mut begin).await;
        }
        let (path, audio) = (self.wav(), frames.to_vec());
        tokio::task::spawn_blocking(move || crate::audio::record_frames(&path, &audio, tx))
            .await
            .unwrap()
            .unwrap();
        if let Some(stopped) = stopped {
            stopped.send_replace(true);
        }
        // Above the 15 s limit for remote lanes and far below the local one.
        timeout(Duration::from_secs(25), worker)
            .await
            .expect("Stop must not hang")
            .unwrap();
        assert_wav(&self.wav(), frames);
        let c = self.feed.lock().unwrap();
        assert_eq!((c.connected, c.starting), ([false; 2], [false; 2]));
    }
    fn wav(&self) -> PathBuf {
        self.dir.path().join("audio.wav")
    }
    fn heard(&self) -> Vec<(u64, String)> {
        let c = self.feed.lock().unwrap();
        c.lines.iter().map(|(k, v)| (k.0, v.clone())).collect()
    }
}

/// All three phrases in order, the first from the very first packet. Later ones
/// may include up to 400 ms of the preceding pause.
fn assert_phrases(heard: &[(u64, String)]) {
    let texts: Vec<_> = heard.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(texts, ["Phrase 3.", "Phrase 6.", "Phrase 9."]);
    for ((ms, _), spoken) in heard.iter().zip([0, 1500, 3000]) {
        assert!((spoken.max(400) - 400..=spoken).contains(ms), "{heard:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn speech_before_a_slow_local_model_is_transcribed_from_the_first_packet() {
    let take = Take::new(crate::cohere::ID);
    // The model is ready only after Stop.
    let (stopped, ready) = gate();
    let load = vec![(Some(ready), true)];
    let (engine, running) = crate::cohere::mock::engine(&take.feed, take.dir.path(), load);
    let frames = spoken(&[3000, 6000, 9000]);
    take.record(&frames, Lane::Local, Some(engine), None, Some(stopped))
        .await;
    assert_phrases(&take.heard());
    assert_eq!(take.feed.lock().unwrap().warning(), None);
    assert_eq!(running.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_local_model_keeps_the_recording_and_says_what_to_do() {
    let take = Take::new(crate::cohere::ID);
    let load = vec![(None, false)];
    let (engine, _) = crate::cohere::mock::engine(&take.feed, take.dir.path(), load);
    timeout(Duration::from_secs(20), async {
        while take.feed.lock().unwrap().warning().is_none() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let notice = take.feed.lock().unwrap().warning().unwrap();
    assert!(notice.contains("Audio recording continues") && notice.contains("cohere.ps1"));
    take.record(&spoken(&[3000]), Lane::Local, Some(engine), None, None)
        .await;
    assert!(take.heard().is_empty());
    assert!(take.feed.lock().unwrap().warning().is_some());

    // One failed load does not cost the phrase that was waiting for it.
    let take = Take::new(crate::cohere::ID);
    let (stopped, ready) = gate();
    let loads = vec![(Some(ready), false), (None, true)];
    let (engine, _) = crate::cohere::mock::engine(&take.feed, take.dir.path(), loads);
    let frames = spoken(&[3000, 6000, 9000]);
    take.record(&frames, Lane::Local, Some(engine), None, Some(stopped))
        .await;
    assert_phrases(&take.heard());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_abandons_a_model_that_never_loads() {
    async fn ended(loads: &std::sync::atomic::AtomicUsize) {
        timeout(Duration::from_secs(20), async {
            while loads.load(std::sync::atomic::Ordering::SeqCst) > 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the load must end with the recording")
    }
    let (_never, closed) = gate();
    let load = || vec![(Some(closed.clone()), true)];
    // Nothing was said, so nothing waits for the model.
    let take = Take::new(crate::cohere::ID);
    let (engine, loads) = crate::cohere::mock::engine(&take.feed, take.dir.path(), load());
    let (tx, rx) = (spoken(&[0]), Some(engine));
    take.record(&tx, Lane::Local, rx, None, None).await;
    ended(&loads).await;

    // A phrase is waiting. The limit after Stop ends the wait and the load.
    let feed = Feed::default();
    let (engine, loads) = crate::cohere::mock::engine(&feed, take.dir.path(), load());
    let (tx, mut rx) = mpsc::channel(LANE_PACKETS);
    for n in 0..30 {
        let pcm = vec![if n < 10 { 3000 } else { 0 }; 1200];
        let packet = Packet {
            source: 1,
            ms: n * 50,
            pcm,
        };
        tx.send(packet).await.unwrap();
    }
    drop(tx);
    let mut jobs = tokio::task::JoinSet::new();
    let (lane, dir) = (feed.clone(), take.dir.path().to_owned());
    jobs.spawn(async move {
        let _ = crate::cohere::stream(1, &mut rx, &lane, &dir, engine, true).await;
    });
    drain(jobs, Duration::from_millis(100), &feed).await;
    assert!(feed.lock().unwrap().warning().is_some());
    ended(&loads).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_next_recording_reuses_the_loaded_model_and_nothing_else() {
    use std::sync::atomic::Ordering::SeqCst;
    let warm = crate::cohere::Warm::default();
    let first = Take::new(crate::cohere::ID);
    let load = || vec![(None, true)];
    let (engine, _, loads) =
        crate::cohere::mock::launch(&warm, &first.feed, first.dir.path(), load());
    first
        .record(
            &spoken(&[3000]),
            Lane::Local,
            Some(engine.clone()),
            None,
            None,
        )
        .await;
    first.feed.lock().unwrap().error = Some("Storage error".into());
    warm.park(engine);
    assert!(warm.parked());

    let second = Take::new(crate::cohere::ID);
    let (engine, _, unused) =
        crate::cohere::mock::launch(&warm, &second.feed, second.dir.path(), load());
    assert!(
        !warm.parked(),
        "one worker is never shared by two recordings"
    );
    second
        .record(
            &spoken(&[6000]),
            Lane::Local,
            Some(engine.clone()),
            None,
            None,
        )
        .await;
    assert_eq!((loads.load(SeqCst), unused.load(SeqCst)), (1, 0));
    let texts = |t: &Take| t.heard().into_iter().map(|(_, s)| s).collect::<Vec<_>>();
    assert_eq!(texts(&first), ["Phrase 3."]);
    assert_eq!(texts(&second), ["Phrase 6."]);
    assert_eq!(second.feed.lock().unwrap().warning(), None);

    // The process died while it was idle. The next recording loads again.
    engine.break_worker().await;
    warm.park(engine);
    let third = Take::new(crate::cohere::ID);
    let (engine, ..) = crate::cohere::mock::launch(&warm, &third.feed, third.dir.path(), load());
    third
        .record(&spoken(&[9000]), Lane::Local, Some(engine), None, None)
        .await;
    assert_eq!(texts(&third), ["Phrase 9."]);
    assert_eq!(third.feed.lock().unwrap().warning(), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recording_right_after_stop_joins_the_load_in_progress() {
    use std::sync::atomic::Ordering::SeqCst;
    let warm = crate::cohere::Warm::default();
    let (open, ready) = gate();
    let first = Take::new(crate::cohere::ID);
    let (engine, running, loads) = crate::cohere::mock::launch(
        &warm,
        &first.feed,
        first.dir.path(),
        vec![(Some(ready), true)],
    );
    first
        .record(&spoken(&[0]), Lane::Local, Some(engine.clone()), None, None)
        .await;
    warm.park(engine);
    let second = Take::new(crate::cohere::ID);
    let (engine, _, unused) =
        crate::cohere::mock::launch(&warm, &second.feed, second.dir.path(), vec![(None, true)]);
    let frames = spoken(&[3000, 6000, 9000]);
    second
        .record(&frames, Lane::Local, Some(engine), None, Some(open))
        .await;
    assert_phrases(&second.heard());
    assert!(first.heard().is_empty());
    assert_eq!((loads.load(SeqCst), unused.load(SeqCst)), (1, 0));
    assert_eq!(running.load(SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_idle_model_is_released_after_its_limit_or_for_another_recognizer() {
    async fn until(done: impl AsyncFn() -> bool) {
        timeout(Duration::from_secs(20), async {
            while !done().await {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
    }
    let dir = tempfile::tempdir().unwrap();
    let warm = crate::cohere::Warm::default();
    let launch = |ok| {
        let loads = vec![(None, ok)];
        crate::cohere::mock::launch(&warm, &Feed::default(), dir.path(), loads).0
    };
    let engine = launch(true);
    until(async || engine.loaded().await).await;
    warm.park_briefly(engine, Duration::from_millis(50));
    assert!(warm.parked());
    until(async || !warm.parked()).await;

    // An earlier expiry never ends the wait of a later recording.
    let engine = launch(true);
    until(async || engine.loaded().await).await;
    warm.park_briefly(engine, Duration::from_millis(50));
    let engine = launch(true);
    warm.park(engine);
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(warm.parked());
    warm.clear();
    assert!(!warm.parked());

    // There is nothing to keep after a failed load.
    warm.park(launch(false));
    until(async || !warm.parked()).await;
}

/// A provider that names each committed clip by its loudest sample.
async fn provider() -> (String, tokio::task::JoinHandle<usize>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("ws://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        let (mut peak, mut commits) = (0, 0);
        while let Some(Ok(message)) = ws.next().await {
            let Message::Text(text) = message else {
                continue;
            };
            let v: Value = serde_json::from_str(&text).unwrap();
            if let Some(audio) = v["audio"].as_str() {
                for sample in STANDARD.decode(audio).unwrap().as_chunks::<2>().0 {
                    peak = peak.max(i16::from_le_bytes(*sample));
                }
            } else {
                assert_eq!(v["type"], "input_audio_buffer.commit");
                commits += 1;
                let (id, text) = (commits.to_string(), format!("Phrase {}.", peak / 1000));
                peak = 0;
                for event in [
                    json!({"type":"input_audio_buffer.committed","item_id":id}),
                    json!({"type":"conversation.item.input_audio_transcription.completed","item_id":id,"transcript":text}),
                ] {
                    ws.send(Message::Text(event.to_string().into()))
                        .await
                        .unwrap();
                }
            }
        }
        commits
    });
    (address, server)
}

/// Dial results in order. The last one repeats. The gate opens with the first
/// call, and each result waits for the other gate if there is one.
fn dialer(
    results: Vec<LaneResult<String>>,
    wait: Option<tokio::sync::watch::Receiver<bool>>,
) -> (
    Dial,
    tokio::sync::watch::Receiver<bool>,
    Arc<std::sync::atomic::AtomicUsize>,
) {
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (called, first) = gate();
    let count = calls.clone();
    let results = Arc::new(results);
    let dial: Dial = Arc::new(move |_, _| {
        let n = count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        called.send_replace(true);
        let (results, wait) = (results.clone(), wait.clone());
        Box::pin(async move {
            if let Some(mut wait) = wait {
                let _ = wait.wait_for(|open| *open).await;
            }
            match &results[n.min(results.len() - 1)] {
                Ok(address) => Ok(connect_async(address).await.unwrap().0),
                Err(e) => Err(LaneError {
                    message: e.message.clone(),
                    retry: e.retry,
                }),
            }
        })
    });
    (dial, first, calls)
}
fn remote(dial: Dial) -> Lane {
    Lane::Remote(dial, std::time::Instant::now())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn speech_before_a_slow_connection_is_sent_in_order_after_a_retry() {
    let take = Take::new("gpt-live-transcribe");
    let (address, server) = provider().await;
    // The first handshake times out after the meeting has already ended.
    let (stopped, ready) = gate();
    let timeouts = Err(LaneError::transient("OpenAI is not responding."));
    let (dial, dialed, calls) = dialer(vec![timeouts, Ok(address)], Some(ready));
    let frames = spoken(&[3000, 6000, 9000]);
    take.record(&frames, remote(dial), None, Some(dialed), Some(stopped))
        .await;
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_phrases(&take.heard());
    // The connection notice goes away once nothing is missing.
    assert_eq!(take.feed.lock().unwrap().warning(), None);
    assert_eq!(server.await.unwrap(), 3);
    crate::diagnostics::flush();
    let log = std::fs::read_to_string(take.dir.path().join("app.log")).unwrap();
    let row: Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
    assert_eq!(row["event"]["kind"], "recognizer_ready");
    assert_eq!(row["event"]["ok"], true);
    assert!(row["event"]["recognizer_ready_ms"].is_u64());
    assert!(!log.contains("Phrase"));
}

// One thread and no await in between: the recording is over before the lane
// task runs for the first time.
#[tokio::test]
async fn stop_before_the_first_connection_attempt_still_retries_and_transcribes() {
    let take = Take::new("gpt-live-transcribe");
    let (address, server) = provider().await;
    let timeouts = Err(LaneError::transient("OpenAI is not responding."));
    let (dial, dialed, calls) = dialer(vec![timeouts, Ok(address)], None);
    let (additions, receiver) = mpsc::unbounded_channel();
    additions.send(vec![(1, remote(dial))]).ok().unwrap();
    let (tx, rx) = std::sync::mpsc::sync_channel(240);
    let frames = spoken(&[3000, 6000, 9000]);
    crate::audio::record_frames(&take.wav(), &frames, tx).unwrap();
    assert!(!*dialed.borrow());
    let (_updates, settings) = tokio::sync::watch::channel(take.settings.clone());
    let (feed, dir) = (take.feed.clone(), take.dir.path().to_owned());
    timeout(
        Duration::from_secs(25),
        run(
            receiver,
            rx.into(),
            feed,
            dir,
            settings,
            Default::default(),
            None,
        ),
    )
    .await
    .unwrap();
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_phrases(&take.heard());
    assert_eq!(take.feed.lock().unwrap().warning(), None);
    assert_wav(&take.wav(), &frames);
    assert_eq!(server.await.unwrap(), 3);

    // Without a connection there is one more attempt and then an honest notice.
    let feed = Feed::default();
    let (shutdown, mut stop) = tokio::sync::watch::channel(());
    drop(shutdown);
    let mut attempts = 0;
    let mut delay = Duration::ZERO;
    let offline = reconnect(
        || {
            attempts += 1;
            std::future::ready(Err::<(), _>(LaneError::transient("offline")))
        },
        &mut stop,
        &feed,
        1,
        &mut delay,
    );
    assert_eq!(offline.await, None);
    assert_eq!(attempts, 2);
    let notice = feed.lock().unwrap().recognition_warning(false).unwrap();
    assert!(notice.contains("offline. Some speech may be missing"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refused_connection_keeps_the_recording_and_says_what_to_do() {
    let take = Take::new("gpt-live-transcribe");
    let refused = || LaneError::http(401, "OpenAI Realtime • HTTP 401".into());
    let (dial, dialed, calls) = dialer(vec![Err(refused())], None);
    take.record(&spoken(&[3000]), remote(dial), None, Some(dialed), None)
        .await;
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(take.heard().is_empty());
    let c = take.feed.lock().unwrap();
    let notice = c.warning().unwrap();
    assert!(notice.contains("HTTP 401. Audio recording continues without live text."));
    let saved = c.recognition_warning(false).unwrap();
    assert!(saved.contains("HTTP 401") && saved.contains("The audio is saved."));
}

#[tokio::test]
async fn one_source_recovering_keeps_the_other_failure_until_stop() {
    let take = Take::new("gpt-live-transcribe");
    let (address, server) = provider().await;
    let refused = LaneError::http(401, "HTTP 401".into());
    let (mic, _, _) = dialer(vec![Err(refused)], None);
    let (recover, ready) = gate();
    let timeouts = LaneError::transient("OpenAI is not responding.");
    let (system, _, calls) = dialer(vec![Err(timeouts), Ok(address)], Some(ready));
    let (additions, receiver) = mpsc::unbounded_channel();
    let lanes = vec![(0, remote(mic)), (1, remote(system))];
    additions.send(lanes).ok().unwrap();
    take.feed.lock().unwrap().starting = [true; 2];
    let (tx, rx) = std::sync::mpsc::sync_channel(240);
    let (_updates, settings) = tokio::sync::watch::channel(take.settings.clone());
    let worker = tokio::spawn(run(
        receiver,
        rx.into(),
        take.feed.clone(),
        take.dir.path().to_owned(),
        settings,
        Default::default(),
        None,
    ));
    let until = async |done: &dyn Fn(&Captions) -> bool| {
        timeout(Duration::from_secs(20), async {
            while !done(&take.feed.lock().unwrap()) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
    };
    let says = |c: &Captions, text: &str| c.warning().is_some_and(|w| w.contains(text));
    until(&|c| says(c, "HTTP 401")).await;
    recover.send_replace(true);
    // Both problems are visible while the second source retries.
    until(&|c| says(c, "not responding") && says(c, "HTTP 401")).await;
    until(&|c| !c.starting[1]).await;
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    let warning = take.feed.lock().unwrap().warning().unwrap();
    assert!(warning.contains("Me • HTTP 401") && !warning.contains("not responding"));
    // A gap reported for one source survives a later reconnection as well.
    take.feed.lock().unwrap().health[1].gap = Some("Slow connection.");
    drop(tx);
    timeout(Duration::from_secs(25), worker)
        .await
        .unwrap()
        .unwrap();
    server.await.unwrap();
    let feed = &take.feed;
    let (_shutdown, mut stop) = tokio::sync::watch::channel(());
    let mut delay = Duration::ZERO;
    let connected = reconnect(
        || std::future::ready(Ok(())),
        &mut stop,
        feed,
        1,
        &mut delay,
    );
    assert!(connected.await.is_some());
    let saved = feed.lock().unwrap().recognition_warning(false).unwrap();
    assert!(saved.contains("Me • HTTP 401") && saved.contains("Others • Slow connection."));
    crate::i18n::set_ui_language("pl");
    let saved = feed.lock().unwrap().recognition_warning(false).unwrap();
    crate::i18n::set_ui_language("en");
    assert!(saved.contains("Ja • HTTP 401") && saved.contains("Rozmówcy • "));
}

#[tokio::test]
async fn ninety_seconds_wait_for_a_connection_before_a_gap_is_reported() {
    let take = Take::new("gpt-live-transcribe");
    let (open, closed) = gate();
    let (dial, _, _) = dialer(vec![Err("closed".into())], Some(closed));
    let (additions, receiver) = mpsc::unbounded_channel();
    additions.send(vec![(0, remote(dial))]).ok().unwrap();
    let (tx, rx) = std::sync::mpsc::sync_channel(LANE_PACKETS);
    let packet = |n: usize| Packet {
        source: 0,
        ms: n as u64 * 50,
        pcm: vec![0; 1200],
    };
    (0..LANE_PACKETS).for_each(|n| tx.try_send(packet(n)).unwrap());
    let (_updates, settings) = tokio::sync::watch::channel(take.settings.clone());
    let worker = tokio::spawn(run(
        receiver,
        rx.into(),
        take.feed.clone(),
        take.dir.path().to_owned(),
        settings,
        Default::default(),
        None,
    ));
    timeout(Duration::from_secs(20), async {
        // Room for one more means the lane has taken all 1,800 packets.
        while tx.try_send(packet(LANE_PACKETS)).is_err() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert_eq!(take.feed.lock().unwrap().warning(), None);
        while take.feed.lock().unwrap().warning().is_none() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let notice = take.feed.lock().unwrap().warning().unwrap();
    assert!(notice.contains("may have a gap"));
    drop((tx, open));
    timeout(Duration::from_secs(20), worker)
        .await
        .unwrap()
        .unwrap();
    // The gap is still reported next to the failed connection.
    let saved = take
        .feed
        .lock()
        .unwrap()
        .recognition_warning(false)
        .unwrap();
    assert!(saved.contains("closed") && saved.contains("may have a gap"));
}

// Ten seconds of queued speech reach the provider at once. Its answers come
// only afterwards, on a clock that has nothing to do with the recording.
#[tokio::test]
async fn delayed_gemini_answers_keep_the_time_speaker_and_mute_of_their_speech() {
    const SPOKEN: [(u64, u64); 3] = [(500, 1500), (4000, 5000), (8000, 9000)];
    for (interims, split, click, muted) in [
        (true, false, false, true),
        (false, false, true, false),
        (true, true, false, true),
        (true, true, false, false),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("ws://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let mut ends = 0;
            while ends < SPOKEN.len() + usize::from(click) {
                let text = ws.next().await.unwrap().unwrap().into_text().unwrap();
                ends += usize::from(text.contains("audioStreamEnd"));
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
            let mut send = async |kind: &str, text: &str| {
                let event = json!({"serverContent":{kind:{"text":text}}}).to_string();
                ws.send(Message::Text(event.into())).await.unwrap();
            };
            for text in ["First.", "Second.", "Third."] {
                if interims {
                    send("interimInputTranscription", text.trim_end_matches('.')).await;
                }
                send("inputTranscription", text).await;
            }
            if split {
                send("inputTranscription", "More.").await;
            }
            let _ = ws.close(None).await;
        });
        let take = Take::new("gemini-transcribe-live-1");
        if muted {
            let mut c = take.feed.lock().unwrap();
            let read = std::time::Instant::now();
            for (n, ms) in [3000, 4500, 6000].into_iter().enumerate() {
                c.mute
                    .observe(ms, Some((read + Duration::from_millis(n as u64), true)));
            }
            c.mute
                .observe(6050, Some((read + Duration::from_millis(5), false)));
            c.mute
                .observe(10_000, Some((read + Duration::from_millis(6), false)));
        }
        for (ms, text) in [(2000, "Question?"), (7000, "Answer?")] {
            complete(&take.feed, take.dir.path(), 1, ms, text).unwrap();
        }
        let (tx, mut rx) = mpsc::channel(LANE_PACKETS);
        for ms in (0..10_000).step_by(50) {
            let loud = SPOKEN.iter().any(|&(a, b)| (a..b).contains(&ms)) || click && ms == 2500;
            let packet = Packet {
                source: 0,
                ms,
                pcm: vec![if loud { 3000 } else { 0 }; 1200],
            };
            tx.try_send(packet).unwrap();
        }
        drop(tx);
        let (ws, _) = connect_async(address).await.unwrap();
        let (_updates, settings) = tokio::sync::watch::channel(take.settings.clone());
        let dir = take.dir.path();
        timeout(
            Duration::from_secs(20),
            crate::gemini::stream(ws, 0, &mut rx, &take.feed, dir, settings, &direct()),
        )
        .await
        .unwrap()
        .unwrap();
        server.await.unwrap();
        let c = take.feed.lock().unwrap();
        // Any of these answers may be the muted phrase, so all are held back.
        let me = if muted { MUTED } else { "Ja" };
        let mut expected = vec![
            format!("[00:00] {me} · First."),
            "[00:02] Rozmówcy · Question?".into(),
            format!("[00:04] {me} · Second."),
            "[00:07] Rozmówcy · Answer?".into(),
            format!("[00:08] {me} · Third."),
        ];
        if split {
            expected.push(format!("[00:08] {me} · More."));
        }
        assert_eq!(c.transcript().lines().collect::<Vec<_>>(), expected);
        assert_eq!(c.recognition_warning(false), None);
        for (start, end) in SPOKEN {
            assert_eq!(c.spans[&(start, 0)].0, end, "{interims} {split} {click}");
        }
        assert!(c.preview().is_empty());
    }
}

// Gemini closes or stays silent with queued speech unanswered.
#[tokio::test]
async fn queued_speech_without_an_answer_is_reported_after_stop() {
    for (answers, text, closes, voiced, gap) in [
        (0, "Words.", true, 1000, true),
        (0, "Words.", false, 600, true),
        (1, "Words.", true, 1000, true),
        (2, "Words.", true, 1000, false),
        // An empty answer loses the phrase just the same.
        (2, "", true, 1000, true),
        (2, " ", false, 600, true),
        // Two clicks are not worth a warning.
        (0, "Words.", true, 50, false),
        (2, "", true, 50, false),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("ws://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let mut ends = 0;
            while ends < 2 {
                let text = ws.next().await.unwrap().unwrap().into_text().unwrap();
                ends += usize::from(text.contains("audioStreamEnd"));
            }
            for _ in 0..answers {
                let event = json!({"serverContent":{"inputTranscription":{"text":text}}});
                ws.send(Message::Text(event.to_string().into()))
                    .await
                    .unwrap();
            }
            if closes {
                let _ = ws.close(None).await;
            } else {
                while let Some(Ok(_)) = ws.next().await {}
            }
        });
        let take = Take::new("gemini-transcribe-live-1");
        let (tx, mut rx) = mpsc::channel(LANE_PACKETS);
        for ms in (0..3000).step_by(50) {
            let loud = (0..voiced).contains(&ms) || (1500..1500 + voiced).contains(&ms);
            let packet = Packet {
                source: 0,
                ms,
                pcm: vec![if loud { 3000 } else { 0 }; 1200],
            };
            tx.try_send(packet).unwrap();
        }
        drop(tx);
        let (ws, _) = connect_async(address).await.unwrap();
        let (_updates, settings) = tokio::sync::watch::channel(take.settings.clone());
        let dir = take.dir.path();
        timeout(
            Duration::from_secs(14),
            crate::gemini::stream(ws, 0, &mut rx, &take.feed, dir, settings, &direct()),
        )
        .await
        .unwrap()
        .unwrap();
        server.await.unwrap();
        let c = take.feed.lock().unwrap();
        let rows = if text.trim().is_empty() { 0 } else { answers };
        assert_eq!(c.lines.len(), rows);
        let notice = c.recognition_warning(false).unwrap_or_default();
        let expected = "Me • Gemini did not return all of the speech.";
        assert_eq!(notice.starts_with(expected), gap, "{answers} {closes}");
        assert_eq!(notice.is_empty(), !gap);
    }
}

// A provider that names the audio it answers by its level, so the test knows the
// true source of every caption. Room noise stays below 20. With `only`, all other
// audio goes unanswered.
async fn leveled(only: i16, interims: bool) -> (String, tokio::task::JoinHandle<()>) {
    // An answer takes a moment.
    leveled_after(only, interims, if only == 0 { 0 } else { 200 }).await
}

async fn leveled_after(
    only: i16,
    interims: bool,
    delay: u64,
) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("ws://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        loop {
            let (tcp, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
                let mut level = 0;
                while let Some(Ok(message)) = ws.next().await {
                    let Ok(v) = serde_json::from_slice::<Value>(&message.into_data()) else {
                        continue;
                    };
                    let input = &v["realtimeInput"];
                    if let Some(data) = input["audio"]["data"].as_str() {
                        let pcm = STANDARD.decode(data).unwrap();
                        let samples = pcm.as_chunks::<2>().0.iter();
                        let samples = samples.map(|s| i16::from_le_bytes(*s));
                        let heard = samples.filter(|s| only == 0 || *s == only).max();
                        level = level.max(heard.unwrap_or(0));
                    }
                    if input["audioStreamEnd"] != true || level < 20 {
                        continue;
                    }
                    tokio::time::sleep(Duration::from_millis(delay)).await;
                    for part in ["one", "two"] {
                        let text = format!("Level {level} {part}");
                        let kinds = ["interimInputTranscription", "inputTranscription"];
                        for kind in &kinds[usize::from(!interims)..] {
                            let event = json!({"serverContent":{*kind:{"text":text}}});
                            let event = Message::Text(event.to_string().into());
                            if ws.send(event).await.is_err() {
                                return;
                            }
                        }
                    }
                    level = 0;
                }
            });
        }
    });
    (address, server)
}

/// How far this computer falls behind. Real answers do not depend on it, but the
/// provider here often shares one thread with a dozen recordings.
struct Load(
    // All delays so far, and when the task should run again.
    std::sync::Arc<std::sync::Mutex<(Vec<Duration>, std::time::Instant)>>,
    tokio::task::JoinHandle<()>,
);
impl Load {
    fn measure() -> Self {
        let now = std::time::Instant::now();
        let state = std::sync::Arc::new(std::sync::Mutex::new((vec![], now)));
        let shared = state.clone();
        let task = tokio::spawn(async move {
            loop {
                {
                    let mut state = shared.lock().unwrap();
                    let late = state.1.elapsed();
                    state.0.push(late);
                    state.1 = std::time::Instant::now() + Duration::from_millis(50);
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        });
        Self(state, task)
    }
    fn stop(self) -> Duration {
        self.stop_after(0)
    }
    /// The test itself blocked the thread once for this many ms. Only what exceeds
    /// that, and every other delay, comes from the computer.
    fn stop_after(self, hang: u64) -> Duration {
        self.1.abort();
        let mut state = self.0.lock().unwrap();
        let late = state.1.elapsed();
        state.0.push(late);
        state.0.sort();
        let longest = state.0.pop().unwrap_or_default();
        let other = state.0.pop().unwrap_or_default();
        longest
            .saturating_sub(Duration::from_millis(hang))
            .max(other)
    }
}

/// Compare how captions are treated. When the computer was too slow, one can be
/// missing or held back, but muted words are never ordinary and never a command.
fn assert_treated(
    rows: &[(bool, bool, bool)],
    expected: &[(bool, bool, bool)],
    behind: Duration,
    case: &str,
) {
    if behind < Duration::from_millis(300) {
        assert_eq!(rows, expected, "{case} {behind:?}");
    }
    for row in rows {
        let safe = |e: &(bool, bool, bool)| row.0 >= e.0 && row.1 >= e.1 && row.2 <= e.2;
        assert!(expected.iter().all(safe), "{row:?} {case} {behind:?}");
    }
}

/// Record these phrases, given as start, end and level, over room noise. The
/// microphone is muted between the two times. Every mute sample arrives `late`
/// ms after the audio it describes. With `stop`, recording is already over when
/// Gemini gets the first packet. Otherwise it goes on until these captions exist.
async fn record(
    take: &Take,
    address: String,
    phrases: &[(u64, u64, i16)],
    captions: usize,
    (noise, muted, late, stop): (i16, (u64, u64), u64, bool),
) -> Duration {
    let load = Load::measure();
    let through = phrases.last().unwrap().1 + 800;
    let read = std::time::Instant::now();
    let observe = |ms: u64| {
        let sample = (
            read + Duration::from_millis(ms),
            (muted.0..muted.1).contains(&ms),
        );
        let mut c = take.feed.lock().unwrap();
        if c.observe_mute(ms, Some(sample)) {
            c.checkpoint(take.dir.path());
        }
    };
    let (tx, mut rx) = mpsc::channel(LANE_PACKETS);
    let mut tx = Some(tx);
    let mut send = |ms: u64, last: bool| {
        let phrase = phrases.iter().find(|p| (p.0..p.1).contains(&ms));
        let packet = Packet {
            source: 0,
            ms,
            pcm: vec![phrase.map_or(noise, |p| p.2); 1200],
        };
        if ms < through {
            tx.as_ref().unwrap().try_send(packet).unwrap();
        }
        if last {
            tx = None;
        }
    };
    let (dial, _, _) = dialer(vec![Ok(address)], None);
    let (_updates, settings) = tokio::sync::watch::channel(take.settings.clone());
    let ws = dial(take.settings.clone(), 0).await.unwrap();
    let dir = take.dir.path();
    // The last sample covers the last packet.
    let steps = (0..through + late + 300).step_by(50);
    let step = |ms: u64, send: &mut dyn FnMut(u64, bool)| {
        send(ms, false);
        if let Some(ms) = ms.checked_sub(late).filter(|ms| ms % 300 == 0) {
            observe(ms);
        }
    };
    if stop {
        steps.clone().for_each(|ms| step(ms, &mut send));
    }
    let run = async {
        crate::gemini::stream(ws, 0, &mut rx, &take.feed, dir, settings, &dial)
            .await
            .unwrap();
    };
    let feed = async {
        if !stop {
            for ms in steps {
                step(ms, &mut send);
                // Faster than real time, but the stream keeps up.
                if ms % 150 == 0 {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            }
            // The test tells what is missing.
            let limit = std::time::Instant::now() + Duration::from_secs(10);
            while take.feed.lock().unwrap().lines.len() < captions
                && std::time::Instant::now() < limit
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
        send(through, true);
    };
    if stop {
        feed.await;
        timeout(Duration::from_secs(60), run).await.unwrap();
    } else {
        timeout(Duration::from_secs(60), async { tokio::join!(run, feed) })
            .await
            .unwrap();
    }
    let mut c = take.feed.lock().unwrap();
    c.observe_mute(through, None);
    c.checkpoint(dir);
    load.stop()
}

/// Muted, private audio and command, as saved, for every caption of this level.
fn treated(take: &Take, level: i16) -> Vec<(bool, bool, bool)> {
    let saved = std::fs::read_to_string(take.dir.path().join("transcript.txt")).unwrap_or_default();
    let c = take.feed.lock().unwrap();
    assert_eq!(saved, c.transcript());
    let words = format!("Level {level} ");
    let rows = c.turns();
    let lines = saved.lines().zip(&rows).filter(|l| l.0.contains(&words));
    lines
        .map(|(line, row)| {
            (
                muted_line(line),
                row.private_audio,
                c.command_eligible(row.turn_id),
            )
        })
        .collect()
}

// Gemini can answer speech that is too faint for the local detector. It answers
// nothing else here.
#[tokio::test]
async fn faint_speech_never_passes_for_the_other_side_of_a_mute() {
    const LOUD: i16 = 3000;
    const FAINT: i16 = 30;
    let mut runs = vec![];
    for levels in [(FAINT, LOUD), (LOUD, FAINT)] {
        // Muted during the first or during the second phrase.
        for first in [true, false] {
            for noise in [0, 8] {
                for (late, stop) in [
                    (0, false),
                    (300, false),
                    (900, false),
                    (0, true),
                    (300, true),
                ] {
                    runs.push(async move {
                        let take = Take::new("gemini-transcribe-live-1");
                        let (address, server) = leveled(FAINT, late == 300).await;
                        let muted = if first { (0, 2400) } else { (2400, 9000) };
                        let phrases = [(800, 1800, levels.0), (3200, 4200, levels.1)];
                        let behind =
                            record(&take, address, &phrases, 2, (noise, muted, late, stop)).await;
                        server.abort();
                        let case = format!("{levels:?} {first} {noise} {late} {stop}");
                        let private = first == (levels.0 == FAINT);
                        let rows = treated(&take, FAINT);
                        // A slow computer can split the phrase.
                        let slow = behind >= Duration::from_millis(300);
                        assert!(rows.len() >= 2 || slow, "{case} {behind:?}");
                        for row in rows {
                            if stop {
                                // One session, so the answer may be about either.
                                assert_eq!(row, (true, true, false), "{case}");
                            } else if late < 900 {
                                // Room noise from the moment a mute began joins faint speech
                                // before it, which is then held back.
                                assert!(row.0 == private || row.0 && noise > 0, "{case}");
                                assert!(row.1 >= private, "{case}");
                                // Unmuted before the answer to a faint command.
                                let unsure = first && noise > 0;
                                assert!(row.2 == private || unsure && !row.2, "{case}");
                            } else {
                                // Sent before the sample. Held back when in doubt.
                                assert!(row.0 >= private && row.1 >= private, "{case}");
                                assert!(row.2 <= private, "{case}");
                            }
                        }
                    });
                }
            }
        }
    }
    futures_util::future::join_all(runs).await;
}

// A word can be as short as a click.
#[tokio::test]
async fn a_short_word_never_passes_for_the_other_side_of_a_mute_after_stop() {
    let mut runs = vec![];
    for length in [50, 100, 150] {
        for first in [true, false] {
            for (noise, level) in [(0, 2000), (0, 30), (8, 2000)] {
                runs.push(async move {
                    let take = Take::new("gemini-transcribe-live-1");
                    let (address, server) = leveled(level, true).await;
                    let muted = if first { (0, 2400) } else { (2400, 9000) };
                    let phrases = [(800, 800 + length, level), (3200, 4200, 4000)];
                    let behind =
                        record(&take, address, &phrases, 2, (noise, muted, 300, true)).await;
                    server.abort();
                    let case = format!("{length} {first} {noise} {level}");
                    let rows = treated(&take, level);
                    assert_treated(&rows, &[(true, true, false); 2], behind, &case);
                });
            }
        }
    }
    futures_util::future::join_all(runs).await;
}

// The answer comes 1.2 s after the audio, whether or not a mute changed.
#[tokio::test]
async fn a_late_answer_to_faint_speech_survives_a_mute_change_and_stop() {
    let mut runs = vec![];
    for (muted, stop, treatment) in [
        ((0, 2400), false, (true, true, false)),
        ((2400, 9000), false, (false, false, false)),
        ((0, 2400), true, (true, true, false)),
        ((2400, 9000), true, (true, true, false)),
        // No change.
        ((0, 9000), true, (true, true, true)),
        ((9000, 12000), true, (false, false, false)),
    ] {
        for noise in [0, 8] {
            runs.push(async move {
                let take = Take::new("gemini-transcribe-live-1");
                let (address, server) = leveled_after(30, false, 1200).await;
                let phrases = [(800, 1800, 30), (3200, 4200, 8)];
                let behind = record(&take, address, &phrases, 2, (noise, muted, 0, stop)).await;
                server.abort();
                let rows = treated(&take, 30);
                let case = format!("{muted:?} {noise} {stop}");
                let slow = behind >= Duration::from_millis(300);
                assert!(rows.len() == 2 || slow, "{case} {behind:?}");
                for row in rows {
                    // Room noise from the moment a mute began joins the faint speech.
                    assert!(
                        row.0 == treatment.0 || row.0 && noise > 0 && !stop,
                        "{case}"
                    );
                    assert!(row.1 >= treatment.1, "{case}");
                    // Whether the mute ended before the answer depends on the noise.
                    assert!(row.2 == treatment.2 || muted.0 == 0 && !stop, "{case}");
                }
            });
        }
    }
    futures_util::future::join_all(runs).await;
}

// At Stop, the queue holds five seconds. Gemini needs time to hear them, also when
// the speech was too faint for Minuta to detect.
#[tokio::test]
async fn faint_speech_from_the_queue_gets_time_for_its_answer_after_stop() {
    let take = Take::new("gemini-transcribe-live-1");
    let (address, server) = leveled_after(30, false, 3500).await;
    let phrases = [(800, 1800, 30), (3200, 4200, 8)];
    let settings = (0, (9000, 12000), 0, true);
    let behind = record(&take, address, &phrases, 2, settings).await;
    server.abort();
    assert_treated(&treated(&take, 30), &[(false, false, false); 2], behind, "");
}

// The answer beats the mute samples. Nothing may be shown or saved as ordinary
// speech until a sample covers it.
#[tokio::test]
async fn a_live_caption_waits_for_the_mute_sample_that_covers_it() {
    for (from, treatment) in [
        (2400, (true, true, false)),
        (1500, (true, true, true)),
        (9000, (false, false, false)),
    ] {
        let take = Take::new("gemini-transcribe-live-1");
        let (address, server) = leveled(0, true).await;
        let (tx, mut rx) = mpsc::channel(LANE_PACKETS);
        let (dial, _, _) = dialer(vec![Ok(address)], None);
        let (_updates, settings) = tokio::sync::watch::channel(take.settings.clone());
        let ws = dial(take.settings.clone(), 0).await.unwrap();
        let (dir, read) = (take.dir.path(), std::time::Instant::now());
        let sample = |ms: u64| {
            let mut c = take.feed.lock().unwrap();
            if c.observe_mute(ms, Some((read + Duration::from_millis(ms), ms >= from))) {
                c.checkpoint(dir);
            }
        };
        let run = crate::gemini::stream(ws, 0, &mut rx, &take.feed, dir, settings, &dial);
        let feed = async {
            for ms in (0..=3150).step_by(50) {
                if ms % 300 == 0 && ms <= 2100 {
                    sample(ms);
                }
                let loud = (2450..2700).contains(&ms);
                tx.try_send(Packet {
                    source: 0,
                    ms,
                    pcm: vec![if loud { 3000 } else { 0 }; 1200],
                })
                .unwrap();
            }
            for ms in [2400, 2700] {
                tokio::time::sleep(Duration::from_millis(150)).await;
                assert!(treated(&take, 3000).is_empty(), "{from}");
                let c = take.feed.lock().unwrap();
                assert!(meeting_speech(&c.transcript()).is_empty());
                assert!(c.turns().is_empty() && c.next_muted(&Default::default()).is_none());
                let saved = std::fs::read_to_string(dir.join("turns.json"));
                assert!(!saved.unwrap_or_default().contains("Level"));
                drop(c);
                sample(ms);
            }
            let rows = treated(&take, 3000);
            assert_eq!(rows, [treatment; 2], "{from}");
            let c = take.feed.lock().unwrap();
            assert_eq!(meeting_speech(&c.transcript()).is_empty(), treatment.0);
            drop(c);
            drop(tx);
        };
        let (result, ()) = tokio::join!(run, feed);
        result.unwrap();
        server.abort();
    }
}

fn taken(read: std::time::Instant, muted: Option<bool>) -> Reading {
    let done = read;
    Reading::Taken { read, done, muted }
}

/// A clock that runs and shows this position at this time.
fn clock(end: u64, at: std::time::Instant) -> Clock {
    let clock = Clock::default();
    clock.run(true, at - Duration::from_millis(end));
    clock
}

/// When packets arrive. Audio is always captured on time.
#[derive(Clone, Copy, Debug, Default)]
struct Pace {
    /// How long packets wait in a queue.
    lag: u64,
    /// Where on the recording clock recording is paused, and for how long.
    pause: Option<(u64, u64)>,
    /// The writer sends nothing between these times.
    stall: Option<(u64, u64)>,
    /// How long the recognizer hangs, once.
    hang: u64,
}

/// A whole recording with the real Teams thread at its real pace. The script lists
/// how long each reading takes and its value. Also tells how late packets and
/// readings were, and how far the thread of the recognizer fell behind.
async fn recorded_with_teams(
    script: &[(u64, Option<bool>)],
    speech: (u64, u64),
    end: u64,
    early: bool,
    pace: Pace,
) -> (Vec<(bool, bool, bool)>, Duration, Duration) {
    let load = Load::measure();
    let take = Take::new("gemini-transcribe-live-1");
    let (address, server) = leveled(0, true).await;
    let (release, wait) = gate();
    // The answers come while recording, or only after Stop.
    let (dial, mut dialed, _) = dialer(vec![Ok(address)], (!early).then_some(wait));
    let (additions, lanes) = mpsc::unbounded_channel();
    additions.send(vec![(0, remote(dial))]).ok().unwrap();
    let (tx, rx) = std::sync::mpsc::sync_channel(240);
    let (_updates, settings) = tokio::sync::watch::channel(take.settings.clone());
    let teams = crate::teams::Options {
        voice: true,
        names: false,
    };
    let dir = take.dir.path().to_owned();
    let start = std::time::Instant::now();
    let (packets, clock) = crate::audio::capture(start, speech, end, pace.pause, pace.stall);
    let recording = run(
        lanes,
        crate::audio::Incoming {
            packets: rx,
            clock: clock.clone(),
        },
        take.feed.clone(),
        dir.clone(),
        settings,
        teams,
        None,
    );
    let readings = std::sync::Arc::<std::sync::Mutex<Vec<Reading>>>::default();
    let recording = crate::teams::SCRIPT.scope(script.to_vec(), recording);
    let worker = tokio::spawn(crate::teams::TAKEN.scope(readings.clone(), recording));
    passed(&mut dialed).await;
    let writer = tokio::task::spawn_blocking(move || {
        let mut behind = Duration::ZERO;
        for (ms, packet) in packets {
            let due = start + Duration::from_millis(ms + pace.lag);
            std::thread::sleep(due.saturating_duration_since(std::time::Instant::now()));
            behind = behind.max(due.elapsed());
            tx.send(packet).unwrap();
        }
        (tx, behind)
    });
    let (tx, mut behind) = writer.await.unwrap();
    {
        // Nothing is shown or saved before a reading covers it.
        let c = take.feed.lock().unwrap();
        let saved = std::fs::read_to_string(dir.join("transcript.txt")).unwrap_or_default();
        let shown = saved.contains("Level") || c.transcript().contains("Level");
        assert!(
            !shown || c.mute.sampled >= speech.1,
            "{script:?} {speech:?}"
        );
    }
    drop(tx);
    release.send_replace(true);
    timeout(Duration::from_secs(60), worker)
        .await
        .unwrap()
        .unwrap();
    server.abort();
    let load = load.stop_after(pace.hang);
    let rows = treated(&take, 3000);
    let c = take.feed.lock().unwrap();
    // On any computer, however slow, only readings on both sides make speech
    // ordinary or a command.
    let readings: Vec<_> = readings.lock().unwrap().clone();
    let mut due = start;
    for (i, reading) in readings.iter().enumerate() {
        if let Reading::Taken { read, .. } = reading {
            behind = behind.max(read.saturating_duration_since(due));
        }
        due += Duration::from_millis(700 + script[i.min(script.len() - 1)].0);
    }
    let readings: Vec<_> = readings
        .iter()
        .map(|r| match *r {
            Reading::Taken { read, done, muted } => {
                (clock.at(read), clock.at(done), muted == Some(true))
            }
            Reading::Stale => unreachable!(),
        })
        .collect();
    let before = readings.iter().rposition(|r| r.1 <= speech.0);
    let after = readings.iter().position(|r| r.0 >= speech.1);
    let all = |muted| {
        after.is_some_and(|last| {
            let first = before.unwrap_or(0).min(last);
            readings[first..=last].iter().all(|r| r.2 == muted)
        })
    };
    for row in &rows {
        let case = (script, speech, early, pace, &readings, behind, load);
        assert!(row.0 && row.1 || all(false), "{row:?} {case:?}");
        assert!(!row.2 || before.is_some() && all(true), "{row:?} {case:?}");
    }
    assert!(!c.mute.tracked && c.mute.pending.is_empty());
    let speech = meeting_speech(&c.transcript()).lines().count();
    assert_eq!(speech, rows.iter().filter(|row| !row.0).count());
    // There is no file without a caption.
    let saved = std::fs::read(dir.join("turns.json")).unwrap_or_else(|_| b"[]".into());
    let saved: Vec<TranscriptTurn> = serde_json::from_slice(&saved).unwrap();
    assert_eq!(saved.len(), rows.len());
    assert!(
        saved
            .iter()
            .zip(&rows)
            .all(|(s, row)| s.private_audio == row.1)
    );
    (rows, behind, load)
}

// A reading takes a while. It can begin before Stop and finish after it, and
// nothing that comes later may undo the mute it shows.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_teams_reading_counts_even_if_it_finishes_after_stop() {
    const PUBLIC: (bool, bool, bool) = (false, false, false);
    const HELD: (bool, bool, bool) = (true, true, false);
    const COMMAND: (bool, bool, bool) = (true, true, true);
    let (on, muted) = (Some(false), Some(true));
    let (mut cases, mut runs) = (vec![], vec![]);
    // Readings start 700 ms after the one before has finished.
    for (name, script, speech, end, treatment) in [
        // The first reading ends at 1375 ms, after Stop. The next one is open.
        (
            "first",
            vec![(1375, muted), (80, on)],
            (450, 750),
            1200,
            HELD,
        ),
        (
            "first, stays muted",
            vec![(1375, muted), (80, muted)],
            (450, 750),
            1200,
            HELD,
        ),
        (
            "first, open",
            vec![(1000, on), (80, on)],
            (450, 750),
            1200,
            PUBLIC,
        ),
        // Open at first. The next one runs from 700 to 1600 ms.
        (
            "second",
            vec![(0, on), (900, muted), (0, on)],
            (800, 1100),
            1500,
            HELD,
        ),
        (
            "second, open",
            vec![(0, on), (500, on), (0, on)],
            (800, 1100),
            1500,
            PUBLIC,
        ),
        // The usual pace. The fourth reading runs from 2400 to 3375 ms. Recording
        // stops while it runs, or goes on until it has finished.
        (
            "established",
            vec![(100, on), (100, on), (100, on), (975, muted), (80, on)],
            (2450, 2750),
            3200,
            HELD,
        ),
        (
            "established, live",
            vec![(100, on), (100, on), (100, on), (975, muted), (80, on)],
            (2450, 2750),
            3700,
            HELD,
        ),
        (
            "established, open",
            vec![(100, on), (100, on), (100, on), (500, on), (80, on)],
            (2450, 2750),
            3200,
            PUBLIC,
        ),
        // Teams closes instead.
        (
            "second, then lost",
            vec![(0, on), (900, muted), (0, None)],
            (800, 1100),
            1500,
            HELD,
        ),
        // The mute may have begun at any time up to 1700 ms.
        (
            "slow",
            vec![(0, on), (1000, muted), (0, muted)],
            (1350, 1650),
            2600,
            HELD,
        ),
        // A short mute between two looks at the readings.
        (
            "brief",
            vec![(0, on), (0, muted), (0, on)],
            (750, 1300),
            2300,
            HELD,
        ),
        ("muted", vec![(0, muted)], (900, 1300), 2300, COMMAND),
        (
            "muted, lost",
            vec![(0, muted), (0, None)],
            (650, 700),
            700,
            HELD,
        ),
        ("open", vec![(0, on)], (900, 1300), 2300, PUBLIC),
    ] {
        cases.push((name.to_owned(), script, speech, end, treatment));
    }
    // One packet or a few, right at the start or right before Stop.
    for (length, gap) in [(50, 0), (100, 0), (300, 0), (50, 50), (50, 100)] {
        for (value, treatment) in [(muted, HELD), (on, PUBLIC)] {
            let script = vec![(1000, value), (80, on)];
            let speech = (gap, gap + length);
            cases.push((format!("start {value:?}"), script, speech, 1000, treatment));
            // No reading follows the third one before Minuta gives up.
            let script = vec![(0, value), (0, value), (0, value), (3500, value)];
            let speech = (2200 - gap - length, 2200 - gap);
            cases.push((format!("end {value:?}"), script, speech, 2200, HELD));
        }
    }
    cases.push(("end".into(), vec![(0, on)], (2150, 2200), 2200, PUBLIC));
    for (name, script, speech, end, treatment) in cases {
        for early in [true, false] {
            let (name, script) = (name.clone(), script.clone());
            runs.push(async move {
                let pace = Pace::default();
                let (rows, behind, load) =
                    recorded_with_teams(&script, speech, end, early, pace).await;
                // On a busy computer the readings come at other times.
                if behind.max(load) < Duration::from_millis(100) {
                    let run = (name, speech, early, behind);
                    assert_eq!(rows, [treatment; 2], "{run:?}");
                }
            });
        }
    }
    futures_util::future::join_all(runs).await;
}

// Packets that wait in a queue were captured long before they arrive. That looks
// like a pause, but the mute in between must not be missed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn late_packets_and_pauses_do_not_move_a_mute() {
    const PUBLIC: (bool, bool, bool) = (false, false, false);
    const HELD: (bool, bool, bool) = (true, true, false);
    const COMMAND: (bool, bool, bool) = (true, true, true);
    let (on, muted) = (Some(false), Some(true));
    let mut runs = vec![];
    // Teams is read every 700 ms. The change is between 1400 and 2100 ms.
    let unmute = vec![(0, muted), (0, muted), (0, muted), (0, on)];
    let mute = vec![(0, on), (0, on), (0, on), (0, muted)];
    for lag in [0, 900, 4200] {
        for (script, speech, treatment) in [
            (&unmute, (800, 1300), COMMAND),
            (&unmute, (1500, 1900), HELD),
            (&unmute, (1950, 2000), HELD),
            (&unmute, (2300, 2700), PUBLIC),
            (&mute, (800, 1300), PUBLIC),
            (&mute, (1500, 1900), HELD),
            (&mute, (1950, 2000), HELD),
            (&mute, (2900, 3300), COMMAND),
        ] {
            let pace = Pace {
                lag,
                ..Pace::default()
            };
            runs.push((script, speech, treatment, pace));
        }
        // The change comes while recording is paused, from 1500 ms on.
        for (script, speech, treatment) in [
            (&unmute, (800, 1300), COMMAND),
            (&unmute, (1450, 1500), HELD),
            (&unmute, (1500, 1900), PUBLIC),
            (&mute, (800, 1300), PUBLIC),
            (&mute, (1450, 1500), HELD),
            (&mute, (1500, 1900), HELD),
            (&mute, (2300, 2700), COMMAND),
        ] {
            let pause = Some((1500, 1500));
            let pace = Pace {
                lag,
                pause,
                ..Pace::default()
            };
            runs.push((script, speech, treatment, pace));
        }
    }
    // The writer hangs instead, and then sends what the microphone has delivered.
    for (script, speech, treatment) in [
        (&unmute, (1500, 1900), HELD),
        (&unmute, (1950, 2000), HELD),
        (&unmute, (2300, 2700), PUBLIC),
        (&mute, (800, 1300), PUBLIC),
        (&mute, (1500, 1900), HELD),
        (&mute, (2900, 3300), COMMAND),
    ] {
        let pace = Pace {
            stall: Some((650, 3300)),
            ..Pace::default()
        };
        runs.push((script, speech, treatment, pace));
    }
    let runs = runs.into_iter().flat_map(|run| [(run, true), (run, false)]);
    let runs = runs.map(|((script, speech, treatment, pace), early)| async move {
        let (rows, behind, load) = recorded_with_teams(script, speech, 3800, early, pace).await;
        if behind.max(load) < Duration::from_millis(100) {
            let run = (script, speech, early, pace);
            assert_eq!(rows, [treatment; 2], "{run:?}");
        }
    });
    futures_util::future::join_all(runs).await;
}

// Only the recognizer hangs. Packets and readings wait for it together.
#[tokio::test]
async fn a_stalled_recognizer_does_not_miss_a_mute() {
    const HANG: u64 = 3800;
    let (on, muted) = (Some(false), Some(true));
    let unmute = vec![(0, muted), (0, muted), (0, muted), (0, on)];
    let mute = vec![(0, on), (0, on), (0, on), (0, muted)];
    let mut runs = vec![];
    for (script, speech, treatment) in [
        (&unmute, (1500, 1900), (true, true, false)),
        (&unmute, (2300, 2700), (false, false, false)),
        (&mute, (800, 1300), (false, false, false)),
        (&mute, (1500, 1900), (true, true, false)),
        (&mute, (2900, 3300), (true, true, true)),
    ] {
        for early in [true, false] {
            runs.push(async move {
                let pace = Pace {
                    hang: HANG,
                    ..Pace::default()
                };
                let (rows, behind, load) =
                    recorded_with_teams(script, speech, 5000, early, pace).await;
                // The hang does not delay packets and readings, only this thread.
                if behind < Duration::from_millis(100) && load < Duration::from_millis(300) {
                    assert_eq!(rows, [treatment; 2], "{script:?} {speech:?} {early}");
                }
            });
        }
    }
    let stall = async {
        tokio::time::sleep(Duration::from_millis(650)).await;
        // This blocks every task of the test. The other threads go on.
        std::thread::sleep(Duration::from_millis(HANG));
    };
    tokio::join!(futures_util::future::join_all(runs), stall);
}

// Recording ends, or Teams is read for the first time, only after Gemini has
// answered. Until then nothing is known about the microphone.
#[tokio::test]
async fn captions_without_mute_evidence_stay_private_through_stop() {
    const PUBLIC: (bool, bool, bool) = (false, false, false);
    const HELD: (bool, bool, bool) = (true, true, false);
    const COMMAND: (bool, bool, bool) = (true, true, true);
    // Readings while recording, the one after Stop and the expected treatment.
    // The last reading before Stop is for 2100 ms, the speech ends at 2750.
    let mut runs = vec![];
    for (name, tracked, before, last, treatment) in [
        ("open, then nothing", true, Some(false), None, HELD),
        ("open, then stale", true, Some(false), Some(None), HELD),
        (
            "open, then muted",
            true,
            Some(false),
            Some(Some(Some(true))),
            HELD,
        ),
        (
            "open, still open",
            true,
            Some(false),
            Some(Some(Some(false))),
            PUBLIC,
        ),
        ("open, call over", true, Some(false), Some(Some(None)), HELD),
        ("muted, then nothing", true, Some(true), None, HELD),
        (
            "muted, then open",
            true,
            Some(true),
            Some(Some(Some(false))),
            HELD,
        ),
        (
            "muted, still muted",
            true,
            Some(true),
            Some(Some(Some(true))),
            COMMAND,
        ),
        ("no reading", true, None, None, HELD),
        (
            "first reading muted",
            true,
            None,
            Some(Some(Some(true))),
            HELD,
        ),
        (
            "first reading open",
            true,
            None,
            Some(Some(Some(false))),
            PUBLIC,
        ),
        ("no call", true, None, Some(Some(None)), PUBLIC),
        ("tracking off", false, None, None, PUBLIC),
    ] {
        // The answers come before Stop, or only after it.
        for early in [true, false] {
            runs.push(async move {
                let take = Take::new("gemini-transcribe-live-1");
                take.feed.lock().unwrap().mute.tracked = tracked;
                let (address, server) = leveled(0, true).await;
                let (tx, mut rx) = mpsc::channel(LANE_PACKETS);
                let (dial, _, _) = dialer(vec![Ok(address)], None);
                let (_updates, settings) = tokio::sync::watch::channel(take.settings.clone());
                let ws = dial(take.settings.clone(), 0).await.unwrap();
                let (dir, start) = (take.dir.path(), std::time::Instant::now());
                let at = |ms| start + Duration::from_millis(ms);
                let held = || {
                    assert!(treated(&take, 3000).is_empty(), "{name}");
                    let c = take.feed.lock().unwrap();
                    assert!(c.turns().is_empty() && c.next_muted(&Default::default()).is_none());
                    let saved = std::fs::read_to_string(dir.join("turns.json"));
                    assert!(!saved.unwrap_or_default().contains("Level"), "{name}");
                };
                let run = crate::gemini::stream(ws, 0, &mut rx, &take.feed, dir, settings, &dial);
                let feed = async {
                    for ms in (0..=3150).step_by(50) {
                        if let Some(muted) = before.filter(|_| ms % 700 == 0 && ms <= 2100) {
                            let reading = taken(at(ms), Some(muted));
                            take.feed
                                .lock()
                                .unwrap()
                                .read_mute(reading, &clock(ms + 50, at(ms)));
                        }
                        let loud = (2450..2750).contains(&ms);
                        let pcm = vec![if loud { 3000 } else { 0 }; 1200];
                        tx.try_send(Packet { source: 0, ms, pcm }).unwrap();
                    }
                    if early {
                        tokio::time::sleep(Duration::from_millis(250)).await;
                        if tracked {
                            held();
                        }
                    }
                    drop(tx);
                    let last = last.map(|value| match value {
                        Some(muted) => taken(at(3400), muted),
                        None => Reading::Stale,
                    });
                    let mut c = take.feed.lock().unwrap();
                    if let Some(last) = last {
                        c.read_mute(last, &clock(3200, at(3150)));
                    }
                    c.finish_mute(3200);
                    c.checkpoint(dir);
                };
                let (result, ()) = tokio::join!(run, feed);
                result.unwrap();
                server.abort();
                assert_eq!(treated(&take, 3000), [treatment; 2], "{name} {early}");
                let c = take.feed.lock().unwrap();
                let speech = meeting_speech(&c.transcript()).contains("Level");
                assert_eq!(speech, !treatment.0, "{name} {early}");
            });
        }
    }
    futures_util::future::join_all(runs).await;
}

// The first reading comes while recording goes on.
#[test]
fn audio_before_the_first_mute_reading_waits_for_it() {
    let start = std::time::Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    for (muted, treatment) in [
        (Some(true), (MUTED, false)),
        (Some(false), ("Ja", false)),
        (None, ("Ja", false)),
    ] {
        let feed = Feed::default();
        let mut c = feed.lock().unwrap();
        c.mute.tracked = true;
        c.gemini_doubt = Some(vec![(200, 1000)].into());
        c.take_doubt(200, 0);
        c.spans.insert((200, 0), (1000, 0));
        c.insert_language(200, 0, "Early words.", None);
        assert!(c.transcript().is_empty() && c.turns().is_empty());
        assert!(c.read_mute(taken(at(1200), muted), &clock(1500, at(1500))));
        assert_eq!(c.mic_label(200), treatment.0, "{muted:?}");
        assert_eq!(c.may_command(200), treatment.1);
        let speech = meeting_speech(&c.transcript()).contains("Early");
        assert_eq!(speech, treatment.0 == "Ja");
    }
}

// Teams is read about once a second, so a mute begins between two readings.
#[tokio::test]
async fn speech_between_an_open_and_a_muted_reading_is_private() {
    let mut runs = vec![];
    for (speech, treatment) in [
        // Before the last open reading, between the readings and while muted.
        ((1000, 2000), (false, false, false)),
        ((2300, 2900), (true, true, false)),
        ((1800, 2500), (true, true, false)),
        ((3800, 4800), (true, true, true)),
    ] {
        for noise in [0, 8] {
            runs.push(async move {
                let load = Load::measure();
                let take = Take::new("gemini-transcribe-live-1");
                let (address, server) = leveled(0, true).await;
                let (tx, mut rx) = mpsc::channel(LANE_PACKETS);
                let (dial, _, _) = dialer(vec![Ok(address)], None);
                let (_updates, settings) = tokio::sync::watch::channel(take.settings.clone());
                let ws = dial(take.settings.clone(), 0).await.unwrap();
                let (dir, start) = (take.dir.path(), std::time::Instant::now());
                let at = |ms| start + Duration::from_millis(ms);
                take.feed.lock().unwrap().mute.tracked = true;
                let run = crate::gemini::stream(ws, 0, &mut rx, &take.feed, dir, settings, &dial);
                let feed = async {
                    for ms in (0..7000).step_by(50) {
                        let loud = (speech.0..speech.1).contains(&ms);
                        let pcm = vec![if loud { 3000 } else { noise }; 1200];
                        tx.try_send(Packet { source: 0, ms, pcm }).unwrap();
                        // Open at 2100 ms, muted at 3000 ms. It takes 200 ms to read.
                        if ms % 900 == 500 && ms > 500 || ms == 500 {
                            let read = ms - 200;
                            let reading = taken(at(read), Some(read >= 3000));
                            let mut c = take.feed.lock().unwrap();
                            if c.read_mute(reading, &clock(ms + 50, at(ms))) {
                                c.checkpoint(dir);
                            }
                        }
                        if ms % 150 == 0 {
                            tokio::time::sleep(Duration::from_millis(1)).await;
                        }
                    }
                    let limit = std::time::Instant::now() + Duration::from_secs(10);
                    while take.feed.lock().unwrap().lines.len() < 2
                        && std::time::Instant::now() < limit
                    {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    drop(tx);
                };
                timeout(Duration::from_secs(60), async {
                    tokio::join!(run, feed).0.unwrap();
                })
                .await
                .unwrap();
                server.abort();
                let (rows, behind) = (treated(&take, 3000), load.stop());
                assert_treated(
                    &rows,
                    &[treatment; 2],
                    behind,
                    &format!("{speech:?} {noise}"),
                );
            });
        }
    }
    futures_util::future::join_all(runs).await;
}

// No packets arrive during a pause, but a caption must not wait for them.
#[test]
fn a_mute_sample_during_a_pause_covers_the_last_packet() {
    let start = std::time::Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let clock = Clock::default();
    assert_eq!(clock.at(at(500)), 0);
    clock.run(true, at(1000));
    // Starting twice changes nothing.
    clock.run(true, at(1200));
    clock.run(false, at(6020));
    clock.run(false, at(6500));
    for (time, position) in [
        (0, 0),
        (1000, 0),
        (5300, 4300),
        (6020, 5020),
        (20_000, 5020),
    ] {
        assert_eq!(clock.at(at(time)), position);
    }
    for muted in [false, true] {
        // The mute may have begun before the pause, right after the last sample.
        let mut c = Captions::default();
        c.mute.tracked = true;
        c.read_mute(taken(at(5300), Some(false)), &clock);
        assert!(c.mute.settled(4300) && !c.mute.settled(4301));
        c.read_mute(taken(at(9000), Some(muted)), &clock);
        assert!(c.mute.settled(5020) && !c.mute.settled(5021));
        assert!(!c.mute.touches(4000, 4300));
        assert_eq!(c.mute.touches(4000, 5020), muted);
    }
    // The clock goes on where it stopped. Earlier times keep their position.
    clock.run(true, at(16_020));
    assert_eq!(clock.at(at(17_000)), 6000);
    assert_eq!(clock.at(at(5300)), 4300);
    // Only the last packet after Stop is filled up.
    clock.fill(7000);
    assert_eq!(clock.at(at(17_000)), 6000);
    clock.run(false, at(18_000));
    clock.fill(7030);
    clock.fill(7020);
    assert_eq!(clock.at(at(17_999)), 6999);
    assert_eq!(clock.at(at(18_000)), 7030);
}

// Teams did not answer for a while. The mute may have lasted until it did.
#[test]
fn a_lost_mute_ends_only_with_the_next_reading() {
    let now = std::time::Instant::now();
    let ago = |ms| now - Duration::from_millis(ms);
    for (before, after) in [(true, Some(false)), (true, None), (false, Some(false))] {
        let mut c = Captions::default();
        c.mute.tracked = true;
        let clock = clock(60_000, now);
        c.read_mute(taken(ago(9000), Some(before)), &clock);
        c.read_mute(Reading::Stale, &clock);
        let (read, done) = (now, now + Duration::from_millis(3000));
        let reading = Reading::Taken {
            read,
            done,
            muted: after,
        };
        c.read_mute(reading, &clock);
        for ms in (51_000..63_000).step_by(50) {
            assert!(c.mute.touches(ms, ms + 50), "{before} {after:?} {ms}");
        }
        assert!(!c.mute.touches(63_050, 64_000));
    }
}

// Every packet is described from its first to its last sample.
#[test]
fn mute_evidence_covers_whole_packets() {
    let start = std::time::Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    // Without a sample not even the first packet is known.
    let mut history = MuteHistory {
        tracked: true,
        ..Default::default()
    };
    for end in [1, 50, 100] {
        assert!(!history.settled(end));
    }
    history.observe(0, Some((at(0), true)));
    assert!(!history.settled(50));
    history.observe(1500, Some((at(1500), true)));
    for (from, to, muted) in [(1400, 1500, true), (1450, 1500, true), (1450, 1550, false)] {
        assert_eq!(history.inside(from, to), muted, "{from}");
        assert_eq!(history.settled(to), muted, "{from}");
    }
    // The signal ends with the packet that begins at 1650 ms.
    history.observe(1650, None);
    for from in [1500, 1550, 1600, 1650] {
        assert!(history.touches(from, from + 50), "{from}");
        assert!(!history.inside(from, from + 50), "{from}");
        assert!(!history.covers(from, from + 50), "{from}");
    }
    assert!(!history.touches(1700, 1750));
}

// A mute found by a slow reading is confirmed late, but saved audio from the
// beginning of that reading is never transcribed again.
#[test]
fn saved_audio_is_excluded_from_the_start_of_the_first_muted_reading() {
    let arrived = std::time::Instant::now() + Duration::from_secs(10);
    let ago = |ms| arrived - Duration::from_millis(ms);
    let mut c = Captions::default();
    c.mute.tracked = true;
    c.read_mute(taken(ago(2000), Some(false)), &clock(3000, arrived));
    let reading = Reading::Taken {
        read: ago(1000),
        done: ago(400),
        muted: Some(true),
    };
    c.read_mute(reading, &clock(3000, arrived));
    assert_eq!(c.mute.exclusions(2100, 2200), [(2000, 2650)]);
    assert_eq!(c.mute.intervals, [(2600, 2600)]);
    assert!(c.mute.touches(1000, 2600) && !c.mute.inside(2500, 2600));
    // The mute may have lasted until the open reading, and devices are not exact.
    c.read_mute(taken(arrived, Some(false)), &clock(3000, arrived));
    assert!(c.mute.touches(3000, 3050) && !c.mute.touches(3050, 3100));
}

// Every reading during a pause has the same place on the recording clock. A second
// mute found there must not bring back audio that the first one excluded.
#[test]
fn a_second_mute_in_the_same_pause_keeps_earlier_audio_excluded() {
    use crate::quality;
    let muted = Some(true);
    for between in [Some(Some(false)), Some(None), None] {
        for resumed in [false, true] {
            let case = format!("{between:?} {resumed}");
            let zero = std::time::Instant::now() - Duration::from_secs(20);
            let at = |ms| zero + Duration::from_millis(ms);
            let clock = Clock::default();
            clock.run(true, zero);
            clock.run(false, at(2500));
            let mut c = Captions::default();
            c.mute.tracked = true;
            let read = |c: &mut Captions, read, done, muted| {
                let (read, done) = (at(read), at(done));
                c.read_mute(Reading::Taken { read, done, muted }, &clock);
            };
            for ms in [0, 700, 1400] {
                read(&mut c, ms, ms, Some(false));
            }
            // The mute is found just before the pause and confirmed during it.
            read(&mut c, 2200, 2900, muted);
            // Also when speech before it is transcribed again with its surroundings.
            let excluded = |c: &Captions| {
                [(1000, 1200), (2250, 2450)].iter().all(|&(start, end)| {
                    let ranges = c.mute.exclusions(start, end);
                    ranges.iter().any(|&(a, b)| a <= 2200 && b >= 2550)
                })
            };
            assert!(excluded(&c), "{case}");
            for ms in [3600, 5000] {
                match between {
                    Some(value) => read(&mut c, ms, ms, value),
                    None => _ = c.read_mute(Reading::Stale, &clock),
                }
                assert!(excluded(&c), "{case} {ms}");
                read(&mut c, ms + 700, ms + 700, muted);
                assert!(excluded(&c), "{case} {ms}");
            }
            if resumed {
                clock.run(true, at(6000));
                read(&mut c, 6400, 6400, muted);
                for ms in [7100, 7800, 8500] {
                    read(&mut c, ms, ms, Some(false));
                }
                assert!(excluded(&c), "{case}");
            }

            // What a new transcription hears, while recording and after Stop.
            let temp = tempfile::tempdir().unwrap();
            let dir = temp.path();
            let mut wav =
                hound::WavWriter::create(dir.join("audio.wav"), crate::audio::SPEC).unwrap();
            for _ in 0..if resumed { 5000 } else { 2500 } * 24 {
                wav.write_sample(3000_i16).unwrap();
                wav.write_sample(0_i16).unwrap();
            }
            wav.finalize().unwrap();
            let mut spans = vec![(1000, 1200, 3000), (2250, 2450, 0)];
            if resumed {
                spans.extend([(2600, 2800, 0), (4000, 4200, 3000)]);
            }
            for &(start, end, _) in &spans {
                c.spans.insert((start, 0), (end, 200));
                c.insert(start, 0, "words");
            }
            let rows = c.turns();
            assert_eq!(rows.len(), spans.len(), "{case}");
            quality::capture(dir, &c, "audio.wav", &config()).unwrap();
            let feed = Feed::default();
            *feed.lock().unwrap() = c;
            for (i, (row, &(start, _, level))) in rows.iter().zip(&spans).enumerate() {
                assert_eq!(row.private_audio, level == 0, "{case} {start}");
                for active in [Some(("audio.wav".to_owned(), feed.clone())), None] {
                    let live = active.is_some();
                    let pcm =
                        quality::Archive::selected_audio(dir, i, row, active, &mut String::new())
                            .unwrap();
                    assert_eq!(pcm.len(), 200 * 24);
                    assert!(pcm.iter().all(|&s| s == level), "{case} {start} {live}");
                }
            }
        }
    }
}

// Room noise is sent on both sides of every mute and must not hide anything.
#[tokio::test]
async fn room_noise_does_not_hide_ordinary_speech_or_commands_around_a_mute() {
    let mut runs = vec![];
    for (late, interims) in [(0, false), (150, true), (300, false)] {
        runs.push(async move {
            let take = Take::new("gemini-transcribe-live-1");
            let (address, server) = leveled(0, interims).await;
            let phrases = [(800, 1800, 3000), (4000, 5000, 4000), (8000, 9000, 5000)];
            let behind = record(&take, address, &phrases, 6, (8, (2700, 6000), late, false)).await;
            server.abort();
            for (level, muted) in [(3000, false), (4000, true), (5000, false)] {
                let rows = treated(&take, level);
                let case = format!("{level} {late}");
                assert_treated(&rows, &[(muted, muted, muted); 2], behind, &case);
            }
            if behind < Duration::from_millis(300) {
                let c = take.feed.lock().unwrap();
                assert_eq!(c.recognition_warning(false), None);
            }
        });
    }
    futures_util::future::join_all(runs).await;
}

// Each answer comes in two parts.
#[tokio::test]
async fn queued_mute_changes_open_separate_gemini_sessions() {
    for interims in [false, true] {
        let (address, server) = leveled(0, interims).await;
        let take = Take::new("gemini-transcribe-live-1");
        {
            let mut c = take.feed.lock().unwrap();
            let read = std::time::Instant::now();
            for ms in [3000, 4500, 6000] {
                let at = read + Duration::from_millis(ms);
                c.observe_mute(ms, Some((at, true)));
            }
            let at = read + Duration::from_millis(6300);
            c.observe_mute(6300, Some((at, false)));
            c.observe_mute(10_000, Some((at + Duration::from_secs(4), false)));
        }
        let (tx, mut rx) = mpsc::channel(LANE_PACKETS);
        for ms in (0..10_000).step_by(50) {
            let level = match ms {
                500..1500 => 3000,
                4000..5000 => 4000,
                8000..9000 => 5000,
                _ => 0,
            };
            let packet = Packet {
                source: 0,
                ms,
                pcm: vec![level; 1200],
            };
            tx.try_send(packet).unwrap();
        }
        let (dial, _, calls) = dialer(vec![Ok(address)], None);
        let (_updates, settings) = tokio::sync::watch::channel(take.settings.clone());
        let ws = dial(take.settings.clone(), 0).await.unwrap();
        let run =
            crate::gemini::stream(ws, 0, &mut rx, &take.feed, take.dir.path(), settings, &dial);
        let stop = async {
            while take.feed.lock().unwrap().lines.len() < 6 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            drop(tx);
        };
        let (result, ()) = timeout(Duration::from_secs(20), async { tokio::join!(run, stop) })
            .await
            .unwrap();
        result.unwrap();
        server.abort();
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 3);
        let saved = std::fs::read_to_string(take.dir.path().join("transcript.txt")).unwrap();
        let c = take.feed.lock().unwrap();
        assert_eq!(saved, c.transcript());
        assert_eq!(c.recognition_warning(false), None);
        for (line, row) in saved.lines().zip(c.turns()) {
            let muted = line.contains("Level 4000");
            assert_eq!(muted_line(line), muted, "{saved}");
            assert_eq!(row.private_audio, muted, "{saved}");
            assert_eq!(c.command_eligible(row.turn_id), muted, "{saved}");
        }
        for (level, time) in [(3000, "[00:0"), (4000, "[00:04]"), (5000, "[00:08]")] {
            let lines = saved.lines().filter(|l| l.contains(&level.to_string()));
            assert_eq!(lines.filter(|l| l.starts_with(time)).count(), 2, "{saved}");
        }
    }
}
