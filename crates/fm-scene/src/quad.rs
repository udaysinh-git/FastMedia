use fm_core::{Orientation, Size, TextureAlpha};
use fm_gpu::{Rect, UniformWords};

use crate::{SourceEncoding, SurfaceFrame};

/// One draw of a picture, for the canvas, a flight, a compare pane or an album cover.
/// Plain data: the interface builds it anew for each frame.
#[derive(Clone)]
pub struct MediaQuad {
    pub frame: SurfaceFrame,
    /// Cross fade target and amount from 0 to 1. Both pictures fill `dst`.
    pub next: Option<(SurfaceFrame, f32)>,
    /// Physical pixels of the window, may be fractional.
    pub dst: Rect,
    /// Part of the upright picture to show, 0 to 1.
    pub src: Rect,
    /// Turns the stored picture upright.
    pub orient: Orientation,
    /// The same for `next`. Thumbnails are stored upright, the picture of the file may not be.
    pub next_orient: Orientation,
    pub clip: RoundedClip,
    /// 0 to 1.
    pub opacity: f32,
    pub adjust: AdjustId,
    pub filter: Filter,
}

impl MediaQuad {
    /// The whole picture in `dst`, without a crop, fade or rounded corner.
    pub fn new(frame: SurfaceFrame, dst: Rect) -> Self {
        Self {
            frame,
            next: None,
            dst,
            src: Rect::UNIT,
            orient: Orientation::Normal,
            next_orient: Orientation::Normal,
            clip: RoundedClip {
                rect: dst,
                radius: 0.0,
            },
            opacity: 1.0,
            adjust: AdjustId::NEUTRAL,
            filter: Filter::Smooth,
        }
    }
}

/// Physical pixels of the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoundedClip {
    pub rect: Rect,
    pub radius: f32,
}

/// Names a block of exposure and similar values, 02 section 5.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub struct AdjustId(pub u32);

impl AdjustId {
    /// Changes nothing.
    pub const NEUTRAL: Self = Self(0);
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Filter {
    /// One texel per physical pixel, for a texture of the exact size.
    Exact,
    /// Mips below 100%, Catmull-Rom above. Right for everything that moves.
    #[default]
    Smooth,
    /// Square pixels with one physical pixel of blending at their edges.
    Nearest,
    /// The Lanczos version for a picture at rest below 100%.
    Rest,
}

/// Size of `MediaDraw` in `media.wgsl`.
pub(crate) const MEDIA_BYTES: usize = 272;

type Words = UniformWords<{ MEDIA_BYTES / 4 }>;

/// The uniform of one draw into a target of this size, or `None` when no pixel is touched.
/// `next` replaces [`MediaQuad::next`], since the caller may have to leave it out.
pub(crate) fn media_words(
    quad: &MediaQuad,
    next: Option<(&SurfaceFrame, f32)>,
    target: [u32; 2],
) -> Option<[u32; MEDIA_BYTES / 4]> {
    let [dst, clip] = [quad.dst, quad.clip.rect].map(edges);
    let [width, height] = target.map(|side| side as f32);
    let left = dst[0].max(clip[0]).max(0.0).floor();
    let top = dst[1].max(clip[1]).max(0.0).floor();
    let right = dst[2].min(clip[2]).min(width).ceil();
    let bottom = dst[3].min(clip[3]).min(height).ceil();
    // Not a number is no area either.
    if !(right > left && bottom > top && quad.opacity > 0.0) {
        return None;
    }
    let src = quad.src;
    let axes = |orient: Orientation| {
        let origin = orient.to_stored([src.x, src.y]);
        let along = |x, y| {
            let [x, y] = orient.to_stored([x, y]);
            [x - origin[0], y - origin[1]]
        };
        let right = along(src.x + src.width, src.y);
        let down = along(src.x, src.y + src.height);
        [origin, right, down].concat()
    };
    let (amount, next, next_orient) = match next {
        Some((frame, amount)) => (amount.clamp(0.0, 1.0), frame, quad.next_orient),
        None => (0.0, &quad.frame, quad.orient),
    };
    let radius = quad.clip.radius;
    let radius = radius.min(quad.clip.rect.width.min(quad.clip.rect.height) / 2.0);
    let words = picture_words(Words::new(), quad, &quad.frame, quad.orient);
    let words = picture_words(words, quad, next, next_orient)
        .floats(&dst)
        .floats(&clip)
        .floats(&[
            left / width * 2.0 - 1.0,
            1.0 - top / height * 2.0,
            (right - left) / width * 2.0,
            (top - bottom) / height * 2.0,
        ])
        .floats(&axes(quad.orient))
        .floats(&axes(next_orient))
        .floats(&[radius, quad.opacity.min(1.0), amount]);
    Some(words.finish())
}

/// `Picture` in `media.wgsl`.
fn picture_words(
    words: Words,
    quad: &MediaQuad,
    frame: &SurfaceFrame,
    orient: Orientation,
) -> Words {
    let [across, down] = texels_per_pixel(quad, frame, orient);
    let most = across.max(down);
    let (filter, lod) = match quad.filter {
        Filter::Exact => (0, 0.0),
        Filter::Nearest => (3, 0.0),
        // The canvas makes the Lanczos version and hands it over as `Exact`.
        Filter::Smooth | Filter::Rest if most > 1.0 => (1, most.log2()),
        Filter::Smooth | Filter::Rest => (2, 0.0),
    };
    let (encoding, white) = match frame.encoding {
        SourceEncoding::SrgbHardware | SourceEncoding::Linear | SourceEncoding::LinearHdr => {
            (0, 1.0)
        }
        SourceEncoding::SrgbInShader => (1, 1.0),
        SourceEncoding::Pq {
            reference_white_nits,
            ..
        } => (2, reference_white_nits),
    };
    let is_hdr = matches!(
        frame.encoding,
        SourceEncoding::LinearHdr | SourceEncoding::Pq { .. }
    );
    let zoom = if orient.swaps_axes() {
        [1.0 / down, 1.0 / across]
    } else {
        [1.0 / across, 1.0 / down]
    };
    words
        .matrix(&frame.to_working)
        .floats(&zoom)
        .floats(&[lod, white])
        .int(encoding)
        .int(filter)
        .int((frame.alpha == TextureAlpha::Premultiplied).into())
        .int(is_hdr.into())
}

/// Along the width and the height of the upright picture.
fn texels_per_pixel(quad: &MediaQuad, frame: &SurfaceFrame, orient: Orientation) -> [f32; 2] {
    let shown = orient.apply(Size::new(frame.size[0], frame.size[1]));
    [
        shown.width as f32 * quad.src.width / quad.dst.width,
        shown.height as f32 * quad.src.height / quad.dst.height,
    ]
    .map(|ratio| ratio.max(f32::MIN_POSITIVE))
}

fn edges(rect: Rect) -> [f32; 4] {
    [rect.x, rect.y, rect.x + rect.width, rect.y + rect.height]
}

#[cfg(test)]
mod tests {
    use fm_gpu::ShaderLibrary;
    use fm_gpu::wgpu::naga;

    use super::*;

    /// The writers count words by hand, so the shader is asked where its members are.
    #[test]
    fn uniforms_have_the_size_of_the_shader() {
        let mut library = ShaderLibrary::new();
        crate::add_shaders(&mut library);
        let sizes = [
            ("media", "MediaDraw", MEDIA_BYTES),
            ("media", "Picture", 80),
            ("layer", "LayerDraw", crate::compositor::LAYER_BYTES),
        ];
        for (shader, name, bytes) in sizes {
            let module = naga::front::wgsl::parse_str(&library.assemble(shader).unwrap()).unwrap();
            let mut types = module.types.iter();
            let (_, found) = types
                .find(|(_, t)| t.name.as_deref() == Some(name))
                .unwrap();
            let naga::TypeInner::Struct { span, .. } = found.inner else {
                panic!("{name} is no struct")
            };
            assert_eq!(span as usize, bytes, "{name}");
        }
    }
}
