//! CPU rendering of the same egui meshes used by the native UI. No window, GPU,
//! desktop capture, input injection or browser is needed for proofs and PNG export.
use crate::{
    analysis::{CHARTS, ChartKind, Snapshot},
    model::{Activity, CATEGORIES, Settings},
    store,
    ui::{self, DaymarkUi, Page},
};
use anyhow::{Context, Result, bail};
use eframe::egui::{
    self, Pos2, Rect, TextureId, Vec2,
    epaint::{ImageData, Primitive},
};
use std::{collections::HashMap, path::Path, sync::Arc, time::Instant};

#[derive(Default)]
pub struct SoftwareRenderer {
    textures: HashMap<TextureId, egui::ColorImage>,
}
impl SoftwareRenderer {
    fn update(&mut self, delta: &mut egui::TexturesDelta) {
        for (id, changes) in &delta.set {
            for change in changes {
                let ImageData::Color(image) = &change.image;
                if let Some([x, y]) = change.pos {
                    if let Some(texture) = self.textures.get_mut(id) {
                        for row in 0..image.size[1] {
                            let to = (y + row) * texture.size[0] + x;
                            texture.pixels[to..to + image.size[0]].copy_from_slice(
                                &image.pixels[row * image.size[0]..(row + 1) * image.size[0]],
                            )
                        }
                    }
                } else {
                    self.textures.insert(*id, image.as_ref().clone());
                }
            }
        }
        delta.set.clear();
    }
    fn free(&mut self, delta: &mut egui::TexturesDelta) {
        for id in delta.free.drain() {
            self.textures.remove(&id);
        }
    }
    pub fn frame(
        &mut self,
        ctx: &egui::Context,
        mut output: egui::FullOutput,
        width: u32,
        height: u32,
    ) -> image::RgbaImage {
        self.update(&mut output.textures_delta);
        let scale = output.pixels_per_point;
        let primitives = ctx.tessellate(output.shapes, scale);
        let mut pixels = vec![[0u8; 4]; width as usize * height as usize];
        for clipped in primitives {
            let Primitive::Mesh(mesh) = clipped.primitive else {
                continue;
            };
            let Some(texture) = self.textures.get(&mesh.texture_id) else {
                continue;
            };
            let clip = clipped.clip_rect * scale;
            for triangle in mesh.indices.as_chunks::<3>().0 {
                let vertices = [
                    mesh.vertices[triangle[0] as usize],
                    mesh.vertices[triangle[1] as usize],
                    mesh.vertices[triangle[2] as usize],
                ];
                let p = [
                    vertices[0].pos * scale,
                    vertices[1].pos * scale,
                    vertices[2].pos * scale,
                ];
                let area =
                    (p[1].x - p[0].x) * (p[2].y - p[0].y) - (p[1].y - p[0].y) * (p[2].x - p[0].x);
                if area.abs() < 0.00001 {
                    continue;
                }
                let xmin = p
                    .iter()
                    .map(|p| p.x)
                    .fold(f32::INFINITY, f32::min)
                    .max(clip.left())
                    .floor()
                    .max(0.) as u32;
                let xmax = p
                    .iter()
                    .map(|p| p.x)
                    .fold(f32::NEG_INFINITY, f32::max)
                    .min(clip.right())
                    .ceil()
                    .min(width as f32) as u32;
                let ymin = p
                    .iter()
                    .map(|p| p.y)
                    .fold(f32::INFINITY, f32::min)
                    .max(clip.top())
                    .floor()
                    .max(0.) as u32;
                let ymax = p
                    .iter()
                    .map(|p| p.y)
                    .fold(f32::NEG_INFINITY, f32::max)
                    .min(clip.bottom())
                    .ceil()
                    .min(height as f32) as u32;
                for y in ymin..ymax {
                    for x in xmin..xmax {
                        let point = Pos2::new(x as f32 + 0.5, y as f32 + 0.5);
                        let a = ((p[1].x - point.x) * (p[2].y - point.y)
                            - (p[1].y - point.y) * (p[2].x - point.x))
                            / area;
                        let b = ((p[2].x - point.x) * (p[0].y - point.y)
                            - (p[2].y - point.y) * (p[0].x - point.x))
                            / area;
                        let c = 1. - a - b;
                        if a < -0.00001 || b < -0.00001 || c < -0.00001 {
                            continue;
                        }
                        let uv = vertices[0].uv.to_vec2() * a
                            + vertices[1].uv.to_vec2() * b
                            + vertices[2].uv.to_vec2() * c;
                        let tx = (uv.x * texture.size[0] as f32 - 0.5)
                            .clamp(0., (texture.size[0] - 1) as f32);
                        let ty = (uv.y * texture.size[1] as f32 - 0.5)
                            .clamp(0., (texture.size[1] - 1) as f32);
                        let x0 = tx.floor() as usize;
                        let y0 = ty.floor() as usize;
                        let x1 = (x0 + 1).min(texture.size[0] - 1);
                        let y1 = (y0 + 1).min(texture.size[1] - 1);
                        let fx = tx - x0 as f32;
                        let fy = ty - y0 as f32;
                        let colors = [
                            texture.pixels[y0 * texture.size[0] + x0].to_array(),
                            texture.pixels[y0 * texture.size[0] + x1].to_array(),
                            texture.pixels[y1 * texture.size[0] + x0].to_array(),
                            texture.pixels[y1 * texture.size[0] + x1].to_array(),
                        ];
                        let vc = [
                            vertices[0].color.to_array(),
                            vertices[1].color.to_array(),
                            vertices[2].color.to_array(),
                        ];
                        let mut source = [0f32; 4];
                        for channel in 0..4 {
                            let sample = colors[0][channel] as f32 * (1. - fx) * (1. - fy)
                                + colors[1][channel] as f32 * fx * (1. - fy)
                                + colors[2][channel] as f32 * (1. - fx) * fy
                                + colors[3][channel] as f32 * fx * fy;
                            source[channel] = sample
                                * (vc[0][channel] as f32 * a
                                    + vc[1][channel] as f32 * b
                                    + vc[2][channel] as f32 * c)
                                / 255.;
                        }
                        let destination = &mut pixels[(y * width + x) as usize];
                        let alpha = source[3] / 255.;
                        for channel in 0..4 {
                            destination[channel] = (source[channel]
                                + destination[channel] as f32 * (1. - alpha))
                                .clamp(0., 255.)
                                .round() as u8;
                        }
                    }
                }
            }
        }
        self.free(&mut output.textures_delta);
        let raw = pixels.into_iter().flatten().collect();
        image::RgbaImage::from_raw(width, height, raw).unwrap()
    }
}
fn input(width: f32, height: f32, scale: f32, time: f64) -> egui::RawInput {
    let mut raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, height))),
        time: Some(time),
        focused: true,
        ..Default::default()
    };
    raw.viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .native_pixels_per_point = Some(scale);
    raw
}
pub fn export_chart(path: &Path, snapshot: &Snapshot, kind: ChartKind, light: bool) -> Result<()> {
    let ctx = egui::Context::default();
    ui::install_fonts(&ctx);
    ui::configure(&ctx, light);
    let count = snapshot.buckets(kind).len();
    let height = if matches!(
        kind,
        ChartKind::Categories | ChartKind::Apps | ChartKind::Websites
    ) {
        (count as f32 * 37. + 205.).max(500.)
    } else {
        620.
    };
    let mut renderer = SoftwareRenderer::default();
    let mut last = None;
    for n in 0..3 {
        let output = ctx.run_ui(input(1200., height, 2., n as f64 / 30.), |ui| {
            ui::paint_chart(ui, snapshot, kind, light, height, ui::ChartSurface::Export);
        });
        last = Some(renderer.frame(&ctx, output, 2400, (height * 2.).ceil() as u32));
    }
    let image = last.unwrap();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    image.save(path).context("Could not save PNG")?;
    Ok(())
}
fn draw_app(
    app: &mut DaymarkUi,
    ctx: &egui::Context,
    renderer: &mut SoftwareRenderer,
    width: u32,
    height: u32,
) -> image::RgbaImage {
    let mut image = None;
    let time = ctx.input(|i| i.time) + 1.;
    for n in 0..3 {
        let output = ctx.run_ui(
            input(width as f32, height as f32, 1., time + n as f64 / 10.),
            |ui| app.draw(ui),
        );
        image = Some(renderer.frame(ctx, output, width, height));
    }
    image.unwrap()
}
pub fn review(directory: &Path) -> Result<()> {
    if directory.exists() {
        bail!("Review directory already exists; choose a new directory")
    }
    std::fs::create_dir_all(directory)?;
    let started = Instant::now();
    let mut app = DaymarkUi::new(true)?;
    let (from, to) = app.range()?;
    let read = store::read(&app.root.join("data"), &app.settings, from, to, true);
    app.rows = Arc::new(read.rows.into_iter().map(Arc::new).collect());
    app.review_storage_size();
    app.recompute_proof();
    let mut manifest = Vec::new();
    for light in [false, true] {
        app.settings.light_mode = light;
        let theme = if light { "light" } else { "dark" };
        app.recompute_proof();
        for (width, height) in [(1240, 800), (1000, 680)] {
            let ctx = egui::Context::default();
            ui::install_fonts(&ctx);
            ui::configure(&ctx, light);
            let mut renderer = SoftwareRenderer::default();
            for (page, label) in [
                (Page::Overview, "overview"),
                (Page::Usage, "usage"),
                (Page::Charts, "charts"),
                (Page::Categories, "categories"),
                (Page::Archives, "archives"),
                (Page::Settings, "settings"),
            ] {
                app.page = page;
                app.recompute_proof();
                let name = format!("{theme}-{width}-{label}.png");
                draw_app(&mut app, &ctx, &mut renderer, width, height)
                    .save(directory.join(&name))?;
                manifest.push(name);
            }
        }
        for (kind, label) in CHARTS {
            let name = format!("{theme}-chart-{}.png", label.replace(' ', "-"));
            export_chart(&directory.join(&name), &app.snapshot, kind, light)?;
            manifest.push(name);
        }
    }
    // A labeled fictional fixture exercises the category palette.
    let today = LocalDate::today();
    let mut rows = Vec::new();
    let mut settings = Settings::default();
    let start = chrono::Utc::now().timestamp_millis();
    for (i, category) in CATEGORIES.iter().enumerate() {
        let app = format!("Fictional app {}", i + 1);
        settings.rules.push(crate::model::Rule {
            kind: "App".into(),
            pattern: app.clone(),
            title_domain: String::new(),
            category: (*category).into(),
            keep_active: false,
            exclude: false,
        });
        rows.push(Arc::new(Activity::new(
            start + i as i64 * 60000,
            start + i as i64 * 60000 + (i as i64 + 1) * 5000,
            &app,
            "Fictional validation data",
            "",
            "",
            "active",
        )));
    }
    let fixture = Snapshot::new(
        &rows,
        &settings,
        today,
        today,
        false,
        "All categories",
        "Fictional validation data",
    );
    for light in [false, true] {
        let name = format!(
            "fixture-{}-all-category-colors.png",
            if light { "light" } else { "dark" }
        );
        export_chart(
            &directory.join(&name),
            &fixture,
            ChartKind::Categories,
            light,
        )?;
        manifest.push(name);
    }
    manifest.extend(interaction_review(Some(directory))?);
    manifest.extend(detail_review(Some(directory))?);
    manifest.extend(report_controls_review(Some(directory))?);
    manifest.extend(youtube_review(directory)?);
    let report = serde_json::json!({"kind":"Offscreen rendering of the Rust UI; no desktop control or capture", "version":env!("CARGO_PKG_VERSION"),"files":manifest,"elapsed_seconds":started.elapsed().as_secs_f64(),"real_records":app.rows.len(),"warnings":read.warnings});
    std::fs::write(
        directory.join("review.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    Ok(())
}

/// Render the actual workspace with reproducible fictional activity and input.
pub fn workspace_review(directory: &Path) -> Result<()> {
    if directory.exists() {
        bail!("Workspace review directory already exists");
    }
    std::fs::create_dir_all(directory)?;
    let mut app = DaymarkUi::fixture(std::path::PathBuf::from(r"C:\Daymark example"));
    app.from = app.to - chrono::Duration::days(6);
    for days in 0..7 {
        let date = app.to - chrono::Duration::days(days);
        let (midnight, _) = ui::date_range(date, date)?;
        for (hour, minutes, name, category, domain, title) in [
            (8, 35, "Planner", "Productivity", "", "Planning the week"),
            (9, 52, "Code Studio", "Programming", "", "Activity timeline"),
            (
                10,
                31,
                "Brave",
                "Browsing",
                "example.com",
                "Reference materials",
            ),
            (
                11,
                42,
                "Design Studio",
                "Creativity",
                "",
                "Workspace layout",
            ),
            (
                13,
                56,
                "Code Studio",
                "Programming",
                "",
                "Date range regression",
            ),
            (
                14,
                24,
                "Brave",
                "Browsing",
                "docs.example.com",
                "Review notes",
            ),
            (
                16,
                37,
                "Reading Room",
                "Productivity",
                "",
                "A practical guide",
            ),
            (19, 26, "Cinema", "Entertainment", "", "Evening film"),
        ] {
            if days == 0 && domain.is_empty() {
                app.settings.rules.push(crate::model::Rule {
                    kind: "App".into(),
                    pattern: name.into(),
                    title_domain: String::new(),
                    category: category.into(),
                    keep_active: false,
                    exclude: false,
                });
            }
            let start = midnight + hour * 3_600_000;
            Arc::make_mut(&mut app.rows).push(Arc::new(Activity::new(
                start,
                start + (minutes + days % 4) * 60_000,
                name,
                title,
                domain,
                "",
                "active",
            )));
        }
    }
    let fixture_root = directory.join("fixture");
    let mut writer = store::Store::new(fixture_root.join("data"))?;
    for row in app.rows.iter() {
        writer.append((**row).clone())?;
    }
    drop(writer);
    app.sql = "CREATE TABLE plans (id INTEGER PRIMARY KEY, project TEXT NOT NULL);\nINSERT INTO plans (project) VALUES ('Website audit'), ('Release notes');\nSELECT * FROM plans;".into();
    app.sql_result =
        Some(crate::database::workspace_sql(&fixture_root, &app.sql).map_err(|e| e.to_string()));
    let example_root = std::mem::replace(&mut app.root, fixture_root);
    app.load_database_fixture()?;
    app.root = example_root;
    app.recompute_proof();
    for light in [false, true] {
        app.settings.light_mode = light;
        let theme = if light { "light" } else { "dark" };
        for (width, height) in [(1240, 800), (1000, 680)] {
            let ctx = egui::Context::default();
            ui::install_fonts(&ctx);
            ui::configure(&ctx, light);
            let mut renderer = SoftwareRenderer::default();
            for (page, label) in ui::PAGES {
                app.page = page;
                app.recompute_proof();
                draw_app(&mut app, &ctx, &mut renderer, width, height)
                    .save(directory.join(format!("{theme}-{width}-{label}.png")))?;
                if page == Page::Overview {
                    app.overview_chart = ChartKind::OverTime;
                    draw_app(&mut app, &ctx, &mut renderer, width, height)
                        .save(directory.join(format!("{theme}-{width}-Overview-over-time.png")))?;
                    app.overview_chart = ChartKind::Hours;
                }
            }
        }
    }
    workspace_sequence(directory, &mut app)?;
    workspace_keyboard(directory, &mut app)?;
    release_controls_review(directory, &mut app)?;
    app.page = Page::Archives;
    app.prepare_archive_fixture();
    let ctx = egui::Context::default();
    ui::install_fonts(&ctx);
    ui::configure(&ctx, app.settings.light_mode);
    let mut renderer = SoftwareRenderer::default();
    draw_app(&mut app, &ctx, &mut renderer, 1240, 800);
    draw_app(&mut app, &ctx, &mut renderer, 1240, 800)
        .save(directory.join("archive-confirmation.png"))?;
    Ok(())
}
fn workspace_sequence(directory: &Path, app: &mut DaymarkUi) -> Result<()> {
    const WIDTH: u32 = 1240;
    const HEIGHT: u32 = 800;
    app.settings.light_mode = false;
    app.page = Page::Overview;
    app.recompute_proof();
    let ctx = egui::Context::default();
    ui::install_fonts(&ctx);
    ui::configure(&ctx, false);
    let mut renderer = SoftwareRenderer::default();
    draw_app(app, &ctx, &mut renderer, WIDTH, HEIGHT);
    let target = |app: &DaymarkUi, prefix: &str| -> Result<Pos2> {
        app.probes
            .iter()
            .filter(|(key, rect)| key.starts_with(prefix) && rect.center().y < 735.)
            .min_by(|a, b| a.1.min.y.total_cmp(&b.1.min.y))
            .map(|(_, rect)| rect.center())
            .context("Missing workspace review target")
    };
    let original_width = app
        .scroll_probe
        .as_ref()
        .context("Missing Overview scroll viewport")?
        .viewport
        .width();
    let category = target(app, "overview-category:")?;
    let row = target(app, "overview-app:")?;
    let settings = app.probes["nav-Settings"].center();
    let origin = ctx.input(|i| i.time) + 1. / 30.;
    let mut pointer = egui::pos2(185., 64.);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let mut close_widths = Vec::new();
    for index in 0..135 {
        let mut raw = input(WIDTH as f32, HEIGHT as f32, 1., origin + index as f64 / 30.);
        pointer = match index {
            14 => category,
            47 => row,
            97 => app
                .probes
                .get("inspector-close")
                .context("Missing Close button")?
                .center(),
            107 => settings,
            _ => pointer,
        };
        raw.events.push(egui::Event::PointerMoved(pointer));
        if matches!(index, 75 | 97 | 107) {
            raw.events.push(button(pointer, true));
        }
        if matches!(index, 76 | 98 | 108) {
            raw.events.push(button(pointer, false));
        }
        let output = ctx.run_ui(raw, |ui| app.draw(ui));
        match index {
            18 => anyhow::ensure!(
                !app.probes.contains_key("overview-preview"),
                "Short pointer dwell opened a preview"
            ),
            38 | 47 => anyhow::ensure!(
                app.probes.contains_key("overview-preview"),
                "Dwell or immediate warm handoff lost its card"
            ),
            92 => anyhow::ensure!(
                app.details.is_some() && !app.probes.contains_key("overview-preview"),
                "Inspection did not replace its preview"
            ),
            98 => anyhow::ensure!(
                app.details.is_none(),
                "Close did not dismiss the detail window"
            ),
            119 => anyhow::ensure!(
                app.page == Page::Settings,
                "Navigation did not switch pages"
            ),
            _ => {}
        }
        if (97..=106).contains(&index) {
            let visible_width = app
                .scroll_probe
                .as_ref()
                .context("Report vanished while closing details")?
                .viewport
                .width();
            anyhow::ensure!(
                (visible_width - original_width).abs() < 1.,
                "Closing the right lane moved the Overview chart"
            );
            close_widths.push(
                app.probes
                    .get("inspector-visible")
                    .map_or(0., egui::Rect::width),
            );
        }
        if let Some(rect) = app.probes.get("inspector-visible") {
            if index == 79 || index == 101 {
                anyhow::ensure!(
                    rect.width() > 0. && rect.width() < 305.,
                    "Inspector should move while opening or closing"
                );
            }
            if index == 92 {
                anyhow::ensure!(
                    (rect.width() - 306.).abs() < 1. && rect.left() >= 880.,
                    "Inspector should settle into the right lane"
                );
                let visible_width = app
                    .scroll_probe
                    .as_ref()
                    .context("Report vanished while inspecting")?
                    .viewport
                    .width();
                anyhow::ensure!(
                    (visible_width - original_width).abs() < 1.,
                    "Opening the right lane moved the Overview chart"
                );
            }
        } else if matches!(index, 79 | 92 | 101) {
            bail!("Missing inspector frame {index}");
        }
        let mut frame = renderer.frame(&ctx, output, WIDTH, HEIGHT);
        if let Some(name) = match index {
            38 => Some("category-hover"),
            70 => Some("app-hover"),
            92 => Some("activity-details"),
            _ => None,
        } {
            frame.save(directory.join(format!("dark-1240-{name}.png")))?;
        }
        // Mark the replay pointer without changing the app mesh or its hit testing.
        for dy in -6..=6 {
            for dx in -6..=6 {
                let radius = dx * dx + dy * dy;
                if radius <= 36 {
                    let x = pointer.x as i32 + dx;
                    let y = pointer.y as i32 + dy;
                    if x >= 0 && y >= 0 && x < WIDTH as i32 && y < HEIGHT as i32 {
                        frame.put_pixel(
                            x as u32,
                            y as u32,
                            image::Rgba(if radius >= 20 {
                                [14, 25, 24, 255]
                            } else {
                                [255, 255, 255, 255]
                            }),
                        );
                    }
                }
            }
        }
        frame.save(directory.join(format!("motion-{index:03}.png")))?;
    }
    anyhow::ensure!(
        close_widths
            .windows(2)
            .skip(1) // Button release triggers the next paint.
            .all(|pair| pair[1] <= pair[0]
                && (pair[0] == 0. || pair[1] < pair[0])
                && pair[0] - pair[1] < 74.)
            && close_widths.last() == Some(&0.),
        "Inspector stalled or disappeared before reaching the edge: {close_widths:?}"
    );
    std::fs::write(
        directory.join("inspector-close-widths.json"),
        serde_json::to_vec_pretty(&close_widths)?,
    )?;
    Ok(())
}

fn release_controls_review(directory: &Path, app: &mut DaymarkUi) -> Result<()> {
    use egui::CursorIcon::{Default, PointingHand, Text};
    app.details = None;
    app.activity_mode = 2;
    let mut results = Vec::new();
    for light in [false, true] {
        app.settings.light_mode = light;
        for (width, height) in [(1240, 800), (1000, 680)] {
            for (page, probes) in [
                (
                    Page::Overview,
                    &[
                        ("nav-Activity", PointingHand),
                        ("wordmark", Default),
                        ("date-from", PointingHand),
                    ][..],
                ),
                (Page::Activity, &[("activity-detail-cell", PointingHand)]),
                (
                    Page::Settings,
                    &[
                        ("privacy-check", PointingHand),
                        ("privacy-manage", PointingHand),
                    ],
                ),
                (
                    Page::Renames,
                    &[("add-rename", PointingHand), ("rename-search", Text)],
                ),
                (
                    Page::Data,
                    &[
                        ("db-first-row", PointingHand),
                        ("db-filter", Text),
                        ("db-load", PointingHand),
                    ],
                ),
            ] {
                app.page = page;
                app.recompute_proof();
                let ctx = egui::Context::default();
                ui::install_fonts(&ctx);
                ui::configure(&ctx, light);
                let mut renderer = SoftwareRenderer::default();
                draw_app(app, &ctx, &mut renderer, width, height);
                for &(key, expected) in probes {
                    let target = app
                        .probes
                        .get(key)
                        .with_context(|| format!("Missing cursor target {key}"))?
                        .center();
                    let mut raw = input(
                        width as f32,
                        height as f32,
                        1.,
                        ctx.input(|i| i.time) + 0.05,
                    );
                    raw.events.push(egui::Event::PointerMoved(target));
                    let mut output = ctx.run_ui(raw, |ui| app.draw(ui));
                    let actual = output.platform_output.cursor_icon;
                    output.textures_delta.clear();
                    anyhow::ensure!(
                        actual == expected,
                        "{page:?} {key} cursor {actual:?}, expected {expected:?} ({width}, light={light})"
                    );
                    results.push(serde_json::json!({"page":format!("{page:?}"),"width":width,"light":light,"control":key,"cursor":format!("{actual:?}")}));
                }
                if let Some(key) = match page {
                    Page::Data => Some("db-first-row"),
                    Page::Settings => Some("privacy-manage"),
                    Page::Renames => Some("rename-edit"),
                    _ => None,
                } {
                    let pos = app.probes[key].center();
                    for pressed in [true, false] {
                        let mut raw = input(
                            width as f32,
                            height as f32,
                            1.,
                            ctx.input(|i| i.time) + 0.05,
                        );
                        raw.events = vec![
                            egui::Event::PointerMoved(pos),
                            egui::Event::PointerButton {
                                pos,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: egui::Modifiers::NONE,
                            },
                        ];
                        let mut output = ctx.run_ui(raw, |ui| app.draw(ui));
                        renderer.update(&mut output.textures_delta);
                        renderer.free(&mut output.textures_delta);
                    }
                    let (name, modal) = match page {
                        Page::Data => ("record", "record-dialog"),
                        Page::Renames => ("rename-editor", "rename-dialog"),
                        _ => ("website-exclusions", "exclusion-dialog"),
                    };
                    let theme = if light { "light" } else { "dark" };
                    draw_app(app, &ctx, &mut renderer, width, height);
                    draw_app(app, &ctx, &mut renderer, width, height)
                        .save(directory.join(format!("{theme}-{width}-{name}.png")))?;
                    let panel = app.probes.get(modal).context("Dialog did not open")?;
                    let center = Pos2::new(width as f32 / 2., height as f32 / 2.);
                    anyhow::ensure!(
                        panel.center().distance(center) < 8.,
                        "{modal} not centered: {panel:?}, expected {center:?}"
                    );
                    let mut raw = input(
                        width as f32,
                        height as f32,
                        1.,
                        ctx.input(|i| i.time) + 0.05,
                    );
                    raw.events.push(egui::Event::Key {
                        key: egui::Key::Escape,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    });
                    let mut output = ctx.run_ui(raw, |ui| app.draw(ui));
                    output.textures_delta.clear();
                    draw_app(app, &ctx, &mut renderer, width, height);
                    anyhow::ensure!(
                        !app.probes.contains_key(modal),
                        "Escape did not dismiss {modal}"
                    );
                }
                if page == Page::Data {
                    let mut raw = input(
                        width as f32,
                        height as f32,
                        1.,
                        ctx.input(|i| i.time) + 0.05,
                    );
                    let modifiers = egui::Modifiers {
                        ctrl: true,
                        command: true,
                        ..egui::Modifiers::NONE
                    };
                    raw.events.push(egui::Event::Key {
                        key: egui::Key::F,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers,
                    });
                    let mut output = ctx.run_ui(raw, |ui| app.draw(ui));
                    output.textures_delta.clear();
                    anyhow::ensure!(
                        ctx.memory(|m| m.focused().is_some()),
                        "Ctrl+F did not focus search"
                    );
                    app.sql_tab = true;
                    let theme = if light { "light" } else { "dark" };
                    draw_app(app, &ctx, &mut renderer, width, height)
                        .save(directory.join(format!("{theme}-{width}-sql-workspace.png")))?;
                    app.sql_tab = false;
                }
            }
        }
    }
    std::fs::write(
        directory.join("cursor-review.json"),
        serde_json::to_vec_pretty(&results)?,
    )?;
    Ok(())
}

fn workspace_keyboard(directory: &Path, app: &mut DaymarkUi) -> Result<()> {
    app.page = Page::Overview;
    app.recompute_proof();
    let ctx = egui::Context::default();
    ui::install_fonts(&ctx);
    ui::configure(&ctx, false);
    let mut renderer = SoftwareRenderer::default();
    draw_app(app, &ctx, &mut renderer, 1240, 800);
    let origin = ctx.input(|input| input.time) + 1.;
    let key = |key, pressed| egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    for index in 0..56 {
        let time = origin + index as f64 / 30.;
        let mut raw = input(1240., 800., 1., time);
        raw.events
            .extend([key(egui::Key::Tab, true), key(egui::Key::Tab, false)]);
        let output = ctx.run_ui(raw, |ui| app.draw(ui));
        if app.probes.contains_key("overview-preview") {
            renderer
                .frame(&ctx, output, 1240, 800)
                .save(directory.join("dark-1240-keyboard-preview.png"))?;
            let mut raw = input(1240., 800., 1., time + 1. / 30.);
            raw.events.push(key(egui::Key::Enter, true));
            let _ = ctx.run_ui(raw, |ui| app.draw(ui));
            anyhow::ensure!(app.details.is_some(), "Enter did not open the focused row");
            return Ok(());
        }
    }
    bail!("Tab did not reach an Overview preview")
}

fn youtube_review(directory: &Path) -> Result<Vec<String>> {
    let today = LocalDate::today();
    let (start, _) = ui::date_range(today, today)?;
    let mut video = Activity::new(
        start,
        start + 1_020_000,
        "brave",
        "Evening practice - YouTube - Brave",
        "youtube.com",
        "",
        "active",
    );
    video.youtube = Some(Arc::new(crate::youtube::Video {
        channel_id: "UCabcdefghijklmnopqrstuv".into(),
        channel_name: "Fictional Piano Studio".into(),
        duration_seconds: Some(500),
        loop_enabled: true,
        restart_observed: true,
    }));
    let mut files = Vec::new();
    for light in [false, true] {
        for (width, height) in [(1000, 680), (1240, 800)] {
            for (page, label) in [
                (Page::Usage, "usage"),
                (Page::Activity, "timeline"),
                (Page::Settings, "settings"),
                (Page::Categories, "rule"),
            ] {
                let mut app = DaymarkUi::new(true)?;
                app.settings = Settings {
                    light_mode: light,
                    ..Settings::default()
                };
                app.page = page;
                app.rows = Arc::new(vec![Arc::new(video.clone())]);
                app.activity_mode = 2;
                app.levels = 16;
                if page == Page::Categories {
                    app.editor = Some(ui::Editor {
                        original: None,
                        kind: "YouTube channel".into(),
                        pattern: "UCabcdefghijklmnopqrstuv".into(),
                        title_domain: String::new(),
                        category: "Creative work".into(),
                        keep: true,
                        exclude: false,
                    });
                }
                app.recompute_proof();
                let ctx = egui::Context::default();
                ui::install_fonts(&ctx);
                ui::configure(&ctx, light);
                let mut renderer = SoftwareRenderer::default();
                let theme = if light { "light" } else { "dark" };
                let name = format!("youtube-{theme}-{width}-{label}.png");
                draw_app(&mut app, &ctx, &mut renderer, width, height)
                    .save(directory.join(&name))?;
                files.push(name);
            }
        }
    }
    Ok(files)
}

fn report_controls_review(directory: Option<&Path>) -> Result<Vec<String>> {
    let mut files = Vec::new();
    let day = LocalDate::today();
    let (start, _) = ui::date_range(day, day)?;
    let sample = [
        ("brave", "(5) YouTube - Brave", "youtube.com", 600_000),
        ("brave", "YouTube - Brave", "youtube.com", 300_000),
        (
            "brave",
            "Fictional piano lesson - YouTube - Brave",
            "youtube.com",
            720_000,
        ),
        ("brave", "Open a spreadsheet", "docs.google.com", 540_000),
        ("brave", "Fictional agent chat", "chatgpt.com", 480_000),
        ("brave", "Fictional social feed", "linkedin.com", 420_000),
    ];
    let mut cursor = start;
    let rows = Arc::new(
        sample
            .into_iter()
            .map(|(app, title, domain, ms)| {
                let row = Activity::new(cursor, cursor + ms, app, title, domain, "", "active");
                cursor += ms;
                Arc::new(row)
            })
            .collect(),
    );
    for light in [false, true] {
        let theme = if light { "light" } else { "dark" };
        for (width, height) in [(1240, 800), (1000, 680)] {
            for (page, label) in [
                (Page::Overview, "overview"),
                (Page::Activity, "activity"),
                (Page::Usage, "usage"),
                (Page::Charts, "charts"),
            ] {
                let mut app = DaymarkUi::new(true)?;
                app.settings = Settings {
                    light_mode: light,
                    ..Settings::default()
                };
                app.rows = Arc::clone(&rows);
                app.category = "AI agents".into();
                app.page = page;
                app.activity_mode = 1;
                app.levels = 4;
                app.recompute_proof();
                let ctx = egui::Context::default();
                ui::install_fonts(&ctx);
                ui::configure(&ctx, light);
                let mut renderer = SoftwareRenderer::default();
                let image = draw_app(&mut app, &ctx, &mut renderer, width, height);
                if let Some(directory) = directory {
                    let name = format!("report-{theme}-{width}-{label}-filtered.png");
                    image.save(directory.join(&name))?;
                    files.push(name);
                }
                for control in ["clear-category", "date-30 days"] {
                    let pos = app.probes[control].center();
                    for pressed in [true, false] {
                        let mut raw = input(
                            width as f32,
                            height as f32,
                            1.,
                            ctx.input(|i| i.time) + 0.02,
                        );
                        raw.events.push(egui::Event::PointerMoved(pos));
                        raw.events.push(egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        });
                        let output = ctx.run_ui(raw, |ui| app.draw(ui));
                        renderer.frame(&ctx, output, width, height);
                    }
                    anyhow::ensure!(app.page == page && app.category == "All categories");
                    anyhow::ensure!((app.snapshot.total() - 3060.).abs() < 0.001);
                }
                anyhow::ensure!((app.to - app.from).num_days() == 29);
                if matches!(page, Page::Usage | Page::Activity)
                    && let Some(directory) = directory
                {
                    let name = format!("report-{theme}-{width}-{label}-all.png");
                    draw_app(&mut app, &ctx, &mut renderer, width, height)
                        .save(directory.join(&name))?;
                    files.push(name);
                }
                if page == Page::Activity
                    && let Some(directory) = directory
                {
                    app.page = Page::Categories;
                    app.editor = Some(ui::Editor {
                        original: None,
                        kind: "Title contains".into(),
                        pattern: "Fictional piano lesson".into(),
                        title_domain: "youtube.com".into(),
                        category: "Creative work".into(),
                        keep: true,
                        exclude: false,
                    });
                    let name = format!("report-{theme}-{width}-website-rule.png");
                    draw_app(&mut app, &ctx, &mut renderer, width, height)
                        .save(directory.join(&name))?;
                    files.push(name);
                }
            }
        }
    }
    Ok(files)
}
// Replay pointer events in the actual UI context, never through the desktop.
fn interaction_review(directory: Option<&Path>) -> Result<Vec<String>> {
    let day = LocalDate::today();
    let (start, _) = ui::date_range(day, day)?;
    let rows = vec![
        Arc::new(Activity::new(
            start,
            start + 1_200_000,
            "brave",
            "Fictional validation data",
            "chatgpt.com",
            "",
            "active",
        )),
        Arc::new(Activity::new(
            start + 1_200_000,
            start + 3_600_000,
            "brave",
            "Fictional validation data",
            "example.com",
            "",
            "active",
        )),
    ];
    let snapshot = Snapshot::new(
        &rows,
        &Settings::default(),
        day,
        day,
        false,
        "All categories",
        "Fictional hover validation data",
    );
    let mut files = Vec::new();
    for light in [false, true] {
        let theme = if light { "light" } else { "dark" };
        for kind in [ChartKind::OverTime, ChartKind::Hours, ChartKind::Apps] {
            let ctx = egui::Context::default();
            ui::configure(&ctx, light);
            anyhow::ensure!(
                ctx.global_style().animation_time == 0.
                    && ctx.global_style().interaction.tooltip_delay == 0.
                    && !ctx.global_style().interaction.show_tooltips_only_when_still,
                "Standard chart hover must remain immediate"
            );
            let mut renderer = SoftwareRenderer::default();
            let mut time = 0.;
            let mut rectangles = Vec::new();
            let mut frame = |pointer: Option<Pos2>| {
                time += 1. / 60.;
                let mut raw = input(1000., 620., 1., time);
                if let Some(pointer) = pointer {
                    raw.events.push(egui::Event::PointerMoved(pointer));
                } else {
                    raw.events.push(egui::Event::PointerGone);
                }
                let mut hit = None;
                let output = ctx.run_ui(raw, |ui| {
                    hit =
                        ui::paint_chart(ui, &snapshot, kind, light, 600., ui::ChartSurface::Export);
                });
                let rects: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|s| {
                        if let egui::Shape::Rect(r) = &s.shape {
                            Some((r.rect, r.fill, r.corner_radius))
                        } else {
                            None
                        }
                    })
                    .collect();
                (hit, rects, renderer.frame(&ctx, output, 1000, 620))
            };
            for _ in 0..3 {
                rectangles = frame(None).1;
            }
            for (category, seconds) in [("AI agents", 1200.), ("Browsing", 2400.)] {
                let segment = rectangles
                    .iter()
                    .find(|(_, fill, _)| *fill == ui::color(category, light))
                    .context("Expected a category segment")?;
                anyhow::ensure!(
                    segment.2 == egui::CornerRadius::ZERO,
                    "Stacked segments must have square corners"
                );
                let pointer = segment.0.center();
                let (hit, shapes, _) = frame(Some(pointer));
                let hit = hit.context("Segment hover must react on the first pointer frame")?;
                anyhow::ensure!(
                    hit.category.as_deref() == Some(category)
                        && (hit.seconds - seconds).abs() < 0.001,
                    "Segment tooltip must contain just its category's time"
                );
                anyhow::ensure!(
                    shapes.iter().any(|(rect, fill, _)| rect.contains(pointer)
                        && *fill
                            == ui::color(category, light)
                                .lerp_to_gamma(egui::Color32::WHITE, 0.24)),
                    "Segment highlight must be immediate"
                );
                let (_, _, image) = frame(Some(pointer));
                if let Some(directory) = directory {
                    let name = format!(
                        "fixture-{theme}-hover-{kind:?}-{}.png",
                        category.replace(' ', "-")
                    );
                    image.save(directory.join(&name))?;
                    files.push(name);
                }
            }
            let segment = rectangles
                .iter()
                .find(|(_, fill, _)| *fill == ui::color("Browsing", light))
                .unwrap()
                .0;
            let under = if kind == ChartKind::Apps {
                Pos2::new(segment.center().x, segment.bottom() + 3.)
            } else {
                let chart = rectangles
                    .iter()
                    .find(|(rect, fill, _)| {
                        rect.height() == 600. && *fill == ui::Palette::new(light).surface
                    })
                    .unwrap()
                    .0;
                Pos2::new(segment.center().x, chart.bottom() - 72. - 24. + 10.)
            };
            let (hit, _, _) = frame(Some(under));
            let hit = hit.context("Space below a bar must retain the whole-bucket summary")?;
            anyhow::ensure!(
                hit.category.is_none() && (hit.seconds - 3600.).abs() < 0.001,
                "Bucket summary must reconcile with its segments"
            );
        }
        let ctx = egui::Context::default();
        ui::configure(&ctx, light);
        let mut app = DaymarkUi::new(true)?;
        app.settings.light_mode = light;
        let mut renderer = SoftwareRenderer::default();
        let mut before = None;
        for n in 0..3 {
            let output = ctx.run_ui(input(1000., 680., 1., n as f64 / 60.), |ui| app.draw(ui));
            before = Some(renderer.frame(&ctx, output, 1000, 680));
        }
        let rect = app.probes["nav-Charts"];
        let mut raw = input(1000., 680., 1., 3. / 60.);
        raw.events.push(egui::Event::PointerMoved(rect.center()));
        let output = ctx.run_ui(raw, |ui| app.draw(ui));
        let image = renderer.frame(&ctx, output, 1000, 680);
        let sample = rect.left_center() + Vec2::new(6., 0.);
        anyhow::ensure!(
            image.get_pixel(sample.x as u32, sample.y as u32)
                != before.unwrap().get_pixel(sample.x as u32, sample.y as u32),
            "Workspace hover must change its fill immediately"
        );
        anyhow::ensure!(app.page == Page::Overview, "Hovering must never navigate");
        if let Some(directory) = directory {
            let name = format!("{theme}-workspace-hover.png");
            image.save(directory.join(&name))?;
            files.push(name);
        }
        let day = LocalDate::today();
        let (start, _) = ui::date_range(day, day)?;
        app.rows = Arc::new(vec![Arc::new(Activity::new(
            start + 1000,
            start + 601_000,
            "brave",
            "Fictional research",
            "",
            "",
            "active",
        ))]);
        app.recompute_proof();
        app.background = Some(360.);
        let output = ctx.run_ui(input(1240., 800., 1., 0.10), |ui| app.draw(ui));
        let before = renderer.frame(&ctx, output, 1240, 800);
        let row = app
            .probes
            .iter()
            .find(|(key, _)| key.starts_with("overview-app:"))
            .map(|(_, rect)| *rect)
            .context("Missing Overview app row")?;
        let pointer = row.left_center() + Vec2::new(39., 0.);
        let mut raw = input(1240., 800., 1., 0.12);
        raw.events.push(egui::Event::PointerMoved(pointer));
        let output = ctx.run_ui(raw, |ui| app.draw(ui));
        let image = renderer.frame(&ctx, output, 1240, 800);
        let sample = row.left_center() + Vec2::new(5., 0.);
        anyhow::ensure!(
            image.get_pixel(sample.x as u32, sample.y as u32)
                != before.get_pixel(sample.x as u32, sample.y as u32),
            "Overview app text must activate full-row hover"
        );
        for (i, pressed) in [true, false].into_iter().enumerate() {
            let mut raw = input(1240., 800., 1., 0.14 + i as f64 * 0.02);
            raw.events.push(egui::Event::PointerButton {
                pos: pointer,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            let output = ctx.run_ui(raw, |ui| app.draw(ui));
            renderer.frame(&ctx, output, 1240, 800);
        }
        anyhow::ensure!(
            app.details.is_some(),
            "Clicking Overview app text must open details"
        );
        if let Some(directory) = directory {
            let name = format!("{theme}-overview-app-hover.png");
            image.save(directory.join(&name))?;
            files.push(name);
        }
    }
    Ok(files)
}
struct LocalDate;
fn detail_review(directory: Option<&Path>) -> Result<Vec<String>> {
    let day = LocalDate::today();
    let (start, _) = ui::date_range(day, day)?;
    let minute = 60_000;
    let hour = 60 * minute;
    let rows = Arc::new(vec![
        Arc::new(Activity::new(
            start + 9 * hour,
            start + 9 * hour + 20 * minute,
            "vlc",
            "Fictional film A",
            "",
            "",
            "active",
        )),
        Arc::new(Activity::new(
            start + 9 * hour + 20 * minute,
            start + 9 * hour + 30 * minute,
            "mpc-hc64",
            "Fictional film B",
            "",
            "",
            "active",
        )),
        Arc::new(Activity::new(
            start + 9 * hour + 30 * minute,
            start + 9 * hour + 40 * minute,
            "brave",
            "Fictional video C",
            "netflix.com",
            "",
            "active",
        )),
        Arc::new(Activity::new(
            start + 10 * hour,
            start + 10 * hour + 15 * minute,
            "vlc",
            "Fictional film D",
            "",
            "",
            "active",
        )),
        Arc::new(Activity::new(
            start + 10 * hour + 15 * minute,
            start + 10 * hour + 20 * minute,
            "brave",
            "Fictional AI session",
            "chatgpt.com",
            "",
            "active",
        )),
    ]);
    let mut files = Vec::new();
    for light in [false, true] {
        for (page, kind, expected) in [
            (Page::Overview, ChartKind::Hours, 2400.),
            (Page::Charts, ChartKind::Categories, 3300.),
            (Page::Charts, ChartKind::OverTime, 3300.),
            (Page::Charts, ChartKind::Hours, 2400.),
            (Page::Charts, ChartKind::Apps, 2100.),
            (Page::Charts, ChartKind::Websites, 600.),
            (Page::Usage, ChartKind::Categories, 3300.),
        ] {
            let mut app = DaymarkUi::new(true)?;
            app.settings = Settings::default();
            app.settings.light_mode = light;
            app.rows = rows.clone();
            app.page = page;
            app.chart = kind;
            app.recompute_proof();
            let ctx = egui::Context::default();
            ui::install_fonts(&ctx);
            ui::configure(&ctx, light);
            let mut renderer = SoftwareRenderer::default();
            let mut time = 0.;
            let mut frame = |app: &mut DaymarkUi, events: Vec<egui::Event>, capture: bool| {
                time += 1. / 60.;
                let mut raw = input(1000., 680., 1., time);
                raw.events = events;
                let mut output = ctx.run_ui(raw, |ui| app.draw(ui));
                let targets: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|shape| {
                        if let egui::Shape::Rect(rect) = &shape.shape {
                            (rect.fill == ui::color("Entertainment", light)
                                && rect.rect.height() >= 10.
                                && rect.rect.width() > 2.)
                                .then_some(rect.rect)
                        } else {
                            None
                        }
                    })
                    .collect();
                let image = if directory.is_some() {
                    if capture {
                        Some(renderer.frame(&ctx, output, 1000, 680))
                    } else {
                        renderer.update(&mut output.textures_delta);
                        renderer.free(&mut output.textures_delta);
                        None
                    }
                } else {
                    output.textures_delta.clear();
                    None
                };
                (targets, image)
            };
            let mut targets = Vec::new();
            for _ in 0..3 {
                targets = frame(&mut app, vec![], false).0;
            }
            let pointer = targets
                .first()
                .context("Expected an entertainment chart segment")?
                .center();
            frame(&mut app, vec![egui::Event::PointerMoved(pointer)], false);
            for pressed in [true, false] {
                frame(
                    &mut app,
                    vec![egui::Event::PointerButton {
                        pos: pointer,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    }],
                    false,
                );
            }
            let data = app
                .details
                .as_ref()
                .and_then(|panel| panel.data.as_ref())
                .context("Click must open activity details")?;
            anyhow::ensure!(
                (data.snapshot.total() - expected).abs() < 0.001,
                "{page:?}/{kind:?}: expected {expected}, found {}",
                data.snapshot.total()
            );
            anyhow::ensure!(
                data.snapshot
                    .rows
                    .iter()
                    .all(|row| row.category.as_ref() == "Entertainment"),
                "A category click must exclude other categories"
            );
            anyhow::ensure!(
                data.snapshot
                    .rows
                    .iter()
                    .all(|row| row.activity.title.starts_with("Fictional")),
                "Details must retain recorded window titles"
            );
            for _ in 0..15 {
                frame(&mut app, vec![], false);
            }
            let (_, image) = frame(&mut app, vec![], true);
            if let (Some(directory), Some(image)) = (directory, image) {
                let name = format!(
                    "fictional-{}-{page:?}-{kind:?}-details.png",
                    if light { "light" } else { "dark" }
                );
                image.save(directory.join(&name))?;
                files.push(name);
            }
            frame(
                &mut app,
                vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                false,
            );
            anyhow::ensure!(
                app.details.is_none() && app.page == page,
                "Closing details must return to the unchanged report"
            );
        }
    }
    Ok(files)
}
pub fn scroll_review(directory: Option<&Path>) -> Result<serde_json::Value> {
    if let Some(directory) = directory {
        anyhow::ensure!(!directory.exists(), "Choose a new review directory");
        std::fs::create_dir_all(directory)?;
    }
    let mut cases = Vec::new();
    let day = LocalDate::today();
    let (start, _) = ui::date_range(day, day)?;
    let rows: Arc<Vec<_>> = Arc::new(
        (0..600)
            .map(|i| {
                Arc::new(Activity::new(
                    start + i * 2000,
                    start + i * 2000 + 1000,
                    &format!("Fictional app {}", i % 80),
                    &format!("Fictional window {i}"),
                    "",
                    "",
                    "active",
                ))
            })
            .collect(),
    );
    for light in [false, true] {
        for (width, height) in [(1000, 680), (1240, 800)] {
            for source in [
                egui::MouseWheelSource::Unknown,
                egui::MouseWheelSource::Wheel,
                egui::MouseWheelSource::Trackpad,
            ] {
                for page in [
                    Page::Overview,
                    Page::Activity,
                    Page::Usage,
                    Page::Charts,
                    Page::Categories,
                    Page::Archives,
                    Page::Renames,
                    Page::Settings,
                ] {
                    let mut app = DaymarkUi::new(true)?;
                    app.settings = Settings::default();
                    app.settings.light_mode = light;
                    for i in 0..80 {
                        app.settings.rules.push(crate::model::Rule {
                            kind: "App".into(),
                            pattern: format!("Fictional app {i}"),
                            title_domain: String::new(),
                            category: CATEGORIES[i % CATEGORIES.len()].into(),
                            keep_active: false,
                            exclude: false,
                        });
                    }
                    app.settings.archive_folders =
                        (0..30).map(|i| format!("Fictional archive {i}")).collect();
                    app.rows = rows.clone();
                    app.page = page;
                    app.activity_mode = 2;
                    app.chart = ChartKind::Apps;
                    app.recompute_proof();
                    let ctx = egui::Context::default();
                    ui::install_fonts(&ctx);
                    ui::configure(&ctx, light);
                    let mut renderer = SoftwareRenderer::default();
                    let mut time = 0.;
                    let mut frame = |app: &mut DaymarkUi,
                                     delta: f32,
                                     phase: egui::TouchPhase,
                                     capture: bool| {
                        time += 1. / 60.;
                        let mut raw = input(width as f32, height as f32, 1., time);
                        let pointer = app
                            .scroll_probe
                            .map(|p| p.viewport.center())
                            .unwrap_or(Pos2::new(500., 400.));
                        raw.events.push(egui::Event::PointerMoved(pointer));
                        if delta != 0. || phase != egui::TouchPhase::Move {
                            raw.events.push(egui::Event::MouseWheel {
                                unit: egui::MouseWheelUnit::Point,
                                delta: Vec2::new(0., delta),
                                phase,
                                source,
                                modifiers: egui::Modifiers::NONE,
                            });
                        }
                        let mut output = ctx.run_ui(raw, |ui| app.draw(ui));
                        let image = if directory.is_some() {
                            if capture {
                                Some(renderer.frame(&ctx, output, width, height))
                            } else {
                                renderer.update(&mut output.textures_delta);
                                renderer.free(&mut output.textures_delta);
                                None
                            }
                        } else {
                            output.textures_delta.clear();
                            None
                        };
                        (
                            app.scroll_probe.expect("Page must expose its scroll area"),
                            image,
                        )
                    };
                    let mut before = None;
                    for _ in 0..4 {
                        before = Some(frame(&mut app, 0., egui::TouchPhase::Move, false).0);
                    }
                    let initial = before.unwrap();
                    let mut previous = initial;
                    let mut backward = 0f32;
                    let mut overscroll = 0f32;
                    let mut extent_change = 0f32;
                    let mut viewport_change = 0f32;
                    if source == egui::MouseWheelSource::Trackpad {
                        frame(&mut app, 0., egui::TouchPhase::Start, false);
                    }
                    let mut bottom_image = None;
                    for step in 0..36 {
                        let capture = step == 35
                            && width == 1000
                            && !light
                            && source == egui::MouseWheelSource::Wheel
                            && matches!(page, Page::Activity | Page::Usage | Page::Categories);
                        let (now, image) = frame(&mut app, -2400., egui::TouchPhase::Move, capture);
                        backward = backward.max(previous.offset.y - now.offset.y);
                        overscroll = overscroll.max(now.overscroll.y.abs());
                        extent_change =
                            extent_change.max((now.content.y - initial.content.y).abs());
                        viewport_change = viewport_change
                            .max((now.viewport.height() - initial.viewport.height()).abs());
                        previous = now;
                        if image.is_some() {
                            bottom_image = image;
                        }
                    }
                    // Repeated small notches and pauses after reaching the bottom
                    // must not make the list remeasure itself or jump backwards.
                    for _ in 0..12 {
                        for delta in [-40., 0.] {
                            let now = frame(&mut app, delta, egui::TouchPhase::Move, false).0;
                            backward = backward.max(previous.offset.y - now.offset.y);
                            extent_change =
                                extent_change.max((now.content.y - initial.content.y).abs());
                            overscroll = overscroll.max(now.overscroll.y.abs());
                            previous = now;
                        }
                    }
                    frame(&mut app, 0., egui::TouchPhase::End, false);
                    let bottom = previous.offset.y;
                    let mut idle_drift = 0f32;
                    for idle in 0..24 {
                        if idle == 12 {
                            app.recompute_proof();
                        }
                        let now = frame(&mut app, 0., egui::TouchPhase::Move, false).0;
                        idle_drift = idle_drift.max((now.offset.y - bottom).abs());
                        previous = now;
                    }
                    let max_offset = (previous.content.y - previous.viewport.height()).max(0.);
                    let bottom_error = (previous.offset.y - max_offset).abs();
                    if let (Some(directory), Some(image)) = (directory, bottom_image) {
                        image.save(directory.join(format!("fictional-{page:?}-bottom.png")))?;
                    }
                    if source == egui::MouseWheelSource::Trackpad {
                        frame(&mut app, 0., egui::TouchPhase::Start, false);
                    }
                    for _ in 0..36 {
                        previous = frame(&mut app, 2400., egui::TouchPhase::Move, false).0;
                        overscroll = overscroll.max(previous.overscroll.y.abs());
                    }
                    frame(&mut app, 0., egui::TouchPhase::End, false);
                    for _ in 0..24 {
                        previous = frame(&mut app, 0., egui::TouchPhase::Move, false).0;
                    }
                    let passed = backward < 0.5
                        && overscroll < 0.5
                        && extent_change < 0.5
                        && viewport_change < 0.5
                        && idle_drift < 0.5
                        && bottom_error < 0.5
                        && previous.offset.y.abs() < 0.5;
                    cases.push(serde_json::json!({"page":format!("{page:?}"),"light":light,"width":width,"source":format!("{source:?}"),"passed":passed,"backward_jump_px":backward,"overscroll_px":overscroll,"content_height_change_px":extent_change,"viewport_height_change_px":viewport_change,"idle_drift_px":idle_drift,"bottom_error_px":bottom_error,"final_top_offset_px":previous.offset.y}));
                }
            }
        }
    }
    let passed = cases.iter().all(|case| case["passed"] == true);
    let report = serde_json::json!({"kind":"Offscreen scroll-event replay on the actual app UI; fictional data; no desktop input or recording","passed":passed,"cases":cases});
    if let Some(directory) = directory {
        std::fs::write(
            directory.join("scroll-review.json"),
            serde_json::to_vec_pretty(&report)?,
        )?;
    }
    Ok(report)
}
impl LocalDate {
    fn today() -> chrono::NaiveDate {
        chrono::Local::now().date_naive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn report_toolbar_clears_category_and_selects_thirty_days_on_every_report() {
        report_controls_review(None).unwrap();
    }
    #[test]
    fn clicking_all_chart_views_and_usage_opens_the_matching_activity() {
        detail_review(None).unwrap();
    }
    #[test]
    fn scrolling_has_stable_geometry_and_clamped_edges() {
        let report = scroll_review(None).unwrap();
        let failed: Vec<_> = report["cases"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|case| case["passed"] != true)
            .collect();
        assert!(
            report["passed"] == true,
            "Scroll regression: {}",
            serde_json::to_string_pretty(&failed).unwrap()
        );
    }
    #[test]
    fn pointer_hover_is_immediate_and_segment_specific_in_both_themes() {
        interaction_review(None).unwrap();
    }
    #[test]
    fn png_export_uses_real_png_dimensions_and_category_colors() {
        let root = std::env::temp_dir().join(format!(
            "daymark-rust-png-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let d = LocalDate::today();
        let t = chrono::Utc::now().timestamp_millis();
        let rows = vec![Arc::new(Activity::new(
            t,
            t + 60000,
            "brave",
            "Fictional",
            "example.com",
            "",
            "active",
        ))];
        let snapshot = Snapshot::new(
            &rows,
            &Settings::default(),
            d,
            d,
            false,
            "All categories",
            "Fictional validation data",
        );
        let path = root.join("chart.png");
        export_chart(&path, &snapshot, ChartKind::Categories, false).unwrap();
        let img = image::open(path).unwrap().into_rgba8();
        assert_eq!(img.width(), 2400);
        assert!(img.height() >= 1000);
        let yellow = model_color("Browsing");
        assert!(img.pixels().any(|p| p.0[..3] == yellow));
    }
    fn model_color(category: &str) -> [u8; 3] {
        crate::model::category_rgb(category, false)
    }
}
