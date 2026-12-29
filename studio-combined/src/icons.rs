use eframe::egui::{self, Color32, Context, Image, Painter, Rect, TextureHandle, vec2};

#[derive(Clone, Copy, Debug, Hash)]
pub enum Icon {
    Home,
    Layout,
    Photo,
    Pdf,
    File,
    Chat,
    More,
    Attach,
    Folder,
    Back,
    Forward,
    Open,
    Send,
    Stop,
    Shield,
    Queue,
    Temple,
    Lotus,
    Book,
    DharmaWheel,
    Panel,
    NewChat,
    Settings,
    Copy,
    Select,
    Layers,
    Close,
    ChevronDown,
    ChevronRight,
}

impl Icon {
    fn shapes(self) -> &'static str {
        match self {
            Self::Home => r#"<path d="M3 10.4 12 3l9 7.4M5.8 9.2v10.2c0 .9.7 1.6 1.6 1.6h9.2c.9 0 1.6-.7 1.6-1.6V9.2M10 21v-5.4c0-.4.4-.8.8-.8h2.4c.4 0 .8.4.8.8V21"/>"#,
            Self::Layout => r#"<rect x="3.5" y="4.5" width="17" height="15" rx="2"/><path d="M12 4.5v15M6.5 8h2.4m-2.4 3.3h2.4M15 8h2.4m-2.4 3.3h2.4"/>"#,
            Self::Photo => r#"<rect x="3.5" y="4.5" width="17" height="15" rx="2"/><circle cx="8.3" cy="9.2" r="1.35"/><path d="m4 17 5.3-4.3 3.5 2.8 3.3-4.1 4.4 4.5"/>"#,
            Self::Pdf => r#"<path d="M7 3.5h6.2l4.8 4.8v10.2a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2v-13a2 2 0 0 1 2-2Zm6 .1v4.9h4.9M8.5 12.5h6m-6 3.5h4.4"/>"#,
            Self::File => r#"<path d="M7 3.5h6.2l4.8 4.8v10.2a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2v-13a2 2 0 0 1 2-2Zm6 .1v4.9h4.9"/>"#,
            Self::Chat => r#"<path d="M6 5h12a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H9l-4 3v-4a2 2 0 0 1-1-1.7V7a2 2 0 0 1 2-2Zm2 5h8m-8 3h5"/>"#,
            Self::More => r#"<g stroke="none" fill="white"><circle cx="5.5" cy="12" r="1.55"/><circle cx="12" cy="12" r="1.55"/><circle cx="18.5" cy="12" r="1.55"/></g>"#,
            Self::Attach => r#"<path d="M9 13.8 15.4 7.4a2.2 2.2 0 0 1 3.1 3.1l-7.3 7.3a4 4 0 0 1-5.7-5.7l7.1-7.1m-3 10.5 6-6"/>"#,
            Self::Folder => r#"<path d="M4 7a2 2 0 0 1 2-2h3.4l2.2 2.4H18a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V7Zm0 3.5h16"/>"#,
            Self::Back => r#"<path d="M19 12H5m5-5-5 5 5 5"/>"#,
            Self::Forward => r#"<path d="M5 12h14m-5-5 5 5-5 5"/>"#,
            Self::Open => r#"<path d="M10 5H6a1 1 0 0 0-1 1v12a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-4M13 5h6v6m0-6-8 8"/>"#,
            Self::Send => r#"<path d="M12 19V5m-6 6 6-6 6 6"/>"#,
            Self::Panel => r#"<path d="M4.5 6h15m-15 6h15m-15 6h15"/>"#,
            Self::NewChat => r#"<path d="M19.5 13v2.5a2 2 0 0 1-2 2H9l-4.5 3v-4A2 2 0 0 1 4 15V7a2 2 0 0 1 2-2h6m4-1v7m-3.5-3.5h7"/>"#,
            Self::Settings => r#"<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-2.9 1.2v.2a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-2.9-1.2l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0-1.2-2.9H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.2-2.9l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 2.9-1.2V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 2.9 1.2l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0 1.2 2.9h.1a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1Z"/>"#,
            Self::Copy => r#"<rect x="8.5" y="8.5" width="12" height="12" rx="2"/><path d="M5.5 15.5h-.4a1.6 1.6 0 0 1-1.6-1.6V5.1c0-.9.7-1.6 1.6-1.6h8.8c.9 0 1.6.7 1.6 1.6v.4"/>"#,
            Self::Select => r#"<rect x="4" y="4" width="16" height="16" rx="2" stroke-dasharray="3.4 2.9"/>"#,
            Self::Layers => r#"<path d="m12 3.8 8.4 4.4-8.4 4.4-8.4-4.4L12 3.8Zm-8.4 8.4 8.4 4.4 8.4-4.4M3.6 16l8.4 4.4 8.4-4.4"/>"#,
            Self::Close => r#"<path d="m6.5 6.5 11 11m0-11-11 11"/>"#,
            Self::ChevronDown => r#"<path d="m6 9.5 6 6 6-6"/>"#,
            Self::ChevronRight => r#"<path d="m9.5 6 6 6-6 6"/>"#,
            Self::Stop => r#"<rect x="6.6" y="6.6" width="10.8" height="10.8" rx="1.6" stroke="none" fill="white"/>"#,
            Self::Shield => r#"<path d="m12 3 7 3v5c0 4.1-2.7 7.8-7 10-4.3-2.2-7-5.9-7-10V6l7-3Zm-3 9 2 2 4-4"/>"#,
            Self::Queue => r#"<path d="M4 6h15M4 11h11M4 16h7m6-2v7m-3.5-3.5h7"/>"#,
            Self::Temple => r#"<path d="M2.8 10c3.9-.7 6.9-2.6 9.2-6.4 2.3 3.8 5.3 5.7 9.2 6.4H2.8Zm1 5c2.6-.9 4.7-2.5 6-5m4.4 0c1.3 2.5 3.4 4.1 6 5H3.8ZM5.8 15v5m12.4-5v5M3 20h18m-11.2 0v-2.9h4.4V20"/>"#,
            Self::Lotus => r#"<path d="M12 18.7C6.8 15.1 7 9.1 12 4.2c5 4.9 5.2 10.9 0 14.5Zm0 0C6 19.1 2.9 15.7 2.8 11c2.2.1 4.4.7 6 2.1m3.2 5.6c6 .4 9.1-3 9.2-7.7-2.2.1-4.4.7-6 2.1M7 21h10"/>"#,
            Self::Book => r#"<path d="M12 7.2C9.3 5 6.4 4.9 3.5 5.6v12c3.2-.8 6-.4 8.5 1.5 2.5-1.9 5.3-2.3 8.5-1.5v-12c-2.9-.7-5.8-.6-8.5 1.6V19m-5.7-9.4 2.7.7m-2.7 2.3 2.7.7m6 0 2.7-.7m-2.7-2.3 2.7-.7"/>"#,
            Self::DharmaWheel => r#"<circle cx="12" cy="12" r="7.7"/><circle cx="12" cy="12" r="2.1"/><path d="M12 2.2v7.7m0 4.2v7.7M2.2 12h7.7m4.2 0h7.7M5.1 5.1l5.4 5.4m3 3 5.4 5.4m0-13.8-5.4 5.4m-3 3-5.4 5.4"/>"#,
        }
    }

    fn texture(self, ctx: &Context) -> Option<TextureHandle> {
        let id = egui::Id::unique(("studio-svg-icon", self));
        if let Some(texture) = ctx.data(|data| data.get_temp::<TextureHandle>(id)) {
            return Some(texture);
        }
        let svg = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='48' height='48' viewBox='0 0 24 24' fill='none' stroke='white' stroke-width='1.65' stroke-linejoin='round' stroke-linecap='round'>{}</svg>",
            self.shapes(),
        );
        let (width, height, pixels) = photocraft_io::svg::rasterize_rgba8(svg.as_bytes()).ok()?;
        let image = egui::ColorImage::from_rgba_unmultiplied([width as usize, height as usize], &pixels);
        let texture = ctx.load_texture(format!("Studio icon {self:?}"), image, egui::TextureOptions::LINEAR);
        ctx.data_mut(|data| data.insert_temp(id, texture.clone()));
        Some(texture)
    }

    pub fn paint(self, painter: &Painter, rect: Rect, tint: Color32) {
        if let Some(texture) = self.texture(painter.ctx()) {
            painter.image(texture.id(), rect, Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)), tint);
        }
    }

    pub fn label<'a>(self, ctx: &Context, label: impl Into<egui::RichText>, tint: Color32) -> egui::Atoms<'a> {
        let mut atoms = egui::Atoms::new(label.into());
        if let Some(texture) = self.texture(ctx) {
            atoms.push_left(Image::new((texture.id(), vec2(15.0, 15.0))).tint(tint));
        }
        atoms
    }

    pub fn glyph(self, ctx: &Context, tint: Color32, size: f32) -> egui::Atoms<'static> {
        self.texture(ctx).map_or_else(egui::Atoms::default, |texture| {
            egui::Atoms::new(Image::new((texture.id(), vec2(size, size))).tint(tint))
        })
    }

    pub fn button(self, ui: &mut egui::Ui, tooltip: &str, tint: Color32) -> egui::Response {
        let response = ui.add(egui::Button::new(self.glyph(ui.ctx(), tint, 16.0))
            .min_size(vec2(28.0, 28.0)).frame_when_inactive(false));
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), tooltip));
        response.on_hover_text(tooltip)
    }
}
