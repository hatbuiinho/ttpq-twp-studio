use std::{io::Cursor, sync::atomic::AtomicBool};

use image::{GrayImage, ImageFormat, RgbaImage, imageops};
use photocraft_color::PixelFormat;
use photocraft_engine::{
    cmd::sample_cmds::SampleLayers,
    content_sampling::composite_region,
    doc::{Document, Layer, LayerContent, LayerMask},
};
use photocraft_geom::Rect;
use photocraft_raster::Surface;

use super::{Aspect, Codex, Finish, MAX_PIXELS, Mode, Output, Result, references};

pub(super) fn selection_bounds(doc: &Document) -> Result<Rect> {
    let selection = doc
        .selection
        .as_ref()
        .ok_or("Khoanh vùng cần sửa trước khi tạo.")?;
    let canvas = doc.bounds();
    let bounds = if selection
        .default_pixel()
        .first()
        .is_some_and(|value| *value > 0.0)
    {
        canvas
    } else {
        selection.content_bounds().intersect(&canvas)
    };
    if bounds.is_empty() {
        return Err("Vùng chọn không có pixel trên ảnh.".into());
    }
    Ok(bounds)
}

pub(super) fn edit_crop(doc: &Document) -> Result<Rect> {
    let bounds = selection_bounds(doc)?;
    let context = (bounds.width().max(bounds.height()) / 5).max(12) as i32;
    let crop = bounds.inflate(context).intersect(&doc.bounds());
    if u64::from(crop.width()) * u64::from(crop.height()) > MAX_PIXELS {
        return Err("Vùng chọn quá lớn. Hãy thử một vùng nhỏ hơn.".into());
    }
    Ok(crop)
}

pub(super) fn generate_edit(
    doc: &Document,
    mode: Mode,
    name: &str,
    instruction: &str,
    finish: Finish,
    refs: &[references::Input],
    cancel: &AtomicBool,
) -> Result<Output> {
    let crop = edit_crop(doc)?;
    let (w, h) = (crop.width(), crop.height());
    let original = composite(doc, crop)?;
    let selection = doc.selection.as_ref().ok_or("Không có vùng chọn.")?;
    let guide = GrayImage::from_raw(
        w,
        h,
        selection
            .try_read_region(crop)
            .map_err(|error| error.to_string())?
            .into_iter()
            .map(byte)
            .collect(),
    )
    .ok_or("Không đọc được mask vùng chọn.")?;
    if !guide.as_raw().iter().any(|&value| value > 0) {
        return Err("Mask vùng chọn bị trống.".into());
    }
    let (sent_w, sent_h) = limit_size(w, h, 1536);
    let (width, height) = frame_dimensions(sent_w, sent_h);
    let (left, top) = ((width - sent_w) / 2, (height - sent_h) / 2);
    let source = imageops::resize(&original, sent_w, sent_h, imageops::FilterType::Triangle);
    let source = RgbaImage::from_fn(width, height, |x, y| {
        let px = source.get_pixel(
            x.saturating_sub(left).min(sent_w - 1),
            y.saturating_sub(top).min(sent_h - 1),
        );
        let a = u32::from(px[3]);
        let color = |i: usize| ((u32::from(px[i]) * a + 255 * (255 - a) + 127) / 255) as u8;
        image::Rgba([color(0), color(1), color(2), 255])
    });
    let mut map = GrayImage::new(width, height);
    let small_guide = imageops::resize(&guide, sent_w, sent_h, imageops::FilterType::Triangle);
    imageops::replace(&mut map, &small_guide, left.into(), top.into());
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let input = temp.path().join("source.png");
    let mask = temp.path().join("selection.png");
    source.save(&input).map_err(|error| error.to_string())?;
    map.save(&mask).map_err(|error| error.to_string())?;
    let fill = if mode == Mode::Fill {
        "Fill the selected region so it naturally continues nearby texture, objects and lighting. Selected blank areas represent transparent canvas to fill."
    } else {
        "Make the requested change inside the selected area."
    };
    let mut prompt = format!(
        "Use the built-in image generation tool immediately to return exactly one edited image. \
         Edit the first attached image. The second image is only a guide: white marks the area to modify, \
         black is surrounding context. {fill} Keep the original composition, crop, proportions, alignment, \
         colour and lighting outside the selected area. Keep any padding as pictured. \
         Output aspect ratio {width}:{height}. Edit requested: {instruction}"
    );
    let mut files = vec![input, mask];
    references::Input::stage_all(refs, temp.path(), &mut files, &mut prompt)?;
    let bytes = Codex::start(temp.path(), cancel)?.image(&prompt, &files)?;
    let layer = (|| {
        let decoded = decode_png(&bytes)?;
        let ratio =
            (decoded.width() as f64 * height as f64) / (decoded.height() as f64 * width as f64);
        if (ratio - 1.0).abs() > 0.045 {
            return Err("Ảnh trả về khác tỉ lệ vùng cắt.".into());
        }
        let fitted = imageops::resize(&decoded, width, height, imageops::FilterType::Lanczos3);
        let small = imageops::crop_imm(&fitted, left, top, sent_w, sent_h).to_image();
        let patch = imageops::resize(&small, w, h, imageops::FilterType::Lanczos3);
        let (patch, guide) = finish_patch(patch, guide, &original, finish);
        let name = if name.is_empty() {
            mode.label().into()
        } else {
            name.chars().take(54).collect::<String>()
        };
        make_layer(crop, patch, guide, &format!("AI · {name}"))
    })();
    Ok(Output {
        bytes,
        layer,
        took: Default::default(),
    })
}

pub(super) fn composite(doc: &Document, rect: Rect) -> Result<RgbaImage> {
    let region = composite_region(doc, None, SampleLayers::All, rect, PixelFormat::RGBA8);
    RgbaImage::from_raw(
        rect.width(),
        rect.height(),
        region.data.into_iter().map(byte).collect(),
    )
    .ok_or_else(|| "Không đọc được pixel của ảnh.".into())
}

pub(super) fn generate_new(
    doc: &Document,
    aspect: Aspect,
    name: &str,
    instruction: &str,
    refs: &[references::Input],
    cancel: &AtomicBool,
) -> Result<Output> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let mut files = Vec::new();
    let mut prompt = format!(
        "Use the built-in image generation tool immediately to create exactly one image. User request: {instruction}"
    );
    let ratio = aspect.dimensions(doc);
    if let Some((w, h)) = ratio {
        prompt.push_str(&format!(" Compose for aspect ratio {w}:{h}."));
    }
    references::Input::stage_all(refs, temp.path(), &mut files, &mut prompt)?;
    let bytes = Codex::start(temp.path(), cancel)?.image(&prompt, &files)?;
    let layer = (|| {
        let image = decode_png(&bytes)?;
        let (w, h) = image.dimensions();
        let image = if let Some((rw, rh)) = ratio {
            let cw = ((u64::from(h) * u64::from(rw) / u64::from(rh)) as u32).clamp(1, w);
            let ch = ((u64::from(w) * u64::from(rh) / u64::from(rw)) as u32).clamp(1, h);
            imageops::crop_imm(&image, (w - cw) / 2, (h - ch) / 2, cw, ch).to_image()
        } else {
            image
        };
        let canvas = doc.bounds();
        let (w, h) = image.dimensions();
        let fit = (canvas.width() as f64 / w as f64)
            .min(canvas.height() as f64 / h as f64)
            .min(1.0);
        let w = ((w as f64 * fit).round() as u32).clamp(1, canvas.width());
        let h = ((h as f64 * fit).round() as u32).clamp(1, canvas.height());
        let rect = Rect::from_xywh(
            (canvas.width() - w) as i32 / 2,
            (canvas.height() - h) as i32 / 2,
            w,
            h,
        );
        let image = imageops::resize(&image, w, h, imageops::FilterType::Lanczos3);
        let mut pixels = Surface::new(PixelFormat::RGBA8);
        pixels
            .try_write_interleaved(rect, image.as_raw())
            .map_err(|error| error.to_string())?;
        Ok(Layer::new(
            format!("AI · {}", name.chars().take(54).collect::<String>()),
            LayerContent::Raster(pixels),
        ))
    })();
    Ok(Output {
        bytes,
        layer,
        took: Default::default(),
    })
}

pub(super) fn rewrite_prompt(
    doc: Option<&Document>,
    instruction: &str,
    refs: &[references::Input],
    cancel: &AtomicBool,
) -> Result<String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let mut files = Vec::new();
    if let Some(doc) = doc {
        let source = composite(doc, edit_crop(doc)?)?;
        let path = temp.path().join("selection-context.png");
        let (w, h) = limit_size(source.width(), source.height(), 768);
        imageops::resize(&source, w, h, imageops::FilterType::Triangle)
            .save(&path)
            .map_err(|error| error.to_string())?;
        files.push(path);
    }
    let mut prompt = format!(
        "Rewrite this image-editing instruction concisely in the user's language. Use up to three lines for what to do, keep, and avoid. Preserve each @profile mention verbatim. Return the improved prompt only, without Markdown or commentary. Do not generate images. Instruction: {instruction}"
    );
    references::Input::stage_all(refs, temp.path(), &mut files, &mut prompt)?;
    Codex::start(temp.path(), cancel)?.text(&prompt, &files)
}

pub(super) fn byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

pub(super) fn limit_size(w: u32, h: u32, side: u32) -> (u32, u32) {
    let longest = w.max(h);
    if longest <= side {
        return (w, h);
    }
    let scale = |n| ((u64::from(n) * u64::from(side) / u64::from(longest)) as u32).max(1);
    (scale(w), scale(h))
}

pub(super) fn frame_dimensions(w: u32, h: u32) -> (u32, u32) {
    if w * 5 > h * 6 {
        let units = w.div_ceil(3).max(h.div_ceil(2));
        (units * 3, units * 2)
    } else if h * 5 > w * 6 {
        let units = w.div_ceil(2).max(h.div_ceil(3));
        (units * 2, units * 3)
    } else {
        (w.max(h), w.max(h))
    }
}

pub(super) fn finish_patch(
    result: RgbaImage,
    mut mask: GrayImage,
    original: &RgbaImage,
    finish: Finish,
) -> (RgbaImage, GrayImage) {
    let (w, h) = result.dimensions();
    let step = (w.max(h) / 64).max(1);
    let border = (step * 2).min(24);
    let samples: Vec<_> = (border..h.saturating_sub(border))
        .step_by(step as usize)
        .flat_map(|y| {
            (border..w.saturating_sub(border))
                .step_by(step as usize)
                .map(move |x| (x, y))
        })
        .filter(|&(x, y)| mask.get_pixel(x, y)[0] == 0 && original.get_pixel(x, y)[3] > 245)
        .collect();
    let sample = |x: u32, y: u32, dx: i32, dy: i32| {
        let sx = (x as i32 + dx).clamp(0, w as i32 - 1) as u32;
        let sy = (y as i32 + dy).clamp(0, h as i32 - 1) as u32;
        result.get_pixel(sx, sy)
    };
    let difference = |dx, dy, offset: [f32; 3]| -> f32 {
        samples
            .iter()
            .map(|&(x, y)| {
                let (a, b) = (original.get_pixel(x, y), sample(x, y, dx, dy));
                (0..3)
                    .map(|i| {
                        (f32::from(a[i]) - f32::from(b[i]) - offset[i])
                            .abs()
                            .min(70.0)
                    })
                    .sum::<f32>()
            })
            .sum::<f32>()
            / samples.len().max(1) as f32
    };
    let offsets = |dx, dy| -> [f32; 3] {
        if samples.len() < 40 {
            return [0.0; 3];
        }
        let mut diffs = [Vec::new(), Vec::new(), Vec::new()];
        for &(x, y) in &samples {
            let (a, b) = (original.get_pixel(x, y), sample(x, y, dx, dy));
            for i in 0..3 {
                diffs[i].push(i16::from(a[i]) - i16::from(b[i]));
            }
        }
        diffs.map(|mut values| {
            let middle = values.len() / 2;
            f32::from(*values.select_nth_unstable(middle).1).clamp(-36.0, 36.0)
        })
    };
    let (mut dx, mut dy) = (0, 0);
    if finish.align && samples.len() >= 40 {
        let offset = offsets(0, 0);
        let mut best = difference(0, 0, offset) * 0.93;
        let search = (step as i32 / 2).clamp(1, 6);
        for y in -2..=2 {
            for x in -2..=2 {
                let candidate = difference(x * search, y * search, offset);
                if candidate < best {
                    (best, dx, dy) = (candidate, x * search, y * search);
                }
            }
        }
    }
    let offset = if finish.match_color {
        offsets(dx, dy)
    } else {
        [0.0; 3]
    };
    let luma = |pixel: &image::Rgba<u8>| {
        f32::from(pixel[0]) * 0.2126 + f32::from(pixel[1]) * 0.7152 + f32::from(pixel[2]) * 0.0722
    };
    let residual = |x, y, centered: f32, get: &dyn Fn(u32, u32) -> f32| {
        centered - (get(x - 1, y) + get(x + 1, y) + get(x, y - 1) + get(x, y + 1)) * 0.25
    };
    let mut bands = Vec::new();
    if (finish.sharpness || finish.grain) && samples.len() >= 40 && w > 2 && h > 2 {
        for &(x, y) in &samples {
            if x == 0 || y == 0 || x + 1 >= w || y + 1 >= h {
                continue;
            }
            let a = residual(x, y, luma(original.get_pixel(x, y)), &|x, y| {
                luma(original.get_pixel(x, y))
            });
            let b = residual(x, y, luma(sample(x, y, dx, dy)), &|x, y| {
                luma(sample(x, y, dx, dy))
            });
            bands.push((a.abs(), b.abs()));
        }
    }
    let energy = bands
        .iter()
        .fold((0.0, 0.0, 0.0), |(left, right, grain), &(a, b)| {
            (
                left + a,
                right + b,
                grain
                    + if a < 14.0 && b < 14.0 {
                        (a - b).max(0.0)
                    } else {
                        0.0
                    },
            )
        });
    let detail = if finish.sharpness && energy.1 > 0.0 {
        (energy.0 / energy.1 - 1.0).clamp(-0.22, 0.36)
    } else {
        0.0
    };
    let grain = if finish.grain {
        (energy.2 / bands.len().max(1) as f32 * 1.6).clamp(0.0, 4.0)
    } else {
        0.0
    };
    if finish.feather {
        let blur = imageops::blur(&mask, ((w.min(h) as f32) * 0.012).clamp(0.65, 5.0));
        for (x, y, pixel) in mask.enumerate_pixels_mut() {
            let a = original.get_pixel(x, y)[3];
            let floor = (u16::from(pixel[0]) * u16::from(255 - a) / 255) as u8;
            pixel[0] = pixel[0].min(blur.get_pixel(x, y)[0]).max(floor);
        }
    }
    let patch = RgbaImage::from_fn(w, h, |x, y| {
        let raw = sample(x, y, dx, dy);
        let sharp = if detail != 0.0 && x > 0 && y > 0 && x + 1 < w && y + 1 < h {
            residual(x, y, luma(raw), &|x, y| luma(sample(x, y, dx, dy))).clamp(-65.0, 65.0)
                * detail
        } else {
            0.0
        };
        let hash = x.wrapping_mul(0x9e3779b9) ^ y.wrapping_mul(0x85ebca6b);
        let noise = ((hash.wrapping_mul(hash ^ 0xc2b2ae35) >> 24) as f32 / 127.5 - 1.0) * grain;
        let adjusted = |i: usize| {
            (f32::from(raw[i]) + offset[i] + sharp + noise)
                .clamp(0.0, 255.0)
                .round() as u8
        };
        image::Rgba([adjusted(0), adjusted(1), adjusted(2), raw[3]])
    });
    (patch, mask)
}

pub(super) fn make_layer(
    rect: Rect,
    image: RgbaImage,
    guide: GrayImage,
    name: &str,
) -> Result<Layer> {
    let mut pixels = Surface::new(PixelFormat::RGBA8);
    pixels
        .try_write_interleaved(rect, image.as_raw())
        .map_err(|error| error.to_string())?;
    let mut mask = LayerMask::hide_all();
    mask.surface
        .try_write_interleaved(rect, guide.as_raw())
        .map_err(|error| error.to_string())?;
    let mut layer = Layer::new(name, LayerContent::Raster(pixels));
    layer.mask = Some(mask);
    Ok(layer)
}

pub(super) fn decode_png(bytes: &[u8]) -> Result<RgbaImage> {
    decode_image(bytes, ImageFormat::Png)
}

pub(super) fn decode_image(bytes: &[u8], format: ImageFormat) -> Result<RgbaImage> {
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    reader
        .decode()
        .map(|image| image.into_rgba8())
        .map_err(|error| error.to_string())
}
