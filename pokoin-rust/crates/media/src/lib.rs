//! Bounded image transforms for the upload routes (profile avatars, forum media).
//!
//! Every transform reads the image header first and rejects oversized
//! dimensions before a single pixel is decoded, decodes under `image::Limits`,
//! and runs decode + resize + encode on tokio's blocking pool behind a small
//! global semaphore. Uploads therefore never occupy the request workers (the Pi
//! runs only three) and at most a couple of transforms hold memory at once.

use std::io::Cursor;
use std::sync::OnceLock;
use std::time::Duration;

use image::{DynamicImage, ExtendedColorType, ImageEncoder, ImageReader, Limits};
use tokio::sync::Semaphore;

/// Size policy for one upload kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    pub max_width: u32,
    pub max_height: u32,
    /// Decoder allocation ceiling (`image::Limits::max_alloc`).
    pub max_alloc: u64,
}

/// Profile pictures: 4096x4096 source at most, 64 MiB decoder budget.
pub const AVATAR: Policy = Policy {
    max_width: 4096,
    max_height: 4096,
    max_alloc: 64 * 1024 * 1024,
};

/// Forum media: 8000x8000 source at most, 128 MiB decoder budget.
pub const FORUM: Policy = Policy {
    max_width: 8000,
    max_height: 8000,
    max_alloc: 128 * 1024 * 1024,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// Centre-crop cover to exactly `width x height`.
    Cover { width: u32, height: u32 },
    /// Fit inside `max x max` without enlargement.
    Inside { max: u32 },
}

/// A lossless WebP and its pixel size.
#[derive(Clone, Debug)]
pub struct Encoded {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransformError {
    /// Header dimensions, or the decoder allocation, are over the policy.
    TooLarge { width: u32, height: u32 },
    /// Not a decodable JPEG/PNG/WebP/GIF.
    Unsupported,
    /// Every transform slot stayed busy for the whole queue timeout.
    Busy,
    /// Encoding, or the blocking task itself, failed.
    Failed(String),
}

impl TransformError {
    /// The HTTP status a route answers with.
    pub fn status(&self) -> u16 {
        match self {
            TransformError::TooLarge { .. } => 413,
            TransformError::Unsupported => 400,
            TransformError::Busy => 503,
            TransformError::Failed(_) => 500,
        }
    }
}

const DEFAULT_SLOTS: usize = 2;
const QUEUE_TIMEOUT: Duration = Duration::from_secs(20);

/// Global transform slots (`POKOIN_IMAGE_TRANSFORM_SLOTS`, 1-8, default 2).
fn slots() -> &'static Semaphore {
    static SLOTS: OnceLock<Semaphore> = OnceLock::new();
    SLOTS.get_or_init(|| {
        let permits = std::env::var("POKOIN_IMAGE_TRANSFORM_SLOTS")
            .ok()
            .and_then(|value| value.trim().parse::<usize>().ok())
            .filter(|value| (1..=8).contains(value))
            .unwrap_or(DEFAULT_SLOTS);
        Semaphore::new(permits)
    })
}

fn reader(source: &[u8]) -> Result<ImageReader<Cursor<&[u8]>>, TransformError> {
    let reader = ImageReader::new(Cursor::new(source))
        .with_guessed_format()
        .map_err(|_| TransformError::Unsupported)?;
    if reader.format().is_none() {
        return Err(TransformError::Unsupported);
    }
    Ok(reader)
}

/// Header-only dimensions. Over-policy images are rejected here, before any
/// pixel buffer is allocated.
pub fn probe(source: &[u8], policy: Policy) -> Result<(u32, u32), TransformError> {
    let (width, height) = reader(source)?
        .into_dimensions()
        .map_err(|_| TransformError::Unsupported)?;
    if width == 0 || height == 0 {
        return Err(TransformError::Unsupported);
    }
    if width > policy.max_width || height > policy.max_height {
        return Err(TransformError::TooLarge { width, height });
    }
    Ok((width, height))
}

/// Probe, limited decode, resize, lossless WebP — on the calling thread.
/// Async handlers use [`transform`], which runs this on the blocking pool.
pub fn transform_blocking(source: &[u8], policy: Policy, fit: Fit) -> Result<Encoded, TransformError> {
    let (width, height) = probe(source, policy)?;
    let mut reader = reader(source)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(policy.max_width);
    limits.max_image_height = Some(policy.max_height);
    limits.max_alloc = Some(policy.max_alloc);
    reader.limits(limits);
    let decoded = reader.decode().map_err(|error| match error {
        image::ImageError::Limits(_) => TransformError::TooLarge { width, height },
        _ => TransformError::Unsupported,
    })?;
    encode_webp(&resize(decoded, fit))
}

/// [`transform_blocking`] on tokio's blocking pool behind the global slots.
/// The header probe runs first on the caller, so an oversized image is
/// rejected without queueing. The slot is held by the blocking task itself: a
/// client that disconnects mid-transform does not free it early.
pub async fn transform(source: Vec<u8>, policy: Policy, fit: Fit) -> Result<Encoded, TransformError> {
    probe(&source, policy)?;
    let permit = tokio::time::timeout(QUEUE_TIMEOUT, slots().acquire())
        .await
        .map_err(|_| TransformError::Busy)?
        .map_err(|_| TransformError::Busy)?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        transform_blocking(&source, policy, fit)
    })
    .await
    .map_err(|error| TransformError::Failed(error.to_string()))?
}

fn resize(image: DynamicImage, fit: Fit) -> DynamicImage {
    use image::imageops::FilterType::Lanczos3;
    let (width, height) = (image.width() as f64, image.height() as f64);
    match fit {
        Fit::Cover { width: target_w, height: target_h } => {
            let scale = f64::max(target_w as f64 / width, target_h as f64 / height);
            prescale(image, scale).resize_to_fill(target_w, target_h, Lanczos3)
        }
        Fit::Inside { max } => {
            if image.width() <= max && image.height() <= max {
                return image;
            }
            let scale = f64::min(max as f64 / width, max as f64 / height);
            prescale(image, scale).resize(max, max, Lanczos3)
        }
    }
}

/// Big downscales first area-reduce to twice the target (`thumbnail_exact`,
/// integer sampling into an output-sized buffer), so Lanczos3 filters a small
/// image instead of allocating float rows for a 40 MP source.
fn prescale(image: DynamicImage, scale: f64) -> DynamicImage {
    if scale >= 0.5 {
        return image;
    }
    let width = ((image.width() as f64 * scale * 2.0).ceil() as u32).max(1);
    let height = ((image.height() as f64 * scale * 2.0).ceil() as u32).max(1);
    image.thumbnail_exact(width, height)
}

fn encode_webp(image: &DynamicImage) -> Result<Encoded, TransformError> {
    let (width, height) = (image.width(), image.height());
    let mut bytes = Vec::new();
    let encoder = image::codecs::webp::WebPEncoder::new_lossless(&mut bytes);
    let written = if image.color().has_alpha() {
        encoder.write_image(image.to_rgba8().as_raw(), width, height, ExtendedColorType::Rgba8)
    } else {
        encoder.write_image(image.to_rgb8().as_raw(), width, height, ExtendedColorType::Rgb8)
    };
    written.map_err(|error| TransformError::Failed(error.to_string()))?;
    Ok(Encoded { bytes, width, height })
}
