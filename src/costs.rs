use crate::{
    pricing::Charge,
    store::{self, Result},
};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Report {
    pub speech: String,
    pub audio_ms: [u64; 2],
    pub audio_usd: Option<f64>,
    pub llm_usd: f64,
    pub missing: u64,
    pub tasks: Vec<Task>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Task {
    mode: String,
    model: String,
    calls: u64,
    input: u64,
    cached: u64,
    output: u64,
    usd: f64,
    missing: u64,
}

impl Report {
    pub fn new(speech: &str) -> Self {
        let mut bill = Self {
            speech: speech.into(),
            ..Default::default()
        };
        bill.audio([0, 0]);
        bill
    }
    pub fn audio(&mut self, ms: [u64; 2]) {
        // Duration pricing for OpenAI and published blended estimate for
        // Gemini Transcribe Live (audio input + typical text output), 2026-12-14.
        self.audio_ms = ms;
        let rate = match self.speech.as_str() {
            "whisper" => Some(0.0),
            "gpt-live-transcribe" => Some(0.017),
            "gpt-transcribe" => Some(0.0045),
            "gemini-transcribe-live-1" => Some(0.0064),
            _ => None,
        };
        self.audio_usd =
            rate.map(|per_minute| ms.iter().sum::<u64>() as f64 / 60_000.0 * per_minute);
    }
    pub fn add(&mut self, mode: &str, model: &str, charge: Charge) {
        let index = self
            .tasks
            .iter()
            .position(|t| t.model == model && t.mode == mode)
            .unwrap_or_else(|| {
                self.tasks.push(Task {
                    mode: mode.into(),
                    model: model.into(),
                    ..Default::default()
                });
                self.tasks.len() - 1
            });
        let task = &mut self.tasks[index];
        task.calls += 1;
        task.input += charge.input;
        task.cached += charge.cached;
        task.output += charge.output;
        if let Some(price) = charge.usd {
            task.usd += price;
            self.llm_usd += price;
        } else {
            task.missing += 1;
            self.missing += 1;
        }
    }
    pub fn save(&self, dir: &Path) -> Result<()> {
        store::replace(
            &dir.join("costs.json"),
            serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?,
        )
    }
    pub fn load(dir: &Path) -> Option<Self> {
        serde_json::from_slice(&std::fs::read(dir.join("costs.json")).ok()?).ok()
    }
    pub fn markdown(&self) -> String {
        let audio = self
            .audio_usd
            .map_or_else(|| "brak stawki".into(), |v| format!("{v:.6} USD"));
        let llm = if self.missing > 0 {
            format!(
                "{:.6} USD (bez wyceny dla {} wywołań)",
                self.llm_usd, self.missing
            )
        } else {
            format!("{:.6} USD", self.llm_usd)
        };
        let total = self.audio_usd.unwrap_or_default() + self.llm_usd;
        let label = if self.audio_usd.is_none() || self.missing > 0 {
            "Suma częściowa"
        } else {
            "Razem"
        };
        format!(
            "## Szacowany koszt API\n\n- Transkrypcja ({}) — {audio}\n- Analiza — {llm}\n- {label} — {total:.6} USD\n\n",
            self.speech
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sums_audio_lanes_without_double_counting_meter_reads() {
        let mut r = Report::new("gpt-live-transcribe");
        r.audio([15000, 30000]);
        r.audio([30000, 30000]);
        assert_eq!(r.audio_usd, Some(0.017));
        for (engine, usd) in [
            ("gpt-transcribe", 0.0045),
            ("gemini-transcribe-live-1", 0.0064),
            ("whisper", 0.0),
        ] {
            let mut r = Report::new(engine);
            r.audio([0, 60000]);
            assert_eq!(r.audio_usd, Some(usd));
        }
    }
    #[test]
    fn unknown_model_keeps_partial_total_and_persisted_breakdown() {
        let mut r = Report::new("whisper");
        for mode in ["hint", "summary", "hint"] {
            r.add(
                mode,
                "model",
                Charge {
                    input: 200,
                    cached: 40,
                    output: 50,
                    usd: Some(0.005),
                },
            );
        }
        r.add(
            "ask",
            "unknown",
            Charge {
                input: 40,
                cached: 0,
                output: 20,
                usd: None,
            },
        );
        let saved: Report = serde_json::from_slice(&serde_json::to_vec(&r).unwrap()).unwrap();
        assert_eq!(saved.tasks.len(), 3);
        assert_eq!(saved.tasks[0].calls, 2);
        assert_eq!(saved.tasks[0].input, 400);
        assert_eq!(saved.missing, 1);
        assert!(saved.markdown().contains("Suma częściowa — 0.015000 USD"));
    }
}
