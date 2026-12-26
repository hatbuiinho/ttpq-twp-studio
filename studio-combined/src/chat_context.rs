use std::time::{Duration, Instant};

use serde_json::Value;

pub const AUTO_PERCENT: u64 = 80;
const TIMEOUT: Duration = Duration::from_secs(120);

pub struct Usage {
    pub used: u64,
    pub window: Option<u64>,
}

impl Usage {
    pub fn read(value: &Value) -> Option<Self> {
        Some(Self {
            used: value["last"]["totalTokens"].as_u64()?,
            window: value["modelContextWindow"].as_u64().filter(|window| *window > 0),
        })
    }

    pub fn fraction(&self) -> Option<f32> {
        self.window.map(|window| (self.used as f64 / window as f64).min(1.0) as f32)
    }

    pub fn threshold(window: u64) -> u64 {
        (u128::from(window) * u128::from(AUTO_PERCENT)).div_ceil(100) as u64
    }
}

#[derive(Default)]
pub struct Context {
    sample_turn: Option<String>,
    compacted_turn: Option<String>,
    finished_turn: Option<String>,
    attempted_turn: Option<String>,
    compacting_turn: Option<String>,
    pub pending: Option<Compaction>,
    pub note: Option<String>,
}

pub struct Compaction {
    pub request: u64,
    started: Instant,
    turn: Option<String>,
}

impl Context {
    pub fn sample(&mut self, turn: Option<&str>) {
        self.sample_turn = turn.map(str::to_owned);
    }

    pub fn new_user_turn(&mut self) {
        self.finished_turn = None;
    }

    pub fn user_turn_finished(&mut self, turn: Option<&str>) {
        self.finished_turn = turn.map(str::to_owned);
    }

    pub fn should_compact(&self, usage: &Value) -> bool {
        let Some(turn) = self.finished_turn.as_deref() else { return false };
        self.pending.is_none()
            && self.sample_turn.as_deref() == Some(turn)
            && self.compacted_turn.as_deref() != Some(turn)
            && self.attempted_turn.as_deref() != Some(turn)
            && Usage::read(usage).is_some_and(|usage|
                usage.window.is_some_and(|window| usage.used >= Usage::threshold(window)))
    }

    pub fn attempted(&mut self) {
        self.attempted_turn.clone_from(&self.finished_turn);
    }

    pub fn requested(&mut self, request: u64) {
        self.attempted();
        self.pending = Some(Compaction { request, started: Instant::now(), turn: None });
        self.note = None;
    }

    pub fn started(&mut self, turn: &str) {
        if [self.compacted_turn.as_deref(), self.attempted_turn.as_deref()].contains(&Some(turn)) { return; }
        if let Some(pending) = &mut self.pending && pending.turn.is_none() {
            pending.turn = Some(turn.to_owned());
        }
    }

    pub fn item_started(&mut self, turn: &str) {
        self.started(turn);
        self.compacting_turn = Some(turn.to_owned());
    }

    pub fn is_compacting(&self) -> bool {
        self.pending.is_some() || self.compacting_turn.is_some()
    }

    pub fn compacted(&mut self, turn: &str, usage: &mut Value) {
        if self.compacting_turn.as_deref() == Some(turn) { self.compacting_turn = None; }
        if self.compacted_turn.as_deref() == Some(turn) { return; }
        self.compacted_turn = Some(turn.to_owned());
        self.sample_turn = None;
        if let Some(map) = usage.as_object_mut() { map.remove("last"); }
        self.note = Some("Đã nén ngữ cảnh.".into());
    }

    pub fn completed(&mut self, turn: &str, status: &str, usage: &mut Value) {
        if self.compacting_turn.as_deref() == Some(turn) { self.compacting_turn = None; }
        if self.pending.as_ref().and_then(|pending| pending.turn.as_deref()) != Some(turn) {
            return;
        }
        self.pending = None;
        if status == "completed" {
            self.compacted(turn, usage);
        } else {
            self.note = Some("Codex chưa hoàn tất nén ngữ cảnh.".into());
        }
    }

    pub fn failed(&mut self, message: String) {
        self.pending = None;
        self.compacting_turn = None;
        self.note = Some(message);
    }

    pub fn poll(&mut self) {
        if self.pending.as_ref().is_some_and(|pending| pending.started.elapsed() >= TIMEOUT) {
            self.failed("Codex chưa xác nhận đã nén ngữ cảnh.".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn compaction_uses_latest_context_and_the_active_models_window() {
        let mut context = Context::default();
        let mut usage = json!({"last":{"totalTokens":81_000},"total":{"totalTokens":2_000_000},"modelContextWindow":100_000});
        assert!(!context.should_compact(&usage));
        context.user_turn_finished(Some("one"));
        assert!(!context.should_compact(&usage));
        context.sample(Some("one"));
        assert!(context.should_compact(&usage));
        context.new_user_turn();
        assert!(!context.should_compact(&usage));
        context.user_turn_finished(Some("one"));
        usage["modelContextWindow"] = json!(200_000);
        assert!(!context.should_compact(&usage));
        usage["modelContextWindow"] = Value::Null;
        assert!(!context.should_compact(&usage));
        usage["modelContextWindow"] = json!(100_000);
        context.compacted("one", &mut usage);
        assert!(Usage::read(&usage).is_none());
        assert_eq!(usage["total"]["totalTokens"], 2_000_000);
        context.sample(Some("one"));
        usage["last"] = json!({"totalTokens":90_000});
        assert!(!context.should_compact(&usage));
    }

    #[test]
    fn compaction_ack_does_not_finish_the_standalone_turn() {
        let mut context = Context::default();
        let mut usage = json!({"last":{"totalTokens":82_000},"modelContextWindow":100_000});
        context.user_turn_finished(Some("last user turn"));
        context.requested(18);
        context.started("last user turn");
        context.started("compact");
        context.completed("unrelated", "completed", &mut usage);
        assert!(context.pending.is_some());
        context.compacted("compact", &mut usage);
        context.sample(Some("compact"));
        usage["last"] = json!({"totalTokens":21_000});
        context.completed("compact", "completed", &mut usage);
        assert!(context.pending.is_none());
        assert_eq!(Usage::read(&usage).unwrap().used, 21_000);
    }
}
