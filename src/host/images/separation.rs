//! The colours of a Separation image: what its tint transform makes of each
//! sample.
//!
//! This file is fork-only code (NOT upstream).
//!
//! The extractor keeps a Separation image's samples as a gray ramp, the
//! shape the plate renderer reads ink coverage from. A page, and a file an
//! image is extracted to, show the colour the tint transform gives each
//! sample instead, so the row readers map the ramp through the table built
//! here.

use std::collections::HashMap;

use image::DynamicImage;

use crate::document::PdfDocument;
use crate::extractors::images::resolve_image_color_space;
use crate::object::Object;
use crate::rendering::resolution::color::{cmyk_to_rgb_via_intent, ColorResolver};
use crate::rendering::resolution::{LogicalColor, ResolutionContext, ResolvedColor};

/// The sRGB colour of each of the 256 8-bit samples of a Separation image,
/// or `None` for any other colour space, a space whose tint cannot be
/// evaluated, and the reserved `/None` colorant, which paints nothing.
pub(crate) fn tint_table(
    doc: &PdfDocument,
    dict: &HashMap<String, Object>,
    color_spaces: &HashMap<String, Object>,
) -> Option<Vec<[u8; 3]>> {
    let space = resolve_image_color_space(Some(doc), dict, Some(color_spaces)).ok()?;
    let parts = space.as_array()?;
    if parts.first()?.as_name() != Some("Separation") {
        return None;
    }
    let ctx = ResolutionContext::new(doc, color_spaces);
    let resolver = ColorResolver::new();
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let mut table = Vec::with_capacity(256);
    for sample in 0..=255u32 {
        let color = LogicalColor::Spaced {
            space: &space,
            components: smallvec::smallvec![sample as f32 / 255.0],
        };
        table.push(match resolver.resolve(&color, &ctx, 1.0).ok()? {
            ResolvedColor::Rgba { r, g, b, a } if a > 0.0 => [byte(r), byte(g), byte(b)],
            ResolvedColor::IccCmyk { r, g, b, .. } => [byte(r), byte(g), byte(b)],
            ResolvedColor::Cmyk { c, m, y, k, .. } => {
                let (r, g, b) = cmyk_to_rgb_via_intent(c, m, y, k, &ctx);
                [byte(r), byte(g), byte(b)]
            },
            _ => return None,
        });
    }
    Some(table)
}

/// `raster`, the gray ramp of a Separation image (one gray byte a pixel, or
/// the same byte three times as the extractor stores it), in the colours of
/// `table`; any other raster is returned as it is.
pub(crate) fn tinted(raster: DynamicImage, table: &[[u8; 3]]) -> DynamicImage {
    let (width, height) = (raster.width(), raster.height());
    let samples: Vec<u8> = match &raster {
        DynamicImage::ImageLuma8(gray) => gray.as_raw().clone(),
        DynamicImage::ImageRgb8(ramp) => ramp.as_raw().chunks_exact(3).map(|px| px[0]).collect(),
        _ => return raster,
    };
    let mut rgb = Vec::with_capacity(samples.len() * 3);
    for sample in samples {
        rgb.extend_from_slice(&table[usize::from(sample)]);
    }
    match image::RgbImage::from_raw(width, height, rgb) {
        Some(image) => DynamicImage::ImageRgb8(image),
        None => raster,
    }
}
