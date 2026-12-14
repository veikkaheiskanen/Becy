//! Fast, targeted screenshots for AI clients: the scene viewport, the whole
//! editor window, the game window, or a region of any of them, downscaled
//! to the cheapest useful size, with the editor state that explains them.

use super::{ImageData, Job, McpState, Reply, ToolError, query};
use crate::state::*;
use becy_runtime::sync::LockExt as _;
use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use bevy::window::PrimaryWindow;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    /// The editor's scene viewport (cropped from the editor window).
    Viewport,
    /// The whole editor window (panels included).
    EditorWindow,
    /// The separate game window (Play in Window).
    GameWindow,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Region {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Values are 0–1 fractions of the source instead of pixels.
    pub fraction: bool,
}

pub struct CaptureSpec {
    pub source: Source,
    pub region: Option<Region>,
    pub max_size: u32,
    /// Frames to wait first (after moving the camera or toggling overlays).
    pub settle_frames: u32,
    /// Runs when the capture finished or failed (restore overlays…).
    pub after: Option<Box<dyn FnOnce(&mut World) + Send + Sync>>,
    pub label: Option<String>,
    pub include_metadata: bool,
}

/// Quality presets → longest side in pixels.
pub fn max_size_for(quality: &str) -> u32 {
    match quality {
        "thumbnail" => 320,
        "low" => 640,
        "high" => 1600,
        "full" => 4096,
        _ => 1024,
    }
}

/// Can this World take screenshots at all (a window and a renderer)?
pub fn available(world: &mut World) -> bool {
    world
        .query_filtered::<(), With<PrimaryWindow>>()
        .iter(world)
        .next()
        .is_some()
        && world.contains_resource::<bevy::render::renderer::RenderDevice>()
}

/// Start a capture; the returned job completes a few frames later.
pub fn start(world: &mut World, mut spec: CaptureSpec) -> Result<Job, ToolError> {
    if !available(world) {
        if let Some(f) = spec.after.take() {
            f(world);
        }
        return Err(ToolError::new("CAPTURE_UNAVAILABLE", "This Becy session has no window/renderer to capture (headless)").hint("Use inspect_* tools and validate_scene instead; screenshots need the interactive editor."));
    }
    let window = match spec.source {
        Source::GameWindow => {
            let gw = world
                .get_resource::<crate::game_window::GameWindow>()
                .and_then(|g| g.window)
                .filter(|w| world.get_entity(*w).is_ok());
            match gw {
                Some(w) => Some(w),
                None => {
                    if let Some(f) = spec.after.take() {
                        f(world);
                    }
                    let process = world
                        .resource::<crate::runtime_host::RuntimeManager>()
                        .primary()
                        .is_some_and(|h| h.isolation() == becy_runtime::host::Isolation::Process);
                    let mut e = ToolError::new(
                        "NO_GAME_WINDOW",
                        "No game window is open in the editor process",
                    );
                    e = if process {
                        e.hint("The game runs in its own process; capture_viewport shows the editor view. Use play with in_window: false to capture the running game in the viewport.")
                    } else {
                        e.hint("Start Play with in_window: true for a separate game window, or capture_viewport (in Play mode it shows the game camera).")
                    };
                    return Err(e);
                }
            }
        }
        _ => None,
    };
    if spec.source == Source::Viewport && world.resource::<ViewportRect>().size.x < 8 {
        if let Some(f) = spec.after.take() {
            f(world);
        }
        return Err(
            ToolError::new("VIEWPORT_HIDDEN", "The scene viewport has no visible area")
                .hint("Use source 'editor_window', or ask the user to show the viewport."),
        );
    }
    let slot: Arc<Mutex<Option<Image>>> = Arc::new(Mutex::new(None));
    let mut requested_at: Option<Instant> = None;
    // The viewport rect of the frame being captured (layout may change while settling).
    let mut viewport = ViewportRect::default();
    let mut wait = spec.settle_frames;
    let started = Instant::now();
    let job: Job = Box::new(move |world: &mut World| {
        if wait > 0 {
            wait -= 1;
            return None;
        }
        if requested_at.is_none() {
            let s = slot.clone();
            let shot = match window {
                Some(w) => Screenshot::window(w),
                None => Screenshot::primary_window(),
            };
            viewport = *world.resource::<ViewportRect>();
            world
                .spawn(shot)
                .observe(move |ev: On<ScreenshotCaptured>| {
                    *s.lock_ok() = Some(ev.image.clone());
                });
            requested_at = Some(Instant::now());
            return None;
        }
        let image = slot.lock_ok().take();
        let finish = |world: &mut World, spec: &mut CaptureSpec| {
            if let Some(f) = spec.after.take() {
                f(world);
            }
        };
        let Some(image) = image else {
            if started.elapsed() > TIMEOUT {
                finish(world, &mut spec);
                return Some(Err(ToolError::new(
                    "CAPTURE_TIMEOUT",
                    "The renderer did not deliver the screenshot in time",
                )
                .hint(
                    "The editor window may be minimized; ask the user to bring Becy to the front.",
                )));
            }
            return None;
        };
        let result = process(world, &spec, image, viewport);
        finish(world, &mut spec);
        Some(result)
    });
    Ok(job)
}

fn process(
    world: &mut World,
    spec: &CaptureSpec,
    image: Image,
    viewport: ViewportRect,
) -> Result<Reply, ToolError> {
    let rgba = to_rgba(&image)?;
    let (fw, fh) = rgba.dimensions();
    // Base area: the viewport or the whole window.
    let (mut x0, mut y0, mut w, mut h) = match spec.source {
        Source::Viewport => (
            viewport.min.x,
            viewport.min.y,
            viewport.size.x,
            viewport.size.y,
        ),
        _ => (0, 0, fw, fh),
    };
    x0 = x0.min(fw.saturating_sub(1));
    y0 = y0.min(fh.saturating_sub(1));
    w = w.min(fw - x0).max(1);
    h = h.min(fh - y0).max(1);
    let base = (w, h);
    if let Some(r) = spec.region {
        let (rx, ry, rw, rh) = if r.fraction {
            (
                r.x * w as f32,
                r.y * h as f32,
                r.w * w as f32,
                r.h * h as f32,
            )
        } else {
            (r.x, r.y, r.w, r.h)
        };
        let rx = (rx.max(0.0) as u32).min(w.saturating_sub(1));
        let ry = (ry.max(0.0) as u32).min(h.saturating_sub(1));
        let rw = (rw.max(1.0) as u32).min(w - rx);
        let rh = (rh.max(1.0) as u32).min(h - ry);
        x0 += rx;
        y0 += ry;
        w = rw;
        h = rh;
    }
    let cropped = image::imageops::crop_imm(&rgba, x0, y0, w, h).to_image();
    let (png, ow, oh) = encode_png(cropped, spec.max_size)?;
    let mut data = json!({
        "source": match spec.source { Source::Viewport => "viewport", Source::EditorWindow => "editor_window", Source::GameWindow => "game_window" },
        "source_size": [base.0, base.1],
        "captured_region": { "x": x0, "y": y0, "width": w, "height": h },
        "image_size": [ow, oh],
        "scale": (ow as f64 / w as f64 * 1000.0).round() / 1000.0,
    });
    if let Some(l) = &spec.label {
        data["label"] = json!(l);
    }
    if spec.include_metadata {
        data["state"] = metadata(world, spec.source);
    }
    data["summary"] = json!(format!(
        "captured {} ({}x{})",
        data["source"].as_str().unwrap_or(""),
        ow,
        oh
    ));
    // Remember it (before/after comparisons, becy://task).
    let record = json!({ "label": spec.label, "time": super::unix_now(), "source": data["source"], "camera": data["state"]["camera"], "play_state": data["state"]["play_state"] });
    let mut s = world.resource_mut::<McpState>();
    if s.task.screenshots.len() >= 30 {
        s.task.screenshots.pop_front();
    }
    s.task.screenshots.push_back(record);
    Ok(Reply {
        data,
        images: vec![ImageData {
            png,
            width: ow,
            height: oh,
        }],
    })
}

/// What Becy knows about the view in the picture.
pub fn metadata(world: &mut World, source: Source) -> Value {
    let editing = crate::ops::is_editing(world);
    let camera = camera_state(world, source);
    let selection: Vec<Value> = selected_entities(world)
        .into_iter()
        .map(|e| json!({ "id": query::entity_id(world, e), "name": query::name_of(world, e) }))
        .collect();
    let settings = world
        .get_resource::<crate::viewport::ViewportSettings>()
        .cloned();
    json!({
        "scene": world.resource::<EditorDocument>().scene_path.file_name().map(|n| n.to_string_lossy().to_string()),
        "play_state": format!("{:?}", crate::runtime_host::transport_state(world)),
        "mode": if editing { "edit" } else { "play" },
        "camera": camera,
        "selection": selection,
        "viewport": settings.map(|s| json!({ "preview_environment": s.preview_environment, "ui_2d": s.ui_2d, "camera_preview": s.camera_preview })),
        "debug_layers": super::tools::viewport::debug_layers_json(world),
        "frame": world.resource::<McpState>().frame,
        "timestamp": super::unix_now(),
    })
}

fn camera_state(world: &mut World, source: Source) -> Value {
    // The camera actually rendering the viewport: the editor camera, or the game camera in Play.
    let mut q = world.query::<(
        &Camera,
        &GlobalTransform,
        Option<&Name>,
        Option<&crate::viewport::EditorCamera>,
        Option<&Projection>,
    )>();
    let mut best: Option<(isize, Value)> = None;
    for (cam, gt, name, editor, proj) in q.iter(world) {
        if !cam.is_active || cam.order >= 100 {
            continue;
        }
        if source == Source::GameWindow && editor.is_some() {
            continue;
        }
        let t = gt.compute_transform();
        let (y, x, _) = t.rotation.to_euler(EulerRot::YXZ);
        let fov = match proj {
            Some(Projection::Perspective(p)) => Some(p.fov.to_degrees()),
            _ => None,
        };
        let v = json!({
            "name": name.map(|n| n.as_str().to_string()).unwrap_or_else(|| "camera".into()),
            "editor_camera": editor.is_some(),
            "position": query::vec3(t.translation),
            "forward": query::vec3(t.forward().as_vec3()),
            "pitch_deg": query::round(x.to_degrees()),
            "yaw_deg": query::round(y.to_degrees()),
            "fov_deg": fov.map(query::round),
            "orthographic": matches!(proj, Some(Projection::Orthographic(_))),
        });
        if best.as_ref().is_none_or(|b| cam.order > b.0) {
            best = Some((cam.order, v));
        }
    }
    best.map(|b| b.1).unwrap_or(Value::Null)
}

/// Convert a screenshot (8-bit RGBA/BGRA) to an RGBA image.
pub fn to_rgba(image: &Image) -> Result<image::RgbaImage, ToolError> {
    use bevy::render::render_resource::TextureFormat;
    let w = image.texture_descriptor.size.width;
    let h = image.texture_descriptor.size.height;
    let data = image
        .data
        .as_ref()
        .ok_or_else(|| ToolError::new("CAPTURE_FAILED", "empty screenshot"))?;
    let bgra = match image.texture_descriptor.format {
        TextureFormat::Bgra8Unorm | TextureFormat::Bgra8UnormSrgb => true,
        TextureFormat::Rgba8Unorm | TextureFormat::Rgba8UnormSrgb => false,
        other => {
            return Err(ToolError::new(
                "CAPTURE_FAILED",
                format!("unsupported screenshot format {other:?}"),
            ));
        }
    };
    let row = (w * 4) as usize;
    if data.len() < row * h as usize {
        return Err(ToolError::new(
            "CAPTURE_FAILED",
            "screenshot data is shorter than its size",
        ));
    }
    let stride = data.len() / h as usize;
    let mut out = Vec::with_capacity(row * h as usize);
    for y in 0..h as usize {
        let line = &data[y * stride..y * stride + row];
        for px in line.chunks_exact(4) {
            if bgra {
                out.extend_from_slice(&[px[2], px[1], px[0], 255]);
            } else {
                out.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
        }
    }
    image::RgbaImage::from_raw(w, h, out)
        .ok_or_else(|| ToolError::new("CAPTURE_FAILED", "bad screenshot buffer"))
}

/// Downscale so the longest side is ≤ `max`, then PNG-encode.
pub fn encode_png(img: image::RgbaImage, max: u32) -> Result<(Vec<u8>, u32, u32), ToolError> {
    let (w, h) = img.dimensions();
    let longest = w.max(h).max(1);
    let img = if longest > max {
        let s = max as f32 / longest as f32;
        let (nw, nh) = (
            ((w as f32 * s).round() as u32).max(1),
            ((h as f32 * s).round() as u32).max(1),
        );
        image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let (ow, oh) = img.dimensions();
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut out, image::ImageFormat::Png)
        .map_err(|e| ToolError::new("CAPTURE_FAILED", e.to_string()))?;
    Ok((out.into_inner(), ow, oh))
}
