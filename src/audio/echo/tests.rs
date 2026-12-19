use super::*;
use EchoMode::*;

#[test]
fn switches_in_place_and_subtracts_an_inverted_copy() {
    let mut filter = Processor::default();
    let mut seed = 17u32;
    let mut noise = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed as i32 as f32) / i32::MAX as f32 * 0.3
    };
    let signal: Vec<_> = (0..4 * PACKET_FRAMES).map(|_| noise()).collect();
    filter.select(Subtract, 0);
    for (n, chunk) in signal.chunks(PACKET_FRAMES).enumerate() {
        let frames: Vec<_> = chunk
            .iter()
            .enumerate()
            .map(|(i, &r)| {
                let echo = (n * PACKET_FRAMES + i)
                    .checked_sub(1501)
                    .map_or(0., |j| -0.2 * signal[j]);
                [echo, r]
            })
            .collect();
        let out = filter.process(&frames);
        if n >= 3 {
            assert!(out.iter().all(|x| x.abs() < 1e-5));
        }
    }
    filter.select(Subtract, 1);
    for _ in 0..10 {
        let frames: Vec<_> = (0..PACKET_FRAMES).map(|_| [noise(), noise()]).collect();
        assert_eq!(
            filter.process(&frames).as_slice(),
            frames.iter().map(|x| x[0]).collect::<Vec<_>>()
        );
    }
    filter.select(Aec3, 0);
    let mut energy = 0.;
    let mut residual = 0.;
    for i in 0..100 {
        let frames: Vec<_> = (0..PACKET_FRAMES)
            .map(|_| {
                let x = noise();
                [x * 0.2, x]
            })
            .collect();
        let out = filter.process(&frames);
        assert!(filter.adaptive.is_some());
        if i >= 80 {
            energy += frames.iter().map(|x| x[0] * x[0]).sum::<f32>();
            residual += dot(&out, &out);
        }
    }
    assert!(residual < energy * 0.25, "{residual} / {energy}");
    filter.select(Classic, 0);
    assert_eq!(
        filter.process(&[[0.1, 0.]; PACKET_FRAMES]),
        [0.1; PACKET_FRAMES]
    );
    filter.select(Subtract, 1);
    assert_eq!(
        filter.process(&[[0.1, 0.]; PACKET_FRAMES]),
        [0.1; PACKET_FRAMES]
    );
}

#[test]
fn nlms_learns_reflections_and_freezes_during_an_interruption() {
    let mut seed = 41u32;
    let mut noise = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed as i32 as f32 / i32::MAX as f32 * 0.3
    };
    let signal: Vec<_> = (0..40 * PACKET_FRAMES).map(|_| noise()).collect();
    for delay in [0, 1501, DELAY * 3] {
        let mut processor = Processor::default();
        processor.select(Nlms, 0);
        for (n, chunk) in signal.as_chunks::<PACKET_FRAMES>().0.iter().enumerate() {
            let mut frames = [[0.; 2]; PACKET_FRAMES];
            for (i, &sample) in chunk.iter().enumerate() {
                let at = |d| {
                    (n * PACKET_FRAMES + i)
                        .checked_sub(d)
                        .map_or(0., |j| signal[j])
                };
                frames[i] = [
                    0.2 * at(delay) - 0.08 * at(delay + 312) + 0.04 * at(delay + 541),
                    sample,
                ];
            }
            let out = processor.process(&frames);
            if n >= 32 {
                let power = frames.iter().map(|p| p[0] * p[0]).sum::<f32>();
                assert!(dot(&out, &out) < 0.001 * power, "delay {delay} packet {n}");
            }
        }
        let weights = processor.nlms.weights.clone();
        let speech: Vec<_> = (0..PACKET_FRAMES).map(|_| [noise(), noise()]).collect();
        let out = processor.process(&speech);
        assert_eq!(processor.nlms.weights, weights);
        let error = speech
            .iter()
            .zip(out)
            .map(|(p, y)| (y - p[0]).powi(2))
            .sum::<f32>();
        assert!(error < 0.1 * dot(&out, &out));
        assert_eq!(processor.process(&[[0., 0.2]; 17]), [0.; PACKET_FRAMES]);
        processor.select(Nlms, 1);
        assert!(processor.nlms.anchor.is_none());
        assert!(processor.alignment.history.is_empty());
    }
}

const MODES: [EchoMode; 4] = [Classic, Subtract, Aec3, Nlms];

#[tokio::test]
#[ignore = "local stereo meeting and Whisper runtime"]
async fn compare_whisper_modes() {
    let samples = replay_samples();
    let clip = samples
        .as_chunks::<2>()
        .0
        .chunks(25 * RATE as usize)
        .max_by_key(|clip| {
            clip.as_chunks::<PACKET_FRAMES>()
                .0
                .iter()
                .filter(|batch| {
                    (0..2).all(|ch| batch.iter().map(|p| p[ch] * p[ch]).sum::<f32>() > 0.015)
                })
                .count()
        })
        .unwrap();
    let root = crate::whisper::runtime().unwrap();
    let words = async |pcm: Vec<i16>| {
        let wav = crate::whisper::wav(&pcm).unwrap();
        crate::whisper::recognize(&root, &wav, "pl", "")
            .await
            .unwrap()
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect::<Vec<_>>()
    };
    let channel = |ch: usize| clip.iter().map(|p| super::super::pcm16(p[ch])).collect();
    let system = words(channel(1)).await;
    let raw = words(channel(0)).await;
    let shared = |a: &[String], b: &[String]| {
        a.windows(3)
            .filter(|x| b.windows(3).any(|y| y == *x))
            .count()
    };
    for mode in MODES {
        let mut processor = Processor::default();
        processor.select(mode, 0);
        let pcm = clip
            .chunks(PACKET_FRAMES)
            .flat_map(|batch| processor.process(batch).map(super::super::pcm16))
            .collect();
        assert!(!processor.fallback());
        let text = words(pcm).await;
        println!(
            "words {mode:?} raw={} sys={} raw_dup={} out={} dup={} common={}",
            raw.len(),
            system.len(),
            shared(&raw, &system),
            text.len(),
            shared(&text, &system),
            shared(&raw, &text)
        );
    }
}

fn replay_samples() -> Vec<f32> {
    let path = std::path::PathBuf::from(std::env::var_os("MINUTA_REPLAY_WAV").unwrap());
    crate::recording::replay(&path)
        .take(2 * RATE as usize * 120)
        .map(|s| s as f32 / 32768.)
        .collect()
}

#[test]
#[ignore = "local stereo recording specified by MINUTA_REPLAY_WAV"]
fn compare_echo() {
    let samples = replay_samples();
    let frames = samples.as_chunks::<2>().0;
    for mode in MODES {
        let mut real = Processor::default();
        let mut simulated = Processor::default();
        real.select(mode, 0);
        simulated.select(mode, 0);
        let mut active = 0;
        let mut changed = 0;
        let mut original = 0;
        let mut playback = 0;
        let mut before = 0.;
        let mut after = 0.;
        let mut overlap = 0.;
        let mut voice = 0.;
        let mut correlation = [0f64; 481];
        let threshold = PACKET_FRAMES as f32 * (115. / 32767f32).powi(2);
        for (i, batch) in frames.as_chunks::<PACKET_FRAMES>().0.iter().enumerate() {
            let out = real.process(batch);
            changed += usize::from(
                batch
                    .iter()
                    .zip(out)
                    .any(|(p, y)| super::super::pcm16(p[0]) != super::super::pcm16(y)),
            );
            original += usize::from(batch.iter().map(|x| x[0] * x[0]).sum::<f32>() > threshold);
            active += usize::from(dot(&out, &out) > threshold);
            playback += usize::from(batch.iter().map(|x| x[1] * x[1]).sum::<f32>() > threshold);
            // Alternate 5 s of echo alone with 5 s of double talk. The
            // independent voice comes from a different time in this file.
            let mixed = i % 200 >= 100;
            let mut input = [[0.; 2]; PACKET_FRAMES];
            let mut local = [0.; PACKET_FRAMES];
            for (j, pair) in input.iter_mut().enumerate() {
                let k = i * PACKET_FRAMES + j;
                let delayed = |d| k.checked_sub(d).map_or(0., |n| frames[n][1]);
                if mixed {
                    local[j] = delayed(72000) * 0.25;
                }
                *pair = [
                    local[j] + 0.18 * delayed(2400) + 0.08 * delayed(2712),
                    frames[k][1],
                ];
            }
            let filtered = simulated.process(&input);
            assert!(mode != Aec3 || (real.adaptive.is_some() && simulated.adaptive.is_some()));
            if i % 100 < 10 {
                continue;
            }
            if mixed {
                // Measure the local component during overlap, allowing up
                // to 20 ms of fixed latency for block processing.
                if input
                    .iter()
                    .zip(local)
                    .map(|(p, x)| (p[0] - x).powi(2))
                    .sum::<f32>()
                    > threshold
                    && dot(&local, &local) > threshold
                {
                    voice += dot(&local[..704], &local[..704]);
                    for (delay, sum) in correlation.iter_mut().enumerate() {
                        *sum += f64::from(dot(&local[..704], &filtered[delay..delay + 704]));
                    }
                    overlap += dot(&filtered, &filtered);
                }
            } else {
                before += input.iter().map(|x| x[0] * x[0]).sum::<f32>();
                after += dot(&filtered, &filtered);
            }
        }
        let estimated = correlation.into_iter().fold(0., f64::max);
        println!(
            "{mode:?} packets={} playback={playback} raw={original} active={active} echo_in={before} echo_out={after} voice_in={voice} local_cross={estimated} mixed_out={overlap} changed={changed}",
            frames.len() / PACKET_FRAMES
        );
    }
}
