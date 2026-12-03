//! Deterministic offscreen rasterization of the exact egui UI used by the desktop app.
//! No native window, library access, OS secret store, or process runner is created.
use crate::{app::RunShelfApp, theme};
use eframe::egui::{self, Color32, TextureId};
use std::{collections::HashMap, path::Path};

struct Texture {
    width: usize,
    height: usize,
    pixels: Vec<Color32>,
}

pub fn write(
    path: &Path,
    state: &str,
    width: u32,
    height: u32,
    zoom: f32,
) -> Result<(), Box<dyn std::error::Error>> {
    if !(480..=3840).contains(&width)
        || !(480..=2160).contains(&height)
        || !(0.8..=1.6).contains(&zoom)
    {
        return Err("Unsupported snapshot dimensions or zoom".into());
    }
    let ctx = egui::Context::default();
    theme::install(&ctx);
    ctx.set_zoom_factor(zoom);
    let mut app = RunShelfApp::demo(state);
    let mut textures = HashMap::<TextureId, Texture>::new();
    let mut final_shapes = Vec::new();
    let mut ppp = 1.0;
    for frame in 0..4 {
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width as f32 / zoom, height as f32 / zoom),
                )),
                time: Some(frame as f64 * 0.25),
                system_theme: Some(egui::Theme::Light),
                ..Default::default()
            },
            |ctx| app.render(ctx),
        );
        for (id, delta) in output.textures_delta.set {
            let egui::ImageData::Color(image) = delta.image;
            if let Some([x, y]) = delta.pos {
                if let Some(texture) = textures.get_mut(&id) {
                    for row in 0..image.height() {
                        let at = (y + row) * texture.width + x;
                        texture.pixels[at..at + image.width()].copy_from_slice(
                            &image.pixels[row * image.width()..(row + 1) * image.width()],
                        );
                    }
                }
            } else {
                textures.insert(
                    id,
                    Texture {
                        width: image.width(),
                        height: image.height(),
                        pixels: image.pixels.clone(),
                    },
                );
            }
        }
        ppp = output.pixels_per_point;
        final_shapes = ctx.tessellate(output.shapes, ppp);
    }
    let mut pixels = vec![255u8; width as usize * height as usize * 4];
    for primitive in final_shapes {
        let egui::epaint::Primitive::Mesh(mesh) = primitive.primitive else {
            continue;
        };
        let Some(texture) = textures.get(&mesh.texture_id) else {
            continue;
        };
        let clip = primitive.clip_rect;
        for indices in mesh.indices.as_chunks::<3>().0 {
            let vertices = [
                mesh.vertices[indices[0] as usize],
                mesh.vertices[indices[1] as usize],
                mesh.vertices[indices[2] as usize],
            ];
            triangle(&mut pixels, width, height, ppp, clip, vertices, texture);
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    image::save_buffer(path, &pixels, width, height, image::ColorType::Rgba8)?;
    Ok(())
}

fn sample(texture: &Texture, uv: egui::Pos2) -> [f32; 4] {
    let x = (uv.x * texture.width as f32 - 0.5).clamp(0.0, texture.width.saturating_sub(1) as f32);
    let y =
        (uv.y * texture.height as f32 - 0.5).clamp(0.0, texture.height.saturating_sub(1) as f32);
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(texture.width - 1);
    let y1 = (y0 + 1).min(texture.height - 1);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let mut result = [0.0; 4];
    for (x, y, weight) in [
        (x0, y0, (1.0 - fx) * (1.0 - fy)),
        (x1, y0, fx * (1.0 - fy)),
        (x0, y1, (1.0 - fx) * fy),
        (x1, y1, fx * fy),
    ] {
        let c = texture.pixels[y * texture.width + x].to_array();
        for i in 0..4 {
            result[i] += c[i] as f32 / 255.0 * weight;
        }
    }
    result
}

fn triangle(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    ppp: f32,
    clip: egui::Rect,
    v: [egui::epaint::Vertex; 3],
    texture: &Texture,
) {
    let p = v.map(|vertex| vertex.pos * ppp);
    let area = cross(p[1] - p[0], p[2] - p[0]);
    if area.abs() < 0.0001 {
        return;
    }
    let min_x = p
        .iter()
        .map(|p| p.x)
        .fold(f32::INFINITY, f32::min)
        .max(clip.min.x * ppp)
        .max(0.0)
        .floor() as u32;
    let max_x = p
        .iter()
        .map(|p| p.x)
        .fold(f32::NEG_INFINITY, f32::max)
        .min(clip.max.x * ppp)
        .min(width as f32)
        .ceil() as u32;
    let min_y = p
        .iter()
        .map(|p| p.y)
        .fold(f32::INFINITY, f32::min)
        .max(clip.min.y * ppp)
        .max(0.0)
        .floor() as u32;
    let max_y = p
        .iter()
        .map(|p| p.y)
        .fold(f32::NEG_INFINITY, f32::max)
        .min(clip.max.y * ppp)
        .min(height as f32)
        .ceil() as u32;
    let colors = v.map(|vertex| vertex.color.to_array().map(|n| n as f32 / 255.0));
    for y in min_y..max_y.min(height) {
        for x in min_x..max_x.min(width) {
            let at = egui::pos2(x as f32 + 0.5, y as f32 + 0.5);
            let w0 = cross(p[1] - at, p[2] - at) / area;
            let w1 = cross(p[2] - at, p[0] - at) / area;
            let w2 = 1.0 - w0 - w1;
            if w0 < -0.00001 || w1 < -0.00001 || w2 < -0.00001 {
                continue;
            }
            let uv = egui::pos2(
                v[0].uv.x * w0 + v[1].uv.x * w1 + v[2].uv.x * w2,
                v[0].uv.y * w0 + v[1].uv.y * w1 + v[2].uv.y * w2,
            );
            let tex = sample(texture, uv);
            let mut color = [0.0; 4];
            for i in 0..4 {
                color[i] = (colors[0][i] * w0 + colors[1][i] * w1 + colors[2][i] * w2) * tex[i];
            }
            let index = ((y * width + x) * 4) as usize;
            for i in 0..3 {
                pixels[index + i] =
                    ((color[i] + pixels[index + i] as f32 / 255.0 * (1.0 - color[3])) * 255.0)
                        .clamp(0.0, 255.0)
                        .round() as u8;
            }
            pixels[index + 3] = 255;
        }
    }
}

fn cross(a: egui::Vec2, b: egui::Vec2) -> f32 {
    a.x * b.y - a.y * b.x
}
