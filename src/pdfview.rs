//! PDF previews: a page of a PDF file at a time, drawn in the background
//! (read-only) and shown in the HUD's preview panel where images are (see
//! `imageview.rs`). `[` and `]`, or PgUp and PgDn, turn the pages.

use std::path::PathBuf;
use std::sync::Arc;

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::tasks::{AsyncComputeTaskPool, Task, block_on, poll_once};
use bevy::window::PrimaryWindow;
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::{LoadPdfError, Pdf};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings};

use crate::fsread;
use crate::imageview::{ImagePreview, MAX_DISPLAY};
use crate::player::Preview;

/// Pixels drawn for each one of the page's on-screen size (logical px),
/// so small print stays sharp.
const SHARPNESS: f32 = 2.0;
/// A page is drawn in at most this many pixels either way.
const MAX_TEXTURE: f32 = 2048.0;
/// The page is at least this high on screen, however small the window.
const MIN_HEIGHT: f32 = 200.0;
/// What of the window's height is not the page's: the panel is at most
/// 80% of it (see `hud.rs`), less its title, its text and its padding.
const PANEL_FRACTION: f32 = 0.8;
const PANEL_REST: f32 = 100.0;

pub struct PdfViewPlugin;

impl Plugin for PdfViewPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PdfPreview>().add_systems(
            Update,
            show.after(crate::player::PlayerSystems)
                .after(crate::imageview::poll_decode)
                .before(crate::hud::HudSystems),
        );
    }
}

#[derive(Resource, Default)]
pub struct PdfPreview {
    /// File being shown.
    path: Option<PathBuf>,
    bytes: u64,
    /// The file, once it has been read.
    doc: Option<Arc<Pdf>>,
    /// The page to show, from 0, and how many there are.
    page: usize,
    pages: usize,
    /// Set when the page to show is yet to be asked for.
    wanted: bool,
    task: Option<Task<Result<Drawn, String>>>,
    /// The page that was drawn last, and its size in pixels.
    image: Option<(Handle<Image>, Vec2)>,
    /// Why there is nothing to see, if there can't be.
    failed: Option<String>,
    /// What the preview's text last was set to here.
    text: String,
}

impl PdfPreview {
    /// Starts showing `path`, replacing any previous PDF.
    pub fn start(&mut self, path: PathBuf) {
        *self = Self {
            bytes: std::fs::metadata(&path).map_or(0, |m| m.len()),
            path: Some(path),
            wanted: true,
            ..default()
        };
    }
}

/// A page drawn, and the file it is of.
struct Drawn {
    doc: Arc<Pdf>,
    image: Image,
}

/// Draws page `page` of a PDF (the file at the path, if it is yet to be
/// read) to fit in `fit` logical pixels.
fn draw(doc: Result<Arc<Pdf>, PathBuf>, page: usize, fit: Vec2) -> Result<Drawn, String> {
    let doc = match doc {
        Ok(doc) => doc,
        Err(path) => {
            let bytes = fsread::read_limited(&path, fsread::MAX_PDF_BYTES).map_err(|e| e.to_string())?;
            Arc::new(Pdf::new(bytes).map_err(|e| match e {
                LoadPdfError::Decryption(_) => "it is locked with a password".to_string(),
                LoadPdfError::Invalid => "it is not a PDF that can be read".to_string(),
            })?)
        }
    };
    // A file that is broken in some way nobody thought of is not shown,
    // and that is all.
    let pixmap = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let pages = doc.pages();
        let page = pages.get(page).ok_or("it has no pages")?;
        let (w, h) = page.render_dimensions();
        if !(w >= 1.0 && h >= 1.0 && w.is_finite() && h.is_finite()) {
            return Err("its page has no size");
        }
        let scale = ((fit / Vec2::new(w, h)).min_element() * SHARPNESS).min(MAX_TEXTURE / w.max(h));
        // No less than a pixel either way.
        let scale = scale.max(1.0 / w.min(h));
        let settings = PixmapSettings { x_scale: scale, y_scale: scale, bg_color: WHITE };
        Ok(hayro::render(page, &RenderCache::new(), &InterpreterSettings::default(), &RenderSettings::default(), &settings))
    }))
    .map_err(|_| "it could not be drawn".to_string())??;
    let (width, height) = (pixmap.width() as u32, pixmap.height() as u32);
    if width == 0 || height == 0 {
        return Err("its page has no size".into());
    }
    // On white, so nothing shows through: the colours are as they are.
    let image = Image::new(
        Extent3d { width, height, depth_or_array_layers: 1 },
        TextureDimension::D2,
        pixmap.data_as_u8_slice().to_vec(),
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    Ok(Drawn { doc, image })
}

/// The size on screen of a page of `pixels`, in a box of `fit`.
fn display(pixels: Vec2, fit: Vec2) -> Vec2 {
    (pixels * (fit / pixels).min_element()).round().max(Vec2::ONE)
}

fn show(
    mut view: ResMut<PdfPreview>,
    mut preview: ResMut<Preview>,
    mut shown: ResMut<ImagePreview>,
    mut images: ResMut<Assets<Image>>,
    keys: Res<ButtonInput<KeyCode>>,
    window: Option<Single<&Window, With<PrimaryWindow>>>,
) {
    let view = view.bypass_change_detection();
    // Preview closed or switched to another file: take the page down.
    let showing = preview.0.as_ref().map(|(p, _)| p);
    if view.path.is_some() && view.path.as_ref() != showing {
        if let Some((handle, _)) = &view.image
            && shown.shown.as_ref().is_some_and(|(h, _)| h == handle)
        {
            shown.shown = None;
        }
        *view = default();
    }
    let Some(path) = view.path.clone() else {
        return;
    };

    // Turning the pages.
    if view.pages > 0 {
        let before = view.page;
        if keys.any_just_pressed([KeyCode::BracketRight, KeyCode::PageDown]) {
            view.page = (view.page + 1).min(view.pages - 1);
        }
        if keys.any_just_pressed([KeyCode::BracketLeft, KeyCode::PageUp]) {
            view.page = view.page.saturating_sub(1);
        }
        view.wanted |= view.page != before;
    }

    // The room there is for the page.
    let height = window.map_or(MAX_DISPLAY.y / PANEL_FRACTION, |w| w.height());
    let fit = Vec2::new(MAX_DISPLAY.x, (height * PANEL_FRACTION - PANEL_REST).max(MIN_HEIGHT));

    if view.wanted {
        view.wanted = false;
        let doc = view.doc.clone().ok_or(path);
        let page = view.page;
        // Dropping a previous task cancels it.
        view.task = Some(AsyncComputeTaskPool::get().spawn(async move { draw(doc, page, fit) }));
    }
    if let Some(result) = view.task.as_mut().and_then(|task| block_on(poll_once(task))) {
        view.task = None;
        match result {
            Ok(drawn) => {
                view.pages = drawn.doc.pages().len();
                view.doc = Some(drawn.doc);
                let pixels = Vec2::new(drawn.image.width() as f32, drawn.image.height() as f32);
                view.image = Some((images.add(drawn.image), pixels));
            }
            Err(e) => view.failed = Some(format!("<cannot show PDF: {e}>")),
        }
    }

    // The page as large as there is room for, whatever the window is now.
    if let Some((handle, pixels)) = &view.image {
        let now = (handle.clone(), display(*pixels, fit));
        if shown.shown.as_ref() != Some(&now) {
            shown.shown = Some(now);
            shown.reel = None;
        }
    }

    let size = fsread::human_size(view.bytes);
    let text = match (&view.failed, view.pages) {
        (Some(why), _) => why.clone(),
        (None, 0) => "loading PDF...".into(),
        (None, 1) => format!("1 page - {size}"),
        (None, pages) => format!("page {} of {pages} - [ / ] turn the page - {size}", view.page + 1),
    };
    if view.text != text
        && let Some((_, body)) = preview.0.as_mut()
    {
        *body = text.clone();
        view.text = text;
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A PDF of `pages` pages of 300 by 400 points, each with a black
    /// square in its bottom left corner: as small as a PDF can be.
    pub fn sample(pages: usize) -> Vec<u8> {
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            format!(
                "<< /Type /Pages /Count {pages} /Kids [{}] >>",
                (0..pages).map(|i| format!("{} 0 R", 4 + i)).collect::<Vec<_>>().join(" ")
            ),
            "<< /Length 20 >>\nstream\n0 0 100 100 re f    \nendstream".to_string(),
        ];
        for _ in 0..pages {
            objects.push("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 400] /Contents 3 0 R >>".into());
        }
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, object) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend(format!("{} 0 obj\n{object}\nendobj\n", i + 1).bytes());
        }
        let xref = out.len();
        out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        for offset in offsets {
            out.extend(format!("{offset:010} 00000 n \n").bytes());
        }
        out.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).bytes());
        out
    }

    /// Pages are drawn to fit the room there is, sharply, on white; of a
    /// file read once, any page.
    #[test]
    fn draws_pages() {
        let dir = std::env::temp_dir().join(format!("fv3d-pdf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("three.pdf");
        std::fs::write(&file, sample(3)).unwrap();
        let fit = Vec2::new(600.0, 480.0);
        let first = draw(Err(file), 0, fit).unwrap_or_else(|e| panic!("{e}"));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(first.doc.pages().len(), 3);
        // 300 by 400 points in 600 by 480: 360 by 480, twice over.
        assert_eq!((first.image.width(), first.image.height()), (720, 960));
        let data = first.image.data.as_ref().unwrap();
        let pixel = |x: usize, y: usize| &data[(y * 720 + x) * 4..][..4];
        assert_eq!(pixel(700, 20), [255, 255, 255, 255]);
        assert_eq!(pixel(100, 900), [0, 0, 0, 255]);
        assert_eq!(display(Vec2::new(720.0, 960.0), fit), Vec2::new(360.0, 480.0));

        let last = draw(Ok(first.doc.clone()), 2, fit).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(last.image.width(), 720);
        assert!(draw(Ok(first.doc), 3, fit).is_err());
    }

    #[test]
    fn non_pdfs_are_rejected() {
        assert!(draw(Err(PathBuf::from("Cargo.toml")), 0, Vec2::splat(400.0)).is_err());
    }
}
