//! The saved styles of AI Studio, and the panel section that picks and edits them.

use craft_photo::{
    behavior::IconId,
    theme::Variant,
    ui::{
        buttons::{Button, IconButton},
        contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _, Sizing},
        pickers::Select,
        sections::Section,
    },
};
use eframe::egui;

use super::{
    Editor, Preferences,
    panel::{icon_menu, small},
};

const BUILT_IN: &str = "TTPQ Comic Blend";
const BUILT_IN_TEXT: &str = "Painterly comic illustration with natural directional lighting, warm muted midtones, readable silhouettes and restrained linework.";
const TEXT_LIMIT: usize = 8000;
const NAME_LIMIT: usize = 60;

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub(super) struct Style {
    name: String,
    text: String,
}

/// The styles the user made, after the built-in one, and which of them is in use.
#[derive(Default, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub(super) struct Styles {
    saved: Vec<Style>,
    /// 0 is the built-in style, `n` is `saved[n - 1]`.
    picked: usize,
}

/// A style being written: a new one, or a saved one that is being changed.
pub(super) struct Draft {
    at: Option<usize>,
    name: String,
    text: String,
    focus: bool,
}

impl Styles {
    fn current(&self) -> Option<&Style> {
        self.saved.get(self.picked.checked_sub(1)?)
    }

    fn name(&self) -> &str {
        self.current().map_or(BUILT_IN, |style| &style.name)
    }

    pub(super) fn text(&self) -> &str {
        self.current().map_or(BUILT_IN_TEXT, |style| &style.text)
    }

    /// Takes over the one unnamed style that earlier versions kept.
    pub(super) fn adopt(&mut self, text: &str) {
        if !text.trim().is_empty() {
            let name = self.free_name("Phong cách của tôi");
            self.saved.push(Style {
                name,
                text: text.trim().into(),
            });
            self.picked = self.saved.len();
        }
    }

    fn taken(&self, name: &str, except: Option<usize>) -> bool {
        let name = name.trim().to_lowercase();
        name == BUILT_IN.to_lowercase()
            || self
                .saved
                .iter()
                .enumerate()
                .any(|(at, style)| Some(at) != except && style.name.to_lowercase() == name)
    }

    fn free_name(&self, name: &str) -> String {
        std::iter::once(name.to_owned())
            .chain((2..).map(|number| format!("{name} {number}")))
            .find(|name| !self.taken(name, None))
            .expect("an unused number")
    }

    /// Why `draft` can't be saved yet.
    fn problem(&self, draft: &Draft) -> Option<&'static str> {
        if draft.name.trim().is_empty() {
            Some("Nhập tên phong cách")
        } else if self.taken(&draft.name, draft.at) {
            Some("Tên này đã có")
        } else if draft.text.trim().is_empty() {
            Some("Nhập mô tả phong cách")
        } else {
            None
        }
    }

    fn keep(&mut self, draft: Draft) {
        let style = Style {
            name: draft.name.trim().into(),
            text: draft.text.trim().into(),
        };
        self.picked = match draft.at {
            Some(at) if at < self.saved.len() => {
                self.saved[at] = style;
                at + 1
            }
            _ => {
                self.saved.push(style);
                self.saved.len()
            }
        };
    }

    fn remove_current(&mut self) {
        if self.current().is_some() {
            self.saved.remove(self.picked - 1);
            self.picked = 0;
        }
    }

    fn copy_current(&self) -> Draft {
        Draft {
            at: None,
            name: self.free_name(&format!("{} (bản sao)", self.name())),
            text: self.text().into(),
            focus: true,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Edit,
    Copy,
    Delete,
}

impl Editor {
    pub(super) fn style_section(&mut self, ui: &mut egui::Ui, settings: &mut Preferences) {
        let (used, picked) = (settings.use_style, settings.styles.picked);
        let mut save = false;
        let title = if used {
            format!("Phong cách · {}", settings.styles.name())
        } else {
            "Phong cách".into()
        };
        let Preferences {
            use_style, styles, ..
        } = settings;
        Section::new(title)
            .initially_open(false)
            .gate(Bind::bound(use_style))
            .id_salt("photo-ai-style")
            .show(ui, |ui, _| {
                if let Some(draft) = &mut self.style_draft {
                    match draft_form(ui, styles, draft) {
                        Some(true) => {
                            styles.keep(self.style_draft.take().expect("the draft shown"));
                            save = true;
                        }
                        Some(false) => self.style_draft = None,
                        None => {}
                    }
                } else if self.style_delete {
                    ui.label(format!("Xóa phong cách “{}”?", styles.name()));
                    ui.horizontal(|ui| {
                        if Button::new("Xóa")
                            .variant(Variant::DANGER)
                            .show(ui)
                            .clicked()
                        {
                            styles.remove_current();
                            self.style_delete = false;
                            save = true;
                        }
                        if Button::new("Hủy").show(ui).clicked() {
                            self.style_delete = false;
                        }
                    });
                } else {
                    match style_row(ui, styles) {
                        Some(None) => {
                            self.style_draft = Some(Draft {
                                at: None,
                                name: String::new(),
                                text: String::new(),
                                focus: true,
                            });
                        }
                        Some(Some(Action::Copy)) => self.style_draft = Some(styles.copy_current()),
                        Some(Some(Action::Edit)) => {
                            self.style_draft = styles.current().map(|style| Draft {
                                at: Some(styles.picked - 1),
                                name: style.name.clone(),
                                text: style.text.clone(),
                                focus: true,
                            });
                        }
                        Some(Some(Action::Delete)) => self.style_delete = true,
                        None => {}
                    }
                    let weak = ui.visuals().weak_text_color();
                    ui.add(egui::Label::new(small(shortened(styles.text()), weak)).wrap())
                        .on_hover_text(styles.text());
                }
            });
        self.preferences_dirty |= settings.use_style != used || settings.styles.picked != picked;
        if save {
            // A saved style is on disk at once, not when the keyboard leaves the panel.
            match settings.save() {
                Ok(()) => self.say("Đã lưu danh sách phong cách."),
                Err(error) => self.fail(error),
            }
            ui.ctx().request_repaint();
        }
    }
}

/// The picker with its buttons. Returns what was asked for: a new style (`None`) or an action on the picked one.
#[allow(clippy::option_option)]
fn style_row(ui: &mut egui::Ui, styles: &mut Styles) -> Option<Option<Action>> {
    let own = styles.current().is_some();
    let mut asked = None;
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let entries = [
            Entry::new(Action::Edit, "Sửa tên và mô tả").enabled(own),
            Entry::new(Action::Copy, "Nhân bản"),
            Entry::new(Action::Delete, "Xóa…").enabled(own),
        ];
        if let Some(action) = icon_menu(ui, "more", "Thao tác với phong cách này", &entries) {
            asked = Some(Some(action));
        }
        if IconButton::new(IconId::new("plus"))
            .label("Phong cách mới")
            .tooltip("Phong cách mới")
            .show(ui)
            .clicked()
        {
            asked = Some(None);
        }
        let entries: Vec<_> = std::iter::once(BUILT_IN)
            .chain(styles.saved.iter().map(|style| style.name.as_str()))
            .enumerate()
            .map(|(at, name)| Entry::new(at, name.to_owned()))
            .collect();
        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
            Select::new("Phong cách", Bind::bound(&mut styles.picked), &entries)
                .sizing(Sizing::FillWidth)
                .show(ui);
        });
    });
    asked
}

/// The fields of a style. Returns whether to save it once the user has decided.
fn draft_form(ui: &mut egui::Ui, styles: &Styles, draft: &mut Draft) -> Option<bool> {
    let weak = ui.visuals().weak_text_color();
    let name = ui.add(
        egui::TextEdit::singleline(&mut draft.name)
            .id(egui::Id::unique("photo-ai-style-name"))
            .hint_text("Tên phong cách")
            .char_limit(NAME_LIMIT)
            .margin(egui::Margin::same(7))
            .desired_width(f32::INFINITY),
    );
    if std::mem::take(&mut draft.focus) {
        name.request_focus();
    }
    ui.add(
        egui::TextEdit::multiline(&mut draft.text)
            .id(egui::Id::unique("photo-ai-style-text"))
            .hint_text("Mô tả nét vẽ, ánh sáng, bảng màu, chất liệu…")
            .char_limit(TEXT_LIMIT)
            .desired_rows(4)
            .margin(egui::Margin::same(7))
            .desired_width(f32::INFINITY),
    );
    let problem = styles.problem(draft);
    ui.label(small(
        problem.unwrap_or("Chưa lưu. Lượt chạy vẫn dùng bản đã lưu."),
        weak,
    ));
    ui.horizontal(|ui| {
        let save = Button::new("Lưu")
            .variant(Variant::PRIMARY)
            .enabled(problem.is_none())
            .show(ui)
            .clicked();
        let cancel = Button::new("Hủy").show(ui).clicked();
        (save || cancel).then_some(save)
    })
    .inner
}

fn shortened(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= 140 {
        return line;
    }
    format!("{}…", line.chars().take(140).collect::<String>().trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(at: Option<usize>, name: &str, text: &str) -> Draft {
        Draft {
            at,
            name: name.into(),
            text: text.into(),
            focus: false,
        }
    }

    #[test]
    fn earlier_free_text_becomes_a_saved_style() {
        let old = r#"{"recent":["a"],"use_style":true,"style":" ink wash "}"#;
        let settings = Preferences::parse(old.as_bytes()).unwrap();
        assert!(settings.use_style);
        assert_eq!(settings.styles.name(), "Phong cách của tôi");
        assert_eq!(settings.styles.text(), "ink wash");
        // Read back from its own file it stays one style.
        let again = Preferences::parse(&serde_json::to_vec(&settings).unwrap()).unwrap();
        assert_eq!(again.styles.saved.len(), 1);
        assert_eq!(again.styles.picked, 1);

        let empty = Preferences::parse(br#"{"use_style":true,"style":""}"#).unwrap();
        assert_eq!(empty.styles.text(), BUILT_IN_TEXT);
    }

    #[test]
    fn styles_are_added_changed_copied_and_removed() {
        let mut styles = Styles::default();
        assert_eq!(styles.name(), BUILT_IN);
        styles.remove_current();
        assert_eq!(styles.text(), BUILT_IN_TEXT, "the built-in style stays");

        styles.keep(draft(None, " Mực ", "ink"));
        styles.keep(draft(None, "Dầu", "oil"));
        assert_eq!((styles.name(), styles.picked), ("Dầu", 2));

        assert!(styles.problem(&draft(None, "MỰC", "x")).is_some());
        assert!(styles.problem(&draft(None, BUILT_IN, "x")).is_some());
        assert!(styles.problem(&draft(None, "Mới", " ")).is_some());
        assert!(styles.problem(&draft(Some(0), "Mực", "x")).is_none());

        styles.keep(draft(Some(0), "Mực tàu", "ink wash"));
        assert_eq!((styles.name(), styles.text()), ("Mực tàu", "ink wash"));
        let copy = styles.copy_current();
        assert!(styles.problem(&copy).is_none());
        assert_eq!(copy.text, "ink wash");

        styles.remove_current();
        assert_eq!(styles.saved.len(), 1);
        assert_eq!(styles.name(), BUILT_IN);
    }

    #[test]
    fn a_missing_pick_falls_back_to_the_built_in_style() {
        let styles: Styles = serde_json::from_str(r#"{"saved":[],"picked":4}"#).unwrap();
        assert_eq!(styles.text(), BUILT_IN_TEXT);
    }
}
