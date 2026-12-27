//! Opens a file as fast as possible: the decoder, the GPU and the window start side by side.

use std::any::Any;
use std::ffi::OsStr;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::{fs, io};

use fm_core::{
    ByteSource, Cancel, ColorInfo, DecodeCtx, DecodeError, DecodeReq, Decoded, Limits, Mark,
    MemorySource, PixelBuf, PixelFormat, Quality, Size, Timeline,
};
use fm_gpu::{
    Acquired, DeviceLost, FirstFrame, FirstPipeline, GpuContext, GpuOptions, P3_TO_REC2020,
    PictureAlpha, PictureData, PictureDraw, PictureError, PictureFormat, PictureTexture, Rect,
    SDR_FORMAT, SRGB_TO_REC2020, Sampling, ShaderLibrary, SkipReason, SurfaceOptions,
    WindowSurface, wgpu,
};
use winit::event_loop::OwnedDisplayHandle;
use winit::window::Window;

use crate::event_loop::{SIZE, Shell, ShellError, Waker};
use crate::present::{Frame, PresentError, Presented, Presenter};
use crate::redraw::Dirty;

/// Shows the first file of the command line.
///
/// Create it before the [`Shell`], since [`Startup::new`] already starts to decode.
pub struct Startup {
    mailbox: Arc<Mailbox>,
    name: String,
    /// A file that does not open ends the program instead of leaving an empty window.
    must_open: bool,
    /// Better pictures than `image` are on their way.
    decoding: bool,
    image: Option<Decoded>,
    /// `image` on the GPU.
    texture: Option<PictureTexture>,
    /// Asks the decoder for a picture that fits a larger window.
    sizes: Sender<Size>,
    asked: Size,
    window: Option<Arc<Window>>,
    screen: Option<Screen>,
    gpu_thread: Option<JoinHandle<()>>,
}

struct Gpu {
    context: GpuContext,
    pipeline: FirstPipeline,
}

struct Screen {
    surface: WindowSurface,
    gpu: Box<Gpu>,
}

enum Message {
    Picture(Decoded),
    Failed(DecodeError),
    Gpu(Result<Box<Gpu>, PresentError>),
    Lost(DeviceLost),
}

/// Messages to the event loop. They may be sent before the loop exists.
#[derive(Default)]
struct Mailbox(Mutex<Inbox>);

#[derive(Default)]
struct Inbox {
    messages: Vec<Message>,
    waker: Option<Waker>,
}

impl Mailbox {
    fn send(&self, message: Message) {
        let mut inbox = self.lock();
        inbox.messages.push(message);
        if let Some(waker) = &inbox.waker {
            waker.wake();
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inbox> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Startup {
    /// Starts to read and decode `file`.
    pub fn new(file: Option<PathBuf>, must_open: bool) -> Result<Self, ShellError> {
        let mailbox = Arc::<Mailbox>::default();
        let name = file.as_deref().and_then(Path::file_name);
        let name = name.map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        let decoding = file.is_some();
        // The window does not exist yet. A wrong guess costs a second decode.
        let expected = SIZE.to_physical(fm_platform::expected_scale());
        let expected = Size::new(expected.width, expected.height);
        let (sizes, requests) = channel();
        if let Some(file) = file {
            let mailbox = mailbox.clone();
            spawn("decode", move || {
                let send = |image| mailbox.send(Message::Picture(image));
                if let Err(error) = decode(&file, expected, &requests, send) {
                    mailbox.send(Message::Failed(error));
                }
            })?;
        }
        Ok(Self {
            mailbox,
            name,
            must_open,
            decoding,
            image: None,
            texture: None,
            sizes,
            asked: expected,
            window: None,
            screen: None,
            gpu_thread: None,
        })
    }

    /// Starts to open the GPU and connects the results to the event loop of `shell`.
    pub fn open_gpu(&mut self, shell: &Shell) -> Result<(), ShellError> {
        self.mailbox.lock().waker = Some(shell.waker());
        let mailbox = self.mailbox.clone();
        let display = shell.display();
        self.gpu_thread = Some(spawn("gpu", move || {
            // Without an answer the window would stay empty for ever.
            let opened = catch_unwind(AssertUnwindSafe(|| open_gpu(display, &mailbox)));
            let opened = opened.unwrap_or_else(|_| Err("the GPU driver crashed".into()));
            mailbox.send(Message::Gpu(opened));
        })?);
        Ok(())
    }

    fn failed(&mut self, error: impl Into<PresentError>) -> Result<(), PresentError> {
        let text = format!("{}: {}", self.name, error.into());
        self.decoding = false;
        if self.must_open {
            return Err(text.into());
        }
        eprintln!("fastmedia: {text}");
        // The frame has no text yet, so the title bar has to carry it.
        if let Some(window) = &self.window {
            window.set_title(&text);
        }
        Ok(())
    }

    fn upload(&mut self) -> Result<(), PresentError> {
        let (Some(screen), Some(image), None) = (&self.screen, &self.image, &self.texture) else {
            return Ok(());
        };
        match upload(&screen.gpu.context, &image.base) {
            Ok(texture) => self.texture = Some(texture),
            Err(error) => {
                self.image = None;
                self.failed(error)?;
            }
        }
        Ok(())
    }

    /// Asks for more pixels when the window shows the picture larger than it was decoded.
    fn ask_for_detail(&mut self, size: Size) {
        let Some(image) = &self.image else { return };
        if image.quality == Quality::Fit && size != self.asked {
            let (have, dst) = (shown_size(image), placed(image, size));
            // The fitted size is rounded, so one pixel is no loss.
            if dst.width > have.width as f32 + 1.0 || dst.height > have.height as f32 + 1.0 {
                self.asked = size;
                // The decoder has ended after a failure.
                let _ = self.sizes.send(size);
            }
        }
    }
}

impl Drop for Startup {
    /// Leaving `main` while a driver is still loading can crash the process.
    fn drop(&mut self) {
        if let Some(thread) = self.gpu_thread.take() {
            let _: Result<(), Box<dyn Any + Send>> = thread.join();
        }
    }
}

impl Presenter for Startup {
    fn attach(&mut self, window: Arc<Window>) -> Result<(), PresentError> {
        if !self.name.is_empty() {
            window.set_title(&self.name);
        }
        self.window = Some(window);
        Ok(())
    }

    fn poll(&mut self) -> Result<Dirty, PresentError> {
        let messages = std::mem::take(&mut self.mailbox.lock().messages);
        if messages.is_empty() {
            return Ok(Dirty::empty());
        }
        for message in messages {
            match message {
                Message::Picture(image) => {
                    self.decoding = image.quality < Quality::Fit;
                    self.image = Some(image);
                    self.texture = None;
                }
                Message::Failed(error) if self.decoding => self.failed(error)?,
                Message::Failed(error) => tracing::warn!(%error, "no sharper picture"),
                Message::Gpu(opened) => {
                    let window = self
                        .window
                        .clone()
                        .ok_or("the GPU came before the window")?;
                    self.screen = Some(Screen::new(opened?, window)?);
                }
                Message::Lost(lost) => {
                    return Err(format!("the GPU device was lost: {}", lost.message).into());
                }
            }
        }
        Ok(if self.screen.is_none() {
            Dirty::empty()
        } else if self.decoding && self.image.is_none() {
            Dirty::DISPLAY
        } else {
            Dirty::MEDIA
        })
    }

    fn present(&mut self, frame: &Frame) -> Result<Presented, PresentError> {
        self.upload()?;
        let (Some(screen), Some(window)) = (&mut self.screen, &self.window) else {
            return Ok(Presented::NotReady);
        };
        let size = Size::new(frame.size.width, frame.size.height);
        let gpu = &screen.gpu.context;
        screen.surface.resize(gpu, [size.width, size.height]);
        let target = match screen.surface.acquire(gpu) {
            Acquired::Frame(target) => target,
            Acquired::Skip(SkipReason::Occluded) => return Ok(Presented::Occluded),
            Acquired::Skip(SkipReason::Validation) => {
                return Err("the GPU refused the window surface".into());
            }
            Acquired::Skip(_) => return Ok(Presented::Busy),
        };
        let view = target
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let picture = self.image.as_ref().zip(self.texture.as_ref());
        let first = FirstFrame {
            canvas: frame.canvas,
            strip: None,
            picture: picture.map(|(image, texture)| draw(image, texture, size)),
        };
        let display = screen.surface.display();
        let pixels = [size.width, size.height];
        screen
            .gpu
            .pipeline
            .render(gpu, &view, pixels, display, &first);
        window.pre_present_notify();
        screen.surface.present(gpu, target);
        let presented = match (&self.image, self.decoding) {
            (_, false) => Presented::Picture,
            (Some(_), true) => Presented::Preview,
            (None, true) => Presented::Canvas,
        };
        self.ask_for_detail(size);
        Ok(presented)
    }
}

impl Screen {
    fn new(mut gpu: Box<Gpu>, window: Arc<Window>) -> Result<Self, PresentError> {
        let size = window.inner_size().into();
        let surface = WindowSurface::new(&gpu.context, window, size, SurfaceOptions::default())?;
        if surface.format() != gpu.pipeline.format() {
            gpu.pipeline =
                FirstPipeline::new(&gpu.context, &ShaderLibrary::new(), surface.format())?;
        }
        Ok(Self { surface, gpu })
    }
}

fn spawn(name: &str, run: impl FnOnce() + Send + 'static) -> Result<JoinHandle<()>, ShellError> {
    let thread = thread::Builder::new().name(name.into()).spawn(run);
    thread.map_err(ShellError::Thread)
}

fn open_gpu(display: OwnedDisplayHandle, mailbox: &Arc<Mailbox>) -> Result<Box<Gpu>, PresentError> {
    let mailbox = mailbox.clone();
    let context = GpuContext::open(&GpuOptions {
        display: Some(Arc::new(display)),
        on_lost: Some(Arc::new(move |lost| mailbox.send(Message::Lost(lost)))),
        ..Default::default()
    })?;
    Timeline::global().mark(Mark::DeviceReady);
    let pipeline = FirstPipeline::new(&context, &ShaderLibrary::new(), SDR_FORMAT)?;
    Ok(Box::new(Gpu { context, pipeline }))
}

/// Sends the preview of the file, the picture for a window of `size`, and then one more for each
/// size in `requests` until the file has no more detail.
fn decode(
    path: &Path,
    mut size: Size,
    requests: &Receiver<Size>,
    send: impl Fn(Decoded),
) -> Result<(), DecodeError> {
    let marks = Timeline::global();
    let cancel = Cancel::new();
    let limits = Limits::for_open();
    let ctx = DecodeCtx::new(&cancel, &limits);
    let source: Arc<dyn ByteSource> = Arc::new(read(path, &limits)?);
    marks.mark(Mark::FileRead);
    let name = path.file_name().and_then(OsStr::to_str);
    let mut reader = fm_engine::open(&source, name, &ctx)?.reader;
    match reader.preview(size.long_edge(), &ctx) {
        Ok(Some(preview)) => {
            let preview = displayable(preview)?;
            marks.mark(Mark::PreviewReady);
            send(preview);
        }
        Ok(None) => {}
        Err(error) => tracing::warn!(%error, "no preview"),
    }
    loop {
        // Each decode has its own deadline.
        let limits = Limits::for_open();
        let ctx = DecodeCtx::new(&cancel, &limits);
        let image = match reader.decode(&DecodeReq::fit(size), &ctx) {
            Err(DecodeError::Damaged {
                detail,
                partial: Some(image),
            }) => {
                tracing::warn!(%detail, "the file is damaged");
                *image
            }
            other => other?,
        };
        let image = displayable(image)?;
        // Files without a preview have their first pixels only now.
        marks.mark(Mark::PreviewReady);
        marks.mark(Mark::FitReady);
        let complete = image.quality == Quality::Full;
        send(image);
        if complete {
            return Ok(());
        }
        // Fails when the window is gone.
        let Ok(next) = requests.recv() else {
            return Ok(());
        };
        size = requests.try_iter().last().unwrap_or(next);
    }
}

fn read(path: &Path, limits: &Limits) -> Result<MemorySource, DecodeError> {
    let about = fs::metadata(path)?;
    if about.is_dir() {
        return Err(io::Error::from(io::ErrorKind::IsADirectory).into());
    }
    limits.check_input(about.len())?;
    Ok(MemorySource::new(fs::read(path)?).with_path(path))
}

/// Brings the pixels into the one layout that is uploaded.
fn displayable(mut image: Decoded) -> Result<Decoded, DecodeError> {
    let from = &*image.base;
    let channels = match from.format {
        PixelFormat::Rgba8 => return Ok(image),
        PixelFormat::Gray8 | PixelFormat::Gray16 => 1,
        PixelFormat::Rgba16 => 4,
        other => {
            return Err(DecodeError::damaged(format!(
                "cannot show {other:?} pixels"
            )));
        }
    };
    let mut to = PixelBuf::new(PixelFormat::Rgba8, from.size(), from.alpha)?;
    to.color = from.color.clone();
    to.color_assumed = from.color_assumed;
    let row_bytes = PixelFormat::Rgba8.row_bytes(from.width) as usize;
    let wide = from.format != PixelFormat::Gray8;
    for (y, row) in (0..from.height).zip(to.bytes_mut().chunks_exact_mut(row_bytes)) {
        let from = from.row(y);
        let value = |index: usize| {
            if wide {
                let [a, b] = [from[index * 2], from[index * 2 + 1]];
                ((u32::from(u16::from_ne_bytes([a, b])) * 255 + 32767) / 65535) as u8
            } else {
                from[index]
            }
        };
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *pixel = if channels == 1 {
                let gray = value(x);
                [gray, gray, gray, 255]
            } else {
                [0, 1, 2, 3].map(|channel| value(x * 4 + channel))
            };
        }
    }
    image.base = Arc::new(to);
    Ok(image)
}

fn upload(gpu: &GpuContext, pixels: &PixelBuf) -> Result<PictureTexture, PictureError> {
    // Profiles and other curves need `fm-color`, until then they count as sRGB.
    let to_working = match pixels.color {
        ColorInfo::DisplayP3
        | ColorInfo::Cicp {
            primaries: 12,
            transfer: 13,
            ..
        } => P3_TO_REC2020,
        _ => SRGB_TO_REC2020,
    };
    let data = PictureData {
        width: pixels.width,
        height: pixels.height,
        bytes_per_row: pixels.stride,
        pixels: pixels.bytes(),
        format: PictureFormat::Rgba8Srgb,
        alpha: match pixels.alpha {
            fm_core::Alpha::Opaque => PictureAlpha::Opaque,
            fm_core::Alpha::Straight => PictureAlpha::Straight,
        },
        to_working,
    };
    PictureTexture::upload(gpu, &data)
}

/// Size of the decoded pixels after the orientation is applied.
fn shown_size(image: &Decoded) -> Size {
    image.orientation.apply(image.base.size())
}

/// Where the picture appears in a window of `size`, whatever its decoded size is.
fn placed(image: &Decoded, size: Size) -> Rect {
    let full = image.full_size;
    Rect::new(0.0, 0.0, size.width as f32, size.height as f32).fit([full.width, full.height])
}

fn draw<'a>(image: &Decoded, picture: &'a PictureTexture, size: Size) -> PictureDraw<'a> {
    let (have, dst) = (shown_size(image), placed(image, size));
    let exact = [have.width as f32, have.height as f32] == [dst.width, dst.height];
    PictureDraw {
        orientation: image.orientation.exif(),
        sampling: if exact {
            Sampling::Nearest
        } else {
            Sampling::Linear
        },
        ..PictureDraw::new(picture, dst)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use fm_core::{Alpha, Orientation, VfsErrorKind};
    use fm_gpu::DisplayTransform;
    use fm_gpu_test::{Limit, assert_reference, headless, render};
    use fm_testkit::corpus_path;

    use super::*;

    fn pictures(name: &str, first: Size, later: &[Size]) -> Vec<Decoded> {
        let (sizes, requests) = channel();
        for size in later {
            sizes.send(*size).unwrap();
        }
        drop(sizes);
        let sent = RefCell::new(Vec::new());
        let send = |image| sent.borrow_mut().push(image);
        decode(&corpus_path(name), first, &requests, send).unwrap();
        sent.into_inner()
    }

    /// The first frame of a window, drawn without the window.
    fn assert_frame(name: &str, reference: &str, size: Size, limit: Limit) {
        let Some(gpu) = headless() else { return };
        let image = pictures(name, size, &[]).pop().unwrap();
        let texture = upload(&gpu, &image.base).unwrap();
        let pipeline = FirstPipeline::new(&gpu, &ShaderLibrary::new(), SDR_FORMAT).unwrap();
        let frame = FirstFrame {
            canvas: [0x18; 3],
            strip: None,
            picture: Some(draw(&image, &texture, size)),
        };
        let pixels = [size.width, size.height];
        let actual = render(&gpu, pixels, SDR_FORMAT, |view| {
            pipeline.render(&gpu, view, pixels, &DisplayTransform::SRGB, &frame);
        });
        let folder = env!("CARGO_MANIFEST_DIR");
        assert_reference(&gpu, folder, reference, &actual, limit);
    }

    /// The smoke job compares its screenshot with the same reference.
    #[test]
    fn a_small_picture_is_centred_at_100_percent() {
        assert_frame("a.jpg", "a-1200x800", Size::new(1200, 800), Limit::SHADED);
    }

    #[test]
    fn a_turned_picture_is_reduced_to_the_window() {
        // FLIP counts rounding by a single step on this gradient as more than its limit.
        assert_frame("b.jpg", "b-300x300", Size::new(300, 300), Limit::Steps(1));
    }

    #[test]
    fn a_preview_comes_first_and_larger_windows_get_more_detail() {
        let quality = |images: &[Decoded]| images.iter().map(|i| i.quality).collect::<Vec<_>>();
        let small = Size::new(120, 160);
        let images = pictures("b.jpg", small, &[]);
        assert_eq!(quality(&images), [Quality::Preview, Quality::Fit]);
        let images = pictures("a.jpg", small, &[Size::new(200, 200), Size::new(640, 480)]);
        assert_eq!(quality(&images), [Quality::Fit, Quality::Full]);
    }

    #[test]
    fn a_missing_file_is_an_error() {
        let (_sizes, requests) = channel();
        let result = decode(&corpus_path("no.jpg"), Size::new(9, 9), &requests, |_| {});
        assert!(matches!(result, Err(DecodeError::Source(e)) if e.kind == VfsErrorKind::NotFound));
    }

    #[test]
    fn gray_and_16_bit_pixels_become_rgba() {
        let convert = |format, bytes: &[u8]| {
            let mut base = PixelBuf::new(format, Size::new(1, 1), Alpha::Straight).unwrap();
            base.bytes_mut().copy_from_slice(bytes);
            let image = Decoded {
                base: Arc::new(base),
                gain_map: None,
                second_eye: None,
                orientation: Orientation::Normal,
                full_size: Size::new(1, 1),
                quality: Quality::Full,
            };
            displayable(image).unwrap().base.bytes().to_vec()
        };
        let wide =
            |values: &[u16]| -> Vec<u8> { values.iter().flat_map(|v| v.to_ne_bytes()).collect() };
        assert_eq!(convert(PixelFormat::Gray8, &[7]), [7, 7, 7, 255]);
        let gray = convert(PixelFormat::Gray16, &wide(&[0xffff]));
        assert_eq!(gray, [255; 4]);
        let rgba = convert(PixelFormat::Rgba16, &wide(&[0, 257, 514, 0x8080]));
        assert_eq!(rgba, [0, 1, 2, 128]);
    }
}
