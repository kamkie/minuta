use serde_json::{Value, json};
use std::time::Instant;
use windows_sys::Win32::{
    Foundation::FILETIME,
    System::{
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
        Threading::{GetCurrentProcess, GetProcessTimes},
    },
};

fn process() -> Option<(u64, usize)> {
    let ticks =
        |time: FILETIME| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
    let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
    let mut memory = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = std::mem::size_of_val(&memory) as u32;
    // The EX structure extends PROCESS_MEMORY_COUNTERS and the API takes its full byte size.
    unsafe {
        let handle = GetCurrentProcess();
        if GetProcessTimes(handle, &mut start, &mut end, &mut kernel, &mut user) == 0
            || GetProcessMemoryInfo(handle, (&raw mut memory).cast(), size) == 0
        {
            return None;
        }
    }
    Some((ticks(kernel) + ticks(user), memory.PrivateUsage))
}

#[derive(Default)]
pub struct Metrics {
    first: Option<(Instant, u64)>,
    pub cpu: f64,
    pub memory: usize,
    peak: usize,
    last: Option<Instant>,
    pub gaps: Vec<u64>,
    pub delays: Vec<u64>,
    pub turns: [usize; 2],
    pub draining: Option<Instant>,
    pub drain_ms: u64,
}

fn p95(values: &[u64]) -> Option<u64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    let index = (sorted.len() * 95).div_ceil(100) - 1;
    Some(*sorted.select_nth_unstable(index).1)
}
impl Metrics {
    pub fn sample(&mut self, active: bool) {
        let now = Instant::now();
        if let Some(last) = self.last.take()
            && active
        {
            self.gaps.push(now.duration_since(last).as_millis() as u64);
        }
        if active {
            self.last = Some(now);
        }
        if let Some((ticks, bytes)) = process() {
            let (start, cpu) = *self.first.get_or_insert((now, ticks));
            let elapsed = now.duration_since(start).as_secs_f64();
            if elapsed > 0.1 {
                self.cpu = (ticks - cpu) as f64 / 100_000. / elapsed;
            }
            self.memory = bytes;
            self.peak = self.peak.max(bytes);
        }
    }

    pub fn report(&self, ms: u64, warnings: usize, local: bool, file: bool) -> Value {
        json!({
            "source": if file{"archive"}else{"devices"},
            "audio_ms":ms, "local_whisper":local, "turns":self.turns,
            "caption_delay_p95_ms":p95(&self.delays), "caption_delay_max_ms":self.delays.iter().max(),
            "ui_poll_p95_ms":p95(&self.gaps), "ui_poll_max_ms":self.gaps.iter().max(),
            "ui_poll_count":self.gaps.len(), "warnings":warnings,
            "process_cpu_percent_of_one_core":self.cpu, "process_peak_private_bytes":self.peak,
            "finalization_ms":self.drain_ms
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn percentile_handles_short_sessions() {
        assert_eq!(super::p95(&[]), None);
        assert_eq!(super::p95(&[4, 1]), Some(4));
        assert_eq!(super::p95(&(1..=100).rev().collect::<Vec<_>>()), Some(95));
    }
}
