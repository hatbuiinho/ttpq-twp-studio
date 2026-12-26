use std::{collections::{HashMap, HashSet}, path::{Path, PathBuf}};

use eframe::egui;
use serde_json::Value;

use crate::settings::Skill;

struct Entry {
    skill: Skill,
    description: String,
}

#[derive(Default)]
pub struct Catalog {
    entries: Vec<Entry>,
    by_name: HashMap<String, usize>,
}

impl Catalog {
    /// Duplicate names use configured paths first, then the server's discovery order.
    pub fn from_wire(result: &Value, preferred: &[&Path]) -> Self {
        let mut entries: Vec<_> = result["data"].as_array().into_iter().flatten()
            .flat_map(|group| group["skills"].as_array().into_iter().flatten())
            .filter_map(Entry::from_wire)
            .collect();
        entries.sort_by_key(|entry| {
            preferred.iter().position(|path| **path == entry.skill.path).unwrap_or(usize::MAX)
        });
        let mut names = HashSet::new();
        entries.retain(|entry| names.insert(entry.skill.name.to_ascii_lowercase()));
        entries.sort_by_key(|entry| entry.skill.name.to_ascii_lowercase());
        let by_name = entries.iter().enumerate()
            .map(|(index, entry)| (entry.skill.name.to_ascii_lowercase(), index))
            .collect();
        Self { entries, by_name }
    }

    pub fn count(&self) -> usize {
        self.entries.len()
    }

    pub fn skills(&self) -> impl Iterator<Item = &Skill> {
        self.entries.iter().map(|entry| &entry.skill)
    }

    pub fn contains(&self, skill: &Skill) -> bool {
        self.get(&skill.name).is_some_and(|entry| entry.skill.path == skill.path)
    }

    fn get(&self, name: &str) -> Option<&Entry> {
        self.by_name.get(&name.to_ascii_lowercase()).map(|&index| &self.entries[index])
    }

    pub fn suggestions(&self, word: &str, width: f32, detail_color: egui::Color32) -> Option<Vec<egui::Suggestion>> {
        let prefix = word.strip_prefix('$')?;
        if !prefix.chars().all(is_skill_char) {
            return Some(Vec::new());
        }
        let prefix = prefix.to_ascii_lowercase();
        Some(self.entries.iter()
            .filter(|entry| entry.skill.name.to_ascii_lowercase().starts_with(&prefix))
            .map(|entry| {
                let full = format!("{}{}", '$', entry.skill.name);
                let text_width = (width - 38.0).max(56.0);
                let limit = (text_width / 8.5).floor() as usize;
                let shown = if full.len() > limit {
                    format!("{}…", &full[..limit.saturating_sub(1)])
                } else {
                    full.clone()
                };
                let mut job = egui::text::LayoutJob::default();
                job.wrap.max_width = text_width;
                job.append(&shown, 0.0, egui::TextFormat::simple(
                    egui::FontId::proportional(14.0), egui::Color32::PLACEHOLDER,
                ));
                if !entry.description.is_empty() {
                    job.append("\n", 0.0, egui::TextFormat::default());
                    job.append(&entry.description, 0.0, egui::TextFormat::simple(
                        egui::FontId::proportional(12.0), detail_color,
                    ));
                }
                egui::Suggestion::new(format!("{full} ")).content(egui::WidgetText::from(job))
            }).collect())
    }

    pub fn selected(&self, prompt: &str, default: Option<&Skill>) -> Vec<Skill> {
        let mut selected = Vec::new();
        let mut names = HashSet::new();
        if let Some(skill) = default {
            names.insert(skill.name.to_ascii_lowercase());
            selected.push(skill.clone());
        }
        for (index, _) in prompt.match_indices('$') {
            if prompt[..index].chars().next_back().is_some_and(|previous| !mention_boundary(previous)) {
                continue;
            }
            let tail = &prompt[index + 1..];
            let end = tail.find(|c: char| !is_skill_char(c)).unwrap_or(tail.len());
            let name = &tail[..end];
            if tail[end..].chars().next().is_some_and(|next| next.is_alphanumeric() || next == '/') {
                continue;
            }
            if let Some(entry) = self.get(name)
                && names.insert(entry.skill.name.to_ascii_lowercase())
            {
                selected.push(entry.skill.clone());
            }
        }
        selected
    }
}

impl Entry {
    fn from_wire(value: &Value) -> Option<Self> {
        if value["enabled"] != true {
            return None;
        }
        let name = value["name"].as_str()?;
        if name.is_empty() || !name.chars().all(is_skill_char) {
            return None;
        }
        let path = PathBuf::from(value["path"].as_str()?);
        if !path.is_absolute() {
            return None;
        }
        let path = path.canonicalize().unwrap_or(path);
        let description = value["interface"]["shortDescription"].as_str()
            .or_else(|| value["shortDescription"].as_str())
            .or_else(|| value["description"].as_str())
            .unwrap_or("")
            .chars().take(80).collect();
        Some(Self { skill: Skill { name: name.to_owned(), path }, description })
    }
}

fn is_skill_char(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '-' | '_')
}

pub fn mention_boundary(character: char) -> bool {
    character.is_whitespace() || matches!(character, '(' | '[' | '{')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn skill_rows_show_the_name_above_the_description_at_panel_width() {
        let catalog = Catalog::from_wire(&json!({"data":[{"skills":[{
            "name":"1devtool-browser-mcp","path":"/tmp/browser/SKILL.md","enabled":true,
            "description":"A long description remains below the skill name at the width of the chat panel."
        }]}]}), &[]);
        let output = catalog.suggestions("$", 252.0, egui::Color32::GRAY).unwrap();
        let atom = output[0].content.iter().next().unwrap();
        let egui::AtomKind::Text(egui::WidgetText::LayoutJob(job)) = &atom.kind else {
            panic!("skill suggestion should use one multiline label");
        };
        let ctx = egui::Context::default();
        ctx.run_ui(egui::RawInput::default(), |ui| {
            let galley = ui.fonts_mut(|fonts| fonts.layout_job((**job).clone()));
            let first: String = galley.rows[0].glyphs.iter().map(|glyph| glyph.chr).collect();
            assert_eq!(first, "$1devtool-browser-mcp");
            assert!(galley.rows.len() >= 2);
            assert!(galley.size().x <= 252.0);
        }).textures_delta.clear();
    }

    #[test]
    fn offers_enabled_skills_and_resolves_multiple_exact_mentions() {
        let output = json!({"data":[{"skills":[
            {"name":"lettering","path":"/tmp/first/lettering/SKILL.md","enabled":true},
            {"name":"lettering","path":"/tmp/preferred/lettering/SKILL.md","enabled":true},
            {"name":"proofread","path":"/tmp/proofread/SKILL.md","enabled":true},
            {"name":"disabled","path":"/tmp/disabled/SKILL.md","enabled":false}
        ]}]});
        let preferred = Path::new("/tmp/preferred/lettering/SKILL.md");
        let catalog = Catalog::from_wire(&output, &[preferred]);
        assert_eq!(catalog.count(), 2);
        assert_eq!(catalog.suggestions("$LET", 280.0, egui::Color32::GRAY).unwrap()[0].insert, "$lettering ");
        assert!(catalog.suggestions("$disabled", 280.0, egui::Color32::GRAY).unwrap().is_empty());
        assert!(catalog.suggestions("@proof", 280.0, egui::Color32::GRAY).is_none());

        let selected = catalog.selected("Dùng ($proofread), $LETTERING và $proofread. Mã ABC$lettering. Giá $10.", None);
        assert_eq!(selected.iter().map(|skill| skill.name.as_str()).collect::<Vec<_>>(), ["proofread", "lettering"]);
        assert_eq!(selected[1].path, preferred);
        let default = &selected[1];
        assert_eq!(catalog.selected("$lettering $proofread", Some(default)).len(), 2);
        assert!(catalog.selected("ABC$lettering $proofread-extra $disabled", None).is_empty());
    }
}
