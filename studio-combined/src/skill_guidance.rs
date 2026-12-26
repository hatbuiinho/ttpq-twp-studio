use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::settings::Skill;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Session {
    pub pinned: Vec<Skill>,
    pub automatic_paused: bool,
    pub guide: Option<Guide>,
}

impl Session {
    pub fn is_empty(&self) -> bool {
        self.pinned.is_empty() && !self.automatic_paused && self.guide.is_none()
    }

    pub fn exit(&mut self) {
        self.pinned.clear();
        self.guide = None;
        self.automatic_paused = true;
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    NeedsInput,
    Review,
    Ready,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Action {
    pub label: String,
    pub prompt: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Guide {
    pub position: usize,
    pub skills: Vec<Skill>,
    pub step: Option<Step>,
    pub summary: String,
    pub actions: Vec<Action>,
}

impl Guide {
    pub fn title(&self) -> &'static str {
        match self.step {
            Some(Step::NeedsInput) => "Cần thêm thông tin",
            Some(Step::Review) => "Đến bước xem lại",
            Some(Step::Ready) => "Kết quả đã sẵn sàng",
            None => "Bước tiếp theo",
        }
    }
}

#[derive(Deserialize)]
pub struct Reply {
    pub text: String,
    step: Step,
    summary: String,
    actions: Vec<Action>,
}

impl Reply {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let text = text.strip_prefix("```json").and_then(|body| body.strip_suffix("```"))
            .unwrap_or(text);
        let mut reply: Self = serde_json::from_str(text).ok()?;
        reply.text = reply.text.trim().to_owned();
        reply.summary = reply.summary.trim().chars().take(240).collect();
        reply.actions.retain(|action| !action.label.trim().is_empty() && action.prompt.chars().count() <= 800);
        reply.actions.truncate(if reply.step == Step::Ready { 1 } else { 2 });
        for action in &mut reply.actions {
            action.label = action.label.trim().chars().take(60).collect();
            action.prompt = action.prompt.trim_start().to_owned();
        }
        Some(reply)
    }

    pub fn guide(self, position: usize, skills: Vec<Skill>) -> Guide {
        Guide { position, skills, step: Some(self.step), summary: self.summary, actions: self.actions }
    }
}

pub fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "text": {"type": "string"},
            "step": {"type": "string", "enum": ["needs_input", "review", "ready"]},
            "summary": {"type": "string"},
            "actions": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {"label": {"type": "string"}, "prompt": {"type": "string"}},
                    "required": ["label", "prompt"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["text", "step", "summary", "actions"],
        "additionalProperties": false
    })
}

pub fn instructions(guide: Option<&Guide>, messages: &[(String, String)]) -> String {
    let prior = guide.map(|guide| {
        let result: String = messages.get(guide.position).map_or("", |(_, text)| text)
            .chars().take(8000).collect();
        json!({"step": guide.step, "summary": guide.summary, "recent_result": result})
    });
    format!(
        "Studio guidance for this turn. Follow the attached skills and handle the current user request. \
         This instruction only specifies how to present the final response in Studio. Put your normal \
         response in text, including any actual output links required by the skill. Use needs_input \
         when user input is required, review when the user can review or refine a result or advance \
         to another step, and ready when the requested result is complete. In summary, state the \
         specific next thing the user can do, or briefly describe the finished result. Keep the skill's \
         confirmation and review gates. In actions, suggest up to two specific ways to continue, \
         grounded in the skill's instructions and actual progress. For ready, suggest at most one \
         optional follow-up. Each action has a short button label and a suggested chat prompt that \
         Studio places in the composer for review. Use an empty prompt to focus the composer for \
         free-form input. Use the user's language throughout. Return the final response in the \
         requested JSON schema. The prior state for these same skills is {prior}.",
        prior = json!(prior),
    )
}

pub fn combine(default: Option<&Skill>, pinned: &[Skill]) -> Vec<Skill> {
    default.into_iter().chain(pinned.iter().filter(|skill|
        default.is_none_or(|default| !default.name.eq_ignore_ascii_case(&skill.name))))
        .cloned().collect()
}
