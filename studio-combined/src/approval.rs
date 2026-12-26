use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    Ask,
    #[default]
    AutoReview,
    FullAccess,
}

impl Mode {
    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Ask => "Ask for approval",
            Self::AutoReview => "Approve for me",
            Self::FullAccess => "Full access",
        }
    }

    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::Ask => "Bạn duyệt khi Codex cần sửa tệp ngoài vùng làm việc hoặc dùng Internet.",
            Self::AutoReview => "Codex tự đánh giá các yêu cầu vượt quyền và hỏi bạn khi cần.",
            Self::FullAccess => "Codex có thể truy cập tệp trên máy và Internet với quyền tài khoản của bạn.",
        }
    }

    pub fn thread_params(self, params: &mut Value) {
        self.review_params(params);
        params["sandbox"] = json!(if self == Self::FullAccess { "danger-full-access" } else { "workspace-write" });
    }

    pub fn turn_params(self, params: &mut Value) {
        self.review_params(params);
        params["sandboxPolicy"] = if self == Self::FullAccess {
            json!({"type":"dangerFullAccess"})
        } else {
            json!({"type":"workspaceWrite","networkAccess":false})
        };
    }

    fn review_params(self, params: &mut Value) {
        params["approvalPolicy"] = json!(if self == Self::FullAccess { "never" } else { "on-request" });
        params["approvalsReviewer"] = json!(if self == Self::AutoReview { "auto_review" } else { "user" });
    }

}

pub struct Review {
    pub id: Value,
    pub thread: String,
    pub turn: String,
    kind: Kind,
    params: Value,
}

enum Kind {
    Command,
    Patch,
    Permissions,
}

impl Review {
    pub fn from_message(message: &Value) -> Option<Self> {
        let kind = match message["method"].as_str()? {
            "item/commandExecution/requestApproval" => Kind::Command,
            "item/fileChange/requestApproval" => Kind::Patch,
            "item/permissions/requestApproval" => Kind::Permissions,
            _ => return None,
        };
        let params = message["params"].clone();
        Some(Self {
            id: message.get("id")?.clone(),
            thread: params["threadId"].as_str()?.to_owned(),
            turn: params["turnId"].as_str()?.to_owned(),
            kind, params,
        })
    }

    pub fn response(&self, allow: bool) -> Value {
        let result = match self.kind {
            Kind::Permissions if allow => json!({"permissions":self.params["permissions"],"scope":"turn"}),
            Kind::Permissions => json!({"permissions":{},"scope":"turn"}),
            _ => json!({"decision":if allow { "accept" } else { "decline" }}),
        };
        json!({"id":self.id,"result":result})
    }

    pub fn item(&self) -> Option<&str> {
        self.params["itemId"].as_str()
    }

    pub fn details(&self, files: &[String]) -> (String, Vec<String>) {
        let mut details = Vec::new();
        for field in ["reason", "command", "cwd", "grantRoot"] {
            if let Some(value) = self.params[field].as_str().filter(|value| !value.is_empty()) {
                let value = match field {
                    "cwd" => format!("Thư mục làm việc · {value}"),
                    "grantRoot" => format!("Thư mục xin quyền · {value}"),
                    _ => value.to_owned(),
                };
                details.push(value);
            }
        }
        if let Some(host) = self.params["networkApprovalContext"]["host"].as_str() {
            details.push(format!("Máy chủ · {host}"));
        }
        match self.kind {
            Kind::Command => ("Codex xin chạy thao tác".into(), details),
            Kind::Patch => {
                details.extend_from_slice(files);
                ("Codex xin sửa tệp".into(), details)
            }
            Kind::Permissions => {
                if let Ok(permissions) = serde_json::to_string_pretty(&self.params["permissions"]) {
                    details.push(permissions);
                }
                ("Codex xin thêm quyền".into(), details)
            }
        }
    }

    pub fn can_approve(&self, files: &[String]) -> bool {
        match self.kind {
            Kind::Command => self.params["command"].as_str().is_some_and(|text| !text.is_empty())
                || self.params["networkApprovalContext"]["host"].as_str().is_some_and(|host| !host.is_empty()),
            Kind::Patch => !files.is_empty() || self.params["grantRoot"].is_string(),
            Kind::Permissions => self.params["permissions"].as_object().is_some_and(|permissions| !permissions.is_empty()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_permission_reply_is_limited_to_the_requested_turn() {
        let message = json!({"id":7,"method":"item/permissions/requestApproval","params":{
            "threadId":"thread","turnId":"turn","permissions":{"network":{"enabled":true}},
        }});
        let review = Review::from_message(&message).unwrap();
        assert_eq!(review.response(true), json!({"id":7,"result":{
            "permissions":{"network":{"enabled":true}},"scope":"turn"
        }}));
        assert_eq!(review.response(false), json!({"id":7,"result":{"permissions":{},"scope":"turn"}}));
    }

    #[test]
    fn standard_modes_map_to_native_policies() {
        let mut params = json!({});
        Mode::Ask.thread_params(&mut params);
        assert_eq!(params, json!({"sandbox":"workspace-write","approvalPolicy":"on-request","approvalsReviewer":"user"}));
        Mode::AutoReview.turn_params(&mut params);
        assert_eq!(params["sandboxPolicy"], json!({"type":"workspaceWrite","networkAccess":false}));
        assert_eq!(params["approvalsReviewer"], "auto_review");
        Mode::FullAccess.turn_params(&mut params);
        assert_eq!(params["sandboxPolicy"]["type"], "dangerFullAccess");
        assert_eq!(params["approvalPolicy"], "never");
    }
}
