use super::ExportError;
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{self, fontdb};
use std::sync::{Arc, OnceLock};

const PREFERRED_SANS_FAMILIES: &[&str] = &[
    "Microsoft YaHei UI",
    "Microsoft YaHei",
    "Segoe UI",
    "DengXian",
    "SimHei",
    "Noto Sans CJK SC",
    "PingFang SC",
    "DejaVu Sans",
    "Arial",
];

struct CachedFontContext {
    db: Arc<fontdb::Database>,
    default_family: String,
}

fn font_context() -> &'static CachedFontContext {
    static CTX: OnceLock<CachedFontContext> = OnceLock::new();
    CTX.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();

        let default_family = pick_preferred_sans_family(&db);
        db.set_sans_serif_family(default_family.clone());

        CachedFontContext {
            db: Arc::new(db),
            default_family,
        }
    })
}

fn pick_preferred_sans_family(db: &fontdb::Database) -> String {
    for candidate in PREFERRED_SANS_FAMILIES {
        let query = fontdb::Query {
            families: &[fontdb::Family::Name(candidate)],
            ..fontdb::Query::default()
        };
        if db.query(&query).is_some() {
            return (*candidate).to_string();
        }
    }
    db.faces()
        .next()
        .and_then(|face| face.families.first().map(|(name, _)| name.clone()))
        .unwrap_or_else(|| "sans-serif".to_string())
}

/// Rasterizes an SVG string into standard PNG bytes at the given HiDPI scale (default `2.0`).
///
/// Uses a process-wide cached system font database (`OnceLock<Arc<fontdb::Database>>`) with
/// Windows CJK + Latin sans-serif fallback so Chinese and English labels render cleanly.
pub fn render_svg_to_png(svg: &str, scale: f32) -> Result<Vec<u8>, ExportError> {
    let pixmap = render_svg_to_pixmap(svg, scale)?;
    pixmap
        .encode_png()
        .map_err(|e| ExportError::Rasterization(format!("PNG encoding failed: {e}")))
}

pub(crate) fn render_svg_to_pixmap(svg: &str, scale: f32) -> Result<Pixmap, ExportError> {
    if !scale.is_finite() || !(0.25..=8.0).contains(&scale) {
        return Err(ExportError::InvalidScale(scale));
    }

    let ctx = font_context();
    let opts = usvg::Options {
        fontdb: Arc::clone(&ctx.db),
        font_family: ctx.default_family.clone(),
        languages: vec!["zh-CN".to_string(), "en".to_string()],
        ..usvg::Options::default()
    };

    let tree =
        usvg::Tree::from_str(svg, &opts).map_err(|e| ExportError::SvgParse(e.to_string()))?;
    let size = tree.size();
    let width_f = (size.width() * scale).ceil();
    let height_f = (size.height() * scale).ceil();
    if !width_f.is_finite()
        || !height_f.is_finite()
        || width_f < 1.0
        || height_f < 1.0
        || width_f > 16_384.0
        || height_f > 16_384.0
    {
        return Err(ExportError::Rasterization(format!(
            "invalid raster dimensions {width_f}x{height_f}"
        )));
    }

    let width = width_f as u32;
    let height = height_f as u32;
    let mut pixmap = Pixmap::new(width, height).ok_or_else(|| {
        ExportError::Rasterization(format!("failed to allocate {width}x{height} pixmap"))
    })?;

    resvg::render(
        &tree,
        Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );

    Ok(pixmap)
}

/// Extracts `(width, height)` from a PNG byte buffer's IHDR header, returning `None` if invalid.
pub fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || &bytes[0..8] != PNG_MAGIC || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    Some((width, height))
}
