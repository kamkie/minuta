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
#[ignore = "local stereo recording specified by MINUTA_REPLAY_WAV"]
fn compare_echo() {
    let path = std::path::PathBuf::from(std::env::var_os("MINUTA_REPLAY_WAV").unwrap());
    let samples: Vec<_> = crate::recording::replay(&path)
        .take(2 * RATE as usize * 120)
        .map(|s| s as f32 / 32768.)
        .collect();
    let frames = samples.as_chunks::<2>().0;
    for mode in [Classic, Subtract, Aec3] {
        let mut real = Processor::default();
        let mut simulated = Processor::default();
        real.select(mode, 0);
        simulated.select(mode, 0);
        let mut active = 0;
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
            "{mode:?} packets={} playback={playback} raw={original} active={active} echo_in={before} echo_out={after} voice_in={voice} local_cross={estimated} mixed_out={overlap}",
            frames.len() / PACKET_FRAMES
        );
    }
}
