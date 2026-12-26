use std::{ops::Range, sync::Arc};

use craft_flow::{FBlock, FTable, Flow, Fmt, Inline, Kind, Para};
use designcraft_ui_egui::theme::{Tokens, semibold};
use eframe::egui::{
    self, Color32, FontId, Frame, Grid, Label, RichText, ScrollArea, Stroke, TextStyle, Ui,
    cache::{ComputerMut, FrameCache},
    text::{LayoutJob, TextFormat},
};
use url::Url;

#[derive(Default)]
struct Parser;

impl ComputerMut<&str, Arc<Flow>> for Parser {
    fn compute(&mut self, text: &str) -> Arc<Flow> {
        Arc::new(craft_markdown::parse(text))
    }
}

pub fn message(ui: &mut Ui, role: &str, text: &str) {
    if text.is_empty() {
        return;
    }
    if role != "Codex" {
        ui.add(Label::new(text).wrap().selectable(true));
        return;
    }
    let flow = ui.memory_mut(|memory| {
        memory.caches.cache::<FrameCache<Arc<Flow>, Parser>>().get(text).clone()
    });
    let theme = Tokens::get(ui.ctx());
    blocks(ui, &flow.blocks, false, &theme);
}

fn blocks(ui: &mut Ui, blocks: &[FBlock], header: bool, theme: &Tokens) {
    let mut rows = blocks.iter().enumerate().peekable();
    let mut counters = [None; 9];
    while let Some((index, block)) = rows.next() {
        ui.push_id(index, |ui| match block {
            FBlock::Para(para) => {
                if let Some(list) = para.list {
                    let level = usize::from(list.level.min(8));
                    counters[level + 1..].fill(None);
                    let marker = if list.ordered {
                        let current: u32 = counters[level].unwrap_or(list.start);
                        counters[level] = Some(current.saturating_add(1));
                        format!("{current}.")
                    } else {
                        counters[level] = None;
                        "•".to_owned()
                    };
                    ui.horizontal_top(|ui| {
                        ui.add_space((12.0 * level as f32).min(ui.available_width() * 0.3));
                        ui.label(RichText::new(marker).weak());
                        ui.vertical(|ui| paragraph(ui, para, header, theme));
                    });
                } else if let Some(level) = para.item {
                    ui.horizontal_top(|ui| {
                        ui.add_space((12.0 * (f32::from(level) + 1.0)).min(ui.available_width() * 0.3));
                        ui.vertical(|ui| paragraph(ui, para, header, theme));
                    });
                } else {
                    counters.fill(None);
                    if para.kind == Kind::Code {
                        let mut code = para.text();
                        while let Some((_, FBlock::Para(line))) = rows.peek() {
                            if line.kind != Kind::Code || line.list.is_some() || line.item.is_some() {
                                break;
                            }
                            code.push('\n');
                            code.push_str(&line.text());
                            rows.next();
                        }
                        code_block(ui, &code, theme);
                    } else {
                        paragraph(ui, para, header, theme);
                    }
                }
            }
            FBlock::Table(table) => {
                counters.fill(None);
                render_table(ui, table, theme);
            }
        });
    }
}

fn paragraph(ui: &mut Ui, para: &Para, header: bool, theme: &Tokens) {
    match para.kind {
        Kind::Rule => { ui.separator(); }
        Kind::Code => code_block(ui, &para.text(), theme),
        Kind::Quote => {
            Frame::new().fill(theme.input).corner_radius(5).inner_margin(8).show(ui, |ui| {
                inlines(ui, para, header, theme);
            });
        }
        _ => inlines(ui, para, header, theme),
    }
}

fn inlines(ui: &mut Ui, para: &Para, header: bool, theme: &Tokens) {
    let bold_heading = matches!(para.kind, Kind::Title | Kind::Heading(_));
    let body = TextStyle::Body.resolve(ui.style());
    let size = match para.kind {
        Kind::Title | Kind::Heading(1) => body.size + 6.0,
        Kind::Heading(2) => body.size + 4.0,
        Kind::Heading(_) => body.size + 2.0,
        _ => body.size,
    };
    let mut job = LayoutJob::default();
    job.wrap.max_width = ui.available_width().max(1.0);
    job.language = ui.language();
    let mut offset = 0;
    let mut links = Vec::new();
    let plain = Fmt::default();
    for inline in &para.inlines {
        let (text, format) = match inline {
            Inline::Text(text, format) => (text.as_str(), format),
            Inline::Image(image) => (image.alt.as_str(), &plain),
            Inline::Figure(alt) => (alt.as_str(), &plain),
            _ => continue,
        };
        let next = offset + text.chars().count();
        let link = format.link.as_deref().and_then(web_link);
        let color = if link.is_some() {
            theme.accent_strong
        } else if bold_heading || header || format.bold {
            theme.text_strong
        } else {
            theme.text
        };
        let font = if format.code {
            FontId::monospace(size)
        } else if bold_heading || header || format.bold {
            semibold(size)
        } else {
            FontId::new(size, body.family.clone())
        };
        job.append(text, 0.0, TextFormat {
            font_id: font,
            color,
            italics: format.italic,
            underline: if link.is_some() || format.underline { Stroke::new(1.0, color) } else { Stroke::NONE },
            strikethrough: if format.strike { Stroke::new(1.0, color) } else { Stroke::NONE },
            background: if format.code { theme.input } else { Color32::TRANSPARENT },
            ..Default::default()
        });
        if let Some(link) = link {
            links.push((offset..next, link));
        }
        offset = next;
    }
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    let response = ui.add(Label::new(galley.clone()).selectable(true));
    if !links.is_empty()
        && let Some(pointer) = response.hover_pos()
        && let Some(link) = link_at(&galley, pointer - response.rect.min, &links)
    {
        response.ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        let clicked = response.clicked();
        response.on_hover_text(link.as_str());
        if clicked && let Err(error) = craft_platform::open::open_external(link.as_str()) {
            eprintln!("Không mở được liên kết: {error}");
        }
    }
}

fn web_link(text: &str) -> Option<Url> {
    Url::parse(text).ok().filter(|url| {
        matches!(url.scheme(), "https" | "http")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
    })
}

fn link_at<'a>(
    galley: &egui::Galley,
    pos: egui::Vec2,
    links: &'a [(Range<usize>, Url)],
) -> Option<&'a Url> {
    let mut offset = 0;
    for row in &galley.rows {
        if row.rect().contains(pos.to_pos2()) {
            let x = pos.x - row.pos.x;
            let column = row.glyphs.iter().position(|glyph| {
                x >= glyph.pos.x && x < glyph.pos.x + glyph.advance_width
            })?;
            return links.iter().find_map(|(range, url)| range.contains(&(offset + column)).then_some(url));
        }
        offset += row.glyphs.len() + usize::from(row.ends_with_newline);
    }
    None
}

fn code_block(ui: &mut Ui, code: &str, theme: &Tokens) {
    let width = ui.available_width();
    Frame::new().fill(theme.input).corner_radius(7).inner_margin(8).show(ui, |ui| {
        ui.set_width((width - 16.0).max(1.0));
        let toolbar_size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(toolbar_size, egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("Sao chép").clicked() {
                ui.ctx().copy_text(code.to_owned());
            }
        });
        ScrollArea::horizontal().show(ui, |ui| {
            ui.add(Label::new(RichText::new(code).monospace()).extend().selectable(true));
        });
    });
}

fn render_table(ui: &mut Ui, table: &FTable, theme: &Tokens) {
    let columns = table.rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
    let width = ((ui.available_width() + 10.0) / columns as f32 - 10.0).clamp(76.0, 220.0);
    ScrollArea::horizontal().show(ui, |ui| {
        Grid::new("markdown_table").spacing([10.0, 6.0]).striped(true).show(ui, |ui| {
            for row in &table.rows {
                for cell in row {
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        blocks(ui, &cell.blocks, cell.header, theme);
                    });
                }
                ui.end_row();
            }
        });
    });
}
