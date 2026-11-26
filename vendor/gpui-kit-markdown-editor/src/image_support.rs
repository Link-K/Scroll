use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use gpui::{
    App, ImageCache, ImageCacheError, ImgResourceLoader, Pixels, RenderImage, Resource,
    SharedString, SharedUri, Window, px,
};
use image::{DynamicImage, Frame, ImageDecoder as _, ImageFormat, ImageReader};

const MAX_TEXTURE_EDGE: u32 = 2048;
const MAX_TEXTURE_PIXELS: u64 = 4_000_000;
const IMAGE_CACHE_BUDGET: usize = 128 * 1024 * 1024;
const NOTIFY_COALESCE: Duration = Duration::from_millis(16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ImageDimensions {
    pub(crate) width: u32,
    pub(crate) height: u32,
}

#[derive(Clone)]
pub(crate) struct ImageStore {
    inner: Arc<Mutex<ImageStoreInner>>,
}

impl Default for ImageStore {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(ImageStoreInner::default())),
        }
    }
}

#[derive(Default)]
struct ImageStoreInner {
    dimensions: HashMap<PathBuf, ImageDimensions>,
    failed_dimensions: HashSet<PathBuf>,
    textures: HashMap<TextureKey, TextureEntry>,
    lru: VecDeque<TextureKey>,
    used_bytes: usize,
    generation: u64,
    probe_started: bool,
    probing: bool,
    max_logical_width: f32,
    notify_scheduled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct TextureKey {
    path: PathBuf,
    target_width: u32,
}

enum TextureEntry {
    Loading,
    Ready {
        image: Arc<RenderImage>,
        bytes: usize,
    },
    Failed(SharedString),
}

enum TextureLookup {
    Ready(Arc<RenderImage>),
    Failed(SharedString),
    Loading,
    Missing,
}

impl ImageStore {
    pub(crate) fn set_max_logical_width(&self, width: Pixels) {
        self.inner
            .lock()
            .expect("image store mutex poisoned")
            .max_logical_width = f32::from(width);
    }

    pub(crate) fn generation(&self) -> u64 {
        self.inner
            .lock()
            .expect("image store mutex poisoned")
            .generation
    }

    pub(crate) fn dimensions(&self, path: &Path) -> Option<ImageDimensions> {
        self.inner
            .lock()
            .expect("image store mutex poisoned")
            .dimensions
            .get(path)
            .copied()
    }

    pub(crate) fn has_dimensions_or_failure(&self, path: &Path) -> bool {
        let inner = self.inner.lock().expect("image store mutex poisoned");
        inner.dimensions.contains_key(path) || inner.failed_dimensions.contains(path)
    }

    pub(crate) fn begin_probe(&self) -> bool {
        let mut inner = self.inner.lock().expect("image store mutex poisoned");
        if inner.probe_started || inner.probing {
            return false;
        }
        inner.probe_started = true;
        inner.probing = true;
        true
    }

    pub(crate) fn finish_probe(&self, results: Vec<(PathBuf, Option<ImageDimensions>)>) -> bool {
        let mut inner = self.inner.lock().expect("image store mutex poisoned");
        inner.probing = false;
        let mut changed = false;
        for (path, dimensions) in results {
            match dimensions {
                Some(dimensions) => {
                    if inner.dimensions.insert(path, dimensions) != Some(dimensions) {
                        changed = true;
                    }
                }
                None => {
                    if inner.failed_dimensions.insert(path) {
                        changed = true;
                    }
                }
            }
        }
        if changed {
            inner.generation = inner.generation.wrapping_add(1);
        }
        changed
    }

    pub(crate) fn reset_probe(&self) {
        let mut inner = self.inner.lock().expect("image store mutex poisoned");
        inner.probe_started = false;
        inner.probing = false;
    }

    fn target_width(&self, scale_factor: f32) -> u32 {
        let inner = self.inner.lock().expect("image store mutex poisoned");
        ((inner.max_logical_width.max(1.) * scale_factor).ceil() as u32).clamp(64, MAX_TEXTURE_EDGE)
    }

    fn lookup_texture(&self, key: &TextureKey) -> TextureLookup {
        let mut inner = self.inner.lock().expect("image store mutex poisoned");
        let lookup = match inner.textures.get(key) {
            Some(TextureEntry::Ready { image, .. }) => TextureLookup::Ready(image.clone()),
            Some(TextureEntry::Failed(message)) => TextureLookup::Failed(message.clone()),
            Some(TextureEntry::Loading) => TextureLookup::Loading,
            None => TextureLookup::Missing,
        };
        if matches!(lookup, TextureLookup::Ready(_)) {
            inner.lru.retain(|entry| entry != key);
            inner.lru.push_back(key.clone());
        }
        lookup
    }

    fn begin_texture(&self, key: TextureKey) {
        self.inner
            .lock()
            .expect("image store mutex poisoned")
            .textures
            .insert(key, TextureEntry::Loading);
    }

    fn finish_texture(
        &self,
        key: TextureKey,
        result: Result<DecodedImage, ImageCacheError>,
    ) -> Vec<Arc<RenderImage>> {
        let mut inner = self.inner.lock().expect("image store mutex poisoned");
        match result {
            Ok(decoded) => {
                inner
                    .dimensions
                    .insert(key.path.clone(), decoded.dimensions);
                inner.generation = inner.generation.wrapping_add(1);
                let (width, height) = decoded.image.dimensions();
                let bytes = width as usize * height as usize * 4;
                let image = Arc::new(RenderImage::new(vec![Frame::new(decoded.image)]));
                inner.textures.insert(
                    key.clone(),
                    TextureEntry::Ready {
                        image: image.clone(),
                        bytes,
                    },
                );
                inner.used_bytes += bytes;
                inner.lru.retain(|entry| entry != &key);
                inner.lru.push_back(key);
            }
            Err(error) => {
                inner.textures.insert(
                    key,
                    TextureEntry::Failed(SharedString::from(error.to_string())),
                );
            }
        }

        let mut evicted = Vec::new();
        while inner.used_bytes > IMAGE_CACHE_BUDGET && inner.lru.len() > 1 {
            let Some(oldest) = inner.lru.pop_front() else {
                break;
            };
            if let Some(TextureEntry::Ready { image, bytes }) = inner.textures.remove(&oldest) {
                inner.used_bytes = inner.used_bytes.saturating_sub(bytes);
                evicted.push(image);
            }
        }
        evicted
    }

    fn begin_notify(&self) -> bool {
        let mut inner = self.inner.lock().expect("image store mutex poisoned");
        if inner.notify_scheduled {
            return false;
        }
        inner.notify_scheduled = true;
        true
    }

    fn finish_notify(&self) {
        self.inner
            .lock()
            .expect("image store mutex poisoned")
            .notify_scheduled = false;
    }
}

pub(crate) struct EditorImageCache {
    store: ImageStore,
}

impl EditorImageCache {
    pub(crate) fn new(store: ImageStore) -> Self {
        Self { store }
    }
}

impl ImageCache for EditorImageCache {
    fn load(
        &mut self,
        resource: &Resource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        let Resource::Path(path) = resource else {
            return window.use_asset::<ImgResourceLoader>(resource, cx);
        };
        let Some(_format) = supported_format(path) else {
            return window.use_asset::<ImgResourceLoader>(resource, cx);
        };

        let key = TextureKey {
            path: path.as_ref().to_path_buf(),
            target_width: self.store.target_width(window.scale_factor()),
        };
        match self.store.lookup_texture(&key) {
            TextureLookup::Ready(image) => return Some(Ok(image)),
            TextureLookup::Failed(message) => {
                return Some(Err(ImageCacheError::Asset(message)));
            }
            TextureLookup::Loading => return None,
            TextureLookup::Missing => {}
        }

        self.store.begin_texture(key.clone());
        let path = key.path.clone();
        let target_width = key.target_width;
        let store = self.store.clone();
        let view = window.current_view();
        let decode = cx
            .background_executor()
            .spawn(async move { decode_resized(&path, target_width) });
        window
            .spawn(cx, async move |cx| {
                let result = decode.await;
                let evicted = store.finish_texture(key, result);
                if !evicted.is_empty() {
                    let images = evicted.clone();
                    cx.update(|window, cx| {
                        for image in images {
                            cx.drop_image(image, Some(window));
                        }
                    })
                    .ok();
                }
                if store.begin_notify() {
                    cx.background_executor().timer(NOTIFY_COALESCE).await;
                    store.finish_notify();
                    cx.update(|_, cx| cx.notify(view)).ok();
                }
            })
            .detach();
        None
    }
}

struct DecodedImage {
    image: image::RgbaImage,
    dimensions: ImageDimensions,
}

fn decode_resized(path: &Path, target_width: u32) -> Result<DecodedImage, ImageCacheError> {
    let reader = ImageReader::open(path)?.with_guessed_format()?;
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    let (width, height) = (image.width(), image.height());
    let dimensions = ImageDimensions { width, height };
    if width == 0 || height == 0 {
        return Err(ImageCacheError::Asset("image has no pixels".into()));
    }

    let edge_scale =
        (MAX_TEXTURE_EDGE as f64 / width as f64).min(MAX_TEXTURE_EDGE as f64 / height as f64);
    let pixel_scale = (MAX_TEXTURE_PIXELS as f64 / (width as f64 * height as f64)).sqrt();
    let display_scale = target_width as f64 / width as f64;
    let scale = display_scale.min(edge_scale).min(pixel_scale).min(1.0);
    let mut rgba = if scale < 0.999 {
        let width = ((width as f64 * scale).round() as u32).max(1);
        let height = ((height as f64 * scale).round() as u32).max(1);
        image
            .resize_exact(width, height, image::imageops::FilterType::Triangle)
            .into_rgba8()
    } else {
        image.into_rgba8()
    };
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Ok(DecodedImage {
        image: rgba,
        dimensions,
    })
}

pub(crate) fn probe_dimensions(path: &Path) -> Option<ImageDimensions> {
    supported_format(path)?;
    let reader = ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut decoder = reader.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    let orientation = decoder.orientation().ok()?;
    if orientation_flips_axes(orientation) {
        Some(ImageDimensions {
            width: height,
            height: width,
        })
    } else {
        Some(ImageDimensions { width, height })
    }
}

fn orientation_flips_axes(orientation: image::metadata::Orientation) -> bool {
    matches!(
        orientation,
        image::metadata::Orientation::Rotate90
            | image::metadata::Orientation::Rotate90FlipH
            | image::metadata::Orientation::Rotate270
            | image::metadata::Orientation::Rotate270FlipH
    )
}

pub(crate) fn supported_format(path: &Path) -> Option<ImageFormat> {
    let format = ImageFormat::from_path(path).ok()?;
    matches!(
        format,
        ImageFormat::Png
            | ImageFormat::Jpeg
            | ImageFormat::Bmp
            | ImageFormat::Tiff
            | ImageFormat::Ico
    )
    .then_some(format)
}

pub(crate) fn resolve_local_path(uri: &SharedUri, base_dir: &Path) -> Option<PathBuf> {
    let raw = uri.as_ref();
    if raw.starts_with("http://")
        || raw.starts_with("https://")
        || raw.starts_with("data:")
        || raw.starts_with("file://")
    {
        return None;
    }
    let path = Path::new(raw);
    Some(if path.is_absolute() {
        path.to_path_buf()
    } else {
        base_dir.join(path)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::px;
    use image::{Rgba, RgbaImage};

    fn write_png(path: &Path, width: u32, height: u32) {
        RgbaImage::from_pixel(width, height, Rgba([255, 0, 0, 255]))
            .save(path)
            .unwrap();
    }

    #[test]
    fn probes_and_downscales_local_raster_images() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("large.png");
        write_png(&path, 4000, 2000);

        assert_eq!(
            probe_dimensions(&path),
            Some(ImageDimensions {
                width: 4000,
                height: 2000
            })
        );
        let decoded = decode_resized(&path, 1000).unwrap();
        assert_eq!(
            decoded.dimensions,
            ImageDimensions {
                width: 4000,
                height: 2000
            }
        );
        assert_eq!(decoded.image.dimensions(), (1000, 500));
        // GPUI textures are BGRA; the red source becomes blue in the first
        // channel after conversion.
        assert_eq!(&decoded.image.as_raw()[..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn image_layout_reserves_probed_size_before_decode() {
        let directory = tempfile::tempdir().unwrap();
        let store = ImageStore::default();
        assert!(store.finish_probe(vec![(
            directory.path().join("large.png"),
            Some(ImageDimensions {
                width: 4000,
                height: 2000
            }),
        )]));
        let layout = ImageLayout {
            store,
            base_dir: Some(directory.path().to_path_buf()),
            max_width: px(300.),
        };
        let mut source = gpui_kit::base::text::editor_host::ImageNode::default();
        source.url = "large.png".into();
        let image = layout.sized_image(&source);
        assert_eq!(image.width, Some(px(300.).into()));
        assert_eq!(image.height, Some(px(150.).into()));
    }
}

#[derive(Clone, Default)]
pub(crate) struct ImageLayout {
    pub(crate) store: ImageStore,
    pub(crate) base_dir: Option<PathBuf>,
    pub(crate) max_width: Pixels,
}

impl ImageLayout {
    pub(crate) fn sized_image(
        &self,
        image: &gpui_kit::base::text::editor_host::ImageNode,
    ) -> gpui_kit::base::text::editor_host::ImageNode {
        if image.width.is_some() || image.height.is_some() || f32::from(self.max_width) <= 0. {
            return image.clone();
        }
        let Some(base_dir) = self.base_dir.as_deref() else {
            return image.clone();
        };
        let Some(path) = resolve_local_path(&image.url, base_dir) else {
            return image.clone();
        };
        let Some(dimensions) = self.store.dimensions(&path) else {
            return image.clone();
        };
        if dimensions.width == 0 || dimensions.height == 0 {
            return image.clone();
        }

        let width = (dimensions.width as f32)
            .min(f32::from(self.max_width))
            .max(1.);
        let height = (width * dimensions.height as f32 / dimensions.width as f32).max(1.);
        let mut image = image.clone();
        image.width = Some(px(width).into());
        image.height = Some(px(height).into());
        image
    }
}
