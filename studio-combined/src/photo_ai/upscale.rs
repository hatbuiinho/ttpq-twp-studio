use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use image::{GrayImage, RgbaImage, imageops};
use photocraft_engine::doc::Document;
use photocraft_geom::Rect;

use super::{
    Batch, Codex, Finish, Output, Request, Result, composite, decode_png, finish_patch,
    frame_dimensions, limit_size, make_layer, references, selection_bounds,
};

const MAX_AREA: u64 = 32_000_000;
const TILE_DETAIL_SIDE: f64 = 1152.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Quality {
    #[default]
    Saving,
    Sharp,
}

impl Quality {
    pub fn label(self) -> &'static str {
        if self == Self::Saving {
            "Tiết kiệm"
        } else {
            "Nét nhất"
        }
    }

    fn limit(self) -> usize {
        if self == Self::Saving { 4 } else { 9 }
    }
}

#[derive(Clone, Debug)]
pub struct Plan {
    pub area: Rect,
    pub tiles: Vec<Rect>,
    pub enlargement: f64,
}

fn scale(w: u32, h: u32) -> f64 {
    let (w, h) = frame_dimensions(w, h);
    (w as f64 * h as f64).sqrt() / TILE_DETAIL_SIDE
}

impl Plan {
    pub fn build(doc: &Document, quality: Quality) -> Result<Self> {
        let area = if doc.selection.is_some() {
            selection_bounds(doc)?
        } else {
            doc.bounds()
        };
        Self::for_area(area, quality)
    }

    fn for_area(area: Rect, quality: Quality) -> Result<Self> {
        let (w, h) = (area.width(), area.height());
        if area.is_empty() {
            return Err("Vùng Upscale đang trống.".into());
        }
        if u64::from(w) * u64::from(h) > MAX_AREA {
            return Err("Vùng Upscale tối đa 32 triệu pixel.".into());
        }
        if scale(w, h) <= 1.15 {
            return Err("Vùng này đã vừa một lượt ảnh. Hãy chọn vùng lớn hơn.".into());
        }
        let extent = |side: u32, count: usize| {
            (f64::from(side) / (1.0 + (count - 1) as f64 * 0.84)).ceil() as u32
        };
        let mut options = Vec::new();
        for columns in 1..=quality.limit() {
            for rows in 1..=quality.limit() / columns {
                if columns * rows == 1 || w < columns as u32 || h < rows as u32 {
                    continue;
                }
                let tile_w = extent(w, columns);
                let tile_h = extent(h, rows);
                options.push((columns, rows, tile_w, tile_h, scale(tile_w, tile_h)));
            }
        }
        let best = options
            .iter()
            .map(|option| option.4)
            .reduce(f64::min)
            .ok_or("Không chia được ô Upscale.")?;
        options.sort_by(|a, b| (a.0 * a.1).cmp(&(b.0 * b.1)).then(a.4.total_cmp(&b.4)));
        let (columns, rows, tw, th, enlargement) = options
            .into_iter()
            .find(|option| option.4 <= 1.15f64.max(best * 1.05))
            .ok_or("Không chia được ô Upscale.")?;
        let coord = |i: usize, whole, cell, count: usize| {
            if count == 1 {
                0
            } else {
                (u64::from(whole - cell) * i as u64 / (count - 1) as u64) as i32
            }
        };
        let mut tiles = Vec::new();
        for row in 0..rows {
            for column in 0..columns {
                tiles.push(Rect::from_xywh(
                    area.x0 + coord(column, w, tw, columns),
                    area.y0 + coord(row, h, th, rows),
                    tw,
                    th,
                ));
            }
        }
        Ok(Self {
            area,
            tiles,
            enlargement,
        })
    }
}

#[derive(Clone)]
pub struct Tiles {
    images: Vec<Option<Arc<RgbaImage>>>,
    pub errors: Vec<Option<String>>,
    /// The time spent on all tiles so far, over every run.
    took: Duration,
}

impl Tiles {
    fn new(total: usize) -> Self {
        Self {
            images: vec![None; total],
            errors: vec![None; total],
            took: Duration::ZERO,
        }
    }
}

pub fn run(
    request: &Request,
    plan: &Plan,
    retry: Option<(Tiles, usize)>,
    cancel: &AtomicBool,
    progress: impl Fn(usize, Duration),
) -> Batch {
    let (mut tiles, todo) = if let Some((tiles, index)) = retry {
        (tiles, vec![index])
    } else {
        (
            Tiles::new(plan.tiles.len()),
            (0..plan.tiles.len()).collect(),
        )
    };
    let Ok(temp) = tempfile::tempdir() else {
        return Batch {
            errors: vec!["Không tạo được thư mục làm việc cho Upscale.".into()],
            retry: Some(tiles),
            ..Default::default()
        };
    };
    let overview = if request.refs.len() < 4
        && u64::from(plan.area.width()) * u64::from(plan.area.height()) <= 8_000_000
    {
        composite(&request.source, plan.area)
            .ok()
            .and_then(|image| {
                let path = temp.path().join("overview.png");
                let (w, h) = limit_size(image.width(), image.height(), 512);
                imageops::resize(&image, w, h, imageops::FilterType::Triangle)
                    .save(&path)
                    .ok()
                    .map(|_| path)
            })
    } else {
        None
    };
    for index in todo {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let started = Instant::now();
        let result = generate_tile(
            request,
            plan.tiles[index],
            temp.path(),
            index,
            overview.as_deref(),
            cancel,
        );
        let took = started.elapsed();
        tiles.took += took;
        match result {
            Ok(image) => {
                tiles.images[index] = Some(Arc::new(image));
                tiles.errors[index] = None;
            }
            Err(error) => tiles.errors[index] = Some(error),
        }
        progress(tiles.images.iter().flatten().count(), took);
    }
    if cancel.load(Ordering::Relaxed) {
        return Batch::default();
    }
    if tiles.images.iter().any(Option::is_none) {
        let errors = tiles
            .errors
            .iter()
            .enumerate()
            .filter_map(|(i, error)| error.as_ref().map(|error| format!("Ô {}: {error}", i + 1)))
            .collect();
        return Batch {
            errors,
            retry: Some(tiles),
            ..Default::default()
        };
    }

    match merge(&request.source, plan, &tiles) {
        Ok(layer) => Batch {
            outputs: vec![Output {
                bytes: layer.1,
                layer: Ok(layer.0),
                took: tiles.took,
            }],
            ..Default::default()
        },
        Err(error) => Batch {
            errors: vec![error],
            ..Default::default()
        },
    }
}

fn generate_tile(
    request: &Request,
    rect: Rect,
    cwd: &Path,
    index: usize,
    overview: Option<&Path>,
    cancel: &AtomicBool,
) -> Result<RgbaImage> {
    let original = composite(&request.source, rect)?;
    let (w, h) = limit_size(rect.width(), rect.height(), 1536);
    let (fw, fh) = frame_dimensions(w, h);
    let (left, top) = ((fw - w) / 2, (fh - h) / 2);
    let tight = imageops::resize(&original, w, h, imageops::FilterType::Triangle);
    let padded = RgbaImage::from_fn(fw, fh, |x, y| {
        *tight.get_pixel(
            x.saturating_sub(left).min(w - 1),
            y.saturating_sub(top).min(h - 1),
        )
    });
    let path = cwd.join(format!("tile-{}.png", index + 1));
    padded.save(&path).map_err(|error| error.to_string())?;
    let mut files = vec![path];
    let mut prompt = format!(
        "Use the built-in image generation tool immediately and return exactly one image. Restore fine detail in the first image, an overlapping tile of a larger image.         Preserve position, scale, colours, outlines, faces, hands, lettering, framing and lighting. Improve resolution without changing content or adding objects.         Keep any padded borders and preserve the aspect ratio {fw}:{fh}. Additional detail request: {}",
        request.prompt
    );
    if let Some(path) = overview {
        files.push(path.to_owned());
        prompt.push_str("\nThe second image is the low-resolution overview for context only. Return the tile, never the overview.");
    }
    references::Input::stage_all(&request.refs, cwd, &mut files, &mut prompt)?;
    let bytes = Codex::start(cwd, cancel)?.image(&prompt, &files)?;
    let answer = decode_png(&bytes)?;
    let ratio = (answer.width() as f64 * fh as f64) / (answer.height() as f64 * fw as f64);
    if (ratio - 1.0).abs() > 0.12 {
        return Err("Ảnh trả về sai tỉ lệ. Có thể chạy lại ô này.".into());
    }
    let resized = imageops::resize(&answer, fw, fh, imageops::FilterType::Lanczos3);
    let tile = imageops::crop_imm(&resized, left, top, w, h).to_image();
    let tile = imageops::resize(
        &tile,
        rect.width(),
        rect.height(),
        imageops::FilterType::Lanczos3,
    );
    let (tile, _) = finish_patch(
        tile,
        GrayImage::new(rect.width(), rect.height()),
        &original,
        Finish {
            feather: false,
            match_color: true,
            align: true,
            sharpness: false,
            grain: false,
        },
    );
    restore_divergent_blocks(tile, &original)
}

fn restore_divergent_blocks(mut tile: RgbaImage, original: &RgbaImage) -> Result<RgbaImage> {
    let (w, h) = tile.dimensions();
    let columns = w.min(8);
    let rows = h.min(8);
    let step = (w.min(h) / 100).clamp(1, 14) as usize;
    let mut bad = Vec::new();
    for row in 0..rows {
        for column in 0..columns {
            let (x0, x1) = (column * w / columns, (column + 1) * w / columns);
            let (y0, y1) = (row * h / rows, (row + 1) * h / rows);
            let mut difference = 0u64;
            let mut count = 0u64;
            for y in (y0..y1).step_by(step) {
                for x in (x0..x1).step_by(step) {
                    let (a, b) = (original.get_pixel(x, y), tile.get_pixel(x, y));
                    if a[3] > 235 {
                        difference += (0..3).map(|c| u64::from(a[c].abs_diff(b[c]))).sum::<u64>();
                        count += 3;
                    }
                }
            }
            if count != 0 && difference > count * 39 {
                bad.push((x0, x1, y0, y1));
            }
        }
    }
    if bad.len() * 5 > (columns * rows) as usize {
        return Err("Chi tiết bị vẽ lệch nhiều. Có thể chạy lại ô này.".into());
    }
    for (x0, x1, y0, y1) in bad {
        for y in y0..y1 {
            for x in x0..x1 {
                let distance = (x - x0).min(x1 - x - 1).min(y - y0).min(y1 - y - 1);
                let mix = (distance as f32 / 8.0).min(1.0);
                let a = original.get_pixel(x, y);
                let b = tile.get_pixel_mut(x, y);
                for c in 0..3 {
                    b[c] = (f32::from(a[c]) * mix + f32::from(b[c]) * (1.0 - mix)).round() as u8;
                }
            }
        }
    }
    for (x, y, pixel) in tile.enumerate_pixels_mut() {
        pixel[3] = original.get_pixel(x, y)[3];
    }
    Ok(tile)
}

fn merge(
    doc: &Document,
    plan: &Plan,
    tiles: &Tiles,
) -> Result<(photocraft_engine::doc::Layer, Vec<u8>)> {
    let area = plan.area;
    let weights = |coord, low, high, outer_low, outer_high, extent: i32| {
        let ramp = (extent as f32 * 0.16).clamp(1.0, 320.0);
        let lead = if low == outer_low {
            1.0
        } else {
            ((coord - low) as f32 + 1.0) / ramp
        };
        let tail = if high == outer_high {
            1.0
        } else {
            (high - coord) as f32 / ramp
        };
        lead.min(tail).min(1.0)
    };
    let image = RgbaImage::from_fn(area.width(), area.height(), |x, y| {
        let (x, y) = (x as i32 + area.x0, y as i32 + area.y0);
        let mut total = 0.0;
        let mut channels = [0.0; 4];
        for (rect, tile) in plan.tiles.iter().zip(&tiles.images) {
            if x < rect.x0 || y < rect.y0 || x >= rect.x1 || y >= rect.y1 {
                continue;
            }
            let Some(tile) = tile else {
                continue;
            };
            let weight = weights(x, rect.x0, rect.x1, area.x0, area.x1, rect.width() as i32)
                * weights(y, rect.y0, rect.y1, area.y0, area.y1, rect.height() as i32);
            let pixel = tile.get_pixel((x - rect.x0) as u32, (y - rect.y0) as u32);
            for chan in 0..4 {
                channels[chan] += f32::from(pixel[chan]) * weight;
            }
            total += weight;
        }
        if total == 0.0 {
            return image::Rgba([0; 4]);
        }
        image::Rgba(channels.map(|value| (value / total).round() as u8))
    });
    let mut guide = match &doc.selection {
        Some(selection) => GrayImage::from_raw(
            area.width(),
            area.height(),
            selection
                .try_read_region(area)
                .map_err(|error| error.to_string())?
                .into_iter()
                .map(super::byte)
                .collect(),
        )
        .ok_or("Không đọc được mask Upscale.")?,
        None => GrayImage::from_pixel(area.width(), area.height(), image::Luma([255])),
    };
    for (x, y, alpha) in guide.enumerate_pixels_mut() {
        if image.get_pixel(x, y)[3] != 255 {
            alpha[0] = 0;
        }
    }
    let mut bytes = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, image::ImageFormat::Png)
        .map_err(|error| error.to_string())?;
    Ok((
        make_layer(area, image, guide, "AI · Upscale")?,
        bytes.into_inner(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_budget_and_coverage() {
        for quality in [Quality::Saving, Quality::Sharp] {
            let area = Rect::from_xywh(113, 61, 4601, 2865);
            let plan = Plan::for_area(area, quality).unwrap();
            assert!((2..=quality.limit()).contains(&plan.tiles.len()));
            for y in (area.y0..area.y1).step_by(71) {
                for x in (area.x0..area.x1).step_by(71) {
                    assert!(
                        plan.tiles
                            .iter()
                            .any(|rect| rect.x0 <= x && x < rect.x1 && rect.y0 <= y && y < rect.y1)
                    );
                }
            }
        }
        assert!(Plan::for_area(Rect::from_xywh(0, 0, 480, 630), Quality::Saving).is_err());
    }
}
